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
                    "-loop",
                    "2",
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
        assert!(info
            .lines()
            .any(|l| l.contains("Repeat Count") && l.ends_with(": 2")));
        Ok(())
    }

    #[test]
    fn archive_checks_sixteen_bit_transparency_and_ordinary_tiff_and_bmp_pixels() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let inputs = temp.path().join("inputs");
        std::fs::create_dir(&inputs)?;
        let tools = Tools::locate(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .as_path(),
        )?;
        let control = Control::default();
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: temp.path(),
            progress: &|_| {},
        };
        let transparent = inputs.join("alpha.png");
        let opaque = temp.path().join("source.png");
        for (filter, file) in [
            (
                r"nullsrc=s=192x96,format=gbrap16le,geq=r=X*256:g=Y*512:b=(X+Y)*128:a=16384+X*128,format=rgba64be",
                &transparent,
            ),
            ("testsrc=size=192x96,format=rgb24", &opaque),
        ] {
            r.run(
                tools
                    .command("ffmpeg")
                    .args(["-v", "error", "-f", "lavfi", "-i", filter, "-frames:v", "1"])
                    .arg(file),
            )?;
        }
        let original = crate::native::image(&transparent).unwrap();
        assert!(original.alpha && original.depth == 16);
        for kind in ["tiff", "bmp"] {
            r.run(
                std::process::Command::new("/usr/bin/sips")
                    .args(["-s", "format", kind])
                    .arg(&opaque)
                    .arg("--out")
                    .arg(inputs.join(format!("image.{kind}"))),
            )?;
        }
        for entry in Scan::read(&inputs)?.files {
            let src = inputs.join(&entry.path);
            for mode in if entry.kind == Kind::Png {
                &[Mode::Archive, Mode::Everyday][..]
            } else {
                &[Mode::Archive][..]
            } {
                let stage = tempfile::tempdir_in(temp.path())?;
                let result = encode(
                    &r,
                    &entry,
                    &src,
                    stage.path(),
                    Options {
                        mode: *mode,
                        output: Output::Mirror,
                        speed: Speed::Compact,
                    },
                )
                .map_err(|err| anyhow::anyhow!("{} ({mode:?}): {err:#}", entry.path.display()))?;
                assert!(
                    matches!(result, Decision::Candidate(ref p, _) if p.extension().unwrap() == "jxl"),
                    "{}",
                    entry.path.display()
                );
            }
        }
        Ok(())
    }
}
