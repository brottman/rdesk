//! Release selection for the self-updater, shared by the app (which checks
//! from the UI) and the Windows service (which checks, downloads, and
//! applies updates itself as SYSTEM, with no elevation prompt).

use serde::Deserialize;

/// Installer asset prefix for this app (`<app>-<version>.exe`).
pub const APP_KEY: &str = "rdesk";

/// How much of a release body the update prompt shows.
const NOTES_LIMIT: usize = 4000;

/// One GitHub release, reduced to the fields the updater reads.
#[derive(Debug, Deserialize)]
pub struct Release {
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub body: Option<String>,
}

/// One uploaded release asset.
#[derive(Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    /// `sha256:<hex>` when GitHub computed one for the upload.
    #[serde(default)]
    pub digest: Option<String>,
}

/// An installer found in a release.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub version: String,
    pub file: String,
    pub download_url: String,
    /// Checksum reported by GitHub, or from a `.sha256` sidecar afterwards.
    pub sha256: Option<String>,
    pub notes: Option<String>,
}

/// Version in an `<app>-<version>.exe` name. Tauri's default
/// `<app>_4.0.2_x64-setup.exe` works too as long as the name starts with the app
/// key; only the leading dotted version is read and the rest is ignored.
pub fn installer_version(name: &str) -> Option<String> {
    let file = name.rsplit('/').next()?.rsplit('\\').next()?;
    let (stem, extension) = file.rsplit_once('.')?;
    if !extension.eq_ignore_ascii_case("exe") {
        return None;
    }
    if !stem.get(..APP_KEY.len())?.eq_ignore_ascii_case(APP_KEY) {
        return None;
    }

    // Require a separator, so a name like `<app>2-1.0.0.exe` is not read as version 2.
    let rest = &stem[APP_KEY.len()..];
    let rest = rest
        .strip_prefix('-')
        .or_else(|| rest.strip_prefix('_'))
        .or_else(|| rest.strip_prefix(' '))?;
    let version: String = rest
        .trim_start_matches(['v', 'V'])
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '.')
        .collect();
    let version = version.trim_end_matches('.').to_string();
    if !version.chars().any(|character| character.is_ascii_digit()) {
        return None;
    }

    Some(version)
}

