use crate::{
    media::Decision,
    metadata,
    model::{FileProgress, Mode, Options, Speed, VideoDiagnostics, VideoStage},
    process::{is_no_space, Runner},
    scan::Entry,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{path::Path, process::Command};

mod color;
mod cover;
mod display;
mod mp4;
mod sample;
mod timecode;
mod timeline;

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
                "-show_data_hash",
                "sha256",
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
fn main_video(probe: &Value) -> Result<&Value> {
    probe["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| field(s, "codec_type") == "video" && !cover::attached(s))
        .context("missing primary video track")
}
fn number(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .unwrap_or_default()
}
fn fps(s: &Value) -> Option<f64> {
    field(s, "avg_frame_rate")
        .split_once('/')
        .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?))
        .filter(|v| v.is_finite() && *v > 0.0)
}

#[derive(Debug, PartialEq, Eq)]
enum Admission {
    Protect,
    Sample,
    Encode,
}

fn admission(stream: &Value, rate: Option<f64>, duration: f64) -> Admission {
    let Some(rate) = rate.filter(|n| n.is_finite() && *n > 0.0) else {
        return Admission::Encode;
    };
    let Some(frame_rate) = fps(stream) else {
        return Admission::Encode;
    };
    let pixels = number(&stream["width"]) * number(&stream["height"]);
    let codec = field(stream, "codec_name");
    if !pixels.is_finite() || pixels <= 0.0 || matches!(codec, "" | "unknown") {
        return Admission::Encode;
    }
    // Interpolate in pixels^0.75 so both the 1080p and UHD anchors are exact.
    let position = ((pixels / (1920.0 * 1080.0)).powf(0.75) - 1.0) / (4_f64.powf(0.75) - 1.0);
    let fps_scale = frame_rate / 25.0;
    let scaled = |hd: f64, uhd: f64| (hd + (uhd - hd) * position) * fps_scale;
    let floor = match codec {
        "av1" => scaled(2_500_000.0, 6_000_000.0),
        "hevc" | "vp9" | "vvc" => scaled(850_000.0, 2_000_000.0),
        _ => scaled(1_150_000.0, 2_800_000.0),
    };
    if rate <= floor {
        Admission::Protect
    } else if duration >= 180.0 && rate < scaled(6_000_000.0, 15_000_000.0) {
        Admission::Sample
    } else {
        Admission::Encode
    }
}

// Missing measurements fall through to the full encode. Interruptions and
// out-of-space errors must still reach the queue's recovery path.
fn optional_measurement<T>(r: &Runner, result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_no_space(&error) => Err(error),
        Err(_) => {
            r.check()?;
            Ok(None)
        }
    }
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

fn verify_streams(
    src: &Value,
    dst: &Value,
    duration: f64,
    out_duration: f64,
    d: &mut VideoDiagnostics,
) -> Result<()> {
    let a = src["streams"].as_array().context("quality")?;
    let b = dst["streams"].as_array().context("quality")?;
    ensure!(a.len() == b.len(), "quality");
    // MP4 writes its generated timecode track last. Its content and association
    // are verified separately; every other stream remains in mapping order.
    let ordinary = |s: &&Value| !timecode::is_track(s) && !cover::attached(s);
    ensure!(
        a.iter().filter(ordinary).count() == b.iter().filter(ordinary).count(),
        "quality"
    );
    for (input, out) in a.iter().filter(ordinary).zip(b.iter().filter(ordinary)) {
        d.track = Some(format!(
            "{} #{}",
            field(input, "codec_type"),
            input["index"]
        ));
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
                ensure!(
                    input[key] == out[key],
                    "{key}: {} → {}",
                    input[key],
                    out[key]
                );
            }
        }
        if field(input, "codec_type") == "audio" {
            for key in ["start_time", "duration"] {
                if let (Some(a), Some(b)) = (input[key].as_str(), out[key].as_str()) {
                    if let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) {
                        ensure!((a - b).abs() <= 0.12, "audio {key}: {a} → {b}");
                    }
                }
            }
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
            let kind = field(side, "side_data_type");
            if kind.contains("DOVI")
                && !out["side_data_list"]
                    .as_array()
                    .is_some_and(|v| v.contains(side))
            {
                return Err(
                    anyhow::anyhow!("{kind} missing or changed in output").context("metadata")
                );
            }
        }
    }
    d.track = None;
    ensure!(
        (duration - out_duration).abs() <= 0.12,
        "container duration {duration} → {out_duration}"
    );
    let chapters = |v: &Value| v["chapters"].as_array().map(Vec::len).unwrap_or(0);
    ensure!(chapters(src) == chapters(dst), "metadata");
    Ok(())
}

fn ffmpeg_input(r: &Runner, src: &Path, seek: Option<f64>) -> Command {
    let mut cmd = r.tools.command("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-xerror", "-noautorotate"]);
    if let Some(start) = seek {
        cmd.arg("-ss").arg(format!("{start:.6}"));
    }
    cmd.arg("-i").arg(src);
    cmd
}

