//! Get originals out of Apple Photos by asking Photos itself (AppleScript), so no Full Disk Access
//! is needed and videos arrive as the original .MOV/.MP4, never a JPEG preview.
//! The first use triggers macOS's "FrameFerry wants to control Photos" prompt.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const SCRIPT: &str = r#"
on run argv
    set dest to (POSIX file (item 1 of argv)) as alias
    tell application "Photos"
        set theItems to {}
        repeat with i from 2 to count of argv
            set u to item i of argv
            try
                set end of theItems to media item id u
            on error
                set end of theItems to media item id (u & "/L0/001")
            end try
        end repeat
        if (count of theItems) is 0 then error "Nothing selected in Photos."
        export theItems to dest with using originals
        return count of theItems
    end tell
end run
"#;

/// The Photos asset UUID a path inside a `.photoslibrary` belongs to, from its file name
/// (`originals/A/<UUID>.mov`, `resources/derivatives/A/<UUID>_1_105_c.jpeg`, ...).
pub fn asset_uuid(p: &Path) -> Option<String> {
    if !crate::sources::inside_photos_library(p) {
        return None;
    }
    let stem = p.file_stem()?.to_str()?;
    let id = stem.split('_').next()?;
    let ok = id.len() == 36
        && id.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    ok.then(|| id.to_ascii_uppercase())
}

fn exports_dir() -> PathBuf {
    std::env::temp_dir().join("frameferry-photos")
}

/// Delete exports from earlier sessions: these are FrameFerry's own temp copies, never the library.
pub fn remove_stale_exports() {
    remove_older_than(&exports_dir(), Duration::from_secs(24 * 3600));
}

pub(crate) fn remove_older_than(dir: &Path, age: Duration) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        // file_type() doesn't follow links, so only real folders made here are removed
        let old = e.file_type().is_ok_and(|t| t.is_dir())
            && e.metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|d| d > age));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// A fresh temp folder for one export.
pub fn temp_dest() -> Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%3f").to_string();
    let dest = exports_dir().join(stamp);
    std::fs::create_dir_all(&dest)?;
    Ok(dest)
}

/// Export originals of the given asset UUIDs into `dest`; empty `uuids` exports the current
/// selection in Photos. Returns the files written.
pub fn export_originals(uuids: &[String], dest: &Path) -> Result<Vec<PathBuf>> {
    if !cfg!(target_os = "macos") {
        bail!("exporting from Photos needs macOS");
    }
    let selected;
    let uuids = if uuids.is_empty() {
        selected = selected_ids()?;
        if selected.is_empty() {
            bail!("Nothing is selected in Photos. Select photos or videos there first.");
        }
        &selected[..]
    } else {
        uuids
    };
    let out = Command::new("osascript")
        .arg("-e")
        .arg(SCRIPT)
        .arg(dest)
        .args(uuids)
        .output()
        .context("running osascript")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("-1743") {
            bail!("macOS blocked FrameFerry from controlling Photos. Allow it in System Settings → Privacy & Security → Automation.");
        }
        bail!("Photos export failed: {}", err.trim());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(dest)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    Ok(files)
}

/// Ids of the items selected in Photos. Photos' selection references are tied to the album being
/// viewed and often can't be dereferenced, so read the ids from their printed form instead.
pub fn selected_ids() -> Result<Vec<String>> {
    let out = Command::new("osascript")
        .args(["-e", "tell application \"Photos\" to get selection"])
        .output()
        .context("running osascript")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("-1743") {
            bail!("macOS blocked FrameFerry from controlling Photos. Allow it in System Settings → Privacy & Security → Automation.");
        }
        bail!("Couldn't read the Photos selection: {}", err.trim());
    }
    Ok(parse_selection(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_selection(s: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for part in s.split("media item id ").skip(1) {
        let id: String = part
            .trim_start_matches('"')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '/')
            .collect();
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_selection_output() {
        let out =
            "media item id C1E607FC-8EFA-4BBE-96F0-D2C3E1BCCC96/L0/001 of album id 4DDE/L0/040, \
                   media item id \"AA11/L0/001\" of album id 4DDE/L0/040\n";
        assert_eq!(
            parse_selection(out),
            ["C1E607FC-8EFA-4BBE-96F0-D2C3E1BCCC96/L0/001", "AA11/L0/001"]
        );
        assert!(parse_selection("").is_empty());
    }

    #[test]
    fn stale_exports_are_removed() {
        let d = tempfile::tempdir().unwrap();
        let export = d.path().join("20260101");
        std::fs::create_dir(&export).unwrap();
        std::fs::write(export.join("a.mov"), b"x").unwrap();
        remove_older_than(d.path(), Duration::from_secs(3600));
        assert!(export.exists());
        std::thread::sleep(Duration::from_millis(30));
        remove_older_than(d.path(), Duration::from_millis(1));
        assert!(!export.exists());
    }

    #[test]
    fn uuid_from_library_paths() {
        let lib = "/Users/g/Pictures/Photos Library.photoslibrary";
        let u = "379E6F56-E83B-4614-A395-C58CCFF7A950";
        for p in [
            format!("{lib}/originals/3/{u}.mov"),
            format!(
                "{lib}/resources/derivatives/3/{}_1_105_c.jpeg",
                u.to_lowercase()
            ),
        ] {
            assert_eq!(asset_uuid(Path::new(&p)).as_deref(), Some(u), "{p}");
        }
        assert_eq!(asset_uuid(Path::new(&format!("/tmp/{u}.mov"))), None);
        assert_eq!(
            asset_uuid(Path::new(&format!("{lib}/database/Photos.sqlite"))),
            None
        );
    }
}
