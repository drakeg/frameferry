//! End-to-end tests against the built binary; video/image ones need ffmpeg on PATH.

use std::path::Path;
use std::process::{Command, Output};

fn ff(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_frameferry"))
        .args(args)
        .output()
        .unwrap()
}

fn has_ffmpeg() -> bool {
    Command::new("ffprobe")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn streams(path: &Path) -> serde_json::Value {
    let o = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_streams"])
        .arg(path)
        .output()
        .unwrap();
    serde_json::from_slice(&o.stdout).unwrap()
}

/// 2 s clip with audio and odd width, a stand-in for iPhone footage.
fn make_clip(path: &Path, hdr: bool) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=322x240:r=30:d=2",
        "-f",
        "lavfi",
        "-i",
        "sine=f=440:d=2",
        "-c:v",
        "libx264",
        "-pix_fmt",
    ]);
    if hdr {
        cmd.args([
            "yuv420p10le",
            "-color_trc",
            "arib-std-b67",
            "-color_primaries",
            "bt2020",
            "-colorspace",
            "bt2020nc",
        ]);
    } else {
        cmd.arg("yuv420p");
    }
    assert!(cmd
        .args(["-c:a", "aac", "-shortest"])
        .arg(path)
        .status()
        .unwrap()
        .success());
}

#[test]
fn presets_and_dry_run() {
    assert!(stdout(&ff(&["presets"])).contains("dnxhr"));
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("in")).unwrap();
    std::fs::write(d.path().join("in/x.png"), b"x").unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    let o = ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--dry-run",
    ]);
    assert!(o.status.success() && stdout(&o).contains("[Image]"));
    assert!(!out.join("x.jpg").exists());
}

#[test]
fn empty_missing_and_bad_preset() {
    let d = tempfile::tempdir().unwrap();
    let out = d.path().join("o");
    let o = ff(&[
        "convert",
        d.path().to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(1));
    let o = ff(&["convert", "/nope/nothing", "-o", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!ff(&["convert", "/tmp", "-o", "/tmp/x", "-p", "bogus"])
        .status
        .success());
}

#[test]
fn video_presets() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    for (preset, ext, codec, audio) in [
        ("editor", "mp4", "h264", "aac"),
        ("prores", "mov", "prores", "pcm_s16le"),
        ("dnxhr", "mov", "dnxhd", "pcm_s16le"),
    ] {
        let d = tempfile::tempdir().unwrap();
        let (src, out) = (d.path().join("in"), d.path().join("out"));
        std::fs::create_dir(&src).unwrap();
        make_clip(&src.join("IMG_0001.MOV"), preset == "editor");
        let o = ff(&[
            "convert",
            src.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "-p",
            preset,
        ]);
        assert!(
            o.status.success(),
            "{preset}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let s = streams(&out.join(format!("IMG_0001.{ext}")));
        let by_type = |t: &str| {
            s["streams"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["codec_type"] == t)
                .unwrap()
                .clone()
        };
        assert_eq!(by_type("video")["codec_name"], codec);
        assert_eq!(by_type("audio")["codec_name"], audio);
        assert_eq!(by_type("video")["width"].as_u64().unwrap() % 2, 0);
        let leftovers = std::fs::read_dir(&out)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".part"));
        assert!(!leftovers);
    }
}

#[test]
fn still_conversion_is_incremental() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=64x32",
            "-frames:v",
            "1"
        ])
        .arg(src.join("IMG_0002.png"))
        .status()
        .unwrap()
        .success());
    let args = [
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ];
    assert!(ff(&args).status.success());
    let jpg = std::fs::read(out.join("IMG_0002.jpg")).unwrap();
    assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
    assert!(stdout(&ff(&args)).contains("0 converted, 1 already done"));
}