struct Encoding<'a> {
    video: &'a Value,
    streams: &'a [Value],
    options: Options,
    rate: Option<f64>,
    matroska: bool,
    colors: color::Colors,
    copy_retries: Vec<usize>,
}

impl Encoding<'_> {
    fn audio(&self) -> impl Iterator<Item = &Value> {
        self.streams
            .iter()
            .filter(|s| field(s, "codec_type") == "audio")
    }

    fn apply_audio(&self, cmd: &mut Command) {
        let compact = self.options.mode == Mode::Everyday && self.options.speed == Speed::Compact;
        for (i, stream) in self.audio().enumerate() {
            let channels = stream["channels"].as_u64().unwrap_or(0);
            let copy = self.copy_retries.contains(&i)
                || match field(stream, "codec_name") {
                    "vorbis" if !self.matroska => false,
                    _ if !compact => continue, // Inherit the default -c copy.
                    "aac" | "opus" | "mp3" | "vorbis" => {
                        let rate = number(&stream["bit_rate"]);
                        matches!(channels, 1 | 2) && rate > 0.0 && rate <= 140_000.0
                    }
                    _ => false,
                };
            cmd.arg(format!("-c:a:{i}"));
            if copy {
                cmd.arg("copy");
            } else {
                let bitrate = channels.saturating_mul(64_000).clamp(64_000, 384_000);
                cmd.arg("libopus")
                    .arg(format!("-b:a:{i}"))
                    .arg(bitrate.to_string());
            }
        }
    }

    // Both the trial and the full encode override only the mapped target tracks.
    fn apply(&self, cmd: &mut Command) {
        cmd.args([
            "-c",
            "copy",
            "-fps_mode:v:0",
            "passthrough",
            "-enc_time_base:v:0",
            "demux",
        ]);
        if self.options.mode == Mode::Archive {
            cmd.args([
                "-c:v:0",
                "ffv1",
                "-level:v:0",
                "3",
                "-pix_fmt:v:0",
                field(self.video, "pix_fmt"),
            ]);
        } else if self.options.speed == Speed::Fast {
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
            if cfg!(target_arch = "aarch64") {
                cmd.args(["-q:v:0", "65"]);
            } else {
                let pixel_rate = number(&self.video["width"])
                    * number(&self.video["height"])
                    * fps(self.video).unwrap_or(30.0);
                let target = pixel_rate * 0.1;
                let bitrate = self
                    .rate
                    .map_or(target, |rate| target.min(rate.max(200_000.0) * 0.85));
                cmd.arg("-b:v:0")
                    .arg((bitrate.max(128_000.0).round() as u64).to_string());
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
            ]);
        }
        self.apply_audio(cmd);
        self.colors.apply(cmd, self.options);
        for (key, option) in [
            ("color_primaries", "-color_primaries:v:0"),
            ("color_transfer", "-color_trc:v:0"),
            ("color_space", "-colorspace:v:0"),
            ("color_range", "-color_range:v:0"),
        ] {
            let value = field(self.video, key);
            if !matches!(value, "" | "unknown" | "reserved") {
                cmd.args([option, value]);
            }
        }
    }
    fn full_command(
        &self,
        r: &Runner,
        src: &Path,
        target: &Path,
        timecode: Option<&timecode::Track<'_>>,
    ) -> Command {
        let mut cmd = ffmpeg_input(r, src, None);
        cmd.args(["-map", "0", "-map_metadata", "0", "-map_chapters", "0"]);
        if let Some(track) = timecode {
            track.map(&mut cmd);
        }
        self.apply(&mut cmd);
        if self.matroska {
            // Keep the video clock at its source origin. Matroska may otherwise
            // shift every picture forward by a copied AAC track's priming delay.
            cmd.args(["-avoid_negative_ts", "disabled"]);
        } else {
            if timecode.is_none() {
                if let Some(scale) = field(self.video, "time_base")
                    .split_once('/')
                    .and_then(|(_, d)| d.parse::<i32>().ok())
                    .filter(|d| *d > 0)
                {
                    cmd.arg("-video_track_timescale").arg(scale.to_string());
                }
            }
            if self.options.speed == Speed::Fast {
                cmd.args(["-tag:v:0", "hvc1"]);
            }
            cmd.args([
                "-movflags",
                if self.colors.reserved() {
                    "+use_metadata_tags+faststart+write_colr"
                } else {
                    "+use_metadata_tags+faststart"
                },
            ]);
        }
        cmd.args([
            "-y",
            "-progress",
            "pipe:1",
            "-stats_period",
            "0.25",
            "-nostats",
        ])
        .arg(target);
        cmd
    }
}

