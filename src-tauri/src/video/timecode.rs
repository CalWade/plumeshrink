use super::{field, Runner};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{path::Path, process::Command};

mod track_header;

pub(super) fn is_track(stream: &Value) -> bool {
    stream["codec_type"] == "data" && stream["codec_tag_string"] == "tmcd"
}

pub(super) struct Track<'a> {
    stream: &'a Value,
    index: u64,
    timescale: i32,
    default_handlers: bool,
}

impl<'a> Track<'a> {
    pub(super) fn from_input(
        streams: &'a [Value],
        video: &Value,
        matroska: bool,
    ) -> Result<Option<Self>> {
        let mut tracks = streams.iter().filter(|s| is_track(s));
        let Some(stream) = tracks.next() else {
            return Ok(None);
        };
        // The MP4 muxer can recreate one continuous counter linked to the
        // picture. A second counter or a sequence of edits needs its original track.
        let tags = &stream["tags"];
        ensure!(
            !matroska
                && tracks.next().is_none()
                && stream["nb_frames"] == "1"
                && stream["start_pts"].is_i64()
                && stream["duration_ts"].as_i64().is_some_and(|v| v > 0)
                && !field(stream, "extradata_hash").is_empty()
                && !field(tags, "timecode").is_empty()
                && tags["timecode"] == video["tags"]["timecode"],
            "videoTimecode"
        );
        let index = stream["index"].as_u64().context("videoTimecode")?;
        let timescale = field(stream, "time_base")
            .strip_prefix("1/")
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|v| *v > 0)
            .context("videoTimecode")?;
        Ok(Some(Self {
            stream,
            index,
            timescale,
            default_handlers: tags["handler_name"] == "TimeCodeHandler"
                && matches!(field(&video["tags"], "handler_name"), "" | "VideoHandler"),
        }))
    }

    pub(super) fn map(&self, cmd: &mut Command) {
        // Only the identified tmcd is replaced. Keep all other streams mapped.
        cmd.arg("-map")
            .arg(format!("-0:{}", self.index))
            .args(["-write_tmcd", "1", "-video_track_timescale"])
            .arg(self.timescale.to_string());
        if self.default_handlers {
            // Otherwise the muxer reuses the video's label for both tracks.
            cmd.args(["-metadata:s:v:0", "handler_name="]);
        }
    }

    pub(super) fn restore_enabled_flag(&self, staged: &Path) -> Result<()> {
        // FFmpeg always creates its auxiliary track disabled, including when
        // the editing application enabled it on the source movie.
        if self.stream["disposition"]["default"] == 1 {
            track_header::enable_timecode(staged)?;
        }
        Ok(())
    }

    pub(super) fn verify(
        &self,
        runner: &Runner,
        source: &Path,
        output: &Path,
        probe: &Value,
    ) -> Result<()> {
        let streams = probe["streams"].as_array().context("missing streams")?;
        let mut tracks = streams.iter().filter(|s| is_track(s));
        let out = tracks.next().context("missing timecode track")?;
        ensure!(tracks.next().is_none(), "extra timecode track");
        let video = streams
            .iter()
            .find(|s| s["codec_type"] == "video")
            .context("missing video")?;
        let tags = self.stream["tags"]
            .as_object()
            .context("missing timecode")?;
        ensure!(
            video["tags"]["timecode"] == self.stream["tags"]["timecode"]
                && tags
                    .iter()
                    .all(|(key, value)| out["tags"].get(key) == Some(value)),
            "timecode tags or video association changed"
        );
        // The sample description hash covers drop-frame flags, cadence and
        // optional reel information. Compare timing in the original integer units.
        for key in [
            "extradata_hash",
            "time_base",
            "start_pts",
            "duration_ts",
            "nb_frames",
            "disposition",
        ] {
            ensure!(
                !self.stream[key].is_null() && self.stream[key] == out[key],
                "timecode {key} changed"
            );
        }
        let index = out["index"]
            .as_u64()
            .context("missing output stream index")?;
        ensure!(
            packet(runner, source, self.index)? == packet(runner, output, index)?,
            "timecode sample changed"
        );
        Ok(())
    }
}

