use crate::{metadata, native, process::Tools};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;
use walkdir::WalkDir;

pub const FLOOR: u64 = 3_000_000_000;
pub fn warning_limit(bytes: u64) -> u64 {
    bytes / 2 + 5_000_000_000
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Jpeg,
    Png,
    Tiff,
    Bmp,
    Heic,
    Avif,
    Jxl,
    Webp,
    Gif,
    Raw,
    Photoshop,
    Image,
    Video,
    Other,
    PhotosLibrary,
    Suspect,
    Unreadable,
    Link,
}
impl Kind {
    pub fn image(self) -> bool {
        matches!(
            self,
            Self::Jpeg
                | Self::Png
                | Self::Tiff
                | Self::Bmp
                | Self::Heic
                | Self::Avif
                | Self::Jxl
                | Self::Webp
                | Self::Gif
                | Self::Raw
                | Self::Image
        )
    }

    fn may_encode_image(self) -> bool {
        self.image() && !matches!(self, Self::Raw | Self::Avif | Self::Jxl)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub device: u64,
    pub inode: u64,
    pub bytes: u64,
    pub seconds: i64,
    pub nanos: i64,
}
impl From<&fs::Metadata> for Stamp {
    fn from(m: &fs::Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            bytes: m.len(),
            seconds: m.mtime(),
            nanos: m.mtime_nsec(),
        }
    }
}
impl Stamp {
    pub fn read(path: &Path) -> Result<Self> {
        let m = fs::symlink_metadata(path)?;
        if !m.is_file() {
            bail!("fileChanged")
        }
        Ok(Self::from(&m))
    }
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: Kind,
    pub stamp: Option<Stamp>,
    pub live: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pixels: Option<u64>,
}
impl Entry {
    pub fn size(&self) -> u64 {
        self.stamp.map(|s| s.bytes).unwrap_or_default()
    }

    pub fn needs_large_image_slot(&self) -> bool {
        // Unknown dimensions, including in older checkpoints, use the tighter limit.
        self.kind.may_encode_image() && self.pixels.is_none_or(|pixels| pixels > 40_000_000)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Scan {
    pub root: PathBuf,
    pub files: Vec<Entry>,
    pub directories: Vec<PathBuf>,
    #[serde(default)]
    pub live_verified: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub root: PathBuf,
    pub images: usize,
    pub videos: usize,
    pub files: usize,
    pub bytes: u64,
    pub free: u64,
    pub recommended: u64,
}

pub fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .nfd()
        .collect::<String>()
        .to_lowercase()
}
pub fn ext(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn photos_library(path: &Path) -> bool {
    path.extension()
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case("photoslibrary"))
        || path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(".photoslibrary"))
}

pub fn in_photos_library(path: &Path) -> bool {
    path.ancestors().any(photos_library)
}