fn decode_check(r: &Runner, path: &Path) -> Result<()> {
    r.run(
        r.tools
            .command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(path)
            .args(["-map", "0:v?", "-map", "0:a?", "-f", "null", "-"]),
    )?;
    Ok(())
}
fn audio_timestamp_error(message: &str) -> Option<(usize, &str)> {
    message.lines().find_map(|line| {
        if !line.to_ascii_lowercase().contains("non-monotonic dts") {
            return None;
        }
        let (_, stream) = line.split_once("[aost#0:")?;
        let (index, rest) = stream.split_once('/')?;
        Some((index.parse().ok()?, rest.split_whitespace().next()?))
    })
}
fn error_track(message: &str) -> Option<String> {
    message.lines().find_map(|line| {
        for (marker, kind) in [
            ("[aist#0:", "audio"),
            ("[vist#0:", "video"),
            ("[aost#0:", "audio"),
            ("[vost#0:", "video"),
        ] {
            if let Some((_, rest)) = line.split_once(marker) {
                let index = rest.split(|c: char| !c.is_ascii_digit()).next()?;
                if !index.is_empty() {
                    return Some(format!("{kind} #{index}"));
                }
            }
        }
        None
    })
}
fn can_copy_audio(codec: &str, matroska: bool) -> bool {
    matches!(
        codec,
        "aac" | "opus" | "mp3" | "alac" | "ac3" | "eac3" | "flac"
    ) || matroska
        && matches!(
            codec,
            "vorbis" | "dts" | "truehd" | "mp2" | "pcm_s16le" | "pcm_s24le" | "pcm_s32le"
        )
}

fn diagnostic_error(error: &anyhow::Error) -> String {
    let message = format!("{error:#}");
    let line = message
        .lines()
        .find(|line| {
            let s = line.to_ascii_lowercase();
            s.contains("non-monotonic")
                || s.contains("corrupt")
                || s.contains("error submitting")
                || s.contains("not supported")
                || s.contains("invalid data")
        })
        .or_else(|| message.lines().next())
        .unwrap_or("Unknown error");
    line.chars().take(550).collect()
}

pub fn encode(
    r: &Runner,
    entry: &Entry,
    src: &Path,
    stage: &Path,
    o: Options,
    diagnostics: &mut Option<VideoDiagnostics>,
) -> Result<Decision> {
    let d = diagnostics.insert(VideoDiagnostics::new(o, VideoStage::Probe));
    let result = encode_video(r, entry, src, stage, o, d);
    if let Err(error) = &result {
        d.detail.get_or_insert_with(|| diagnostic_error(error));
    }
    result
}

