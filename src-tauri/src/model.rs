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
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum VideoStage {
    #[default]
    Probe,
    FileAccess,
    Publication,
    Admission,
    Sampling,
    Encoding,
    Metadata,
    Verification,
    SizeGuard,
    Complete,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoDiagnostics {
    pub profile: String,
    pub stage: VideoStage,
    pub track: Option<String>,
    pub detail: Option<String>,
    pub candidate_bytes: Option<u64>,
    pub sample_gain_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_error: Option<String>,
    pub duration_adjustment: Option<DurationAdjustment>,
    pub audio_copy_retries: Vec<usize>,
}

impl VideoDiagnostics {
    pub fn new(options: Options, stage: VideoStage) -> Self {
        let profile = match (options.mode, options.speed) {
            (Mode::Archive, _) => "FFV1",
            (_, Speed::Fast) => "HEVC · VideoToolbox",
            (_, Speed::Compact) => "AV1 · SVT-AV1 · CRF 22 · preset 5",
        };
        Self {
            profile: profile.into(),
            stage,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DurationAdjustment {
    pub container_seconds: Option<f64>,
    pub video_packet_seconds: f64,
    pub effective_seconds: f64,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProcessingTime {
    pub started_ms: u64,
    pub duration_ms: u64,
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
    pub processing: Option<ProcessingTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<VideoDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<Stamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_original: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum FileProgress {
    Preparing,
    Sampling { sample: u8 },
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
    fn reads_older_rows_without_diagnostics() {
        let row:Row=serde_json::from_value(serde_json::json!({"index":0,"file":"older.mp4","status":"kept","reason":"sampleLowGain","before":123,"after":123})).unwrap();
        assert!(row.diagnostics.is_none());
        assert!(row.processing.is_none());
        assert_eq!(row.reason, "sampleLowGain");
    }
    #[test]
    fn five_percent_boundary_uses_exact_bytes() {
        assert!(!worthwhile(100, 95));
        assert!(worthwhile(100, 94));
        assert!(!worthwhile(900, 0));
        assert!(!worthwhile(u64::MAX, u64::MAX));
    }
}
