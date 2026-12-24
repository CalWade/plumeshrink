use crate::{
    adobe::Resources,
    process::{Runner, Tools},
    scan::Kind,
};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

type Tags = BTreeMap<String, Vec<Value>>;

// ExifTool assigns these tags to the image's particular container and IFD layout.
// They describe encoded samples and offsets; the decoded image is verified separately.
const STRUCTURAL: &[&str] = &[
    "ImageWidth",
    "ImageHeight",
    "ImageLength",
    "BitsPerSample",
    "Compression",
    "PhotometricInterpretation",
    "SamplesPerPixel",
    "RowsPerStrip",
    "StripOffsets",
    "StripByteCounts",
    "TileWidth",
    "TileLength",
    "TileOffsets",
    "TileByteCounts",
    "PlanarConfiguration",
    "FillOrder",
    "Predictor",
    "ExtraSamples",
    "SampleFormat",
    "YCbCrSubSampling",
    "YCbCrPositioning",
    "ThumbnailOffset",
    "ThumbnailLength",
    "ExifOffset",
    "GPSInfo",
    "InteropOffset",
    "ComponentsConfiguration",
    "ExifImageWidth",
    "ExifImageHeight",
    "ImageDataSize",
    "Padding",
    "ByteOrder",
    "JpgFromRawStart",
    "PreviewImageStart",
];

fn read(runner: &Runner, path: &Path, avif: bool) -> Result<Tags> {
    let mut command = runner.tools.command("exiftool");
    command.args([
        "-j",
        "-G1",
        "-n",
        "-a",
        "-struct",
        "-b",
        "-EXIF:all",
        "-XMP:all",
        "-IPTC:all",
        "-MakerNotes:all",
        "-ICC_Profile",
        "-ColorPrimaries",
        "-TransferCharacteristics",
        "-ContentIdentifier",
        "-GPSCoordinates",
        "-Artist",
        "-Author",
        "-Copyright",
        "-Title",
        "-Description",
        "-Keywords",
        "-CreationDate",
        "-CreateDate",
        "-ModifyDate",
        "-Make",
        "-Model",
        "-LocationInformation",
    ]);
    if avif {
        // ExifTool can expose a manifest's title through the unqualified -Title lookup.
        command.args(["-Photoshop:all", "--JUMBF:all"]);
    }
    let data = runner.run(command.arg(path))?;
    let json: Vec<BTreeMap<String, Value>> = serde_json::from_slice(&data)?;
    let mut tags = Tags::new();
    for (key, value) in json.into_iter().next().context("metadata")? {
        let Some((group, name)) = key.split_once(':') else {
            continue;
        };
        if matches!(group, "System" | "File" | "Composite" | "ExifTool")
            || STRUCTURAL.contains(&name)
        {
            continue;
        }
        // QuickTime writes an all-zero date when the source has no timestamp.
        if matches!(name, "CreateDate" | "ModifyDate")
            && value.as_str().is_some_and(|d| d.starts_with("0000:00:00"))
        {
            continue;
        }
        // XMP namespaces may define unrelated tags with the same short name.
        let key = if group.starts_with("XMP-") || matches!(group, "IPTC" | "Photoshop") {
            key
        } else {
            name.to_owned()
        };
        let values = tags.entry(key).or_default();
        if !values.contains(&value) {
            values.push(value);
        }
    }
    Ok(tags)
}

fn contains(source: &Tags, target: &Tags) -> bool {
    source.iter().all(|(key, values)| {
        target
            .get(key)
            .is_some_and(|found| values.iter().all(|v| found.contains(v)))
    })
}

pub fn live_identifiers(
    tools: &Tools,
    paths: &[std::path::PathBuf],
) -> Result<BTreeMap<String, Value>> {
    let mut identifiers = BTreeMap::new();
    for batch in paths.chunks(64) {
        let output = tools
            .command("exiftool")
            .args([
                "-fast",
                "-j",
                "-G1",
                "-Apple:ContentIdentifier",
                "-Keys:ContentIdentifier",
            ])
            .args(batch)
            .output()?;
        // ExifTool can return status 1 for a single unreadable candidate and
        // still report the other files in the batch.
        for fields in serde_json::from_slice::<Vec<Value>>(&output.stdout)? {
            if let Some(file) = fields["SourceFile"].as_str() {
                identifiers.insert(file.to_owned(), fields);
            }
        }
    }
    Ok(identifiers)
}

