use super::{field, Runner};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::path::Path;

pub(super) fn attached(s: &Value) -> bool {
    field(s, "codec_type") == "video" && s["disposition"]["attached_pic"] == 1
}
fn hash(r: &Runner, path: &Path, stream: &Value) -> Result<Vec<u8>> {
    let index = stream["index"].as_u64().context("missing cover track")?;
    let data = r.run(
        r.tools
            .command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(path)
            .arg("-map")
            .arg(format!("0:{index}"))
            .args([
                "-frames:v",
                "1",
                "-c",
                "copy",
                "-f",
                "hash",
                "-hash",
                "sha256",
                "-",
            ]),
    )?;
    ensure!(
        data.starts_with(b"SHA256=") && data.len() >= 71,
        "unreadable cover"
    );
    Ok(data)
}
pub(super) fn verify(
    r: &Runner,
    src: &Path,
    dst: &Path,
    source: &[Value],
    result: &[Value],
) -> Result<()> {
    let a: Vec<_> = source.iter().filter(|s| attached(s)).collect();
    let b: Vec<_> = result.iter().filter(|s| attached(s)).collect();
    ensure!(a.len() == b.len(), "cover count {} → {}", a.len(), b.len());
    for (input, output) in a.into_iter().zip(b) {
        ensure!(
            input["codec_name"] == output["codec_name"]
                && hash(r, src, input)? == hash(r, dst, output)?,
            "cover payload changed"
        );
    }
    Ok(())
}
pub(super) fn restore_mp4(r: &Runner, src: &Path, dst: &Path, streams: &[Value]) -> Result<()> {
    let covers: Vec<_> = streams.iter().filter(|s| attached(s)).collect();
    if covers.is_empty() {
        return Ok(());
    }
    let out = super::probe(r, dst)?;
    let result = out["streams"].as_array().context("missing cover streams")?;
    if verify(r, src, dst, streams, result).is_ok() {
        return Ok(());
    }
    r.check()?;
    let mut write = r.tools.command("exiftool");
    write.arg("-overwrite_original");
    if let [cover] = covers[..] {
        let picture = dst.with_file_name("original-cover.bin");
        let index = cover["index"].as_u64().context("missing cover index")?;
        r.run(
            r.tools
                .command("ffmpeg")
                .args(["-nostdin", "-v", "error", "-xerror", "-i"])
                .arg(src)
                .arg("-map")
                .arg(format!("0:{index}"))
                .args(["-frames:v", "1", "-c", "copy", "-f", "image2pipe"])
                .arg(&picture),
        )?;
        let mut option = std::ffi::OsString::from("-ItemList:CoverArt<=");
        option.push(&picture);
        write.arg(option);
    } else {
        write
            .arg("-TagsFromFile")
            .arg(src)
            .arg("-ItemList:CoverArt");
    }
    r.run(write.arg(dst))?;
    Ok(())
}
