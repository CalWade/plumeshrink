use crate::scan::Stamp;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Everyday,
    Archive,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Output {
    Mirror,
    InPlace,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Speed {
    Compact,
    Fast,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Options {
    pub mode: Mode,
    pub output: Output,
    pub speed: Speed,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Compressed,
    Kept,
    Skipped,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub index: usize,
    pub file: PathBuf,
    pub result: Option<PathBuf>,
    pub status: Status,
    pub reason: String,
    pub before: u64,
    pub after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<Stamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_original: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum FileProgress {
    Preparing,
    Encoding { fraction: Option<f64> },
    Checking,
}

pub fn worthwhile(source: u64, result: u64) -> bool {
    result > 0 && u128::from(result) * 100 < u128::from(source) * 95
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_percent_boundary_uses_exact_bytes() {
        assert!(!worthwhile(100, 95));
        assert!(worthwhile(100, 94));
        assert!(!worthwhile(900, 0));
        assert!(!worthwhile(u64::MAX, u64::MAX));
    }
}