pub(crate) fn kind(path: &Path) -> std::io::Result<Kind> {
    use Kind::*;
    let mut buffer = [0u8; 512];
    let n = fs::File::open(path)?.read(&mut buffer)?;
    let b = &buffer[..n];
    let suffix = ext(path);
    let raw_suffix = matches!(
        suffix.as_str(),
        "arw" | "dng" | "cr3" | "cr2" | "nef" | "nrw" | "orf" | "rw2" | "raf" | "srw" | "pef"
    );
    let format = if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Jpeg
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Png
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Gif
    } else if b.starts_with(b"BM") {
        Bmp
    } else if b.starts_with(b"8BPS") {
        Photoshop
    } else if b.starts_with(b"FUJIFILMCCD-RAW") {
        Raw
    } else if matches!(b.get(..4), Some(b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+")) {
        if raw_suffix || native::image(path).is_some_and(|i| i.kind.contains("camera-raw")) {
            Raw
        } else {
            Tiff
        }
    } else if b.starts_with(&[0xff, 0x0a]) || b.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        Jxl
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        Webp
    } else if b.get(4..8) == Some(b"ftyp") {
        let len = u32::from_be_bytes(b[..4].try_into().unwrap()) as usize;
        let (brands, _) = b[8..len.min(n).max(8)].as_chunks::<4>();
        if brands.contains(b"crx ") {
            Raw
        } else if brands.iter().any(|v| matches!(v, b"avif" | b"avis")) {
            Avif
        } else if brands
            .iter()
            .any(|v| matches!(v, b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"))
        {
            Heic
        } else {
            Video
        }
    } else if matches!(b.get(4..8), Some(b"moov" | b"mdat" | b"wide" | b"free"))
        || b.starts_with(b"\x1a\x45\xdf\xa3")
        || b.starts_with(b"\x06\x0e\x2b\x34")
        || (b.starts_with(b"RIFF") && b.get(8..12) == Some(b"AVI "))
        || (b.first() == Some(&0x47) && b.get(188) == Some(&0x47))
    {
        Video
    } else if let Some(i) = native::image(path) {
        if i.kind.contains("camera-raw") {
            Raw
        } else {
            Image
        }
    } else if raw_suffix
        || matches!(
            suffix.as_str(),
            "heic"
                | "jpg"
                | "jpeg"
                | "png"
                | "bmp"
                | "gif"
                | "tiff"
                | "webp"
                | "avif"
                | "jxl"
                | "mov"
                | "mp4"
                | "mkv"
                | "m4v"
                | "avi"
                | "mxf"
        )
    {
        Suspect
    } else {
        Other
    };
    Ok(format)
}

impl Scan {
    pub fn read(input: &Path, tools: &Tools) -> Result<Self> {
        let root = input.canonicalize().context("folderAccess")?;
        if !root.is_dir() || root.parent().is_none() {
            bail!("selectFolder")
        }
        if in_photos_library(&root) {
            bail!("photosLibraryFolder");
        }
        fs::read_dir(&root).context("folderAccess")?;
        let mut files = Vec::new();
        let mut directories = Vec::new();
        let mut candidates: HashMap<String, Vec<usize>> = HashMap::new();
        let mut walker = WalkDir::new(&root)
            .min_depth(1)
            .follow_links(false)
            .sort_by_file_name()
            .into_iter();
        while let Some(item) = walker.next() {
            let (path, error) = match item {
                Ok(item) => (item.into_path(), false),
                Err(error) => (
                    error
                        .path()
                        .ok_or_else(|| anyhow!("folderAccess"))?
                        .to_owned(),
                    true,
                ),
            };
            let relative = path.strip_prefix(&root)?.to_owned();
            let meta = fs::symlink_metadata(&path).ok();
            if !error && meta.as_ref().is_some_and(|m| m.is_dir()) {
                if photos_library(&relative) {
                    walker.skip_current_dir();
                    files.push(Entry {
                        path: relative,
                        kind: Kind::PhotosLibrary,
                        stamp: None,
                        live: false,
                        pixels: None,
                    });
                } else {
                    directories.push(relative);
                }
                continue;
            }
            let k = match &meta {
                Some(m) if m.is_symlink() => Kind::Link,
                Some(m) if !error && m.is_file() => kind(&path).unwrap_or(Kind::Unreadable),
                _ => Kind::Unreadable,
            };
            if matches!(k, Kind::Jpeg | Kind::Heic) || (k == Kind::Video && ext(&relative) == "mov")
            {
                candidates
                    .entry(path_key(&relative.with_extension("")))
                    .or_default()
                    .push(files.len());
            }
            let pixels = if k.may_encode_image() {
                native::image(&path).map(|image| image.width.saturating_mul(image.height))
            } else {
                None
            };
            files.push(Entry {
                path: relative,
                kind: k,
                stamp: meta.filter(|m| m.is_file()).as_ref().map(Into::into),
                live: false,
                pixels,
            });
        }
        verify_live_pairs(&root, tools, &mut files, candidates).context("livePhotoScan")?;
        Ok(Self {
            root,
            files,
            directories,
            live_verified: true,
        })
    }

    pub fn preview(&self, in_place: bool) -> Result<Preview> {
        let target = if in_place {
            self.root.as_path()
        } else {
            self.root.parent().context("folderAccess")?
        };
        tempfile::Builder::new()
            .prefix(".plume-access-")
            .tempfile_in(target)
            .context("folderWrite")?;
        let bytes = self.files.iter().map(Entry::size).sum();
        Ok(Preview {
            root: self.root.clone(),
            images: self.files.iter().filter(|e| e.kind.image()).count(),
            videos: self.files.iter().filter(|e| e.kind == Kind::Video).count(),
            files: self.files.len(),
            bytes,
            free: fs2::available_space(target)?,
            recommended: warning_limit(bytes),
        })
    }
}

fn verify_live_pairs(
    root: &Path,
    tools: &Tools,
    files: &mut [Entry],
    mut candidates: HashMap<String, Vec<usize>>,
) -> Result<()> {
    candidates.retain(|_, group| {
        group.iter().any(|&i| files[i].kind == Kind::Video)
            && group.iter().any(|&i| files[i].kind != Kind::Video)
    });
    let paths: Vec<_> = candidates
        .values()
        .flatten()
        .map(|&i| root.join(&files[i].path))
        .collect();
    let tags = metadata::live_identifiers(tools, &paths)?;
    for group in candidates.values() {
        let identifiers: Vec<_> = group
            .iter()
            .filter_map(|&i| {
                let video = files[i].kind == Kind::Video;
                let key = if video {
                    "Keys:ContentIdentifier"
                } else {
                    "Apple:ContentIdentifier"
                };
                let path = root.join(&files[i].path);
                let value = tags.get(path.to_str()?)?[key].as_str()?.trim();
                (!value.is_empty()).then(|| {
                    let id = uuid::Uuid::parse_str(value)
                        .map_or_else(|_| value.to_owned(), |id| id.to_string());
                    (i, video, id)
                })
            })
            .collect();
        for (i, video, id) in &identifiers {
            files[*i].live = identifiers
                .iter()
                .any(|(_, other_video, other_id)| video != other_video && id == other_id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn detects_content_and_skips_the_contents_of_photo_libraries() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("empty")).unwrap();
        fs::write(dir.path().join("p.jpg"), b"\xff\xd8\xff\xe0").unwrap();
        fs::write(dir.path().join("p.mov"), b"\0\0\0\x14ftypqt  \0\0\0\0qt  ").unwrap();
        fs::write(dir.path().join("not-a-video.mp4"), b"\x89PNG\r\n\x1a\n").unwrap();
        symlink(dir.path(), dir.path().join("loop")).unwrap();
        let library = dir.path().join("Photos.PhotosLibrary");
        fs::create_dir_all(library.join("originals"))?;
        fs::write(library.join("originals/p.jpg"), b"\xff\xd8\xff\xe0")?;
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let s = Scan::read(dir.path(), &tools)?;
        assert_eq!(s.files.len(), 5);
        assert!(s.files.iter().all(|entry| !entry.live));
        assert!(s
            .files
            .iter()
            .any(|entry| entry.kind == Kind::PhotosLibrary));
        assert!(Scan::read(&library, &tools).is_err());
        assert!(Scan::read(&library.join("originals"), &tools).is_err());
        assert_eq!(s.preview(false).unwrap().images, 2);
        assert_eq!(s.directories, [PathBuf::from("empty")]);
        assert_eq!(warning_limit(1_000_000_000), 5_500_000_000);
        Ok(())
    }
}
