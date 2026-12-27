//! What to do with a clip besides converting it: in/out points, joining, and output names.

use anyhow::{bail, Context, Result};
use std::path::PathBuf;

/// The part of a clip to keep, in seconds from its start.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Trim {
    pub start: f64,
    /// `None` keeps everything up to the end.
    pub end: Option<f64>,
}

impl Trim {
    pub fn is_empty(self) -> bool {
        self.start <= 0.0 && self.end.is_none()
    }

    /// `5-12.5`, `1:05-` (to the end), `-0:30` (from the start).
    pub fn parse(s: &str) -> Result<Self> {
        let (a, b) = s
            .split_once('-')
            .with_context(|| format!("{s:?} should look like START-END, for example 0:05-1:20"))?;
        let time = |t: &str| {
            parse_time(t)
                .with_context(|| format!("{t:?} is not a time (use 12.5, 1:05 or 1:02:03)"))
        };
        let start = if a.trim().is_empty() { 0.0 } else { time(a)? };
        let end = if b.trim().is_empty() {
            None
        } else {
            Some(time(b)?)
        };
        if end.is_some_and(|e| e <= start) {
            bail!("{s:?} ends before it starts");
        }
        Ok(Self { start, end })
    }

    /// Length left of a clip that lasts `total` seconds.
    pub fn apply(self, total: Option<f64>) -> Result<Option<f64>> {
        let Some(total) = total else {
            return Ok(self.end.map(|e| e - self.start));
        };
        if self.start >= total {
            bail!(
                "the trim starts at {}, but the clip is only {} long",
                format_time(self.start),
                format_time(total)
            );
        }
        Ok(Some(self.end.unwrap_or(total).min(total) - self.start))
    }

    /// Stable text for the manifest key.
    pub fn key(self) -> String {
        let ms = |t: f64| (t * 1000.0).round() as u64;
        let end = self.end.map(|e| ms(e).to_string()).unwrap_or_default();
        format!("{}-{end}", ms(self.start))
    }
}

impl std::fmt::Display for Trim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let end = self.end.map_or("end".into(), format_time);
        write!(f, "{} to {end}", format_time(self.start))
    }
}

/// Seconds from `12.5`, `1:05.2` or `1:02:03`.
pub fn parse_time(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut total = 0.0;
    for (i, p) in parts.iter().enumerate() {
        // only digits and a dot: f64 also accepts "inf", "-1" and "1e9"
        let last = i + 1 == parts.len();
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit() || (last && c == '.')) {
            return None;
        }
        let n: f64 = p.parse().ok()?;
        if i > 0 && n >= 60.0 {
            return None;
        }
        total = total * 60.0 + n;
    }
    Some(total)
}

/// `1:05.2`, or `1:02:03` for an hour and more; tenths only when they matter.
pub fn format_time(t: f64) -> String {
    let tenths = (t.max(0.0) * 10.0).round() as u64;
    let (s, frac) = (tenths / 10, tenths % 10);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    let frac = if frac > 0 {
        format!(".{frac}")
    } else {
        String::new()
    };
    if h > 0 {
        format!("{h}:{m:02}:{s:02}{frac}")
    } else {
        format!("{m}:{s:02}{frac}")
    }
}

/// Clips to put one after another into a single video.
#[derive(Debug, Clone, PartialEq)]
pub struct Join {
    /// Output name without extension.
    pub name: String,
    pub clips: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Text(String),
    Name,
    Date,
    Time,
    Preset,
    /// Counter with at least this many digits.
    Counter(usize),
}

/// Output file names such as `{date}_{name}`, without the extension.
#[derive(Debug, Clone, PartialEq)]
pub struct Template(Vec<Piece>);

/// What a template can fill in for one file.
pub struct Values<'a> {
    pub name: &'a str,
    pub taken: chrono::NaiveDateTime,
    pub preset: &'a str,
}

/// Leaves room for `.part`, `_12` and the extension in the usual 255-byte limit.
const MAX_NAME: usize = 200;

