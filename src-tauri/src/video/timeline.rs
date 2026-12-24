use super::{field, number, Runner};
use crate::model::DurationAdjustment;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::{self, BufRead, BufReader},
    path::Path,
};

fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split('|')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

#[derive(Default)]
pub(super) struct Timeline {
    pts: Vec<i64>,
    last: Option<(i64, i64)>,
    bytes: u64,
    tick: f64,
}

impl Timeline {
    fn read(r: &Runner, path: &Path, stream: &Value, decoded: bool) -> Result<Self> {
        let (n, d) = field(stream, "time_base")
            .split_once('/')
            .context("missing video clock")?;
        let tick = n.parse::<f64>()? / d.parse::<f64>()?;
        ensure!(tick.is_finite() && tick > 0.0, "invalid video clock");
        let mut cmd = r.tools.command("ffprobe");
        cmd.args(["-v", "error", "-select_streams", "v:0"]);
        if decoded {
            cmd.args([
                "-show_frames",
                "-show_entries",
                "frame=best_effort_timestamp,duration",
            ]);
        } else {
            cmd.args([
                "-show_packets",
                "-show_entries",
                "packet=pts,duration,size,flags",
            ]);
        }
        cmd.args(["-of", "compact=p=0"]).arg(path);
        let mut times = r.read_output(&mut cmd, |out| {
            let mut times = Self {
                tick,
                ..Self::default()
            };
            for line in BufReader::new(out).lines() {
                let line = line?;
                let key = if decoded {
                    "best_effort_timestamp"
                } else {
                    "pts"
                };
                let Some(stamp) = value(&line, key) else {
                    continue;
                };
                if value(&line, "flags").is_some_and(|f| f.contains('D')) {
                    continue;
                }
                let pts: i64 = stamp.parse().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "missing presentation timestamp")
                })?;
                let duration = value(&line, "duration")
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(0);
                if times.last.is_none_or(|(last, _)| pts > last) {
                    times.last = Some((pts, duration));
                }
                times.pts.push(pts);
                if !decoded {
                    let size = value(&line, "size")
                        .and_then(|s| s.parse::<u64>().ok())
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "missing packet size")
                        })?;
                    times.bytes += size;
                }
            }
            Ok(times)
        })?;
        ensure!(!times.pts.is_empty(), "empty video timeline");
        // Packet order can differ from presentation order for B-frames.
        if !decoded {
            times.pts.sort_unstable();
        } else if let Some((last, duration)) = &mut times.last {
            // Some decoders omit the last frame's duration. Use the end of the
            // video track, never the container (which may include a long audio tail).
            if *duration <= 0 {
                if let (Some(start), Some(length)) =
                    (stream["start_pts"].as_i64(), stream["duration_ts"].as_i64())
                {
                    if let Some(hold) = start
                        .checked_add(length)
                        .and_then(|end| end.checked_sub(*last))
                    {
                        *duration = hold;
                    }
                }
            }
        }
        Ok(times)
    }
    pub(super) fn packets(r: &Runner, path: &Path, stream: &Value) -> Result<Self> {
        Self::read(r, path, stream, false)
    }
    fn end(&self) -> Option<f64> {
        let (pts, duration) = self.last?;
        (duration > 0).then_some((pts as f64 + duration as f64) * self.tick)
    }
    fn span(&self) -> Option<f64> {
        let span = self.end()? - *self.pts.first()? as f64 * self.tick;
        (span > 0.).then_some(span)
    }
    pub(super) fn rate(&self) -> Option<f64> {
        Some(self.bytes as f64 * 8.0 / self.span()?).filter(|v| *v > 0.)
    }
    pub(super) fn conflicting_payloads(&self, r: &Runner, path: &Path) -> Result<bool> {
        let duplicates: HashSet<_> = self
            .pts
            .windows(2)
            .filter(|w| w[0] == w[1])
            .map(|w| w[0])
            .collect();
        if duplicates.is_empty() {
            return Ok(false);
        }
        r.read_output(
            r.tools
                .command("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_packets",
                    "-show_data_hash",
                    "sha256",
                    "-show_entries",
                    "packet=pts,flags,data_hash",
                    "-of",
                    "compact=p=0",
                ])
                .arg(path),
            |out| {
                let mut seen = HashMap::new();
                let mut conflict = false;
                for line in BufReader::new(out).lines() {
                    let line = line?;
                    if value(&line, "flags").is_some_and(|f| f.contains('D')) {
                        continue;
                    }
                    if let Some(pts) = value(&line, "pts")
                        .and_then(|v| v.parse::<i64>().ok())
                        .filter(|p| duplicates.contains(p))
                    {
                        let hash = value(&line, "data_hash")
                            .filter(|h| h.starts_with("SHA256:"))
                            .ok_or_else(|| {
                                io::Error::new(io::ErrorKind::InvalidData, "missing packet hash")
                            })?;
                        if seen
                            .insert(pts, hash.to_owned())
                            .is_some_and(|old| old != hash)
                        {
                            conflict = true;
                        }
                    }
                }
                Ok(conflict)
            },
        )
    }

    pub(super) fn adjustment(&self, probe: &Value) -> Option<DurationAdjustment> {
        let format = &probe["format"];
        let declared = number(&format["duration"]);
        let start = number(&format["start_time"]);
        let mut end = self.end()? - start;
        let mut all_timed = true;
        for s in probe["streams"].as_array()? {
            if field(s, "codec_type") == "video" || s["disposition"]["attached_pic"] == 1 {
                continue;
            }
            let seconds = number(&s["duration"]);
            if seconds > 0. {
                end = end.max(number(&s["start_time"]) - start + seconds);
            } else {
                all_timed = false;
            }
        }
        // An audio-only tail is legitimate. Shorten a long header only when
        // every other track has an independently known end.
        let tolerance = (end * 0.02).max(0.5);
        if end <= 0.
            || !(declared <= 0.
                || end - declared > tolerance
                || (all_timed && declared - end > tolerance))
        {
            return None;
        }
        Some(DurationAdjustment {
            container_seconds: (declared > 0.).then_some(declared),
            video_packet_seconds: self.span()?,
            effective_seconds: end,
        })
    }
}

