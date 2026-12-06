//! Stable / beta update tracks: which one the user picked (persisted in the app config
//! directory), which feed each one reads, and which releases a check may offer.
//!
//! Feeds are not hard-coded. For each track the endpoint comes from, in order:
//! 1. the `KINGSCODE_UPDATE_ENDPOINT_STABLE` / `KINGSCODE_UPDATE_ENDPOINT_BETA` environment
//!    variable at run time (testing and managed installs),
//! 2. the same variable at build time (`option_env!`), which is how releases bake them in,
//! 3. for the stable track only, `plugins.updater.endpoints` in `tauri.conf.json`.
//!
//! A track with no endpoint reports a clear error instead of silently reading the other feed.
//! See `docs/desktop-updates.md` for what a release build must supply.

use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

pub const STABLE_ENDPOINT_ENV: &str = "KINGSCODE_UPDATE_ENDPOINT_STABLE";
pub const BETA_ENDPOINT_ENV: &str = "KINGSCODE_UPDATE_ENDPOINT_BETA";
const SETTINGS_FILE: &str = "update-channel.json";

/// Baked in at build time; `None` unless the variable was set when compiling.
const BUILD_STABLE_ENDPOINT: Option<&str> = option_env!("KINGSCODE_UPDATE_ENDPOINT_STABLE");
const BUILD_BETA_ENDPOINT: Option<&str> = option_env!("KINGSCODE_UPDATE_ENDPOINT_BETA");

/// An update track. The wire names match the web's `DesktopUpdateChannel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UpdateChannel {
    #[default]
    #[serde(rename = "stable")]
    Stable,
    #[serde(rename = "beta")]
    Beta,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            _ => None,
        }
    }

    /// The environment variable naming this track's feed.
    pub fn endpoint_env(self) -> &'static str {
        match self {
            Self::Stable => STABLE_ENDPOINT_ENV,
            Self::Beta => BETA_ENDPOINT_ENV,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Beta => "Beta",
        }
    }
}

/// What is persisted: the saved track and, after a guarded switch, the release it was checked
/// against (nothing older is offered).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelSettings {
    #[serde(default)]
    pub channel: UpdateChannel,
    #[serde(default)]
    pub minimum_version: Option<String>,
}

fn settings_path(dir: &Path) -> PathBuf {
    dir.join(SETTINGS_FILE)
}

/// Reads the saved settings. A missing or unreadable file means the track `build_version` belongs
/// to, so a beta build follows the Beta feed until someone picks a track.
pub fn load_settings(dir: &Path, build_version: &str) -> ChannelSettings {
    let unsaved = || ChannelSettings {
        channel: build_channel_of_version(build_version),
        minimum_version: None,
    };
    let raw = match std::fs::read_to_string(settings_path(dir)) {
        Ok(raw) => raw,
        Err(_) => return unsaved(),
    };
    match serde_json::from_str(&raw) {
        Ok(settings) => settings,
        Err(_) => unsaved(),
    }
}

/// Writes the settings atomically (temp file, then rename).
pub fn save_settings(dir: &Path, settings: &ChannelSettings) -> Result<(), String> {
    if let Err(error) = std::fs::create_dir_all(dir) {
        return Err(format!("Could not create the config directory: {error}"));
    }
    let json = match serde_json::to_string_pretty(settings) {
        Ok(json) => json,
        Err(error) => return Err(format!("Could not encode the update settings: {error}")),
    };
    let target = settings_path(dir);
    let temp = dir.join(format!("{SETTINGS_FILE}.tmp"));
    if let Err(error) = std::fs::write(&temp, json) {
        return Err(format!("Could not save the update track: {error}"));
    }
    match std::fs::rename(&temp, &target) {
        Ok(()) => Ok(()),
        Err(error) => Err(format!("Could not save the update track: {error}")),
    }
}

/// The track a build belongs to: beta builds carry a `beta` pre-release tag (`0.2.0-beta.3`).
pub fn build_channel_of_version(version: &str) -> UpdateChannel {
    match Version::parse(version) {
        Ok(parsed) if parsed.pre.as_str().to_ascii_lowercase().starts_with("beta") => {
            UpdateChannel::Beta
        }
        _ => UpdateChannel::Stable,
    }
}

