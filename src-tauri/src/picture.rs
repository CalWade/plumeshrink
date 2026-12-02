use crate::{
    media::Decision,
    metadata,
    model::{FileProgress, Mode, Options, Speed},
    native,
    process::Runner,
    scan::{Entry, Kind},
};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
};

pub fn digest(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

fn pixels(r: &Runner, path: &Path) -> Result<Vec<u8>> {
    r.run(
        r.tools
            .command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-noautorotate", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-c:v",
                "rawvideo",
                "-pix_fmt",
                "rgba64be",
                "-f",
                "hash",
                "-hash",
                "sha256",
                "-",
            ]),
    )
}

fn png_has_workflow(path: &Path) -> Result<bool> {
    let file = File::open(path)?;
    let mut remaining = file
        .metadata()?
        .len()
        .checked_sub(8)
        .context("PNG header")?;
    let mut file = BufReader::new(file);
    file.seek(SeekFrom::Start(8))?; // PNG signature was checked during scanning.
    loop {
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let length = u32::from_be_bytes(header[..4].try_into().unwrap());
        let chunk_size = 12 + u64::from(length);
        ensure!(chunk_size <= remaining, "invalid PNG chunk length");
        let mut unread = i64::from(length) + 4; // Include the CRC.
        match &header[4..] {
            b"IEND" => return Ok(false),
            b"tEXt" | b"zTXt" | b"iTXt" => {
                // All three text chunks begin with an uncompressed keyword.
                let mut prefix = [0; 80];
                let prefix = &mut prefix[..(length.min(80) as usize)];
                file.read_exact(prefix)?;
                if let Some(end) = prefix.iter().position(|&byte| byte == 0) {
                    if matches!(&prefix[..end], b"workflow" | b"prompt") {
                        return Ok(true);
                    }
                }
                unread -= prefix.len() as i64;
            }
            _ => {}
        }
        file.seek_relative(unread)?;
        remaining -= chunk_size;
    }
}

fn tiff_has_photoshop_data(path: &Path) -> Result<bool> {
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut file = BufReader::new(file);
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    let little_endian = matches!(&magic, b"II*\0" | b"II+\0");
    let integer = |bytes: &[u8]| {
        let mut padded = [0; 8];
        if little_endian {
            padded[..bytes.len()].copy_from_slice(bytes);
            u64::from_le_bytes(padded)
        } else {
            padded[8 - bytes.len()..].copy_from_slice(bytes);
            u64::from_be_bytes(padded)
        }
    };
    let mut word = [0; 8];
    let (offset, count_width, entry_width) = match &magic {
        b"II*\0" | b"MM\0*" => {
            file.read_exact(&mut word[..4])?;
            (integer(&word[..4]), 2, 12)
        }
        b"II+\0" | b"MM\0+" => {
            file.read_exact(&mut word[..4])?;
            ensure!(
                integer(&word[..2]) == 8 && word[2..4] == [0, 0],
                "invalid BigTIFF header"
            );
            file.read_exact(&mut word)?;
            (integer(&word), 8, 20)
        }
        _ => return Ok(false),
    };
    ensure!(
        offset > 0 && offset < length,
        "invalid TIFF directory offset"
    );
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut word[..count_width])?;
    let count = integer(&word[..count_width]);
    ensure!(
        count <= 65_536
            && count * entry_width <= length.saturating_sub(offset + count_width as u64),
        "invalid TIFF directory"
    );
    for _ in 0..count {
        file.read_exact(&mut word[..2])?;
        if integer(&word[..2]) == 0x935c {
            // Photoshop ImageSourceData
            return Ok(true);
        }
        file.seek_relative(entry_width as i64 - 2)?;
    }
    Ok(false)
}

fn input_file(source: &Path, stage: &Path, kind: Kind) -> Result<PathBuf> {
    let ext = match kind {
        Kind::Png => "png",
        Kind::Jpeg => "jpg",
        Kind::Gif => "gif",
        Kind::Heic => "heic",
        Kind::Webp => "webp",
        Kind::Bmp => "bmp",
        Kind::Tiff => "tif",
        _ => return Ok(source.to_owned()),
    };
    let alias = stage.join(format!("input.{ext}"));
    std::os::unix::fs::symlink(source, &alias)?;
    Ok(alias)
}

fn avif_jobs(r: &Runner) -> String {
    r.avif_jobs
        .map_or_else(|| "all".to_owned(), |n| n.to_string())
}

