use crate::{
    inspection::{ReportMedia, Review, Sessions},
    model::{FileProgress, Options, Output, Row, Status},
    native,
    process::{is_no_space, Control, Runner, Tools, CANCEL, DISK, EXIT, PAUSE, RUN},
    scan::{Kind, Preview, Scan, FLOOR},
    store::{now, Store},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use fs2::FileExt;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs::{self, File},
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub id: String,
    #[serde(flatten)]
    pub preview: Preview,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRow {
    #[serde(flatten)]
    row: Row,
    media_kind: &'static str,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub phase: String,
    pub message: Option<String>,
    pub root: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub options: Option<Options>,
    pub total: usize,
    pub completed: usize,
    pub compressed: usize,
    pub kept: usize,
    pub skipped: usize,
    pub bytes: u64,
    pub processed: u64,
    pub saved: u64,
    pub fraction: f64,
    pub current: Vec<CurrentFile>,
    pub elapsed_ms: u64,
    pub free: Option<u64>,
}
#[derive(Serialize)]
pub struct CurrentFile {
    path: PathBuf,
    #[serde(flatten)]
    progress: FileProgress,
}

struct Job {
    store: Arc<Store>,
    phase: String,
    error: Option<String>,
    rows: Vec<Row>,
    active: BTreeMap<usize, FileProgress>,
    bytes: u64,
    processed: u64,
    saved: u64,
    counts: [usize; 3],
    ended: Option<u64>,
}
impl Job {
    fn new(store: Arc<Store>) -> Result<Self> {
        let finished = store.finished()?;
        let bytes = store.manifest.scan.files.iter().map(|e| e.size()).sum();
        let rows = store.rows()?;
        let mut j = Self {
            store,
            phase: finished
                .as_ref()
                .map(|f| f.0.clone())
                .unwrap_or_else(|| "interrupted".into()),
            error: None,
            rows: vec![],
            active: BTreeMap::new(),
            bytes,
            processed: 0,
            saved: 0,
            counts: [0; 3],
            ended: finished.map(|v| v.1),
        };
        for row in rows {
            j.add(row);
        }
        Ok(j)
    }
    fn add(&mut self, row: Row) {
        self.active.remove(&row.index);
        self.processed += row.before;
        self.saved += row.before.saturating_sub(row.after);
        self.counts[match row.status {
            Status::Compressed => 0,
            Status::Kept => 1,
            Status::Skipped => 2,
        }] += 1;
        self.rows.push(row);
    }
    fn snapshot(&self) -> Snapshot {
        let m = &self.store.manifest;
        let weighted = self
            .active
            .iter()
            .map(|(&index, progress)| {
                let entry = &m.scan.files[index];
                // Leave room in the overall bar for validation and publication.
                let weight = match progress {
                    FileProgress::Encoding {
                        fraction: Some(fraction),
                    } => fraction * 0.96,
                    FileProgress::Checking if entry.kind == Kind::Video => 0.96,
                    FileProgress::Checking => 0.82,
                    _ => 0.0,
                };
                entry.size() as f64 * weight
            })
            .sum::<f64>();
        Snapshot {
            free: if self.phase == "lowDisk" {
                fs2::available_space(&m.output).ok()
            } else {
                None
            },
            phase: self.phase.clone(),
            message: self.error.clone(),
            root: Some(m.scan.root.clone()),
            output: Some(m.output.clone()),
            options: Some(m.options),
            total: m.scan.files.len(),
            completed: self.rows.len(),
            compressed: self.counts[0],
            kept: self.counts[1],
            skipped: self.counts[2],
            bytes: self.bytes,
            processed: self.processed,
            saved: self.saved,
            fraction: if self.phase == "finished" {
                1.0
            } else if self.bytes > 0 {
                ((self.processed as f64 + weighted) / self.bytes as f64).min(1.)
            } else {
                0.
            },
            current: self
                .active
                .iter()
                .map(|(&i, &progress)| CurrentFile {
                    path: m.scan.files[i].path.clone(),
                    progress,
                })
                .collect(),
            elapsed_ms: self.ended.unwrap_or_else(now).saturating_sub(m.started),
        }
    }
}
struct State {
    scan_id: String,
    scan: Option<Scan>,
    job: Option<Job>,
}

#[derive(Clone, Copy)]
struct ImageTask {
    index: usize,
    large: bool,
    avif_jobs: Option<usize>,
}

struct ImageQueue {
    regular: VecDeque<usize>,
    large: VecDeque<usize>,
    cpus: usize,
    workers: usize,
    large_limit: usize,
    active: usize,
    active_large: usize,
    active_threads: usize,
}

impl ImageQueue {
    fn new(cpus: usize, memory: u64) -> Self {
        let gib = (memory >> 30) as usize;
        let workers = cpus.min(10).min((gib / 2).max(1));
        Self {
            regular: VecDeque::new(),
            large: VecDeque::new(),
            cpus,
            workers,
            // Large images need separate headroom for decode, encode and validation.
            large_limit: workers.min((gib / 8).clamp(1, 4)),
            active: 0,
            active_large: 0,
            active_threads: 0,
        }
    }

    fn next(&mut self) -> Option<ImageTask> {
        let free = self.cpus - self.active_threads;
        let ready_large = self.large.len().min(self.large_limit - self.active_large);
        let slots = (self.workers - self.active)
            .min(free)
            .min(self.regular.len() + ready_large);
        if slots == 0 {
            return None;
        }
        let solo = self.active == 0 && self.regular.len() + self.large.len() == 1;
        // Start slow images early. While their slots are full, keep refilling
        // the other workers with regular files.
        let large = ready_large > 0;
        let index = if large {
            self.large.pop_front()?
        } else {
            self.regular.pop_front()?
        };
        let jobs = free
            .div_ceil(slots)
            .max(if large { 2 } else { 1 })
            .min(free);
        Some(ImageTask {
            index,
            large,
            avif_jobs: (!solo).then_some(jobs),
        })
    }

    fn started(&mut self, task: ImageTask) {
        self.active += 1;
        self.active_large += usize::from(task.large);
        self.active_threads += task.avif_jobs.unwrap_or(self.cpus);
    }

    fn completed(&mut self, task: ImageTask) {
        self.active -= 1;
        self.active_large -= usize::from(task.large);
        self.active_threads -= task.avif_jobs.unwrap_or(self.cpus);
    }
}

pub struct Manager {
    data: PathBuf,
    tools: Tools,
    state: Mutex<State>,
    control: Control,
    phase_changed: Box<dyn Fn() + Send + Sync>,
    _lock: File,
}
impl Manager {
    pub fn open(
        data: PathBuf,
        tools: Tools,
        phase_changed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Arc<Self>> {
        fs::create_dir_all(&data)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(data.join("queue.lock"))?;
        lock.try_lock_exclusive().context("alreadyRunning")?;
        let job = Store::active(&data)?
            .map(Arc::new)
            .map(Job::new)
            .transpose()?;
        Ok(Arc::new(Self {
            data,
            tools,
            state: Mutex::new(State {
                scan_id: String::new(),
                scan: None,
                job,
            }),
            control: Control::default(),
            phase_changed: Box::new(phase_changed),
            _lock: lock,
        }))
    }
    pub fn scan(&self, path: PathBuf, in_place: bool, id: String) -> Result<ScanResult> {
        {
            let mut s = self.state.lock().unwrap();
            s.scan_id = id.clone();
            s.scan = None;
        }
        let scan = Scan::read(&path, &self.tools)?;
        let preview = scan.preview(in_place)?;
        let mut s = self.state.lock().unwrap();
        ensure!(s.scan_id == id, "scanChanged");
        s.scan = Some(scan);
        Ok(ScanResult { id, preview })
    }
    pub fn snapshot(&self) -> Snapshot {
        self.state
            .lock()
            .unwrap()
            .job
            .as_ref()
            .map(Job::snapshot)
            .unwrap_or_else(|| Snapshot {
                phase: "idle".into(),
                ..Default::default()
            })
    }
    pub fn start(self: &Arc<Self>, id: &str, options: Options, accept_space: bool) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        ensure!(
            s.job
                .as_ref()
                .is_none_or(|j| matches!(j.phase.as_str(), "finished" | "cancelled")),
            "jobActive"
        );
        ensure!(s.scan_id == id, "scanChanged");
        let scan = s.scan.as_ref().context("selectFolder")?;
        let preview = scan.preview(options.output == Output::InPlace)?;
        ensure!(preview.files > 0, "emptyFolder");
        if !accept_space && options.output == Output::Mirror && preview.free < preview.recommended {
            bail!("spaceWarning");
        }
        self.tools.validate()?;
        let store = Arc::new(Store::create(&self.data, scan.clone(), options)?);
        let mut job = Job::new(store)?;
        job.phase = "running".into();
        self.control.set(RUN);
        s.job = Some(job);
        drop(s);
        self.launch();
        Ok(())
    }
    fn launch(self: &Arc<Self>) {
        let manager = Arc::clone(self);
        thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| manager.drive()));
            if !matches!(result, Ok(Ok(()))) {
                let mut s = manager.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(j) = s.job.as_mut() {
                    let error = result.ok().and_then(|r| r.err());
                    j.phase = if error.as_ref().is_some_and(is_no_space) {
                        "lowDisk"
                    } else {
                        "interrupted"
                    }
                    .into();
                    j.error = error.map(|e| e.to_string());
                    j.active.clear();
                }
            }
            (manager.phase_changed)();
        });
    }
    pub fn stop_for_exit(&self) -> bool {
        let mut s = self.state.lock().unwrap();
        if let Some(j) = s.job.as_mut() {
            if matches!(
                j.phase.as_str(),
                "running" | "pausing" | "cancelling" | "stopping"
            ) {
                j.phase = "stopping".into();
                self.control.set(EXIT);
                return true;
            }
        }
        false
    }
    pub fn action(self: &Arc<Self>, action: &str) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        let j = s.job.as_mut().context("noJob")?;
        let stopped = matches!(j.phase.as_str(), "paused" | "lowDisk" | "interrupted");
        match action {
            "pause" if j.phase == "running" => {
                self.control.set(PAUSE);
                j.phase = "pausing".into();
            }
            "resume" if stopped => {
                j.store.check_roots()?;
                ensure!(
                    fs2::available_space(&j.store.manifest.output)? >= FLOOR,
                    "lowDisk"
                );
                self.tools.validate()?;
                self.control.set(RUN);
                j.phase = "running".into();
                j.error = None;
                drop(s);
                self.launch();
            }
            "cancel" if stopped || matches!(j.phase.as_str(), "running" | "pausing") => {
                self.control.set(CANCEL);
                j.phase = "cancelling".into();
                if stopped {
                    drop(s);
                    self.launch();
                }
            }
            _ => bail!("invalidAction"),
        }
        Ok(())
    }
    fn drive(&self) -> Result<()> {
        let _awake = native::Awake::new();
        let (store, mut done) = {
            let s = self.state.lock().unwrap();
            let j = s.job.as_ref().context("noJob")?;
            (
                j.store.clone(),
                j.rows.iter().map(|r| r.index).collect::<HashSet<_>>(),
            )
        };
        store.directories()?;
        for row in store.recover()? {
            if done.insert(row.index) {
                self.state
                    .lock()
                    .unwrap()
                    .job
                    .as_mut()
                    .context("noJob")?
                    .add(row);
            }
        }
        let files = &store.manifest.scan.files;
        let cpus = thread::available_parallelism().map_or(1, |n| n.get());
        let mut images = ImageQueue::new(cpus, native::physical_memory());
        let mut videos = Vec::new();
        for (index, entry) in files.iter().enumerate().filter(|(i, _)| !done.contains(i)) {
            if entry.kind == Kind::Video {
                videos.push(index);
            } else if entry.needs_large_image_slot() {
                images.large.push_back(index);
            } else {
                images.regular.push_back(index);
            }
        }
        self.work_images(&store, images)?;
        for index in videos {
            if !self.can_dispatch(&store)? {
                break;
            }
            self.work(&store, index, None)?;
        }
        let mut s = self.state.lock().unwrap();
        let j = s.job.as_mut().context("noJob")?;
        j.active.clear();
        j.phase = match self.control.get() {
            CANCEL => "cancelled",
            EXIT => "interrupted",
            DISK => "lowDisk",
            _ if j.rows.len() == files.len() => "finished",
            _ => "paused",
        }
        .into();
        if matches!(j.phase.as_str(), "cancelled" | "finished") {
            store.finish(&j.phase)?;
            j.ended = Some(now());
        }
        Ok(())
    }
    fn can_dispatch(&self, store: &Store) -> Result<bool> {
        if self.control.get() != RUN {
            return Ok(false);
        }
        if fs2::available_space(&store.manifest.output)? < FLOOR {
            self.control.disk();
        }
        Ok(self.control.get() == RUN)
    }

    fn work_images(&self, store: &Store, mut images: ImageQueue) -> Result<()> {
        thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            loop {
                while let Some(task) = images.next() {
                    if !self.can_dispatch(store)? {
                        break;
                    }
                    images.started(task);
                    let send = send.clone();
                    scope.spawn(move || {
                        let result = catch_unwind(AssertUnwindSafe(|| {
                            self.work(store, task.index, task.avif_jobs)
                        }))
                        .unwrap_or_else(|_| Err(anyhow!("workerStopped")));
                        let _ = send.send((task, result));
                    });
                }
                if images.active == 0 {
                    return Ok(());
                }
                let (task, result) = receive.recv()?;
                images.completed(task);
                result?;
            }
        })
    }

    fn work(&self, store: &Store, index: usize, avif_jobs: Option<usize>) -> Result<()> {
        self.state
            .lock()
            .unwrap()
            .job
            .as_mut()
            .unwrap()
            .active
            .insert(index, FileProgress::Preparing);
        let progress = |mut next| {
            let mut s = self.state.lock().unwrap();
            if let Some(value) = s.job.as_mut().and_then(|j| j.active.get_mut(&index)) {
                if let (
                    FileProgress::Encoding {
                        fraction: Some(previous),
                    },
                    FileProgress::Encoding {
                        fraction: Some(fraction),
                    },
                ) = (*value, &mut next)
                {
                    *fraction = fraction.max(previous);
                }
                *value = next;
            }
        };
        let r = Runner {
            tools: &self.tools,
            control: &self.control,
            volume: &store.manifest.output,
            progress: &progress,
            avif_jobs,
        };
        let row = match store.run_file(index, &r) {
            Ok(row) => Some(row),
            Err(e) if is_no_space(&e) => {
                self.control.disk();
                None
            }
            Err(_) if self.control.get() >= DISK => None,
            Err(e) => {
                let reason = match e.to_string().as_str() {
                    "fileChanged" => "fileChanged",
                    _ => "fileAccess",
                };
                Some(store.failed(index, reason)?)
            }
        };
        let mut s = self.state.lock().unwrap();
        let j = s.job.as_mut().context("noJob")?;
        j.active.remove(&index);
        if let Some(row) = row {
            j.add(row);
        }
        Ok(())
    }
    pub fn rows(&self) -> Vec<ReportRow> {
        let state = self.state.lock().unwrap();
        let Some(job) = &state.job else { return vec![] };
        let mut rows: Vec<_> = job
            .rows
            .iter()
            .map(|row| {
                let kind = job
                    .store
                    .manifest
                    .scan
                    .files
                    .get(row.index)
                    .map(|entry| entry.kind);
                let media_kind = match kind {
                    Some(Kind::Video) => "video",
                    Some(k) if k.image() || k == Kind::Photoshop => "image",
                    _ => "other",
                };
                ReportRow {
                    row: row.clone(),
                    media_kind,
                }
            })
            .collect();
        rows.sort_by_key(|r| r.row.index);
        rows
    }
    fn report_entry(&self, index: usize) -> Result<(Arc<Store>, Row)> {
        let state = self.state.lock().unwrap();
        let job = state.job.as_ref().context("reviewUnavailable")?;
        ensure!(
            matches!(job.phase.as_str(), "finished" | "cancelled"),
            "reviewUnavailable"
        );
        let row = job
            .rows
            .iter()
            .find(|row| row.index == index)
            .context("reviewUnavailable")?;
        Ok((job.store.clone(), row.clone()))
    }
    pub fn inspect(&self, sessions: &Sessions, index: usize, compatible: bool) -> Result<Review> {
        let (store, row) = self.report_entry(index)?;
        sessions.prepare(
            &self.tools,
            ReportMedia::verified(&store, &row)?,
            compatible,
        )
    }
    fn finder_command(&self, index: Option<usize>) -> Result<std::process::Command> {
        let target = if let Some(index) = index {
            let (store, row) = self.report_entry(index)?;
            store.reveal_target(&row)?
        } else {
            self.snapshot().output.context("noJob")?
        };
        let mut command = std::process::Command::new("/usr/bin/open");
        command.arg("-R").arg(target);
        Ok(command)
    }
    pub fn reveal(&self, index: Option<usize>) -> Result<()> {
        ensure!(self.finder_command(index)?.status()?.success(), "finder");
        Ok(())
    }
    pub fn export(
        &self,
        path: &Path,
        headers: Vec<String>,
        labels: BTreeMap<String, String>,
    ) -> Result<()> {
        ensure!(matches!(headers.len(), 6 | 7), "export");
        let include_diagnostics = headers.len() == 7;
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("export")?)?;
        use std::io::Write;
        temp.write_all(&[0xef, 0xbb, 0xbf])?;
        {
            let mut writer = csv::Writer::from_writer(&mut temp);
            writer.write_record(headers)?;
            for ReportRow { row: r, .. } in self.rows() {
                let status = serde_json::to_value(r.status)?;
                let label = |key: &str| labels.get(key).cloned().unwrap_or_else(|| key.to_owned());
                let mut fields = vec![
                    csv_text(&r.file.to_string_lossy()),
                    label(status.as_str().unwrap_or_default()),
                    r.before.to_string(),
                    r.after.to_string(),
                    label(&r.reason),
                    r.result
                        .as_ref()
                        .map(|p| csv_text(&p.to_string_lossy()))
                        .unwrap_or_default(),
                ];
                if include_diagnostics {
                    fields.push(
                        r.diagnostics
                            .as_ref()
                            .map(serde_json::to_string)
                            .transpose()?
                            .unwrap_or_default(),
                    );
                }
                writer.write_record(fields)?;
            }
            writer.flush()?;
        }
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }
}
fn csv_text(s: &str) -> String {
    if s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\t', '\r', '\n']) {
        format!("'{s}")
    } else {
        s.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Mode, Speed};
    use std::time::{Duration, Instant};

    fn wait_for(m: &Manager, phases: &[&str]) -> Result<Snapshot> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let view = m.snapshot();
            if phases.contains(&view.phase.as_str()) {
                return Ok(view);
            }
            ensure!(
                Instant::now() < until,
                "queue stuck in {} ({:?})",
                view.phase,
                view.message
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn reopen(manager: Arc<Manager>, data: PathBuf, tools: Tools) -> Result<Arc<Manager>> {
        drop(manager);
        let deadline = Instant::now() + Duration::from_secs(5);
        // The worker can still hold the lock while it sends its final update.
        loop {
            match Manager::open(data.clone(), tools.clone(), || {}) {
                Err(error)
                    if Instant::now() < deadline
                        && error
                            .downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                result => return result,
            }
        }
    }

    #[test]
    fn refills_regular_slots_while_large_images_are_running() -> Result<()> {
        let mut queue = ImageQueue::new(8, 16 << 30);
        queue.large.extend(0..3);
        queue.regular.extend(3..10);
        let mut active = Vec::new();
        while let Some(task) = queue.next() {
            queue.started(task);
            active.push(task);
        }
        assert_eq!(queue.active_large, 2);
        assert_eq!(queue.active_threads, 8);
        assert_eq!(active.len(), 6);

        queue.completed(active.pop().context("regular image")?);
        let next = queue.next().context("refill")?;
        assert_eq!(next.index, 7);
        assert_eq!(next.avif_jobs, Some(1));
        queue.started(next);
        assert!(queue.next().is_none());

        queue.completed(active[0]);
        let next = queue.next().context("large image")?;
        assert_eq!(next.index, 2);
        assert_eq!(next.avif_jobs, Some(2));
        Ok(())
    }

    #[test]
    fn single_image_can_use_all_encoder_threads() -> Result<()> {
        let mut queue = ImageQueue::new(8, 16 << 30);
        queue.large.push_back(0);
        let task = queue.next().context("single image")?;
        assert_eq!(task.avif_jobs, None);
        queue.started(task);
        assert_eq!(queue.active_threads, 8);
        queue.completed(task);
        assert_eq!(queue.active_threads, 0);
        Ok(())
    }

    #[test]
    fn disk_cutoff_and_exit_resume_only_unfinished_files() -> Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("input");
        fs::create_dir(&root)?;
        for n in 0..90 {
            fs::write(root.join(format!("note-{n}.txt")), b"original")?;
        }
        let data = base.path().join("queue");
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let manager = Manager::open(data.clone(), tools.clone(), || {})?;
        let scan = manager.scan(root.clone(), false, "disk".into())?;
        manager.start(
            &scan.id,
            Options {
                mode: Mode::Everyday,
                output: Output::Mirror,
                speed: Speed::Compact,
            },
            true,
        )?;
        manager.control.disk();
        let paused = wait_for(&manager, &["lowDisk"])?;
        assert!(paused.completed < paused.total && paused.free.is_some());
        manager.action("resume")?;
        assert!(manager.stop_for_exit());
        wait_for(&manager, &["interrupted"])?;
        let restored = reopen(manager, data, tools)?;
        assert_eq!(restored.snapshot().phase, "interrupted");
        restored.action("resume")?;
        let done = wait_for(&restored, &["finished"])?;
        assert_eq!(done.completed, 90);
        let out = done.output.unwrap();
        assert_eq!(fs::read_dir(out)?.count(), 90);
        assert_eq!(fs::read_dir(root)?.count(), 90);
        Ok(())
    }

    #[test]
    fn finder_selects_the_reported_file_in_both_output_modes() -> Result<()> {
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        for output in [Output::Mirror, Output::InPlace] {
            let base = tempfile::tempdir()?;
            let root = base.path().join("input");
            let relative = Path::new("有空格 的目录/note.xmp");
            fs::create_dir_all(root.join(relative.parent().unwrap()))?;
            fs::write(root.join(relative), b"sidecar")?;
            let manager = Manager::open(base.path().join("state"), tools.clone(), || {})?;
            let scan = manager.scan(root, output == Output::InPlace, "finder".into())?;
            manager.start(
                &scan.id,
                Options {
                    mode: Mode::Archive,
                    output,
                    speed: Speed::Compact,
                },
                true,
            )?;
            let done = wait_for(&manager, &["finished"])?;
            let output_root = done.output.unwrap();
            let original = done.root.unwrap().join(relative);
            let target = output_root.join(relative);
            let check = |index, path: &Path| -> Result<()> {
                let command = manager.finder_command(index)?;
                assert_eq!(command.get_program(), "/usr/bin/open");
                assert_eq!(
                    command.get_args().collect::<Vec<_>>(),
                    [std::ffi::OsStr::new("-R"), path.as_os_str()]
                );
                assert!(path.exists());
                Ok(())
            };
            check(None, &output_root)?;
            check(Some(0), &target)?;
            assert_eq!(manager.rows()[0].media_kind, "other");
            if output == Output::Mirror {
                fs::remove_file(target)?;
                check(Some(0), &original)?;
            }
            assert!(manager.finder_command(Some(1)).is_err());
            fs::remove_file(original)?;
            assert!(manager.finder_command(Some(0)).is_err());
        }
        Ok(())
    }

    #[test]
    fn pause_resume_export_and_reopen_completed_queue() -> Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("input");
        fs::create_dir(&root)?;
        for n in 0..30 {
            fs::write(root.join(format!("record-{n}.txt")), b"original")?;
        }
        fs::write(root.join("=SUM(1,2).txt"), b"sample")?;
        let data = base.path().join("data");
        let tools = Tools::locate(&Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"))?;
        let manager = Manager::open(data.clone(), tools.clone(), || {})?;
        let scan = manager.scan(root, false, "fixture".into())?;
        manager.start(
            &scan.id,
            Options {
                mode: Mode::Everyday,
                output: Output::Mirror,
                speed: Speed::Compact,
            },
            true,
        )?;
        manager.action("pause")?;
        wait_for(&manager, &["paused"])?;
        manager.action("resume")?;
        let view = wait_for(&manager, &["finished"])?;
        assert_eq!((view.completed, view.skipped, view.saved), (31, 31, 0));
        let csv = base.path().join("report.csv");
        manager.export(&csv, vec!["a".into(); 6], BTreeMap::new())?;
        assert!(fs::read_to_string(csv)?.contains("'=SUM"));
        let detailed = base.path().join("report-with-diagnostics.csv");
        manager.export(&detailed, vec!["col".into(); 7], BTreeMap::new())?;
        let bytes = fs::read(detailed)?;
        let mut csv = csv::Reader::from_reader(&bytes[3..]);
        assert_eq!(csv.headers()?.len(), 7);
        assert!(csv.records().all(|row| row.is_ok_and(|row| row.len() == 7)));

        let restored = reopen(manager, data, tools)?;
        assert_eq!(restored.snapshot().phase, "finished");
        assert_eq!(restored.rows().len(), 31);
        Ok(())
    }
}
