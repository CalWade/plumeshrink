use super::{field, Mode, Options, Runner, Speed};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{path::Path, process::Command};

// Indexes are the CICP values used by ffprobe and the codec bitstreams.
const PRIMARIES: &[&str] = &[
    "",
    "bt709",
    "",
    "",
    "bt470m",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "film",
    "bt2020",
    "smpte428",
    "smpte431",
    "smpte432",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "ebu3213",
];
const TRANSFER: &[&str] = &[
    "",
    "bt709",
    "",
    "",
    "gamma22",
    "gamma28",
    "smpte170m",
    "smpte240m",
    "linear",
    "log100",
    "log316",
    "iec61966-2-4",
    "bt1361e",
    "iec61966-2-1",
    "bt2020-10",
    "bt2020-12",
    "smpte2084",
    "smpte428",
    "arib-std-b67",
];
const MATRIX: &[&str] = &[
    "gbr",
    "bt709",
    "",
    "",
    "fcc",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "ycgco",
    "bt2020nc",
    "bt2020c",
    "smpte2085",
    "chroma-derived-nc",
    "chroma-derived-c",
    "ictcp",
    "ipt-c2",
    "ycgco-re",
    "ycgco-ro",
];
// ffprobe key, SVT parameter, bitstream syntax, ExifTool tag, CICP names.
type ColorField = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);
const FIELDS: [ColorField; 3] = [
    (
        "color_primaries",
        "color-primaries",
        "color_primaries",
        "ColorPrimaries",
        PRIMARIES,
    ),
    (
        "color_transfer",
        "transfer-characteristics",
        "transfer_characteristics",
        "TransferCharacteristics",
        TRANSFER,
    ),
    (
        "color_space",
        "matrix-coefficients",
        "matrix_coefficients",
        "MatrixCoefficients",
        MATRIX,
    ),
];

#[derive(Default)]
pub(super) struct Colors {
    codes: [Option<u8>; 3],
    raw: [bool; 3],
}

fn raw_code(r: &Runner, path: &Path, stream: &Value, key: &str, tag: &str) -> Result<u8> {
    let trace = r.log(
        r.tools
            .command("ffmpeg")
            .args(["-nostdin", "-v", "info", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-c",
                "copy",
                "-frames:v",
                "1",
                "-bsf:v",
                "trace_headers",
                "-f",
                "null",
                "-",
            ]),
    );
    let coded = trace.ok().and_then(|log| {
        let alias = if key == "color_primaries" {
            "colour_primaries"
        } else {
            key
        };
        log.lines().find_map(|line| {
            let (description, n) = line.rsplit_once(" = ")?;
            description
                .split_whitespace()
                .any(|w| w == key || w == alias)
                .then(|| n.trim().parse::<u8>().ok())
                .flatten()
        })
    });
    r.check()?;
    // Some files declare colour only in the container. Read the primary
    // track explicitly so a cover's colour profile cannot supply its value.
    let index = stream["index"].as_u64().context("missing track index")? + 1;
    let data = r.run(
        r.tools
            .command("exiftool")
            .args(["-s3", "-n"])
            .arg(format!("-Track{index}:{tag}"))
            .arg(path),
    )?;
    let declared = std::str::from_utf8(&data)?.trim();
    let container: Option<u8> = if declared.is_empty() {
        None
    } else {
        Some(declared.parse()?)
    };
    if let (Some(a), Some(b)) = (coded, container) {
        ensure!(
            a == b,
            "conflicting {key} codes in bitstream ({a}) and container ({b})"
        );
    }
    coded
        .or(container)
        .context("reserved colour code unavailable")
}

impl Colors {
    pub(super) fn read(r: &Runner, path: &Path, video: &Value) -> Result<Self> {
        let mut colors = Self::default();
        for (i, (field_name, _, key, tag, names)) in FIELDS.iter().enumerate() {
            let name = field(video, field_name);
            if name == "reserved" {
                let code = raw_code(r, path, video, key, tag)?;
                ensure!(
                    [0, 3].contains(&code) && !(i == 2 && code == 0),
                    "ambiguous reserved colour code"
                );
                colors.codes[i] = Some(code);
                colors.raw[i] = true;
            } else if !name.is_empty() {
                colors.codes[i] = names.iter().position(|v| *v == name).map(|v| v as u8);
            }
        }
        Ok(colors)
    }
    pub(super) fn reserved(&self) -> bool {
        self.raw.contains(&true)
    }

