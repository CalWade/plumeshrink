use crate::{
    media::Decision,
    metadata,
    model::{FileProgress, Mode, Options},
    native,
    process::Runner,
    scan::{Entry, Kind},
};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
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
    if matches!(entry.kind, Kind::Jxl | Kind::Avif) {
        return Ok(Keep("modern"));
    }
    let archive = options.mode == Mode::Archive;
    if archive && entry.live {
        return Ok(Keep("livePhoto"));
    }
    if archive && !matches!(entry.kind, Kind::Jpeg | Kind::Png | Kind::Tiff | Kind::Bmp) {
        return Ok(Keep("modern"));
    }
    let alias = input_file(source, stage, entry.kind)?;
    let info = native::image(&alias).context("damaged")?;
    let reader = native::ImageSource::open(&alias)?;
    if reader.auxiliary() {
        return Ok(Keep("auxiliary"));
    }
    let animation = info.frames > 1 && matches!(entry.kind, Kind::Gif | Kind::Png | Kind::Webp);
    if info.frames > 1 && (!animation || archive) {
        return Ok(Keep("multiFrame"));
    }
    let jxl = archive || (!animation && info.alpha);
    let target = stage.join(if jxl { "encoded.jxl" } else { "encoded.avif" });
    let mut expected_delays = Vec::new();
    let repetitions = match info.repetitions {
        u64::MAX => "infinite".to_owned(),
        count => count.to_string(),
    };
    if animation {
        let mut cmd = r.tools.command("avifenc");
        cmd.args([
            "-j",
            "1",
            "-s",
            "4",
            "-q",
            "60",
            "-d",
            "10",
            "--timescale",
            "1000",
            "--repetition-count",
            &repetitions,
        ]);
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
            let mut cmd = r.tools.command("cjxl");
            cmd.arg(input).arg(&target).args([
                "-d",
                if archive { "0" } else { "1.0" },
                "--num_threads=1",
                "--compress_boxes=0",
            ]);
            if archive && entry.kind == Kind::Jpeg {
                cmd.arg("--lossless_jpeg=1");
            }
            r.run(&mut cmd)?;
        } else {
            r.run(
                r.tools
                    .command("avifenc")
                    .args(["-j", "1", "-s", "4", "-q", "60", "-d", "10"])
                    .arg(input)
                    .arg(&target),
            )?;
        }
    }
    (r.progress)(FileProgress::Checking);
    metadata::inherit(r, source, &target, entry.live).context("metadata")?;
    if archive && entry.kind == Kind::Jpeg {
        let original = stage.join("restored.jpg");
        r.run(
            r.tools
                .command("djxl")
                .arg(&target)
                .arg(&original)
                .arg("--num_threads=1"),
        )?;
        if digest(source)? != digest(&original)? {
            bail!("quality");
        }
    } else if jxl {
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
        // Always decode the bitstream with the bundled AVIF decoder, including on older macOS.
        let decoded = stage.join("decoded.png");
        r.run(
            r.tools
                .command("avifdec")
                .args(["--index", "0"])
                .arg(&target)
                .arg(&decoded),
        )?;
        let out = native::image(&decoded).context("quality")?;
        if (out.width, out.height) != (info.width, info.height) || (info.alpha && !out.alpha) {
            bail!("quality");
        }
        if animation {
            let timing = r.run(r.tools.command("avifdec").arg("--info").arg(&target))?;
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
