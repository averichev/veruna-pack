use crate::{artifacts, discovery, git, selection::Selection};
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    Standalone,
    Tauri,
    NativeDesktop,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub os: String,
    pub arch: String,
}

impl Target {
    pub fn release_name(&self, version: &str) -> String {
        format!("{version}-{}-{}", self.os, self.arch)
    }

    pub fn rust(&self, config: &Config) -> &'static str {
        match (&config.profile, self.os.as_str(), self.arch.as_str()) {
            (Profile::Standalone, "linux", "x86_64") => "x86_64-unknown-linux-musl",
            (Profile::Standalone, "windows", "x86_64") => {
                match config.rust.as_ref().unwrap().windows_abi {
                    WindowsAbi::Gnu => "x86_64-pc-windows-gnu",
                    WindowsAbi::Msvc => "x86_64-pc-windows-msvc",
                }
            }
            (Profile::Tauri, "linux", "x86_64") => "x86_64-unknown-linux-gnu",
            (Profile::Tauri | Profile::NativeDesktop, "windows", "x86_64") => {
                "x86_64-pc-windows-msvc"
            }
            (_, "macos", "aarch64") => "aarch64-apple-darwin",
            (_, "macos", "x86_64") => "x86_64-apple-darwin",
            (Profile::Tauri | Profile::NativeDesktop, "macos", "universal") => {
                "universal-apple-darwin"
            }
            _ => unreachable!("configuration validates targets"),
        }
    }
    pub fn protocol_os(&self) -> &str {
        if self.os == "macos" {
            "darwin"
        } else {
            &self.os
        }
    }
    pub fn update_targets(&self, profile: &Profile) -> Vec<String> {
        if self.arch == "universal" && *profile == Profile::Tauri {
            vec!["darwin-aarch64".into(), "darwin-x86_64".into()]
        } else {
            vec![format!("{}-{}", self.protocol_os(), self.arch)]
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_group: Option<String>,
    pub profile: Profile,
    #[serde(default = "dot")]
    pub app: PathBuf,
    pub targets: Vec<Target>,
    #[serde(default)]
    pub exclude: Vec<PathBuf>,
    // Kept in the serialized configuration for existing release fingerprints.
    #[serde(default)]
    pub push_tag: bool,
    pub frontend: Option<Frontend>,
    pub rust: Option<Rust>,
    pub tauri: Option<Tauri>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<Bundle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<crate::native::Native>,
    pub signing: Signing,
}

fn dot() -> PathBuf {
    PathBuf::from(".")
}
fn stable() -> String {
    "stable".into()
}
fn vite() -> String {
    "VITE_APP_VERSION".into()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Frontend {
    pub path: PathBuf,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default = "vite")]
    pub version_env: String,
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rust {
    pub binary: String,
    pub version_env: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_extension: Option<String>,
    #[serde(default, skip_serializing_if = "WindowsAbi::is_gnu")]
    pub windows_abi: WindowsAbi,
    #[serde(default = "stable")]
    pub toolchain: String,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default = "version_args")]
    pub version_args: Vec<String>,
}

