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
        // setparams tags the frames; newer ffmpeg ignores -color_trc alone on lavfi input
        cmd.args([
            "yuv420p10le",
            "-vf",
            "setparams=color_trc=arib-std-b67:color_primaries=bt2020:colorspace=bt2020nc",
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
    if hdr {
        assert_eq!(video_stream(path)["color_transfer"], "arib-std-b67");
    }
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

fn tool_ok(tool: &str, arg: &str) -> bool {
    Command::new(tool)
        .arg(arg)
        .output()
        .is_ok_and(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty())
}

fn report(o: &Output) -> serde_json::Value {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn device_from_mounted_folder() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (mnt, out) = (d.path().join("iphone"), d.path().join("out"));
    let roll = mnt.join("DCIM/100APPLE");
    std::fs::create_dir_all(&roll).unwrap();
    std::fs::create_dir_all(mnt.join("iTunes_Control")).unwrap();
    std::fs::write(mnt.join("iTunes_Control/db"), b"x").unwrap();
    make_clip(&roll.join("IMG_0100.MOV"), false);
    std::fs::write(roll.join("IMG_0100.AAE"), b"<plist/>").unwrap();
    let args = [
        "device",
        "--mount",
        mnt.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--json",
        "-",
    ];
    let o = ff(&args);
    let r = report(&o);
    assert_eq!(r["summary"]["converted"], 1, "{r}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("staged 1 new file"));
    assert!(out
        .join(".frameferry/staging/100APPLE/IMG_0100.MOV")
        .exists());
    assert!(out.join("100APPLE/IMG_0100.mp4").exists());
    assert!(roll.join("IMG_0100.MOV").exists(), "device files untouched");
    let o = ff(&args);
    let r = report(&o);
    assert_eq!(r["summary"]["skipped"], 1);
    assert!(String::from_utf8_lossy(&o.stderr).contains("staged 0 new file"));
    let o = ff(&[
        "device",
        "--mount",
        "/no/such/mount",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("mount point not found"));
}

#[test]
fn cinematic_clip_keeps_main_track() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    let clip = src.join("IMG_0200.MOV");
    // stand-in for a Cinematic clip: a small grey "disparity" track first, then the picture
    run_ok(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=gray:s=160x90:r=30:d=2",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=322x240:r=30:d=2",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=2",
                "-map",
                "0:v",
                "-map",
                "1:v",
                "-map",
                "2:a",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&clip),
    );
    let o = ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let dst = out.join("IMG_0200.mp4");
    let v = video_stream(&dst);
    assert_eq!(
        (v["width"].as_u64(), v["height"].as_u64()),
        (Some(322), Some(240))
    );
    let videos = streams(&dst)["streams"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["codec_type"] == "video")
        .count();
    assert_eq!(videos, 1);
    assert!(has_audio(&dst));
}

#[test]
fn dolby_vision_clip_warns() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    let clip = src.join("IMG_0300.MOV");
    // HEVC with a dvh1 sample entry, as iPhone Dolby Vision clips have. ffmpeg's muxer refuses
    // to write that tag (and cannot synthesize an RPU), so write hvc1 and patch the fourcc.
    let hevc = d.path().join("hevc.mov");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=320x240:r=30:d=1",
            "-c:v",
            "libx265",
            "-x265-params",
            "log-level=error",
            "-pix_fmt",
            "yuv420p10le",
            "-vf",
            "setparams=color_trc=arib-std-b67:color_primaries=bt2020:colorspace=bt2020nc",
            "-color_trc",
            "arib-std-b67",
            "-color_primaries",
            "bt2020",
            "-colorspace",
            "bt2020nc",
            "-tag:v",
            "hvc1",
        ])
        .arg(&hevc)
        .output()
        .is_ok_and(|o| o.status.success());
    if !made {
        eprintln!("skipping: this ffmpeg has no libx265");
        return;
    }
    let mut bytes = std::fs::read(&hevc).unwrap();
    let stsd = bytes.windows(4).position(|w| w == b"stsd").unwrap();
    let entry = stsd + bytes[stsd..].windows(4).position(|w| w == b"hvc1").unwrap();
    bytes[entry..entry + 4].copy_from_slice(b"dvh1");
    std::fs::write(&clip, bytes).unwrap();
    assert_eq!(video_stream(&clip)["codec_tag_string"], "dvh1");
    let r = report(&ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--json",
        "-",
    ]));
    assert_eq!(r["summary"]["converted"], 1);
    let w = r["files"][0]["warning"].as_str().unwrap_or_default();
    assert!(
        w.contains("Dolby Vision") && w.contains("tone-mapped"),
        "{w}"
    );
    let v = video_stream(&out.join("IMG_0300.mp4"));
    assert_ne!(v["color_transfer"], "arib-std-b67", "tone-mapped to SDR");
    // original keeps the file as-is, so no warning
    let r = report(&ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        d.path().join("orig").to_str().unwrap(),
        "-p",
        "original",
        "--json",
        "-",
    ]));
    assert!(r["files"][0]["warning"].is_null());
}

