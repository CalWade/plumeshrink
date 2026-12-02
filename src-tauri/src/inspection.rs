use crate::{
    model::{Output, Row, Status},
    native,
    process::{Control, Runner, Tools},
    quality,
    scan::{ext, kind, Kind, Stamp},
    store::{safe_dir, Store},
};
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::http::{header, Request, Response, StatusCode};
use tempfile::TempDir;
use uuid::Uuid;

pub const EDGE: usize = 2048;
const VIDEO_CHUNK: u64 = 2 * 1024 * 1024;
const VIDEO_PREVIEW_SECONDS: &str = "12";

pub struct ReportMedia {
    original: PathBuf,
    output: PathBuf,
    original_stamp: Stamp,
    output_stamp: Stamp,
    kind: Kind,
    reversible_jpeg: bool,
}

impl ReportMedia {
    pub fn verified(store: &Store, row: &Row) -> Result<Self> {
        let manifest = &store.manifest;
        let entry = manifest
            .scan
            .files
            .get(row.index)
            .context("reviewUnavailable")?;
        ensure!(
            row.status == Status::Compressed && (entry.kind.image() || entry.kind == Kind::Video),
            "reviewUnavailable"
        );
        store.check_roots().context("reviewUnavailable")?;
        let original = if manifest.options.output == Output::Mirror {
            safe_dir(
                &manifest.scan.root,
                entry.path.parent().context("reviewOriginal")?,
                false,
            )
            .context("reviewOriginal")?;
            manifest.scan.root.join(&entry.path)
        } else {
            row.trashed_original.clone().context("reviewOriginal")?
        };
        let original_stamp = entry.stamp.context("reviewOriginal")?;
        ensure!(
            Stamp::read(&original).ok() == Some(original_stamp),
            "reviewOriginal"
        );
        let relative = row.result.as_ref().context("reviewOutput")?;
        safe_dir(
            &manifest.output,
            relative.parent().context("reviewOutput")?,
            false,
        )
        .context("reviewOutput")?;
        let output = manifest.output.join(relative);
        let output_stamp = Stamp::read(&output).context("reviewOutput")?;
        ensure!(
            output_stamp.bytes == row.after
                && row.published.is_none_or(|stamp| stamp == output_stamp),
            "reviewOutput"
        );
        Ok(Self {
            original,
            output,
            original_stamp,
            output_stamp,
            kind: entry.kind,
            reversible_jpeg: entry.kind == Kind::Jpeg
                && matches!(row.reason.as_str(), "lossless" | "credentialsJpeg"),
        })
    }
}

pub fn render_image(
    runner: &Runner,
    path: &Path,
    dest: &Path,
    reversible_jpeg: bool,
) -> Result<()> {
    let decoded;
    let input = match kind(path)? {
        Kind::Avif => {
            decoded = dest.with_extension("decoded.png");
            runner.run(
                runner
                    .tools
                    .command("avifdec")
                    .args(["--index", "0", "--depth", "8"])
                    .arg(path)
                    .arg(&decoded),
            )?;
            &decoded
        }
        Kind::Jxl => {
            decoded = dest.with_extension(if reversible_jpeg {
                "decoded.jpg"
            } else {
                "decoded.png"
            });
            runner.run(
                runner
                    .tools
                    .command("djxl")
                    .arg(path)
                    .arg(&decoded)
                    .arg("--num_threads=2"),
            )?;
            &decoded
        }
        _ => path,
    };
    native::preview(input, dest, EDGE)?;
    if input != path {
        fs::remove_file(input)?;
    }
    Ok(())
}

fn video_mime(path: &Path) -> Option<&'static str> {
    match ext(path).as_str() {
        "mp4" | "m4v" => Some("video/mp4"),
        "mov" => Some("video/quicktime"),
        "webm" => Some("video/webm"),
        _ => None,
    }
}

fn video_preview(runner: &Runner, path: &Path, dest: &Path) -> Result<()> {
    runner.run(runner.tools.command("ffmpeg").args(["-nostdin", "-v", "error", "-i"]).arg(path).args([
        "-t", VIDEO_PREVIEW_SECONDS, "-map", "0:V:0", "-an",
        "-vf", "scale=w='min(1280,iw)':h='min(960,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2",
        "-c:v", "h264_videotoolbox", "-allow_sw", "1", "-b:v", "10M",
        "-pix_fmt", "yuv420p", "-movflags", "+faststart",
    ]).arg(dest))?;
    Ok(())
}

