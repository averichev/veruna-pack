use crate::config::Project;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub fn command(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    // Discovery runs before signing variable names are known. Local Git only needs
    // the user configuration, locale and commit identity, never publisher secrets.
    cmd.env_clear();
    for key in [
        "PATH",
        "HOME",
        "XDG_CONFIG_HOME",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "GIT_COMMITTER_DATE",
        "EMAIL",
        "SYSTEMROOT",
        "USERPROFILE",
        "TEMP",
        "TMP",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.arg("-C")
        .arg(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    cmd
}

pub fn bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = command(root)
        .args(args)
        .output()
        .context("Не удалось запустить Git")?;
    ensure!(
        output.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}
pub fn read(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(bytes(root, args)?)?
        .trim_end_matches('\n')
        .to_owned())
}
pub fn head(root: &Path) -> Result<String> {
    read(root, &["rev-parse", "HEAD^{commit}"])
}

pub fn complete(root: &Path) -> Result<()> {
    let hint = "Неполная история Git. Получите недостающие теги и коммиты: git fetch --unshallow --tags origin (для полного clone: git fetch --tags origin)";
    ensure!(
        read(root, &["rev-parse", "--is-shallow-repository"])? == "false",
        "{hint}"
    );
    let partial = command(root)
        .args(["config", "--get", "extensions.partialClone"])
        .output()?;
    ensure!(
        !partial.status.success(),
        "{hint}; partial clone не поддерживается"
    );
    let promisor = command(root)
        .args([
            "config",
            "--bool",
            "--get-regexp",
            r"^remote\..*\.promisor$",
        ])
        .output()?;
    ensure!(
        !String::from_utf8_lossy(&promisor.stdout)
            .lines()
            .any(|line| line.ends_with(" true")),
        "{hint}; promisor/partial clone не поддерживается"
    );
    let tags = command(root)
        .args(["config", "--get", "remote.origin.tagOpt"])
        .output()?;
    ensure!(
        String::from_utf8_lossy(&tags.stdout).trim() != "--no-tags",
        "{hint}; remote.origin.tagOpt=--no-tags"
    );
    let objects =
        read(root, &["rev-list", "--objects", "--missing=print", "HEAD"]).context(hint)?;
    ensure!(!objects.lines().any(|s| s.starts_with('?')), "{hint}");
    Ok(())
}

fn resolve(root: &Path, reference: &str) -> Result<Option<String>> {
    let output = command(root)
        .args(["rev-parse", "--verify", "--quiet", reference])
        .output()?;
    match output.status.code() {
        Some(0) => Ok(Some(String::from_utf8(output.stdout)?.trim().into())),
        Some(1) => Ok(None),
        _ => anyhow::bail!(
            "git rev-parse {reference}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

pub fn tag_object(root: &Path, tag: &str) -> Result<Option<String>> {
    resolve(root, &format!("refs/tags/{tag}"))
}

pub fn tag_commit(root: &Path, tag: &str) -> Result<Option<String>> {
    let commit = resolve(root, &format!("refs/tags/{tag}^{{commit}}"))?;
    ensure!(
        commit.is_some() || tag_object(root, tag)?.is_none(),
        "Тег {tag} существует, но не указывает на коммит"
    );
    Ok(commit)
}

pub fn clean(project: &Project) -> Result<()> {
    check_tree(project, None)
}

// Keep the output directory reserved even if changes are staged locally.
// For an explicit HEAD build, check the tree that git archive will read.
pub fn check_tree(project: &Project, committed: Option<&str>) -> Result<()> {
    let tracked = bytes(&project.root, &["ls-files", "-z", "--", "releases"])?;
    ensure!(
        tracked.is_empty(),
        "releases/ должен содержать только выходные файлы и не отслеживаться Git"
    );
    let modes = if let Some(sha) = committed {
        ensure!(
            bytes(&project.root, &["ls-tree", sha, "--", "releases"])?.is_empty(),
            "В коммите {sha} каталог releases/ отслеживается Git"
        );
        read(&project.root, &["ls-tree", "-r", sha])?
    } else {
        read(&project.root, &["ls-files", "--stage"])?
    };
    ensure!(
        !modes.lines().any(|s| s.starts_with("160000 ")),
        "Git submodules пока не поддерживаются: требуется самодостаточный checkout"
    );
    if committed.is_some() {
        return Ok(());
    }
    let mut args = vec![
        "status".to_owned(),
        "--porcelain=v1".into(),
        "-z".into(),
        "--untracked-files=all".into(),
        "--".into(),
        ".".into(),
        ":(exclude,literal)releases".into(),
    ];
    for p in &project.config.exclude {
        args.push(format!(":(exclude,literal){}", p.display()));
    }
    let refs: Vec<_> = args.iter().map(String::as_str).collect();
    let status = bytes(&project.root, &refs)?;
    ensure!(
        status.is_empty(),
        "Исходники изменены или есть неотслеживаемые файлы. Закоммитьте их перед сборкой.\n{}",
        String::from_utf8_lossy(&status).replace('\0', "\n")
    );
    Ok(())
}

pub fn common_dir(root: &Path) -> Result<PathBuf> {
    let value = PathBuf::from(read(root, &["rev-parse", "--git-common-dir"])?);
    Ok(if value.is_absolute() {
        value
    } else {
        root.join(value)
    })
}

pub fn snapshot(root: &Path, commit: &str, destination: &Path, archive: &Path) -> Result<()> {
    let output = command(root)
        .args(["archive", "--format=tar", commit])
        .stdout(fs::File::create(archive)?)
        .stderr(Stdio::piped())
        .output()?;
    ensure!(
        output.status.success(),
        "git archive: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::create_dir(destination)?;
    tar::Archive::new(fs::File::open(archive)?).unpack(destination)?;
    validate_snapshot(destination, destination)?;
    Ok(())
}

fn validate_snapshot(root: &Path, directory: &Path) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_symlink() {
            ensure!(
                entry.path().canonicalize()?.starts_with(root),
                "Snapshot содержит внешний symlink: {}",
                entry.path().display()
            );
        } else if entry.file_type()?.is_dir() {
            validate_snapshot(root, &entry.path())?;
        }
    }
    Ok(())
}

pub fn annotate(project: &Project, tag: &str, commit: &str, changelog: &str) -> Result<()> {
    let root = &project.root;
    let reference = format!("refs/tags/{tag}");
    let old = if let Some(old) = tag_object(root, tag)? {
        let existing = read(
            root,
            &["rev-parse", "--verify", &format!("{old}^{{commit}}")],
        )
        .with_context(|| format!("Тег {tag} не указывает на коммит"))?;
        ensure!(
            existing == commit,
            "Конфликт тега {tag}: {existing}, собранный коммит {commit}. Тег сохранён."
        );
        if read(root, &["cat-file", "-t", &old])? == "tag" {
            // All profiles share the Git tag. Their release notes may differ due to exclude.
            if project.multiple_profiles {
                return Ok(());
            }
            let object = String::from_utf8(bytes(root, &["cat-file", "tag", &old])?)?;
            if object.split_once("\n\n").map(|(_, message)| message) == Some(changelog) {
                return Ok(());
            }
        }
        old
    } else {
        "0".repeat(commit.len())
    };
    let ident = read(root, &["var", "GIT_COMMITTER_IDENT"])?;
    let object = format!("object {commit}\ntype commit\ntag {tag}\ntagger {ident}\n\n{changelog}");
    let mut child = command(root)
        .arg("mktag")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(object.as_bytes())?;
    let result = child.wait_with_output()?;
    ensure!(
        result.status.success(),
        "Не удалось создать аннотацию: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let new = String::from_utf8(result.stdout)?;
    read(root, &["update-ref", &reference, new.trim(), &old])
        .context("Тег изменился параллельно; готовый выпуск сохранён, повторите build")?;
    Ok(())
}
