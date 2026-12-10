//! The server's JSON, as shared/types.ts declares it. Fields the app does not know are ignored when reading (a newer
//! server); the contract test (tests/contract.rs) reads every fixture the server wrote (tests/contract/fixtures) and
//! writes it back, so a field the types miss — or name wrong — fails there. Optional fields are skipped when absent,
//! as the server leaves them out.

use serde::{Deserialize, Serialize};

/// GET /api/health `api` this app was written against (shared/types.ts API_VERSION): an older server cannot serve it.
pub const API_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub ok: bool,
    pub providers: Vec<ProviderInfo>,
    pub library_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
}

impl HealthResponse {
    pub fn has_feature(&self, feature: &str) -> bool {
        self.features.as_ref().is_some_and(|f| f.iter().any(|x| x == feature))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    /// 'claude-code' | 'codex' | 'anthropic-api' | 'openai-api'.
    pub id: String,
    pub label: String,
    /// 'cli' (a logged-in CLI, subscription) or 'api' (an API key).
    pub kind: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub models: Vec<ModelOption>,
    pub default_model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<EffortOption>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffortOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// GET /api/auth/status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatusResponse {
    pub auth_required: bool,
    pub authenticated: bool,
}

/// The body of an error answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

/// A lecture (GET /api/docs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocMeta {
    pub id: String,
    pub title: String,
    pub file_name: String,
    pub page_count: u32,
    pub aspect_ratio: f64,
    /// 'processing' | 'ready' | 'error'.
    pub status: String,
    pub progress: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: String,
    pub course_id: Option<String>,
    /// 'none' | 'running' | 'ready' | 'error' | 'aborted'.
    pub digest_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck_rev: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_change: Option<DeckChange>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeckChange {
    pub rev: u32,
    pub at: String,
    /// 'apply' | 'undo'.
    pub kind: String,
    pub from_file_name: String,
    pub changed: Vec<u32>,
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
    pub undoable: bool,
}

/// POST /api/math (DESIGN §30).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MathRequest {
    pub items: Vec<MathRequestItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MathRequestItem {
    pub tex: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub display: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MathResponse {
    pub results: Vec<MathResult>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MathResult {
    Rendered(MathRendered),
    Error(ErrorBody),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MathRendered {
    pub svg: String,
    pub width_ex: f64,
    pub height_ex: f64,
    pub valign_ex: f64,
}

/// shared/types.ts MATH_MAX_ITEMS / MATH_MAX_TEX_CHARS.
pub const MATH_MAX_ITEMS: usize = 200;
pub const MATH_MAX_TEX_CHARS: usize = 10_000;
