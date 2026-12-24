use anyhow::{ensure, Context, Result};
use std::{fs::File, ops::Range, os::unix::fs::FileExt, path::Path};

// Return a box's payload and advance the parent cursor past it. Seek over
// media data and bound every read and size by the enclosing box.
pub(super) fn next_box(
    file: &File,
    parent: &mut Range<u64>,
    wanted: &[u8; 4],
) -> Result<Option<Range<u64>>> {
    while parent.start < parent.end {
        let start = parent.start;
        let remaining = parent.end - start;
        ensure!(remaining >= 8, "short box");
        let mut header = [0; 8];
        file.read_exact_at(&mut header, start)?;
        let size32 = u32::from_be_bytes(header[..4].try_into()?);
        let (size, prefix) = match size32 {
            0 => (remaining, 8),
            1 => {
                ensure!(remaining >= 16, "short extended box");
                let mut wide = [0; 8];
                file.read_exact_at(&mut wide, start + 8)?;
                (u64::from_be_bytes(wide), 16)
            }
            n => (u64::from(n), 8),
        };
        ensure!((prefix..=remaining).contains(&size), "invalid box size");
        parent.start = start + size;
        if &header[4..] == wanted {
            return Ok(Some(start + prefix..parent.start));
        }
    }
    Ok(None)
}

// A tkhd matrix is nine signed fixed-point integers. Identify the actual
// muxed video by its track ID; audio, covers and tmcd may surround it.
pub(super) fn video_matrix_offset(file: &File, track_id: u32) -> Result<u64> {
    let mut movie =
        next_box(file, &mut (0..file.metadata()?.len()), b"moov")?.context("missing moov")?;
    while let Some(mut track) = next_box(file, &mut movie, b"trak")? {
        let header = next_box(file, &mut track.clone(), b"tkhd")?.context("missing tkhd")?;
        ensure!(header.start < header.end, "empty tkhd");
        let mut version = [0];
        file.read_exact_at(&mut version, header.start)?;
        let (id, matrix) = match version[0] {
            0 => (12, 40),
            1 => (20, 52),
            _ => anyhow::bail!("unknown tkhd version"),
        };
        ensure!(header.end - header.start >= matrix + 36, "short tkhd");
        let mut number = [0; 4];
        file.read_exact_at(&mut number, header.start + id)?;
        if u32::from_be_bytes(number) != track_id {
            continue;
        }
        let mut media = next_box(file, &mut track, b"mdia")?.context("missing mdia")?;
        let handler = next_box(file, &mut media, b"hdlr")?.context("missing hdlr")?;
        ensure!(handler.end - handler.start >= 12, "short hdlr");
        let mut kind = [0; 4];
        file.read_exact_at(&mut kind, handler.start + 8)?;
        ensure!(&kind == b"vide", "matrix track is not video");
        return Ok(header.start + matrix);
    }
    anyhow::bail!("missing MP4 video track {track_id}")
}

// The muxer can write a reserved CICP value as "unspecified" (2) even after
// the codec bitstream is correct. Locate only our encoded visual sample entry.
pub(super) fn color_fields(
    path: &Path,
    sample_type: &[u8; 4],
    codes: &[(usize, u8)],
    write: bool,
) -> Result<()> {
    let file = File::options().read(true).write(write).open(path)?;
    let mut movie =
        next_box(&file, &mut (0..file.metadata()?.len()), b"moov")?.context("missing moov")?;
    while let Some(mut trak) = next_box(&file, &mut movie, b"trak")? {
        let mut mdia = next_box(&file, &mut trak, b"mdia")?.context("missing mdia")?;
        let mut minf = next_box(&file, &mut mdia, b"minf")?.context("missing minf")?;
        let mut stbl = next_box(&file, &mut minf, b"stbl")?.context("missing stbl")?;
        let mut stsd = next_box(&file, &mut stbl, b"stsd")?.context("missing stsd")?;
        ensure!(stsd.end - stsd.start >= 8, "short stsd");
        stsd.start += 8;
        let Some(mut entry) = next_box(&file, &mut stsd, sample_type)? else {
            continue;
        };
        ensure!(entry.end - entry.start >= 78, "short visual sample entry");
        entry.start += 78;
        let color = next_box(&file, &mut entry, b"colr")?.context("missing colr")?;
        ensure!(color.end - color.start >= 11, "short colr");
        let mut kind = [0u8; 4];
        file.read_exact_at(&mut kind, color.start)?;
        ensure!(&kind == b"nclx", "unexpected colour box");
        for &(index, code) in codes {
            ensure!(index < 3, "invalid CICP field");
            let pos = color.start + 4 + 2 * index as u64;
            let expected = u16::from(code).to_be_bytes();
            if write {
                file.write_all_at(&expected, pos)?;
            }
            let mut actual = [0u8; 2];
            file.read_exact_at(&mut actual, pos)?;
            ensure!(actual == expected, "MP4 colour code changed");
        }
        return Ok(());
    }
    anyhow::bail!("missing encoded visual sample entry")
}
