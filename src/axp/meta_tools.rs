//! `AecAxpHost` exposing the 6 thin LLM meta-tools (`find_tools`, `inspect_tools`,
//! `read_state`, `run_tool`, `approve_job`, `read_artifact`), live `HostStateStore`
//! synchronization, and least-privilege session delegation.

use std::path::Path;
use std::sync::Arc;

use aecr::coordination::ClashStatus;
use aecr_ai::DiffReviewStatus;
use aecr_pig::VerificationState;
use axp_core::{
    AxpRuntime, CapToken, CapabilitySet, HostStateStore, ProviderRegistry, RuntimeCapability,
    SessionOptions,
};
use axp_proto::{
    ApprovalDecision, Capability, DescribeBatchResponse, EnforcementTier, IndexResponse, JobId,
    JobPayload, JobRespondResponse, JobStartRequest, JobStartResponse, SessionId,
    StateListResponse, StateReadBatchResponse,
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::axp::provider::{all_aec_capabilities, build_aec_provider, revision_tag_for};
use crate::error::AppError;
use crate::state::AppState;

/// State URI for project summary metadata (title, revision, element count, staged diffs).
pub const STATE_URI_PROJECT_SUMMARY: &str = "state://project/summary";
/// State URI for active viewport/browser selection snapshot.
pub const STATE_URI_SELECTION_ACTIVE: &str = "state://selection/active";
/// State URI for deterministic 3-tier verification diagnostics summary.
pub const STATE_URI_VERIFICATION_STATUS: &str = "state://verification/status";
/// State URI for multi-discipline coordination and clash summary.
pub const STATE_URI_COORDINATION_SUMMARY: &str = "state://coordination/summary";
/// State URI for 4D/5D construction TimeLiner status.
pub const STATE_URI_TIMELINER_STATUS: &str = "state://timeliner/status";

/// Canonical list of all 5 live `HostStateStore` URIs published by [`AecAxpHost`].
pub const AEC_STATE_URIS: &[&str] = &[
    STATE_URI_PROJECT_SUMMARY,
    STATE_URI_SELECTION_ACTIVE,
    STATE_URI_VERIFICATION_STATUS,
    STATE_URI_COORDINATION_SUMMARY,
    STATE_URI_TIMELINER_STATUS,
];

/// Content-addressed artifact metadata paired with a byte range slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactSlice {
    /// Content-addressed lowercase SHA-256 hex digest.
    pub artifact_id: String,
    /// Media / MIME type (for example `"text/csv"`).
    pub media_type: String,
    /// Total byte length of the stored artifact.
    pub total_byte_len: u64,
    /// Inclusive start byte offset of this slice.
    pub start: u64,
    /// Exclusive end byte offset of this slice.
    pub end_exclusive: u64,
    /// Raw bytes for `[start, end_exclusive)`.
    pub bytes: Vec<u8>,
}

/// Publishes the 5 live lightweight JSON state snapshots from `app` into `store`.
pub fn sync_state_store_to(store: &HostStateStore, app: &AppState) {
    let rev = app.bus.graph().revision().0;
    let rev_tag = revision_tag_for(app);
    let element_count = app.bus.graph().nodes().len();
    let pending_diffs = app
        .diff_session
        .groups()
        .iter()
        .filter(|g| g.status == DiffReviewStatus::Pending)
        .count();

    store.set(
        STATE_URI_PROJECT_SUMMARY,
        "application/json",
        json!({
            "project_title": app.project_title,
            "revision": rev,
            "revision_tag": rev_tag,
            "element_count": element_count,
            "pending_diff_groups": pending_diffs,
            "active_view": app.studio_view.slug(),
            "display_units": app.display_units,
            "currency": app.rate_book.currency.0,
        }),
    );

    let primary = app
        .primary_selected()
        .and_then(|id| app.bus.graph().get(id));
    let selection_payload = match primary {
        Some(node) => json!({
            "selected_count": app.selected_ids.len(),
            "primary_node_id": node.id.0,
            "primary_name": node.name,
            "primary_kind": format!("{:?}", node.kind),
            "placement_level": app.placement_level_name,
        }),
        None => json!({
            "selected_count": 0,
            "primary_node_id": Value::Null,
            "primary_name": Value::Null,
            "primary_kind": Value::Null,
            "placement_level": app.placement_level_name,
        }),
    };
    store.set(
        STATE_URI_SELECTION_ACTIVE,
        "application/json",
        selection_payload,
    );

    let failed_checks = app
        .verification
        .records()
        .values()
        .filter(|e| matches!(e.state, VerificationState::FreshFail))
        .count();
    let total_diagnostics: usize = app
        .verification
        .records()
        .values()
        .map(|e| e.diagnostics.len())
        .sum();
    store.set(
        STATE_URI_VERIFICATION_STATUS,
        "application/json",
        json!({
            "check_count": app.verification.records().len(),
            "failed_check_count": failed_checks,
            "diagnostic_count": total_diagnostics,
            "active_load_case": app.active_load_case,
        }),
    );

    let open_clashes = app
        .clash_session
        .clashes()
        .iter()
        .filter(|c| matches!(c.status, ClashStatus::Active))
        .count();
    store.set(
        STATE_URI_COORDINATION_SUMMARY,
        "application/json",
        json!({
            "linked_model_count": app.linked_models.len(),
            "total_clashes": app.clash_session.clashes().len(),
            "open_clashes": open_clashes,
            "cde_state": format!("{:?}", app.cde.state()),
        }),
    );

    let duration_days = app
        .timeliner_cpm
        .as_ref()
        .map_or(0.0, |c| c.project_duration_days);
    store.set(
        STATE_URI_TIMELINER_STATUS,
        "application/json",
        json!({
            "current_day": app.timeliner_day,
            "playing": app.timeliner_playing,
            "task_count": app.timeliner.tasks.len(),
            "project_duration_days": duration_days,
        }),
    );
}

