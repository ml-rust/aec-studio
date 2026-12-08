//! Isolated reactive UI state, `rkyv`-persisted AXP harness runtime, `@mention` chips,
//! popup geometry, and shared Tokio runtime for `AEC Studio`'s AI Assistant drawer.
//!
//! Stored in its own `Signal<AssistantUiState>` separate from `Signal<AppState>` so high-frequency
//! token streaming and tool-trace updates never trigger 3D viewport or inspector repaints.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use aecr_axp::{AecAxpHost, AssistantHarness, BimSessionEngine, ContextBudgetStatus, LlmConfig};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

const POPUP_MIN_WIDTH: f32 = 300.0;
const POPUP_MAX_WIDTH: f32 = 640.0;
const POPUP_MIN_HEIGHT: f32 = 360.0;
const POPUP_MAX_HEIGHT: f32 = 760.0;
const POPUP_VIEWPORT_MARGIN: f32 = 8.0;
const MIN_CONTEXT_WINDOW_TOKENS: usize = 4_096;

const fn default_true() -> bool {
    true
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).and_then(|val| {
        if val.is_empty() {
            None
        } else {
            Some(PathBuf::from(val))
        }
    })
}

/// Returns the OS-native configuration directory for `aec-studio`.
///
/// - Linux: `$XDG_CONFIG_HOME/aec-studio`, fallback `$HOME/.config/aec-studio`.
/// - macOS: `$HOME/Library/Application Support/aec-studio`.
/// - Windows: `%LOCALAPPDATA%\aec-studio`, fallback `%APPDATA%\aec-studio`.
#[must_use]
pub fn config_dir_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = non_empty_env_path("HOME") {
            return home
                .join("Library")
                .join("Application Support")
                .join("aec-studio");
        }
        std::env::temp_dir().join("aec-studio")
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = non_empty_env_path("LOCALAPPDATA") {
            return local_app_data.join("aec-studio");
        }
        if let Some(app_data) = non_empty_env_path("APPDATA") {
            return app_data.join("aec-studio");
        }
        if let Some(profile) = non_empty_env_path("USERPROFILE") {
            return profile.join("AppData").join("Local").join("aec-studio");
        }
        std::env::temp_dir().join("aec-studio")
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = non_empty_env_path("XDG_CONFIG_HOME") {
            return xdg.join("aec-studio");
        }
        if let Some(home) = non_empty_env_path("HOME") {
            return home.join(".config").join("aec-studio");
        }
        std::env::temp_dir().join("aec-studio")
    }
}

/// Returns the default OS-native path to the persisted `rkyv` Assistant session archive
/// (`~/.config/aec-studio/sessions/default.rkyv` on Linux).
#[must_use]
pub fn default_session_rkyv_path() -> PathBuf {
    config_dir_path().join("sessions").join("default.rkyv")
}

/// Returns the default OS-native path to the persisted BYOK LLM config JSON file
/// (`~/.config/aec-studio/assistant.json` on Linux).
#[must_use]
pub fn default_llm_config_path() -> PathBuf {
    config_dir_path().join("assistant.json")
}

/// Returns the process-wide embedded multi-threaded Tokio runtime hosting AXP turns,
/// BYOK HTTP streaming, and the opt-in loopback automation server.
///
/// # Errors
///
/// Returns [`AppError::Io`] if constructing the underlying Tokio runtime fails.
pub fn shared_axp_tokio_rt() -> Result<&'static tokio::runtime::Runtime, AppError> {
    static RT: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("aec-axp-host")
            .enable_all()
            .build()
            .map_err(|err| err.to_string())
    }) {
        Ok(rt) => Ok(rt),
        Err(msg) => Err(AppError::Io(std::io::Error::other(format!(
            "failed to start embedded AXP Tokio runtime: {msg}"
        )))),
    }
}

/// Active tab inside the floating or detached AI Assistant drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantTab {
    /// Interactive prompt with `@mention` context chips, tool traces, and streaming output.
    #[default]
    Chat,
    /// One-click deterministic AEC engineering playbooks.
    Playbooks,
    /// BYOK OpenAI-compatible provider config, connection test, and context controls.
    Settings,
}

/// Sender role of a conversation message in the AI Assistant drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantRole {
    /// Prompt submitted by the human user.
    #[default]
    User,
    /// Reply or diagnostic output produced by the AI Assistant.
    Assistant,
    /// System notice, deterministic playbook status, or error banner.
    System,
}

