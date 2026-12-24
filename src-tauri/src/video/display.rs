use super::{field, mp4};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{fs::File, os::unix::fs::FileExt, path::Path};

// FFmpeg reports the complete display matrix as three rows of signed integers.
// Retain the fixed-point representation, including translations and perspective.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DisplayMatrix([i32; 9]);

impl DisplayMatrix {
    const IDENTITY: Self = Self([1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30]);

    pub(super) fn read(stream: &Value) -> Result<Self> {
        let mut sides = stream["side_data_list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| field(s, "side_data_type") == "Display Matrix");
        let Some(side) = sides.next() else {
            return Ok(Self::IDENTITY);
        };
        ensure!(sides.next().is_none(), "multiple display matrices");
        let mut rows = field(side, "displaymatrix")
            .lines()
            .filter(|l| !l.trim().is_empty());
        let mut matrix = [0; 9];
        for row in matrix.as_chunks_mut::<3>().0 {
            let (_, cells) = rows
                .next()
                .and_then(|s| s.split_once(':'))
                .context("missing display matrix row")?;
            let mut cells = cells.split_whitespace();
            for value in row {
                *value = cells
                    .next()
                    .context("missing matrix coefficient")?
                    .parse()?;
            }
            ensure!(cells.next().is_none(), "extra matrix coefficient");
        }
        ensure!(rows.next().is_none(), "extra display matrix row");
        Ok(Self(matrix))
    }

    pub(super) fn is_identity(&self) -> bool {
        self == &Self::IDENTITY
    }

    pub(super) fn needs_mp4(&self) -> bool {
        // Matroska projection orientation cannot carry a translated origin
        // or perspective. Other transforms must still round-trip exactly.
        let [_, _, u, _, _, v, x, y, w] = self.0;
        (x, y, u, v, w) != (0, 0, 0, 0, 1 << 30)
    }

    pub(super) fn mp4_track(&self, path: &Path, video: &Value, write: bool) -> Result<()> {
        let id = field(video, "id");
        let id = if let Some(hex) = id.strip_prefix("0x") {
            u32::from_str_radix(hex, 16)?
        } else {
            id.parse()?
        };
        let file = File::options().read(true).write(write).open(path)?;
        let offset = mp4::video_matrix_offset(&file, id)?;
        let mut expected = [0; 36];
        for (slot, coefficient) in expected.as_chunks_mut::<4>().0.iter_mut().zip(self.0) {
            *slot = coefficient.to_be_bytes();
        }
        if write {
            file.write_all_at(&expected, offset)?;
        }
        let mut actual = [0; 36];
        file.read_exact_at(&mut actual, offset)?;
        ensure!(actual == expected, "MP4 tkhd display matrix differs");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        media::Decision,
        model::{Mode, Options, Output, Speed, VideoStage},
        process::{Control, Runner, Tools},
        scan::Scan,
        video::{encode, main_video, probe},
    };
    use std::{fs, process::Command};

    // Decode without baking in rotation. FFmpeg drops the tkhd matrix on
    // transcode, so restore each clip's own matrix, never the other clip's.
    fn uncompressed_mov(runner: &Runner, clip: &Path, raw: &Path) -> Result<()> {
        let matrix = DisplayMatrix::read(main_video(&probe(runner, clip)?)?)?;
        runner.run(
            runner
                .tools
                .command("ffmpeg")
                .args(["-v", "error", "-noautorotate", "-i"])
                .arg(clip)
                .args([
                    "-map",
                    "0:v:0",
                    "-fps_mode",
                    "passthrough",
                    "-c:v",
                    "rawvideo",
                    "-pix_fmt",
                    "uyvy422",
                ])
                .arg(raw),
        )?;
        matrix.mp4_track(raw, main_video(&probe(runner, raw)?)?, true)
    }

    #[test]
    fn mp4_preserves_rotated_translated_playback_and_mkv_keeps_the_original() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("inputs");
        fs::create_dir(&dir)?;
        let source = dir.join("portrait.mov");
        let untransformed = temp.path().join("identity.mov");
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let ctl = Control::default();
        let runner = Runner {
            tools: &tools,
            volume: temp.path(),
            control: &ctl,
            progress: &|_| {},
            avif_jobs: None,
        };
        runner.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=sample_rate=48000",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x180:rate=25",
                    "-t",
                    "1",
                    "-map",
                    "0:a",
                    "-map",
                    "1:v",
                    "-c:a",
                    "aac",
                    "-c:v",
                    "prores_ks",
                    "-pix_fmt",
                    "yuv422p10le",
                ])
                .arg(&untransformed),
        )?;
        fs::copy(&untransformed, &source)?;
        let subs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/timed-caption.mp4");
        let subtitled = dir.join("subtitles.mov");
        runner.run(
            tools
                .command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&source)
                .arg("-i")
                .arg(&subs)
                .args(["-map", "0", "-map", "1:s", "-c", "copy"])
                .arg(&subtitled),
        )?;
        // Even a correct 90° angle alone cannot reproduce the (11, 7) origin.
        let original = DisplayMatrix([0, 65536, 0, -65536, 0, 0, 191 << 16, 7 << 16, 1 << 30]);
        for file in [&source, &subtitled] {
            let input = probe(&runner, file)?;
            let track = main_video(&input)?;
            assert_eq!(track["index"], 1);
            assert!(original
                .mp4_track(file, &input["streams"][0], true)
                .is_err());
            original.mp4_track(file, track, true)?;
            assert_eq!(
                DisplayMatrix::read(main_video(&probe(&runner, file)?)?)?,
                original
            );
        }
        let scan = Scan::read(&dir, &tools)?;
        let options = Options {
            mode: Mode::Everyday,
            output: Output::Mirror,
            speed: Speed::Compact,
        };
        let entry = |path: &Path| {
            scan.files
                .iter()
                .find(|e| e.path.file_name() == path.file_name())
                .unwrap()
        };
        for (file, mode) in [(&subtitled, Mode::Everyday), (&source, Mode::Archive)] {
            let stage = tempfile::tempdir_in(temp.path())?;
            let mut diag = None;
            let result = encode(
                &runner,
                entry(file),
                file,
                stage.path(),
                Options { mode, ..options },
                &mut diag,
            )?;
            assert!(matches!(result, Decision::Keep("videoDisplayMatrixMkv")));
            assert_eq!(diag.unwrap().stage, VideoStage::Admission);
            assert_eq!(fs::read_dir(stage.path())?.count(), 0);
        }
        // Native playback geometry and decoded images are an independent check
        // on both our tkhd writer and FFmpeg's interpretation of the matrix.
        let check = temp.path().join("native-display");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/avfoundation_display.swift");
        runner.run(
            Command::new("/usr/bin/xcrun")
                .arg("swiftc")
                .arg(script)
                .arg("-o")
                .arg(&check),
        )?;
        for speed in [Speed::Compact, Speed::Fast] {
            let stage = tempfile::tempdir_in(temp.path())?;
            let result = encode(
                &runner,
                entry(&source),
                &source,
                stage.path(),
                Options { speed, ..options },
                &mut None,
            )?;
            if speed == Speed::Fast && matches!(result, Decision::Keep("hardwareUnavailable")) {
                continue;
            }
            let Decision::Candidate(output, _) = result else {
                anyhow::bail!("expected verified MP4")
            };
            let out = probe(&runner, &output)?;
            assert_eq!(DisplayMatrix::read(main_video(&out)?)?, original);
            original.mp4_track(&output, main_video(&out)?, false)?;
            let mut result = Command::new(&check).arg(&source).arg(&output).output()?;
            if result.status.code() == Some(77) {
                // The real tracks passed AVFoundation's corner check. On hosts
                // missing a decoder, still require native rendering of both
                // decoded frame sequences with the original timing and matrices.
                eprintln!("{speed:?}: native decoder unavailable, verifying uncompressed video");
                let before = stage.path().join("before.mov");
                let after = stage.path().join("after.mov");
                uncompressed_mov(&runner, &source, &before)?;
                uncompressed_mov(&runner, &output, &after)?;
                result = Command::new(&check).arg(before).arg(after).output()?;
            }
            ensure!(
                result.status.success(),
                "AVFoundation: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        // Match the source rotation but change only the translation. Even a
        // player that normalizes its visible bounding box must report this.
        let wrong = DisplayMatrix([0, 65536, 0, -65536, 0, 0, 180 << 16, 0, 1 << 30]);
        wrong.mp4_track(
            &untransformed,
            main_video(&probe(&runner, &untransformed)?)?,
            true,
        )?;
        let mismatch = runner
            .run(Command::new(&check).arg(&source).arg(&untransformed))
            .unwrap_err();
        assert!(
            mismatch.to_string().contains("Transformed corners differ"),
            "{mismatch:#}"
        );
        Ok(())
    }
}
