use crate::{
    config::{Profile, Project},
    staging,
};
use anyhow::{Context, Result, ensure};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Endpoint {
    pub origin: String,
    pub slug: String,
}

pub(super) fn validate_slug(slug: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&slug.len())
            && !slug.starts_with('-')
            && !slug.ends_with('-')
            && slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !matches!(
                slug,
                "api"
                    | "admin"
                    | "assets"
                    | "auth"
                    | "login"
                    | "logout"
                    | "static"
                    | "health"
                    | "activate"
                    | "favicon"
                    | "index"
            ),
        "Недопустимый slug Релизов"
    );
    Ok(())
}

impl Endpoint {
    pub fn manifest(&self) -> String {
        format!("{}/{}/manifest.json", self.origin, self.slug)
    }

    fn parse(raw: &str) -> Result<Self> {
        let (origin, slug) = raw
            .strip_suffix("/manifest.json")
            .and_then(|s| s.rsplit_once('/'))
            .context("Ожидается https://сервер/приложение/manifest.json")?;
        validate_slug(slug)?;
        ensure!(!origin.ends_with('/'), "Лишний / в адресе манифеста");
        Ok(Self {
            origin: staging::https_origin(origin)?,
            slug: slug.into(),
        })
    }

    // The local package name is not necessarily the public application slug.
    pub fn resolve(project: &Project, supplied: Option<&str>) -> Result<Option<Self>> {
        if project.config.profile == Profile::NativeDesktop {
            ensure!(
                supplied.is_none(),
                "Адрес native-desktop закреплён в release/updates.toml"
            );
            validate_slug(&project.config.slug)?;
            return Ok(project.origin.as_ref().map(|origin| Self {
                origin: origin.clone(),
                slug: project.config.slug.clone(),
            }));
        }
        let identity = &project.identity;
        let (manifest, endpoint, prefix) = match project.config.profile {
            Profile::Standalone => (
                identity
                    .pointer("/updates/manifest_url")
                    .or_else(|| identity.get("manifest_url")),
                identity.pointer("/updates/descriptor_url"),
                "/api/v1/updates/standalone/",
            ),
            Profile::Tauri => (
                identity.pointer("/plugins/releases/manifestUrl"),
                identity.pointer("/plugins/updater/endpoints/0"),
                "/api/v1/updates/tauri/",
            ),
            Profile::NativeDesktop => unreachable!(),
        };
        let mut selected = None;
        for value in [
            supplied,
            project.config.manifest_url.as_deref(),
            manifest
                .map(|v| v.as_str().context("Адрес манифеста должен быть строкой"))
                .transpose()?,
        ]
        .into_iter()
        .flatten()
        {
            let parsed = Self::parse(value)?;
            ensure!(
                selected.as_ref().is_none_or(|s| *s == parsed),
                "Адрес манифеста не совпадает с настройками приложения"
            );
            selected = Some(parsed);
        }
        if let Some((origin, path)) = endpoint
            .and_then(|v| v.as_str())
            .and_then(|s| s.split_once(prefix))
        {
            let slug = path.split('/').next().unwrap();
            let parsed = Self::parse(&format!("{origin}/{slug}/manifest.json"))?;
            ensure!(
                selected.as_ref().is_none_or(|s| *s == parsed),
                "Манифест и адрес обновлений относятся к разным приложениям"
            );
            selected = Some(parsed);
        }
        Ok(selected)
    }
}