/// One collapsible tool-call execution pill attached to an Assistant turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTraceEntry {
    /// Tool label (for example `"read_state"` or `"aec.place_family"`).
    pub tool: String,
    /// Compact argument preview string.
    pub detail: String,
    /// Whether tool execution has finished.
    pub done: bool,
    /// Whether tool execution succeeded without returning an error payload.
    pub ok: bool,
    /// Wall-clock duration in milliseconds once finished.
    pub elapsed_ms: u64,
    /// Compact result summary string.
    pub summary: String,
    /// Whether the collapsible detail drawer is expanded in the UI.
    #[serde(default)]
    pub expanded: bool,
}

/// Single message entry in the Assistant conversation transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistantMessage {
    /// Message sender role (`User`, `Assistant`, or `System`).
    pub role: AssistantRole,
    /// Message body text.
    pub text: String,
    /// Collapsible tool-call traces executed during this turn.
    #[serde(default)]
    pub tool_traces: Vec<ToolTraceEntry>,
    /// Whether the collapsible activity step list is expanded in the UI.
    #[serde(default)]
    pub traces_expanded: bool,
    /// Total wall-clock duration of this turn in milliseconds, when known.
    #[serde(default)]
    pub turn_elapsed_ms: Option<u64>,
}

impl AssistantMessage {
    /// Creates a user prompt message.
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: AssistantRole::User,
            text: text.into(),
            tool_traces: Vec::new(),
            traces_expanded: false,
            turn_elapsed_ms: None,
        }
    }

    /// Creates an assistant reply message with optional tool traces and duration.
    #[must_use]
    pub fn assistant(
        text: impl Into<String>,
        tool_traces: Vec<ToolTraceEntry>,
        turn_elapsed_ms: Option<u64>,
    ) -> Self {
        Self {
            role: AssistantRole::Assistant,
            text: text.into(),
            tool_traces,
            traces_expanded: false,
            turn_elapsed_ms,
        }
    }

    /// Creates a system notice message.
    #[must_use]
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: AssistantRole::System,
            text: text.into(),
            tool_traces: Vec::new(),
            traces_expanded: false,
            turn_elapsed_ms: None,
        }
    }

    /// Returns `true` when this entry originated from the user.
    #[must_use]
    pub const fn is_user(&self) -> bool {
        matches!(self.role, AssistantRole::User)
    }
}

/// Kind of BIM entity referenced by an `@mention` context chip in Assistant chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextMentionKind {
    /// PIG graph element (`#14`, Column C-204, Beam B-201).
    Element,
    /// Datum storey level (`Level 01`, `Level 02`).
    Level,
    /// Parametric family from the starter library (`roof-gable-pitched`).
    Family,
    /// Discipline system or browser node (`MEP`, `Civil`, `Electrical`, `Thermal`).
    Discipline,
    /// Coordination clash record or linked model.
    Clash,
    /// Project view, sheet, or workflow topic token (`@selection`, `@audit`, `@boq`).
    Topic,
}

/// Clickable `@mention` chip attached to the Assistant composer context bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextMention {
    /// Canonical `@token` inserted into prompt context (for example `"@element:Column_C-204"`).
    pub token: String,
    /// Short human-readable label displayed inside the UI chip.
    pub label: String,
    /// Semantic entity kind.
    pub kind: ContextMentionKind,
    /// Optional numeric PIG node identifier when referencing a graph node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<u64>,
}

impl ContextMention {
    /// Constructs a topic `@mention` chip (for example `"@selection"` or `"@audit"`).
    #[must_use]
    pub fn topic(token: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            label: label.into(),
            kind: ContextMentionKind::Topic,
            node_id: None,
        }
    }
}

fn sanitize_mention_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_sep = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !prev_sep && !out.is_empty() {
                out.push('_');
                prev_sep = true;
            }
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    if out.is_empty() {
        "item".to_owned()
    } else {
        out
    }
}

/// Sidebar entity currently being dragged or sent as a reference into Assistant chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarDragItem {
    /// Parametric BIM element row from the Model Browser tree.
    Element {
        /// Display name of the element.
        name: String,
        /// Stable numeric PIG node identifier.
        node_id: u64,
    },
    /// Datum storey level row from the Model Browser tree.
    Level {
        /// Level display name.
        name: String,
        /// Stable numeric level node identifier.
        node_id: u64,
    },
    /// Parametric family entry from the Library tab.
    Family {
        /// Family display name.
        name: String,
        /// Family catalog identifier.
        family_id: String,
    },
    /// Discipline browser item (`MEP`, `Civil`, `Electrical`, `Thermal`).
    DisciplineItem {
        /// Display label.
        label: String,
        /// Discipline slug.
        discipline: String,
    },
    /// View, sheet, schedule, or coordination entry.
    ViewOrCoord {
        /// Entry display label.
        label: String,
    },
}