fn encode_video(
    r: &Runner,
    entry: &Entry,
    src: &Path,
    stage: &Path,
    o: Options,
    d: &mut VideoDiagnostics,
) -> Result<Decision> {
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
    d.stage = VideoStage::Admission;
    d.track = Some(format!("video #{}", s["index"]));
    let subtitles = streams.iter().any(|v| field(v, "codec_type") == "subtitle");
    let matroska = archive || subtitles;
    let matrix_reason = if matroska {
        "videoDisplayMatrixMkv"
    } else {
        "videoDisplayMatrix"
    };
    let matrix = display::DisplayMatrix::read(s).context(matrix_reason)?;
    if matroska && matrix.needs_mp4() {
        d.detail = Some(format!(
            "Source {matrix:?} contains translation or perspective"
        ));
        return Ok(Keep(matrix_reason));
    }
    let packets = optional_measurement(r, timeline::Timeline::packets(r, src, s))?;
    d.duration_adjustment = packets.as_ref().and_then(|p| p.adjustment(&input));
    let duration = d.duration_adjustment.as_ref().map_or_else(
        || number(&input["format"]["duration"]),
        |a| a.effective_seconds,
    );
    if !duration.is_finite() || duration <= 0. {
        return Ok(Skip("damaged"));
    }
    let declared = number(&s["bit_rate"]);
    let rate = if d.duration_adjustment.is_none() && declared.is_finite() && declared > 0. {
        Some(declared)
    } else {
        packets.as_ref().and_then(|p| p.rate())
    };
    let route = if archive {
        Admission::Encode
    } else {
        admission(s, rate, duration)
    };
    if let Some(packets) = packets {
        if packets
            .conflicting_payloads(r, src)
            .context("could not verify source packets with the same timestamp")
            .context("quality")?
        {
            d.track = Some(format!("video #{}", s["index"]));
            // Corrupt streams can also contain duplicate timestamps. Distinguish
            // unreadable source data from a decodable but ambiguous edit list.
            if let Err(error) = decode_check(r, src) {
                if is_no_space(&error) {
                    return Err(error);
                }
                r.check()?;
                d.detail = Some(diagnostic_error(&error));
                if error.to_string().to_lowercase().contains("decod") {
                    d.track = error_track(&error.to_string()).or_else(|| d.track.take());
                    return Ok(Skip("damaged"));
                }
            }
            d.detail = Some("Different source video packets share a presentation timestamp".into());
            return Ok(Keep("sourceVideoTimestamps"));
        }
    }
    if route == Admission::Protect {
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
    if !matroska
        && !matrix.is_identity()
        && field(&input["format"], "format_name")
            .split(',')
            .any(|name| name == "mov")
    {
        matrix.mp4_track(src, s, false).context(matrix_reason)?;
    }
    let mut encoding = Encoding {
        video: s,
        streams,
        options: o,
        rate,
        matroska,
        colors: color::Colors::read(r, src, s).context("videoColor")?,
        copy_retries: Vec::new(),
    };
    let timecode = timecode::Track::from_input(streams, s, encoding.matroska)?;
    if route == Admission::Sample {
        d.stage = VideoStage::Sampling;
        let trial = sample::measure(r, src, duration, &encoding);
        d.sample_error = trial.as_ref().err().map(diagnostic_error);
        let estimate = optional_measurement(r, trial)?;
        if let Some(bytes) = estimate {
            d.sample_gain_percent = Some(bytes.gain_percent());
            if bytes.low_gain() {
                return Ok(Keep("sampleLowGain4"));
            }
        }
    }
    d.stage = VideoStage::Encoding;
    d.track = None;
    let target = stage.join(if encoding.matroska {
        "encoded.mkv"
    } else {
        "encoded.mp4"
    });
    (r.progress)(FileProgress::Encoding { fraction: None });
    loop {
        let mut cmd = encoding.full_command(r, src, &target, timecode.as_ref());
        let Err(error) = r.execute(&mut cmd, Some(duration)) else {
            break;
        };
        if is_no_space(&error) {
            return Err(error);
        }
        r.check()?;
        d.candidate_bytes = std::fs::metadata(&target).ok().map(|f| f.len());
        let message = error.to_string();
        let detail = message.to_ascii_lowercase();
        if let Some((track, encoder)) = audio_timestamp_error(&message) {
            let mapped = streams.iter().filter(|s| !timecode::is_track(s)).nth(track);
            if let Some(stream) = mapped.filter(|a| field(a, "codec_type") == "audio") {
                let ordinal = encoding
                    .audio()
                    .position(|a| a["index"] == stream["index"])
                    .context("missing audio stream")?;
                if encoder == "libopus"
                    && can_copy_audio(field(stream, "codec_name"), encoding.matroska)
                    && !encoding.copy_retries.contains(&ordinal)
                {
                    encoding.copy_retries.push(ordinal);
                    d.audio_copy_retries.push(ordinal);
                    continue;
                }
                d.track = Some(format!("audio #{}", stream["index"]));
                d.detail = Some(diagnostic_error(&error));
                return Ok(Skip("audioTimestamps"));
            }
        }
        d.track = error_track(&message);
        d.detail = Some(diagnostic_error(&error));
        if subtitles && detail.contains("subtitle codec") && detail.contains("not supported") {
            return Ok(Keep("subtitleUnsupported"));
        }
        if detail.contains("codec not currently supported in container")
            || detail.contains("only audio, video, and subtitles are supported for matroska")
        {
            return Ok(Keep("videoTrackUnsupported"));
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
    d.candidate_bytes = Some(std::fs::metadata(&target)?.len());
    d.stage = VideoStage::Metadata;
    if !encoding.matroska {
        encoding
            .colors
            .mp4_fields(&target, o.speed, true)
            .context("videoColor")?;
    }
    if !encoding.matroska && streams.iter().any(cover::attached) {
        d.track = Some("attached_pic".into());
        cover::restore_mp4(r, src, &target, streams).context("videoCover")?;
    }
    if let Some(track) = &timecode {
        track
            .restore_enabled_flag(&target)
            .context("videoTimecode")?;
    }
    d.track = None;
    metadata::inherit(r, src, &target, false).context("metadata")?;
    if !matroska && !matrix.is_identity() {
        // ExifTool may have rewritten moov. Patch only the staged main track
        // after that rewrite, then probe the finished file afresh below.
        d.track = Some(format!("video #{}", s["index"]));
        let staged = probe(r, &target).context(matrix_reason)?;
        matrix
            .mp4_track(&target, main_video(&staged).context(matrix_reason)?, true)
            .context(matrix_reason)?;
    }
    d.candidate_bytes = Some(std::fs::metadata(&target)?.len());
    d.stage = VideoStage::Verification;
    let encoded = probe(r, &target)?;
    if let Some(track) = timecode {
        track
            .verify(r, src, &target, &encoded)
            .context("videoTimecode")?;
    }
    let outputs = encoded["streams"].as_array().context("quality")?;
    if streams.iter().any(cover::attached) {
        d.track = Some("attached_pic".into());
    }
    cover::verify(r, src, &target, streams, outputs).context("videoCover")?;
    let out = main_video(&encoded).context("quality")?;
    d.track = Some(format!("video #{}", s["index"]));
    if display::DisplayMatrix::read(out).context(matrix_reason)? != matrix {
        d.detail = Some(format!("Output does not reproduce source {matrix:?}"));
        return Ok(Keep(matrix_reason));
    }
    if !matroska && !matrix.is_identity() {
        matrix
            .mp4_track(&target, out, false)
            .context(matrix_reason)?;
    }
    if !encoding.matroska {
        encoding
            .colors
            .mp4_fields(&target, o.speed, false)
            .context("videoColor")?;
    }
    encoding
        .colors
        .verify(r, &target, out)
        .context("videoColor")?;
    timeline::verify(
        r,
        src,
        &target,
        s,
        out,
        number(&input["format"]["start_time"]),
        if encoding.matroska {
            0.0
        } else {
            number(&encoded["format"]["start_time"])
        },
    )
    .context("quality")?;
    let mut out_duration = number(&encoded["format"]["duration"]);
    if d.duration_adjustment.is_some() || out_duration <= 0. {
        if let Some(adjusted) = timeline::Timeline::packets(r, &target, out)?.adjustment(&encoded) {
            out_duration = adjusted.effective_seconds;
        }
    }
    if let Err(error) = verify_streams(&input, &encoded, duration, out_duration, d) {
        if error.to_string() == "metadata" {
            return Err(error);
        }
        return Err(error.context("quality"));
    }
    if !hdr.is_empty() {
        let encoded_hdr = hdr_data(r, &target)?;
        ensure!(hdr.iter().all(|d| encoded_hdr.contains(d)), "hdr");
    }
    if archive && hash_video(r, src, pix)? != hash_video(r, &target, pix)? {
        bail!("quality");
    }
    decode_check(r, &target)?;
    d.track = None;
    Ok(Candidate(
        target,
        if archive { "lossless" } else { "video" },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Output;
    use serde_json::json;

    #[test]
    fn admits_4k_lectures_and_protects_low_rate_video() {
        use Admission::*;
        let stream =
            json!({"codec_name":"hevc","width":3840,"height":2160,"avg_frame_rate":"25/1"});
        let route = |rate, seconds| admission(&stream, Some(rate), seconds);
        assert_eq!(route(3_902_141., 4636.), Sample);
        assert_eq!(route(7_332_356., 3834.), Sample);
        assert_eq!(route(1_200_000., 3600.), Protect);
        assert_eq!(route(2_000_000., 180.), Protect);
        assert_eq!(route(2_000_001., 179.99), Encode);
        assert_eq!(route(2_000_001., 180.), Sample);
        assert_eq!(route(14_999_999., 180.), Sample);
        assert_eq!(route(15_000_000., 180.), Encode);
        for unknown in [None, Some(0.), Some(f64::NAN)] {
            assert_eq!(admission(&stream, unknown, 180.), Encode);
        }
        for (key, value) in [
            ("avg_frame_rate", json!("0/0")),
            ("codec_name", json!("unknown")),
            ("width", json!(null)),
        ] {
            let mut incomplete = stream.clone();
            incomplete[key] = value;
            assert_eq!(admission(&incomplete, Some(1_200_000.), 180.), Encode);
        }
    }

    #[test]
    fn video_rate_limits_follow_codec_pixel_area_and_frame_rate() {
        for (codec, hd, uhd) in [
            ("hevc", 850_000., 2_000_000.),
            ("vp9", 850_000., 2_000_000.),
            ("h264", 1_150_000., 2_800_000.),
            ("av1", 2_500_000., 6_000_000.),
        ] {
            for (w, h, fps, floor, upper) in [
                (1080, 1920, "25/1", hd, 6_000_000.),
                (3840, 2160, "25/1", uhd, 15_000_000.),
                (1920, 1080, "50/1", 2. * hd, 12_000_000.),
            ] {
                let s = json!({"codec_name":codec,"width":w,"height":h,"avg_frame_rate":fps});
                assert_eq!(admission(&s, Some(floor), 240.), Admission::Protect);
                assert_eq!(admission(&s, Some(floor + 1.), 240.), Admission::Sample);
                assert_eq!(admission(&s, Some(upper), 240.), Admission::Encode);
            }
        }
        // 1440p25 HEVC is about 1.19 Mbps on the calibrated power curve.
        let s = json!({"codec_name":"hevc","width":2560,"height":1440,"avg_frame_rate":"25/1"});
        assert_eq!(admission(&s, Some(1_180_000.), 180.), Admission::Protect);
        assert_eq!(admission(&s, Some(1_200_000.), 180.), Admission::Sample);
    }

    #[test]
    fn builds_audio_options_by_audio_ordinal_codec_channels_and_bitrate() {
        let audio = |codec, channels, rate| {
            json!({
                "codec_type":"audio", "codec_name":codec, "channels":channels, "bit_rate":rate
            })
        };
        let streams = [
            json!({"codec_type":"video"}),
            audio("aac", 1, "48000"),
            json!({"codec_type":"subtitle"}),
            audio("opus", 2, "140000"),
            audio("mp3", 2, "96000"),
            audio("vorbis", 2, "64000"),
            audio("aac", 2, "140001"),
            audio("aac", 6, "96000"),
            audio("pcm_s16le", 1, "64000"),
            audio("aac", 2, "N/A"),
            audio("opus", 8, "256000"),
            audio("mp3", 2, "0"),
            json!({"codec_type":"audio","codec_name":"aac"}),
        ];
        for (mode, speed, matroska) in [
            (Mode::Everyday, Speed::Compact, false),
            (Mode::Everyday, Speed::Fast, false),
            (Mode::Everyday, Speed::Compact, true),
            (Mode::Everyday, Speed::Fast, true),
            (Mode::Archive, Speed::Compact, true),
        ] {
            let mut cmd = Command::new("ffmpeg");
            Encoding {
                video: &streams[0],
                streams: &streams,
                options: Options {
                    mode,
                    speed,
                    output: Output::Mirror,
                },
                rate: None,
                matroska,
                colors: Default::default(),
                copy_retries: Vec::new(),
            }
            .apply(&mut cmd);
            let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
            assert!(args.windows(2).any(|w| w == ["-c", "copy"]));
            let (vorbis_args, other_audio): (Vec<_>, Vec<_>) = args
                .windows(2)
                .filter(|w| w[0].starts_with("-c:a") || w[0].starts_with("-b:a"))
                .map(|w| (w[0], w[1]))
                .partition(|(option, _)| matches!(*option, "-c:a:3" | "-b:a:3"));
            let compact = mode == Mode::Everyday && speed == Speed::Compact;
            let expected_vorbis: &[(&str, &str)] = match (matroska, compact) {
                (false, _) => &[("-c:a:3", "libopus"), ("-b:a:3", "128000")],
                (true, true) => &[("-c:a:3", "copy")],
                (true, false) => &[], // The global copy applies.
            };
            assert_eq!(vorbis_args, expected_vorbis);
            if compact {
                assert_eq!(
                    other_audio,
                    [
                        ("-c:a:0", "copy"),
                        ("-c:a:1", "copy"),
                        ("-c:a:2", "copy"),
                        ("-c:a:4", "libopus"),
                        ("-b:a:4", "128000"),
                        ("-c:a:5", "libopus"),
                        ("-b:a:5", "384000"),
                        ("-c:a:6", "libopus"),
                        ("-b:a:6", "64000"),
                        ("-c:a:7", "libopus"),
                        ("-b:a:7", "128000"),
                        ("-c:a:8", "libopus"),
                        ("-b:a:8", "384000"),
                        ("-c:a:9", "libopus"),
                        ("-b:a:9", "128000"),
                        ("-c:a:10", "libopus"),
                        ("-b:a:10", "64000"),
                    ]
                );
            } else {
                assert!(other_audio.is_empty());
            }
        }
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

    fn audio_hash(r: &Runner, path: &Path) -> Result<Vec<u8>> {
        r.run(
            r.tools
                .command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(path)
                .args([
                    "-map", "0:a:0", "-c", "copy", "-f", "hash", "-hash", "sha256", "-",
                ]),
        )
    }

    #[test]
    fn vorbis_follows_the_output_container() -> Result<()> {
        let root = tempfile::tempdir()?;
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let tools = Tools::locate(&project.join("resources"))?;
        let r = Runner {
            tools: &tools,
            control: &Control::default(),
            volume: root.path(),
            progress: &|_| {},
            avif_jobs: None,
        };
        // A one-second, stereo 880 Hz tone. The bundled engines decode Vorbis.
        let tone = project.join("tests/fixtures/vorbis-tone.mka");
        let plain = root.path().join("plain.mp4");
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=256x144:rate=24",
                    "-i",
                ])
                .arg(&tone)
                .args(["-t", "1", "-c:v", "ffv1", "-c:a", "copy"])
                .arg(&plain),
        )?;
        let info = probe(&r, &plain)?;
        let audio = &info["streams"][1];
        assert_eq!(audio["codec_name"], "vorbis");
        assert_eq!(audio["channels"], 2);
        assert!((1.0..=128_000.0).contains(&number(&audio["bit_rate"])));

        let plain_mkv = root.path().join("plain.mkv");
        r.run(
            tools
                .command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&plain)
                .args(["-map", "0", "-c", "copy"])
                .arg(&plain_mkv),
        )?;
        let captions = root.path().join("captions.srt");
        std::fs::write(&captions, "1\n00:00:00,000 --> 00:00:00,900\nPlume\n")?;
        let subtitled = root.path().join("subtitled.mkv");
        r.run(
            tools
                .command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&plain)
                .arg("-i")
                .arg(&captions)
                .args(["-map", "0", "-map", "1:s", "-c", "copy"])
                .arg(&subtitled),
        )?;
        let scan = Scan::read(root.path(), &tools)?;
        for (source, speed, ext, codec) in [
            (&plain, Speed::Compact, "mp4", "opus"),
            (&plain, Speed::Fast, "mp4", "opus"),
            (&plain_mkv, Speed::Compact, "mp4", "opus"),
            (&plain_mkv, Speed::Fast, "mp4", "opus"),
            (&subtitled, Speed::Fast, "mkv", "vorbis"),
        ] {
            let entry = scan
                .files
                .iter()
                .find(|e| e.path.file_name() == source.file_name())
                .context("fixture")?;
            let stage = tempfile::tempdir()?;
            let decision = encode(
                &r,
                entry,
                source,
                stage.path(),
                Options {
                    mode: Mode::Everyday,
                    speed,
                    output: Output::Mirror,
                },
                &mut None,
            )?;
            if speed == Speed::Fast && matches!(decision, Decision::Keep("hardwareUnavailable")) {
                continue;
            }
            let Decision::Candidate(file, _) = decision else {
                bail!("expected {codec} in {ext}");
            };
            assert_eq!(file.extension().unwrap(), ext);
            let output = probe(&r, &file)?;
            assert_eq!(output["streams"][1]["codec_name"], codec);
            assert_eq!(output["streams"][1]["channels"], 2);
            if codec == "vorbis" {
                assert_eq!(audio_hash(&r, source)?, audio_hash(&r, &file)?);
            }
        }
        Ok(())
    }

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
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=48000:cl=5.1",
                    "-map",
                    "0:v:0",
                    "-map",
                    "1:a:0",
                    "-map",
                    "2:a:0",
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
                &mut None,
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
            assert_eq!(info["streams"][1]["codec_name"], "aac");
            assert_eq!(audio_hash(&r, &file)?, audio_hash(&r, &src)?);
            assert_eq!(info["streams"][2]["channels"], 6);
            assert_eq!(
                info["streams"][2]["codec_name"],
                if codec == "av1" { "opus" } else { "aac" }
            );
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
                &mut None,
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
        assert!(
            timeline::Timeline::packets(&r, &src, video)?
                .rate()
                .unwrap()
                < 200_000.0
        );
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
                &mut None
            )?,
            Decision::Keep("lowRate")
        ));
        Ok(())
    }

    #[test]
    fn long_video_samples_can_keep_encode_or_fall_through_on_incomplete_samples() -> Result<()> {
        let root = tempfile::tempdir()?;
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let control = Control::default();
        let updates = Mutex::new(Vec::new());
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: root.path(),
            avif_jobs: None,
            progress: &|p| updates.lock().unwrap().push(p),
        };
        let base = root.path().join("fixture.mov");
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=144x96:rate=2",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=sample_rate=48000",
                    "-t",
                    "4",
                    "-c:v",
                    "mjpeg",
                    "-q:v",
                    "8",
                    "-c:a",
                    "aac",
                    "-ac",
                    "2",
                    "-b:a",
                    "96k",
                ])
                .arg(&base),
        )?;
        let options = Options {
            mode: Mode::Everyday,
            speed: Speed::Compact,
            output: Output::Mirror,
        };
        let vorbis = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vorbis-tone.mka");
        for (name, video_seconds, audio_source, audio_tracks, keep) in [
            ("lecture.mov", "180", &base, 0, false),
            ("little-to-save.mov", "180", &base, 8, true),
            // The Opus track in an MP4 trial outweighs the savings on this tiny video.
            ("vorbis.mp4", "180", &vorbis, 1, true),
            // The third timestamp is in an audio-only tail. Two successful
            // low-gain measurements must never be enough to retain the file.
            ("incomplete.mov", "105", &base, 8, false),
        ] {
            let src = root.path().join(name);
            let mut cmd = tools.command("ffmpeg");
            cmd.args([
                "-v",
                "error",
                "-stream_loop",
                "-1",
                "-t",
                video_seconds,
                "-i",
            ])
            .arg(&base)
            .args(["-stream_loop", "-1", "-i"])
            .arg(audio_source)
            .args(["-map", "0:v:0"]);
            for _ in 0..audio_tracks {
                cmd.args(["-map", "1:a:0"]);
            }
            r.run(cmd.args(["-t", "180", "-c", "copy"]).arg(&src))?;
            let scan = Scan::read(root.path(), &tools)?;
            let entry = scan
                .files
                .iter()
                .find(|e| e.path.file_name() == src.file_name())
                .context("fixture")?;
            let stage = tempfile::tempdir()?;
            updates.lock().unwrap().clear();
            let result =
                encode(&r, entry, &src, stage.path(), options, &mut None).with_context(|| name)?;
            let updates = updates.lock().unwrap();
            let samples: Vec<_> = updates
                .iter()
                .filter_map(|p| match p {
                    FileProgress::Sampling { sample } => Some(*sample),
                    _ => None,
                })
                .collect();
            assert_eq!(samples, [1, 2, 3], "{name}");
            assert_eq!(
                updates
                    .iter()
                    .any(|p| matches!(p, FileProgress::Encoding { .. })),
                !keep,
                "{name}"
            );
            if keep {
                assert!(matches!(result, Decision::Keep("sampleLowGain4")), "{name}");
                assert_eq!(std::fs::read_dir(stage.path())?.count(), 0);
            } else {
                assert!(matches!(result, Decision::Candidate(_, "video")), "{name}");
            }
        }

        let stream = serde_json::json!({"width":3840,"height":2160,"codec_name":"av1","avg_frame_rate":"25/1"});
        let unreadable = root.path().join("missing.mkv");
        let measured =
            optional_measurement(&r, timeline::Timeline::packets(&r, &unreadable, &stream))?;
        assert_eq!(
            admission(&stream, measured.and_then(|p| p.rate()), 3600.),
            Admission::Encode
        );
        // Cancellation and disk pauses still interrupt optional measurement.
        for (state, message) in [
            (crate::process::DISK, "lowDisk"),
            (crate::process::CANCEL, "cancelled"),
        ] {
            control.set(state);
            let result =
                optional_measurement(&r, timeline::Timeline::packets(&r, &unreadable, &stream))
                    .map(|_| ());
            assert_eq!(result.unwrap_err().to_string(), message);
        }
        Ok(())
    }
}

