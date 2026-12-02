use crate::{
    media::Decision,
    metadata,
    model::{FileProgress, Mode, Options, Speed},
    process::Runner,
    scan::Entry,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::path::Path;

fn probe(r: &Runner, path: &Path) -> Result<Value> {
    let data = r.run(
        r.tools
            .command("ffprobe")
            .args([
                "-v",
                "error",
                "-show_streams",
                "-show_format",
                "-show_chapters",
                "-of",
                "json",
            ])
            .arg(path),
    )?;
    Ok(serde_json::from_slice(&data)?)
}
fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn number(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .unwrap_or_default()
}
fn fps(s: &Value) -> f64 {
    let rate = field(s, "avg_frame_rate")
        .split_once('/')
        .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?));
    rate.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(30.0)
}
fn tight(codec: &str, rate: f64, width: f64, height: f64, fps: f64) -> bool {
    codec == "av1" || (rate > 0.0 && rate <= (width * height * fps * 0.045).max(200_000.0))
}

fn video_rate(r: &Runner, path: &Path, stream: &Value) -> Result<f64> {
    let declared = number(&stream["bit_rate"]);
    if declared.is_finite() && declared > 0.0 {
        return Ok(declared);
    }
    // Some containers omit the per-stream rate. Count only the video packets
    // by copying them to /dev/null, without decoding or creating a temp file.
    let progress = r.run(
        r.tools
            .command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-c:v",
                "copy",
                "-f",
                "rawvideo",
                "-nostats",
                "-stats_period",
                "60",
                "-progress",
                "pipe:1",
                "-y",
                "/dev/null",
            ]),
    )?;
    let progress = std::str::from_utf8(&progress)?;
    let end = progress
        .trim_end()
        .strip_suffix("progress=end")
        .context("incomplete bitrate probe")?;
    let final_update = end.rsplit("progress=continue\n").next().unwrap_or(end);
    let field = |prefix: &str| {
        final_update
            .lines()
            .find_map(|line| line.strip_prefix(prefix)?.parse::<u64>().ok())
    };
    let bytes = field("total_size=").context("missing video packet size")?;
    let mut seconds = number(&stream["duration"]);
    if !seconds.is_finite() || seconds <= 0.0 {
        seconds = field("out_time_us=").context("missing video packet time")? as f64 / 1_000_000.0;
    }
    ensure!(bytes > 0 && seconds > 0.0, "empty video stream");
    Ok(8.0 * bytes as f64 / seconds)
}

fn hash_video(r: &Runner, path: &Path, pix: &str) -> Result<Vec<u8>> {
    r.run(
        r.tools
            .command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-noautorotate", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-fps_mode",
                "passthrough",
                "-c:v",
                "rawvideo",
                "-pix_fmt",
                pix,
                "-f",
                "hash",
                "-hash",
                "sha256",
                "-",
            ]),
    )
}
fn hdr_data(r: &Runner, path: &Path) -> Result<Vec<Value>> {
    let data = r.run(
        r.tools
            .command("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-read_intervals",
                "%+#24",
                "-show_frames",
                "-show_entries",
                "frame=side_data_list",
                "-of",
                "json",
            ])
            .arg(path),
    )?;
    let frames: Value = serde_json::from_slice(&data)?;
    let mut found = Vec::new();
    for frame in frames["frames"].as_array().into_iter().flatten() {
        for item in frame["side_data_list"].as_array().into_iter().flatten() {
            let kind = field(item, "side_data_type").to_ascii_lowercase();
            if [
                "mastering display",
                "content light",
                "dovi",
                "dolby",
                "hdr dynamic",
            ]
            .iter()
            .any(|k| kind.contains(k))
                && !found.contains(item)
            {
                found.push(item.clone());
            }
        }
    }
    Ok(found)
}

