use crate::{
    model::{Options, VideoDiagnostics},
    picture,
    process::Runner,
    scan::{Entry, Kind},
    video,
};
use anyhow::Result;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub enum Decision {
    Candidate(PathBuf, &'static str),
    Keep(&'static str),
    Skip(&'static str),
}

fn photoshop_document(path: &Path) -> io::Result<Option<Decision>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut header = [0; 26];
    let n = size.min(header.len() as u64) as usize;
    file.read_exact(&mut header[..n])?;
    if !header[..n].starts_with(b"8BPS") {
        return Ok(None);
    }
    let incomplete = Some(Decision::Skip("incompletePhotoshop"));
    let version = u16::from_be_bytes([header[4], header[5]]);
    if n < header.len() || !matches!(version, 1 | 2) {
        return Ok(incomplete);
    }
    // Color-mode data, image resources, and layer/mask data are length-prefixed.
    // Only the last length is widened to 64 bits in PSB. Seek over the payloads.
    let mut offset = header.len() as u64;
    for width in [4, 4, if version == 2 { 8 } else { 4 }] {
        if size - offset < width as u64 {
            return Ok(incomplete);
        }
        let mut length = [0; 8];
        file.read_exact(&mut length[8 - width..])?;
        offset += width as u64;
        let length = u64::from_be_bytes(length);
        if length > size - offset {
            return Ok(incomplete);
        }
        offset += length;
        file.seek(SeekFrom::Start(offset))?;
    }
    // The composite image starts with a two-byte compression method.
    Ok(if size - offset < 2 {
        incomplete
    } else {
        Some(Decision::Keep("photoshop"))
    })
}

pub fn encode(
    r: &Runner,
    entry: &Entry,
    src: &Path,
    stage: &Path,
    options: Options,
    diagnostics: &mut Option<VideoDiagnostics>,
) -> Result<Decision> {
    // Older saved queues classified design files as generic images or other files.
    if matches!(
        entry.kind,
        Kind::Photoshop | Kind::Other | Kind::Image | Kind::Suspect
    ) {
        if let Some(document) = photoshop_document(src)? {
            return Ok(document);
        }
    }
    match entry.kind {
        Kind::Other => Ok(Decision::Skip("nonMedia")),
        Kind::Link => Ok(Decision::Skip("link")),
        Kind::Photoshop | Kind::Suspect | Kind::Unreadable => Ok(Decision::Skip("damaged")),
        Kind::Video => video::encode(r, entry, src, stage, options, diagnostics),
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
    use anyhow::Context;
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
            avif_jobs: Some(1),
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
                    "-DateTimeOriginal=2026:01:02 03:04:05",
                    "-GPSLatitude=31.22",
                    "-GPSLatitudeRef=N",
                    "-GPSLongitude=121.47",
                    "-GPSLongitudeRef=E",
                    "-IFD0:Orientation#=6",
                    "-IPTC:CodedCharacterSet=UTF8",
                    "-IPTC:By-line=Legacy IPTC author",
                    "-IPTC:Keywords=车展",
                    "-IPTC:Keywords+=Prototype",
                    "-Photoshop:GlobalAngle=135",
                    "-XMP-dc:Creator=XMP author",
                    "-XMP-dc:Title=Photo title",
                    "-XMP-x:XMPToolkit=Original editing tool",
                ])
                .arg(&src),
        )?;
        // Inject a minimal C2PA manifest store with a title as a JPEG APP11 segment.
        let bytes = std::fs::read(&src)?;
        let description = b"\0\0\0\x1ejumdc2pa\0\x11\0\x10\x80\0\0\xaa\0\x38\x9b\x71\x03c2pa\0";
        let mut photo = bytes[..2].to_vec();
        photo.extend_from_slice(b"\xff\xeb\0\x4eJP\0\x01\0\0\0\x01\0\0\0\x44jumb");
        photo.extend_from_slice(description);
        photo.extend_from_slice(b"\0\0\0\x1ecbor\xa1\x68dc:title\x6bSigned JPEG");
        photo.extend_from_slice(&bytes[2..]);
        std::fs::write(&src, &photo)?;
        let jumbf_types = |path: &Path| {
            runner.run(
                tools
                    .command("exiftool")
                    .args(["-s3", "-a", "-n", "-JUMBF:JUMDType"])
                    .arg(path),
            )
        };
        assert!(String::from_utf8(jumbf_types(&src)?)?
            .lines()
            .any(|kind| kind == "6332706100110010800000aa00389b71"));
        let claim_title = runner.run(
            tools
                .command("exiftool")
                .args(["-s3", "-CBOR:Title"])
                .arg(&src),
        )?;
        assert_eq!(String::from_utf8(claim_title)?.trim(), "Signed JPEG");

        let entry = &Scan::read(root.path(), &tools)?.files[0];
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
                &mut None,
            )?;
            let Decision::Candidate(output, reason) = result else {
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
                assert_eq!(reason, "photo");
                assert_eq!(
                    output.extension().and_then(|ext| ext.to_str()),
                    Some("avif")
                );
                assert!(jumbf_types(&output)?.is_empty());
                let rendered = crate::native::image(&work.path().join("decoded.png"))
                    .context("decoded image")?;
                assert_eq!((rendered.width, rendered.height), (256, 384));
                let orientation = runner.run(
                    tools
                        .command("exiftool")
                        .args(["-s3", "-n", "-IFD0:Orientation"])
                        .arg(&output),
                )?;
                assert_eq!(String::from_utf8(orientation)?.trim(), "1");
                for tag in [
                    "-EXIF:DateTimeOriginal",
                    "-GPS:GPSLatitude",
                    "-GPS:GPSLongitude",
                    "-GPS:GPSLatitudeRef",
                    "-GPS:GPSLongitudeRef",
                    "-IPTC:By-line",
                    "-IPTC:Keywords",
                    "-Photoshop:all",
                    "-XMP",
                ] {
                    let field = |path: &Path| {
                        runner.run(tools.command("exiftool").args(["-b", tag]).arg(path))
                    };
                    let original = field(&src)?;
                    assert!(!original.is_empty(), "{tag}");
                    assert_eq!(field(&output)?, original, "{tag}");
                }
                let info = runner.run(tools.command("avifdec").arg("--info").arg(&output))?;
                assert!(String::from_utf8(info)?.lines().any(|line| line
                    .split_once(':')
                    .is_some_and(
                        |(key, value)| key.trim() == "* Bit Depth" && value.trim() == "10"
                    )));
            } else {
                assert_eq!(reason, "lossless");
                assert_eq!(output.extension().and_then(|ext| ext.to_str()), Some("jxl"));
                assert_eq!(std::fs::read(work.path().join("restored.jpg"))?, photo);
            }
        }
        Ok(())
    }
    #[test]
    fn protects_photoshop_documents_and_identifies_truncated_cached_copies() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let path = dir.path().join("drawing.cache");
        for version in [1_u16, 2] {
            let mut data = b"8BPS".to_vec();
            data.extend(version.to_be_bytes());
            data.extend([0; 6]);
            data.extend_from_slice(b"\0\x03\0\0\0\x01\0\0\0\x01\0\x08\0\x03");
            data.extend_from_slice(b"\0\0\0\0\0\0\0\0"); // empty color and resource sections
            let layer_offset = data.len();
            let width = if version == 2 { 8 } else { 4 };
            data.resize(layer_offset + width, 0); // no layers, one RGB pixel
            data.extend_from_slice(b"\0\0\xff\x80\0");
            std::fs::write(&path, &data)?;
            assert_eq!(
                Scan::read(dir.path(), &tools)?.files[0].kind,
                Kind::Photoshop
            );
            assert!(matches!(
                photoshop_document(&path)?,
                Some(Decision::Keep("photoshop"))
            ));
            data[layer_offset..layer_offset + width].fill(0xff);
            std::fs::write(&path, &data)?;
            assert!(matches!(
                photoshop_document(&path)?,
                Some(Decision::Skip("incompletePhotoshop"))
            ));
            std::fs::write(&path, &data[..layer_offset + width - 1])?;
            assert!(matches!(
                photoshop_document(&path)?,
                Some(Decision::Skip("incompletePhotoshop"))
            ));
        }
        std::fs::write(&path, b"an unrelated file")?;
        assert!(photoshop_document(&path)?.is_none());
        Ok(())
    }
    #[test]
    fn live_photo_preserves_the_paired_names_identifier_and_original_movie() -> Result<()> {
        use crate::{model::Status, store::Store};
        use std::fs;
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("trip");
        fs::create_dir(&root)?;
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let control = Control::default();
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: temp.path(),
            progress: &|_| {},
            avif_jobs: Some(1),
        };
        let photo = root.join("旅行 0042.jpg");
        let movie = root.join("旅行 0042.mov");
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=640x480",
                    "-frames:v",
                    "1",
                    "-q:v",
                    "1",
                ])
                .arg(&photo),
        )?;
        // Synthetic JPEG APP1 with a single Apple maker-note ContentIdentifier.
        let app1 = include_bytes!("../tests/fixtures/live-photo-app1.bin");
        let jpeg = fs::read(&photo)?;
        fs::write(&photo, [&jpeg[..2], app1.as_slice(), &jpeg[2..]].concat())?;
        let id = "3F7CD187-A82A-4D15-A5B0-F3B8413421CF";
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=128x96:rate=5",
                    "-t",
                    "0.4",
                    "-c:v",
                    "prores_ks",
                ])
                .arg(&movie),
        )?;
        r.run(
            tools
                .command("exiftool")
                .arg("-overwrite_original")
                .arg(format!("-Keys:ContentIdentifier={id}"))
                .arg(&movie),
        )?;
        for mode in [Mode::Archive, Mode::Everyday] {
            let scan = Scan::read(&root, &tools)?;
            assert!(scan.files.iter().all(|e| e.live));
            let store = Store::create(
                &temp.path().join("state"),
                scan,
                Options {
                    mode,
                    output: Output::Mirror,
                    speed: Speed::Compact,
                },
            )?;
            store.directories()?;
            let still = store.run_file(0, &r)?;
            let clip = store.run_file(1, &r)?;
            assert_eq!(clip.status, Status::Kept);
            let dest = &store.manifest.output;
            let new_still = dest.join(still.result.unwrap());
            let new_clip = dest.join(clip.result.unwrap());
            assert_eq!(new_still.file_stem(), new_clip.file_stem());
            assert_eq!(fs::read(&new_clip)?, fs::read(&movie)?);
            if mode == Mode::Archive {
                assert_eq!(fs::read(&new_still)?, fs::read(&photo)?);
            } else {
                assert_eq!(still.status, Status::Compressed);
            }
            for path in [&new_still, &new_clip] {
                let found = r.run(
                    tools
                        .command("exiftool")
                        .args(["-s3", "-ContentIdentifier"])
                        .arg(path),
                )?;
                assert_eq!(String::from_utf8(found)?.trim(), id);
            }
        }
        r.run(
            tools
                .command("exiftool")
                .args([
                    "-overwrite_original",
                    "-Keys:ContentIdentifier=62CE28C5-2B0C-4C0A-9BFF-73A616BC9B99",
                ])
                .arg(&movie),
        )?;
        assert!(Scan::read(&root, &tools)?
            .files
            .iter()
            .all(|entry| !entry.live));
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
            avif_jobs: Some(1),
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
        let entry = &Scan::read(folder.path(), &tools)?.files[0];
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
            &mut None,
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
            avif_jobs: Some(1),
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
        for entry in Scan::read(&inputs, &tools)?.files {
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
                    &mut None,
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
