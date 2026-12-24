use super::super::mp4::next_box;
use anyhow::{bail, ensure, Context, Result};
use std::{fs::File, os::unix::fs::FileExt, path::Path};

// Only edit the MP4 written by our muxer. Identify the track by its media
// handler, independently of track order, and change one bit in its tkhd flags.
pub(super) fn enable_timecode(staged: &Path) -> Result<()> {
    let file = File::options().read(true).write(true).open(staged)?;
    let mut movie = next_box(&file, &mut (0..file.metadata()?.len()), b"moov")?.context("moov")?;
    while let Some(mut track) = next_box(&file, &mut movie, b"trak")? {
        let mut media = next_box(&file, &mut track.clone(), b"mdia")?.context("mdia")?;
        let handler = next_box(&file, &mut media, b"hdlr")?.context("hdlr")?;
        ensure!(handler.end - handler.start >= 12, "short hdlr");
        let mut kind = [0; 4];
        file.read_exact_at(&mut kind, handler.start + 8)?;
        if &kind == b"tmcd" {
            let header = next_box(&file, &mut track, b"tkhd")?.context("tkhd")?;
            ensure!(header.end - header.start >= 4, "short tkhd");
            let mut flags = [0];
            let offset = header.start + 3;
            file.read_exact_at(&mut flags, offset)?;
            flags[0] |= 1;
            file.write_all_at(&flags, offset)?;
            return Ok(());
        }
    }
    bail!("missing tmcd handler")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_parent_bounds_and_extended_sizes() -> Result<()> {
        let file = tempfile::tempfile()?;
        file.write_all_at(b"\0\0\0\x01free\0\0\0\0\0\0\0\x10\0\0\0\0moovX", 0)?;
        assert_eq!(next_box(&file, &mut (0..25), b"moov")?, Some(24..25));
        assert!(next_box(&file, &mut (0..15), b"moov").is_err());
        file.write_all_at(&26u32.to_be_bytes(), 0)?;
        assert!(next_box(&file, &mut (0..25), b"moov").is_err());
        file.write_all_at(&4u32.to_be_bytes(), 0)?;
        assert!(next_box(&file, &mut (0..25), b"moov").is_err());
        Ok(())
    }
}