pub fn photo_protection(r: &Runner, source: &Path, kind: Kind) -> Result<Option<&'static str>> {
    if !matches!(kind, Kind::Jpeg | Kind::Heic | Kind::Avif) {
        return Ok(None);
    }
    let output = r.run(
        r.tools
            .command("exiftool")
            .args([
                "-fast",
                "-j",
                "-G1",
                "-n",
                "-XMP-GCamera:MotionPhoto",
                "-XMP-GCamera:MicroVideo",
                "-XMP-GCamera:MicroVideoOffset",
                "-XMP-GContainer:DirectoryItemSemantic",
                "-XMP-hdrgm:Version",
                "-MPF0:NumberOfImages",
                "-File:ColorComponents",
            ])
            .arg(source),
    )?;
    let photos: Vec<Value> = serde_json::from_slice(&output)?;
    let tags = photos.first().context("metadata")?;
    let semantic = &tags["XMP-GContainer:DirectoryItemSemantic"];
    let contains_item = |kind: &str| {
        semantic == kind
            || semantic
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item == kind))
    };
    if tags["XMP-GCamera:MotionPhoto"] == 1
        || tags["XMP-GCamera:MicroVideo"] == 1
        || tags["XMP-GCamera:MicroVideoOffset"]
            .as_u64()
            .is_some_and(|n| n > 0)
        || contains_item("MotionPhoto")
    {
        return Ok(Some("androidMotionPhoto"));
    }
    if !tags["XMP-hdrgm:Version"].is_null() || contains_item("GainMap") {
        return Ok(Some("photoGainMap"));
    }
    if tags["File:ColorComponents"] == 4 {
        return Ok(Some("printColor"));
    }
    if tags["MPF0:NumberOfImages"].as_u64().is_some_and(|n| n > 1) {
        return Ok(Some("multiFrame"));
    }
    Ok(None)
}

fn xmp_digest(runner: &Runner, path: &Path) -> Result<Option<[u8; 32]>> {
    use sha2::{Digest, Sha256};
    runner.read_output(
        runner
            .tools
            .command("exiftool")
            .args(["-a", "-b", "-XMP"])
            .arg(path),
        |mut reader| {
            let mut digest = Sha256::new();
            let bytes = std::io::copy(&mut reader, &mut digest)?;
            Ok((bytes > 0).then(|| digest.finalize().into()))
        },
    )
}

pub fn inherit(runner: &Runner, source: &Path, target: &Path, live: bool) -> Result<()> {
    let avif = target.extension().is_some_and(|ext| ext == "avif");
    let mut source_tags = read(runner, source, avif)?;
    if avif {
        // libavif moves the primary image's EXIF orientation to irot/imir.
        source_tags.remove("Orientation");
    }
    let video = matches!(
        target.extension().and_then(|v| v.to_str()),
        Some("mkv" | "mp4")
    );
    if video {
        // QuickTime and Matroska expose video color fields under different tag names.
        // The video path compares ffprobe's normalized primaries, transfer, matrix and range.
        source_tags.remove("ColorPrimaries");
        source_tags.remove("TransferCharacteristics");
    }
    // JPEG XL stores its original ICC inside the codestream, outside ExifTool's tag view.
    let jxl_icc = target.extension().is_some_and(|s| s == "jxl")
        && source_tags.remove("ICC_Profile").is_some();
    if live && !source_tags.contains_key("ContentIdentifier") {
        bail!("livePhoto")
    }
    let photoshop = if avif {
        Resources::copy_to_avif(runner, source, target)?
    } else {
        None
    };
    let source_xmp = if video {
        xmp_digest(runner, source)?
    } else {
        None
    };
    let xmp_changed = source_xmp.is_some() && xmp_digest(runner, target)? != source_xmp;
    if xmp_changed
        || (!source_tags.is_empty() && !contains(&source_tags, &read(runner, target, avif)?))
    {
        let mut write = runner.tools.command("exiftool");
        write
            .args(["-overwrite_original", "-TagsFromFile"])
            .arg(source)
            .args(["-all:all", "-icc_profile"]);
        if source_xmp.is_some() {
            // Copy the packet itself, including its toolkit and edit history.
            // Other tag groups can still be transferred field by field.
            write.args(["--XMP:all", "-XMP"]);
        }
        if avif {
            // AVIF can carry legacy IPTC in its EXIF item. Copy the original XMP
            // packet as a block so a field-level rewrite doesn't change its history.
            write.args([
                "-XMP",
                "-IFD0:IPTC-NAA<IPTC",
                "--IFD0:Orientation",
                "--JUMBF:all",
            ]);
        }
        runner.run(write.arg(target))?;
        if !contains(&source_tags, &read(runner, target, avif)?)
            || (source_xmp.is_some() && xmp_digest(runner, target)? != source_xmp)
        {
            bail!("metadata")
        }
    }
    if let Some(resources) = photoshop {
        resources.verify(runner, target)?;
    }
    if jxl_icc {
        let profile = target.with_file_name("original.icc");
        let mut option = std::ffi::OsString::from("--orig_icc_out=");
        option.push(&profile);
        runner.run(
            runner
                .tools
                .command("djxl")
                .arg(target)
                .arg(target.with_file_name("decoded.png"))
                .arg(option)
                .arg("--num_threads=1"),
        )?;
        let original = runner.run(
            runner
                .tools
                .command("exiftool")
                .args(["-b", "-ICC_Profile"])
                .arg(source),
        )?;
        if original.is_empty() || std::fs::read(profile)? != original {
            bail!("metadata");
        }
    }
    Ok(())
}