/// Linux still path: heif-convert (libheif) + exiftool must keep GPS/camera/date tags.
#[test]
fn heif_convert_keeps_metadata() {
    if cfg!(target_os = "macos") {
        eprintln!("skipping: macOS converts stills with sips");
        return;
    }
    if !has_ffmpeg()
        || !tool_ok("heif-enc", "--version")
        || !tool_ok("heif-convert", "--version")
        || !tool_ok("exiftool", "-ver")
    {
        eprintln!("skipping: needs ffmpeg, heif-enc, heif-convert and exiftool");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    let jpg = d.path().join("seed.jpg");
    run_ok(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=128x96",
                "-frames:v",
                "1",
            ])
            .arg(&jpg),
    );
    let heic = src.join("IMG_0400.HEIC");
    let enc = Command::new("heif-enc")
        .args(["-q", "80", "-o"])
        .arg(&heic)
        .arg(&jpg)
        .output()
        .unwrap();
    if !enc.status.success() {
        let err = String::from_utf8_lossy(&enc.stderr);
        assert!(err.contains("No HEVC encoder"), "{err}");
        eprintln!("skipping: heif-enc has no HEVC encoder (install libheif-plugin-x265)");
        return;
    }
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
            .arg(&heic),
    );
    let o = ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = Command::new("exiftool")
        .args([
            "-j",
            "-n",
            "-Make",
            "-Model",
            "-GPSLatitude",
            "-GPSLongitude",
            "-DateTimeOriginal",
            "-Orientation",
        ])
        .arg(out.join("IMG_0400.jpg"))
        .output()
        .unwrap();
    let t = serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()[0].clone();
    assert_eq!(t["Make"], "Apple", "{t}");
    assert_eq!(t["Model"], "iPhone 17 Pro", "{t}");
    assert!(
        (t["GPSLatitude"].as_f64().unwrap() - 35.5).abs() < 1e-6,
        "{t}"
    );
    assert!(
        (t["GPSLongitude"].as_f64().unwrap() + 80.25).abs() < 1e-6,
        "{t}"
    );
    assert_eq!(t["DateTimeOriginal"], "2026:07:04 12:34:56", "{t}");
    assert!(t["Orientation"].is_null() || t["Orientation"] == 1, "{t}");
}

/// sips cannot decode ffmpeg's YCbCr/PackBits TIFFs; the ffmpeg fallback must take over.
#[test]
fn unusual_tiff_still_converts() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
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
            .arg(src.join("SCAN_0001.TIF")),
    );
    let r = report(&ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--json",
        "-",
    ]));
    assert_eq!(r["summary"]["failed"], 0, "{r}");
    assert_eq!(video_stream(&out.join("SCAN_0001.jpg"))["width"], 64);
}