fn version_args() -> Vec<String> {
    vec!["--version".into()]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowsAbi {
    #[default]
    Gnu,
    Msvc,
}

impl WindowsAbi {
    fn is_gnu(&self) -> bool {
        *self == Self::Gnu
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub script: PathBuf,
    pub artifacts: Vec<BundleArtifact>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleArtifact {
    pub name: String,
    pub kind: BundleKind,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BundleKind {
    Executable,
    TarGz,
}

impl BundleArtifact {
    pub fn filename(&self, version: &str, target: &Target) -> String {
        let suffix = match self.kind {
            BundleKind::Executable if target.os == "windows" => ".exe",
            BundleKind::Executable => "",
            BundleKind::TarGz => ".tar.gz",
        };
        format!(
            "{}-{version}-{}-{}{suffix}",
            self.name, target.os, target.arch
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tauri {
    pub release_config: Option<PathBuf>,
    #[serde(default = "stable")]
    pub toolchain: String,
    #[serde(default = "docker_rust")]
    pub docker_rust_version: String,
}
fn docker_rust() -> String {
    "1.91.1".into()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Signing {
    /// Standalone/native identity JSON with product_id and a pinned Ed25519 public key.
    pub identity: Option<PathBuf>,
    pub private_key_env: String,
    pub private_key_file: Option<PathBuf>,
    pub password_env: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub config_path: Option<PathBuf>,
    discovery_dir: PathBuf,
    pub multiple_profiles: bool,
    selection: Selection,
    pub platform: Option<Target>,
    pub config: Config,
    pub identity: Value,
    pub base_version: Version,
    pub fingerprint: String,
    pub origin: Option<String>,
}

pub enum ReleaseLayout<'a> {
    Flat,
    Prefixed(&'a str),
    Grouped(&'a str),
}

pub fn relative(path: &Path) -> Result<()> {
    ensure!(
        !path.as_os_str().is_empty() && !path.is_absolute(),
        "Ожидается относительный путь: {}",
        path.display()
    );
    ensure!(
        path.components()
            .all(|p| matches!(p, Component::Normal(_) | Component::CurDir)),
        "Путь выходит за пределы проекта: {}",
        path.display()
    );
    Ok(())
}

fn token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn env_name(value: &str) -> bool {
    token(value)
        && !value.starts_with(|c: char| c.is_ascii_digit())
        && !value.contains('-')
        && !value.eq_ignore_ascii_case("RELEASES_TOKEN")
}
fn toolchain(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Config {
    fn validate(&self) -> Result<()> {
        ensure!(
            token(&self.slug) && self.slug == self.slug.to_ascii_lowercase(),
            "slug: используйте строчные ASCII-буквы, цифры, '_' и '-'"
        );
        if let Some(group) = &self.release_group {
            ensure!(
                token(group),
                "release_group: укажите одно имя каталога из ASCII-букв, цифр, '_' и '-'"
            );
        }
        relative(&self.app)?;
        ensure!(
            self.native.is_none() || self.profile == Profile::NativeDesktop,
            "[native] требует profile = \"native-desktop\""
        );
        if let Some(bundle) = &self.bundle {
            ensure!(
                self.profile == Profile::Standalone,
                "[bundle] требует профиль standalone"
            );
            relative(&bundle.script)?;
            ensure!(!bundle.artifacts.is_empty(), "Укажите bundle.artifacts");
            let mut names = BTreeSet::from([self.slug.as_str()]);
            for artifact in &bundle.artifacts {
                ensure!(
                    token(&artifact.name) && names.insert(&artifact.name),
                    "Некорректное или повторяющееся имя артефакта: {}",
                    artifact.name
                );
            }
        }
        for p in &self.exclude {
            relative(p)?;
            ensure!(
                p.components().any(|c| matches!(c, Component::Normal(_))),
                "Нельзя исключить весь проект"
            );
        }
        if let Some(f) = &self.frontend {
            relative(&f.path)?;
            ensure!(
                env_name(&f.version_env),
                "Неверное имя frontend.version_env"
            );
        }
        ensure!(
            env_name(&self.signing.private_key_env),
            "Неверное имя signing.private_key_env"
        );
        if let Some(p) = &self.signing.password_env {
            ensure!(env_name(p), "Неверное имя signing.password_env");
        }
        ensure!(
            !self.targets.is_empty(),
            "Укажите хотя бы одну цель в targets"
        );
        let mut platforms = BTreeSet::new();
        for t in &self.targets {
            ensure!(
                platforms.insert(t.os.as_str()),
                "Повтор платформы: {}",
                t.os
            );
            let supported = match t.os.as_str() {
                "linux" => self.profile != Profile::NativeDesktop && t.arch == "x86_64",
                "windows" => t.arch == "x86_64",
                "macos" if self.profile == Profile::NativeDesktop => t.arch == "universal",
                "macos" => {
                    ["aarch64", "x86_64"].contains(&t.arch.as_str())
                        || self.profile == Profile::Tauri && t.arch == "universal"
                }
                _ => false,
            };
            ensure!(supported, "Неподдерживаемая цель: {}-{}", t.os, t.arch);
        }
        match self.profile {
            Profile::NativeDesktop => {
                ensure!(
                    self.manifest_url.is_none(),
                    "Для native-desktop адрес задаётся в release/updates.toml"
                );
                ensure!(
                    self.frontend.is_none()
                        && self.tauri.is_none()
                        && self.rust.is_none()
                        && self.bundle.is_none(),
                    "native-desktop несовместим с [frontend], [tauri], [rust] и [bundle]"
                );
                relative(
                    self.signing
                        .identity
                        .as_deref()
                        .context("Для native-desktop требуется signing.identity")?,
                )?;
                self.native
                    .as_ref()
                    .context("Для native-desktop требуется [native]")?
                    .validate(&self.targets)?;
            }
            Profile::Standalone => {
                let r = self
                    .rust
                    .as_ref()
                    .context("Для standalone требуется [rust]")?;
                ensure!(self.tauri.is_none(), "[tauri] несовместим с standalone");
                if let Some(ext) = &r.linux_extension {
                    ensure!(token(ext), "Некорректное расширение rust.linux_extension");
                }
                ensure!(
                    token(&r.binary) && env_name(&r.version_env) && toolchain(&r.toolchain),
                    "Неверные параметры [rust]"
                );
                relative(
                    self.signing
                        .identity
                        .as_deref()
                        .context("Для standalone требуется signing.identity")?,
                )?;
            }
            Profile::Tauri => {
                let t = self.tauri.as_ref().context("Для tauri требуется [tauri]")?;
                ensure!(self.rust.is_none(), "[rust] несовместим с tauri");
                ensure!(
                    self.signing.identity.is_none(),
                    "Tauri читает закреплённый ключ из src-tauri/tauri.conf.json"
                );
                if let Some(path) = &t.release_config {
                    relative(path)?;
                }
                ensure!(toolchain(&t.toolchain), "Неверный tauri.toolchain");
                stable_version(&t.docker_rust_version)?;
                ensure!(
                    self.frontend.as_ref().is_some_and(|f| f.path == self.app),
                    "Для Tauri frontend.path должен совпадать с app"
                );
            }
        }
        Ok(())
    }
}

pub fn stable_version(value: &str) -> Result<Version> {
    let version = Version::parse(value).context("Ожидается стабильная SemVer X.Y.Z")?;
    ensure!(
        version.pre.is_empty() && version.build.is_empty() && version.to_string() == value,
        "Ожидается каноническая стабильная версия X.Y.Z: {value}"
    );
    Ok(version)
}

fn missing_signing_identity(path: &Path, settings_path: &Path) -> anyhow::Error {
    let template = r#"{
  "product_id": "<UUID продукта>",
  "updates": {
    "public_key": { "kty": "OKP", "crv": "Ed25519", "x": "<публичный ключ в base64url без дополнения>" }
  }
}"#;
    anyhow::anyhow!(
        "Не найден файл «{}» с данными для проверки подписи обновлений.\n\
         Создайте его по указанному пути от корня репозитория. Подставьте постоянный UUID продукта и публичный ключ Ed25519, которым приложение проверяет обновления.\n\
         {template}\n\n\
         Если такой JSON уже есть, задайте signing.identity в «{}», указав путь от корня репозитория.\n\
         [signing]\n\
         identity = \"путь/к/файлу.json\"\n\n\
         Перед сборкой зафиксируйте изменения в Git.",
        path.display(),
        settings_path.display()
    )
}

impl Project {
    pub fn discover(directory: &Path, selection: Selection) -> Result<Self> {
        Self::discover_profile(directory, selection, None)
    }

    pub fn discover_profile(
        directory: &Path,
        selection: Selection,
        release: Option<&Path>,
    ) -> Result<Self> {
        let root = PathBuf::from(git::read(directory, &["rev-parse", "--show-toplevel"])?);
        let discovery_dir = directory.canonicalize()?.strip_prefix(&root)?.to_owned();
        let profiles = discovery::release_profiles(&root)?;
        let multiple = profiles.len() > 1;
        if multiple && let Some(release) = release {
            // The manifest selects a candidate. Verification still checks every
            // artifact against the registered application's pinned key.
            let mut matching = profiles.iter().filter_map(|path| {
                let project = Self::from_root(
                    root.clone(),
                    Some(path.clone()),
                    PathBuf::new(),
                    Selection::default(),
                    multiple,
                )
                .ok()?;
                artifacts::belongs_to(&project, release).then_some(project)
            });
            if let Some(project) = matching.next()
                && matching.next().is_none()
            {
                return Ok(project);
            }
        }
        if !discovery_dir.as_os_str().is_empty()
            && let Some(path) = discovery_dir
                .ancestors()
                .find_map(|dir| profiles.iter().find(|path| path.parent() == Some(dir)))
        {
            return Self::from_root(root, Some(path.clone()), discovery_dir, selection, multiple);
        }
        let config_path = if multiple {
            let labels = profiles
                .iter()
                .map(|p| discovery::profile_label(&root, p))
                .collect::<Vec<_>>();
            Some(profiles[selection.profile(&labels)?].clone())
        } else {
            profiles.into_iter().next()
        };
        Self::from_root(root, config_path, discovery_dir, selection, multiple)
    }

    pub fn load(path: &Path, selection: Selection) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let name = path.file_name().context("Укажите файл профиля выпуска")?;
        let parent = path
            .parent()
            .unwrap()
            .canonicalize()
            .with_context(|| format!("Не найден каталог профиля {}", path.display()))?;
        let root = PathBuf::from(git::read(&parent, &["rev-parse", "--show-toplevel"])?);
        let config_path = parent.strip_prefix(&root)?.join(name);
        let discovery_dir = std::env::current_dir()?
            .strip_prefix(&root)
            .unwrap_or(Path::new(""))
            .to_owned();
        let multiple = discovery::release_profiles(&root)?.len() > 1;
        Self::from_root(root, Some(config_path), discovery_dir, selection, multiple)
    }

    pub fn reload_at(&self, root: PathBuf) -> Result<Self> {
        let mut project = Self::from_root(
            root,
            self.config_path.clone(),
            self.discovery_dir.clone(),
            self.selection.replay(),
            self.multiple_profiles,
        )?;
        if let Some(target) = &self.platform {
            project.select_platform(&target.os)?;
        }
        Ok(project)
    }

    pub fn targets(&self) -> &[Target] {
        self.platform
            .as_ref()
            .map_or(&self.config.targets, std::slice::from_ref)
    }

    pub fn select_platform(&mut self, os: &str) -> Result<()> {
        if os == "all" {
            self.platform = None;
            return Ok(());
        }
        let targets = &self.config.targets;
        let target = targets.iter().find(|t| t.os == os).with_context(|| {
            let available: Vec<_> = targets.iter().map(|t| t.os.as_str()).collect();
            format!(
                "Платформа {os} недоступна для этого приложения. Доступны {}",
                available.join(", ")
            )
        })?;
        self.platform = (targets.len() > 1).then(|| target.clone());
        Ok(())
    }

    pub fn prompt_platform(&mut self) -> Result<()> {
        self.platform = self.selection.platform(&self.config.targets)?.cloned();
        Ok(())
    }

    pub fn release_layout(&self) -> ReleaseLayout<'_> {
        if let Some(group) = &self.config.release_group {
            ReleaseLayout::Grouped(group)
        } else if self.multiple_profiles {
            ReleaseLayout::Prefixed(&self.config.slug)
        } else {
            ReleaseLayout::Flat
        }
    }

    pub fn release_path(&self, version: &str, platform: Option<&Target>) -> PathBuf {
        let name = match platform {
            Some(target) => target.release_name(version),
            None => version.to_owned(),
        };
        let releases = Path::new("releases");
        let flat = releases.join(&name);
        let scoped = match self.release_layout() {
            ReleaseLayout::Flat => return flat,
            ReleaseLayout::Grouped(group) => return releases.join(group).join(name),
            ReleaseLayout::Prefixed(slug) => releases.join(format!("{slug}-{name}")),
        };
        if self
            .root
            .join(&scoped)
            .symlink_metadata()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            && artifacts::belongs_to(self, &self.root.join(&flat))
        {
            flat
        } else {
            scoped
        }
    }

    pub fn select_release_directory(&mut self, directory: &Path) -> Result<()> {
        let directory = directory
            .canonicalize()
            .with_context(|| format!("Недоступен каталог выпуска {}", directory.display()))?;
        if let Some(name) = directory.file_name().and_then(|s| s.to_str())
            && self.config.targets.len() > 1
        {
            let name = name
                .strip_prefix(&format!("{}-", self.config.slug))
                .unwrap_or(name);
            self.platform = self
                .config
                .targets
                .iter()
                .find(|t| {
                    name.strip_suffix(&t.release_name(""))
                        .is_some_and(|version| stable_version(version).is_ok())
                })
                .cloned();
        }
        Ok(())
    }

    fn from_root(
        root: PathBuf,
        config_path: Option<PathBuf>,
        discovery_dir: PathBuf,
        mut selection: Selection,
        multiple_profiles: bool,
    ) -> Result<Self> {
        let settings_path = config_path.as_deref().unwrap_or(Path::new("release.toml"));
        let path = root.join(settings_path);
        let canonical_root = root.canonicalize()?;
        if let Ok(resolved) = path.canonicalize() {
            ensure!(
                resolved.starts_with(&canonical_root),
                "Профиль выпуска находится за пределами Git-репозитория: {}",
                path.display()
            );
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && config_path.is_none() => {
                None
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Не удалось прочитать {}", path.display()));
            }
        };
        let text = std::str::from_utf8(bytes.as_deref().unwrap_or_default())?;
        let mut overrides: Value =
            toml::from_str(text).with_context(|| format!("Неверный {}", path.display()))?;
        if settings_path.ends_with("release.toml")
            && let Some(parent) = settings_path.parent().filter(|p| !p.as_os_str().is_empty())
            && overrides.get("app").is_none()
        {
            overrides["app"] = serde_json::to_value(parent)?;
        }
        // Keep fingerprints of existing complete configurations compatible with saved releases.
        let explicit = if overrides.get("native").is_some()
            || overrides["profile"] == "native-desktop"
        {
            // A native profile is never inferred, even for an executable Cargo package.
            ensure!(
                overrides["profile"] == "native-desktop",
                "[native] требует profile = \"native-desktop\""
            );
            // Decode TOML directly so a malformed nested setting points at its line.
            let mut config: Config = toml::from_str(text)
                .with_context(|| format!("Неверный профиль native-desktop в {}", path.display()))?;
            if let Some(app) = overrides["app"].as_str() {
                config.app = app.into();
            }
            Some(config)
        } else {
            bytes
                .as_ref()
                .and_then(|_| serde_json::from_value::<Config>(overrides.clone()).ok())
        };
        let inferred = explicit.is_none();
        let config = match explicit {
            Some(config) => config,
            None => discovery::resolve(&root, &discovery_dir, overrides, &mut selection)?,
        };
        config.validate()?;
        for path in std::iter::once(&config.app)
            .chain(config.frontend.iter().map(|f| &f.path))
            .chain(config.signing.identity.iter())
            .chain(config.bundle.iter().map(|b| &b.script))
        {
            let resolved = match root.join(path).canonicalize() {
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        && config.signing.identity.as_ref() == Some(path) =>
                {
                    ensure!(
                        config.native.as_ref().and_then(|n| n.delivery)
                            != Some(crate::native::Delivery::Production),
                        "Нет {} для production. Получите у владельца постоянные product_id и публичный ключ Ed25519, затем включите файл в коммит",
                        path.display()
                    );
                    return Err(missing_signing_identity(path, settings_path));
                }
                result => result.with_context(|| format!("Недоступен путь {}", path.display()))?,
            };
            ensure!(
                resolved.starts_with(&canonical_root),
                "Путь через symlink выходит за пределы Git-репозитория: {}",
                path.display()
            );
        }
        if let Some(bundle) = &config.bundle {
            ensure!(
                root.join(&bundle.script).is_file(),
                "Ожидается файл {}",
                bundle.script.display()
            );
        }
        if let Some(native) = &config.native {
            native.validate_paths(&canonical_root, &config, settings_path)?;
        }
        let (identity, base_version) = match config.profile {
            Profile::Standalone | Profile::NativeDesktop => {
                let identity: Value = serde_json::from_slice(&fs::read(
                    root.join(config.signing.identity.as_ref().unwrap()),
                )?)?;
                let id = identity["product_id"]
                    .as_str()
                    .context("identity.product_id отсутствует")?;
                ensure!(
                    uuid::Uuid::parse_str(id)?.to_string() == id,
                    "product_id должен быть каноническим UUID"
                );
                (identity, cargo_version(&root, &config.app)?)
            }
            Profile::Tauri => {
                let identity: Value = serde_json::from_slice(&fs::read(
                    root.join(&config.app).join("src-tauri/tauri.conf.json"),
                )?)?;
                ensure!(
                    identity["identifier"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty()),
                    "Нет Tauri identifier"
                );
                ensure!(
                    identity["plugins"]["updater"]["pubkey"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty()),
                    "Нет закреплённого Tauri updater.pubkey"
                );
                let version =
                    stable_version(identity["version"].as_str().context("Нет Tauri version")?)?;
                if let Some(path) = &config.tauri.as_ref().unwrap().release_config {
                    let release: Value =
                        serde_json::from_slice(&fs::read(root.join(&config.app).join(path))?)?;
                    if release.get("identifier").is_some()
                        || release.pointer("/plugins/updater/pubkey").is_some()
                    {
                        bail!("release_config не должен менять identifier или закреплённый ключ");
                    }
                }
                (identity, version)
            }
        };
        let mut hash = Sha256::new();
        if inferred {
            hash.update(b"veruna-pack:inferred:v1\0");
            hash.update(serde_json::to_vec(&config)?);
        } else {
            hash.update(bytes.as_deref().unwrap());
        }
        hash.update(serde_json::to_vec(&identity)?);
        let origin = if let Some(delivery) = config.native.as_ref().and_then(|n| n.delivery) {
            let app = root.join(&config.app);
            ensure!(
                fs::read(app.join("release.toml"))? == bytes.as_deref().unwrap(),
                "Профиль должен совпадать с release.toml приложения"
            );
            let updates = fs::read(app.join("release/updates.toml"))?;
            match delivery {
                crate::native::Delivery::Staging => hash.update(b"\0veruna-pack:staging:v1\0"),
                crate::native::Delivery::Production => {
                    hash.update(b"\0veruna-pack:production:v1\0")
                }
            }
            hash.update(&updates);
            hash.update(b"\0");
            hash.update(fs::read(
                root.join(config.signing.identity.as_ref().unwrap()),
            )?);
            Some(crate::staging::read_origin(&updates, delivery)?)
        } else {
            None
        };
        let fingerprint = format!("{:x}", hash.finalize());
        let project = Self {
            root,
            config_path,
            discovery_dir,
            multiple_profiles,
            selection,
            platform: None,
            config,
            identity,
            base_version,
            fingerprint,
            origin,
        };
        if project.config.native.is_some() {
            crate::signing::jwk(&project)?;
        }
        Ok(project)
    }

    pub fn excluded(&self, path: &Path) -> bool {
        self.config.exclude.iter().any(|p| path.starts_with(p))
    }

    pub fn identifier(&self) -> &str {
        match self.config.profile {
            Profile::Standalone | Profile::NativeDesktop => {
                self.identity["product_id"].as_str().unwrap()
            }
            Profile::Tauri => self.identity["identifier"].as_str().unwrap(),
        }
    }
}

fn cargo_version(root: &Path, app: &Path) -> Result<Version> {
    let app = root.join(app).canonicalize()?;
    let manifest: toml::Value = toml::from_str(&fs::read_to_string(app.join("Cargo.toml"))?)?;
    if let Some(version) = manifest
        .get("package")
        .and_then(|p| p.get("version"))
        .and_then(|v| v.as_str())
    {
        return stable_version(version);
    }
    ensure!(
        manifest
            .get("package")
            .and_then(|p| p.get("version"))
            .and_then(|v| v.get("workspace"))
            .and_then(|v| v.as_bool())
            == Some(true),
        "Нет версии приложения в Cargo.toml"
    );
    for directory in app.ancestors().take_while(|p| p.starts_with(root)) {
        let path = directory.join("Cargo.toml");
        if !path.is_file() {
            continue;
        }
        let manifest: toml::Value = toml::from_str(&fs::read_to_string(path)?)?;
        if let Some(version) = manifest
            .get("workspace")
            .and_then(|w| w.get("package"))
            .and_then(|p| p.get("version"))
            .and_then(|v| v.as_str())
        {
            return stable_version(version);
        }
    }
    bail!("Не найден workspace.package.version внутри Git-репозитория")
}
