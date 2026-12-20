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

fn run_ok(cmd: &mut Command) {
    let o = cmd.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn video_stream(path: &Path) -> serde_json::Value {
    streams(path)["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["codec_type"] == "video")
        .unwrap()
        .clone()
}

fn has_audio(path: &Path) -> bool {
    streams(path)["streams"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["codec_type"] == "audio")
}

#[test]
fn slomo_keep_and_slow() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("in");
    std::fs::create_dir(&src).unwrap();
    run_ok(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=320x240:r=120:d=1",
                "-f",
                "lavfi",
                "-i",
                "sine=d=1",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(src.join("IMG_0003.MOV")),
    );
    for (mode, rate, audio) in [
        ("keep", "120/1", true),
        ("slow", "30/1", false),
        ("realtime", "60/1", true),
    ] {
        let out = d.path().join(mode);
        let o = ff(&[
            "convert",
            src.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--slomo",
            mode,
        ]);
        assert!(
            o.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let f = out.join("IMG_0003.mp4");
        let v = video_stream(&f);
        assert_eq!(v["r_frame_rate"], rate, "{mode}");
        assert_eq!(has_audio(&f), audio, "{mode}");
        if mode == "slow" {
            let frames: u64 = v["nb_frames"].as_str().unwrap().parse().unwrap();
            assert!(
                (115..=125).contains(&frames),
                "slow kept every frame: {frames}"
            );
        }
    }
}

#[test]
fn json_report() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    make_clip(&src.join("IMG_0004.MOV"), false);
    std::fs::write(src.join("broken.HEIC"), b"not really a heic").unwrap();
    let report = d.path().join("report.json");
    let args = [
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ];
    let o = ff(&[&args[..], &["--json", report.to_str().unwrap()]].concat());
    assert_eq!(o.status.code(), Some(1), "broken file makes the run fail");
    let r: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    assert_eq!(r["summary"]["converted"], 1);
    assert_eq!(r["summary"]["failed"], 1);
    assert_eq!(r["preset"], "editor");
    let files = r["files"].as_array().unwrap();
    let failed = files.iter().find(|f| f["status"] == "failed").unwrap();
    assert!(failed["src"].as_str().unwrap().ends_with("broken.HEIC"));
    assert!(failed["error"].as_str().is_some_and(|e| !e.is_empty()));
    // second run, report on stdout: the clip is skipped
    let o = ff(&[&args[..], &["--json", "-"]].concat());
    let r: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(r["summary"]["skipped"], 1);
    assert_eq!(r["summary"]["converted"], 0);
}

#[test]
fn metadata_survives_conversion() {
    let exiftool = Command::new("exiftool")
        .arg("-ver")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_ffmpeg() || !exiftool {
        eprintln!("skipping: ffmpeg/exiftool not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    let jpg = src.join("IMG_0005.jpg");
    run_ok(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=blue:s=64x48",
                "-frames:v",
                "1",
            ])
            .arg(&jpg),
    );
    run_ok(
        Command::new("exiftool")
            .args([
                "-q",
                "-overwrite_original",
                "-Make=Apple",
                "-Model=iPhone 17 Pro",
                "-GPSLatitude=35.5",
                "-GPSLatitudeRef=N",
                "-GPSLongitude=80.25",
                "-GPSLongitudeRef=W",
                "-DateTimeOriginal=2026:07:04 12:34:56",
            ])
            .arg(&jpg),
    );
    let mov = src.join("IMG_0006.MOV");
    make_clip(&mov, false);
    run_ok(
        Command::new("exiftool")
            .args([
                "-q",
                "-overwrite_original",
                "-Keys:Make=Apple",
                "-Keys:GPSCoordinates=35.5 N, 80.25 W",
            ])
            .arg(&mov),
    );
    // prores turns the JPEG into a TIFF and the MOV into ProRes, so both are real conversions
    let o = ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "-p",
        "prores",
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let tags = |p: &Path| {
        let o = Command::new("exiftool")
            .args([
                "-j",
                "-n",
                "-Make",
                "-GPSLatitude",
                "-GPSLongitude",
                "-DateTimeOriginal",
            ])
            .arg(p)
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()[0].clone()
    };
    let t = tags(&out.join("IMG_0005.tif"));
    assert_eq!(t["Make"], "Apple");
    assert_eq!(t["GPSLatitude"], 35.5);
    assert_eq!(t["DateTimeOriginal"], "2026:07:04 12:34:56");
    let v = tags(&out.join("IMG_0006.mov"));
    assert_eq!(v["Make"], "Apple", "{v}");
    assert!(
        (v["GPSLatitude"].as_f64().unwrap() - 35.5).abs() < 1e-6,
        "{v}"
    );
    // --no-metadata skips exiftool (sips may still keep EXIF on its own on macOS)
    let out2 = d.path().join("bare");
    assert!(ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out2.to_str().unwrap(),
        "-p",
        "prores",
        "--no-metadata"
    ])
    .status
    .success());
    assert!(out2.join("IMG_0005.tif").exists());
}
