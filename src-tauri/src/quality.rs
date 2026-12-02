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