/// A clip exported with the wrong extension (seen with drag-and-drop) must still be a video.
#[test]
fn misnamed_video_is_converted_as_video() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    let mov = d.path().join("seed.mov");
    make_clip(&mov, false);
    std::fs::copy(&mov, src.join("IMG_0009.JPG")).unwrap();
    let r = report(&ff(&[
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--json",
        "-",
    ]));
    assert_eq!(r["files"][0]["kind"], "video", "{r}");
    assert!(has_audio(&out.join("IMG_0009.mp4")));
}

/// `convert SRC -o OUT ...extra`, asserting success; returns the JSON report.
fn convert_json(src: &Path, out: &Path, extra: &[&str]) -> serde_json::Value {
    let mut args = vec![
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ];
    args.extend(["--json", "-"]);
    args.extend(extra);
    let o = ff(&args);
    assert!(
        o.status.success(),
        "{extra:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    report(&o)
}

#[test]
fn shorts_and_compat_presets() {
    if !has_ffmpeg() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("in");
    std::fs::create_dir(&src).unwrap();
    make_clip(&src.join("a.MOV"), true);
    run_ok(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=4400x2200:r=120:d=0.1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(src.join("big.MOV")),
    );
    for (preset, name, w, h, fps) in [
        ("shorts", "a.mp4", 1080, 1920, "30/1"),
        ("compat", "a.mp4", 322, 240, "30/1"),
        ("compat", "big.mp4", 3840, 1920, "60/1"),
    ] {
        let out = d.path().join(preset);
        convert_json(&src, &out, &["-p", preset]);
        let v = video_stream(&out.join(name));
        assert_eq!(v["codec_name"], "h264");
        assert_eq!(
            (v["width"].as_i64(), v["height"].as_i64()),
            (Some(w), Some(h)),
            "{preset} {name}"
        );
        assert_eq!(v["r_frame_rate"], fps, "{preset} {name}");
        assert_ne!(v["color_transfer"], "arib-std-b67");
        assert_eq!(has_audio(&out.join(name)), name == "a.mp4");
        assert_eq!(
            streams(&out.join("a.mp4"))["streams"][1]["codec_name"],
            "aac"
        );
    }
}

#[test]
fn proxies_are_added_later_and_incremental() {
    if !has_ffmpeg() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    run_ok(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=1920x1080:r=30:d=1",
                "-f",
                "lavfi",
                "-i",
                "sine=d=1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(src.join("c.MOV")),
    );
    let master = out.join("c.mov");
    convert_json(&src, &out, &["-p", "prores"]);
    let before = std::fs::read(&master).unwrap();
    // asking for proxies later only makes the proxy
    let r = convert_json(&src, &out, &["-p", "prores", "--proxies"]);
    assert_eq!(r["summary"]["converted"], 1);
    assert_eq!(before, std::fs::read(&master).unwrap());
    let proxy = out.join("Proxy/c.mp4");
    let v = video_stream(&proxy);
    assert_eq!(
        (v["width"].as_i64(), v["height"].as_i64()),
        (Some(960), Some(540))
    );
    assert_eq!(v["nb_frames"], video_stream(&master)["nb_frames"]);
    assert!(has_audio(&proxy));
    let r = convert_json(&src, &out, &["-p", "prores", "--proxies"]);
    assert_eq!(r["summary"]["skipped"], 1);
    // a proxy FrameFerry didn't make is left alone
    let out2 = d.path().join("out2");
    std::fs::create_dir_all(out2.join("Proxy")).unwrap();
    std::fs::write(out2.join("Proxy/c.mp4"), b"mine").unwrap();
    convert_json(&src, &out2, &["--proxies", "--force"]);
    assert_eq!(std::fs::read(out2.join("Proxy/c.mp4")).unwrap(), b"mine");
}

#[test]
fn converting_into_the_source_folder_keeps_originals() {
    if !has_ffmpeg() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let clip = d.path().join("clip.mp4");
    make_clip(&clip, false);
    let before = std::fs::read(&clip).unwrap();
    let r = convert_json(d.path(), d.path(), &["--proxies"]);
    assert_eq!(r["summary"]["converted"], 1);
    assert_eq!(before, std::fs::read(&clip).unwrap());
    assert!(d.path().join("clip_1.mp4").exists());
    // outputs and proxies are not picked up as new sources, and --force reuses the same name
    for extra in [&["--proxies"][..], &["--proxies", "--force"][..]] {
        let r = convert_json(d.path(), d.path(), extra);
        assert_eq!(r["files"].as_array().unwrap().len(), 1, "{extra:?}");
    }
    assert!(!d.path().join("clip_2.mp4").exists());
    assert_eq!(before, std::fs::read(&clip).unwrap());
}

#[test]
fn hardware_encoder_or_fallback() {
    if !has_ffmpeg() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("in");
    std::fs::create_dir(&src).unwrap();
    make_clip(&src.join("a.MOV"), false);
    for enc in ["auto", "nvenc", "vaapi", "videotoolbox"] {
        let out = d.path().join(enc);
        convert_json(&src, &out, &["--encoder", enc]);
        let v = video_stream(&out.join("a.mp4"));
        assert_eq!(v["codec_name"], "h264", "{enc}");
        assert!(has_audio(&out.join("a.mp4")));
    }
}

#[test]
fn verify_copies_and_spot_changes() {
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    let mut data = b"GIF89a".to_vec();
    data.resize(300_000, 7);
    std::fs::write(src.join("a.gif"), &data).unwrap();
    let r = convert_json(&src, &out, &["-p", "original", "--verify"]);
    assert_eq!(r["summary"]["verified"], 1);
    assert_eq!(r["files"][0]["sha256"].as_str().unwrap().len(), 64);
    // a second run checks the earlier copy without writing it again
    let r = convert_json(&src, &out, &["-p", "original", "--verify"]);
    assert_eq!(r["summary"]["skipped"], 1);
    assert_eq!(r["files"][0]["verified"], true);
    // damage in the middle, where the manifest's quick fingerprint doesn't look
    data[150_000] = 8;
    std::fs::write(out.join("a.gif"), &data).unwrap();
    let args = |extra| {
        [
            "convert",
            src.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "-p",
            "original",
            "--verify",
            extra,
        ]
    };
    let o = ff(&args("--no-progress"));
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no longer matches"));
    assert_eq!(std::fs::read(out.join("a.gif")).unwrap(), data, "untouched");
    assert!(ff(&args("--force")).status.success());
    assert_eq!(std::fs::read(out.join("a.gif")).unwrap()[150_000], 7);
}

#[test]
fn warns_when_the_disk_is_too_small() {
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("small.gif"), b"GIF89a").unwrap();
    let r = convert_json(&src, &out, &["-p", "original", "--dry-run"]);
    assert_eq!(r["warnings"].as_array().unwrap().len(), 0);
    // a sparse file: 15 TB long, using no space
    let big = std::fs::File::create(src.join("big.gif")).unwrap();
    if big.set_len(15_000_000_000_000).is_err() {
        eprintln!("skipping: no huge sparse files on this file system");
        return;
    }
    let r = convert_json(&src, &out, &["-p", "original", "--dry-run"]);
    let w = r["warnings"][0].as_str().unwrap();
    assert!(w.contains("may not fit") && w.contains("15.0 TB"), "{w}");
}

