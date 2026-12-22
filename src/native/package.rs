use super::{BINARY_LIMIT, Mac, Native, read_limited, stage};
use crate::{
    artifacts,
    config::{Project, Target},
    inspect, process,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use zip::ZipArchive;

const XML_LIMIT: u64 = 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 512 * 1024 * 1024;
const CONTENTS: &str = "lib/app/Contents";
const LINK: &str = "lib/app/Contents/MacOS/sq.version.__symlink";

// Never extract ZIP paths to disk. Read only the entries needed for verification,
// bounding both advertised sizes and the actual output of the decompressor.
struct Package(ZipArchive<fs::File>);

impl Package {
    fn open(path: &Path) -> Result<Self> {
        artifacts::regular(path)?;
        ensure!(
            fs::metadata(path)?.len() <= ARCHIVE_LIMIT,
            "Слишком большой nupkg"
        );
        // vpk writes single-disk ZIPs without a comment. Check the directory
        // count before allocating and before zip's name map collapses duplicates.
        let mut file = fs::File::open(path)?;
        let mut end = [0; 22];
        file.seek(SeekFrom::End(-22))?;
        file.read_exact(&mut end)?;
        let count = u16::from_le_bytes([end[10], end[11]]) as usize;
        ensure!(
            &end[..8] == b"PK\x05\x06\0\0\0\0"
                && end[8..10] == end[10..12]
                && end[20..] == [0, 0]
                && (1..=4096).contains(&count),
            "Неверный каталог ZIP"
        );
        let mut zip = ZipArchive::new(file)?;
        ensure!(
            zip.len() == count && zip.offset() == 0,
            "Повтор имён или некорректный ZIP"
        );
        let mut available = ARCHIVE_LIMIT;
        let mut names = BTreeSet::new();
        for index in 0..zip.len() {
            let item = zip.by_index_raw(index)?;
            let name = std::str::from_utf8(item.name_raw())?;
            ensure!(
                item.enclosed_name().is_some()
                    && !item.is_symlink()
                    && !item.encrypted()
                    && !name.contains(['\\', ':', '\0'])
                    && name
                        .trim_end_matches('/')
                        .split('/')
                        .all(|c| !matches!(c, "" | "." | ".."))
                    && (!name.ends_with(".__symlink") || name == LINK)
                    && names.insert(name.to_ascii_lowercase()),
                "Недопустимый путь ZIP: {name}"
            );
            available = available
                .checked_sub(item.size())
                .context("Превышен лимит распаковки nupkg")?;
        }
        Ok(Self(zip))
    }

    fn read(&mut self, name: &str, max: u64) -> Result<Vec<u8>> {
        let item = self
            .0
            .by_name(name)
            .with_context(|| format!("Нет {name} в nupkg"))?;
        let size = item.size();
        ensure!((1..=max).contains(&size), "Недопустимый размер {name}");
        let mut bytes = Vec::new();
        item.take(size + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "Ошибка распаковки {name}");
        Ok(bytes)
    }

    fn nuspec(&mut self, native: &Native, target: &Target, version: &str) -> Result<Vec<u8>> {
        let name = format!("{}.nuspec", native.pack_id);
        ensure!(
            self.0
                .file_names()
                .filter(|s| s.to_ascii_lowercase().ends_with(".nuspec"))
                .count()
                == 1,
            "Ожидается ровно один nuspec"
        );
        let bytes = self.read(&name, XML_LIMIT)?;
        let xml = roxmltree::Document::parse(std::str::from_utf8(&bytes)?)?;
        let root = xml.root_element();
        let mut metadata = root.children().filter(|e| e.has_tag_name("metadata"));
        let meta = metadata.next().context("Нет metadata в nuspec")?;
        ensure!(
            root.has_tag_name("package") && metadata.next().is_none(),
            "Неверная структура nuspec"
        );
        let (os, rid, main) = if target.os == "macos" {
            (
                "osx",
                "osx",
                format!("Contents/MacOS/{}", native.macos.as_ref().unwrap().main_exe),
            )
        } else {
            (
                "win",
                "win-x64",
                native.windows.as_ref().unwrap().main_exe.clone(),
            )
        };
        let mut expected = vec![
            ("id", native.pack_id.as_str()),
            ("version", version),
            ("channel", native.channel(target)),
            ("os", os),
            ("rid", rid),
            ("mainExe", main.as_str()),
        ];
        if target.os == "windows" {
            expected.push(("machineArchitecture", "x64"));
        }
        for (key, expected) in expected {
            let mut fields = meta.children().filter(|e| e.has_tag_name(key));
            ensure!(
                fields.next().and_then(|e| e.text()) == Some(expected) && fields.next().is_none(),
                "Неверное поле nuspec {key}, ожидается {expected}"
            );
        }
        Ok(bytes)
    }
}

pub(super) fn check_input(
    project: &Project,
    path: &Path,
    file: &str,
    digest: (u64, String),
    mac_signer: Option<(&str, &str)>,
) -> Result<()> {
    let mut pkg = Package::open(path)?;
    let bytes = pkg.read(&format!("lib/app/{file}"), digest.0)?;
    ensure!(
        (bytes.len() as u64, format!("{:x}", Sha256::digest(&bytes))) == digest,
        "vpk изменил {file}"
    );
    if let Some((exe, expected)) = mac_signer {
        // verify_pkg also compares these bytes against the signed .app in the installer.
        let binary = tempfile::NamedTempFile::new()?;
        fs::write(
            binary.path(),
            pkg.read(&format!("{CONTENTS}/MacOS/{exe}"), BINARY_LIMIT)?,
        )?;
        ensure!(
            stage::signing_identity(project, binary.path())? == expected,
            "vpk изменил сертификат подписи приложения macOS"
        );
    }
    Ok(())
}

pub(super) fn verify(
    project: &Project,
    native: &Native,
    target: &Target,
    version: &str,
    path: &Path,
    installer: &Path,
) -> Result<()> {
    let mut pkg = Package::open(path)?;
    let spec = pkg.nuspec(native, target, version)?;
    if target.os == "windows" {
        let main = &native.windows.as_ref().unwrap().main_exe;
        let exe = pkg.read(&format!("lib/app/{main}"), BINARY_LIMIT)?;
        stage::windows_exe(&exe, version)?;
        ensure!(
            pkg.read("lib/app/sq.version", XML_LIMIT)? == spec,
            "Неверный sq.version"
        );
        let allowed = [
            format!("lib/app/{main}"),
            "lib/app/Squirrel.exe".into(),
            "lib/app/sq.version".into(),
            format!("lib/app/{}_ExecutionStub.exe", native.pack_id),
        ];
        let files = pkg
            .0
            .file_names()
            .filter(|s| s.starts_with("lib/") && !s.ends_with('/'))
            .collect::<BTreeSet<_>>();
        ensure!(
            files == allowed.iter().map(String::as_str).collect(),
            "Неверный состав Windows nupkg: {files:?}"
        );
        verify_setup(installer, path)
    } else {
        let mac = native.macos.as_ref().unwrap();
        let plist = pkg.read(&format!("{CONTENTS}/Info.plist"), XML_LIMIT)?;
        stage::plist(mac, version, &plist)?;
        let exe = pkg.read(&format!("{CONTENTS}/MacOS/{}", mac.main_exe), BINARY_LIMIT)?;
        inspect::executable(&exe, target, false)?;
        ensure!(
            pkg.read(&format!("{CONTENTS}/Resources/sq.version"), XML_LIMIT)? == spec
                && pkg.read(LINK, 128)? == b"../Resources/sq.version",
            "Неверный sq.version macOS"
        );
        verify_pkg(project, mac, version, installer, &mut pkg)
    }
}

pub(super) fn require_certificate(bytes: &[u8], name: &str) -> Result<()> {
    let pe = goblin::pe::PE::parse(bytes)?;
    ensure!(
        pe.certificates.iter().any(|c| !c.certificate.is_empty()
            && c.certificate_type
                == goblin::pe::certificate_table::AttributeCertificateType::PkcsSignedData),
        "Не найдена запрошенная подпись Authenticode {name}"
    );
    Ok(())
}

pub(super) fn check_windows_signatures(package: &Path, setup: &Path) -> Result<()> {
    let updater = Package::open(package)?.read("lib/app/Squirrel.exe", BINARY_LIMIT)?;
    require_certificate(&updater, "Squirrel.exe")?;
    require_certificate(&read_limited(setup, ARCHIVE_LIMIT)?, "Setup.exe")
}

fn verify_setup(installer: &Path, path: &Path) -> Result<()> {
    let setup = read_limited(installer, ARCHIVE_LIMIT)?;
    let pe = stage::pe_gui(&setup)?;
    // Velopack 1.2.161 SetupBundle: two little-endian Int64s precede this marker.
    let marker = Sha256::digest(b"squirrel bundle");
    let pos = setup
        .windows(marker.len())
        .position(|slice| slice == &marker[..])
        .context("Нет заголовка Velopack Setup")?;
    ensure!(pos >= 16, "Повреждён заголовок Setup");
    let offset = usize::try_from(u64::from_le_bytes(setup[pos - 16..pos - 8].try_into()?))?;
    let length = usize::try_from(u64::from_le_bytes(setup[pos - 8..pos].try_into()?))?;
    let end = offset
        .checked_add(length)
        .context("Переполнение размера Windows Setup")?;
    let (size, hash) = artifacts::digest(path)?;
    ensure!(
        offset >= pos + marker.len()
            && end <= setup.len()
            && length as u64 == size
            && format!("{:x}", Sha256::digest(&setup[offset..end])) == hash,
        "В Windows Setup отсутствует ожидаемый полный пакет"
    );
    let Some(table) = pe
        .header
        .optional_header
        .unwrap()
        .data_directories
        .get_certificate_table()
        .copied()
    else {
        ensure!(end == setup.len(), "Лишние данные в Windows Setup");
        return Ok(());
    };
    // IMAGE_DIRECTORY_ENTRY_SECURITY uses a file offset, not an RVA.
    let mut at = end.next_multiple_of(8);
    ensure!(
        table.virtual_address as usize == at
            && table.size > 0
            && at.checked_add(table.size as usize) == Some(setup.len())
            && setup[end..at].iter().all(|&b| b == 0),
        "Неверные границы таблицы сертификатов Windows Setup"
    );
    for cert in &pe.certificates {
        use goblin::pe::certificate_table::{
            AttributeCertificateRevision, AttributeCertificateType,
        };
        use pkcs8::der::{Reader, SliceReader, Tag, Tagged, asn1::AnyRef};
        ensure!(
            cert.revision == AttributeCertificateRevision::Revision2_0
                && cert.certificate_type == AttributeCertificateType::PkcsSignedData,
            "Ожидается WIN_CERTIFICATE PKCS#7"
        );
        // Check ContentInfo and padding here. Trust is checked by SignTool on Windows.
        let mut reader = SliceReader::new(cert.certificate)?;
        let info: AnyRef = reader.decode()?;
        ensure!(
            info.tag() == Tag::Sequence
                && info
                    .value()
                    .starts_with(b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02\xa0"),
            "Неверный PKCS#7 SignedData"
        );
        let data_end = at + 8 + usize::try_from(reader.position())?;
        at += (cert.length as usize).next_multiple_of(8);
        ensure!(
            at == data_end.next_multiple_of(8)
                && at <= setup.len()
                && setup[data_end..at].iter().all(|&b| b == 0),
            "Лишние данные в WIN_CERTIFICATE"
        );
    }
    ensure!(
        at == setup.len(),
        "Повреждённая таблица сертификатов Windows Setup"
    );
    Ok(())
}

fn verify_pkg(
    project: &Project,
    mac: &Mac,
    version: &str,
    installer: &Path,
    pkg: &mut Package,
) -> Result<()> {
    ensure!(
        fs::metadata(installer)?.len() <= ARCHIVE_LIMIT,
        "Слишком большой pkg"
    );
    let temp = tempfile::tempdir()?;
    let expanded = temp.path().join("expanded");
    process::capture(
        process::command(project, "pkgutil", &project.root)
            .arg("--expand-full")
            .arg(installer)
            .arg(&expanded),
        "проверка структуры pkg",
    )?;
    artifacts::regular(&expanded.join("Distribution"))?;
    let mut parts = fs::read_dir(&expanded)?.collect::<std::io::Result<Vec<_>>>()?;
    parts.retain(|p| p.path().extension().is_some_and(|ext| ext == "pkg"));
    ensure!(
        parts.len() == 1 && parts[0].file_type()?.is_dir(),
        "Ожидается один компонент pkg"
    );
    let component = parts[0].path();
    let info = read_limited(&component.join("PackageInfo"), XML_LIMIT)?;
    let xml = roxmltree::Document::parse(std::str::from_utf8(&info)?)?;
    let root = xml.root_element();
    ensure!(
        root.has_tag_name("pkg-info")
            && root.attribute("version") == Some(version)
            && root.attribute("identifier") == Some(&mac.bundle_id)
            && root.attribute("install-location") == Some("/Applications"),
        "Неверный PackageInfo"
    );
    let payload = component.join("Payload");
    let app = payload.join(&mac.bundle);
    ensure!(
        payload.symlink_metadata()?.is_dir()
            && fs::read_dir(&payload)?.count() == 1
            && app.symlink_metadata()?.is_dir(),
        "Неверная структура Payload в pkg"
    );
    let contents = app.join("Contents");
    for relative in ["", "MacOS", "Resources", "_CodeSignature"] {
        ensure!(
            contents.join(relative).symlink_metadata()?.is_dir(),
            "Неверная структура .app"
        );
    }
    ensure!(
        fs::read_link(contents.join("MacOS/sq.version"))? == Path::new("../Resources/sq.version"),
        "Неверная ссылка sq.version"
    );
    for file in [
        "Info.plist",
        "MacOS/UpdateMac",
        "Resources/sq.version",
        "_CodeSignature/CodeResources",
        &format!("MacOS/{}", mac.main_exe),
    ] {
        ensure!(
            pkg.read(&format!("{CONTENTS}/{file}"), BINARY_LIMIT)?
                == read_limited(&contents.join(file), BINARY_LIMIT)?,
            "Содержимое pkg и nupkg различается: {file}"
        );
    }
    stage::codesign(project, &app)
}