impl SidebarDragItem {
    /// Formats this dragged sidebar item as a canonical `@mention` token for Assistant chat.
    #[must_use]
    pub fn mention_token(&self) -> String {
        match self {
            Self::Element { name, node_id } => {
                format!("@element:{}#{}", sanitize_mention_name(name), node_id)
            }
            Self::Level { name, .. } => format!("@level:{}", sanitize_mention_name(name)),
            Self::Family { family_id, .. } => {
                format!("@family:{}", sanitize_mention_name(family_id))
            }
            Self::DisciplineItem { label, discipline } => {
                format!(
                    "@{}:{}",
                    sanitize_mention_name(discipline).to_ascii_lowercase(),
                    sanitize_mention_name(label)
                )
            }
            Self::ViewOrCoord { label } => format!("@view:{}", sanitize_mention_name(label)),
        }
    }

    /// Returns a concise human-readable label for drag feedback banners and `@mention` chips.
    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::Element { name, node_id } => format!("{name} (#{node_id})"),
            Self::Level { name, .. } => format!("Level: {name}"),
            Self::Family { name, .. } => format!("Family: {name}"),
            Self::DisciplineItem { label, discipline } => format!("{discipline}: {label}"),
            Self::ViewOrCoord { label } => label.clone(),
        }
    }

    /// Converts this sidebar drag item into a structured [`ContextMention`].
    #[must_use]
    pub fn into_context_mention(&self) -> ContextMention {
        let token = self.mention_token();
        let label = self.display_label();
        match self {
            Self::Element { node_id, .. } => ContextMention {
                token,
                label,
                kind: ContextMentionKind::Element,
                node_id: Some(*node_id),
            },
            Self::Level { node_id, .. } => ContextMention {
                token,
                label,
                kind: ContextMentionKind::Level,
                node_id: Some(*node_id),
            },
            Self::Family { .. } => ContextMention {
                token,
                label,
                kind: ContextMentionKind::Family,
                node_id: None,
            },
            Self::DisciplineItem { .. } => ContextMention {
                token,
                label,
                kind: ContextMentionKind::Discipline,
                node_id: None,
            },
            Self::ViewOrCoord { .. } => ContextMention {
                token,
                label,
                kind: ContextMentionKind::Topic,
                node_id: None,
            },
        }
    }
}

/// Position and logical dimensions of the floating Assistant popup inside the viewport stage.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PopupRect {
    /// Horizontal offset from the viewport left edge in logical pixels (used when undocked).
    pub x: f32,
    /// Vertical offset from the viewport top edge in logical pixels.
    pub y: f32,
    /// Popup width in logical pixels.
    pub width: f32,
    /// Popup height in logical pixels.
    pub height: f32,
    /// Whether the popup stays anchored flush to the right viewport edge (`right: 12px`).
    #[serde(default = "default_true")]
    pub docked_right: bool,
}

impl Default for PopupRect {
    fn default() -> Self {
        Self {
            x: 840.0,
            y: 48.0,
            width: 410.0,
            height: 680.0,
            docked_right: true,
        }
    }
}

impl PopupRect {
    /// Clamps popup dimensions to allowed bounds and keeps `(x, y)` inside the viewport margin.
    pub fn clamp_to_viewport(&mut self, vp_w: f32, vp_h: f32) {
        let defaults = Self::default();
        let width = if self.width.is_finite() {
            self.width
        } else {
            defaults.width
        };
        let height = if self.height.is_finite() {
            self.height
        } else {
            defaults.height
        };
        self.width = width.clamp(POPUP_MIN_WIDTH, POPUP_MAX_WIDTH);
        self.height = height.clamp(POPUP_MIN_HEIGHT, POPUP_MAX_HEIGHT);

        let safe_vp_w = if vp_w.is_finite() { vp_w } else { 0.0 };
        let safe_vp_h = if vp_h.is_finite() { vp_h } else { 0.0 };
        let max_x = (safe_vp_w - self.width - POPUP_VIEWPORT_MARGIN).max(POPUP_VIEWPORT_MARGIN);
        let max_y = (safe_vp_h - self.height - POPUP_VIEWPORT_MARGIN).max(POPUP_VIEWPORT_MARGIN);

        let x = if self.x.is_finite() {
            self.x
        } else {
            POPUP_VIEWPORT_MARGIN
        };
        let y = if self.y.is_finite() {
            self.y
        } else {
            POPUP_VIEWPORT_MARGIN
        };
        self.x = x.clamp(POPUP_VIEWPORT_MARGIN, max_x);
        self.y = y.clamp(POPUP_VIEWPORT_MARGIN, max_y);
    }
}

