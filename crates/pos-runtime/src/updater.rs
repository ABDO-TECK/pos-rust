use std::cmp::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const GITHUB_RELEASES_API: &str = "https://api.github.com/repos/ABDO-TECK/pos-rust/releases";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

/// Parses a semantic version string (with optional leading `v`).
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches('v');
    let (core, prerelease) = match trimmed.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string())),
        None => (trimmed, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let a_parts: Vec<&str> = a.split('.').collect();
    let b_parts: Vec<&str> = b.split('.').collect();
    for (ap, bp) in a_parts.iter().zip(b_parts.iter()) {
        let ord = match (ap.parse::<u64>(), bp.parse::<u64>()) {
            (Ok(an), Ok(bn)) => an.cmp(&bn),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => ap.cmp(bp),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a_parts.len().cmp(&b_parts.len())
}

pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let va = parse_semver(a)?;
    let vb = parse_semver(b)?;
    let core = (va.major, va.minor, va.patch).cmp(&(vb.major, vb.minor, vb.patch));
    if core != Ordering::Equal {
        return Some(core);
    }
    Some(match (&va.prerelease, &vb.prerelease) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(ap), Some(bp)) => compare_prerelease(ap, bp),
    })
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == Some(Ordering::Greater)
}

/// Filters releases by active channel. Both `stable` and `beta` remain permanently active:
/// - `stable`: only final releases without pre-release suffixes.
/// - `beta`: beta pre-releases and newer stable releases (never alpha).
pub fn version_matches_channel(version: &str, channel: &str) -> bool {
    match channel {
        "alpha" => true,
        "beta" => !version.contains("-alpha"),
        _ => !version.contains('-'),
    }
}

/// Normalizes an installed version's channel label to the active public channels.
pub fn normalized_installed_channel(version: &str) -> &'static str {
    if version.contains('-') {
        "beta"
    } else {
        "stable"
    }
}

pub fn verify_sha256_hex(bytes: &[u8], expected_hex: &str) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let actual = hex::encode(hasher.finalize());
    actual.eq_ignore_ascii_case(expected_hex.trim())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckSummary {
    pub status: String,
    pub has_update: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub channel: String,
    pub installed_channel: String,
    pub tag_name: Option<String>,
    pub released_at: Option<String>,
    pub update_type: String,
    pub download_url: Option<String>,
    pub delta_url: Option<String>,
    pub manifest_url: Option<String>,
    pub changelog: Vec<String>,
    pub updates_disabled: bool,
    pub updates_unreachable: bool,
    pub message: Option<String>,
    pub release_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: Option<String>,
    body: Option<String>,
    draft: Option<bool>,
    published_at: Option<String>,
    assets: Option<Vec<GhAsset>>,
}

