//! ffprobe wrapper: frame rate, HDR and VFR detection.

use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

/// Frame rate as a rational number, e.g. 30000/1001.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate(pub u32, pub u32);

impl Rate {
    pub fn as_f64(self) -> f64 {
        f64::from(self.0) / f64::from(self.1)
    }
}

impl std::fmt::Display for Rate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.0, self.1)
    }
}

const STANDARD_RATES: &[Rate] = &[
    Rate(24000, 1001),
    Rate(24, 1),
    Rate(25, 1),
    Rate(30000, 1001),
    Rate(30, 1),
    Rate(50, 1),
    Rate(60000, 1001),
    Rate(60, 1),
    Rate(120, 1),
    Rate(240, 1),
];

#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: Rate,
    pub hdr: bool,
    pub vfr: bool,
    pub has_audio: bool,
}

impl Default for VideoInfo {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            fps: Rate(30, 1),
            hdr: false,
            vfr: false,
            has_audio: false,
        }
    }
}

fn parse_rate(v: Option<&Value>) -> Option<f64> {
    let s = v?.as_str()?;
    let (n, d) = s.split_once('/').unwrap_or((s, "1"));
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    (n > 0.0 && d > 0.0).then_some(n / d)
}

/// Snap a measured rate to the nearest standard editor rate.
pub fn standard_rate(fps: f64) -> Rate {
    *STANDARD_RATES
        .iter()
        .min_by(|a, b| {
            (a.as_f64() - fps)
                .abs()
                .total_cmp(&(b.as_f64() - fps).abs())
        })
        .unwrap()
}

pub fn parse(data: &Value) -> VideoInfo {
    let mut info = VideoInfo::default();
    let mut seen_video = false;
    for s in data["streams"].as_array().into_iter().flatten() {
        match s["codec_type"].as_str() {
            Some("audio") => info.has_audio = true,
            Some("video")
                if !seen_video && s["disposition"]["attached_pic"].as_i64() != Some(1) =>
            {
                seen_video = true;
                info.width = s["width"].as_u64().unwrap_or(0) as u32;
                info.height = s["height"].as_u64().unwrap_or(0) as u32;
                let avg = parse_rate(s.get("avg_frame_rate"));
                let raw = parse_rate(s.get("r_frame_rate"));
                info.fps = standard_rate(avg.or(raw).unwrap_or(30.0));
                info.vfr = matches!((avg, raw), (Some(a), Some(r)) if (a - r).abs() / r > 0.01);
                info.hdr = matches!(
                    s["color_transfer"].as_str(),
                    Some("smpte2084" | "arib-std-b67")
                );
            }
            _ => {}
        }
    }
    info
}

pub fn probe(path: &Path) -> Result<VideoInfo> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_streams"])
        .arg(path)
        .output()
        .context("ffprobe not found; install ffmpeg (run `frameferry doctor`)")?;
    if !out.status.success() {
        bail!("ffprobe could not read {}", path.display());
    }
    Ok(parse(&serde_json::from_slice(&out.stdout)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hdr_vfr_audio() {
        let info = parse(&json!({"streams": [
            {"codec_type": "video", "width": 1920, "height": 1080, "avg_frame_rate": "2997/100",
             "r_frame_rate": "60/1", "color_transfer": "arib-std-b67"},
            {"codec_type": "audio"}
        ]}));
        assert_eq!(
            (info.width, info.hdr, info.vfr, info.has_audio),
            (1920, true, true, true)
        );
        assert_eq!(info.fps, Rate(30000, 1001));
    }

    #[test]
    fn skips_cover_art_and_snaps() {
        let info = parse(&json!({"streams": [
            {"codec_type": "video", "width": 10, "disposition": {"attached_pic": 1}},
            {"codec_type": "video", "width": 3840, "avg_frame_rate": "24/1", "r_frame_rate": "24/1"}
        ]}));
        assert_eq!(
            (info.width, info.fps, info.vfr, info.hdr),
            (3840, Rate(24, 1), false, false)
        );
        assert_eq!(standard_rate(59.94), Rate(60000, 1001));
    }
}