fn packet(runner: &Runner, path: &Path, index: u64) -> Result<Value> {
    let data = runner.run(
        runner
            .tools
            .command("ffprobe")
            .args(["-v", "error", "-select_streams"])
            .arg(index.to_string())
            .args([
                "-read_intervals",
                "%+#1",
                "-show_packets",
                "-show_entries",
                "packet=pts,duration,size,data_hash",
                "-show_data_hash",
                "sha256",
                "-of",
                "json",
            ])
            .arg(path),
    )?;
    let info: Value = serde_json::from_slice(&data)?;
    let sample = &info["packets"][0];
    ensure!(
        sample["pts"].is_i64()
            && sample["duration"].as_i64().is_some_and(|v| v > 0)
            && sample["size"] == "4"
            && field(sample, "data_hash").starts_with("SHA256:"),
        "incomplete timecode sample"
    );
    Ok(sample.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{FileProgress, Mode, Options, Output, Speed, Status},
        process::{Control, Tools},
        scan::Scan,
        store::Store,
        video::{admission, number, probe, Admission},
    };
    use serde_json::json;

    #[test]
    fn retains_timecode_that_cannot_be_recreated() {
        let video = json!({"codec_type":"video","tags":{"timecode":"00:00:00:00"}});
        let tc = json!({"codec_type":"data","codec_tag_string":"tmcd","index":1,
            "nb_frames":"1","time_base":"1/12800","start_pts":0,"duration_ts":12800,
            "extradata_hash":"SHA256:descriptor","tags":video["tags"]});
        assert!(matches!(
            Track::from_input(std::slice::from_ref(&tc), &video, false),
            Ok(Some(_))
        ));
        let mut edited = tc.clone();
        edited["nb_frames"] = json!("2");
        let mut unlinked = tc.clone();
        unlinked["tags"]["timecode"] = json!("00:01:00:00");
        for (tracks, mkv) in [
            (vec![tc.clone()], true),
            (vec![tc.clone(), tc], false),
            (vec![edited], false),
            (vec![unlinked], false),
        ] {
            assert!(
                matches!(Track::from_input(&tracks, &video, mkv), Err(e) if e.to_string() == "videoTimecode")
            );
        }
    }

    #[test]
    fn keeps_subtitled_timecode_before_matroska_sampling_or_encoding() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let input = temp.path().join("input");
        std::fs::create_dir(&input)?;
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let r = Runner {
            tools: &tools,
            control: &Control::default(),
            volume: temp.path(),
            progress: &|phase| {
                assert!(
                    !matches!(
                        phase,
                        FileProgress::Sampling { .. } | FileProgress::Encoding { .. }
                    ),
                    "Matroska timecode protection must run before {phase:?}"
                );
            },
            avif_jobs: None,
        };
        let captions = temp.path().join("captions.scc");
        // Copy a CEA-608 caption packet into the MOV using the bundled FFmpeg.
        std::fs::write(
            &captions,
            concat!(
                "Scenarist_SCC V1.0\n\n",
                "00:00:00:00\t9420 9420 4869 942f 942f\n\n",
                "00:00:01:00\t942c 942c\n",
            ),
        )?;
        let name = Path::new("edit.mov");
        let src = input.join(name);
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=160x96:rate=2",
                    "-i",
                ])
                .arg(&captions)
                .args([
                    "-map",
                    "0:v",
                    "-map",
                    "1:s",
                    "-t",
                    "180",
                    "-c:v",
                    "prores_ks",
                    "-profile:v",
                    "0",
                    "-pix_fmt",
                    "yuv422p10le",
                    "-c:s",
                    "copy",
                    "-timecode",
                    "01:00:00:00",
                ])
                .arg(&src),
        )?;
        let info = probe(&r, &src)?;
        let streams = info["streams"]
            .as_array()
            .context("missing fixture streams")?;
        let video = &streams[0];
        assert_eq!(video["codec_name"], "prores");
        assert!(streams.iter().any(|s| s["codec_type"] == "subtitle"
            && s["codec_name"] == "eia_608"
            && number(&s["nb_frames"]) > 0.0));
        assert!(Track::from_input(streams, video, false)?.is_some());
        assert_eq!(
            admission(
                video,
                Some(number(&video["bit_rate"])),
                number(&info["format"]["duration"])
            ),
            Admission::Sample
        );

        let original = std::fs::read(&src)?;
        for (mode, speed) in [
            (Mode::Everyday, Speed::Compact),
            (Mode::Everyday, Speed::Fast),
            (Mode::Archive, Speed::Compact),
        ] {
            let store = Store::create(
                &temp.path().join("queue"),
                Scan::read(&input, &tools)?,
                Options {
                    mode,
                    speed,
                    output: Output::Mirror,
                },
            )?;
            store.run_file(0, &r)?;
            let rows = store.rows()?;
            assert_eq!(rows.len(), 1);
            let row = &rows[0];
            assert_eq!(
                (row.status, row.reason.as_str()),
                (Status::Kept, "videoTimecode")
            );
            assert_eq!(row.result.as_deref(), Some(name));
            assert_eq!(std::fs::read(store.manifest.output.join(name))?, original);
            assert!(!store
                .manifest
                .output
                .join(name.with_extension("mkv"))
                .try_exists()?);
        }
        Ok(())
    }

    #[test]
    fn publishes_mp4_with_verified_drop_frame_timecode_and_protects_it_in_mkv() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("input");
        std::fs::create_dir(&root)?;
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let r = Runner {
            tools: &tools,
            control: &Control::default(),
            volume: temp.path(),
            progress: &|_| {},
            avif_jobs: None,
        };
        let src = root.join("edit.mov");
        let tc = "01:02:03;04";
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x192:rate=30000/1001",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=sample_rate=48000",
                    "-t",
                    "2",
                    "-c:v",
                    "prores_ks",
                    "-pix_fmt",
                    "yuv422p10le",
                    "-c:a",
                    "aac",
                    "-ac",
                    "2",
                    "-b:a",
                    "192k",
                    "-timecode",
                    tc,
                ])
                .arg(&src),
        )?;
        assert_eq!(probe(&r, &src)?["streams"][2]["disposition"]["default"], 0);
        // Editing applications can mark a timecode track enabled.
        track_header::enable_timecode(&src)?;
        let input = probe(&r, &src)?;
        assert_eq!(input["streams"][2]["tags"]["timecode"], tc);
        assert_eq!(input["streams"][2]["disposition"]["default"], 1);
        for (mode, speed) in [
            (Mode::Everyday, Speed::Compact),
            (Mode::Everyday, Speed::Fast),
            (Mode::Archive, Speed::Compact),
        ] {
            let store = Store::create(
                &temp.path().join("queue"),
                Scan::read(&root, &tools)?,
                Options {
                    mode,
                    speed,
                    output: Output::Mirror,
                },
            )?;
            let row = store.run_file(0, &r)?;
            let file = store
                .manifest
                .output
                .join(row.result.context("missing output")?);
            if mode == Mode::Archive {
                assert_eq!(
                    (row.status, row.reason.as_str()),
                    (Status::Kept, "videoTimecode")
                );
                assert_eq!(std::fs::read(&file)?, std::fs::read(&src)?);
                continue;
            }
            if speed == Speed::Fast && row.reason == "hardwareUnavailable" {
                assert_eq!(row.status, Status::Kept);
                continue;
            }
            assert_eq!(
                (row.status, row.reason.as_str()),
                (Status::Compressed, "video")
            );
            let out = probe(&r, &file)?;
            let (video, audio) = match speed {
                Speed::Compact => ("av1", "opus"),
                Speed::Fast => ("hevc", "aac"),
            };
            assert_eq!(out["streams"][0]["codec_name"], video);
            assert_eq!(out["streams"][1]["codec_name"], audio);
            assert_eq!(out["streams"][0]["tags"]["timecode"], tc);
            assert_eq!(out["streams"][2]["codec_tag_string"], "tmcd");
            assert_eq!(
                out["streams"][2]["disposition"],
                input["streams"][2]["disposition"]
            );
            assert_eq!(
                out["streams"][2]["extradata_hash"],
                input["streams"][2]["extradata_hash"]
            );
            assert_eq!(packet(&r, &src, 2)?, packet(&r, &file, 2)?);
        }
        Ok(())
    }
}