fn avif_encoder(r: &Runner, preference: Speed, kind: Kind, orientation: u64) -> Command {
    let (speed, quality) = match (preference, kind) {
        (Speed::Compact, _) => ("3", "70"),
        // At speed 6, q68 falls below the JPEG regression threshold.
        (Speed::Fast, Kind::Jpeg) => ("6", "70"),
        (Speed::Fast, _) => ("6", "68"),
    };
    let mut cmd = r.tools.command("avifenc");
    cmd.args(["-j", &avif_jobs(r), "-s", speed, "-q", quality, "-d", "10"]);
    // libavif imports the JPEG orientation automatically. Supply the same
    // transform for PNG input, whose EXIF orientation libavif ignores.
    let transform: &[&str] = match orientation {
        2 => &["--imir", "1"],
        3 => &["--irot", "2"],
        4 => &["--imir", "0"],
        5 => &["--irot", "1", "--imir", "0"],
        6 => &["--irot", "3"],
        7 => &["--irot", "3", "--imir", "0"],
        8 => &["--irot", "1"],
        _ => &[],
    };
    cmd.args(transform);
    cmd
}

fn repack_jpeg(r: &Runner, source: &Path, stage: &Path, reason: &'static str) -> Result<Decision> {
    let target = stage.join("encoded.jxl");
    (r.progress)(FileProgress::Encoding { fraction: None });
    r.run(r.tools.command("cjxl").arg(source).arg(&target).args([
        "-d",
        "0",
        "--lossless_jpeg=1",
        "--compress_boxes=0",
        "--num_threads=1",
    ]))
    .context("quality")?;
    (r.progress)(FileProgress::Checking);
    // The reconstruction includes every original JPEG segment, even private
    // metadata that ExifTool cannot expose on the JXL container itself.
    let restored = stage.join("restored.jpg");
    r.run(
        r.tools
            .command("djxl")
            .arg(&target)
            .arg(&restored)
            .arg("--num_threads=1"),
    )
    .context("quality")?;
    if digest(source)? != digest(&restored)? {
        bail!("quality");
    }
    File::open(&target)?.sync_all()?;
    Ok(Decision::Candidate(target, reason))
}

