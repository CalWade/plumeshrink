use crate::{
    model::Options,
    picture,
    process::Runner,
    scan::{Entry, Kind},
    video,
};
use anyhow::Result;
use std::path::{Path, PathBuf};

pub enum Decision {
    Candidate(PathBuf, &'static str),
    Keep(&'static str),
    Skip(&'static str),
}

pub fn encode(
    r: &Runner,
    entry: &Entry,
    src: &Path,
    stage: &Path,
    options: Options,
) -> Result<Decision> {
    match entry.kind {
        Kind::Other => Ok(Decision::Skip("nonMedia")),
        Kind::Link => Ok(Decision::Skip("link")),
        Kind::Suspect | Kind::Unreadable => Ok(Decision::Skip("damaged")),
        Kind::Video => video::encode(r, entry, src, stage, options),
        _ => picture::encode(r, entry, src, stage, options),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Mode, Output, Speed},
        process::{Control, Tools},
        scan::Scan,
    };
    #[test]
    fn real_encoders_preserve_tagged_jpeg_and_create_ten_bit_avif() -> Result<()> {
        let root = tempfile::tempdir()?;
        let src = root.path().join("photo.jpg");
        let tools = Tools::locate(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .as_path(),
        )?;
        let control = Control::default();
        let runner = Runner {
            tools: &tools,
            control: &control,
            volume: root.path(),
            progress: &|_| {},
        };
        runner.run(
            tools
                .command("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=384x256",
                    "-frames:v",
                    "1",
                    "-q:v",
                    "2",
                ])
                .arg(&src),
        )?;
        runner.run(
            tools
                .command("exiftool")
                .args([
                    "-overwrite_original",
                    "-Artist=Plume QA",
                    "-GPSLatitude=31.22",
                    "-GPSLatitudeRef=N",
                    "-GPSLongitude=121.47",
                    "-GPSLongitudeRef=E",
                ])
                .arg(&src),
        )?;
        let entry = &Scan::read(root.path())?.files[0];
        for mode in [Mode::Archive, Mode::Everyday] {
            let work = tempfile::tempdir_in(root.path())?;
            let result = encode(
                &runner,
                entry,
                &src,
                work.path(),
                Options {
                    mode,
                    output: Output::Mirror,
                    speed: Speed::Compact,
                },
            )?;
            let Decision::Candidate(output, _) = result else {
                anyhow::bail!("expected encoded photo")
            };
            let artist = runner.run(
                tools
                    .command("exiftool")
                    .args(["-s3", "-Artist"])
                    .arg(&output),
            )?;
            assert_eq!(String::from_utf8(artist)?.trim(), "Plume QA");
            if mode == Mode::Everyday {
                let info = runner.run(tools.command("avifdec").arg("--info").arg(&output))?;
                assert!(String::from_utf8(info)?.contains("10"));
            } else {
                assert_eq!(
                    std::fs::read(&src)?,
                    std::fs::read(work.path().join("restored.jpg"))?
                );
            }
        }
        Ok(())
    }
    #[test]
    fn animation_preserves_every_frame_and_delay() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let src = folder.path().join("motion.gif");
        let tools = Tools::locate(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .as_path(),
        )?;
        let control = Control::default();
        let runner = Runner {
            tools: &tools,
            control: &control,
            volume: folder.path(),
            progress: &|_| {},
        };
        runner.run(
            tools
                .command("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=size=128x96:rate=5",
                    "-frames:v",
                    "3",
                ])
                .arg(&src),
        )?;
        let entry = &Scan::read(folder.path())?.files[0];
        let stage = tempfile::tempdir_in(folder.path())?;
        let result = encode(
            &runner,
            entry,
            &src,
            stage.path(),
            Options {
                mode: Mode::Everyday,
                output: Output::Mirror,
                speed: Speed::Compact,
            },
        )?;
        let Decision::Candidate(file, _) = result else {
            anyhow::bail!("animation was not encoded")
        };
        let info =
            String::from_utf8(runner.run(tools.command("avifdec").arg("--info").arg(file))?)?;
        assert_eq!(info.matches("(200 timescales)] [128x96]").count(), 3);
        Ok(())
    }
}
