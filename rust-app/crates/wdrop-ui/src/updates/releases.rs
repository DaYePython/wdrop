use gpui_updater::{Error, Version, parse_tag};
use serde::Deserialize;
use std::time::Duration;

const PAGE_SIZE: usize = 100;

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    #[cfg(any(target_os = "macos", test))]
    #[serde(default)]
    assets: Vec<Asset>,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Deserialize)]
struct Asset {
    name: String,
}

pub(crate) struct ReleaseNotes {
    pub version: Version,
    pub body: String,
    #[cfg(any(target_os = "macos", test))]
    pub mac_tag: Option<String>,
}

impl ReleaseNotes {
    fn from_release(release: GitHubRelease, current: &Version) -> Option<Self> {
        if release.draft || release.prerelease {
            return None;
        }
        let version = parse_tag(&release.tag_name).ok()?;
        if !version.pre.is_empty() || version.cmp_precedence(current).is_le() {
            return None;
        }
        #[cfg(any(target_os = "macos", test))]
        let mac_tag = {
            let image = format!("wdrop-{version}.dmg");
            release
                .assets
                .iter()
                .any(|asset| asset.name == image)
                .then_some(release.tag_name)
        };
        Some(Self {
            version,
            body: release.body.unwrap_or_default(),
            #[cfg(any(target_os = "macos", test))]
            mac_tag,
        })
    }

    pub fn localized(&self, chinese: bool) -> Vec<&str> {
        let mut original = Vec::new();
        let mut translated = Vec::new();
        let mut fallback = Vec::new();
        let mut section = &mut original;
        for line in self.body.lines().map(str::trim) {
            match line {
                "" => continue,
                "---" => break,
                "### 简体中文" | "### English" => {
                    section = if (line == "### 简体中文") == chinese {
                        &mut translated
                    } else {
                        &mut fallback
                    };
                }
                _ => section.push(line),
            }
        }
        if !translated.is_empty() {
            translated
        } else if !fallback.is_empty() {
            fallback
        } else {
            original
        }
    }
}

pub(super) struct Catalog {
    pub entries: Vec<ReleaseNotes>,
    pub incomplete: bool,
}

impl Catalog {
    pub fn fetch(repository: &str, current: &Version) -> Result<Self, Error> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .https_only(true)
            .build()
            .into();
        Self::load(current, |page| {
            let url = format!(
                "https://api.github.com/repos/{repository}/releases?per_page={PAGE_SIZE}&page={page}"
            );
            agent
                .get(&url)
                .header("User-Agent", concat!("wdrop/", env!("CARGO_PKG_VERSION")))
                .header("Accept", "application/vnd.github+json")
                .call()
                .and_then(|mut response| response.body_mut().read_json())
                .map_err(|error| Error::Http(error.to_string()))
        })
    }

    fn load(
        current: &Version,
        mut read_page: impl FnMut(usize) -> Result<Vec<GitHubRelease>, Error>,
    ) -> Result<Self, Error> {
        let mut entries = Vec::new();
        let mut incomplete = false;
        for page in 1.. {
            let releases = match read_page(page) {
                Ok(releases) => releases,
                Err(error) if entries.is_empty() => return Err(error),
                Err(_) => {
                    incomplete = true;
                    break;
                }
            };
            let last_page = releases.len() < PAGE_SIZE;
            entries.extend(
                releases
                    .into_iter()
                    .filter_map(|release| ReleaseNotes::from_release(release, current)),
            );
            if last_page {
                break;
            }
        }
        sort_versions(&mut entries);
        Ok(Self {
            entries,
            incomplete,
        })
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn for_mac(mut self) -> Result<Option<(ReleaseNotes, Self)>, Error> {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.mac_tag.is_some())
        {
            let latest = self.entries.remove(index);
            self.entries.drain(..index);
            Ok(Some((latest, self)))
        } else if self.incomplete {
            Err(Error::Http("Incomplete release history".into()))
        } else {
            Ok(None)
        }
    }
}

pub(super) fn sort_versions(entries: &mut Vec<ReleaseNotes>) {
    entries.sort_by(|left, right| right.version.cmp_precedence(&left.version));
    entries.dedup_by(|left, right| left.version.cmp_precedence(&right.version).is_eq());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            body: None,
            assets: vec![Asset {
                name: format!("wdrop-{}.dmg", tag.trim_start_matches('v')),
            }],
        }
    }

    #[test]
    fn lists_all_newer_stable_versions_in_semver_order_across_pages() {
        let mut draft = release("v4.0.0");
        draft.draft = true;
        let mut preview = release("v3.0.0");
        preview.prerelease = true;
        let mut windows_only = release("v2.0.1");
        windows_only.assets.clear();
        let mut first = vec![
            release("ocr-v99.0.0"),
            release("v1.5.10"),
            release("1.5.9"),
            release("v1.5.8"),
            release("v1.5.7"),
            release("v2.1.0-beta.1"),
            release("invalid"),
            draft,
            preview,
            windows_only,
        ];
        first.resize_with(PAGE_SIZE, || release("1.5.9"));
        let mut pages = [first, vec![release("v2.0.0"), release("1.6.0")]].into_iter();
        let catalog = Catalog::load(&Version::new(1, 5, 8), |_| Ok(pages.next().unwrap())).unwrap();
        assert!(!catalog.incomplete);
        let (latest, history) = catalog.for_mac().unwrap().unwrap();
        assert_eq!(latest.mac_tag.as_deref(), Some("v2.0.0"));
        let versions: Vec<_> = history
            .entries
            .iter()
            .map(|entry| entry.version.to_string())
            .collect();
        assert_eq!(versions, ["1.6.0", "1.5.10", "1.5.9"]);
    }

    #[test]
    fn distinguishes_empty_feed_from_failure_and_keeps_partial_results() {
        let current = Version::new(1, 5, 2);
        let empty = Catalog::load(&current, |_| Ok(Vec::new())).unwrap();
        assert!(empty.for_mac().unwrap().is_none());
        assert!(Catalog::load(&current, |_| Err(Error::Http("429".into()))).is_err());
        let partial = Catalog::load(&current, |page| match page {
            1 => Ok((0..PAGE_SIZE).map(|_| release("v1.5.3")).collect()),
            _ => Err(Error::Http("timeout".into())),
        })
        .unwrap();
        let (latest, history) = partial.for_mac().unwrap().unwrap();
        assert_eq!(latest.version, Version::new(1, 5, 3));
        assert!(history.entries.is_empty());
        assert!(history.incomplete);
        assert!(latest.localized(true).is_empty());
    }

    #[test]
    fn selects_localized_headings_and_items_without_the_packaging_footer() {
        let mut notes =
            ReleaseNotes::from_release(release("v1.5.3"), &Version::new(1, 5, 2)).unwrap();
        notes.body = "### 简体中文\r\n\r\n#### 新增\r\n- 同步\r\n### English\n#### Added\n- Sync\n---\n- SHA256SUMS".into();
        assert_eq!(notes.localized(true), ["#### 新增", "- 同步"]);
        assert_eq!(notes.localized(false), ["#### Added", "- Sync"]);
        notes.body = "### English\n### 简体中文\n- 修复".into();
        assert_eq!(notes.localized(false), ["- 修复"]);
        notes.body = "Legacy notes\n---\n- Install".into();
        assert_eq!(notes.localized(true), ["Legacy notes"]);
    }
}