pub fn encode(
    r: &Runner,
    entry: &Entry,
    source: &Path,
    stage: &Path,
    options: Options,
) -> Result<Decision> {
    use Decision::*;
    if entry.kind == Kind::Raw {
        return Ok(Keep("raw"));
    }
    if entry.kind == Kind::Tiff && tiff_has_photoshop_data(source).context("metadata")? {
        return Ok(Keep("layeredTiff"));
    }
    if entry.kind == Kind::Png && png_has_workflow(source).context("metadata")? {
        return Ok(Keep("pngWorkflow"));
    }
    let protection = metadata::photo_protection(r, source, entry.kind).context("metadata")?;
    if let Some(reason) = protection.filter(|&reason| reason != "multiFrame") {
        return Ok(Keep(reason));
    }
    let archive = options.mode == Mode::Archive;
    if matches!(entry.kind, Kind::Jxl | Kind::Avif) {
        return Ok(Keep("modern"));
    }
    if archive && entry.live {
        return Ok(Keep("livePhoto"));
    }
    let alias = input_file(source, stage, entry.kind)?;
    let info = native::image(&alias).context("damaged")?;
    if info.cmyk {
        return Ok(Keep("printColor"));
    }
    let reader = native::ImageSource::open(&alias)?;
    if let Some(reason) = reader.auxiliary_protection().or(protection) {
        return Ok(Keep(reason));
    }
    if archive && !matches!(entry.kind, Kind::Jpeg | Kind::Png | Kind::Tiff | Kind::Bmp) {
        return Ok(Keep("modern"));
    }
    let animation = info.frames > 1 && matches!(entry.kind, Kind::Gif | Kind::Png | Kind::Webp);
    if info.frames > 1 && (!animation || archive) {
        return Ok(Keep("multiFrame"));
    }
    if entry.kind == Kind::Jpeg {
        if archive {
            return repack_jpeg(r, &alias, stage, "lossless");
        }
        if metadata::has_content_credentials(r, source).context("metadata")? {
            if entry.live {
                return Ok(Keep("livePhoto"));
            }
            return repack_jpeg(r, &alias, stage, "credentialsJpeg");
        }
    }
    let jxl = archive || (!animation && info.alpha);
    let target = stage.join(if jxl { "encoded.jxl" } else { "encoded.avif" });
    let mut expected_delays = Vec::new();
    let repetitions = match info.repetitions {
        u64::MAX => "infinite".to_owned(),
        count => count.to_string(),
    };
    if animation {
        let mut cmd = avif_encoder(r, options.speed, entry.kind, info.orientation);
        cmd.args(["--timescale", "1000", "--repetition-count", &repetitions]);
        for index in 0..info.frames {
            r.check()?;
            let frame = stage.join(format!("frame-{index}.png"));
            let delay = reader.frame(index as usize, &frame)?;
            expected_delays.push(delay);
            cmd.arg("--duration").arg(delay.to_string()).arg(frame);
        }
        (r.progress)(FileProgress::Encoding { fraction: None });
        r.run(cmd.arg(&target))?;
    } else {
        let input = if matches!(entry.kind, Kind::Jpeg | Kind::Png) {
            alias.clone()
        } else {
            let png = stage.join("input-pixels.png");
            reader.frame(0, &png)?;
            // ImageIO can encode a standard color space as a PNG sRGB chunk and omit
            // the source profile bytes. Feed the original ICC to the next encoder.
            r.run(
                r.tools
                    .command("exiftool")
                    .args(["-overwrite_original", "-TagsFromFile"])
                    .arg(source)
                    .arg("-ICC_Profile")
                    .arg(&png),
            )?;
            png
        };
        (r.progress)(FileProgress::Encoding { fraction: None });
        if jxl {
            r.run(r.tools.command("cjxl").arg(input).arg(&target).args([
                "-d",
                if archive { "0" } else { "1.0" },
                "--num_threads=1",
                "--compress_boxes=0",
            ]))?;
        } else {
            let mut cmd = avif_encoder(r, options.speed, entry.kind, info.orientation);
            if entry.kind == Kind::Png && !info.grayscale {
                // Keep full chroma for opaque PNG graphics and screenshots.
                cmd.args(["-y", "444"]);
            }
            r.run(cmd.arg(input).arg(&target))?;
        }
    }
    (r.progress)(FileProgress::Checking);
    metadata::inherit(r, source, &target, entry.live).context("metadata")?;
    if jxl {
        let decoded = stage.join("decoded.png");
        if !decoded.exists() {
            r.run(
                r.tools
                    .command("djxl")
                    .arg(&target)
                    .arg(&decoded)
                    .arg("--num_threads=1"),
            )?;
        }
        let out = native::image(&decoded).context("quality")?;
        if (out.width, out.height) != (info.width, info.height) || (info.alpha && !out.alpha) {
            bail!("quality");
        }
        if archive && (out.depth < info.depth || pixels(r, &alias)? != pixels(r, &decoded)?) {
            bail!("quality");
        }
    } else {
        // Validate on all supported macOS versions with the same thread budget
        // as encoding. The decoder otherwise defaults to all cores.
        let decoded = stage.join("decoded.png");
        r.run(
            r.tools
                .command("avifdec")
                .args(["-j", &avif_jobs(r), "--index", "0"])
                .arg(&target)
                .arg(&decoded),
        )?;
        let out = native::image(&decoded).context("quality")?;
        // avifdec renders the container rotation and mirroring into the output pixels.
        if (out.width, out.height) != info.display_size() || (info.alpha && !out.alpha) {
            bail!("quality");
        }
        if animation {
            let timing = r.run(
                r.tools
                    .command("avifdec")
                    .args(["-j", &avif_jobs(r), "--info"])
                    .arg(&target),
            )?;
            let timing = String::from_utf8_lossy(&timing);
            let deltas: Vec<u32> = timing
                .lines()
                .filter_map(|line| line.split("[duration ").nth(1))
                .filter_map(|s| s.split('(').nth(1)?.split_whitespace().next()?.parse().ok())
                .collect();
            let repeat_count = timing.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                (key.trim() == "* Repeat Count").then(|| value.trim())
            });
            // avifdec --info decodes the entire sequence in presentation order in one pass.
            if deltas != expected_delays
                || !repeat_count.is_some_and(|v| v.eq_ignore_ascii_case(&repetitions))
            {
                bail!("animation");
            }
        }
    }
    fs::File::open(&target)?.sync_all()?;
    Ok(Candidate(
        target,
        if archive { "lossless" } else { "photo" },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_png_workflow_keywords_after_image_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let png = dir.path().join("image.png");
        let chunk = |png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
            png.extend((data.len() as u32).to_be_bytes());
            png.extend(kind);
            png.extend(data);
            png.extend([0; 4]); // The header probe does not decode data or read CRCs.
        };
        let mut prefix = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut prefix, b"IDAT", b"sample");
        for (kind, text, expected) in [
            (b"tEXt", &b"Comment\0workflow"[..], false),
            (b"tEXt", &b"workflow\0{}"[..], true),
            (b"iTXt", &b"prompt\0\0\0\0\0{}"[..], true),
            (b"zTXt", &b"workflow\0\0"[..], true),
        ] {
            let mut bytes = prefix.clone();
            chunk(&mut bytes, kind, text);
            chunk(&mut bytes, b"IEND", b"");
            fs::write(&png, bytes)?;
            assert_eq!(png_has_workflow(&png)?, expected);
        }
        Ok(())
    }
}