    pub(super) fn mp4_fields(&self, path: &Path, speed: Speed, write: bool) -> Result<()> {
        if !self.reserved() {
            return Ok(());
        }
        let codes: Vec<_> = self
            .codes
            .iter()
            .enumerate()
            .filter(|(i, _)| self.raw[*i])
            .filter_map(|(i, c)| c.map(|n| (i, n)))
            .collect();
        super::mp4::color_fields(
            path,
            if speed == Speed::Compact {
                b"av01"
            } else {
                b"hvc1"
            },
            &codes,
            write,
        )
    }

    pub(super) fn apply(&self, cmd: &mut Command, options: Options) {
        if options.mode == Mode::Archive {
            return;
        }
        let compact = options.speed == Speed::Compact;
        let mut encoder = Vec::new();
        let mut bitstream = Vec::new();
        for (i, (_, param, field, _, _)) in FIELDS.iter().enumerate() {
            let Some(code) = self.codes[i] else { continue };
            // VideoToolbox can drop even explicitly requested BT.709 VUI fields.
            // Signal the input values in its HEVC parameter sets as well.
            if self.raw[i] || !compact {
                let key = if !compact && i == 0 {
                    "colour_primaries"
                } else {
                    field
                };
                bitstream.push(format!("{key}={code}"));
            } else {
                encoder.push(format!("{param}={code}"));
            }
        }
        if !encoder.is_empty() {
            cmd.arg("-svtav1-params").arg(encoder.join(":"));
        }
        if !bitstream.is_empty() {
            let bsf = if compact {
                "av1_metadata"
            } else {
                "hevc_metadata"
            };
            cmd.arg("-bsf:v:0")
                .arg(format!("{bsf}={}", bitstream.join(":")));
        }
    }
    pub(super) fn verify(&self, r: &Runner, path: &Path, video: &Value) -> Result<()> {
        for (i, (_, _, key, tag, _)) in FIELDS.iter().enumerate().filter(|(i, _)| self.raw[*i]) {
            ensure!(
                Some(raw_code(r, path, video, key, tag)?) == self.codes[i],
                "reserved {key} changed"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{Control, Tools};

    #[test]
    fn signals_bt709_in_both_output_codecs() {
        let colors = Colors {
            codes: [Some(1); 3],
            raw: [false; 3],
        };
        for (speed, flag, values) in [
            (
                Speed::Compact,
                "-svtav1-params",
                "color-primaries=1:transfer-characteristics=1:matrix-coefficients=1",
            ),
            (
                Speed::Fast,
                "-bsf:v:0",
                "hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1",
            ),
        ] {
            let mut cmd = Command::new("ffmpeg");
            colors.apply(
                &mut cmd,
                Options {
                    mode: Mode::Everyday,
                    speed,
                    output: crate::model::Output::Mirror,
                },
            );
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), [flag, values]);
        }
    }

    #[test]
    fn reserved_primaries_match_in_both_the_bitstream_and_mp4() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let control = Control::default();
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: temp.path(),
            progress: &|_| {},
            avif_jobs: None,
        };
        let mut reference: Option<Colors> = None;
        for code in [0, 3] {
            let path = temp.path().join(format!("primary-{code}.mp4"));
            r.run(
                tools
                    .command("ffmpeg")
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "testsrc2=size=128x96:rate=25",
                        "-frames:v",
                        "4",
                        "-c:v",
                        "libsvtav1",
                        "-preset",
                        "9",
                        "-pix_fmt",
                        "yuv420p10le",
                        "-svtav1-params",
                        "transfer-characteristics=1:matrix-coefficients=1",
                        "-color_trc",
                        "bt709",
                        "-colorspace",
                        "bt709",
                        "-bsf:v",
                    ])
                    .arg(format!("av1_metadata=color_primaries={code}"))
                    .args(["-movflags", "+write_colr"])
                    .arg(&path),
            )?;
            let stream = &super::super::probe(&r, &path)?["streams"][0];
            // This muxer initially writes 2 in the container while the codec carries 0 or 3.
            super::super::mp4::color_fields(&path, b"av01", &[(0, 2)], true)?;
            assert!(raw_code(&r, &path, stream, "color_primaries", "ColorPrimaries").is_err());
            super::super::mp4::color_fields(&path, b"av01", &[(0, code)], true)?;
            let input = super::super::probe(&r, &path)?;
            let stream = &input["streams"][0];
            assert_eq!(field(stream, "color_primaries"), "reserved");
            let colors = Colors::read(&r, &path, stream)?;
            assert_eq!(colors.codes[0], Some(code));
            colors.verify(&r, &path, stream)?;
            colors.mp4_fields(&path, Speed::Compact, false)?;
            if let Some(original) = &reference {
                assert!(original.verify(&r, &path, stream).is_err());
            } else {
                reference = Some(colors);
            }
        }
        Ok(())
    }
}
