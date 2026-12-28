//! Desktop app settings, remembered between launches as a small JSON file.

use crate::convert::SlowMo;
use crate::edit::Template;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub preset: String,
    pub out_dir: Option<PathBuf>,
    pub date_folders: bool,
    pub keep_hdr: bool,
    pub slomo: SlowMo,
    pub proxies: bool,
    pub hardware: bool,
    pub verify: bool,
    /// Output name template; empty keeps the original names.
    pub names: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preset: "editor".into(),
            out_dir: None,
            date_folders: false,
            keep_hdr: false,
            slomo: SlowMo::Keep,
            proxies: false,
            hardware: false,
            verify: false,
            names: String::new(),
        }
    }
}

/// `~/Library/Application Support/FrameFerry` on macOS, `$XDG_CONFIG_HOME/frameferry` on Linux.
pub fn default_path() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let dir = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support/FrameFerry")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| Some(home()?.join(".config")))?
            .join("frameferry")
    };
    Some(dir.join("settings.json"))
}

/// The desktop's own videos folder (`XDG_VIDEOS_DIR`), which has another name in many languages.
pub fn videos_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    parse_videos_dir(
        &std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?,
        &home,
    )
}

fn parse_videos_dir(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("XDG_VIDEOS_DIR="))?
        .trim_matches('"');
    let dir = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // a folder that was turned off points at the home folder itself
    (dir.is_absolute() && dir.components().ne(home.components())).then_some(dir)
}

impl Settings {
    /// Missing, damaged or unknown values fall back to the defaults.
    pub fn load(path: &Path) -> Self {
        let v: Value = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let flag = |k: &str| v[k].as_bool().unwrap_or(false);
        let d = Self::default();
        Self {
            preset: v["preset"]
                .as_str()
                .filter(|n| crate::presets::get(n).is_ok())
                .map_or(d.preset, Into::into),
            out_dir: v["out_dir"].as_str().map(PathBuf::from),
            date_folders: flag("date_folders"),
            keep_hdr: flag("keep_hdr"),
            slomo: match v["slomo"].as_str() {
                Some("slow") => SlowMo::Slow,
                Some("realtime") => SlowMo::Realtime,
                _ => SlowMo::Keep,
            },
            proxies: flag("proxies"),
            hardware: flag("hardware"),
            verify: flag("verify"),
            names: v["names"]
                .as_str()
                .filter(|t| Template::parse(t).is_ok())
                .unwrap_or_default()
                .into(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let v = json!({
            "preset": self.preset,
            "out_dir": self.out_dir.as_ref().and_then(|p| p.to_str()),
            "date_folders": self.date_folders,
            "keep_hdr": self.keep_hdr,
            "slomo": match self.slomo {
                SlowMo::Keep => "keep",
                SlowMo::Slow => "slow",
                SlowMo::Realtime => "realtime",
            },
            "proxies": self.proxies,
            "hardware": self.hardware,
            "verify": self.verify,
            "names": self.names,
        });
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, format!("{v:#}\n"))?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_folder_names() {
        let h = Path::new("/home/g");
        let get = |v: &str| parse_videos_dir(&format!("# x\nXDG_VIDEOS_DIR={v}\n"), h);
        assert_eq!(get("\"$HOME/Vidéos\""), Some("/home/g/Vidéos".into()));
        assert_eq!(get("\"/data/v\""), Some("/data/v".into()));
        assert_eq!(get("\"$HOME/\""), None);
        assert_eq!(parse_videos_dir("", h), None);
    }

    #[test]
    fn round_trip_and_bad_files() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/settings.json");
        assert_eq!(Settings::load(&p), Settings::default());
        let s = Settings {
            preset: "shorts".into(),
            out_dir: Some("/tmp/x".into()),
            slomo: SlowMo::Slow,
            proxies: true,
            verify: true,
            names: "{date}_{name}".into(),
            ..Default::default()
        };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);
        std::fs::write(&p, r#"{"preset":"gone","keep_hdr":"yes","names":"{oops}"}"#).unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        std::fs::write(&p, "not json").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
    }
}
