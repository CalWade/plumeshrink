use anyhow::{ensure, Context, Result};
use ssimulacra2::{compute_frame_ssimulacra2, LinearRgb};
use std::{fs::File, io::BufReader, path::Path};

fn linear_rgb(path: &Path) -> Result<LinearRgb> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let mut bytes = vec![0; reader.output_buffer_size().context("preview size")?];
    let info = reader.next_frame(&mut bytes)?;
    let linear: [f32; 256] = std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    use png::ColorType::*;
    let samples = info.color_type.samples();
    let pixels = bytes[..info.buffer_size()]
        .chunks_exact(samples)
        .map(|pixel| {
            let (rgb, alpha) = match info.color_type {
                Rgba => ([pixel[0], pixel[1], pixel[2]], pixel[3]),
                Rgb => ([pixel[0], pixel[1], pixel[2]], 255),
                GrayscaleAlpha => ([pixel[0]; 3], pixel[1]),
                Grayscale => ([pixel[0]; 3], 255),
                Indexed => unreachable!("PNG decoder expands palette entries"),
            };
            // Render transparent material against the same neutral background.
            let alpha = f32::from(alpha) / 255.0;
            rgb.map(|v| linear[v as usize] * alpha + linear[128] * (1.0 - alpha))
        })
        .collect();
    LinearRgb::new(pixels, info.width as usize, info.height as usize).context("preview image")
}