/// Whether `candidate` may be offered to a build at `current`.
///
/// Normally only a newer release is. After a guarded switch (`minimum` set) from a build on the
/// other track, a release at least as new as the checked one is accepted even if it sorts below
/// the running build, since the tracks version independently.
pub fn accepts_release(
    current: &Version,
    candidate: &Version,
    selected: UpdateChannel,
    minimum: Option<&Version>,
) -> bool {
    if candidate > current {
        return true;
    }
    let Some(minimum) = minimum else {
        return false;
    };
    build_channel_of_version(&current.to_string()) != selected
        && candidate != current
        && candidate >= minimum
}

fn parse_endpoint(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Url::parse(trimmed).ok()
}

/// Picks the feed(s) for a track from the three sources, first one that is set wins.
pub fn resolve_endpoints(
    channel: UpdateChannel,
    runtime: Option<&str>,
    build_time: Option<&str>,
    config_endpoints: &[String],
) -> Vec<Url> {
    for candidate in [runtime, build_time].into_iter().flatten() {
        if let Some(url) = parse_endpoint(candidate) {
            return vec![url];
        }
    }
    if channel == UpdateChannel::Stable {
        return config_endpoints
            .iter()
            .filter_map(|raw| parse_endpoint(raw))
            .collect();
    }
    Vec::new()
}

/// The feeds for `channel` in this process.
pub fn endpoints_for(channel: UpdateChannel, config_endpoints: &[String]) -> Vec<Url> {
    let runtime = std::env::var(channel.endpoint_env()).ok();
    let build_time = match channel {
        UpdateChannel::Stable => BUILD_STABLE_ENDPOINT,
        UpdateChannel::Beta => BUILD_BETA_ENDPOINT,
    };
    resolve_endpoints(channel, runtime.as_deref(), build_time, config_endpoints)
}

/// Message shown when a track has no feed.
/// Shown when the track's feed answers but holds no release, e.g. before its first one ships.
pub fn no_release_message(channel: UpdateChannel) -> String {
    format!(
        "No {} release has been published yet. Check again later.",
        channel.label()
    )
}