/// In-process AEC Studio AXP host combining [`AxpRuntime`], live [`AppState`], and the 6 thin
/// LLM meta-tools (`find_tools`, `inspect_tools`, `read_state`, `run_tool`, `approve_job`,
/// `read_artifact`).
#[derive(Clone)]
pub struct AecAxpHost {
    runtime: Arc<AxpRuntime>,
    state: Arc<Mutex<AppState>>,
}

impl AecAxpHost {
    /// Creates a new in-process [`AecAxpHost`] wrapping `state`, registers the `"aec"` provider
    /// via [`ProviderRegistry`], builds [`AxpRuntime::with_registry`], and publishes the 5 initial
    /// `HostStateStore` snapshots.
    pub fn new(state: Arc<Mutex<AppState>>) -> Result<Self, AppError> {
        let runtime = Arc::new(AxpRuntime::with_registry(ProviderRegistry::new()));
        let provider = build_aec_provider(Arc::clone(&state), runtime.state().clone())?;
        runtime.register_provider(provider)?;

        let host = Self { runtime, state };
        if let Ok(app) = host.state.try_lock() {
            host.sync_state_store(&app);
        }
        Ok(host)
    }

    /// Borrows the underlying [`Arc<AxpRuntime>`].
    #[must_use]
    pub fn runtime(&self) -> &Arc<AxpRuntime> {
        &self.runtime
    }

    /// Borrows the shared live [`AppState`] mutex.
    #[must_use]
    pub fn state(&self) -> &Arc<Mutex<AppState>> {
        &self.state
    }

    /// Publishes all 5 lightweight JSON snapshots from `app` into the runtime's [`HostStateStore`].
    pub fn sync_state_store(&self, app: &AppState) {
        sync_state_store_to(self.runtime.state(), app);
    }

    /// Opens a least-privilege session with `EnforcementTier::DevNone`,
    /// `SessionOptions { allow_in_process_providers: true }`, and explicit
    /// `RuntimeCapability::Tool(name)` grants.
    pub async fn open_session(
        &self,
        workspace: impl AsRef<Path>,
        capabilities: Option<CapabilitySet>,
    ) -> Result<(SessionId, CapToken), AppError> {
        let caps = capabilities.unwrap_or_else(|| CapabilitySet::new(all_aec_capabilities()));
        let (sid, token) = self.runtime.open_session(
            workspace,
            EnforcementTier::DevNone,
            caps,
            SessionOptions {
                allow_in_process_providers: true,
            },
        )?;
        let rev_tag = {
            let app = self.state.lock().await;
            self.sync_state_store(&app);
            revision_tag_for(&app)
        };
        if let Some(session_arc) = self.runtime.sessions().get(&sid) {
            let mut guard = session_arc.write().unwrap_or_else(|p| p.into_inner());
            guard.current_revision = Some(rev_tag);
        }
        Ok((sid, token))
    }

    /// Delegates a least-privilege child session restricted to `subset_tools` with optional TTL.
    pub async fn delegate_child_session(
        &self,
        parent_id: &SessionId,
        subset_tools: &[&str],
        ttl_secs: Option<u64>,
    ) -> Result<(SessionId, EnforcementTier, CapToken), AppError> {
        let caps: Vec<Capability> = subset_tools
            .iter()
            .map(|name| Capability(format!("tool:{name}")))
            .collect();
        let (child_id, tier, token) =
            self.runtime
                .delegate_session(parent_id, &caps, ttl_secs, Some(true))?;
        let rev_tag = {
            let app = self.state.lock().await;
            revision_tag_for(&app)
        };
        if let Some(session_arc) = self.runtime.sessions().get(&child_id) {
            let mut guard = session_arc.write().unwrap_or_else(|p| p.into_inner());
            guard.current_revision = Some(rev_tag);
        }
        Ok((child_id, tier, token))
    }