pub(super) fn verify(
    r: &Runner,
    src: &Path,
    dst: &Path,
    main: &Value,
    encoded: &Value,
    src_start: f64,
    dst_start: f64,
) -> Result<()> {
    let a = Timeline::read(r, src, main, true)?;
    let b = Timeline::read(r, dst, encoded, true)?;
    compare(&a, &b, src_start, dst_start, super::fps(main))
}

fn compare(
    a: &Timeline,
    b: &Timeline,
    src_start: f64,
    dst_start: f64,
    frame_rate: Option<f64>,
) -> Result<()> {
    ensure!(
        a.pts.len() == b.pts.len(),
        "displayed frame count {} → {}",
        a.pts.len(),
        b.pts.len()
    );
    // Allow container tick rounding (not a whole frame). Compare both
    // clocks relative to the container origin so A/V offsets are retained.
    let tol = (a.tick.max(b.tick) + 0.000001).clamp(0.001, 0.005);
    for (i, (x, y)) in a.pts.iter().zip(&b.pts).enumerate() {
        let delta = (*x as f64 * a.tick - src_start) - (*y as f64 * b.tick - dst_start);
        ensure!(
            delta.abs() <= tol,
            "display time of frame {} differs by {:.6} s",
            i + 1,
            delta
        );
    }
    if let Some(end) = a.end() {
        let out = b.end().context("missing final frame duration")?;
        // Some muxers assign one nominal sample duration to the final frame.
        // Allow at most one frame (50 ms maximum) at the end only; start times
        // above are always checked at the precision of the clocks.
        let tail_tol = frame_rate
            .map(|fps| (1.0 / fps).min(0.050))
            .unwrap_or(tol)
            .max(tol);
        ensure!(
            ((end - src_start) - (out - dst_start)).abs() <= tail_tol,
            "last displayed frame end {:.6} → {:.6} s",
            end - src_start,
            out - dst_start
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        media::Decision,
        model::{Mode, Options, Output, Speed},
        process::{Control, Tools},
        scan::Scan,
        video::{encode, probe},
    };
    use serde_json::json;

    fn milliseconds(pts: &[i64], last: i64) -> Timeline {
        Timeline {
            pts: pts.to_vec(),
            last: Some((*pts.last().unwrap(), last)),
            bytes: 60_000,
            tick: 0.001,
        }
    }
    #[test]
    fn measures_truncated_webm_headers_but_preserves_audio_tails() {
        let samples = milliseconds(&[0, 1000, 2000, 3000], 33);
        let mut input = json!({"format":{"duration":"0.033"},"streams":[{"codec_type":"video"}]});
        let observed = samples.adjustment(&input).unwrap();
        assert!((observed.effective_seconds - 3.033).abs() < 1e-9);
        assert!((samples.rate().unwrap() - 480_000. / 3.033).abs() < 1e-6);
        input["format"]["duration"] = json!("180");
        input["streams"]
            .as_array_mut()
            .unwrap()
            .push(json!({"codec_type":"audio","duration":"180"}));
        assert!(samples.adjustment(&input).is_none());
        input["streams"][1] = json!({"codec_type":"audio"});
        assert!(samples.adjustment(&input).is_none());
    }
    #[test]
    fn checks_each_display_time_and_the_final_hold() {
        let source = milliseconds(&[0, 4, 49, 100], 12);
        let mux = milliseconds(&[0, 4, 49, 100], 37);
        assert!(compare(&source, &mux, 0., 0., Some(25.)).is_ok());
        assert!(compare(
            &source,
            &milliseconds(&[0, 33, 49, 100], 12),
            0.,
            0.,
            Some(25.)
        )
        .is_err());
        assert!(compare(&source, &milliseconds(&[0, 4, 100], 12), 0., 0., Some(25.)).is_err());
        assert!(compare(
            &milliseconds(&[0, 4, 49, 100], 1000),
            &mux,
            0.,
            0.,
            Some(25.)
        )
        .is_err());
    }

    #[test]
    fn encodes_distinct_frames_three_milliseconds_apart_on_the_source_clock() -> Result<()> {
        let work = tempfile::tempdir()?;
        let src = work.path().join("variable-rate.mp4");
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let control = Control::default();
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: work.path(),
            progress: &|_| {},
            avif_jobs: None,
        };
        // Frames 0 and 1 fall within one nominal 25 fps tick. Encoding on
        // that clock collapses them and makes the MP4 muxer reject the file.
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=160x96:rate=25",
                    "-frames:v",
                    "12",
                    "-vf",
                    "settb=1/90000,setpts='if(eq(N,1),270,N*3600)'",
                    "-fps_mode",
                    "passthrough",
                    "-enc_time_base:v",
                    "1/90000",
                    "-video_track_timescale",
                    "90000",
                    "-c:v",
                    "mjpeg",
                    "-q:v",
                    "2",
                ])
                .arg(&src),
        )?;
        let scan = Scan::read(work.path(), &tools)?;
        let stage = tempfile::tempdir_in(work.path())?;
        let options = Options {
            mode: Mode::Everyday,
            output: Output::Mirror,
            speed: Speed::Compact,
        };
        let Decision::Candidate(dst, _) =
            encode(&r, &scan.files[0], &src, stage.path(), options, &mut None)?
        else {
            anyhow::bail!("expected a verified MP4 candidate");
        };
        let source = probe(&r, &src)?;
        let target = probe(&r, &dst)?;
        let (a, b) = (&source["streams"][0], &target["streams"][0]);
        assert_eq!(a["time_base"], "1/90000");
        assert_eq!(a["time_base"], b["time_base"]);
        let source = Timeline::read(&r, &src, a, true)?;
        assert_eq!(source.pts[..3], [0, 270, 7200]);
        assert_eq!(source.pts, Timeline::read(&r, &dst, b, true)?.pts);
        Ok(())
    }
}