struct Stream {
    file: File,
    stamp: Stamp,
    mime: &'static str,
}

impl Stream {
    fn open(path: &Path, stamp: Stamp, mime: &'static str) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file() && Stamp::from(&metadata) == stamp,
            "reviewUnavailable"
        );
        Ok(Self { file, stamp, mime })
    }
}

enum Media {
    Images([PathBuf; 2]),
    Video([Stream; 2]),
}

struct Session {
    media: Media,
    _temp: TempDir,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    id: String,
    video: bool,
    compatible: bool,
    animated: bool,
}

#[derive(Default)]
pub struct Sessions(Mutex<HashMap<String, Arc<Session>>>);

impl Sessions {
    pub fn prepare(&self, tools: &Tools, pair: ReportMedia, compatible: bool) -> Result<Review> {
        let temp = tempfile::Builder::new().prefix("plume-review-").tempdir()?;
        let runner = Runner {
            tools,
            volume: temp.path(),
            control: &Control::default(),
            progress: &|_| {},
            avif_jobs: Some(1),
        };
        let video = pair.kind == Kind::Video;
        let animated = !video && native::image(&pair.original).is_some_and(|info| info.frames > 1);
        let compatible = video
            && (compatible
                || video_mime(&pair.original).is_none()
                || video_mime(&pair.output).is_none());
        let media = if video && !compatible {
            Media::Video([
                Stream::open(
                    &pair.original,
                    pair.original_stamp,
                    video_mime(&pair.original).unwrap(),
                )?,
                Stream::open(
                    &pair.output,
                    pair.output_stamp,
                    video_mime(&pair.output).unwrap(),
                )?,
            ])
        } else if video {
            let reference = temp.path().join("original.mp4");
            let result = temp.path().join("result.mp4");
            video_preview(&runner, &pair.original, &reference).context("reviewVideo")?;
            video_preview(&runner, &pair.output, &result).context("reviewVideo")?;
            Media::Video([
                Stream::open(&reference, Stamp::read(&reference)?, "video/mp4")?,
                Stream::open(&result, Stamp::read(&result)?, "video/mp4")?,
            ])
        } else {
            let reference = temp.path().join("original.png");
            let result = temp.path().join("result.png");
            render_image(&runner, &pair.original, &reference, false).context("reviewImage")?;
            render_image(&runner, &pair.output, &result, pair.reversible_jpeg)
                .context("reviewImage")?;
            Media::Images([reference, result])
        };
        ensure!(
            Stamp::read(&pair.original).ok() == Some(pair.original_stamp),
            "reviewOriginal"
        );
        ensure!(
            Stamp::read(&pair.output).ok() == Some(pair.output_stamp),
            "reviewOutput"
        );
        let id = Uuid::new_v4().to_string();
        self.0
            .lock()
            .unwrap()
            .insert(id.clone(), Arc::new(Session { media, _temp: temp }));
        Ok(Review {
            id,
            video,
            compatible,
            animated,
        })
    }

    fn get(&self, id: &str) -> Result<Arc<Session>> {
        self.0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .context("reviewUnavailable")
    }

    pub fn image(&self, id: &str, side: usize) -> Result<Vec<u8>> {
        let session = self.get(id)?;
        let Media::Images(images) = &session.media else {
            bail!("reviewImage");
        };
        Ok(fs::read(images.get(side).context("reviewImage")?)?)
    }

    pub fn score(&self, id: &str) -> Result<f64> {
        let session = self.get(id)?;
        let Media::Images([original, result]) = &session.media else {
            bail!("reviewImage");
        };
        quality::image_score(original, result)
    }

    pub fn close(&self, id: &str) {
        self.0.lock().unwrap().remove(id);
    }

