//! Get originals out of Apple Photos by asking Photos itself (AppleScript), so no Full Disk Access
//! is needed and videos arrive as the original .MOV/.MP4, never a JPEG preview.
//! The first use triggers macOS's "FrameFerry wants to control Photos" prompt.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPT: &str = r#"
on run argv
    set dest to (POSIX file (item 1 of argv)) as alias
    tell application "Photos"
        if (count of argv) is 1 then
            set theItems to selection
        else
            set theItems to {}
            repeat with i from 2 to count of argv
                set u to item i of argv
                try
                    set end of theItems to media item id u
                on error
                    set end of theItems to media item id (u & "/L0/001")
                end try
            end repeat
        end if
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

/// A fresh temp folder for one export.
pub fn temp_dest() -> Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%3f").to_string();
    let dest = std::env::temp_dir().join("frameferry-photos").join(stamp);
    std::fs::create_dir_all(&dest)?;
    Ok(dest)
}

/// Export originals of the given asset UUIDs into `dest`; empty `uuids` exports the current
/// selection in Photos. Returns the files written.
pub fn export_originals(uuids: &[String], dest: &Path) -> Result<Vec<PathBuf>> {
    if !cfg!(target_os = "macos") {
        bail!("exporting from Photos needs macOS");
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