#[test]
fn progress_events_reach_the_end() {
    use frameferry::convert::{plan, run, Event, Options};
    if !has_ffmpeg() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let clip = d.path().join("a.MOV");
    make_clip(&clip, false);
    let mut o = Options::new(
        frameferry::presets::get("editor").unwrap(),
        d.path().join("out"),
    );
    o.proxies = true;
    let seen = std::sync::Mutex::new(vec![]);
    let jobs = plan(&[clip], d.path(), &o).unwrap();
    run(jobs, &o, &|e| {
        if let Event::Progress { fraction, .. } = e {
            seen.lock().unwrap().push(fraction);
        }
    })
    .unwrap();
    let seen = seen.into_inner().unwrap();
    assert!(seen.is_sorted() && seen[0] == 0.0, "{seen:?}");
    assert!(seen.iter().any(|f| (0.5..=0.8).contains(f)), "{seen:?}");
    assert!(*seen.last().unwrap() > 0.9, "{seen:?}");
}

#[test]
fn thumbnails_of_photos_and_videos() {
    use frameferry::sources::MediaKind;
    use frameferry::thumbs::{thumbnail, SIDE};
    if !has_ffmpeg() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (sdr, hdr) = (d.path().join("a.MOV"), d.path().join("h.MOV"));
    make_clip(&sdr, false);
    make_clip(&hdr, true);
    let png = d.path().join("red.png");
    run_ok(
        Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "color=red:s=640x320"])
            .args(["-frames:v", "1"])
            .arg(&png),
    );
    for (p, kind) in [
        (&sdr, MediaKind::Video),
        (&hdr, MediaKind::Video),
        (&png, MediaKind::Photo),
    ] {
        let px = thumbnail(p, kind).unwrap();
        assert_eq!(px.len(), SIDE * SIDE * 4, "{p:?}");
        if kind == MediaKind::Photo {
            assert!(px[0] > 200 && px[1] < 60 && px[2] < 60, "{:?}", &px[..4]);
        }
    }
    let bad = d.path().join("bad.jpg");
    std::fs::write(&bad, b"nope").unwrap();
    assert!(thumbnail(&bad, MediaKind::Photo).is_err());
}