/// Drag interaction mode for moving or resizing the floating Assistant popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupDragMode {
    /// Moving the popup via its title bar.
    Move,
    /// Resizing width and height via the bottom-right corner grip.
    ResizeBottomRight,
    /// Resizing width and horizontal anchor via the left edge grip.
    ResizeLeft,
    /// Resizing height via the bottom edge grip.
    ResizeBottom,
}

/// Active pointer drag state for moving or resizing the floating Assistant popup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupDragState {
    /// Active drag or resize edge/corner mode.
    pub mode: PopupDragMode,
    /// Initial pointer X in viewport coordinates.
    pub start_pointer_x: f32,
    /// Initial pointer Y in viewport coordinates.
    pub start_pointer_y: f32,
    /// Popup rectangle snapshot at drag start.
    pub start_rect: PopupRect,
}

/// Persistent in-process AXP host and stateful [`AssistantHarness`] retained across turns
/// and persisted via zero-`unsafe` versioned `rkyv`.
pub struct PersistentAssistantRuntime {
    /// In-process AXP host backed by the single-authority [`BimSessionEngine`].
    pub host: AecAxpHost,
    /// Stateful blackboard, specialist worker, compaction, and `rkyv` persistence harness.
    pub harness: AssistantHarness,
    /// Open AXP session identifier string on `host`.
    pub session_id: String,
    /// On-disk `rkyv` session archive path (`~/.config/aec-studio/sessions/default.rkyv`).
    pub session_path: PathBuf,
    /// Workspace root directory configured on `host`.
    pub workspace_root: PathBuf,
}

impl std::fmt::Debug for PersistentAssistantRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistentAssistantRuntime")
            .field("session_id", &self.session_id)
            .field("session_path", &self.session_path)
            .field("workspace_root", &self.workspace_root)
            .field("turns", &self.harness.turns.len())
            .finish()
    }
}

impl PersistentAssistantRuntime {
    /// Creates an [`AecAxpHost`] over `engine`, opens a least-privilege session in `workspace_root`,
    /// and restores any compatible `rkyv` conversation archive at `session_path`.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::AecrAxp`] if host initialization or session creation fails.
    pub fn open(
        engine: Arc<BimSessionEngine>,
        workspace_root: impl AsRef<Path>,
        session_path: impl AsRef<Path>,
    ) -> Result<Self, AppError> {
        let workspace = workspace_root.as_ref().to_path_buf();
        let sess_path = session_path.as_ref().to_path_buf();
        engine.set_workspace_root(workspace.clone());
        let host = AecAxpHost::new(engine)?;
        let (sid, _token) = host.open_session(&workspace, None)?;
        let session_id = sid.0.clone();
        let _ = host.close(&sid);
        let harness = if sess_path.exists() {
            AssistantHarness::load_session_rkyv(&sess_path)
                .unwrap_or_else(|_| AssistantHarness::new())
        } else {
            AssistantHarness::new()
        };
        Ok(Self {
            host,
            harness,
            session_id,
            session_path: sess_path,
            workspace_root: workspace,
        })
    }

    /// Opens a persistent runtime storing its `rkyv` archive at [`default_session_rkyv_path`].
    ///
    /// # Errors
    ///
    /// Returns [`AppError::AecrAxp`] if host initialization or session creation fails.
    pub fn open_default(
        engine: Arc<BimSessionEngine>,
        workspace_root: impl AsRef<Path>,
    ) -> Result<Self, AppError> {
        Self::open(engine, workspace_root, default_session_rkyv_path())
    }

    /// Saves the active [`AssistantHarness`] session atomically in `rkyv` format (`0600` on Unix).
    ///
    /// # Errors
    ///
    /// Returns [`AppError::AecrAxp`] if `rkyv` serialization or atomic write fails.
    pub fn save_rkyv(&self) -> Result<(), AppError> {
        Ok(self.harness.save_session_rkyv(&self.session_path)?)
    }

    /// Updates the workspace root on the underlying [`BimSessionEngine`] if changed.
    pub fn sync_workspace_root(&mut self, workspace_root: impl AsRef<Path>) {
        let next = workspace_root.as_ref();
        if self.workspace_root != next {
            self.workspace_root = next.to_path_buf();
            self.host
                .engine()
                .set_workspace_root(self.workspace_root.clone());
        }
    }

