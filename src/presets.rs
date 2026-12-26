//! Output presets tuned for common editors.
//!
//! Video always becomes constant frame rate: iPhone footage is variable frame rate,
//! which causes audio drift and stutter in most editors.

#[derive(Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub summary: &'static str,
    /// Container extension for video, e.g. ".mp4"; ignored when `copy_video`.
    pub video_ext: &'static str,
    pub video_args: &'static [&'static str],
    pub audio_args: &'static [&'static str],
    pub pix_fmt: Option<&'static str>,
    pub container_args: &'static [&'static str],
    /// Still-image extension; `None` copies stills unchanged.
    pub image_ext: Option<&'static str>,
    pub copy_video: bool,
    pub frame: Frame,
    /// Highest output frame rate; slo-mo clips above it are capped.
    pub max_fps: Option<u32>,
}

/// How the picture is fitted into the output frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// Keep the source size.
    Source,
    /// Shrink so the longer side is at most this many pixels; never enlarge.
    MaxSide(u32),
    /// Exactly this size: the whole picture, over a blurred copy of itself where it doesn't fill.
    Fill(u32, u32),
}

impl Frame {
    /// Output size for a `w` x `h` source.
    pub fn size(self, w: u32, h: u32) -> (u32, u32) {
        match self {
            Frame::Source => (w, h),
            Frame::MaxSide(m) => {
                let k = (f64::from(m) / f64::from(w.max(h).max(1))).min(1.0);
                ((f64::from(w) * k) as u32, (f64::from(h) * k) as u32)
            }
            Frame::Fill(w, h) => (w, h),
        }
    }

    /// ffmpeg filter chain; always ends in even dimensions.
    pub fn filter(self) -> String {
        match self {
            Frame::Source => "scale=trunc(iw/2)*2:trunc(ih/2)*2".into(),
            Frame::MaxSide(m) => {
                let k = format!("min(1\\,{m}/max(iw\\,ih))");
                format!("scale=trunc(iw*{k}/2)*2:trunc(ih*{k}/2)*2")
            }
            Frame::Fill(w, h) => format!(
                "split[a][b];[a]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},\
                 boxblur=24:2[bg];[b]scale={w}:{h}:force_original_aspect_ratio=decrease[fg];\
                 [bg][fg]overlay=(W-w)/2:(H-h)/2,setsar=1"
            ),
        }
    }
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "editor",
        summary: "H.264 MP4 + AAC, CFR, SDR; JPEG stills. Filmora, CapCut, iMovie, Premiere, Final Cut, Shotcut, Kdenlive.",
        video_ext: ".mp4",
        video_args: &["-c:v", "libx264", "-preset", "medium", "-crf", "18", "-profile:v", "high"],
        audio_args: &["-c:a", "aac", "-b:a", "256k", "-ar", "48000"],
        pix_fmt: Some("yuv420p"),
        container_args: &["-movflags", "+faststart+use_metadata_tags"],
        image_ext: Some(".jpg"),
        copy_video: false,
        frame: Frame::Source,
        max_fps: None,
    },
    Preset {
        name: "prores",
        summary: "ProRes 422 HQ MOV + PCM; TIFF stills. Final Cut / Premiere / Resolve on macOS.",
        video_ext: ".mov",
        video_args: &["-c:v", "prores_ks", "-profile:v", "3", "-vendor", "apl0"],
        audio_args: &["-c:a", "pcm_s16le", "-ar", "48000"],
        pix_fmt: Some("yuv422p10le"),
        container_args: &["-movflags", "use_metadata_tags"],
        image_ext: Some(".tif"),
        copy_video: false,
        frame: Frame::Source,
        max_fps: None,
    },
    Preset {
        name: "dnxhr",
        summary: "DNxHR HQ MOV + PCM; PNG stills. Needed for DaVinci Resolve (free) on Linux.",
        video_ext: ".mov",
        video_args: &["-c:v", "dnxhd", "-profile:v", "dnxhr_hq"],
        audio_args: &["-c:a", "pcm_s16le", "-ar", "48000"],
        pix_fmt: Some("yuv422p"),
        container_args: &["-movflags", "use_metadata_tags"],
        image_ext: Some(".png"),
        copy_video: false,
        frame: Frame::Source,
        max_fps: None,
    },
    Preset {
        name: "compat",
        summary: "Like editor, capped at 4K and 60 fps for lighter editors and older computers.",
        video_ext: ".mp4",
        video_args: &["-c:v", "libx264", "-preset", "medium", "-crf", "18", "-profile:v", "high"],
        audio_args: &["-c:a", "aac", "-b:a", "256k", "-ar", "48000"],
        pix_fmt: Some("yuv420p"),
        container_args: &["-movflags", "+faststart+use_metadata_tags"],
        image_ext: Some(".jpg"),
        copy_video: false,
        frame: Frame::MaxSide(3840),
        max_fps: Some(60),
    },
    Preset {
        name: "shorts",
        summary: "Vertical 1080x1920 H.264 for Shorts, Reels and TikTok; landscape clips get a blurred background.",
        video_ext: ".mp4",
        video_args: &["-c:v", "libx264", "-preset", "medium", "-crf", "18", "-profile:v", "high"],
        audio_args: &["-c:a", "aac", "-b:a", "256k", "-ar", "48000"],
        pix_fmt: Some("yuv420p"),
        container_args: &["-movflags", "+faststart+use_metadata_tags"],
        image_ext: Some(".jpg"),
        copy_video: false,
        frame: Frame::Fill(1080, 1920),
        max_fps: Some(60),
    },
    Preset {
        name: "original",
        summary: "Copy originals untouched (HEIC/HEVC). A plain import/backup.",
        video_ext: "",
        video_args: &[],
        audio_args: &[],
        pix_fmt: None,
        container_args: &[],
        image_ext: None,
        copy_video: true,
        frame: Frame::Source,
        max_fps: None,
    },
];

pub fn names() -> Vec<&'static str> {
    PRESETS.iter().map(|p| p.name).collect()
}

pub fn get(name: &str) -> anyhow::Result<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown preset {name:?}; choose from {}",
            names().join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn frame_sizes() {
        use super::Frame::*;
        assert_eq!(Source.size(322, 240), (322, 240));
        assert_eq!(MaxSide(960).size(3840, 2160), (960, 540));
        assert_eq!(MaxSide(960).size(640, 480), (640, 480));
        assert_eq!(Fill(1080, 1920).size(3840, 2160), (1080, 1920));
    }

    #[test]
    fn lookup() {
        assert_eq!(super::get("dnxhr").unwrap().video_ext, ".mov");
        assert!(super::get("nope").is_err());
    }
}