impl Template {
    pub fn parse(s: &str) -> Result<Self> {
        let mut pieces = vec![];
        let mut rest = s.trim();
        if rest.is_empty() {
            bail!("the name is empty");
        }
        while !rest.is_empty() {
            let Some(open) = rest.find(['{', '}']) else {
                pieces.push(text(rest)?);
                break;
            };
            if open > 0 {
                pieces.push(text(&rest[..open])?);
            }
            let close = rest[open..]
                .find('}')
                .filter(|_| rest[open..].starts_with('{'))
                .with_context(|| format!("unmatched brace in {s:?}"))?;
            let token = &rest[open + 1..open + close];
            pieces.push(match token {
                "name" => Piece::Name,
                "date" => Piece::Date,
                "time" => Piece::Time,
                "preset" => Piece::Preset,
                "n" => Piece::Counter(3),
                _ => match token.strip_prefix("n:").map(str::parse) {
                    Some(Ok(w @ 1..=9)) => Piece::Counter(w),
                    _ => bail!(
                        "unknown {{{token}}}; use {{name}}, {{date}}, {{time}}, {{n}}, {{n:4}} or {{preset}}"
                    ),
                },
            });
            rest = &rest[open + close + 1..];
        }
        Ok(Self(pieces))
    }

    pub fn has_counter(&self) -> bool {
        self.0.iter().any(|p| matches!(p, Piece::Counter(_)))
    }

    pub fn render(&self, v: &Values, n: usize) -> String {
        let mut s = String::new();
        for p in &self.0 {
            match p {
                Piece::Text(t) => s += t,
                Piece::Name => s += v.name,
                Piece::Date => s += &v.taken.format("%Y-%m-%d").to_string(),
                Piece::Time => s += &v.taken.format("%H%M%S").to_string(),
                Piece::Preset => s += v.preset,
                Piece::Counter(w) => s += &format!("{n:0w$}", w = *w),
            }
        }
        clean_name(&s)
    }
}

fn text(s: &str) -> Result<Piece> {
    if let Some(c) = s.chars().find(|c| "/\\:".contains(*c) || c.is_control()) {
        bail!("names can't contain {c:?}");
    }
    Ok(Piece::Text(s.into()))
}

/// Never hidden, empty, a path, or too long for a file system.
pub fn clean_name(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if "/\\:".contains(c) || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim().trim_start_matches('.');
    let mut end = s.len().min(MAX_NAME);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    match s[..end].trim_end() {
        "" => "file".into(),
        s => s.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        for (s, t) in [("12.5", 12.5), ("1:05.2", 65.2), ("1:02:03", 3723.0)] {
            assert!((parse_time(s).unwrap() - t).abs() < 1e-9, "{s}");
            assert!((parse_time(&format_time(t)).unwrap() - t).abs() < 1e-9);
        }
        for s in [
            "", "abc", "1:75", "-3", "inf", "1:2:3:4", "1.5:10", "1e3", ".",
        ] {
            assert_eq!(parse_time(s), None, "{s}");
        }
        assert_eq!(format_time(59.96), "1:00");
    }

    #[test]
    fn trims() {
        let t = Trim::parse("0:05-1:20").unwrap();
        assert_eq!((t.start, t.end), (5.0, Some(80.0)));
        assert_eq!(t.apply(Some(60.0)).unwrap(), Some(55.0));
        assert!(t.apply(Some(4.0)).is_err());
        assert_eq!(Trim::parse("-10").unwrap().apply(None).unwrap(), Some(10.0));
        assert_eq!(Trim::parse("3-").unwrap().key(), "3000-");
        assert!(Trim::parse("-").unwrap().is_empty());
        for s in ["5", "9-3", "4-4", "x-3"] {
            assert!(Trim::parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn templates() {
        let v = Values {
            name: "IMG_0001",
            taken: chrono::NaiveDate::from_ymd_opt(2026, 12, 5)
                .unwrap()
                .and_hms_opt(9, 7, 3)
                .unwrap(),
            preset: "editor",
        };
        let r = |t: &str| Template::parse(t).unwrap().render(&v, 7);
        assert_eq!(r("{date}_{name}"), "2026-12-05_IMG_0001");
        assert_eq!(r("Florida {n}"), "Florida 007");
        assert_eq!(r("{time}-{n:2}-{preset}"), "090703-07-editor");
        assert_eq!(r("..hidden"), "hidden");
        assert_eq!(r("..."), "file");
        assert_eq!(r(&"é".repeat(300)).len(), MAX_NAME);
        assert!(Template::parse("{n}").unwrap().has_counter());
        for t in [
            "", " ", "a/b", "..\\x", "{nam}", "{name", "a}b", "{n:0}", "{n:x}",
        ] {
            assert!(Template::parse(t).is_err(), "{t}");
        }
        assert_eq!(clean_name("../../etc"), "-..-etc");
    }
}
