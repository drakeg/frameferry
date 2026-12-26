//! Free disk space: how much a run is likely to need compared with what is left.

use std::path::Path;

/// Rough size of a run's output and the space available for it, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub needed: u64,
    pub free: u64,
}

impl Space {
    pub fn is_short(self) -> bool {
        self.needed > self.free
    }
}

impl std::fmt::Display for Space {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "about {} needed, {} free",
            human(self.needed),
            human(self.free)
        )
    }
}

/// Space available to this user on the disk that holds `path` (which may not exist yet).
pub fn free_space(path: &Path) -> Option<u64> {
    let full = std::path::absolute(path).ok()?;
    let dir = full.ancestors().find(|p| p.exists())?;
    let s = rustix::fs::statvfs(dir).ok()?;
    Some(s.f_bavail.saturating_mul(s.f_frsize))
}

/// `1.5 GB`, in decimal units like Finder and most Linux file managers.
pub fn human(bytes: u64) -> String {
    let mut n = bytes as f64;
    let mut unit = "bytes";
    for u in ["KB", "MB", "GB", "TB", "PB"] {
        if n < 1000.0 {
            break;
        }
        n /= 1000.0;
        unit = u;
    }
    if unit == "bytes" || n >= 100.0 {
        format!("{n:.0} {unit}")
    } else {
        format!("{n:.1} {unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_free_space() {
        assert_eq!(human(999), "999 bytes");
        assert_eq!(human(1_500_000_000), "1.5 GB");
        assert_eq!(human(250_000_000), "250 MB");
        let d = tempfile::tempdir().unwrap();
        assert!(free_space(&d.path().join("not/made/yet")).unwrap() > 0);
        assert!(Space { needed: 2, free: 1 }.is_short());
        assert!(!Space { needed: 1, free: 1 }.is_short());
    }
}