    pub fn video(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let response = || -> Result<Response<Vec<u8>>> {
            let (id, side) = request
                .uri()
                .path()
                .trim_start_matches('/')
                .split_once('/')
                .context("reviewVideo")?;
            let session = self.get(id)?;
            let Media::Video(streams) = &session.media else {
                bail!("reviewVideo");
            };
            let index = match side {
                "0" => 0,
                "1" => 1,
                _ => bail!("reviewVideo"),
            };
            serve_video(&streams[index], request)
        };
        response().unwrap_or_else(|_| {
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(vec![])
                .unwrap()
        })
    }
}

fn byte_range(value: &str, length: u64) -> Option<(u64, u64)> {
    let (first, last) = value.strip_prefix("bytes=")?.split_once('-')?;
    if first.is_empty() {
        let size: u64 = last.parse().ok()?;
        return (size > 0 && length > 0).then(|| (length.saturating_sub(size), length - 1));
    }
    let start: u64 = first.parse().ok()?;
    let last = if last.is_empty() {
        length.checked_sub(1)?
    } else {
        last.parse().ok()?
    };
    (start <= last && start < length).then(|| (start, last.min(length - 1)))
}

fn serve_video(stream: &Stream, request: &Request<Vec<u8>>) -> Result<Response<Vec<u8>>> {
    ensure!(
        Stamp::from(&stream.file.metadata()?) == stream.stamp,
        "reviewVideo"
    );
    let length = stream.stamp.bytes;
    ensure!(length > 0, "reviewVideo");
    let response = Response::builder()
        .header(header::CONTENT_TYPE, stream.mime)
        .header(header::ACCEPT_RANGES, "bytes");
    if request.method() == tauri::http::Method::HEAD {
        return Ok(response
            .header(header::CONTENT_LENGTH, length)
            .body(vec![])?);
    }
    ensure!(request.method() == tauri::http::Method::GET, "reviewVideo");
    let asked = request.headers().get(header::RANGE);
    let (start, end) = if let Some(range) = asked {
        let Some(span) = range
            .to_str()
            .ok()
            .and_then(|value| byte_range(value, length))
        else {
            return Ok(response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{length}"))
                .body(vec![])?);
        };
        span
    } else {
        (0, length - 1)
    };
    let end = end.min(start.saturating_add(VIDEO_CHUNK - 1));
    let mut body = vec![0; (end - start + 1) as usize];
    stream.file.read_exact_at(&mut body, start)?;
    let response = response.header(header::CONTENT_LENGTH, body.len());
    let response = if asked.is_some() || body.len() as u64 != length {
        response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{length}"),
        )
    } else {
        response
    };
    Ok(response.body(body)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_bounded_video_ranges_until_the_review_closes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("media.mp4");
        let mut bytes = vec![0; VIDEO_CHUNK as usize + 128];
        bytes[23..26].copy_from_slice(b"mp4");
        fs::write(&path, &bytes)?;
        let stamp = Stamp::read(&path)?;
        let sessions = Sessions::default();
        let token = Uuid::new_v4();
        let uri = format!("plume-review://localhost/{token}/1");
        sessions.0.lock().unwrap().insert(
            token.to_string(),
            Arc::new(Session {
                media: Media::Video([
                    Stream::open(&path, stamp, "video/mp4")?,
                    Stream::open(&path, stamp, "video/mp4")?,
                ]),
                _temp: temp,
            }),
        );
        let request = |range: &str| {
            Request::builder()
                .uri(&uri)
                .header(header::RANGE, range)
                .body(vec![])
                .unwrap()
        };
        let result = sessions.video(&request("bytes=23-25"));
        assert_eq!(result.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(result.body(), b"mp4");
        assert_eq!(
            sessions.video(&request("bytes=0-")).body().len() as u64,
            VIDEO_CHUNK
        );
        assert_eq!(
            sessions.video(&request("bytes=9000000-")).status(),
            StatusCode::RANGE_NOT_SATISFIABLE
        );
        let head = sessions.video(&Request::builder().uri(&uri).method("HEAD").body(vec![])?);
        assert_eq!(
            head.headers()[header::CONTENT_LENGTH],
            bytes.len().to_string()
        );
        sessions.close(&token.to_string());
        assert_eq!(
            sessions.video(&request("bytes=23-25")).status(),
            StatusCode::NOT_FOUND
        );
        assert!(!path.exists());
        Ok(())
    }
}
