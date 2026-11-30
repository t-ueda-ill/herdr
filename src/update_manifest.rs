//! The release manifest contract shared by `herdr update` and the desktop
//! client.
//!
//! `distribution/latest.json` describes the server binaries under `assets`
//! and the desktop client under `client_assets`. Everything here except
//! [`fetch_json`] and [`download_verified`] is pure, so both consumers test
//! their choices from JSON strings.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Deserialize;

// The fork has no website; the release workflow commits latest.json to master, so read it from raw GitHub.
pub const STABLE_MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/t-ueda-ill/herdr/master/distribution/latest.json";

/// Parsed semver version for comparison.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.strip_prefix('v').unwrap_or(s);
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() != 3 {
            return None;
        }
        Some(Self {
            major: parts[0].parse().ok()?,
            minor: parts[1].parse().ok()?,
            patch: parts[2].parse().ok()?,
        })
    }

    /// The version of this build. The desktop client is released under the
    /// same tag as the server, so it shares this version.
    pub fn current() -> Self {
        Self::parse(crate::build_info::BASE_VERSION).expect("invalid CARGO_PKG_VERSION")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

pub(crate) fn platform_target() -> (&'static str, &'static str) {
    let os = if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "unknown"
    };

    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "unknown"
    };

    (os, arch)
}

/// The manifest key for this build's platform, such as `windows-x86_64`.
pub fn platform_key() -> String {
    let (os, arch) = platform_target();
    format!("{os}-{arch}")
}

/// The part of the manifest the desktop client reads.
#[derive(Debug, Deserialize)]
pub struct ClientManifest {
    version: String,
    protocol: Option<u32>,
    notes: String,
    #[serde(default)]
    client_assets: BTreeMap<String, String>,
    #[serde(default)]
    client_sha256: BTreeMap<String, String>,
}

/// A newer desktop client this platform can install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientRelease {
    pub version: Version,
    /// The server protocol the release speaks, when the manifest says.
    pub protocol: Option<u32>,
    pub url: String,
    pub sha256: String,
    pub notes: String,
}

/// The newer client release for `platform`, or `None` when this build is
/// current or the release ships no client for `platform`.
pub fn client_release(
    manifest: &ClientManifest,
    current: &Version,
    platform: &str,
) -> Result<Option<ClientRelease>, String> {
    let latest = Version::parse(&manifest.version)
        .ok_or_else(|| format!("invalid version in update manifest: {}", manifest.version))?;
    if latest <= *current {
        return Ok(None);
    }
    // Why not an error: releases before the client was published, and
    // platforms it is not built for, simply have nothing to offer.
    let Some(url) = manifest
        .client_assets
        .get(platform)
        .map(|url| url.trim())
        .filter(|url| !url.is_empty())
    else {
        return Ok(None);
    };
    let sha256 = manifest
        .client_sha256
        .get(platform)
        .map(|sha| sha.trim())
        .filter(|sha| !sha.is_empty())
        .ok_or_else(|| format!("update manifest client asset {platform} has no SHA-256"))?;
    Ok(Some(ClientRelease {
        version: latest,
        protocol: manifest.protocol,
        url: url.to_owned(),
        sha256: sha256.to_owned(),
        notes: manifest.notes.trim().to_owned(),
    }))
}

/// Fetches the stable manifest and picks the client release for this
/// platform.
pub fn fetch_client_release(current: &Version) -> Result<Option<ClientRelease>, String> {
    fetch_client_release_from(STABLE_MANIFEST_URL, current)
}

/// Like [`fetch_client_release`] from another manifest, such as a
/// `file://` one when trying a release before it is published.
pub fn fetch_client_release_from(
    url: &str,
    current: &Version,
) -> Result<Option<ClientRelease>, String> {
    let manifest: ClientManifest = fetch_json(url)?;
    client_release(&manifest, current, &platform_key())
}

pub(crate) fn fetch_json<T>(url: &str) -> Result<T, String>
where
    T: serde::de::DeserializeOwned,
{
    let output = crate::noninteractive_process::curl_command()
        .args([
            "-sfL",
            "--retry",
            "3",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            url,
        ])
        .output()
        .map_err(|e| format!("curl failed: {e}"))?;

    if !output.status.success() {
        return Err("failed to fetch update manifest".into());
    }

    serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("failed to parse update manifest JSON: {e}"))
}

