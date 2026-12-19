//! The latest published release on GitHub, and the one file of it Glide installs from.

use crate::shell;
use crate::version::Version;
use serde::Deserialize;

/// Where releases are published.
pub const LATEST: &str = "https://api.github.com/repos/M0xoo/glide/releases/latest";
/// The asset that holds the app (the DMG is for people; the zip unpacks without mounting).
const ASSET: &str = "Glide.zip";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The release page ("What's new").
    pub page: String,
    pub zip_url: String,
    /// Bytes, as GitHub reports them.
    pub zip_size: u64,
    /// Lower-case hex SHA-256 of the zip, when GitHub reports it.
    pub zip_sha256: Option<String>,
}

#[derive(Deserialize)]
struct Raw {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// Read GitHub's "latest release" answer.
pub fn parse(json: &str) -> Result<Release, String> {
    let raw: Raw = serde_json::from_str(json).map_err(|e| format!("GitHub sent something unexpected ({e})"))?;
    if raw.draft || raw.prerelease {
        return Err("the latest release isn't final".into());
    }
    let version = Version::parse(&raw.tag_name).ok_or_else(|| format!("the release tag {:?} isn't a version", raw.tag_name))?;
    let asset = raw.assets.into_iter().find(|a| a.name == ASSET).ok_or_else(|| format!("release {version} has no {ASSET}"))?;
    let zip_sha256 = asset.digest.and_then(|d| d.strip_prefix("sha256:").map(str::to_ascii_lowercase));
    Ok(Release { version, page: raw.html_url, zip_url: asset.browser_download_url, zip_size: asset.size, zip_sha256 })
}

/// Ask GitHub for the latest release.
pub fn fetch(url: &str, user_agent: &str) -> Result<Release, String> {
    let out = shell::output(
        "/usr/bin/curl",
        &["-fsSL", "--max-time", "20", "-H", "Accept: application/vnd.github+json", "-A", user_agent, url],
    )
    .map_err(|e| format!("couldn't reach GitHub ({e})"))?;
    parse(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/M0xoo/glide/releases/tag/v0.2.0","draft":false,"prerelease":false,
      "assets":[{"name":"Glide.dmg","size":22271610,"digest":"sha256:2e05","browser_download_url":"https://x/Glide.dmg"},
                {"name":"Glide.zip","size":19790389,"digest":"sha256:ED5D","browser_download_url":"https://x/Glide.zip"}]}"#;

    #[test]
    fn picks_the_zip_with_its_checksum() {
        let r = parse(REAL).unwrap();
        assert_eq!(r.version.to_string(), "0.2.0");
        assert_eq!(r.zip_url, "https://x/Glide.zip");
        assert_eq!(r.zip_size, 19790389);
        assert_eq!(r.zip_sha256.as_deref(), Some("ed5d"));
        assert!(r.page.ends_with("/v0.2.0"));
    }

    #[test]
    fn a_release_without_the_zip_is_refused() {
        let json = r#"{"tag_name":"v0.3.0","html_url":"h","assets":[{"name":"Glide.dmg","browser_download_url":"d"}]}"#;
        assert!(parse(json).unwrap_err().contains("no Glide.zip"));
    }

    #[test]
    fn drafts_and_prereleases_are_refused() {
        let json = r#"{"tag_name":"v0.3.0","html_url":"h","prerelease":true,"assets":[]}"#;
        assert!(parse(json).is_err());
    }

    #[test]
    fn a_rate_limit_answer_is_an_error_not_a_panic() {
        assert!(parse(r#"{"message":"API rate limit exceeded"}"#).is_err());
    }
}