pub fn image_score(original: &Path, result: &Path) -> Result<f64> {
    let score = compute_frame_ssimulacra2(linear_rgb(original)?, linear_rgb(result)?)?;
    ensure!(score.is_finite(), "invalid image score");
    Ok(score.min(100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        inspection::render_image,
        media::{self, Decision},
        model::{Mode, Options, Output, Speed},
        process::{Control, Runner, Tools},
        scan::Scan,
    };
    use anyhow::bail;
    use std::{env, fs, path::PathBuf, process::Command};

    fn encode(
        runner: &Runner,
        source: &Path,
        stage: &Path,
        speed: Speed,
    ) -> Result<Option<PathBuf>> {
        let scan = Scan::read(source.parent().unwrap(), runner.tools)?;
        let entry = scan
            .files
            .iter()
            .find(|entry| entry.path.file_name() == source.file_name())
            .context("fixture")?;
        let result = media::encode(
            runner,
            entry,
            source,
            stage,
            Options {
                mode: Mode::Everyday,
                output: Output::Mirror,
                speed,
            },
            &mut None,
        )?;
        match result {
            Decision::Candidate(path, _) => {
                let before = fs::metadata(source)?.len();
                let after = fs::metadata(&path)?.len();
                println!(
                    "{} {speed:?} {before} → {after} bytes ({:.1}% saved)",
                    source.file_name().unwrap().to_string_lossy(),
                    100.0 * (1.0 - after as f64 / before as f64)
                );
                Ok(Some(path))
            }
            Decision::Keep("hardwareUnavailable") if speed == Speed::Fast => Ok(None),
            Decision::Keep(reason) | Decision::Skip(reason) => {
                bail!("{}: {reason}", source.display())
            }
        }
    }

    fn vmaf(ffmpeg: &Path, reference: &Path, result: &Path) -> Result<f64> {
        let output = Command::new(ffmpeg)
            .env("LC_ALL", "C")
            .args(["-nostdin", "-hide_banner", "-nostats", "-i"])
            .arg(result)
            .arg("-i")
            .arg(reference)
            .args([
                "-filter_complex",
                "[0:v]settb=AVTB,setpts=PTS-STARTPTS,format=yuv420p10le[dist];[1:v]settb=AVTB,setpts=PTS-STARTPTS,format=yuv420p10le[ref];[dist][ref]libvmaf=model=version=vmaf_v0.6.1:n_threads=2",
                "-an", "-f", "null", "-",
            ])
            .output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        ensure!(output.status.success(), "libvmaf failed: {stderr}");
        let score = stderr
            .lines()
            .find_map(|line| {
                line.split_once("VMAF score: ")?
                    .1
                    .trim()
                    .parse::<f64>()
                    .ok()
            })
            .context("missing VMAF score")?;
        ensure!(score.is_finite(), "invalid VMAF score");
        Ok(score)
    }

    #[test]
    #[ignore = "media-quality gate requires bundled engines and PLUME_VMAF_FFMPEG"]
    fn quality_regression() -> Result<()> {
        let vmaf_ffmpeg = PathBuf::from(
            env::var_os("PLUME_VMAF_FFMPEG")
                .context("Provide FFmpeg with libvmaf in PLUME_VMAF_FFMPEG")?,
        );
        let scratch = tempfile::tempdir()?;
        let inputs = scratch.path().join("inputs");
        fs::create_dir(&inputs)?;
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let tools = Tools::locate(&project.join("resources"))?;
        let runner = Runner {
            tools: &tools,
            volume: scratch.path(),
            control: &Control::default(),
            progress: &|_| {},
            avif_jobs: None,
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x86_64"
        };
        let photo = inputs.join("colour-photo.jpg");
        // This is an sRGB photograph from the version of libavif locked by build-media.py.
        fs::copy(
            project.join(format!(
                "target/engines-{arch}/src-libavif/tests/data/paris_exif_xmp_icc.jpg"
            )),
            &photo,
        )?;
        let screenshot = inputs.join("opaque-graphics.png");
        let monochrome = inputs.join("monochrome-graphics.png");
        let alpha = inputs.join("transparent-graphics.png");
        let mut below_threshold = Vec::new();
        for (source, filter) in [
            (&screenshot, "format=rgb24"),
            (&monochrome, "format=gray"),
            (&alpha, "format=rgba,colorchannelmixer=aa=0.65"),
        ] {
            runner.run(
                tools
                    .command("ffmpeg")
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "testsrc=size=768x512:rate=1",
                        "-vf",
                        filter,
                        "-frames:v",
                        "1",
                    ])
                    .arg(source),
            )?;
        }
        for (source, profiles, chroma) in [
            (&photo, &[Speed::Compact, Speed::Fast][..], None),
            (
                &screenshot,
                &[Speed::Compact, Speed::Fast][..],
                Some("YUV444"),
            ),
            (&monochrome, &[Speed::Fast][..], Some("YUV400")),
            (&alpha, &[Speed::Compact][..], None),
        ] {
            for &speed in profiles {
                let stage = tempfile::tempdir_in(scratch.path())?;
                let output =
                    encode(&runner, source, stage.path(), speed)?.context("image output")?;
                if let Some(chroma) = chroma {
                    let info = runner.run(tools.command("avifdec").arg("--info").arg(&output))?;
                    ensure!(
                        String::from_utf8(info)?.lines().any(|line| line
                            .split_once(':')
                            .is_some_and(
                                |(key, value)| key.trim() == "* Format" && value.trim() == chroma
                            )),
                        "{} {speed:?} needs {chroma}",
                        source.display()
                    );
                }
                let reference = stage.path().join("quality-original.png");
                let compressed = stage.path().join("quality-output.png");
                render_image(&runner, source, &reference, false)?;
                render_image(&runner, &output, &compressed, false)?;
                let score = image_score(&reference, &compressed)?;
                println!("{} {speed:?} SSIMULACRA 2 {score:.2}", source.display());
                if score < 82.0 {
                    below_threshold.push(format!(
                        "{} {speed:?} SSIMULACRA 2 {score:.2} < 82",
                        source.display()
                    ));
                }
            }
        }

        for (name, input) in [
            ("moving-pattern", "testsrc2=size=960x540:rate=24"),
            ("moving-texture", "mandelbrot=size=960x540:rate=24"),
        ] {
            let source = inputs.join(format!("{name}.mov"));
            runner.run(
                tools
                    .command("ffmpeg")
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        input,
                        "-t",
                        "2",
                        "-c:v",
                        "prores_ks",
                        "-profile:v",
                        "2",
                        "-pix_fmt",
                        "yuv422p10le",
                    ])
                    .arg(&source),
            )?;
            for speed in [Speed::Compact, Speed::Fast] {
                let stage = tempfile::tempdir_in(scratch.path())?;
                let Some(output) = encode(&runner, &source, stage.path(), speed)? else {
                    println!("{name} fast preview gate: hardware encoder unavailable");
                    continue;
                };
                let score = vmaf(&vmaf_ffmpeg, &source, &output)?;
                println!("{name} {speed:?} VMAF {score:.2}");
                if score < 93.0 {
                    below_threshold.push(format!("{name} {speed:?} VMAF {score:.2} < 93"));
                }
            }
        }
        ensure!(below_threshold.is_empty(), "{}", below_threshold.join("\n"));
        Ok(())
    }
}
