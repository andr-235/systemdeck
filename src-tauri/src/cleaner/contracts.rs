use serde::{Deserialize, Serialize};

use crate::ipc::result::IpcError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CleanupCategory {
    #[serde(rename = "user-temp")]
    UserTemp,
    #[serde(rename = "windows-temp")]
    WindowsTemp,
    #[serde(rename = "recycle-bin")]
    RecycleBin,
    #[serde(rename = "thumbnail-cache")]
    ThumbnailCache,
    #[serde(rename = "browser-cache")]
    BrowserCache,
    #[serde(rename = "log-files")]
    LogFiles,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CleanupBrowser {
    Chrome,
    Edge,
    Firefox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CleanupCacheKind {
    #[serde(rename = "Cache")]
    Cache,
    #[serde(rename = "Code Cache")]
    CodeCache,
    #[serde(rename = "GPUCache")]
    GpuCache,
    #[serde(rename = "cache2")]
    Cache2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewSourceStatus {
    Ok,
    Partial,
    Empty,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CleanupPhase {
    Validating,
    Deleting,
}

impl CleanupPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Validating => "validating",
            Self::Deleting => "deleting",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupTerminalStatus {
    Completed,
    Cancelled,
    Failed,
}

impl CleanupTerminalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPreviewCandidate {
    pub id: String,
    pub path: String,
    pub size_bytes: u64,
    pub category: CleanupCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser: Option<CleanupBrowser>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_kind: Option<CleanupCacheKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPreviewSource {
    pub category: CleanupCategory,
    pub status: PreviewSourceStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_age_hours: Option<u64>,
    pub candidate_count: u64,
    pub estimated_bytes: u64,
    pub inaccessible_directories: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerPreviewRequest {
    pub categories: Vec<CleanupCategory>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerPreviewResponse {
    pub session_id: String,
    pub candidates: Vec<CleanupPreviewCandidate>,
    pub estimated_bytes: u64,
    pub sources: Vec<CleanupPreviewSource>,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerDeleteRequest {
    pub session_id: String,
    pub candidate_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerDeleteResponse {
    pub operation_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerCancelRequest {
    pub operation_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome")]
pub enum CleanupItemResult {
    #[serde(rename = "deleted")]
    Deleted {
        path: String,
        #[serde(rename = "bytesFreed")]
        bytes_freed: u64,
    },
    #[serde(rename = "skipped")]
    Skipped {
        path: String,
        #[serde(rename = "bytesFreed")]
        bytes_freed: u64,
        code: String,
    },
    #[serde(rename = "failed")]
    Failed {
        path: String,
        #[serde(rename = "bytesFreed")]
        bytes_freed: u64,
        error: IpcError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupReport {
    pub items: Vec<CleanupItemResult>,
    pub total: u64,
    pub deleted: u64,
    pub skipped: u64,
    pub failed: u64,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status")]
pub enum CleanupProgressEvent {
    #[serde(rename = "running")]
    Running {
        #[serde(rename = "operationId")]
        operation_id: String,
        #[serde(rename = "sessionId")]
        session_id: String,
        phase: CleanupPhase,
        timestamp: u64,
        processed: u64,
        total: u64,
        #[serde(rename = "freedBytes")]
        freed_bytes: u64,
    },
    #[serde(rename = "completed")]
    Completed {
        #[serde(rename = "operationId")]
        operation_id: String,
        #[serde(rename = "sessionId")]
        session_id: String,
        timestamp: u64,
        report: CleanupReport,
    },
    #[serde(rename = "cancelled")]
    Cancelled {
        #[serde(rename = "operationId")]
        operation_id: String,
        #[serde(rename = "sessionId")]
        session_id: String,
        timestamp: u64,
        report: CleanupReport,
    },
    #[serde(rename = "failed")]
    Failed {
        #[serde(rename = "operationId")]
        operation_id: String,
        #[serde(rename = "sessionId")]
        session_id: String,
        timestamp: u64,
        report: CleanupReport,
    },
}