/// `sha256:<hex>` from GitHub's asset digest, if it carries one.
pub fn digest_sha256(digest: Option<&str>) -> Option<String> {
    let value = digest?.trim();
    let hex = value.strip_prefix("sha256:").unwrap_or(value);
    (hex.len() == 64 && hex.chars().all(|character| character.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

/// Compare dotted versions numerically, so `4.0.10` is newer than `4.0.9`.
fn version_parts(version: &str) -> Vec<u64> {
    version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

/// Pad so `4.0` and `4.0.0` compare equal instead of by length.
fn version_key(version: &str) -> Vec<u64> {
    let mut parts = version_parts(version);
    parts.resize(parts.len().max(4), 0);
    parts
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    version_key(candidate) > version_key(current)
}

/// Highest published installer across the releases, if any. Drafts and
/// prereleases are skipped because a copy only moves forward to a build the
/// publisher called final.
pub fn best_candidate(releases: &[Release]) -> Option<Candidate> {
    releases
        .iter()
        .filter(|release| !release.draft && !release.prerelease)
        .flat_map(|release| {
            release.assets.iter().filter_map(|asset| {
                Some(Candidate {
                    version: installer_version(&asset.name)?,
                    file: asset.name.clone(),
                    download_url: asset.browser_download_url.clone(),
                    sha256: digest_sha256(asset.digest.as_deref()),
                    notes: release
                        .body
                        .as_deref()
                        .map(str::trim)
                        .filter(|body| !body.is_empty())
                        .map(|body| body.chars().take(NOTES_LIMIT).collect()),
                })
            })
        })
        .max_by(|left, right| version_key(&left.version).cmp(&version_key(&right.version)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, digest: Option<&str>) -> Asset {
        Asset {
            name: name.to_string(),
            browser_download_url: format!("https://example.invalid/{name}"),
            digest: digest.map(str::to_string),
        }
    }

    fn release(tag: &str, assets: Vec<Asset>) -> Release {
        Release {
            body: Some(format!("notes for {tag}")),
            draft: false,
            prerelease: false,
            assets,
        }
    }

    #[test]
    fn installer_versions_are_read_from_asset_names() {
        assert_eq!(
            installer_version("rdesk-0.3.18.exe").as_deref(),
            Some("0.3.18")
        );
        assert_eq!(
            installer_version("rdesk_0.3.18_x64-setup.exe").as_deref(),
            Some("0.3.18")
        );
        assert_eq!(
            installer_version("RDESK-1.2.3-x64.exe").as_deref(),
            Some("1.2.3")
        );
        // The app key needs a separator, and the file has to be an installer.
        assert_eq!(installer_version("rdesk2-1.0.0.exe"), None);
        assert_eq!(installer_version("rdesk-0.3.18.msi"), None);
        assert_eq!(installer_version("rdesk-0.3.18.exe.sha256"), None);
        assert_eq!(installer_version("rterminal-0.3.18.exe"), None);
        assert_eq!(installer_version("rdesk-.exe"), None);
    }

    #[test]
    fn newest_installer_wins_across_releases() {
        let releases = vec![
            release("v0.3.18", vec![asset("rdesk-0.3.18.exe", None)]),
            release("v0.3.9", vec![asset("rdesk-0.3.9.exe", None)]),
            release("v0.4.0", vec![asset("rdesk-0.4.0.exe", None)]),
        ];
        assert_eq!(
            best_candidate(&releases).map(|found| found.version),
            Some("0.4.0".to_string())
        );
    }

    #[test]
    fn drafts_prereleases_and_other_apps_are_skipped() {
        let mut draft = release("v9.9.9", vec![asset("rdesk-9.9.9.exe", None)]);
        draft.draft = true;
        let mut beta = release("v8.8.8", vec![asset("rdesk-8.8.8.exe", None)]);
        beta.prerelease = true;
        let releases = vec![
            draft,
            beta,
            release("v0.3.18", vec![asset("rdesk-0.3.18.exe", None)]),
            release("v0.3.17", vec![asset("rterminal-0.3.17.exe", None)]),
        ];
        assert_eq!(
            best_candidate(&releases).map(|found| found.version),
            Some("0.3.18".to_string())
        );
    }

    #[test]
    fn github_digest_is_used_when_present() {
        let hex = "a".repeat(64);
        let digest = format!("sha256:{hex}");
        assert_eq!(digest_sha256(Some(&digest)), Some(hex.clone()));
        assert_eq!(digest_sha256(Some(hex.as_str())), Some(hex.clone()));
        assert_eq!(digest_sha256(Some("md5:abc")), None);
        assert_eq!(digest_sha256(None), None);
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.3.18", "0.3.9"));
        assert!(is_newer("0.4", "0.3.18"));
        assert!(!is_newer("0.3.18", "0.3.18"));
        assert!(!is_newer("0.3.17", "0.3.18"));
    }

    #[test]
    fn release_notes_travel_with_the_candidate() {
        let releases = vec![release("v0.3.18", vec![asset("rdesk-0.3.18.exe", None)])];
        let found = best_candidate(&releases).expect("a candidate");
        assert_eq!(found.notes.as_deref(), Some("notes for v0.3.18"));
        assert_eq!(found.file, "rdesk-0.3.18.exe");
    }

    #[test]
    fn release_notes_are_bounded() {
        let mut long = release("v0.3.19", vec![asset("rdesk-0.3.19.exe", None)]);
        long.body = Some("x".repeat(NOTES_LIMIT * 2));
        let found = best_candidate(&[long]).expect("a candidate");
        assert_eq!(found.notes.map(|notes| notes.len()), Some(NOTES_LIMIT));
    }
}
