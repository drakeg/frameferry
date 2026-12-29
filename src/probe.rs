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
    /// ffprobe index of the main picture stream (Cinematic clips carry extra video tracks).
    pub index: usize,
    /// Dolby Vision signalled by the codec tag (dvh1/dvhe/...) or a DOVI configuration record.
    pub dolby_vision: bool,
    pub dv_profile: Option<u64>,
    /// Video tracks besides the main one (Cinematic disparity/depth tracks).
    pub aux_video: usize,
    /// Length in seconds.
    pub duration: Option<f64>,
    /// Stored sideways: players turn it by a quarter, so width and height swap.
    pub turned: bool,
    /// Camcorder video made of half pictures (AVCHD 50i/60i); needs deinterlacing.
    pub interlaced: bool,
    /// Pixels that aren't square (1440x1080 camcorder video). `width` is already the shown one.
    pub stretched: bool,
}

impl VideoInfo {
    /// Filters that turn camcorder video into whole pictures with square pixels.
    pub fn cleanup(&self) -> Vec<String> {
        let mut f = vec![];
        if self.interlaced {
            f.push("bwdif=mode=send_frame:deint=interlaced".into());
        }
        if self.stretched {
            f.push("scale=trunc(iw*sar/2)*2:ih,setsar=1".into());
        }
        f
    }

    /// Width and height as shown, after rotation.
    pub fn display_size(&self) -> (u32, u32) {
        if self.turned {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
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
            index: 0,
            dolby_vision: false,
            dv_profile: None,
            aux_video: 0,
            duration: None,
            turned: false,
            interlaced: false,
            stretched: false,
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
    let streams: Vec<&Value> = data["streams"].as_array().into_iter().flatten().collect();
    info.has_audio = streams.iter().any(|s| s["codec_type"] == "audio");
    let videos: Vec<(usize, &Value)> = streams
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64() != Some(1)
        })
        .map(|(i, s)| (i, *s))
        .collect();
    let area = |s: &Value| s["width"].as_u64().unwrap_or(0) * s["height"].as_u64().unwrap_or(0);
    // The main picture is the largest video track; ties go to the first one.
    let Some(&(pos, s)) = videos
        .iter()
        .min_by_key(|(_, s)| std::cmp::Reverse(area(s)))
    else {
        return info;
    };
    info.aux_video = videos.len() - 1;
    info.index = s["index"].as_u64().map_or(pos, |i| i as usize);
    let seconds = |v: &Value| {
        v["duration"]
            .as_str()
            .and_then(|d| d.parse::<f64>().ok())
            .filter(|d| *d > 0.0)
    };
    info.duration = seconds(s).or_else(|| seconds(&data["format"]));
    info.width = s["width"].as_u64().unwrap_or(0) as u32;
    info.height = s["height"].as_u64().unwrap_or(0) as u32;
    info.interlaced = matches!(s["field_order"].as_str(), Some("tt" | "bb" | "tb" | "bt"));
    let sar = s["sample_aspect_ratio"]
        .as_str()
        .and_then(|r| r.split_once(':'))
        .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?))
        .filter(|r| r.is_finite() && *r > 0.0 && (r - 1.0).abs() > 0.01);
    if let Some(r) = sar {
        info.stretched = true;
        info.width = (f64::from(info.width) * r / 2.0) as u32 * 2;
    }
    info.turned = s["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|d| d["rotation"].as_f64())
        .is_some_and(|r| (r.abs() % 180.0 - 90.0).abs() < 45.0);
    let avg = parse_rate(s.get("avg_frame_rate"));
    let raw = parse_rate(s.get("r_frame_rate"));
    info.fps = standard_rate(avg.or(raw).unwrap_or(30.0));
    info.vfr = matches!((avg, raw), (Some(a), Some(r)) if (a - r).abs() / r > 0.01);
    info.hdr = matches!(
        s["color_transfer"].as_str(),
        Some("smpte2084" | "arib-std-b67")
    );
    let dovi = s["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| {
            d["side_data_type"]
                .as_str()
                .is_some_and(|t| t.contains("DOVI"))
        });
    info.dolby_vision = dovi.is_some()
        || matches!(
            s["codec_tag_string"].as_str(),
            Some("dvh1" | "dvhe" | "dva1" | "dvav")
        );
    info.dv_profile = dovi.and_then(|d| d["dv_profile"].as_u64());
    info
}

pub fn probe(path: &Path) -> Result<VideoInfo> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json"])
        .args(["-show_streams", "-show_format"])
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
    fn duration_from_stream_or_container() {
        let v = json!({"streams": [{"codec_type": "video", "duration": "2.5"}],
                       "format": {"duration": "9.0"}});
        assert_eq!(parse(&v).duration, Some(2.5));
        let v = json!({"streams": [{"codec_type": "video", "duration": "N/A"}],
                       "format": {"duration": "9.0"}});
        assert_eq!(parse(&v).duration, Some(9.0));
        assert_eq!(
            parse(&json!({"streams": [{"codec_type": "video"}]})).duration,
            None
        );
    }

    #[test]
    fn rotation_swaps_the_shown_size() {
        for (r, size) in [(-90, (1080, 1920)), (180, (1920, 1080)), (0, (1920, 1080))] {
            let i = parse(
                &json!({"streams": [{"codec_type": "video", "width": 1920, "height": 1080,
                "side_data_list": [{"side_data_type": "Display Matrix", "rotation": r}]}]}),
            );
            assert_eq!(i.display_size(), size, "{r}");
        }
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

    #[test]
    fn dolby_vision_fixture() {
        let v: Value =
            serde_json::from_str(include_str!("../tests/fixtures/iphone-dolby-vision.json"))
                .unwrap();
        let i = parse(&v);
        assert!(i.dolby_vision && i.hdr, "{i:?}");
        assert_eq!(i.dv_profile, Some(8));
        assert_eq!(
            (i.width, i.height, i.index, i.aux_video),
            (3840, 2160, 0, 0)
        );
        // tag alone (no side data) still counts
        let tagged = serde_json::json!({"streams": [
            {"index": 0, "codec_type": "video", "codec_tag_string": "dvh1", "width": 8, "height": 8}
        ]});
        assert!(parse(&tagged).dolby_vision);
    }

    #[test]
    fn cinematic_fixture_picks_main_track() {
        let v: Value =
            serde_json::from_str(include_str!("../tests/fixtures/iphone-cinematic.json")).unwrap();
        let i = parse(&v);
        assert_eq!((i.width, i.height), (1920, 1080));
        assert_eq!(i.index, 1, "disparity track is skipped");
        assert_eq!(i.aux_video, 1);
        assert!(i.dolby_vision && i.has_audio);
        assert_eq!(i.fps, Rate(30, 1));
    }
}