    /// Resets the conversation harness and deletes the persisted `rkyv` archive on disk.
    pub fn reset_thread(&mut self) {
        self.harness = AssistantHarness::new();
        let _ = std::fs::remove_file(&self.session_path);
    }
}

/// Formats a token count into a compact human-readable label (for example `"4.2k"`, `"32k"`, `"512"`).
#[must_use]
pub fn format_token_count(tokens: usize) -> String {
    if tokens >= 1_000_000 {
        let m = (tokens as f64) / 1_000_000.0;
        return format!("{m:.1}M");
    }
    if tokens < 1_000 {
        return tokens.to_string();
    }
    let k = (tokens as f64) / 1_000.0;
    if tokens.is_multiple_of(1_000) || (k - k.round()).abs() < 0.05 {
        format!("{:.0}k", k.round())
    } else {
        format!("{k:.1}k")
    }
}

/// Isolated reactive state for the AI Assistant drawer (`Chat | Playbooks | Settings`).
///
/// Kept completely separate from `AppState` so token streaming, elapsed timers, and draft edits
/// never invalidate 3D viewport or inspector subscribers.
#[derive(Debug, Clone)]
pub struct AssistantUiState {
    /// Whether the Assistant drawer/popup is open.
    pub open: bool,
    /// Whether the Assistant renders as a floating/draggable overlay (`true`) or docked (`false`).
    pub floating: bool,
    /// Whether the Assistant is currently detached into a separate OS window.
    pub detached: bool,
    /// Loopback AXP endpoint URL when detached (`http://127.0.0.1:<port>`).
    pub detached_endpoint: Option<String>,
    /// Active Assistant tab (`Chat`, `Playbooks`, or `Settings`).
    pub active_tab: AssistantTab,
    /// Current draft prompt text inside the composer input box.
    pub prompt_input: String,
    /// Ordered conversation and diagnostic transcript.
    pub messages: Vec<AssistantMessage>,
    /// Incremental reply text accumulated during an active streaming turn.
    pub streaming_buffer: String,
    /// Live tool-call trace pills emitted during an in-flight turn.
    pub active_tool_traces: Vec<ToolTraceEntry>,
    /// Plain-language live status ticker shown while a turn is active.
    pub live_status_label: Option<String>,
    /// Elapsed wall-clock seconds for the current in-flight turn.
    pub elapsed_secs: u64,
    /// `true` while an asynchronous LLM/AXP turn is streaming.
    pub is_streaming: bool,
    /// Cooperative cancellation flag shared with the running `AssistantHarness::chat_turn` task.
    pub cancel_flag: Arc<AtomicBool>,
    /// Attached `@mention` context chips included in the next prompt turn.
    pub mentions: Vec<ContextMention>,
    /// Active BYOK OpenAI-compatible LLM provider configuration.
    pub llm_config: LlmConfig,
    /// Latest connection probe status summary displayed in Settings, if any.
    pub connection_status: Option<String>,
    /// Latest token budget utilization snapshot reported by [`AssistantHarness`].
    pub context_budget: Option<ContextBudgetStatus>,
    /// Latest optimistic-concurrency revision conflict message surfaced to the user, if any.
    pub last_revision_conflict: Option<String>,
    /// Floating/docked popup rectangle and edge anchoring state.
    pub popup_rect: PopupRect,
    /// Active sidebar entity being dragged onto the Assistant drop zone, if any.
    pub sidebar_drag_item: Option<SidebarDragItem>,
    /// Active pointer drag/resize interaction state for the floating popup, if any.
    pub drag_state: Option<PopupDragState>,
    /// Submitted prompt history for Up/Down recall.
    pub prompt_history: Vec<String>,
    /// Active index into `prompt_history` while recalling (`None` = live draft).
    pub prompt_history_idx: Option<usize>,
    /// Preserved unsent draft saved when entering `prompt_history` recall.
    pub unsent_draft: String,
    /// Inline feedback banner `(is_error, message)` in the Settings tab.
    pub settings_feedback: Option<(bool, String)>,
    /// Compact feedback banner after manual/automatic context compaction, if any.
    pub compact_note: Option<String>,
    /// `true` while an asynchronous endpoint connection probe is running.
    pub is_testing_connection: bool,
    /// `true` while manual context compaction is running.
    pub is_compacting: bool,
    /// Shared persistent `AecAxpHost` + `AssistantHarness` runtime across multi-turn chats.
    pub runtime: Arc<tokio::sync::Mutex<Option<PersistentAssistantRuntime>>>,
}