pub fn missing_endpoint_message(channel: UpdateChannel) -> String {
    format!(
        "No update feed is configured for the {} track. Build KingsCode with {} set, or see docs/desktop-updates.md.",
        channel.label(),
        channel.endpoint_env()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(raw: &str) -> Version {
        match Version::parse(raw) {
            Ok(version) => version,
            Err(error) => panic!("bad test version {raw}: {error}"),
        }
    }

    #[test]
    fn channel_names_round_trip() {
        assert_eq!(UpdateChannel::parse("stable"), Some(UpdateChannel::Stable));
        assert_eq!(UpdateChannel::parse("beta"), Some(UpdateChannel::Beta));
        assert_eq!(UpdateChannel::parse("latest"), None);
        assert_eq!(UpdateChannel::parse("nightly"), None);
        assert_eq!(UpdateChannel::Beta.as_str(), "beta");
    }

    #[test]
    fn settings_persist_and_default_when_missing_or_corrupt() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        assert_eq!(
            load_settings(dir.path(), "0.1.0"),
            ChannelSettings::default()
        );

        let saved = ChannelSettings {
            channel: UpdateChannel::Beta,
            minimum_version: Some("0.3.0-beta.1".to_string()),
        };
        assert_eq!(save_settings(dir.path(), &saved), Ok(()));
        assert_eq!(load_settings(dir.path(), "0.1.0"), saved);

        assert!(std::fs::write(dir.path().join(SETTINGS_FILE), "{not json").is_ok());
        assert_eq!(
            load_settings(dir.path(), "0.1.0"),
            ChannelSettings::default()
        );
    }

    #[test]
    fn unsaved_track_follows_the_build() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let beta = ChannelSettings {
            channel: UpdateChannel::Beta,
            minimum_version: None,
        };
        assert_eq!(load_settings(dir.path(), "0.1.0-beta.2"), beta);
        assert!(std::fs::write(dir.path().join(SETTINGS_FILE), "{not json").is_ok());
        assert_eq!(load_settings(dir.path(), "0.1.0-beta.2"), beta);

        // A saved track wins over the build's own.
        let stable = ChannelSettings::default();
        assert_eq!(save_settings(dir.path(), &stable), Ok(()));
        assert_eq!(load_settings(dir.path(), "0.1.0-beta.2"), stable);
    }

    #[test]
    fn saved_file_uses_web_channel_names() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let saved = ChannelSettings {
            channel: UpdateChannel::Beta,
            minimum_version: None,
        };
        assert_eq!(save_settings(dir.path(), &saved), Ok(()));
        let raw = match std::fs::read_to_string(dir.path().join(SETTINGS_FILE)) {
            Ok(raw) => raw,
            Err(_) => String::new(),
        };
        assert!(raw.contains("\"channel\": \"beta\""), "{raw}");
        assert!(!dir.path().join("update-channel.json.tmp").exists());
    }

    #[test]
    fn build_channel_reads_the_prerelease_tag() {
        assert_eq!(build_channel_of_version("0.1.0"), UpdateChannel::Stable);
        assert_eq!(
            build_channel_of_version("0.2.0-beta.1"),
            UpdateChannel::Beta
        );
        assert_eq!(
            build_channel_of_version("0.2.0-BETA.12"),
            UpdateChannel::Beta
        );
        assert_eq!(
            build_channel_of_version("0.2.0-rc.1"),
            UpdateChannel::Stable
        );
        assert_eq!(build_channel_of_version("garbage"), UpdateChannel::Stable);
    }

    #[test]
    fn newer_releases_are_always_accepted_older_ones_only_after_a_guarded_switch() {
        let current = version("0.3.0-beta.5");
        let stable_older = version("0.2.4");
        let stable_min = version("0.2.4");

        // No guard: an older stable build is not offered.
        assert!(!accepts_release(
            &current,
            &stable_older,
            UpdateChannel::Stable,
            None
        ));
        // Guarded switch from beta to stable accepts the checked stable release.
        assert!(accepts_release(
            &current,
            &stable_older,
            UpdateChannel::Stable,
            Some(&stable_min)
        ));
        // ...but nothing older than the checked release.
        assert!(!accepts_release(
            &current,
            &version("0.2.3"),
            UpdateChannel::Stable,
            Some(&stable_min)
        ));
        // A build already on the selected track never downgrades, guard or not.
        assert!(!accepts_release(
            &version("0.2.5"),
            &version("0.2.4"),
            UpdateChannel::Stable,
            Some(&stable_min)
        ));
        assert!(accepts_release(
            &version("0.2.5"),
            &version("0.2.6"),
            UpdateChannel::Stable,
            None
        ));
    }

    #[test]
    fn endpoints_prefer_runtime_then_build_time_and_only_stable_uses_the_config() {
        let config = vec!["https://config.example/stable.json".to_string()];
        let urls = |channel, runtime, build| {
            resolve_endpoints(channel, runtime, build, &config)
                .iter()
                .map(Url::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            urls(
                UpdateChannel::Stable,
                Some("https://run.example/a.json"),
                Some("https://build.example/a.json")
            ),
            vec!["https://run.example/a.json"]
        );
        assert_eq!(
            urls(
                UpdateChannel::Stable,
                None,
                Some("https://build.example/a.json")
            ),
            vec!["https://build.example/a.json"]
        );
        assert_eq!(
            urls(UpdateChannel::Stable, Some("  "), None),
            vec!["https://config.example/stable.json"]
        );
        assert!(urls(UpdateChannel::Beta, None, None).is_empty());
        assert_eq!(
            urls(UpdateChannel::Beta, None, Some("https://b.example/b.json")),
            vec!["https://b.example/b.json"]
        );
    }

    #[test]
    fn missing_endpoint_message_names_the_variable() {
        let message = missing_endpoint_message(UpdateChannel::Beta);
        assert!(message.contains("Beta"));
        assert!(message.contains(BETA_ENDPOINT_ENV));
    }
}
