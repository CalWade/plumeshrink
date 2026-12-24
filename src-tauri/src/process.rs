use crate::{model::FileProgress, scan::FLOOR};
use anyhow::{anyhow, bail, Context, Result};
use std::{
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU8, Ordering},
    thread,
    time::{Duration, Instant},
};

pub const RUN: u8 = 0;
pub const PAUSE: u8 = 1;
pub const DISK: u8 = 2;
pub const CANCEL: u8 = 3;
pub const EXIT: u8 = 4;
#[derive(Default)]
pub struct Control(AtomicU8);
impl Control {
    pub fn get(&self) -> u8 {
        self.0.load(Ordering::Acquire)
    }
    pub fn set(&self, value: u8) {
        self.0.store(value, Ordering::Release);
    }
    pub fn disk(&self) {
        self.0.fetch_max(DISK, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub struct Tools {
    bin: PathBuf,
}
impl Tools {
    pub fn locate(resources: &Path) -> Result<Self> {
        #[cfg(test)]
        if let Some(bin) = std::env::var_os("PLUME_TEST_ENGINE_BIN") {
            return Ok(Self { bin: bin.into() });
        }
        let packaged = resources.join("engines/bin");
        if packaged.is_dir() {
            return Ok(Self { bin: packaged });
        }
        if cfg!(debug_assertions) {
            let arch = match std::env::consts::ARCH {
                "aarch64" => "arm64",
                arch => arch,
            };
            let bin = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("engines-{arch}"))
                .join("bundle/bin");
            if bin.is_dir() {
                return Ok(Self { bin });
            }
            for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
                if Path::new(dir).join("ffmpeg").is_file() {
                    return Ok(Self { bin: dir.into() });
                }
            }
        }
        bail!("enginesMissing")
    }
    pub fn command(&self, name: &str) -> Command {
        if name == "exiftool" {
            return self.exiftool(Path::new(""));
        }
        self.engine(name)
    }
    fn engine(&self, name: &str) -> Command {
        let mut cmd = Command::new(self.bin.join(name));
        cmd.env("LC_ALL", "C").stdin(Stdio::null());
        cmd
    }
    pub fn exiftool(&self, config: &Path) -> Command {
        let mut cmd = self.engine("exiftool");
        cmd.arg("-config").arg(config);
        cmd
    }
    pub fn validate(&self) -> Result<()> {
        for name in [
            "ffprobe", "ffmpeg", "avifenc", "avifdec", "cjxl", "djxl", "exiftool",
        ] {
            if !self.bin.join(name).is_file() {
                bail!("enginesMissing: {name}")
            }
        }
        Ok(())
    }
}

pub struct Runner<'a> {
    pub tools: &'a Tools,
    pub control: &'a Control,
    pub volume: &'a Path,
    pub progress: &'a (dyn Fn(FileProgress) + Sync),
    // None lets avifenc use all cores when the image has the queue to itself.
    pub avif_jobs: Option<usize>,
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn capture(mut input: impl Read, cap: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = input.read(&mut chunk)?;
        if n == 0 {
            return Ok(out);
        }
        if out.len() < cap {
            out.extend_from_slice(&chunk[..n.min(cap - out.len())]);
        }
    }
}