    /// Closes a session and any delegated child sessions, returning the number of cancelled jobs.
    pub fn close(&self, session_id: &SessionId) -> Result<usize, AppError> {
        Ok(self.runtime.close_session(session_id)?)
    }

    /// Lists available host state URIs for `session_id`, optionally filtered by `prefix`.
    pub fn list_state(
        &self,
        session_id: &SessionId,
        prefix: Option<&str>,
    ) -> Result<StateListResponse, AppError> {
        Ok(self.runtime.list_state(session_id, prefix)?)
    }

    // ── The 6 Thin LLM Meta-Tools ────────────────────────────────────────────

    /// Meta-tool 1 (`find_tools`): discovers session-visible capabilities by query and namespace.
    pub fn find_tools(
        &self,
        session_id: &SessionId,
        query: Option<&str>,
        namespace: Option<&str>,
        limit: Option<usize>,
    ) -> Result<IndexResponse, AppError> {
        Ok(self
            .runtime
            .index_filtered_with_query(session_id, namespace, query, None, limit)?)
    }

    /// Meta-tool 2 (`inspect_tools`): fetches signatures, JSON Schemas, and annotations on demand.
    pub fn inspect_tools(
        &self,
        session_id: &SessionId,
        names: &[String],
    ) -> Result<DescribeBatchResponse, AppError> {
        Ok(self.runtime.describe_batch(session_id, names)?)
    }

    /// Meta-tool 3 (`read_state`): reads one or more live host state snapshots by URI.
    pub fn read_state(
        &self,
        session_id: &SessionId,
        uris: &[String],
    ) -> Result<StateReadBatchResponse, AppError> {
        Ok(self.runtime.read_state_batch(session_id, uris)?)
    }

    /// Meta-tool 4 (`run_tool`): invokes a named capability with optional dry-run,
    /// optimistic revision guard, and bounded synchronous wait.
    pub async fn run_tool(
        &self,
        session_id: &SessionId,
        name: impl Into<String>,
        params: Value,
        dry_run: bool,
        expected_revision: Option<String>,
        wait_ms: Option<u64>,
    ) -> Result<JobStartResponse, AppError> {
        let req = JobStartRequest {
            session_id: session_id.clone(),
            cap_token: String::new(),
            payload: JobPayload::Capability {
                name: name.into(),
                params,
            },
            cwd: None,
            capabilities: Vec::new(),
            idempotency_key: None,
            dry_run,
            expected_revision,
            wait_ms,
        };
        Ok(self.runtime.start_job_response(&req).await?)
    }

    /// Meta-tool 5 (`approve_job`): resolves a pending approval prompt on a paused job.
    pub fn approve_job(
        &self,
        session_id: &SessionId,
        job_id: &JobId,
        approval_id: impl Into<String>,
        decision: ApprovalDecision,
        input: Option<Value>,
    ) -> Result<JobRespondResponse, AppError> {
        Ok(self
            .runtime
            .respond_approval(session_id, job_id, approval_id, decision, input)?)
    }

    /// Meta-tool 6 (`read_artifact`): reads a content-addressed artifact or byte range
    /// `[start_byte, end_byte)` from the runtime's [`axp_core::ArtifactStore`].
    pub fn read_artifact(
        &self,
        artifact_id: &str,
        start_byte: Option<u64>,
        end_byte: Option<u64>,
    ) -> Result<ArtifactSlice, AppError> {
        let store = self.runtime.artifacts();
        let artifact = store.get(artifact_id).ok_or_else(|| {
            AppError::InvalidInput(format!("AXP artifact `{artifact_id}` not found"))
        })?;
        let total = artifact.meta.byte_len;
        let range_start = start_byte.unwrap_or(0);
        let range_end = end_byte.unwrap_or(total);
        let slice: Bytes = store
            .get_range(artifact_id, range_start, range_end)
            .ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "invalid byte range [{range_start}, {range_end}) for artifact `{artifact_id}` (len {total})"
                ))
            })?;

        Ok(ArtifactSlice {
            artifact_id: artifact.meta.id,
            media_type: artifact.meta.media_type,
            total_byte_len: total,
            start: range_start,
            end_exclusive: range_end,
            bytes: slice.to_vec(),
        })
    }
}

/// Helper to create a standalone [`AecAxpHost`] backed by an owned [`AppState`].
pub fn build_host_from_state(state: AppState) -> Result<AecAxpHost, AppError> {
    AecAxpHost::new(Arc::new(Mutex::new(state)))
}

/// Builds a [`CapabilitySet`] restricted to `tool_names`.
#[must_use]
pub fn capability_set_for_tools(tool_names: &[&str]) -> CapabilitySet {
    CapabilitySet::new(
        tool_names
            .iter()
            .map(|name| RuntimeCapability::Tool((*name).to_owned()))
            .collect(),
    )
}
