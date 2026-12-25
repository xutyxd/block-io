use block_io::{MaintenanceReport, VerifyReport};
use serde::{Deserialize, Serialize};

use super::TaskState;
use crate::crosscutting::common::to_iso;

/// How a task is going
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDTO<T> {
    pub is_running: bool,
    /// Since the service started
    pub runs: u64,
    pub failures: u64,
    /// The next ones are about the last time, if there was one
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    /// Left out if it failed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<T>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleaningDTO {
    pub compacted_containers: u64,
    pub removed_containers: u64,
    pub freed_size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationDTO {
    pub is_fine: bool,
    pub checked_chunks: u64,
    pub differences: u64,
    pub longest_chain: usize,
    pub damaged_chunks: usize,
    /// Ids of the blobs that can not be completely read
    pub damaged_blobs: Vec<String>,
}

impl<T> TaskDTO<T> {
    pub fn from_state(state: TaskState<T>) -> TaskDTO<T> {
        let last = state.last.as_ref();

        TaskDTO {
            is_running: state.is_running,
            runs: state.runs,
            failures: state.failures,
            finished_at: last.map(|last| to_iso(last.finished_at)),
            seconds: last.map(|last| last.seconds),
            report: state.last.and_then(|last| last.report),
        }
    }
}

impl CleaningDTO {
    pub fn from_report(report: MaintenanceReport) -> CleaningDTO {
        CleaningDTO {
            compacted_containers: report.compacted_containers,
            removed_containers: report.removed_containers,
            freed_size: report.freed_size,
        }
    }
}

impl VerificationDTO {
    pub fn from_report(report: VerifyReport) -> VerificationDTO {
        VerificationDTO {
            is_fine: report.is_fine(),
            checked_chunks: report.checked_chunks,
            differences: report.differences,
            longest_chain: report.longest_chain,
            damaged_chunks: report.damaged_chunks.len(),
            damaged_blobs: report.damaged_blobs.iter().map(|id| id.to_string()).collect(),
        }
    }
}