impl Runner<'_> {
    pub fn check(&self) -> Result<()> {
        if self.control.get() >= CANCEL {
            bail!("cancelled")
        }
        if self.control.get() == DISK || fs2::available_space(self.volume)? < FLOOR {
            self.control.disk();
            bail!("lowDisk")
        }
        Ok(())
    }

    pub fn run(&self, command: &mut Command) -> Result<Vec<u8>> {
        self.execute(command, None)
    }
    pub fn execute(&self, command: &mut Command, duration: Option<f64>) -> Result<Vec<u8>> {
        self.read_output(command, |stdout| {
            if let Some(seconds) = duration.filter(|n| n.is_finite() && *n > 0.0) {
                for line in BufReader::new(stdout).lines() {
                    if let Some(us) = line?
                        .strip_prefix("out_time_us=")
                        .and_then(|v| v.parse::<i64>().ok())
                    {
                        let fraction = (us as f64 / 1e6 / seconds).clamp(0.0, 1.0);
                        (self.progress)(FileProgress::Encoding {
                            fraction: Some(fraction),
                        });
                    }
                }
                Ok(Vec::new())
            } else {
                capture(stdout, 32 * 1024 * 1024)
            }
        })
    }

    /// Stream large probe results without truncating them or delaying cancellation.
    pub fn read_output<T: Send>(
        &self,
        command: &mut Command,
        read: impl FnOnce(std::process::ChildStdout) -> io::Result<T> + Send,
    ) -> Result<T> {
        Ok(self.collect(command, read)?.0)
    }

    pub fn log(&self, command: &mut Command) -> Result<String> {
        let (_, log) =
            self.collect(command, |mut stdout| io::copy(&mut stdout, &mut io::sink()))?;
        Ok(String::from_utf8_lossy(&log).into_owned())
    }

    fn collect<T: Send>(
        &self,
        command: &mut Command,
        read: impl FnOnce(std::process::ChildStdout) -> io::Result<T> + Send,
    ) -> Result<(T, Vec<u8>)> {
        self.check()?;
        let name = command.get_program().to_string_lossy().into_owned();
        let mut child = ChildGuard(
            command
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .with_context(|| format!("engineUnavailable: {name}"))?,
        );
        let stdout = child.0.stdout.take().unwrap();
        let stderr = child.0.stderr.take().unwrap();
        thread::scope(|scope| -> Result<_> {
            let output = scope.spawn(move || read(stdout));
            let errors = scope.spawn(move || capture(stderr, 256 * 1024));
            let mut checked_at = Instant::now();
            let status = loop {
                if let Some(status) = child.0.try_wait()? {
                    break status;
                }
                if self.control.get() >= DISK || checked_at.elapsed() >= Duration::from_millis(500)
                {
                    if let Err(error) = self.check() {
                        let _ = child.0.kill();
                        let _ = child.0.wait();
                        return Err(error);
                    }
                    checked_at = Instant::now();
                }
                thread::sleep(Duration::from_millis(25));
            };
            let errors = errors.join().map_err(|_| anyhow!("engineRead"))??;
            let output = output.join().map_err(|_| anyhow!("engineRead"))??;
            if !status.success() {
                let detail = String::from_utf8_lossy(&errors);
                if detail.to_ascii_lowercase().contains("no space left") {
                    self.control.disk();
                    bail!("lowDisk");
                }
                bail!(
                    "{}: {}",
                    Path::new(&name)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    detail.trim()
                );
            }
            Ok((output, errors))
        })
    }
}

pub fn is_no_space(error: &anyhow::Error) -> bool {
    error
        .chain()
        .filter_map(|e| e.downcast_ref::<io::Error>())
        .any(|e| e.raw_os_error() == Some(libc::ENOSPC))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancels_an_active_child_and_recognizes_encoder_disk_errors() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let tools = Tools {
            bin: "/usr/bin".into(),
        };
        let control = Control::default();
        let r = Runner {
            tools: &tools,
            control: &control,
            volume: folder.path(),
            progress: &|_| {},
            avif_jobs: Some(1),
        };
        let started = Instant::now();
        thread::scope(|scope| -> Result<()> {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(150));
                control.set(CANCEL);
            });
            let result = r.run(Command::new("/bin/sleep").arg("30"));
            assert_eq!(result.unwrap_err().to_string(), "cancelled");
            Ok(())
        })?;
        assert!(started.elapsed() < Duration::from_secs(5));
        control.set(RUN);
        let error = r.run(
            Command::new("/bin/sh").args(["-c", "echo 'No space left on device' >&2; exit 1"]),
        );
        assert_eq!(error.unwrap_err().to_string(), "lowDisk");
        assert_eq!(control.get(), DISK);
        assert!(is_no_space(
            &io::Error::from_raw_os_error(libc::ENOSPC).into()
        ));
        Ok(())
    }
}