fn verify_streams(src: &Value, dst: &Value) -> Result<()> {
    let a = src["streams"].as_array().context("quality")?;
    let b = dst["streams"].as_array().context("quality")?;
    ensure!(a.len() == b.len(), "quality");
    for (input, out) in a.iter().zip(b) {
        for key in [
            "codec_type",
            "width",
            "height",
            "channels",
            "channel_layout",
            "color_transfer",
            "color_primaries",
            "color_space",
            "color_range",
            "sample_aspect_ratio",
            "field_order",
        ] {
            if !input[key].is_null() && input[key] != "unknown" {
                ensure!(input[key] == out[key], "quality");
            }
        }
        if field(input, "codec_type") == "video"
            && !input["nb_frames"].is_null()
            && !out["nb_frames"].is_null()
        {
            ensure!(input["nb_frames"] == out["nb_frames"], "quality");
        }
        if let Some(lang) = input["tags"]["language"].as_str() {
            if lang != "und" {
                ensure!(out["tags"]["language"] == lang, "metadata");
            }
        }
        if field(input, "codec_type") == "subtitle" {
            ensure!(
                input["codec_name"] == out["codec_name"]
                    && input["disposition"]["default"] == out["disposition"]["default"]
                    && input["disposition"]["forced"] == out["disposition"]["forced"],
                "metadata"
            );
        }
        for side in input["side_data_list"].as_array().into_iter().flatten() {
            if side.get("rotation").is_some() || field(side, "side_data_type").contains("DOVI") {
                ensure!(
                    out["side_data_list"]
                        .as_array()
                        .is_some_and(|v| v.contains(side)),
                    "metadata"
                );
            }
        }
    }
    let duration = number(&src["format"]["duration"]);
    ensure!(
        (duration - number(&dst["format"]["duration"])).abs() <= 0.12,
        "quality"
    );
    let chapters = |v: &Value| v["chapters"].as_array().map(Vec::len).unwrap_or(0);
    ensure!(chapters(src) == chapters(dst), "metadata");
    Ok(())
}