impl Default for AssistantUiState {
    fn default() -> Self {
        Self::from_llm_config(LlmConfig::from_env())
    }
}

impl AssistantUiState {
    /// Creates an [`AssistantUiState`] initialized with `llm_config`.
    #[must_use]
    pub fn from_llm_config(llm_config: LlmConfig) -> Self {
        let context_budget = Some(ContextBudgetStatus {
            used_tokens: 0,
            limit_tokens: llm_config
                .context_limit_tokens
                .max(MIN_CONTEXT_WINDOW_TOKENS),
            percent: 0,
            compacted_count: 0,
        });
        Self {
            open: false,
            floating: true,
            detached: false,
            detached_endpoint: None,
            active_tab: AssistantTab::Chat,
            prompt_input: String::new(),
            messages: Vec::new(),
            streaming_buffer: String::new(),
            active_tool_traces: Vec::new(),
            live_status_label: None,
            elapsed_secs: 0,
            is_streaming: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            mentions: Vec::new(),
            llm_config,
            connection_status: None,
            context_budget,
            last_revision_conflict: None,
            popup_rect: PopupRect::default(),
            sidebar_drag_item: None,
            drag_state: None,
            prompt_history: Vec::new(),
            prompt_history_idx: None,
            unsent_draft: String::new(),
            settings_feedback: None,
            compact_note: None,
            is_testing_connection: false,
            is_compacting: false,
            runtime: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    /// Creates an [`AssistantUiState`] loading persisted config from
    /// [`default_llm_config_path`] when available and falling back to [`LlmConfig::from_env`].
    #[must_use]
    pub fn with_persisted_config() -> Self {
        let path = default_llm_config_path();
        let config = if path.exists() {
            LlmConfig::load_from_disk(&path).unwrap_or_else(|_| LlmConfig::from_env())
        } else {
            LlmConfig::from_env()
        };
        Self::from_llm_config(config)
    }

    /// Persists [`Self::llm_config`] atomically to [`default_llm_config_path`] (`0600` on Unix).
    ///
    /// # Errors
    ///
    /// Returns [`AppError::AecrAxp`] if validation or atomic disk persistence fails.
    pub fn save_llm_config(&self) -> Result<(), AppError> {
        let path = default_llm_config_path();
        Ok(self.llm_config.save_to_disk(&path)?)
    }

    /// Toggles [`Self::open`] without clearing conversation history or in-flight state.
    pub fn toggle_open(&mut self) {
        self.open = !self.open;
    }

    /// Explicitly sets [`Self::open`].
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Resets [`Self::popup_rect`] to its default bottom-right docked layout.
    pub fn reset_popup_rect(&mut self) {
        self.popup_rect = PopupRect::default();
        self.floating = true;
    }

    /// Attaches a [`ContextMention`] chip if no chip with the same `token` is already attached.
    pub fn attach_mention(&mut self, mention: ContextMention) {
        if !self.mentions.iter().any(|m| m.token == mention.token) {
            self.mentions.push(mention);
        }
    }

    /// Attaches a dragged or selected [`SidebarDragItem`] as an `@mention` chip, opens the
    /// Assistant on [`AssistantTab::Chat`], clears `sidebar_drag_item`, and returns the token.
    pub fn attach_sidebar_drag_item(&mut self, item: SidebarDragItem) -> String {
        let mention = item.into_context_mention();
        let token = mention.token.clone();
        self.attach_mention(mention);
        self.open = true;
        self.active_tab = AssistantTab::Chat;
        self.sidebar_drag_item = None;
        token
    }

    /// Removes any attached `@mention` chip matching `token`.
    pub fn remove_mention(&mut self, token: &str) {
        self.mentions.retain(|m| m.token != token);
    }

    /// Clears all attached `@mention` chips.
    pub fn clear_mentions(&mut self) {
        self.mentions.clear();
    }

    /// Clears the active UI conversation transcript and resets transient streaming/conflict state.
    pub fn reset_thread_ui(&mut self) {
        self.cancel_streaming();
        self.messages.clear();
        self.streaming_buffer.clear();
        self.active_tool_traces.clear();
        self.live_status_label = None;
        self.elapsed_secs = 0;
        self.is_streaming = false;
        self.mentions.clear();
        self.last_revision_conflict = None;
        self.compact_note = None;
        self.context_budget = Some(ContextBudgetStatus {
            used_tokens: 0,
            limit_tokens: self
                .llm_config
                .context_limit_tokens
                .max(MIN_CONTEXT_WINDOW_TOKENS),
            percent: 0,
            compacted_count: 0,
        });
    }

    /// Signals cooperative cancellation to the currently running turn.
    pub fn cancel_streaming(&self) {
        self.cancel_flag.store(true, Ordering::Release);
    }

    /// Resets streaming state for the start of a new turn.
    pub fn begin_streaming(&mut self) {
        self.cancel_flag.store(false, Ordering::Release);
        self.is_streaming = true;
        self.elapsed_secs = 0;
        self.streaming_buffer.clear();
        self.active_tool_traces.clear();
        self.live_status_label = Some("Thinking...".to_owned());
        self.last_revision_conflict = None;
    }

    /// Appends an incremental UTF-8 token delta into [`Self::streaming_buffer`].
    pub fn append_stream_delta(&mut self, delta: &str) {
        self.streaming_buffer.push_str(delta);
    }

    /// Completes the active streaming turn, clears transient buffers, and appends `message`.
    pub fn finish_streaming(&mut self, message: AssistantMessage) {
        self.is_streaming = false;
        self.streaming_buffer.clear();
        self.active_tool_traces.clear();
        self.live_status_label = None;
        self.messages.push(message);
    }

    /// Records a surfaced revision-conflict warning string.
    pub fn record_revision_conflict(&mut self, detail: impl Into<String>) {
        self.last_revision_conflict = Some(detail.into());
    }

    /// Clears any active revision-conflict notice.
    pub fn clear_revision_conflict(&mut self) {
        self.last_revision_conflict = None;
    }

    /// Returns the most recent non-user Assistant reply text, if present.
    #[must_use]
    pub fn last_assistant_reply(&self) -> Option<&str> {
        self.messages
            .iter()
            .rev()
            .find(|m| matches!(m.role, AssistantRole::Assistant))
            .map(|m| m.text.as_str())
    }

    /// Pushes a submitted prompt onto [`Self::prompt_history`] (deduplicating consecutive repeats)
    /// and resets history recall state.
    pub fn push_prompt_history(&mut self, prompt: impl Into<String>) {
        let prompt = prompt.into();
        let trimmed = prompt.trim();
        if !trimmed.is_empty()
            && self
                .prompt_history
                .last()
                .is_none_or(|prev| prev != trimmed)
        {
            let entry = if trimmed.len() == prompt.len() {
                prompt
            } else {
                trimmed.to_owned()
            };
            self.prompt_history.push(entry);
        }
        self.prompt_history_idx = None;
        self.unsent_draft.clear();
    }

    /// Steps backward in [`Self::prompt_history`] while recalling previous prompts.
    pub fn recall_prev_prompt(&mut self) {
        if self.prompt_history.is_empty() {
            return;
        }
        let next_idx = match self.prompt_history_idx {
            None => {
                self.unsent_draft = self.prompt_input.clone();
                self.prompt_history.len().saturating_sub(1)
            }
            Some(0) => 0,
            Some(idx) => idx.saturating_sub(1),
        };
        self.prompt_history_idx = Some(next_idx);
        if let Some(entry) = self.prompt_history.get(next_idx) {
            self.prompt_input = entry.clone();
        }
    }

    /// Steps forward in [`Self::prompt_history`], restoring [`Self::unsent_draft`] past the end.
    pub fn recall_next_prompt(&mut self) {
        let Some(idx) = self.prompt_history_idx else {
            return;
        };
        if idx + 1 < self.prompt_history.len() {
            let next_idx = idx + 1;
            self.prompt_history_idx = Some(next_idx);
            if let Some(entry) = self.prompt_history.get(next_idx) {
                self.prompt_input = entry.clone();
            }
        } else {
            self.prompt_history_idx = None;
            self.prompt_input = std::mem::take(&mut self.unsent_draft);
        }
    }

    /// Formats the compact live context meter label (for example `"4.2k / 32k · 13%"`).
    #[must_use]
    pub fn context_meter_label(&self) -> String {
        let (used, limit, pct) = self.budget_tuple();
        format!(
            "{} / {} · {}%",
            format_token_count(used),
            format_token_count(limit),
            pct
        )
    }

    /// Formats the ultra-compact composer token meter (for example `"1.2k / 32k"`).
    #[must_use]
    pub fn context_meter_compact(&self) -> String {
        let (used, limit, _) = self.budget_tuple();
        format!(
            "{} / {}",
            format_token_count(used),
            format_token_count(limit)
        )
    }

    fn budget_tuple(&self) -> (usize, usize, usize) {
        match self.context_budget {
            Some(budget) => (
                budget.used_tokens,
                budget.limit_tokens.max(MIN_CONTEXT_WINDOW_TOKENS),
                budget.percent.min(100),
            ),
            None => (
                0,
                self.llm_config
                    .context_limit_tokens
                    .max(MIN_CONTEXT_WINDOW_TOKENS),
                0,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use aecr_axp::{BimSessionEngine, now_unix_ms};

    use super::{
        AssistantMessage, AssistantRole, AssistantTab, AssistantUiState, ContextMention,
        PersistentAssistantRuntime, PopupRect, SidebarDragItem, format_token_count,
        shared_axp_tokio_rt,
    };
    use crate::error::AppError;

    #[test]
    fn assistant_ui_state_mentions_streaming_and_history_work_without_app_state() {
        let mut ui = AssistantUiState::default();
        assert!(!ui.open);
        assert_eq!(ui.active_tab, AssistantTab::Chat);
        assert!(!ui.is_streaming);

        let token = ui.attach_sidebar_drag_item(SidebarDragItem::Element {
            name: "Column C-204".to_owned(),
            node_id: 14,
        });
        assert_eq!(token, "@element:Column_C-204#14");
        assert!(ui.open);
        assert_eq!(ui.mentions.len(), 1);
        ui.attach_mention(ContextMention::topic(
            "@element:Column_C-204#14",
            "Column C-204 (#14)",
        ));
        assert_eq!(ui.mentions.len(), 1);

        ui.begin_streaming();
        assert!(ui.is_streaming);
        ui.append_stream_delta("Checked ");
        ui.append_stream_delta("Column C-204.");
        assert_eq!(ui.streaming_buffer, "Checked Column C-204.");
        ui.cancel_streaming();
        assert!(ui.cancel_flag.load(Ordering::Acquire));

        ui.finish_streaming(AssistantMessage::assistant(
            "Checked Column C-204.",
            Vec::new(),
            Some(420),
        ));
        assert!(!ui.is_streaming);
        assert!(ui.streaming_buffer.is_empty());
        assert_eq!(ui.last_assistant_reply(), Some("Checked Column C-204."));
        assert_eq!(ui.messages[0].role, AssistantRole::Assistant);

        ui.push_prompt_history("check clashes");
        ui.push_prompt_history("check boq");
        ui.prompt_input = "draft".to_owned();
        ui.recall_prev_prompt();
        assert_eq!(ui.prompt_input, "check boq");
        ui.recall_prev_prompt();
        assert_eq!(ui.prompt_input, "check clashes");
        ui.recall_next_prompt();
        assert_eq!(ui.prompt_input, "check boq");
        ui.recall_next_prompt();
        assert_eq!(ui.prompt_input, "draft");
    }

    #[test]
    fn popup_rect_clamps_within_viewport_bounds_and_formats_tokens() {
        let mut rect = PopupRect {
            x: 2000.0,
            y: -50.0,
            width: 900.0,
            height: 120.0,
            docked_right: false,
        };
        rect.clamp_to_viewport(900.0, 700.0);
        assert!((rect.width - 640.0).abs() < 1e-6);
        assert!((rect.height - 360.0).abs() < 1e-6);
        assert!(rect.x <= 900.0 - 640.0 - 8.0 + 1e-6);
        assert!((rect.y - 8.0).abs() < 1e-6);

        assert_eq!(format_token_count(512), "512");
        assert_eq!(format_token_count(4200), "4.2k");
        assert_eq!(format_token_count(32000), "32k");
    }

    #[test]
    fn persistent_assistant_runtime_persists_and_reloads_via_rkyv() -> Result<(), AppError> {
        let dir = std::env::temp_dir().join(format!(
            "aec_studio_assistant_rt_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::create_dir_all(&dir)?;
        let session_path = dir.join("sessions").join("default.rkyv");
        let engine = Arc::new(BimSessionEngine::new_seeded_demo());

        let _rt = shared_axp_tokio_rt()?;
        let mut runtime =
            PersistentAssistantRuntime::open(Arc::clone(&engine), &dir, &session_path)?;
        assert!(!runtime.session_id.is_empty());
        runtime.harness.push_turn("user", "Inspect Column C-204");
        runtime
            .harness
            .push_turn("assistant", "Column C-204 is 400x400 mm.");
        runtime.save_rkyv()?;
        assert!(session_path.exists());

        let reloaded = PersistentAssistantRuntime::open(engine, &dir, &session_path)?;
        assert_eq!(reloaded.harness.turns.len(), 2);
        assert_eq!(reloaded.harness.turns[0].content, "Inspect Column C-204");
        assert_eq!(
            reloaded.harness.turns[1].content,
            "Column C-204 is 400x400 mm."
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