/// Downloads `url` to `dest` and keeps it only when its SHA-256 matches.
pub fn download_verified(url: &str, sha256: &str, dest: &Path) -> Result<(), String> {
    let status = crate::noninteractive_process::curl_command()
        .args(["-sfL", "--connect-timeout", "10", "--max-time", "300", "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .map_err(|e| format!("download failed: {e}"))?;
    if !status.success() {
        let _ = fs::remove_file(dest);
        return Err("download failed".into());
    }
    if let Err(e) = crate::checksum::verify_sha256(dest, sha256) {
        let _ = fs::remove_file(dest);
        return Err(format!(
            "downloaded update checksum verification failed: {e}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "f698bcb4dc85029d26fdc4e70f4963d9cda4699724b8f5ef23056fe0bbeef950";

    fn manifest(json: &str) -> ClientManifest {
        serde_json::from_str(json).expect("test manifest parses")
    }

    fn v(s: &str) -> Version {
        Version::parse(s).expect("test version parses")
    }

    fn with_client(version: &str) -> ClientManifest {
        manifest(&format!(
            r#"{{
                "version": "{version}",
                "protocol": 23,
                "notes": "  ## What's Changed\n* one  ",
                "assets": {{ "windows-x86_64": "https://example.invalid/herdr.zip" }},
                "client_assets": {{ "windows-x86_64": "https://example.invalid/herdr-gpui-windows-x86_64.zip" }},
                "client_sha256": {{ "windows-x86_64": "{SHA}" }}
            }}"#
        ))
    }

    #[test]
    fn a_newer_release_with_a_client_for_the_platform_is_offered() {
        let release = client_release(&with_client("0.9.518"), &v("0.9.517"), "windows-x86_64")
            .expect("manifest is valid")
            .expect("a newer client is offered");

        assert_eq!(release.version, v("0.9.518"));
        assert_eq!(release.protocol, Some(23));
        assert_eq!(
            release.url,
            "https://example.invalid/herdr-gpui-windows-x86_64.zip"
        );
        assert_eq!(release.sha256, SHA);
        assert_eq!(release.notes, "## What's Changed\n* one");
    }

    #[test]
    fn the_same_or_an_older_release_offers_nothing() {
        for current in ["0.9.518", "0.9.519", "1.0.0"] {
            assert_eq!(
                client_release(&with_client("0.9.518"), &v(current), "windows-x86_64"),
                Ok(None),
                "current {current}"
            );
        }
    }

    #[test]
    fn a_platform_without_a_client_asset_offers_nothing() {
        assert_eq!(
            client_release(&with_client("0.9.518"), &v("0.9.517"), "linux-x86_64"),
            Ok(None)
        );
    }

    #[test]
    fn a_manifest_from_before_client_assets_offers_nothing() {
        let old = manifest(
            r#"{
                "version": "0.9.518",
                "protocol": 22,
                "notes": "n",
                "assets": { "windows-x86_64": "https://example.invalid/herdr.zip" },
                "sha256": { "windows-x86_64": "x" }
            }"#,
        );
        assert_eq!(
            client_release(&old, &v("0.9.517"), "windows-x86_64"),
            Ok(None)
        );
    }

    #[test]
    fn a_client_asset_without_a_checksum_is_refused() {
        let unsigned = manifest(
            r#"{
                "version": "0.9.518",
                "notes": "n",
                "client_assets": { "windows-x86_64": "https://example.invalid/g.zip" },
                "client_sha256": { "windows-x86_64": "  " }
            }"#,
        );
        let err = client_release(&unsigned, &v("0.9.517"), "windows-x86_64")
            .expect_err("an unchecked download is never offered");
        assert!(err.contains("SHA-256"), "{err}");
    }

    #[test]
    fn an_invalid_manifest_version_is_an_error() {
        let bad = manifest(r#"{ "version": "latest", "notes": "n" }"#);
        assert!(client_release(&bad, &v("0.9.517"), "windows-x86_64").is_err());
    }

    #[test]
    fn the_published_manifest_parses_as_a_client_manifest() {
        let json = include_str!("../distribution/latest.json");
        let published: ClientManifest =
            serde_json::from_str(json).expect("latest.json matches the client schema");
        assert!(Version::parse(&published.version).is_some());
    }

    #[test]
    fn the_platform_key_names_os_and_arch() {
        let key = platform_key();
        let (os, arch) = key.split_once('-').expect("key is os-arch");
        assert_ne!(os, "unknown");
        assert_ne!(arch, "unknown");
    }

    #[test]
    fn versions_compare_by_number_and_accept_a_v_prefix() {
        assert!(v("v0.10.0") > v("0.9.517"));
        assert_eq!(Version::parse("0.9"), None);
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
    }
}