pub fn encode(r: &Runner, entry: &Entry, src: &Path, stage: &Path, o: Options) -> Result<Decision> {
    use Decision::*;
    if entry.live {
        return Ok(Keep("livePhoto"));
    }
    let input = probe(r, src).context("damaged")?;
    let streams = input["streams"].as_array().context("damaged")?;
    let mut images = streams.iter().filter(|s| field(s, "codec_type") == "video");
    let Some(s) = images.next() else {
        return Ok(Skip("nonMedia"));
    };
    if images.any(|v| v["disposition"]["attached_pic"] != 1)
        || s["disposition"]["attached_pic"] == 1
    {
        return Ok(Keep("multiTrack"));
    }
    let codec = field(s, "codec_name");
    let archive = o.mode == Mode::Archive;
    let intermediate = matches!(
        codec,
        "prores" | "dnxhd" | "rawvideo" | "huffyuv" | "utvideo" | "qtrle" | "ffvhuff"
    );
    if archive && !intermediate {
        return Ok(Keep("cameraVideo"));
    }
    let duration = number(&input["format"]["duration"]);
    if !duration.is_finite() || duration <= 0.0 {
        return Ok(Skip("damaged"));
    }
    if !archive && codec == "av1" {
        return Ok(Keep("lowRate"));
    }
    let rate = if archive {
        0.0
    } else {
        video_rate(r, src, s).context("videoRateUnknown")?
    };
    if !archive
        && tight(
            codec,
            rate,
            number(&s["width"]),
            number(&s["height"]),
            fps(s),
        )
    {
        return Ok(Keep("lowRate"));
    }
    let pix = field(s, "pix_fmt");
    if !archive
        && [
            "yuva", "gbrap", "rgba", "bgra", "argb", "abgr", "ya", "ayuv", "vuya", "pal8",
        ]
        .iter()
        .any(|prefix| pix.starts_with(prefix))
    {
        return Ok(Keep("alphaVideo"));
    }
    let hdr = hdr_data(r, src)?;
    if hdr.iter().any(|d| {
        let k = field(d, "side_data_type").to_lowercase();
        k.contains("dovi") || k.contains("dolby") || k.contains("hdr dynamic")
    }) || s["side_data_list"].as_array().is_some_and(|list| {
        list.iter()
            .any(|d| field(d, "side_data_type").contains("DOVI"))
    }) {
        return Ok(Keep("hdr"));
    }
    let subtitles = streams
        .iter()
        .any(|stream| field(stream, "codec_type") == "subtitle");
    let matroska = archive || subtitles;
    let target = stage.join(if matroska {
        "encoded.mkv"
    } else {
        "encoded.mp4"
    });
    let mut cmd = r.tools.command("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-xerror", "-noautorotate", "-i"])
        .arg(src)
        .args([
            "-map",
            "0",
            "-map_metadata",
            "0",
            "-map_chapters",
            "0",
            "-c",
            "copy",
            "-fps_mode:v:0",
            "passthrough",
        ]);
    if archive {
        cmd.args(["-c:v:0", "ffv1", "-level:v:0", "3", "-pix_fmt:v:0", pix]);
    } else if o.speed == Speed::Fast {
        cmd.args([
            "-c:v:0",
            "hevc_videotoolbox",
            "-allow_sw",
            "0",
            "-profile:v:0",
            "main10",
            "-pix_fmt:v:0",
            "p010le",
        ]);
        if !matroska {
            cmd.args(["-tag:v:0", "hvc1"]);
        }
        if cfg!(target_arch = "aarch64") {
            cmd.args(["-q:v:0", "65"]);
        } else {
            let samples = number(&s["width"]) * number(&s["height"]) * fps(s);
            let bitrate = (samples * 0.1)
                .min(rate.max(200_000.0) * 0.85)
                .max(128_000.0);
            cmd.arg("-b:v:0").arg((bitrate.round() as u64).to_string());
        }
    } else {
        cmd.args([
            "-c:v:0",
            "libsvtav1",
            "-crf:v:0",
            "22",
            "-preset:v:0",
            "5",
            "-pix_fmt:v:0",
            "yuv420p10le",
            "-c:a",
            "libopus",
            "-b:a",
            "128k",
        ]);
    }
    for (key, option) in [
        ("color_primaries", "-color_primaries:v:0"),
        ("color_transfer", "-color_trc:v:0"),
        ("color_space", "-colorspace:v:0"),
        ("color_range", "-color_range:v:0"),
    ] {
        let value = field(s, key);
        if !value.is_empty() && value != "unknown" {
            cmd.args([option, value]);
        }
    }
    if !matroska {
        cmd.args(["-movflags", "+use_metadata_tags+faststart"]);
    }
    cmd.args(["-progress", "pipe:1", "-stats_period", "0.25", "-nostats"])
        .arg(&target);
    (r.progress)(FileProgress::Encoding { fraction: None });
    if let Err(error) = r.execute(&mut cmd, Some(duration)) {
        let detail = error.to_string().to_lowercase();
        if subtitles && detail.contains("subtitle codec") && detail.contains("not supported") {
            return Ok(Keep("subtitleUnsupported"));
        }
        if !archive
            && o.speed == Speed::Fast
            && detail.contains("cannot create compression session")
        {
            return Ok(Keep("hardwareUnavailable"));
        }
        return Err(error);
    }
    (r.progress)(FileProgress::Checking);
    metadata::inherit(r, src, &target, false).context("metadata")?;
    let encoded = probe(r, &target)?;
    verify_streams(&input, &encoded)?;
    if !hdr.is_empty() {
        let encoded_hdr = hdr_data(r, &target)?;
        ensure!(hdr.iter().all(|d| encoded_hdr.contains(d)), "hdr");
    }
    if archive && hash_video(r, src, pix)? != hash_video(r, &target, pix)? {
        bail!("quality");
    }
    r.run(
        r.tools
            .command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(&target)
            .args(["-map", "0:v?", "-map", "0:a?", "-f", "null", "-"]),
    )?;
    Ok(Candidate(
        target,
        if archive { "lossless" } else { "video" },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protects_low_bitrate_at_the_source_resolution() {
        assert!(tight("av1", 20_000_000., 1920., 1080., 30.));
        assert!(tight("h264", 750_000., 1920., 1080., 30.));
        assert!(!tight("hevc", 35_000_000., 1920., 1080., 60.));
    }
}

#[cfg(test)]
mod codec_tests {
    use super::*;
    use crate::{
        model::{Output, Speed},
        process::{Control, Tools},
        scan::Scan,
    };
    use std::sync::Mutex;

    #[test]
    fn prores_converts_to_ffv1_av1_and_hardware_hevc_without_losing_tracks() -> Result<()> {
        let root = tempfile::tempdir()?;
        let src = root.path().join("clip.mov");
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let control = Control::default();
        let updates = Mutex::new(Vec::new());
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: root.path(),
            progress: &|progress| updates.lock().unwrap().push(progress),
            avif_jobs: Some(1),
        };
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x192:rate=24",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=48000",
                    "-vf",
                    "setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc",
                    "-t",
                    "1",
                    "-pix_fmt",
                    "yuv422p10le",
                    "-c:v",
                    "prores_ks",
                    "-color_trc",
                    "arib-std-b67",
                    "-color_primaries",
                    "bt2020",
                    "-colorspace",
                    "bt2020nc",
                    "-c:a",
                    "aac",
                    "-metadata:s:a:0",
                    "language=eng",
                ])
                .arg(&src),
        )?;
        let entry = &Scan::read(root.path(), &tools)?.files[0];
        for (mode, speed, codec) in [
            (Mode::Archive, Speed::Compact, "ffv1"),
            (Mode::Everyday, Speed::Compact, "av1"),
            (Mode::Everyday, Speed::Fast, "hevc"),
        ] {
            updates.lock().unwrap().clear();
            let stage = tempfile::tempdir_in(root.path())?;
            let result = encode(
                &r,
                entry,
                &src,
                stage.path(),
                Options {
                    mode,
                    speed,
                    output: Output::Mirror,
                },
            )
            .with_context(|| format!("route {codec}"))?;
            if matches!(result, Decision::Keep("hardwareUnavailable")) {
                assert_eq!(speed, Speed::Fast);
                eprintln!("VideoToolbox unavailable on this machine or architecture; verified original retention");
                continue;
            }
            let Decision::Candidate(file, _) = result else {
                bail!("expected encoded {codec}");
            };
            let updates = updates.lock().unwrap();
            assert!(matches!(
                updates.first(),
                Some(FileProgress::Encoding { fraction: None })
            ));
            assert!(updates.iter().any(|stage| matches!(stage,
                FileProgress::Encoding { fraction: Some(fraction) } if *fraction > 0.0
            )));
            assert!(matches!(updates.last(), Some(FileProgress::Checking)));
            let info = probe(&r, &file)?;
            assert_eq!(info["streams"][0]["codec_name"], codec);
            assert_eq!(info["streams"][0]["color_transfer"], "arib-std-b67");
            assert_eq!(info["streams"][0]["color_primaries"], "bt2020");
            assert_eq!(info["streams"][1]["tags"]["language"], "eng");
        }
        let srt = root.path().join("captions.srt");
        std::fs::write(&srt, "1\n00:00:00,150 --> 00:00:00,850\nPlume subtitle\n")?;
        let with_subtitles = root.path().join("subtitled.mkv");
        r.run(
            tools
                .command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&src)
                .arg("-i")
                .arg(&srt)
                .args([
                    "-map",
                    "0",
                    "-map",
                    "1:s",
                    "-c",
                    "copy",
                    "-metadata:s:s:0",
                    "language=eng",
                    "-disposition:s:0",
                    "forced",
                ])
                .arg(&with_subtitles),
        )?;
        let scan = Scan::read(root.path(), &tools)?;
        let entry = scan
            .files
            .iter()
            .find(|entry| entry.path == Path::new("subtitled.mkv"))
            .context("subtitle input")?;
        let caption = |path: &Path| {
            r.run(
                tools
                    .command("ffmpeg")
                    .args(["-v", "error", "-i"])
                    .arg(path)
                    .args(["-map", "0:s:0", "-c", "copy", "-f", "srt", "-"]),
            )
        };
        for speed in [Speed::Compact, Speed::Fast] {
            let stage = tempfile::tempdir_in(root.path())?;
            let result = encode(
                &r,
                entry,
                &with_subtitles,
                stage.path(),
                Options {
                    mode: Mode::Everyday,
                    speed,
                    output: Output::Mirror,
                },
            )?;
            if speed == Speed::Fast && matches!(result, Decision::Keep("hardwareUnavailable")) {
                continue;
            }
            let Decision::Candidate(file, _) = result else {
                bail!("expected a subtitled video");
            };
            assert_eq!(file.extension().unwrap(), "mkv");
            assert_eq!(caption(&file)?, caption(&with_subtitles)?);
        }
        Ok(())
    }

    #[test]
    fn low_rate_video_is_protected_even_with_a_large_audio_track() -> Result<()> {
        let root = tempfile::tempdir()?;
        let src = root.path().join("clip.mkv");
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let r = Runner {
            tools: &tools,
            control: &Control::default(),
            volume: root.path(),
            progress: &|_| {},
            avif_jobs: Some(1),
        };
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=size=64x64:rate=5",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=sample_rate=48000",
                    "-t",
                    "2",
                    "-c:v",
                    "mjpeg",
                    "-c:a",
                    "pcm_s16le",
                ])
                .arg(&src),
        )?;
        let info = probe(&r, &src)?;
        let video = &info["streams"][0];
        assert!(video["bit_rate"].is_null());
        assert!(number(&info["format"]["bit_rate"]) > 200_000.0);
        assert!(video_rate(&r, &src, video)? < 200_000.0);
        let scan = Scan::read(root.path(), &tools)?;
        let stage = tempfile::tempdir()?;
        assert!(matches!(
            encode(
                &r,
                &scan.files[0],
                &src,
                stage.path(),
                Options {
                    mode: Mode::Everyday,
                    speed: Speed::Compact,
                    output: Output::Mirror
                },
            )?,
            Decision::Keep("lowRate")
        ));
        Ok(())
    }
}