/// Sprint 2 acceptance: a 500-item library converts with no failures and re-runs fully incremental.
#[test]
#[ignore = "slow; run with: cargo test --release --test cli -- --ignored"]
fn stress_500_item_library() {
    if !has_ffmpeg() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("in"), d.path().join("out"));
    let seeds = d.path().join("seeds");
    std::fs::create_dir_all(&seeds).unwrap();
    for (name, input) in [
        ("s.jpg", "testsrc2=s=64x48"),
        ("s.png", "color=red:s=64x48"),
        ("s.tif", "color=blue:s=64x48"),
    ] {
        run_ok(
            Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", input, "-frames:v", "1"])
                .arg(seeds.join(name)),
        );
    }
    make_clip(&seeds.join("s.mov"), false);
    // 500 items over five camera-roll folders: 200 JPEG, 100 PNG, 50 TIFF, 150 MOV
    // (50 of the clips pair with a JPEG as Live Photos).
    let mut n = 0;
    let mut add = |seed: &str, ext: &str, stem: usize| {
        let dir = src.join(format!("{}APPLE", 100 + stem / 100));
        std::fs::create_dir_all(&dir).unwrap();
        let dst = dir.join(format!("IMG_{stem:04}.{ext}"));
        std::fs::copy(seeds.join(seed), &dst).unwrap();
        n += 1;
    };
    for i in 0..200 {
        add("s.jpg", "JPG", i);
    }
    for i in 0..50 {
        add("s.mov", "MOV", i); // Live Photo motion clips
    }
    for i in 200..300 {
        add("s.png", "PNG", i);
    }
    for i in 300..350 {
        add("s.tif", "TIF", i);
    }
    for i in 350..450 {
        add("s.mov", "MOV", i);
    }
    assert_eq!(n, 500);
    let args = [
        "convert",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--json",
        "-",
    ];
    let t = std::time::Instant::now();
    let r = report(&ff(&args));
    eprintln!("500 items in {:.1}s", t.elapsed().as_secs_f64());
    assert_eq!(r["summary"]["failed"], 0, "{}", r["files"]);
    assert_eq!(r["summary"]["converted"], 500);
    let r = report(&ff(&args));
    assert_eq!(r["summary"]["skipped"], 500);
    assert_eq!(r["summary"]["converted"], 0);
}