#[cfg(test)]
mod mux_regressions {
    use super::*;
    use crate::{
        model::Output,
        process::{Control, Tools},
        scan::Scan,
    };
    use std::fs;

    #[test]
    fn retries_only_the_conflicting_audio_and_preserves_xmp_and_cover() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let ctl = Control::default();
        let r = Runner {
            tools: &tools,
            control: &ctl,
            volume: root,
            progress: &|_| {},
            avif_jobs: None,
        };
        let base = root.join("base.mp4");
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x180:rate=25",
                    "-f",
                    "lavfi",
                    "-i",
                    "anoisesrc=r=44100:seed=1",
                    "-t",
                    "2",
                    "-c:v",
                    "mjpeg",
                    "-q:v",
                    "2",
                    "-c:a",
                    "aac",
                    "-ac",
                    "2",
                    "-b:a",
                    "192k",
                ])
                .arg(&base),
        )?;
        let uneven = root.join("uneven.mp4");
        // Two short but strictly increasing AAC packet intervals. Opus would
        // write backwards DTS after resampling; copying the original is valid.
        r.run(
            tools
                .command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&base)
                .args([
                    "-c",
                    "copy",
                    "-bsf:a",
                    "setts=ts='if(lt(PTS,0),PTS,if(lt(PTS,2048),PTS*62/1024,PTS-1924))'",
                ])
                .arg(&uneven),
        )?;
        let cover = root.join("cover.png");
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=red:size=32x32",
                    "-frames:v",
                    "1",
                ])
                .arg(&cover),
        )?;
        let dir = root.join("input");
        fs::create_dir(&dir)?;
        let src = dir.join("clip.mp4");
        r.run(
            tools
                .command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&base)
                .arg("-i")
                .arg(&uneven)
                .arg("-i")
                .arg(&cover)
                .args([
                    "-map",
                    "0:v",
                    "-map",
                    "0:a",
                    "-map",
                    "1:a",
                    "-map",
                    "2:v",
                    "-c",
                    "copy",
                    "-disposition:v:1",
                    "attached_pic",
                ])
                .arg(&src),
        )?;
        let packet = root.join("original.xmp");
        fs::write(&packet,br#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Plume original toolkit"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:p="urn:plume:opaque" p:private="unaltered"/></rdf:RDF></x:xmpmeta>"#)?;
        let mut write = std::ffi::OsString::from("-XMP<=");
        write.push(&packet);
        r.run(
            tools
                .command("exiftool")
                .arg("-overwrite_original")
                .arg(write)
                .arg(&src),
        )?;
        let job = crate::store::Store::create(
            &root.join("queue"),
            Scan::read(&dir, &tools)?,
            Options {
                mode: Mode::Everyday,
                speed: Speed::Compact,
                output: Output::Mirror,
            },
        )?;
        let row = job.run_file(0, &r)?;
        assert_eq!(row.status, crate::model::Status::Compressed, "{row:?}");
        let d = row.diagnostics.unwrap();
        assert_eq!(d.stage, VideoStage::Complete);
        assert_eq!(d.audio_copy_retries, [1]);
        assert_eq!(d.candidate_bytes, Some(row.after));
        let dst = job.manifest.output.join(row.result.unwrap());
        let a = probe(&r, &src)?;
        let b = probe(&r, &dst)?;
        assert_eq!(b["streams"][1]["codec_name"], "opus");
        assert_eq!(b["streams"][2]["codec_name"], "aac");
        assert!(cover::attached(&b["streams"][3]));
        cover::verify(
            &r,
            &src,
            &dst,
            a["streams"].as_array().unwrap(),
            b["streams"].as_array().unwrap(),
        )?;
        let xmp = |f: &Path| r.run(tools.command("exiftool").args(["-a", "-b", "-XMP"]).arg(f));
        let original = xmp(&src)?;
        assert!(!original.is_empty());
        assert_eq!(original, xmp(&dst)?);
        let audio = |f: &Path| {
            r.run(
                tools
                    .command("ffmpeg")
                    .args(["-v", "error", "-i"])
                    .arg(f)
                    .args([
                        "-map", "0:a:1", "-c", "copy", "-f", "hash", "-hash", "sha256", "-",
                    ]),
            )
        };
        assert_eq!(audio(&src)?, audio(&dst)?);
        Ok(())
    }
}
