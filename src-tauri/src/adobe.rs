use crate::{picture::digest, process::Runner};
use anyhow::{ensure, Context, Result};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
};

// Photoshop splits large image resource blocks across JPEG APP13 segments.
// Stream the segments into a staging file without decoding or flattening them.
fn jpeg_resources(source: &Path, destination: &Path) -> Result<bool> {
    let mut input = BufReader::new(File::open(source)?);
    let mut pair = [0; 2];
    input.read_exact(&mut pair)?;
    if pair != [0xff, 0xd8] {
        return Ok(false);
    }
    let mut output = File::create_new(destination)?;
    let mut found = false;
    loop {
        input.read_exact(&mut pair)?;
        ensure!(pair[0] == 0xff, "invalid JPEG marker");
        while pair[1] == 0xff {
            input.read_exact(&mut pair[1..])?;
        }
        let marker = pair[1];
        match marker {
            0xda | 0xd9 => return Ok(found),
            0x01 | 0xd0..=0xd7 => continue,
            _ => {}
        }
        input.read_exact(&mut pair)?;
        let size = u16::from_be_bytes(pair)
            .checked_sub(2)
            .context("invalid JPEG segment length")?;
        if marker != 0xed {
            input.seek_relative(i64::from(size))?;
            continue;
        }
        let mut segment = vec![0; usize::from(size)];
        input.read_exact(&mut segment)?;
        let resource = if let Some(bytes) = segment.strip_prefix(b"Photoshop 3.0\0") {
            bytes
        } else if segment.starts_with(b"Adobe_Photoshop2.5:") {
            segment.get(27..).context("short Photoshop segment")?
        } else {
            continue;
        };
        output.write_all(resource)?;
        found = true;
    }
}

pub struct Resources {
    config: PathBuf,
    hash: [u8; 32],
}

impl Resources {
    pub fn copy_to_avif(r: &Runner, source: &Path, target: &Path) -> Result<Option<Self>> {
        let block = target.with_file_name("photoshop.irb");
        if !jpeg_resources(source, &block)? {
            return Ok(None);
        }
        let config = target.with_file_name("photoshop.config");
        fs::write(&config, include_bytes!("photoshop.config"))?;
        let resources = Self {
            config,
            hash: digest(&block)?,
        };
        // Do not overwrite a distinct resource directory already present in EXIF.
        if let Some(existing) = resources.read_hash(r, target)? {
            ensure!(
                existing == resources.hash,
                "conflicting Photoshop resources"
            );
        } else {
            let mut field = OsString::from("-IFD0:PhotoshopImageResources<=");
            field.push(block);
            r.run(
                r.tools
                    .exiftool(&resources.config)
                    .arg("-overwrite_original")
                    .arg(field)
                    .arg(target),
            )?;
        }
        Ok(Some(resources))
    }

    fn read_hash(&self, r: &Runner, target: &Path) -> Result<Option<[u8; 32]>> {
        // Export into the private staging directory so large resources bypass
        // the bounded subprocess output buffer.
        r.run(
            r.tools
                .exiftool(&self.config)
                .args([
                    "-b",
                    "-IFD0:PhotoshopImageResources",
                    "-w!",
                    ".irb-readback",
                ])
                .arg(target),
        )?;
        let path = target.with_extension("irb-readback");
        if !path.try_exists()? {
            return Ok(None);
        }
        let hash = digest(&path)?;
        fs::remove_file(path)?;
        Ok(Some(hash))
    }

    pub fn verify(&self, r: &Runner, target: &Path) -> Result<()> {
        ensure!(
            self.read_hash(r, target)? == Some(self.hash),
            "Photoshop resources changed"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_split_app13_resources_without_other_jpeg_segments() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let jpeg = dir.path().join("photo.cache");
        let block = dir.path().join("resources");
        let mut bytes = vec![0xff, 0xd8];
        for (marker, payload) in [
            (0xed, &b"Photoshop 3.0\0first"[..]),
            (0xed, &b"Photoshop 3.0\0second"[..]),
            (0xed, &b"Adobe_CM unrelated"[..]),
            (0xe1, &b"other metadata"[..]),
        ] {
            bytes.extend([0xff, marker]);
            bytes.extend(u16::try_from(payload.len() + 2)?.to_be_bytes());
            bytes.extend(payload);
        }
        bytes.extend([0xff, 0xda]);
        fs::write(&jpeg, bytes)?;
        assert!(jpeg_resources(&jpeg, &block)?);
        assert_eq!(fs::read(block)?, b"firstsecond");
        Ok(())
    }
}
