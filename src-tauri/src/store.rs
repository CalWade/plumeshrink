use crate::{
    media::{self, Decision},
    model::{
        worthwhile, Options, Output, ProcessingTime, Row, Status, VideoDiagnostics, VideoStage,
    },
    native,
    process::{is_no_space, Runner, DISK},
    scan::{in_photos_library, path_key, Entry, Kind, Scan, Stamp},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().context("checkpoint")?;
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut f, value)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
fn load<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_reader(BufReader::new(File::open(path)?))?)
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub scan: Scan,
    pub output: PathBuf,
    pub options: Options,
    pub started: u64,
    source_id: (u64, u64),
    output_id: (u64, u64),
}
fn directory_id(path: &Path) -> Result<(u64, u64)> {
    let m = fs::symlink_metadata(path)?;
    ensure!(m.is_dir(), "folderChanged");
    Ok((m.dev(), m.ino()))
}
fn mirror(root: &Path) -> Result<PathBuf> {
    let parent = root.parent().context("folderAccess")?;
    let name = root.file_name().context("folderAccess")?.to_string_lossy();
    for n in 1.. {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let dest = parent.join(format!("{name}_已压缩{suffix}"));
        match fs::create_dir(&dest) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

pub struct Store {
    pub manifest: Manifest,
    pub dir: PathBuf,
    originals: HashSet<String>,
    publish_lock: Mutex<()>,
}

pub fn safe_dir(root: &Path, relative: &Path, create: bool) -> Result<PathBuf> {
    let mut path = root.to_owned();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            bail!("unsafePath")
        };
        path.push(part);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        ensure!(fs::symlink_metadata(&path)?.is_dir(), "folderChanged");
    }
    Ok(path)
}

