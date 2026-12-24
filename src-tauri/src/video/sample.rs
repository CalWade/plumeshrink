use super::{ffmpeg_input, fps, Encoding};
use crate::{model::FileProgress, process::Runner};
use anyhow::{ensure, Context, Result};
use std::{path::Path, str};

const WARMUP: f64 = 0.5;
const WINDOW: f64 = 1.5;

#[derive(Default)]
pub(super) struct SampleBytes {
    original: u64,
    encoded: u64,
}

impl SampleBytes {
    pub(super) fn gain_percent(&self) -> f64 {
        100.0 * (1.0 - self.encoded as f64 / self.original as f64)
    }

    pub(super) fn low_gain(&self) -> bool {
        u128::from(self.encoded) * 100 > u128::from(self.original) * 96
    }
}

pub(super) fn measure(
    r: &Runner,
    src: &Path,
    duration: f64,
    encoding: &Encoding,
) -> Result<SampleBytes> {
    let tracks = 1 + encoding.audio().count();
    let fps = fps(encoding.video).context("missing frame rate")?;
    let mut totals = SampleBytes::default();
    for (i, at) in [0.2, 0.5, 0.8].into_iter().enumerate() {
        (r.progress)(FileProgress::Sampling {
            sample: (i + 1) as u8,
        });
        let mut cmd = ffmpeg_input(r, src, Some(duration * at - WARMUP));
        // The first group uses the chosen profile, the second copies the same
        // input packets. framecrc reports payload sizes without writing clips.
        cmd.args([
            "-map", "0:v:0", "-map", "0:a?", "-map", "0:v:0", "-map", "0:a?",
        ]);
        encoding.apply(&mut cmd);
        cmd.arg("-t").arg((WARMUP + WINDOW).to_string()).args([
            "-copyinkf",
            "-avoid_negative_ts",
            "disabled",
            "-f",
            "framecrc",
            "pipe:1",
        ]);
        let bytes = packet_sizes(&r.run(&mut cmd)?, tracks, fps)?;
        totals.original += bytes.original;
        totals.encoded += bytes.encoded;
    }
    Ok(totals)
}

#[derive(Default, Clone)]
struct Track {
    time_base: f64,
    packets: usize,
    bytes: u64,
    first: Option<f64>,
    end: f64,
}

fn packet_sizes(stats: &[u8], group_size: usize, fps: f64) -> Result<SampleBytes> {
    let mut tracks = vec![Track::default(); group_size * 2];
    let mut warmed_up = false;
    for line in str::from_utf8(stats)?.lines() {
        if let Some(header) = line.strip_prefix("#tb ") {
            let (index, ratio) = header.split_once(':').context("missing time base")?;
            let (n, d) = ratio.trim().split_once('/').context("invalid time base")?;
            let time_base = n.parse::<f64>()? / d.parse::<f64>()?;
            ensure!(
                time_base.is_finite() && time_base > 0.0,
                "invalid time base"
            );
            tracks
                .get_mut(index.parse::<usize>()?)
                .context("unknown track")?
                .time_base = time_base;
        } else if !line.starts_with('#') && !line.is_empty() {
            // framecrc columns: stream index, DTS, PTS, duration, size, checksum.
            let mut columns = line.split(',').map(str::trim);
            let index = columns.next().context("missing track")?.parse::<usize>()?;
            let track = tracks.get_mut(index).context("unknown track")?;
            ensure!(track.time_base > 0.0, "missing time base");
            let pts = columns.nth(1).context("missing PTS")?.parse::<i64>()?;
            let timestamp = pts as f64 * track.time_base;
            if index == 0 && (0.0..WARMUP).contains(&timestamp) {
                warmed_up = true;
            }
            // Exclude seek preroll, the trial encoder's artificial first
            // keyframe, and reordered packets outside the presentation window.
            if (WARMUP..WARMUP + WINDOW).contains(&timestamp) {
                let duration = columns.next().context("missing duration")?.parse::<u64>()?;
                let size = columns.next().context("missing size")?.parse::<u64>()?;
                track.packets += 1;
                track.bytes += size;
                track.first = Some(track.first.map_or(timestamp, |t| t.min(timestamp)));
                track.end = track.end.max(timestamp + duration as f64 * track.time_base);
            }
        }
    }
    let (encoded, original) = tracks.split_at(group_size);
    ensure!(warmed_up, "missing video preroll");
    let frame = 1.0 / fps;
    for video in [&original[0], &encoded[0]] {
        ensure!(
            video.bytes > 0
                && video.first.is_some_and(|t| t <= WARMUP + frame)
                && video.end >= WARMUP + WINDOW - frame,
            "incomplete video sample"
        );
    }
    ensure!(
        original[0].packets == encoded[0].packets,
        "unmatched video frames"
    );
    let mut bytes = SampleBytes::default();
    for (src, dst) in original.iter().zip(encoded) {
        ensure!(
            (src.bytes == 0) == (dst.bytes == 0),
            "unmatched sample tracks"
        );
        bytes.original += src.bytes;
        bytes.encoded += dst.bytes;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_the_same_presentation_window_and_admits_exactly_four_percent() -> Result<()> {
        let stats = b"#tb 0: 1/2\n#tb 1: 1/8\n\
            0, 0, 0, 1, 9000, xx\n0, 1, 1, 1, 96, xx\n0, 2, 3, 1, 96, xx\n0, 3, 2, 1, 96, xx\n\
            1, -4, -4, 4, 8000, xx\n1, 0, 0, 4, 1500, xx\n1, 4, 4, 4, 100, xx\n\
            1, 8, 12, 4, 100, xx\n1, 12, 8, 4, 100, xx\n1, 16, 16, 4, 5000, xx";
        let mut bytes = packet_sizes(stats, 1, 2.)?;
        assert_eq!((bytes.original, bytes.encoded), (300, 288));
        assert!(!bytes.low_gain());
        bytes.encoded += 1;
        assert!(bytes.low_gain());
        assert!(packet_sizes(b"#tb 0: 1/25\n#tb 1: 1/25", 1, 25.).is_err());
        Ok(())
    }
}