/// Checks GitHub Releases for the latest version permitted by the configured channel.
pub async fn check_github_release(channel: &str, current_version: &str) -> UpdateCheckSummary {
    let installed_channel = normalized_installed_channel(current_version).to_string();
    let disabled = std::env::var("POS_UPDATES_DISABLED")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
        .unwrap_or(false);

    if disabled {
        return UpdateCheckSummary {
            status: "disabled".to_string(),
            has_update: false,
            current_version: current_version.to_string(),
            latest_version: None,
            channel: channel.to_string(),
            installed_channel,
            tag_name: None,
            released_at: None,
            update_type: "full".to_string(),
            download_url: None,
            delta_url: None,
            manifest_url: None,
            changelog: Vec::new(),
            updates_disabled: true,
            updates_unreachable: false,
            message: Some("تم تعطيل فحص التحديثات عبر إعدادات النظام.".to_string()),
            release_url: None,
        };
    }

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("pos-desktop-rust")
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return UpdateCheckSummary {
                status: "unreachable".to_string(),
                has_update: false,
                current_version: current_version.to_string(),
                latest_version: None,
                channel: channel.to_string(),
                installed_channel,
                tag_name: None,
                released_at: None,
                update_type: "full".to_string(),
                download_url: None,
                delta_url: None,
                manifest_url: None,
                changelog: Vec::new(),
                updates_disabled: false,
                updates_unreachable: true,
                message: Some(format!("تعذر تهيئة عميل التحديثات: {err}")),
                release_url: None,
            };
        }
    };

    let resp = match client.get(GITHUB_RELEASES_API).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            return UpdateCheckSummary {
                status: "unreachable".to_string(),
                has_update: false,
                current_version: current_version.to_string(),
                latest_version: None,
                channel: channel.to_string(),
                installed_channel,
                tag_name: None,
                released_at: None,
                update_type: "full".to_string(),
                download_url: None,
                delta_url: None,
                manifest_url: None,
                changelog: Vec::new(),
                updates_disabled: false,
                updates_unreachable: true,
                message: Some(format!("استجاب خادم التحديثات برمز HTTP {}", r.status())),
                release_url: None,
            };
        }
        Err(_) => {
            return UpdateCheckSummary {
                status: "unreachable".to_string(),
                has_update: false,
                current_version: current_version.to_string(),
                latest_version: None,
                channel: channel.to_string(),
                installed_channel,
                tag_name: None,
                released_at: None,
                update_type: "full".to_string(),
                download_url: None,
                delta_url: None,
                manifest_url: None,
                changelog: Vec::new(),
                updates_disabled: false,
                updates_unreachable: true,
                message: Some("تعذر الاتصال بخادم التحديثات على GitHub.".to_string()),
                release_url: None,
            };
        }
    };

    let releases: Vec<GhRelease> = resp.json().await.unwrap_or_default();
    let best = releases
        .into_iter()
        .filter(|r| !r.draft.unwrap_or(false))
        .map(|r| {
            let ver = r.tag_name.trim_start_matches('v').to_string();
            (ver, r)
        })
        .filter(|(ver, _)| version_matches_channel(ver, channel))
        .max_by(|(va, _), (vb, _)| compare_versions(va, vb).unwrap_or(Ordering::Equal));

    match best {
        Some((latest, rel)) => {
            let has_update = is_newer_version(&latest, current_version);
            let expected_delta =
                format!("POS-Desktop-Delta-{current_version}-to-{latest}-x64.xdelta");
            let mut download_url = None;
            let mut delta_url = None;
            let mut manifest_url = None;
            if let Some(assets) = rel.assets {
                for asset in assets {
                    if asset.name.starts_with("POS-Desktop-Setup-") && asset.name.ends_with(".exe")
                    {
                        download_url = Some(asset.browser_download_url.clone());
                    } else if asset.name == expected_delta {
                        delta_url = Some(asset.browser_download_url.clone());
                    } else if asset.name == "update-manifest.json" {
                        manifest_url = Some(asset.browser_download_url.clone());
                    }
                }
            }
            let update_type = if delta_url.is_some() {
                "delta".to_string()
            } else {
                "full".to_string()
            };
            let changelog = rel
                .body
                .unwrap_or_default()
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(20)
                .map(str::to_string)
                .collect();
            UpdateCheckSummary {
                status: if has_update {
                    "update_available".to_string()
                } else {
                    "up_to_date".to_string()
                },
                has_update,
                current_version: current_version.to_string(),
                latest_version: Some(latest),
                channel: channel.to_string(),
                installed_channel,
                tag_name: Some(rel.tag_name),
                released_at: rel.published_at,
                update_type,
                download_url,
                delta_url,
                manifest_url,
                changelog,
                updates_disabled: false,
                updates_unreachable: false,
                message: None,
                release_url: rel.html_url,
            }
        }
        None => UpdateCheckSummary {
            status: "up_to_date".to_string(),
            has_update: false,
            current_version: current_version.to_string(),
            latest_version: None,
            channel: channel.to_string(),
            installed_channel,
            tag_name: None,
            released_at: None,
            update_type: "full".to_string(),
            download_url: None,
            delta_url: None,
            manifest_url: None,
            changelog: Vec::new(),
            updates_disabled: false,
            updates_unreachable: false,
            message: Some(format!(
                "لا يوجد إصدار منشور حالياً على قناة {} بعد.",
                channel.to_uppercase()
            )),
            release_url: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_precedence_handles_alpha_beta_and_stable() {
        assert!(is_newer_version("0.1.0-beta.1", "0.1.0-alpha.8"));
        assert!(is_newer_version("0.1.0", "0.1.0-beta.2"));
        assert!(is_newer_version("1.0.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0-alpha.7", "0.1.0-alpha.8"));
    }

    #[test]
    fn channel_filter_keeps_beta_and_stable_permanently_active() {
        assert!(version_matches_channel("0.1.0-alpha.8", "alpha"));
        assert!(!version_matches_channel("0.1.0-alpha.8", "beta"));
        assert!(version_matches_channel("0.1.0-beta.1", "beta"));
        assert!(version_matches_channel("1.0.1-beta.1", "beta"));
        assert!(!version_matches_channel("0.1.0-beta.1", "stable"));
        assert!(version_matches_channel("1.0.0", "stable"));
        assert!(version_matches_channel("1.0.0", "beta"));
        assert_eq!(normalized_installed_channel("0.1.0-beta.4"), "beta");
        assert_eq!(normalized_installed_channel("1.0.0"), "stable");
    }

    #[test]
    fn verifies_sha256_checksum_hex() {
        let data = b"pos-rust-phase-8";
        let expected = hex::encode(Sha256::digest(data));
        assert!(verify_sha256_hex(data, &expected));
        assert!(!verify_sha256_hex(data, &"0".repeat(64)));
    }
}