#[derive(Serialize, Deserialize)]
struct Pending {
    row: Row,
    source: Stamp,
    candidate: Stamp,
    swap: bool,
}
struct Workspace {
    path: PathBuf,
    cleanup: bool,
}
impl Drop for Workspace {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

impl Store {
    fn from_manifest(manifest: Manifest, dir: PathBuf) -> Self {
        let originals = manifest
            .scan
            .files
            .iter()
            .map(|e| path_key(&e.path))
            .chain(manifest.scan.directories.iter().map(|p| path_key(p)))
            .collect();
        Self {
            manifest,
            dir,
            originals,
            publish_lock: Mutex::new(()),
        }
    }
    pub fn create(data: &Path, scan: Scan, options: Options) -> Result<Self> {
        let id = Uuid::new_v4().to_string();
        let dir = data.join(&id);
        fs::create_dir_all(dir.join("done"))?;
        fs::create_dir(dir.join("pending"))?;
        let output = match options.output {
            Output::Mirror => mirror(&scan.root)?,
            Output::InPlace => scan.root.clone(),
        };
        let m = Manifest {
            id: id.clone(),
            source_id: directory_id(&scan.root)?,
            output_id: directory_id(&output)?,
            scan,
            output,
            options,
            started: now(),
        };
        save(&dir.join("manifest.json"), &m)?;
        // Install the active pointer last. A failed initialization cannot discard another resumable queue.
        let prior = load::<String>(&data.join("active.json")).ok();
        save(&data.join("active.json"), &id)?;
        if let Some(prior) = prior.filter(|p| Uuid::parse_str(p).is_ok() && p != &id) {
            let previous = data.join(prior);
            if previous.join("finished.json").is_file() {
                let _ = fs::remove_dir_all(previous);
            }
        }
        Ok(Self::from_manifest(m, dir))
    }
    pub fn active(data: &Path) -> Result<Option<Self>> {
        let pointer = data.join("active.json");
        if !pointer.try_exists()? {
            return Ok(None);
        }
        let id: String = load(&pointer)?;
        Uuid::parse_str(&id)?;
        let dir = data.join(&id);
        let m: Manifest = load(&dir.join("manifest.json"))?;
        ensure!(id == m.id, "checkpoint");
        Ok(Some(Self::from_manifest(m, dir)))
    }
    pub fn check_roots(&self) -> Result<()> {
        ensure!(
            directory_id(&self.manifest.scan.root)? == self.manifest.source_id
                && directory_id(&self.manifest.output)? == self.manifest.output_id,
            "folderChanged"
        );
        Ok(())
    }
    pub fn directories(&self) -> Result<()> {
        self.check_roots()?;
        if self.manifest.options.output == Output::Mirror {
            for path in &self.manifest.scan.directories {
                if !self.protected_library(path) {
                    safe_dir(&self.manifest.output, path, true)?;
                }
            }
        }
        Ok(())
    }
    fn protected_library(&self, relative: &Path) -> bool {
        in_photos_library(relative) || in_photos_library(&self.manifest.scan.root)
    }
    pub fn rows(&self) -> Result<Vec<Row>> {
        let mut rows = Vec::new();
        for file in fs::read_dir(self.dir.join("done"))? {
            let path = file?.path();
            if path.extension().is_some_and(|e| e == "json") {
                rows.push(load::<Row>(&path)?);
            }
        }
        rows.sort_by_key(|r| r.index);
        Ok(rows)
    }
    pub fn reveal_target(&self, row: &Row) -> Result<PathBuf> {
        let manifest = &self.manifest;
        let entry = manifest
            .scan
            .files
            .get(row.index)
            .context("finderFileMissing")?;
        let existing =
            |root: &Path, id, relative: &Path, expected: Option<Stamp>| -> Option<PathBuf> {
                if directory_id(root).ok()? != id {
                    return None;
                }
                let parent = safe_dir(root, relative.parent()?, false).ok()?;
                let path = parent.join(relative.file_name()?);
                // Reveal the directory entry itself, including skipped links and Photos libraries.
                let found = fs::symlink_metadata(&path).ok()?;
                if expected
                    .is_some_and(|stamp| (stamp.device, stamp.inode) != (found.dev(), found.ino()))
                {
                    return None;
                }
                Some(path)
            };
        let replaced_in_place =
            manifest.options.output == Output::InPlace && row.status == Status::Compressed;
        row.result
            .as_deref()
            .and_then(|p| existing(&manifest.output, manifest.output_id, p, row.published))
            .or_else(|| {
                existing(
                    &manifest.scan.root,
                    manifest.source_id,
                    &entry.path,
                    if replaced_in_place { entry.stamp } else { None },
                )
            })
            .or_else(|| {
                let path = row.trashed_original.as_ref()?;
                (Stamp::read(path).ok()? == entry.stamp?).then(|| path.clone())
            })
            .context("finderFileMissing")
    }
    pub fn recover(&self) -> Result<Vec<Row>> {
        let mut recovered = Vec::new();
        for file in fs::read_dir(self.dir.join("pending"))? {
            let path = file?.path();
            if path.extension().is_none_or(|v| v != "json") {
                continue;
            }
            let pending: Pending = load(&path)?;
            // A job created before library protection may have staged work
            // inside a package. Leave those files alone when resuming it.
            if pending
                .row
                .file
                .parent()
                .is_some_and(|parent| self.protected_library(parent))
            {
                continue;
            }
            let done = self
                .dir
                .join("done")
                .join(format!("{}.json", pending.row.index));
            if done.is_file() {
                fs::remove_file(path)?;
            } else {
                recovered.push(self.replay(&pending)?);
            }
        }
        let prefix = format!(".plume-{}-", self.manifest.id);
        for parent in std::iter::once(Path::new(""))
            .chain(self.manifest.scan.directories.iter().map(PathBuf::as_path))
        {
            if self.protected_library(parent) {
                continue;
            }
            let folder = self.manifest.output.join(parent);
            if safe_dir(&self.manifest.output, parent, false).is_err() {
                continue;
            }
            let children = match fs::read_dir(&folder) {
                Ok(children) => children,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e.into()),
            };
            for child in children {
                let child = child?;
                let name = child.file_name();
                let Some(i) = name
                    .to_str()
                    .and_then(|v| v.strip_prefix(&prefix))
                    .and_then(|v| v.parse::<usize>().ok())
                else {
                    continue;
                };
                if i < self.manifest.scan.files.len()
                    && child.path() == self.stage(i)
                    && child.file_type()?.is_dir()
                {
                    fs::remove_dir_all(child.path())?;
                }
            }
        }
        Ok(recovered)
    }
    fn record(&self, row: &Row) -> Result<()> {
        save(
            &self.dir.join("done").join(format!("{}.json", row.index)),
            row,
        )
    }
    fn pending(&self, index: usize) -> PathBuf {
        self.dir.join("pending").join(format!("{index}.json"))
    }
    fn stage(&self, index: usize) -> PathBuf {
        let parent = self.manifest.scan.files[index]
            .path
            .parent()
            .unwrap_or(Path::new(""));
        self.manifest
            .output
            .join(parent)
            .join(format!(".plume-{}-{index}", self.manifest.id))
    }
    fn paths(&self, entry: &Entry) -> Result<()> {
        self.check_roots()?;
        let p = entry.path.parent().context("unsafePath")?;
        safe_dir(&self.manifest.scan.root, p, false)?;
        safe_dir(
            &self.manifest.output,
            p,
            self.manifest.options.output == Output::Mirror,
        )?;
        Ok(())
    }
    fn destination(&self, entry: &Entry, extension: &str) -> Result<PathBuf> {
        let original = &entry.path;
        if original
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(extension))
        {
            return Ok(original.clone());
        }
        let base = original.with_extension(extension);
        let stem = original
            .file_stem()
            .context("unsafePath")?
            .to_string_lossy();
        for n in 0.. {
            let candidate = if n == 0 {
                base.clone()
            } else {
                base.with_file_name(format!("{stem} ({n}).{extension}"))
            };
            if !self.originals.contains(&path_key(&candidate))
                && matches!(fs::symlink_metadata(self.manifest.output.join(&candidate)),Err(e) if e.kind()==io::ErrorKind::NotFound)
            {
                return Ok(candidate);
            }
            if entry.live {
                bail!("livePhoto");
            }
        }
        unreachable!()
    }

    fn replay(&self, p: &Pending) -> Result<Row> {
        self.replay_with(p, native::trash)
    }
    fn finish_pending(&self, row: Row, stage: &Path) -> Result<Row> {
        self.record(&row)?;
        fs::remove_file(self.pending(row.index))?;
        fs::remove_dir_all(stage)?;
        Ok(row)
    }
    fn replay_with(
        &self,
        p: &Pending,
        trash: impl Fn(&Path) -> io::Result<Option<PathBuf>>,
    ) -> Result<Row> {
        let m = &self.manifest;
        let i = p.row.index;
        let entry = &m.scan.files[i];
        self.paths(entry)?;
        let result = p.row.result.as_ref().context("checkpoint")?;
        let dest = m.output.join(result);
        let source = m.scan.root.join(&entry.path);
        let stage = self.stage(i);
        let ready = stage
            .join("ready")
            .join(entry.path.file_name().context("unsafePath")?);
        if Stamp::read(&dest).ok() != Some(p.candidate) {
            // Only abandon a candidate that is demonstrably still staged. After an exchange
            // the same pathname holds the user's original and must survive an uncertain recovery.
            ensure!(Stamp::read(&ready)? == p.candidate, "pendingTransaction");
            let reason = if Stamp::read(&source).ok() != Some(p.source) {
                Some("fileChanged")
            } else {
                match native::publish(&ready, &dest, p.swap) {
                    Ok(()) => None,
                    Err(e) if !p.swap && e.kind() == io::ErrorKind::AlreadyExists => {
                        Some("nameConflict")
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            if let Some(reason) = reason {
                let mut skipped = p.row.clone();
                skipped.status = Status::Skipped;
                skipped.reason = reason.into();
                skipped.result = None;
                skipped.after = skipped.before;
                return self.finish_pending(skipped, &stage);
            }
        }
        let mut row = p.row.clone();
        row.published = Some(p.candidate);
        if row.status == Status::Compressed && m.options.output == Output::InPlace {
            let old = if p.swap { &ready } else { &source };
            let old_exists = match fs::symlink_metadata(old) {
                Ok(_) => true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.into()),
            };
            if old_exists {
                ensure!(Stamp::read(old)? == p.source, "pendingTransaction");
                if let Ok(location) = trash(old) {
                    row.trashed_original = location.filter(|path| path.to_str().is_some());
                } else {
                    // Restore the old name before allowing cleanup of the staging directory.
                    ensure!(Stamp::read(&dest)? == p.candidate, "fileChanged");
                    native::publish(&dest, &ready, p.swap)?;
                    let mut kept = p.row.clone();
                    kept.status = Status::Kept;
                    kept.reason = "trashFailed".into();
                    if let Some(d) = &mut kept.diagnostics {
                        d.stage = VideoStage::Publication;
                    }
                    kept.result = Some(entry.path.clone());
                    kept.after = kept.before;
                    return self.finish_pending(kept, &stage);
                }
            }
        }
        self.finish_pending(row, &stage)
    }
    pub fn run_file(&self, i: usize, r: &Runner) -> Result<Row> {
        let started_ms = now();
        let started = Instant::now();
        let m = &self.manifest;
        let e = &m.scan.files[i];
        let row =
            |status, reason: &str, result, after, diagnostics: Option<VideoDiagnostics>| Row {
                index: i,
                file: e.path.clone(),
                status,
                reason: reason.into(),
                before: e.size(),
                after,
                processing: Some(ProcessingTime {
                    started_ms,
                    duration_ms: (started.elapsed().as_millis() as u64).max(1),
                }),
                diagnostics: diagnostics.or_else(|| {
                    (e.kind == Kind::Video)
                        .then(|| VideoDiagnostics::new(m.options, VideoStage::FileAccess))
                }),
                published: None,
                trashed_original: None,
                result,
            };
        if e.kind == Kind::PhotosLibrary
            || e.path
                .parent()
                .is_some_and(|parent| self.protected_library(parent))
        {
            let result = row(Status::Skipped, "photosLibrary", None, e.size(), None);
            self.record(&result)?;
            return Ok(result);
        }
        self.paths(e)?;
        let pending = self.pending(i);
        if pending.try_exists()? {
            let _lock = self.publish_lock.lock().unwrap();
            return self.replay(&load(&pending)?);
        }
        let source = m.scan.root.join(&e.path);
        if e.stamp.is_none() || matches!(e.kind, Kind::Link | Kind::Unreadable) {
            let result = row(
                Status::Skipped,
                if e.kind == Kind::Link {
                    "link"
                } else {
                    "damaged"
                },
                None,
                e.size(),
                None,
            );
            self.record(&result)?;
            return Ok(result);
        }
        let stamp = e.stamp.unwrap();
        if Stamp::read(&source).ok() != Some(stamp) {
            let result = row(Status::Skipped, "fileChanged", None, e.size(), None);
            self.record(&result)?;
            return Ok(result);
        }
        let path = self.stage(i);
        if path.try_exists()? {
            fs::remove_dir_all(&path)?;
        }
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let mut stage = Workspace {
            path,
            cleanup: true,
        };
        let handle = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&source)?;
        let metadata = handle.metadata()?;
        ensure!(Stamp::from(&metadata) == stamp, "fileChanged");
        let flags = std::os::macos::fs::MetadataExt::st_flags(&metadata);
        let writable = !metadata.permissions().readonly()
            && flags & (libc::UF_IMMUTABLE | libc::SF_IMMUTABLE) == 0;
        let locked = match fs2::FileExt::try_lock_shared(&handle) {
            Ok(()) => false,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => true,
            // Some network volumes do not implement advisory locks.
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::ENOSYS)) => false,
            Err(e) => return Err(e.into()),
        };
        let mut diagnostics = None;
        let encoded = if !writable || locked {
            Ok(Decision::Skip("locked"))
        } else if e.live && !m.scan.live_verified {
            Ok(Decision::Keep("unverifiedLivePhoto"))
        } else {
            media::encode(r, e, &source, &stage.path, m.options, &mut diagnostics)
        };
        let decision = match encoded {
            Ok(v) => v,
            Err(error) => {
                if r.control.get() >= DISK || is_no_space(&error) {
                    return Err(error);
                }
                let reason = error.to_string();
                match reason.as_str() {
                    "metadata" => Decision::Keep("metadata"),
                    "videoTimecode" => Decision::Keep("videoTimecode"),
                    "videoCover" => Decision::Keep("videoCover"),
                    "videoColor" => Decision::Keep("videoColor"),
                    "videoDisplayMatrix" => Decision::Keep("videoDisplayMatrix"),
                    "videoDisplayMatrixMkv" => Decision::Keep("videoDisplayMatrixMkv"),
                    "sourceVideoTimestamps" => Decision::Keep("sourceVideoTimestamps"),
                    "quality" | "animation" => Decision::Keep("quality"),
                    "hdr" => Decision::Keep("hdr"),
                    "damaged" => Decision::Skip("damaged"),
                    _ => Decision::Skip("encodeFailed"),
                }
            }
        };
        r.check()?;
        ensure!(Stamp::read(&source)? == stamp, "fileChanged");
        let _lock = self.publish_lock.lock().unwrap();
        let mut decision = decision;
        let mut dest = e.path.clone();
        if let Decision::Candidate(path, _) = &decision {
            let inherit = fs::set_permissions(path, metadata.permissions())
                .and_then(|_| native::metadata(&source, path));
            if let Err(error) = inherit {
                if error.raw_os_error() == Some(libc::ENOSPC) {
                    return Err(error.into());
                }
                if let Some(d) = &mut diagnostics {
                    d.stage = VideoStage::Metadata;
                    d.detail = Some(error.to_string());
                }
                decision = Decision::Keep("metadata");
            } else if !worthwhile(e.size(), fs::metadata(path)?.len()) {
                if let Some(d) = &mut diagnostics {
                    d.stage = VideoStage::SizeGuard;
                }
                decision = Decision::Keep("smallGain");
            } else {
                match self.destination(
                    e,
                    path.extension()
                        .and_then(|v| v.to_str())
                        .context("invalidTarget")?,
                ) {
                    Ok(p) => dest = p,
                    Err(error) if error.to_string() == "livePhoto" => {
                        decision = Decision::Keep("livePhoto")
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        let (status, reason, content) = match decision {
            Decision::Candidate(path, reason) => (Status::Compressed, reason, Some(path)),
            Decision::Keep(reason) => (Status::Kept, reason, None),
            Decision::Skip(reason) => (Status::Skipped, reason, None),
        };
        if status == Status::Compressed {
            if let Some(d) = &mut diagnostics {
                d.stage = VideoStage::Complete;
            }
        }
        if content.is_none() && m.options.output == Output::InPlace {
            let result = row(status, reason, Some(e.path.clone()), e.size(), diagnostics);
            self.record(&result)?;
            return Ok(result);
        }
        let ready_dir = stage.path.join("ready");
        fs::create_dir(&ready_dir)?;
        let ready = ready_dir.join(e.path.file_name().context("unsafePath")?);
        if let Some(path) = content {
            fs::rename(path, &ready)?;
        } else {
            copy_original(&source, &ready, r)?;
        }
        let candidate = Stamp::read(&ready)?;
        ensure!(Stamp::read(&source)? == stamp, "fileChanged");
        if status != Status::Compressed {
            ensure!(candidate.bytes == stamp.bytes, "fileChanged");
        }
        let swap = m.options.output == Output::InPlace && dest == e.path;
        let result = row(status, reason, Some(dest), candidate.bytes, diagnostics);
        let op = Pending {
            row: result,
            source: stamp,
            candidate,
            swap,
        };
        r.check()?;
        save(&pending, &op)?;
        stage.cleanup = false;
        self.replay(&op)
    }
    pub fn failed(&self, i: usize, reason: &str) -> Result<Row> {
        if self.pending(i).try_exists()? {
            bail!("pendingTransaction");
        }
        let e = &self.manifest.scan.files[i];
        let row = Row {
            index: i,
            file: e.path.clone(),
            result: None,
            status: Status::Skipped,
            reason: reason.into(),
            before: e.size(),
            after: e.size(),
            processing: None,
            diagnostics: (e.kind == Kind::Video)
                .then(|| VideoDiagnostics::new(self.manifest.options, VideoStage::FileAccess)),
            published: None,
            trashed_original: None,
        };
        self.record(&row)?;
        Ok(row)
    }
    pub fn finish(&self, phase: &str) -> Result<()> {
        save(&self.dir.join("finished.json"), &(phase, now()))
    }
    pub fn finished(&self) -> Result<Option<(String, u64)>> {
        let p = self.dir.join("finished.json");
        if p.try_exists()? {
            Ok(Some(load(&p)?))
        } else {
            Ok(None)
        }
    }
}

fn copy_original(source: &Path, target: &Path, r: &Runner) -> Result<()> {
    let mut reader = File::open(source)?;
    let mut writer = File::create_new(target)?;
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        r.check()?;
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buffer[..n])?;
    }
    writer.sync_all()?;
    native::metadata(source, target)?;
    fs::set_permissions(target, reader.metadata()?.permissions())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Mode, Speed},
        process::{Control, Tools},
    };
    #[test]
    fn mirror_retains_sidecars_and_empty_dirs_and_skips_photo_libraries() -> Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("photos");
        fs::create_dir_all(root.join("trips/empty"))?;
        let tools = Tools::locate(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .as_path(),
        )?;
        let control = Control::default();
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: base.path(),
            progress: &|_| {},
            avif_jobs: Some(1),
        };
        let jpg = root.join("trips/a.jpg");
        r.run(
            tools
                .command("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=size=640x480",
                    "-frames:v",
                    "1",
                    "-q:v",
                    "1",
                ])
                .arg(&jpg),
        )?;
        fs::write(root.join("trips/a.avif"), "existing")?;
        fs::write(root.join("trips/raw.xmp"), "sidecar")?;
        let library = Path::new("trips/Photos.photoslibrary");
        fs::create_dir_all(root.join(library).join("originals"))?;
        fs::copy(&jpg, root.join(library).join("originals/a.jpg"))?;
        let locked = root.join("trips/locked.png");
        fs::write(&locked, b"read-only original")?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o444))?;
        let tag = "com.apple.metadata:_kMDItemUserTags";
        let value = b"<?xml version=\"1.0\"?><plist version=\"1.0\"><array><string>Plume</string></array></plist>";
        let attribute = |file: &Path, tag: &str, bytes: Option<&[u8]>| -> Result<Vec<u8>> {
            let mut xattr = std::process::Command::new("/usr/bin/xattr");
            if let Some(bytes) = bytes {
                xattr.args(["-w", tag, std::str::from_utf8(bytes)?]);
            } else {
                xattr.args(["-p", tag]);
            }
            let out = xattr.arg(file).output()?;
            ensure!(out.status.success(), "xattr");
            Ok(out.stdout)
        };
        attribute(&jpg, tag, Some(value))?;
        let download = "com.apple.quarantine";
        attribute(&jpg, download, Some(b"0082;60000000;Plume Test;"))?;
        let stamp = Stamp::read(&jpg)?;
        let base_data = base.path().join("appdata");
        let store = Store::create(
            &base_data,
            Scan::read(&root, &tools)?,
            Options {
                mode: Mode::Everyday,
                speed: Speed::Compact,
                output: Output::Mirror,
            },
        )?;
        store.directories()?;
        for i in 0..store.manifest.scan.files.len() {
            store.run_file(i, &r)?;
        }
        let out = &store.manifest.output;
        assert!(out.join("trips/empty").is_dir());
        assert_eq!(fs::read(out.join("trips/a.avif"))?, b"existing");
        assert_eq!(fs::read(out.join("trips/raw.xmp"))?, b"sidecar");
        assert!(!out.join(library).exists());
        assert_eq!(
            fs::read(root.join(library).join("originals/a.jpg"))?,
            fs::read(&jpg)?
        );
        assert!(out.join("trips/a (1).avif").is_file());
        assert_eq!(Stamp::read(&jpg)?, stamp);
        let rows = Store::active(&base_data)?.unwrap().rows()?;
        assert_eq!(
            rows.iter()
                .filter(|r| r.status == Status::Compressed)
                .count(),
            1
        );
        let encoded = out.join("trips/a (1).avif");
        assert_eq!(attribute(&jpg, tag, None)?, attribute(&encoded, tag, None)?);
        let origin = |path: &Path| -> Result<String> {
            let record = String::from_utf8(attribute(path, download, None)?)?;
            Ok(record
                .split_once(';')
                .context("missing download origin")?
                .1
                .to_owned())
        };
        assert_eq!(origin(&jpg)?, origin(&encoded)?);
        assert_eq!(
            fs::metadata(&jpg)?.created()?,
            fs::metadata(&encoded)?.created()?
        );
        assert_eq!(
            fs::metadata(&jpg)?.modified()?,
            fs::metadata(&encoded)?.modified()?
        );
        assert_eq!(
            fs::read(out.join("trips/locked.png"))?,
            b"read-only original"
        );
        assert!(rows
            .iter()
            .any(|r| r.status == Status::Skipped && r.reason == "locked"));
        assert!(rows.iter().any(|r| r.file == library
            && r.status == Status::Skipped
            && r.result.is_none()
            && r.reason == "photosLibrary"));
        assert_eq!(rows.len(), 5);
        for row in &rows {
            let expected = row
                .result
                .as_ref()
                .map(|path| out.join(path))
                .unwrap_or_else(|| store.manifest.scan.root.join(&row.file));
            assert_eq!(store.reveal_target(row)?, expected);
            assert!(row.processing.as_ref().is_some_and(|p| p.duration_ms > 0));
        }
        let photo = rows
            .iter()
            .find(|row| row.status == Status::Compressed)
            .unwrap();
        fs::rename(&encoded, out.join("moved.avif"))?;
        fs::write(
            &encoded,
            "a different file now occupies the old output path",
        )?;
        assert_eq!(
            store.reveal_target(photo)?,
            store.manifest.scan.root.join(&photo.file)
        );
        fs::remove_file(&jpg)?;
        assert_eq!(
            store.reveal_target(photo).unwrap_err().to_string(),
            "finderFileMissing"
        );
        assert!(fs::read_dir(store.dir.join("pending"))?.next().is_none());
        Ok(())
    }

    #[test]
    fn recovers_publish_before_and_after_exchange_and_rolls_back_failed_trash() -> Result<()> {
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        for swap in [false, true] {
            for published in [false, true] {
                for trash_fails in [false, true] {
                    let temp = tempfile::tempdir()?;
                    let root = temp.path().join("photos");
                    fs::create_dir(&root)?;
                    let name = PathBuf::from("original.png");
                    let src = root.join(&name);
                    fs::write(&src, b"the original bytes")?;
                    let store = Store::create(
                        &temp.path().join("data"),
                        Scan::read(&root, &tools)?,
                        Options {
                            mode: Mode::Archive,
                            output: Output::InPlace,
                            speed: Speed::Compact,
                        },
                    )?;
                    let dest = if swap {
                        name.clone()
                    } else {
                        name.with_extension("jxl")
                    };
                    let stage = store.stage(0);
                    fs::create_dir_all(stage.join("ready"))?;
                    let ready = stage.join("ready").join(&name);
                    fs::write(&ready, b"new")?;
                    let op = Pending {
                        row: Row {
                            index: 0,
                            file: name.clone(),
                            result: Some(dest.clone()),
                            status: Status::Compressed,
                            reason: "lossless".into(),
                            before: 18,
                            after: 3,
                            processing: None,
                            diagnostics: None,
                            published: None,
                            trashed_original: None,
                        },
                        source: Stamp::read(&src)?,
                        candidate: Stamp::read(&ready)?,
                        swap,
                    };
                    save(&store.pending(0), &op)?;
                    if published {
                        native::publish(&ready, &root.join(&dest), swap)?;
                    }
                    let recovered = Store::active(&temp.path().join("data"))?.unwrap();
                    let trash = temp.path().join("trash");
                    let row = recovered.replay_with(&load(&store.pending(0))?, |path| {
                        if trash_fails {
                            Err(io::ErrorKind::PermissionDenied.into())
                        } else {
                            fs::rename(path, &trash).map(|()| Some(trash.clone()))
                        }
                    })?;
                    if trash_fails {
                        assert_eq!(row.status, Status::Kept);
                        assert_eq!(
                            recovered.reveal_target(&row)?,
                            recovered.manifest.scan.root.join(&name)
                        );
                        assert_eq!(fs::read(&src)?, b"the original bytes");
                        assert!(swap || !root.join(&dest).exists());
                    } else {
                        assert_eq!(row.status, Status::Compressed);
                        assert_eq!(fs::read(root.join(&dest))?, b"new");
                        assert_eq!(row.trashed_original.as_deref(), Some(trash.as_path()));
                        assert_eq!(row.published, Some(Stamp::read(&root.join(&dest))?));
                        assert_eq!(
                            recovered.reveal_target(&row)?,
                            recovered.manifest.output.join(&dest)
                        );
                        assert_eq!(fs::read(&trash)?, b"the original bytes");
                        assert!(swap || !src.exists());
                        fs::rename(root.join(&dest), root.join("moved-output"))?;
                        fs::write(root.join(&dest), "a different file")?;
                        assert_eq!(recovered.reveal_target(&row)?, trash);
                    }
                    assert_eq!(recovered.rows()?.len(), 1);
                    assert!(!stage.exists() && !store.pending(0).exists());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn an_unrelated_new_destination_survives_pending_recovery() -> Result<()> {
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("photos");
        fs::create_dir(&source)?;
        fs::write(source.join("pic.png"), b"original")?;
        let store = Store::create(
            &temp.path().join("data"),
            Scan::read(&source, &tools)?,
            Options {
                mode: Mode::Archive,
                speed: Speed::Compact,
                output: Output::Mirror,
            },
        )?;
        let stage = store.stage(0);
        fs::create_dir_all(stage.join("ready"))?;
        let ready = stage.join("ready/pic.png");
        fs::write(&ready, b"new")?;
        let op = Pending {
            row: Row {
                index: 0,
                file: "pic.png".into(),
                result: Some("pic.jxl".into()),
                status: Status::Compressed,
                reason: "lossless".into(),
                before: 8,
                after: 3,
                processing: None,
                diagnostics: None,
                published: None,
                trashed_original: None,
            },
            source: Stamp::read(&source.join("pic.png"))?,
            candidate: Stamp::read(&ready)?,
            swap: false,
        };
        save(&store.pending(0), &op)?;
        let external = store.manifest.output.join("pic.jxl");
        fs::write(&external, b"created by someone else")?;
        assert_eq!(store.recover()?[0].reason, "nameConflict");
        assert_eq!(fs::read(external)?, b"created by someone else");
        assert_eq!(fs::read(source.join("pic.png"))?, b"original");
        Ok(())
    }
}
