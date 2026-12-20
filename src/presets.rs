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
    fn lookup() {
        assert_eq!(super::get("dnxhr").unwrap().video_ext, ".mov");
        assert!(super::get("nope").is_err());
    }
}
