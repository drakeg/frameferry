//! Optional hardware H.264 encoding. Software (libx264) is the default and always the fallback.

use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Encoder {
    /// libx264: best quality per megabyte
    #[default]
    Software,
    /// Fastest hardware encoder that works on this computer, else software
    Auto,
    /// Apple VideoToolbox (macOS)
    Videotoolbox,
    /// NVIDIA NVENC
    Nvenc,
    /// VAAPI: Intel/AMD on Linux
    Vaapi,
}

const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

impl Encoder {
    pub fn name(self) -> &'static str {
        match self {
            Encoder::Software => "software",
            Encoder::Auto => "auto",
            Encoder::Videotoolbox => "videotoolbox",
            Encoder::Nvenc => "nvenc",
            Encoder::Vaapi => "vaapi",
        }
    }

    /// Options that go before `-i`.
    pub fn input_args(self) -> &'static [&'static str] {
        match self {
            Encoder::Vaapi => &["-vaapi_device", VAAPI_DEVICE],
            _ => &[],
        }
    }

    /// Appended to the filter chain (VAAPI encodes from GPU memory).
    pub fn filter(self) -> Option<&'static str> {
        (self == Encoder::Vaapi).then_some("format=nv12,hwupload")
    }

    /// Replacement for a preset's libx264 arguments; `None` keeps them.
    pub fn video_args(self) -> Option<&'static [&'static str]> {
        match self {
            Encoder::Software | Encoder::Auto => None,
            Encoder::Videotoolbox => Some(&[
                "-c:v",
                "h264_videotoolbox",
                "-q:v",
                "65",
                "-profile:v",
                "high",
            ]),
            Encoder::Nvenc => Some(&[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p5",
                "-rc",
                "vbr",
                "-cq",
                "19",
                "-b:v",
                "0",
                "-profile:v",
                "high",
            ]),
            Encoder::Vaapi => Some(&["-c:v", "h264_vaapi", "-qp", "19", "-profile:v", "high"]),
        }
    }

    /// Being listed by ffmpeg doesn't mean the hardware is there, so encode a few frames for real.
    fn works(self) -> bool {
        let Some(args) = self.video_args() else {
            return true;
        };
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-nostdin", "-v", "error"])
            .args(self.input_args())
            .args(["-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=0.2"]);
        if let Some(f) = self.filter() {
            cmd.args(["-vf", f]);
        } else {
            cmd.args(["-pix_fmt", "yuv420p"]);
        }
        cmd.args(args)
            .args(["-f", "null", "-"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// The encoder to really use, plus a warning when the requested one isn't available.
    pub fn resolve(self) -> (Encoder, Option<String>) {
        match self {
            Encoder::Software => (self, None),
            Encoder::Auto => (detect(), None),
            e if e.works() => (e, None),
            e => (
                Encoder::Software,
                Some(format!(
                    "{} encoding is not available here; using software",
                    e.name()
                )),
            ),
        }
    }
}

/// Best working hardware encoder, or `Software`. Checked once per run.
pub fn detect() -> Encoder {
    static FOUND: OnceLock<Encoder> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let candidates: &[Encoder] = if cfg!(target_os = "macos") {
            &[Encoder::Videotoolbox]
        } else {
            &[Encoder::Nvenc, Encoder::Vaapi]
        };
        candidates
            .iter()
            .copied()
            .find(|e| e.works())
            .unwrap_or(Encoder::Software)
    })
}
