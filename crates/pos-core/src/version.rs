use serde::{Deserialize, Serialize};

/// Canonical workspace version embedded at compile time.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Supported release lifecycle channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    Alpha,
    Beta,
    Stable,
}

impl ReleaseChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alpha => "alpha",
            Self::Beta => "beta",
            Self::Stable => "stable",
        }
    }
}

/// Detects the release channel from a semver version string.
pub fn detect_channel(version: &str) -> ReleaseChannel {
    let lower = version.trim_start_matches('v').to_ascii_lowercase();
    if lower.contains("-alpha") {
        ReleaseChannel::Alpha
    } else if lower.contains("-beta") {
        ReleaseChannel::Beta
    } else {
        ReleaseChannel::Stable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_all_release_channels() {
        assert_eq!(detect_channel("0.1.0-alpha.1"), ReleaseChannel::Alpha);
        assert_eq!(detect_channel("v0.1.0-beta.2"), ReleaseChannel::Beta);
        assert_eq!(detect_channel("1.0.0"), ReleaseChannel::Stable);
        assert_eq!(detect_channel(APP_VERSION), ReleaseChannel::Alpha);
    }
}
