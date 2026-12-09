//! Floating, draggable, resizable, docked, and detachable AI Assistant UI backed by
//! `aecr_axp` (`BimSessionEngine`, `AecAxpHost`, `AssistantHarness`, and `ActivityBus`).

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use aecr::coordination::ClashStatus;
use aecr_ai::DiffReviewStatus;
use aecr_axp::{
    ActivityPhase, ActorKind, AssistantStreamEvent, BimSessionEngine, CompactionReport,
    ContextBudgetStatus, LlmConfig, LlmProviderPreset, LoopbackServerHandle, ModelAuditReport,
    RedactedSecret, run_full_model_audit, serve_loopback_axp, test_connection, validate_base_url,
};
use aecr_cost::format_minor_units;
use aecr_pig::NodePayload;
use dioxus_native::prelude::dioxus_html::input_data::keyboard_types::{Key as KbKey, NamedKey};
use dioxus_native::prelude::*;
use dioxus_native::winit::window::Window;

use crate::assistant_state::{
    AssistantMessage, AssistantRole, AssistantTab, AssistantUiState, ContextMention,
    PersistentAssistantRuntime, PopupDragMode, PopupDragState, ToolTraceEntry, format_token_count,
    shared_axp_tokio_rt,
};
use crate::automation::sync_automation_snapshots;
use crate::components::markdown::render_markdown_blocks;
use crate::components::model_views::{PlanSheet2DView, ScheduleView};
use crate::state::{AppState, StudioView};
use crate::viewport_bridge::{SharedViewportBridge, new_shared_bridge, sync_bridge};

const TOKENS_CSS: &str = include_str!("../../assets/tokens.css");
const LAYOUT_CSS: &str = include_str!("../../assets/layout.css");
const THEME_CSS: &str = include_str!("../../assets/theme.css");

const TOKEN_COALESCE_MS: u64 = 33;
const MIN_CONTEXT_WINDOW_TOKENS: usize = 4_096;
const COMPOSER_PLACEHOLDER: &str = "Ask about this model or type @ for context…";

const MENTION_TOPICS: [(&str, &str); 8] = [
    ("@selection", "Active Selection"),
    ("@level", "Active Level"),
    ("@clash", "Clash Coordination"),
    ("@verification", "Verification Checks"),
    ("@boq", "5D Cost BOQ"),
    ("@schedule", "4D TimeLiner Schedule"),
    ("@thermal", "Thermal OTTV/RTTV"),
    ("@sewerage", "Sanitary Sewerage"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssistantSurfaceMode {
    Floating,
    Docked,
    Detached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AecPlaybookKind {
    FullCodeAndClashAudit,
    LevelBoqAndCostDelta,
    SewerageAndThermalCheck,
    CriticalPath4DReview,
    VisualPlanAudit,
}

impl AecPlaybookKind {
    const ALL: [Self; 5] = [
        Self::FullCodeAndClashAudit,
        Self::LevelBoqAndCostDelta,
        Self::SewerageAndThermalCheck,
        Self::CriticalPath4DReview,
        Self::VisualPlanAudit,
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::FullCodeAndClashAudit => "Full Code & Clash Audit",
            Self::LevelBoqAndCostDelta => "Level BOQ & Cost Delta",
            Self::SewerageAndThermalCheck => "Sanitary Sewerage & Thermal Check",
            Self::CriticalPath4DReview => "4D Critical Path Review",
            Self::VisualPlanAudit => "Visual Plan Audit",
        }
    }

    const fn subtitle(self) -> &'static str {
        match self {
            Self::FullCodeAndClashAudit => {
                "Deterministic 5-auditor inspection across verification, clashes, code, drawings, and hygiene"
            }
            Self::LevelBoqAndCostDelta => {
                "5D Bill of Quantities takeoff, material rates, and staged Spatial Diff cost impact"
            }
            Self::SewerageAndThermalCheck => {
                "EN 752 / MSIG sanitary sewerage hydraulics and facade OTTV/RTTV heat-gain check"
            }
            Self::CriticalPath4DReview => {
                "TimeLiner 4D critical path activities, milestone float, and cumulative S-curve status"
            }
            Self::VisualPlanAudit => {
                "Render the active floor plan and audit grids, member tags, and headroom clearances"
            }
        }
    }

    const fn prompt(self) -> &'static str {
        match self {
            Self::FullCodeAndClashAudit => {
                "Run a full BIM verification, clash coordination, building-code, drawing readiness, and model hygiene audit. Summarize findings in a structured table."
            }
            Self::LevelBoqAndCostDelta => {
                "Summarize the 5D Bill of Quantities for the active level and analyze the cost and node delta of any staged Spatial Diff proposals."
            }
            Self::SewerageAndThermalCheck => {
                "Run sanitary sewerage hydraulic checks and facade thermal OTTV/RTTV summary. Report peak facade heat gain and any failing pipe criteria."
            }
            Self::CriticalPath4DReview => {
                "Inspect the 4D TimeLiner critical path schedule, active day progress, and cumulative cost S-curve."
            }
            Self::VisualPlanAudit => {
                "Render the current floor plan view and audit grid alignment, element naming, and clearances."
            }
        }
    }
}

fn preset_display_label(preset: LlmProviderPreset) -> &'static str {
    match preset {
        LlmProviderPreset::BlazrLocal => "Blazr Local",
        LlmProviderPreset::OllamaLocal => "Ollama Local",
        LlmProviderPreset::OllamaCloud => "Ollama Cloud",
        LlmProviderPreset::OpenAi => "OpenAI",
        LlmProviderPreset::Custom => "Custom",
    }
}

/// Maps an internal AXP tool or worker identifier to a short, plain-language activity label.
pub(crate) fn friendly_tool_label(tool: &str) -> &'static str {
    let trimmed = tool.trim();
    let normalized = trimmed.strip_prefix("run_tool:").unwrap_or(trimmed);
    if normalized.starts_with("Worker:")
        || normalized.starts_with("delegate_worker:")
        || normalized == "Worker"
    {
        return "Running specialist worker";
    }
    match normalized {
        "aec.query_elements" | "aec.get_element_details" => "Inspecting BIM model",
        "aec.get_failing_verifications" => "Checking verification status",
        "aec.get_cost_summary" => "Calculating 5D BOQ",
        "aec.list_clashes" => "Checking clash coordination",
        "aec.get_timeliner_status" => "Checking 4D schedule",
        "aec.get_thermal_summary" => "Checking thermal envelope",
        "aec.lookup_material" => "Looking up material",
        "aec.analyze_sewerage" => "Checking sanitary sewerage",
        "aec.export_boq_csv" => "Exporting BOQ CSV",
        "aec.propose_add_wall" | "aec.propose_resize_member" | "aec.propose_add_beam" => {
            "Staging Spatial Diff"
        }
        "aec.stage_spatial_diff_commit" => "Committing Spatial Diff",
        "aec.render_plan_view" | "aec.render_still" => "Rendering visual check",
        "aec.batch_mutate" | "aec.place_family" => "Updating BIM elements",
        "aec.audit_model" => "Auditing BIM model",
        "aec.set_camera" => "Adjusting camera view",
        "aec.undo" | "aec.redo" => "Stepping undo history",
        "aec.list_workspace_files" => "Checking workspace files",
        "read_state" | "find_tools" | "inspect_tools" | "read_artifact" => "Checking project state",
        _ => "Working on task",
    }
}

/// Formats an API key as a write-only masked preview showing only bullets and the last 4 chars.
pub(crate) fn mask_api_key_write_only(key: Option<&str>, key_from_env: bool) -> String {
    if let Some(raw) = key {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let mut rev = trimmed.char_indices().rev();
            if let (Some((tail_start, _)), Some(_)) = (rev.nth(3), rev.next())
                && let Some(tail) = trimmed.get(tail_start..)
            {
                return format!("••••••••••••{tail}");
            }
            return "••••••••••••".to_owned();
        }
    }
    if key_from_env {
        "•••••••••••• (env)".to_owned()
    } else {
        "(not set)".to_owned()
    }
}

/// Floating, draggable, resizable, docked, or detachable AI Assistant overlay.
#[component]
pub fn AssistantDrawer(#[props(default = false)] docked: bool) -> Element {
    if docked {
        return rsx! {
            AssistantSurface { mode: AssistantSurfaceMode::Docked }
        };
    }

    let mut assistant = use_context::<Signal<AssistantUiState>>();
    let (is_open, dragging_item) = {
        let ui = assistant.read();
        (ui.open, ui.sidebar_drag_item.clone())
    };
    if !is_open {
        if let Some(item) = dragging_item {
            let label = item.display_label();
            return rsx! {
                div {
                    class: "assistant-drop-target dragging assistant-closed-drop-zone",
                    onmouseup: move |evt| {
                        evt.stop_propagation();
                        let dragged = assistant.peek().sidebar_drag_item.clone();
                        if let Some(dragged) = dragged {
                            let _ = assistant.write().attach_sidebar_drag_item(dragged);
                        }
                    },
                    div { class: "assistant-drop-banner-title", "Drop to reference in Assistant" }
                    div { class: "assistant-drop-banner-sub", "{label}" }
                }
            };
        }
        return rsx! {};
    }

    rsx! {
        AssistantSurface { mode: AssistantSurfaceMode::Floating }
    }
}

/// Secondary native window target spawned over loopback AXP without duplicating 3D GPU VRAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetachedWindowMode {
    /// Detached AI Assistant window (`--assistant-window`).
    Assistant,
    /// Detached 2D Architectural Plan Sheet window (`--plan-window`).
    Plan,
    /// Detached Live Element Schedule window (`--schedule-window`).
    Schedule,
}

impl DetachedWindowMode {
    /// CLI launch flag passed to the secondary `aec-studio` process.
    #[must_use]
    pub const fn cli_flag(self) -> &'static str {
        match self {
            Self::Assistant => "--assistant-window",
            Self::Plan => "--plan-window",
            Self::Schedule => "--schedule-window",
        }
    }

    /// Human-readable status label for this detached window kind.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Assistant => "AI Assistant",
            Self::Plan => "2D Plan Sheet",
            Self::Schedule => "Element Schedule",
        }
    }
}

/// Props for [`DetachedPlanRoot`] launched via `aec-studio --plan-window`.
#[derive(Props, Clone, PartialEq, Eq)]
pub struct DetachedPlanProps {
    /// Optional loopback AXP endpoint URL (`http://127.0.0.1:<port>`).
    pub endpoint: Option<String>,
}

/// Standalone native OS window root for a detached 2D Plan Sheet (`AEC Studio — 2D Plan Sheet`).
#[component]
pub fn DetachedPlanRoot(props: DetachedPlanProps) -> Element {
    let endpoint_label = props
        .endpoint
        .clone()
        .unwrap_or_else(|| "standalone".to_owned());
    let app_init = use_hook(|| {
        AppState::with_rich_demo_scene()
            .map(|mut s| {
                s.set_studio_view(StudioView::PlanSheet2D);
                s.status_message = format!("Detached 2D Plan Sheet ({endpoint_label})");
                s
            })
            .map_err(|e| e.to_string())
    });
    let initial_app = match app_init {
        Ok(s) => s,
        Err(err) => {
            return rsx! {
                style { "{TOKENS_CSS}" }
                style { "{LAYOUT_CSS}" }
                style { "{THEME_CSS}" }
                if let Some(ref css) = crate::fonts::font_override_css() {
                    style { "{css}" }
                }
                div { class: "assistant-detached-shell", "data-theme": "dark",
                    div { class: "empty-hint", "Failed to initialize Plan window: {err}" }
                }
            };
        }
    };

    let app_state = use_context_provider(|| Signal::new(initial_app));
    let _bridge: CopyValue<SharedViewportBridge> = use_context_provider(|| {
        let snapshot = app_state.peek();
        CopyValue::new(new_shared_bridge(&snapshot))
    });
    let theme_attr = app_state.read().theme.as_attr();

    rsx! {
        style { "{TOKENS_CSS}" }
        style { "{LAYOUT_CSS}" }
        style { "{THEME_CSS}" }
        if let Some(ref css) = crate::fonts::font_override_css() {
            style { "{css}" }
        }
        div {
            class: "assistant-detached-shell",
            "data-theme": "{theme_attr}",
            PlanSheet2DView {}
        }
    }
}

/// Props for [`DetachedScheduleRoot`] launched via `aec-studio --schedule-window`.
#[derive(Props, Clone, PartialEq, Eq)]
pub struct DetachedScheduleProps {
    /// Optional loopback AXP endpoint URL (`http://127.0.0.1:<port>`).
    pub endpoint: Option<String>,
}

/// Standalone native OS window root for a detached Schedule (`AEC Studio — Element Schedule`).
#[component]
pub fn DetachedScheduleRoot(props: DetachedScheduleProps) -> Element {
    let endpoint_label = props
        .endpoint
        .clone()
        .unwrap_or_else(|| "standalone".to_owned());
    let app_init = use_hook(|| {
        AppState::with_rich_demo_scene()
            .map(|mut s| {
                s.set_studio_view(StudioView::Schedule);
                s.status_message = format!("Detached Element Schedule ({endpoint_label})");
                s
            })
            .map_err(|e| e.to_string())
    });
    let initial_app = match app_init {
        Ok(s) => s,
        Err(err) => {
            return rsx! {
                style { "{TOKENS_CSS}" }
                style { "{LAYOUT_CSS}" }
                style { "{THEME_CSS}" }
                if let Some(ref css) = crate::fonts::font_override_css() {
                    style { "{css}" }
                }
                div { class: "assistant-detached-shell", "data-theme": "dark",
                    div { class: "empty-hint", "Failed to initialize Schedule window: {err}" }
                }
            };
        }
    };

    let app_state = use_context_provider(|| Signal::new(initial_app));
    let _bridge: CopyValue<SharedViewportBridge> = use_context_provider(|| {
        let snapshot = app_state.peek();
        CopyValue::new(new_shared_bridge(&snapshot))
    });
    let theme_attr = app_state.read().theme.as_attr();

    rsx! {
        style { "{TOKENS_CSS}" }
        style { "{LAYOUT_CSS}" }
        style { "{THEME_CSS}" }
        if let Some(ref css) = crate::fonts::font_override_css() {
            style { "{css}" }
        }
        div {
            class: "assistant-detached-shell",
            "data-theme": "{theme_attr}",
            ScheduleView {}
        }
    }
}

/// Props for [`DetachedAssistantRoot`] launched via `aec-studio --assistant-window`.
#[derive(Props, Clone, PartialEq, Eq)]
pub struct DetachedAssistantProps {
    /// Optional loopback AXP endpoint URL (`http://127.0.0.1:<port>`).
    pub endpoint: Option<String>,
}

/// Standalone native OS window root for the detached AI Assistant (`AEC Studio — AI Assistant`).
#[component]
pub fn DetachedAssistantRoot(props: DetachedAssistantProps) -> Element {
    let endpoint = props.endpoint.clone();
    let app_init = use_hook(|| AppState::with_rich_demo_scene().map_err(|e| e.to_string()));
    let initial_app = match app_init {
        Ok(s) => s,
        Err(err) => {
            return rsx! {
                style { "{TOKENS_CSS}" }
                style { "{LAYOUT_CSS}" }
                style { "{THEME_CSS}" }
                if let Some(ref css) = crate::fonts::font_override_css() {
                    style { "{css}" }
                }
                div { class: "assistant-detached-shell", "data-theme": "dark",
                    div { class: "empty-hint", "Failed to initialize Assistant window: {err}" }
                }
            };
        }
    };

    let app_state = use_context_provider(|| Signal::new(initial_app));
    let _assistant = use_context_provider(move || {
        let mut ui = AssistantUiState::with_persisted_config();
        ui.open = true;
        ui.floating = false;
        ui.detached = true;
        ui.detached_endpoint = endpoint;
        Signal::new(ui)
    });
    let _bridge: CopyValue<SharedViewportBridge> = use_context_provider(|| {
        let snapshot = app_state.peek();
        CopyValue::new(new_shared_bridge(&snapshot))
    });
    let _popup_drag: Signal<Option<PopupDragState>> = use_context_provider(|| Signal::new(None));

    let theme_attr = app_state.read().theme.as_attr();

    rsx! {
        style { "{TOKENS_CSS}" }
        style { "{LAYOUT_CSS}" }
        style { "{THEME_CSS}" }
        if let Some(ref css) = crate::fonts::font_override_css() {
            style { "{css}" }
        }
        div {
            class: "assistant-detached-shell",
            "data-theme": "{theme_attr}",
            AssistantSurface { mode: AssistantSurfaceMode::Detached }
        }
    }
}

#[derive(Props, Clone, PartialEq, Eq)]
struct AssistantSurfaceProps {
    mode: AssistantSurfaceMode,
}

#[component]
fn AssistantSurface(props: AssistantSurfaceProps) -> Element {
    let mut app_state = use_context::<Signal<AppState>>();
    let mut assistant = use_context::<Signal<AssistantUiState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let popup_drag = try_consume_context::<Signal<Option<PopupDragState>>>();

    let mut mention_picker_open = use_signal(|| false);
    let mut api_key_editing = use_signal(|| false);
    let mut api_key_draft = use_signal(String::new);
    let mut context_limit_draft = use_signal(String::new);

    let (
        groups,
        selection_chip,
        active_item_label,
        level_chip,
        clash_chip,
        rev_chip,
        viewport_size,
    ) = {
        let app = app_state.read();
        let selected_node = app
            .primary_selected()
            .and_then(|id| app.bus.graph().get(id));
        let (sel_chip, active_item) = match selected_node {
            Some(node) => {
                let short_name = node
                    .name
                    .strip_prefix("Column ")
                    .or_else(|| node.name.strip_prefix("Beam "))
                    .unwrap_or(&node.name);
                let chip = match &node.payload {
                    NodePayload::BoxSolid { size, .. } => {
                        let w_mm = (size[0] * 1000.0).round() as i64;
                        let d_mm = (size[1] * 1000.0).round() as i64;
                        format!("{short_name} · {w_mm}×{d_mm}")
                    }
                    _ => short_name.to_owned(),
                };
                (chip, short_name.to_owned())
            }
            None => ("No selection".to_owned(), app.placement_level_name.clone()),
        };

        let lvl_chip = format_level_chip(&app);

        let open_clashes = app
            .clash_session
            .clashes()
            .iter()
            .filter(|c| matches!(c.status, ClashStatus::Active))
            .count();
        let total_clashes = app.clash_session.clashes().len();
        let clash_count = if open_clashes > 0 {
            open_clashes
        } else {
            total_clashes
        };
        let cl_chip = if clash_count == 1 {
            "1 Clash".to_owned()
        } else {
            format!("{clash_count} Clashes")
        };

        let rev = app.bus.graph().revision().0;
        let elem_count = app.bus.graph().nodes().len();
        let r_chip = format!("Rev {rev} · {elem_count} elem");

        (
            app.diff_session.groups().to_vec(),
            sel_chip,
            active_item,
            lvl_chip,
            cl_chip,
            r_chip,
            app.viewport_size,
        )
    };

    let ui = assistant.read().clone();
    let has_accepted = groups
        .iter()
        .any(|g| g.status == DiffReviewStatus::Accepted);

    let mut clamped_rect = ui.popup_rect;
    clamped_rect.clamp_to_viewport(viewport_size.0 as f32, viewport_size.1 as f32);

    let is_detached = matches!(props.mode, AssistantSurfaceMode::Detached);
    let is_docked = matches!(props.mode, AssistantSurfaceMode::Docked);
    let is_floating = matches!(props.mode, AssistantSurfaceMode::Floating);
    let is_dragging_sidebar = ui.sidebar_drag_item.is_some();

    let container_class = match (props.mode, is_dragging_sidebar) {
        (AssistantSurfaceMode::Detached, true) => {
            "assistant-popup is-detached assistant-drop-target dragging"
        }
        (AssistantSurfaceMode::Detached, false) => {
            "assistant-popup is-detached assistant-drop-target"
        }
        (AssistantSurfaceMode::Docked, true) => {
            "assistant-popup is-docked assistant-drop-target dragging"
        }
        (AssistantSurfaceMode::Docked, false) => "assistant-popup is-docked assistant-drop-target",
        (AssistantSurfaceMode::Floating, true) => "assistant-popup assistant-drop-target dragging",
        (AssistantSurfaceMode::Floating, false) => "assistant-popup assistant-drop-target",
    };

    let container_style = if !is_floating {
        String::new()
    } else if clamped_rect.docked_right {
        format!(
            "right: 12px; top: {:.0}px; width: {:.0}px; height: {:.0}px;",
            clamped_rect.y, clamped_rect.width, clamped_rect.height
        )
    } else {
        format!(
            "left: {:.0}px; top: {:.0}px; width: {:.0}px; height: {:.0}px;",
            clamped_rect.x, clamped_rect.y, clamped_rect.width, clamped_rect.height
        )
    };

    let context_pct = ui.context_budget.map_or(0, |b| b.percent.min(100));
    let context_compacted = ui.context_budget.map_or(0, |b| b.compacted_count);
    let context_meter_text = ui.context_meter_compact();
    let context_meter_full = ui.context_meter_label();
    let context_meter_class = if context_pct >= 80 {
        "assistant-composer-meter tabular-nums is-high"
    } else if context_pct >= 65 {
        "assistant-composer-meter tabular-nums is-warn"
    } else {
        "assistant-composer-meter tabular-nums"
    };

    let picker_open = *mention_picker_open.read();
    let key_editing = *api_key_editing.read();
    let key_draft_val = api_key_draft.read().clone();
    let limit_draft_val = context_limit_draft.read().clone();
    let active_preset = ui.llm_config.preset;
    let key_from_env = ui.llm_config.api_key_from_env;
    let masked_key = mask_api_key_write_only(
        ui.llm_config.api_key.as_ref().map(RedactedSecret::expose),
        key_from_env,
    );

    rsx! {
        aside {
            class: "{container_class}",
            style: "{container_style}",
            onmousedown: move |evt| {
                evt.stop_propagation();
            },
            onmouseup: move |evt| {
                let dragged = assistant.peek().sidebar_drag_item.clone();
                if let Some(dragged) = dragged {
                    evt.stop_propagation();
                    let _ = assistant.write().attach_sidebar_drag_item(dragged);
                }
            },

            // Compact Titlebar: Spark + Assistant + Segmented Tabs | + ↗ ×
            div {
                class: "assistant-titlebar",
                onmousedown: move |evt| {
                    if !is_floating {
                        return;
                    }
                    evt.stop_propagation();
                    let coords = evt.client_coordinates();
                    begin_popup_drag(
                        assistant,
                        popup_drag,
                        PopupDragMode::Move,
                        coords.x as f32,
                        coords.y as f32,
                    );
                },
                ondoubleclick: move |_| {
                    if is_floating {
                        assistant.write().reset_popup_rect();
                    }
                },
                div { class: "assistant-title-left",
                    svg {
                        class: "assistant-spark-icon",
                        width: "14",
                        height: "14",
                        view_box: "0 0 16 16",
                        fill: "none",
                        path {
                            d: "M8 1.5L9.7 6.3L14.5 8L9.7 9.7L8 14.5L6.3 9.7L1.5 8L6.3 6.3L8 1.5Z",
                            stroke: "currentColor",
                            stroke_width: "1.4",
                            stroke_linejoin: "round",
                        }
                    }
                    span { class: "assistant-header-title", "AI Assistant" }
                    if is_detached && ui.detached_endpoint.is_some() {
                        span { class: "assistant-status-pill is-ok", "Linked" }
                    }
                    div {
                        class: "assistant-tabs",
                        onmousedown: move |evt| evt.stop_propagation(),
                        button {
                            class: if ui.active_tab == AssistantTab::Chat {
                                "assistant-tab active"
                            } else {
                                "assistant-tab"
                            },
                            onclick: move |_| {
                                assistant.write().active_tab = AssistantTab::Chat;
                            },
                            "Chat"
                        }
                        button {
                            class: if ui.active_tab == AssistantTab::Playbooks {
                                "assistant-tab active"
                            } else {
                                "assistant-tab"
                            },
                            onclick: move |_| {
                                assistant.write().active_tab = AssistantTab::Playbooks;
                            },
                            "Playbooks"
                        }
                        button {
                            class: if ui.active_tab == AssistantTab::Settings {
                                "assistant-tab active"
                            } else {
                                "assistant-tab"
                            },
                            onclick: move |_| {
                                assistant.write().active_tab = AssistantTab::Settings;
                            },
                            "Settings"
                        }
                    }
                }
                div {
                    class: "assistant-title-actions",
                    onmousedown: move |evt| evt.stop_propagation(),
                    button {
                        class: "assistant-icon-btn",
                        title: "New Thread",
                        onclick: move |_| {
                            reset_assistant_thread(app_state, assistant);
                        },
                        "+"
                    }
                    if is_detached {
                        button {
                            class: "assistant-icon-btn",
                            title: "Dock Assistant back into main window",
                            onclick: move |_| -> () {
                                if let Some(win) = try_consume_context::<Arc<dyn Window>>() {
                                    win.set_visible(false);
                                }
                                std::process::exit(0);
                            },
                            "↙"
                        }
                    } else if !is_docked {
                        button {
                            class: "assistant-icon-btn",
                            title: "Detach Assistant to native OS window",
                            onclick: move |_| {
                                detach_assistant_window(app_state, assistant);
                            },
                            "↗"
                        }
                        button {
                            class: "assistant-icon-btn",
                            title: "Close Assistant",
                            onclick: move |_| {
                                assistant.write().set_open(false);
                                app_state.write().set_text_input_focused(false);
                                sync_automation_snapshots(&app_state.read(), &assistant.read(), None);
                            },
                            "×"
                        }
                    }
                }
            }

            // 4-Chip Live BIM Context Strip
            div { class: "assistant-context-strip",
                span { class: "assistant-context-chip tabular-nums", "{selection_chip}" }
                span { class: "assistant-context-chip tabular-nums", "{level_chip}" }
                span { class: "assistant-context-chip tabular-nums", "{clash_chip}" }
                span { class: "assistant-context-chip tabular-nums", "{rev_chip}" }
            }

            // Drag-to-Chat Drop Zone Banner
            if let Some(ref dragged) = ui.sidebar_drag_item {
                div { class: "assistant-drop-banner",
                    span { class: "assistant-drop-banner-title", "Drop to reference in Assistant" }
                    span { class: "assistant-drop-banner-sub", "{dragged.display_label()}" }
                }
            }

            // Active Tab Body
            if ui.active_tab == AssistantTab::Playbooks {
                div { class: "assistant-scroll",
                    for pb in AecPlaybookKind::ALL {
                        button {
                            key: "pb-{pb.title()}",
                            class: "playbook-card",
                            disabled: ui.is_streaming,
                            onclick: move |_| {
                                run_aec_playbook(app_state, assistant, bridge, pb);
                            },
                            div { class: "playbook-title", "{pb.title()}" }
                            div { class: "playbook-sub", "{pb.subtitle()}" }
                        }
                    }
                }
            } else if ui.active_tab == AssistantTab::Settings {
                div { class: "assistant-scroll settings-form",
                    div { class: "settings-form-label", "Provider Preset" }
                    div { class: "settings-form-pills",
                        for &preset in LlmProviderPreset::all() {
                            button {
                                key: "preset-{preset_display_label(preset)}",
                                class: if active_preset == preset {
                                    "settings-form-pill active"
                                } else {
                                    "settings-form-pill"
                                },
                                onclick: move |_| {
                                    let mut ui_w = assistant.write();
                                    ui_w.llm_config.preset = preset;
                                    ui_w.llm_config.base_url = preset.default_base_url().to_owned();
                                    ui_w.llm_config.model = preset.default_model().to_owned();
                                    ui_w.llm_config.context_limit_tokens =
                                        preset.default_context_limit_tokens();
                                    if ui_w.llm_config.api_key.is_none()
                                        || ui_w.llm_config.api_key_from_env
                                    {
                                        let env_cfg = LlmConfig::from_env();
                                        if env_cfg.preset == preset && env_cfg.api_key.is_some() {
                                            ui_w.llm_config.api_key = env_cfg.api_key;
                                            ui_w.llm_config.api_key_from_env = true;
                                        }
                                    }
                                    let limit = ui_w
                                        .llm_config
                                        .context_limit_tokens
                                        .max(MIN_CONTEXT_WINDOW_TOKENS);
                                    update_context_budget_limit(&mut ui_w.context_budget, limit);
                                    ui_w.connection_status = None;
                                    ui_w.settings_feedback = None;
                                    context_limit_draft.set(limit.to_string());
                                },
                                "{preset_display_label(preset)}"
                            }
                        }
                    }

                    div { class: "settings-form-group",
                        span { class: "settings-form-label", "Base URL" }
                        input {
                            class: "settings-form-input tabular-nums",
                            r#type: "text",
                            value: "{ui.llm_config.base_url}",
                            onfocusin: move |_| app_state.write().set_text_input_focused(true),
                            onfocusout: move |_| app_state.write().set_text_input_focused(false),
                            oninput: move |evt: FormEvent| {
                                let val = evt.value();
                                let mut ui_w = assistant.write();
                                ui_w.llm_config.preset = LlmProviderPreset::detect_from_url(&val);
                                ui_w.llm_config.base_url = val;
                                ui_w.connection_status = None;
                                ui_w.settings_feedback = None;
                            },
                        }
                    }

                    div { class: "settings-form-group",
                        div { class: "settings-form-label-row",
                            span { class: "settings-form-label", "API Key" }
                            if key_from_env {
                                span { class: "assistant-env-badge", "(from env)" }
                            }
                        }
                        if key_editing {
                            div { class: "settings-form-key-edit",
                                input {
                                    class: "settings-form-input tabular-nums",
                                    r#type: "password",
                                    placeholder: "Paste API key...",
                                    value: "{key_draft_val}",
                                    onfocusin: move |_| app_state.write().set_text_input_focused(true),
                                    onfocusout: move |_| app_state.write().set_text_input_focused(false),
                                    oninput: move |evt: FormEvent| {
                                        api_key_draft.set(evt.value());
                                    },
                                }
                                button {
                                    class: "btn",
                                    onclick: move |_| {
                                        let replacement = api_key_draft.read().trim().to_owned();
                                        {
                                            let mut ui_w = assistant.write();
                                            ui_w.llm_config.api_key = if replacement.is_empty() {
                                                None
                                            } else {
                                                Some(RedactedSecret::new(replacement))
                                            };
                                            ui_w.llm_config.api_key_from_env = false;
                                            ui_w.connection_status = None;
                                            ui_w.settings_feedback = None;
                                        }
                                        api_key_editing.set(false);
                                        api_key_draft.set(String::new());
                                    },
                                    "Done"
                                }
                                button {
                                    class: "btn",
                                    onclick: move |_| {
                                        api_key_editing.set(false);
                                        api_key_draft.set(String::new());
                                    },
                                    "Cancel"
                                }
                            }
                        } else {
                            div { class: "settings-form-key-box",
                                span { class: "settings-form-key-value tabular-nums", "{masked_key}" }
                                button {
                                    class: "btn",
                                    onclick: move |_| {
                                        api_key_editing.set(true);
                                        api_key_draft.set(String::new());
                                    },
                                    "Replace"
                                }
                            }
                        }
                        div { class: "assistant-vault-badge",
                            "Write-only · stored locally (0600); env keys are never persisted"
                        }
                    }

                    div { class: "settings-form-group",
                        span { class: "settings-form-label", "Model" }
                        input {
                            class: "settings-form-input tabular-nums",
                            r#type: "text",
                            value: "{ui.llm_config.model}",
                            onfocusin: move |_| app_state.write().set_text_input_focused(true),
                            onfocusout: move |_| app_state.write().set_text_input_focused(false),
                            oninput: move |evt: FormEvent| {
                                let mut ui_w = assistant.write();
                                ui_w.llm_config.model = evt.value();
                                ui_w.connection_status = None;
                                ui_w.settings_feedback = None;
                            },
                        }
                    }

                    div { class: "settings-form-group",
                        span { class: "settings-form-label", "Context Limit (tokens)" }
                        input {
                            class: "settings-form-input tabular-nums",
                            r#type: "text",
                            value: if limit_draft_val.is_empty() {
                                ui.llm_config.context_limit_tokens.to_string()
                            } else {
                                limit_draft_val
                            },
                            onfocusin: move |_| app_state.write().set_text_input_focused(true),
                            onfocusout: move |_| app_state.write().set_text_input_focused(false),
                            oninput: move |evt: FormEvent| {
                                let val = evt.value();
                                context_limit_draft.set(val.clone());
                                if let Ok(parsed) = val.trim().parse::<usize>() {
                                    let clamped = parsed.max(MIN_CONTEXT_WINDOW_TOKENS);
                                    let mut ui_w = assistant.write();
                                    ui_w.llm_config.context_limit_tokens = clamped;
                                    update_context_budget_limit(&mut ui_w.context_budget, clamped);
                                    ui_w.settings_feedback = None;
                                }
                            },
                        }
                    }

                    div { class: "settings-form-group",
                        label { class: "settings-form-checkbox",
                            input {
                                r#type: "checkbox",
                                checked: ui.llm_config.allow_camera_control,
                                onchange: move |_| {
                                    let mut ui_w = assistant.write();
                                    ui_w.llm_config.allow_camera_control =
                                        !ui_w.llm_config.allow_camera_control;
                                    app_state.write().llm_config.allow_camera_control =
                                        ui_w.llm_config.allow_camera_control;
                                    if let Err(err) = ui_w.save_llm_config() {
                                        ui_w.settings_feedback = Some((true, err.to_string()));
                                    }
                                },
                            }
                            span { class: "settings-form-label", "Allow Assistant to move camera" }
                        }
                    }

                    div { class: "settings-form-actions",
                        button {
                            class: "btn btn-active",
                            onclick: move |_| {
                                let mut ui_w = assistant.write();
                                match validate_base_url(&ui_w.llm_config.base_url) {
                                    Ok(validated) => {
                                        ui_w.llm_config.base_url =
                                            validated.as_str().trim_end_matches('/').to_owned();
                                        app_state.write().llm_config = ui_w.llm_config.clone();
                                        match ui_w.save_llm_config() {
                                            Ok(()) => {
                                                ui_w.settings_feedback = Some((
                                                    false,
                                                    "Settings saved to assistant.json".to_owned(),
                                                ));
                                            }
                                            Err(err) => {
                                                ui_w.settings_feedback =
                                                    Some((true, err.to_string()));
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        ui_w.settings_feedback = Some((true, err.to_string()));
                                    }
                                }
                            },
                            "Save Settings"
                        }
                        button {
                            class: "btn",
                            disabled: ui.is_testing_connection,
                            onclick: move |_| {
                                trigger_test_connection(assistant);
                            },
                            if ui.is_testing_connection {
                                "Testing..."
                            } else {
                                "Test Connection"
                            }
                        }
                    }

                    if ui.is_testing_connection {
                        div { class: "assistant-conn-badge is-testing",
                            "Probing endpoint..."
                        }
                    } else if let Some(ref conn_msg) = ui.connection_status {
                        {
                            let is_ok = conn_msg.starts_with("Connected");
                            let badge_cls = if is_ok {
                                "assistant-conn-badge is-ok tabular-nums"
                            } else {
                                "assistant-conn-badge is-err"
                            };
                            rsx! {
                                div { class: "{badge_cls}", "{conn_msg}" }
                            }
                        }
                    }

                    if let Some((is_err, ref msg)) = ui.settings_feedback {
                        div {
                            class: if is_err {
                                "assistant-conn-badge is-err"
                            } else {
                                "assistant-conn-badge is-ok"
                            },
                            "{msg}"
                        }
                    }
                }
            } else {
                // Chat Tab: Compaction note + auto-anchored thread + Spatial Diff review cards + Composer
                if let Some(ref note) = ui.compact_note {
                    div { class: "assistant-compact-note tabular-nums", "{note}" }
                }

                div { class: "assistant-scroll-chat",
                    div { class: "assistant-thread-inner",
                        if ui.messages.is_empty() && !ui.is_streaming && groups.is_empty() {
                            div { class: "assistant-empty",
                                "Ask AI Assistant to check clashes, audit code compliance, calculate 5D BOQ, or stage a Spatial Diff. Type @ to attach live BIM context."
                            }
                        } else {
                            for (msg_idx, msg) in ui.messages.iter().enumerate() {
                                div {
                                    key: "amsg-{msg_idx}",
                                    class: match msg.role {
                                        AssistantRole::User => "assistant-msg assistant-msg-user",
                                        AssistantRole::Assistant => "assistant-msg assistant-msg-assistant",
                                        AssistantRole::System => "assistant-msg assistant-msg-system",
                                    },
                                    if !msg.tool_traces.is_empty() {
                                        {
                                            let step_count = msg.tool_traces.len();
                                            let total_ms = msg.turn_elapsed_ms.unwrap_or_else(|| {
                                                msg.tool_traces.iter().map(|t| t.elapsed_ms).sum()
                                            });
                                            let chevron = if msg.traces_expanded { "▾" } else { "▸" };
                                            let noun = if step_count == 1 { "action" } else { "actions" };
                                            let summary_label = format_action_summary(step_count, noun, total_ms);
                                            rsx! {
                                                button {
                                                    class: "assistant-trace-pill tabular-nums",
                                                    onclick: move |_| {
                                                        let mut ui_w = assistant.write();
                                                        if let Some(m) = ui_w.messages.get_mut(msg_idx) {
                                                            m.traces_expanded = !m.traces_expanded;
                                                        }
                                                    },
                                                    span { class: "assistant-activity-chevron", "{chevron}" }
                                                    span { "{summary_label}" }
                                                }
                                            }
                                        }
                                        if msg.traces_expanded {
                                            div { class: "assistant-activity-list",
                                                for (t_idx, trace) in msg.tool_traces.iter().enumerate() {
                                                    {
                                                        let (icon, icon_cls) =
                                                            trace_status_badge(trace.done, trace.ok);
                                                        let label = friendly_tool_label(&trace.tool);
                                                        rsx! {
                                                            div {
                                                                key: "atrace-{msg_idx}-{t_idx}",
                                                                class: "assistant-activity-step",
                                                                span { class: "{icon_cls}", "{icon}" }
                                                                span { class: "assistant-activity-label", "{label}" }
                                                                span { class: "assistant-activity-chip mono", "{trace.tool}" }
                                                                if trace.done && trace.elapsed_ms > 0 {
                                                                    span { class: "assistant-activity-time tabular-nums", "{trace.elapsed_ms} ms" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if msg.is_user() {
                                        div { class: "assistant-user-text", "{msg.text}" }
                                    } else {
                                        {render_markdown_blocks(&msg.text)}
                                    }
                                }
                            }

                            if ui.is_streaming {
                                if !ui.streaming_buffer.is_empty() {
                                    div { class: "assistant-msg assistant-msg-assistant",
                                        {render_markdown_blocks(&ui.streaming_buffer)}
                                    }
                                }
                                if !ui.active_tool_traces.is_empty() {
                                    div { class: "assistant-activity-list",
                                        for (t_idx, trace) in ui.active_tool_traces.iter().enumerate() {
                                            {
                                                let (icon, icon_cls) =
                                                    trace_status_badge(trace.done, trace.ok);
                                                let label = friendly_tool_label(&trace.tool);
                                                rsx! {
                                                    div {
                                                        key: "livetrace-{t_idx}",
                                                        class: "assistant-activity-step",
                                                        span { class: "{icon_cls}", "{icon}" }
                                                        span { class: "assistant-activity-label", "{label}" }
                                                        if trace.done && trace.elapsed_ms > 0 {
                                                            span { class: "assistant-activity-time tabular-nums", "{trace.elapsed_ms} ms" }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                {
                                    let status_text = ui
                                        .live_status_label
                                        .as_deref()
                                        .unwrap_or("Thinking...");
                                    let live_line = if ui.elapsed_secs > 0 {
                                        format!("{status_text} · {}s", ui.elapsed_secs)
                                    } else {
                                        status_text.to_owned()
                                    };
                                    rsx! {
                                        div { class: "assistant-stream-ticker",
                                            span { class: "assistant-activity-dot", "●" }
                                            span { class: "assistant-thinking-label tabular-nums", "{live_line}" }
                                        }
                                    }
                                }
                            }
                        }

                        // Revision-Aware Spatial Diff Review Cards
                        if !groups.is_empty() {
                            div { class: "assistant-diff-list",
                                for group in groups {
                                    {
                                        let gid = group.id;
                                        let cost_label = match (
                                            group.estimated_cost_delta_minor,
                                            group.currency.as_ref(),
                                        ) {
                                            (Some(delta), Some(cur)) => {
                                                let sign = if delta >= 0 { "+" } else { "" };
                                                format!(
                                                    "{sign}{} {}",
                                                    cur.0,
                                                    format_minor_units(delta, cur)
                                                )
                                            }
                                            _ => "+MYR 0.00".to_owned(),
                                        };
                                        let diff_summary = format!(
                                            "+{} / ~{} / -{} nodes · Cost {}",
                                            group.added_nodes.len(),
                                            group.modified_nodes.len(),
                                            group.removed_nodes.len(),
                                            cost_label
                                        );
                                        let (status_badge_cls, status_text) = match group.status {
                                            DiffReviewStatus::Pending => {
                                                ("pill-badge badge-warning", "Pending")
                                            }
                                            DiffReviewStatus::Accepted => {
                                                ("pill-badge badge-success", "Accepted")
                                            }
                                            DiffReviewStatus::Rejected => {
                                                ("pill-badge badge-danger", "Rejected")
                                            }
                                        };
                                        let has_conflict = ui.last_revision_conflict.is_some();
                                        rsx! {
                                            div { key: "sdiff-{gid}", class: "assistant-diff-card",
                                                div { class: "assistant-diff-top",
                                                    span { class: "assistant-diff-title tabular-nums",
                                                        "#{gid} {group.label}"
                                                    }
                                                    div { class: "assistant-diff-badges",
                                                        span { class: "pill-badge badge-success", "Dry-Run Verified" }
                                                        span { class: "{status_badge_cls}", "{status_text}" }
                                                    }
                                                }
                                                div { class: "assistant-diff-metrics tabular-nums",
                                                    "{diff_summary}"
                                                }
                                                if let Some(ref conflict_msg) = ui.last_revision_conflict {
                                                    div { class: "assistant-diff-conflict",
                                                        div { class: "assistant-conn-badge is-err",
                                                            "Revision conflict: {conflict_msg}"
                                                        }
                                                        div { class: "assistant-diff-actions",
                                                            button {
                                                                class: "btn",
                                                                onclick: move |_| {
                                                                    let mut app = app_state.write();
                                                                    if let Err(err) = app.discard_diff_group(gid) {
                                                                        app.status_message = format!("Discard error: {err}");
                                                                    } else {
                                                                        assistant.write().clear_revision_conflict();
                                                                        sync_bridge(&bridge.read(), &app);
                                                                    }
                                                                },
                                                                "Discard"
                                                            }
                                                            button {
                                                                class: "btn btn-active",
                                                                onclick: move |_| {
                                                                    let mut app = app_state.write();
                                                                    if let Err(err) = app.repreview_diff_group(gid) {
                                                                        app.status_message = format!("Re-preview error: {err}");
                                                                    } else {
                                                                        assistant.write().clear_revision_conflict();
                                                                        sync_bridge(&bridge.read(), &app);
                                                                    }
                                                                },
                                                                "Re-preview"
                                                            }
                                                        }
                                                    }
                                                }
                                                div { class: "assistant-diff-actions",
                                                    div { class: "toolbar-group",
                                                        button {
                                                            class: "btn btn-accept",
                                                            disabled: group.status != DiffReviewStatus::Pending,
                                                            onclick: move |_| {
                                                                let mut app = app_state.write();
                                                                if let Err(err) = app.accept_diff_group(gid) {
                                                                    app.status_message = format!("Accept error: {err}");
                                                                } else {
                                                                    sync_bridge(&bridge.read(), &app);
                                                                }
                                                            },
                                                            "Accept"
                                                        }
                                                        button {
                                                            class: "btn btn-reject",
                                                            disabled: group.status != DiffReviewStatus::Pending,
                                                            onclick: move |_| {
                                                                let mut app = app_state.write();
                                                                if let Err(err) = app.reject_diff_group(gid) {
                                                                    app.status_message = format!("Reject error: {err}");
                                                                } else {
                                                                    sync_bridge(&bridge.read(), &app);
                                                                }
                                                            },
                                                            "Reject"
                                                        }
                                                    }
                                                    if !has_conflict {
                                                        button {
                                                            class: "btn btn-active",
                                                            disabled: !has_accepted,
                                                            onclick: move |_| {
                                                                let mut app = app_state.write();
                                                                match app.commit_accepted_diffs() {
                                                                    Ok(()) => {
                                                                        assistant.write().clear_revision_conflict();
                                                                        sync_bridge(&bridge.read(), &app);
                                                                    }
                                                                    Err(err) => {
                                                                        let msg = err.to_string();
                                                                        app.status_message = format!("Commit error: {msg}");
                                                                        assistant.write().record_revision_conflict(msg);
                                                                    }
                                                                }
                                                            },
                                                            "Commit Accepted"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Attached @mention chips above composer
                if !ui.mentions.is_empty() {
                    div { class: "assistant-attached-row",
                        for mention in &ui.mentions {
                            {
                                let tok_insert = mention.token.clone();
                                let tok_remove = mention.token.clone();
                                rsx! {
                                    span {
                                        key: "mchip-{mention.token}",
                                        class: "mention-chip",
                                        button {
                                            class: "mention-chip-label",
                                            title: "Insert {mention.token} into prompt",
                                            onclick: move |_| {
                                                let mut ui_w = assistant.write();
                                                let exists = ui_w
                                                    .prompt_input
                                                    .split_whitespace()
                                                    .any(|tok| tok == tok_insert);
                                                if !exists {
                                                    if !ui_w.prompt_input.is_empty()
                                                        && !ui_w.prompt_input.ends_with(' ')
                                                    {
                                                        ui_w.prompt_input.push(' ');
                                                    }
                                                    ui_w.prompt_input.push_str(&tok_insert);
                                                    ui_w.prompt_input.push(' ');
                                                }
                                            },
                                            "{mention.token}"
                                        }
                                        button {
                                            class: "mention-chip-remove",
                                            title: "Remove {mention.token}",
                                            onclick: move |_| {
                                                assistant.write().remove_mention(&tok_remove);
                                            },
                                            "×"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Inline `@` trigger picker directly above composer
                if picker_open {
                    div { class: "assistant-mention-picker",
                        for (token, label) in MENTION_TOPICS {
                            button {
                                key: "pick-{token}",
                                class: "mention-chip",
                                title: "{label}",
                                onclick: move |_| {
                                    let mut ui_w = assistant.write();
                                    if ui_w.prompt_input.ends_with('@') {
                                        ui_w.prompt_input.pop();
                                    }
                                    ui_w.attach_mention(ContextMention::topic(token, label));
                                    mention_picker_open.set(false);
                                },
                                "{token}"
                            }
                        }
                    }
                }

                // Multi-line 3-row Composer
                div { class: "assistant-composer-wrap",
                    div { class: "assistant-composer",
                        div { class: "assistant-textarea-wrap",
                            textarea {
                                class: "assistant-composer-textarea",
                                rows: "3",
                                placeholder: COMPOSER_PLACEHOLDER,
                                value: "{ui.prompt_input}",
                                onfocusin: move |_| {
                                    app_state.write().set_text_input_focused(true);
                                },
                                onfocusout: move |_| {
                                    app_state.write().set_text_input_focused(false);
                                },
                                oninput: move |evt: FormEvent| {
                                    let val = evt.value();
                                    mention_picker_open.set(val.ends_with('@'));
                                    {
                                        let mut ui_w = assistant.write();
                                        ui_w.prompt_input = val;
                                        ui_w.prompt_history_idx = None;
                                    }
                                    let bus = Arc::clone(&app_state.peek().activity_bus);
                                    let _ = bus.publish(
                                        ActorKind::Human,
                                        ActivityPhase::Typing {
                                            target_id: "assistant.input".to_owned(),
                                        },
                                        None,
                                    );
                                },
                                onkeydown: move |evt: KeyboardEvent| {
                                    match evt.key() {
                                        KbKey::Named(NamedKey::Enter) => {
                                            if !evt.modifiers().shift() {
                                                evt.prevent_default();
                                                submit_current_prompt(
                                                    app_state,
                                                    assistant,
                                                    bridge,
                                                    mention_picker_open,
                                                );
                                            }
                                        }
                                        KbKey::Named(NamedKey::Escape) => {
                                            mention_picker_open.set(false);
                                        }
                                        KbKey::Named(NamedKey::ArrowUp) => {
                                            let single_line = !assistant.peek().prompt_input.contains('\n');
                                            if single_line {
                                                evt.prevent_default();
                                                assistant.write().recall_prev_prompt();
                                            }
                                        }
                                        KbKey::Named(NamedKey::ArrowDown)
                                            if assistant.peek().prompt_history_idx.is_some() =>
                                        {
                                            evt.prevent_default();
                                            assistant.write().recall_next_prompt();
                                        }
                                        _ => {}
                                    }
                                },
                            }
                            if ui.prompt_input.is_empty() {
                                span {
                                    class: "assistant-composer-placeholder",
                                    "{COMPOSER_PLACEHOLDER}"
                                }
                            }
                        }
                        div { class: "assistant-composer-toolbar",
                            div { class: "assistant-composer-left",
                                span {
                                    class: "assistant-active-chip",
                                    title: "Live active selection: {selection_chip}",
                                    "Active: {active_item_label}"
                                }
                                button {
                                    class: if picker_open {
                                        "assistant-composer-icon active"
                                    } else {
                                        "assistant-composer-icon"
                                    },
                                    title: "Attach @context mention",
                                    onclick: move |_| {
                                        let next = !*mention_picker_open.read();
                                        mention_picker_open.set(next);
                                    },
                                    "@"
                                }
                            }
                            div { class: "assistant-composer-right",
                                span {
                                    class: "{context_meter_class}",
                                    title: "Context budget: {context_meter_full} ({context_compacted} compactions)",
                                    "{context_meter_text}"
                                }
                                button {
                                    class: "assistant-composer-ghost-btn",
                                    title: "Compact older turns into narrative memory",
                                    disabled: ui.is_streaming || ui.is_compacting,
                                    onclick: move |_| {
                                        dispatch_assistant_compact(app_state, assistant);
                                    },
                                    if ui.is_compacting { "Compacting..." } else { "Compact" }
                                }
                                if ui.is_streaming {
                                    button {
                                        class: "assistant-stop-btn",
                                        title: "Stop streaming turn",
                                        onclick: move |_| {
                                            assistant.read().cancel_streaming();
                                        },
                                        "Stop"
                                    }
                                } else {
                                    button {
                                        class: "assistant-send-btn",
                                        title: "Send prompt (Enter)",
                                        onclick: move |_| {
                                            submit_current_prompt(
                                                app_state,
                                                assistant,
                                                bridge,
                                                mention_picker_open,
                                            );
                                        },
                                        "Send"
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Floating resize grips
            if is_floating {
                div {
                    class: "assistant-resize-left",
                    onmousedown: move |evt| {
                        evt.stop_propagation();
                        let coords = evt.client_coordinates();
                        begin_popup_drag(
                            assistant,
                            popup_drag,
                            PopupDragMode::ResizeLeft,
                            coords.x as f32,
                            coords.y as f32,
                        );
                    },
                }
                div {
                    class: "assistant-resize-bottom",
                    onmousedown: move |evt| {
                        evt.stop_propagation();
                        let coords = evt.client_coordinates();
                        begin_popup_drag(
                            assistant,
                            popup_drag,
                            PopupDragMode::ResizeBottom,
                            coords.x as f32,
                            coords.y as f32,
                        );
                    },
                }
                div {
                    class: "assistant-resize-br",
                    onmousedown: move |evt| {
                        evt.stop_propagation();
                        let coords = evt.client_coordinates();
                        begin_popup_drag(
                            assistant,
                            popup_drag,
                            PopupDragMode::ResizeBottomRight,
                            coords.x as f32,
                            coords.y as f32,
                        );
                    },
                }
            }
        }
    }
}

fn begin_popup_drag(
    assistant: Signal<AssistantUiState>,
    mut popup_drag: Option<Signal<Option<PopupDragState>>>,
    mode: PopupDragMode,
    start_pointer_x: f32,
    start_pointer_y: f32,
) {
    let cur_geom = assistant.peek().popup_rect;
    if let Some(ref mut drag_sig) = popup_drag {
        drag_sig.set(Some(PopupDragState {
            mode,
            start_pointer_x,
            start_pointer_y,
            start_rect: cur_geom,
        }));
    }
}

fn compute_context_percent(used_tokens: usize, limit_tokens: usize) -> usize {
    used_tokens
        .saturating_mul(100)
        .checked_div(limit_tokens)
        .unwrap_or(0)
}

fn update_context_budget_limit(budget: &mut Option<ContextBudgetStatus>, limit_tokens: usize) {
    if let Some(status) = budget {
        status.limit_tokens = limit_tokens;
        status.percent = compute_context_percent(status.used_tokens, limit_tokens);
    }
}

fn trace_status_badge(done: bool, ok: bool) -> (&'static str, &'static str) {
    if !done {
        ("●", "assistant-activity-icon is-running")
    } else if ok {
        ("✓", "assistant-activity-icon is-ok")
    } else {
        ("✗", "assistant-activity-icon is-err")
    }
}

fn elapsed_ms_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn finish_tool_trace(
    traces: &mut Vec<ToolTraceEntry>,
    tool: String,
    ok: bool,
    elapsed_ms: Option<u64>,
    summary: String,
) {
    if let Some(existing) = traces.iter_mut().rev().find(|t| t.tool == tool && !t.done) {
        existing.done = true;
        existing.ok = ok;
        if let Some(ms) = elapsed_ms {
            existing.elapsed_ms = ms;
        }
        existing.summary = summary;
    } else {
        traces.push(ToolTraceEntry {
            tool,
            detail: String::new(),
            done: true,
            ok,
            elapsed_ms: elapsed_ms.unwrap_or(0),
            summary,
            expanded: false,
        });
    }
}

fn format_level_chip(app: &AppState) -> String {
    let target = app.placement_level_name.as_str();
    for node in app.bus.graph().nodes().values() {
        if let NodePayload::Level { elevation_m, name } = &node.payload
            && (name == target || node.name.contains(target))
        {
            let short = if name.eq_ignore_ascii_case("Roof") {
                "Roof".to_owned()
            } else if let Some(rest) = name.strip_prefix("Level ") {
                format!("L{rest}")
            } else {
                name.clone()
            };
            if elevation_m.abs() < 1e-6 {
                return format!("{short} 0.0 m");
            }
            return format!("{short} {elevation_m:+.1} m");
        }
    }
    target.to_owned()
}

fn format_action_summary(step_count: usize, noun: &str, total_ms: u64) -> String {
    if total_ms >= 60_000 {
        let mins = total_ms / 60_000;
        let secs = (total_ms % 60_000) / 1000;
        format!("Ran {step_count} {noun} · {mins}m {secs}s")
    } else if total_ms >= 1000 {
        format!("Ran {step_count} {noun} · {:.1}s", total_ms as f64 / 1000.0)
    } else if total_ms > 0 {
        format!("Ran {step_count} {noun} · {total_ms} ms")
    } else {
        format!("Ran {step_count} {noun}")
    }
}

fn build_context_header(app: &AppState, mentions: &[ContextMention]) -> String {
    let rev = app.bus.graph().revision().0;
    let elems = app.bus.graph().nodes().len();
    let sel_label = app
        .primary_selected()
        .and_then(|id| app.bus.graph().get(id))
        .map_or_else(
            || "none".to_owned(),
            |n| format!("{} (#{})", n.name, n.id.0),
        );
    let clashes = app
        .clash_session
        .clashes()
        .iter()
        .filter(|c| matches!(c.status, ClashStatus::Active))
        .count();
    let pending_diffs = app
        .diff_session
        .groups()
        .iter()
        .filter(|g| g.status == DiffReviewStatus::Pending)
        .count();
    let mention_str = if mentions.is_empty() {
        "none".to_owned()
    } else {
        let mut out = String::new();
        for (idx, m) in mentions.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            out.push_str(&m.token);
        }
        out
    };
    format!(
        "[StudioContext] project=\"{}\" rev={} elements={} level=\"{}\" view=\"{}\" selection=\"{}\" active_clashes={} pending_diffs={} mentions=[{}]",
        app.project_title,
        rev,
        elems,
        app.placement_level_name,
        app.studio_view.label(),
        sel_label,
        clashes,
        pending_diffs,
        mention_str
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CoalescedUiEvent {
    StatusUpdate(String),
    TokenBatch(String),
    ToolStarted {
        tool: String,
        detail: String,
    },
    ToolFinished {
        tool: String,
        ok: bool,
        elapsed_ms: u64,
        summary: String,
    },
    WorkerStarted {
        worker: String,
        task: String,
    },
    WorkerFinished {
        worker: String,
        ok: bool,
        summary: String,
    },
    ContextCompacted {
        before_tokens: usize,
        after_tokens: usize,
        turns_folded: usize,
    },
    AssistantReply(String),
    Error(String),
    Cancelled,
    ElapsedSecs(u64),
}

fn flush_pending_tokens(
    token_buf: &mut String,
    flush_deadline: &mut Option<tokio::time::Instant>,
    ui_tx: &tokio::sync::mpsc::UnboundedSender<CoalescedUiEvent>,
) {
    *flush_deadline = None;
    if !token_buf.is_empty() {
        let batch = std::mem::take(token_buf);
        let _ = ui_tx.send(CoalescedUiEvent::TokenBatch(batch));
    }
}

async fn run_coalescing_forwarder(
    mut raw_rx: tokio::sync::mpsc::UnboundedReceiver<AssistantStreamEvent>,
    ui_tx: tokio::sync::mpsc::UnboundedSender<CoalescedUiEvent>,
    turn_started: Instant,
) {
    let mut token_buf = String::new();
    let mut flush_deadline: Option<tokio::time::Instant> = None;
    let mut tick_interval = tokio::time::interval(Duration::from_secs(1));
    tick_interval.tick().await;

    loop {
        tokio::select! {
            maybe_ev = raw_rx.recv() => {
                let Some(ev) = maybe_ev else {
                    flush_pending_tokens(&mut token_buf, &mut flush_deadline, &ui_tx);
                    break;
                };
                match ev {
                    AssistantStreamEvent::TokenDelta { delta } => {
                        if !delta.is_empty() {
                            token_buf.push_str(&delta);
                            if flush_deadline.is_none() {
                                flush_deadline = Some(
                                    tokio::time::Instant::now()
                                        + Duration::from_millis(TOKEN_COALESCE_MS),
                                );
                            }
                        }
                    }
                    other => {
                        flush_pending_tokens(&mut token_buf, &mut flush_deadline, &ui_tx);
                        let mapped = match other {
                            AssistantStreamEvent::StatusUpdate { label } => {
                                CoalescedUiEvent::StatusUpdate(label)
                            }
                            AssistantStreamEvent::ToolStarted { tool, detail } => {
                                CoalescedUiEvent::ToolStarted { tool, detail }
                            }
                            AssistantStreamEvent::ToolFinished {
                                tool,
                                ok,
                                elapsed_ms,
                                summary,
                            } => CoalescedUiEvent::ToolFinished {
                                tool,
                                ok,
                                elapsed_ms,
                                summary,
                            },
                            AssistantStreamEvent::WorkerStarted { worker, task } => {
                                CoalescedUiEvent::WorkerStarted { worker, task }
                            }
                            AssistantStreamEvent::WorkerFinished {
                                worker,
                                ok,
                                summary,
                            } => CoalescedUiEvent::WorkerFinished {
                                worker,
                                ok,
                                summary,
                            },
                            AssistantStreamEvent::ContextCompacted {
                                before_tokens,
                                after_tokens,
                                turns_folded,
                            } => CoalescedUiEvent::ContextCompacted {
                                before_tokens,
                                after_tokens,
                                turns_folded,
                            },
                            AssistantStreamEvent::AssistantReply { reply, .. } => {
                                CoalescedUiEvent::AssistantReply(reply)
                            }
                            AssistantStreamEvent::Error(msg) => CoalescedUiEvent::Error(msg),
                            AssistantStreamEvent::Cancelled => CoalescedUiEvent::Cancelled,
                            AssistantStreamEvent::TokenDelta { .. } => continue,
                        };
                        let _ = ui_tx.send(mapped);
                    }
                }
            }
            _ = async {
                if let Some(deadline) = flush_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                flush_pending_tokens(&mut token_buf, &mut flush_deadline, &ui_tx);
            }
            _ = tick_interval.tick() => {
                let _ = ui_tx.send(CoalescedUiEvent::ElapsedSecs(turn_started.elapsed().as_secs()));
            }
        }
    }
}

struct TurnCompletionSync {
    budget: ContextBudgetStatus,
    engine_revision: u64,
}

async fn ensure_persistent_runtime(
    guard: &mut Option<PersistentAssistantRuntime>,
    engine: Arc<BimSessionEngine>,
    workspace_root: PathBuf,
) -> Result<&mut PersistentAssistantRuntime, String> {
    if let Some(existing) = guard.as_mut() {
        if !Arc::ptr_eq(existing.host.engine(), &engine) {
            *guard = None;
        } else {
            existing.sync_workspace_root(&workspace_root);
            return guard
                .as_mut()
                .ok_or_else(|| "Assistant runtime initialization failed".to_owned());
        }
    }

    let rt = PersistentAssistantRuntime::open_default(engine, &workspace_root)
        .map_err(|err| format!("Assistant runtime init failed: {err}"))?;
    *guard = Some(rt);
    guard
        .as_mut()
        .ok_or_else(|| "Assistant runtime initialization failed".to_owned())
}

fn submit_current_prompt(
    app_state: Signal<AppState>,
    assistant: Signal<AssistantUiState>,
    bridge: CopyValue<SharedViewportBridge>,
    mut mention_picker_open: Signal<bool>,
) {
    let prompt = assistant.peek().prompt_input.trim().to_owned();
    if prompt.is_empty() || assistant.peek().is_streaming {
        return;
    }
    mention_picker_open.set(false);
    dispatch_assistant_turn(app_state, assistant, bridge, prompt);
}

fn dispatch_assistant_turn(
    mut app_state: Signal<AppState>,
    mut assistant: Signal<AssistantUiState>,
    bridge: CopyValue<SharedViewportBridge>,
    prompt: String,
) {
    let turn_started = Instant::now();
    let (engine, activity_bus, workspace_root, context_header, initial_rev) = {
        let app = app_state.read();
        app.sync_to_engine();
        let mentions = assistant.peek().mentions.clone();
        let header = build_context_header(&app, &mentions);
        (
            Arc::clone(&app.engine),
            Arc::clone(&app.activity_bus),
            app.assistant_workspace_root(),
            header,
            app.engine.revision(),
        )
    };

    let (runtime_arc, config, cancel_flag) = {
        let mut ui = assistant.write();
        ui.messages.push(AssistantMessage::user(prompt.clone()));
        ui.push_prompt_history(prompt.clone());
        ui.prompt_input.clear();
        ui.clear_mentions();
        ui.begin_streaming();
        (
            Arc::clone(&ui.runtime),
            ui.llm_config.clone(),
            Arc::clone(&ui.cancel_flag),
        )
    };

    let _ = activity_bus.publish(
        ActorKind::Assistant,
        ActivityPhase::Thinking {
            step: "Thinking...".to_owned(),
            elapsed_s: 0,
        },
        None,
    );
    sync_automation_snapshots(&app_state.read(), &assistant.read(), None);

    let contextualized_prompt = format!("{context_header}\n\n[User Request]\n{prompt}");
    let rt = match shared_axp_tokio_rt() {
        Ok(rt) => rt,
        Err(err) => {
            let elapsed_ms = elapsed_ms_since(turn_started);
            let mut ui = assistant.write();
            ui.finish_streaming(AssistantMessage::system(format!("Runtime error: {err}")));
            if let Some(last) = ui.messages.last_mut() {
                last.turn_elapsed_ms = Some(elapsed_ms);
            }
            return;
        }
    };

    let (raw_tx, raw_rx) = tokio::sync::mpsc::unbounded_channel::<AssistantStreamEvent>();
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel::<CoalescedUiEvent>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<TurnCompletionSync>();

    rt.spawn(run_coalescing_forwarder(raw_rx, ui_tx, turn_started));

    let worker_bus = Arc::clone(&activity_bus);
    let worker_engine = Arc::clone(&engine);
    rt.spawn(async move {
        let mut guard = runtime_arc.lock().await;
        let rt_state =
            match ensure_persistent_runtime(&mut guard, worker_engine, workspace_root).await {
                Ok(rt_state) => rt_state,
                Err(err) => {
                    let _ = raw_tx.send(AssistantStreamEvent::Error(err));
                    return;
                }
            };

        let sid = match rt_state.host.open_session(&rt_state.workspace_root, None) {
            Ok((sid, _tok)) => sid,
            Err(err) => {
                let _ = raw_tx.send(AssistantStreamEvent::Error(format!(
                    "AXP session failed: {err}"
                )));
                return;
            }
        };

        rt_state
            .harness
            .memory
            .pinned
            .refresh_from_blackboard(&rt_state.host, &sid);

        let _ = rt_state
            .harness
            .chat_turn(
                &rt_state.host,
                &sid,
                &config,
                &contextualized_prompt,
                Some(&worker_bus),
                &cancel_flag,
                Some(&raw_tx),
            )
            .await;

        let _ = rt_state.host.close(&sid);
        let _ = rt_state.harness.save_session_rkyv(&rt_state.session_path);
        let budget = rt_state.harness.context_usage(&config);
        let engine_revision = rt_state.host.engine().revision();
        let _ = done_tx.send(TurnCompletionSync {
            budget,
            engine_revision,
        });
    });

    dioxus_native::prelude::spawn(async move {
        let mut finalized = false;
        while let Some(ev) = ui_rx.recv().await {
            let mut ui = assistant.write();
            match ev {
                CoalescedUiEvent::ElapsedSecs(secs) => {
                    ui.elapsed_secs = secs;
                }
                CoalescedUiEvent::StatusUpdate(label) => {
                    ui.live_status_label = Some(label);
                }
                CoalescedUiEvent::TokenBatch(batch) => {
                    ui.append_stream_delta(&batch);
                }
                CoalescedUiEvent::ToolStarted { tool, detail } => {
                    ui.active_tool_traces.push(ToolTraceEntry {
                        tool,
                        detail,
                        done: false,
                        ok: true,
                        elapsed_ms: 0,
                        summary: String::new(),
                        expanded: false,
                    });
                }
                CoalescedUiEvent::ToolFinished {
                    tool,
                    ok,
                    elapsed_ms,
                    summary,
                } => {
                    finish_tool_trace(
                        &mut ui.active_tool_traces,
                        tool,
                        ok,
                        Some(elapsed_ms),
                        summary,
                    );
                }
                CoalescedUiEvent::WorkerStarted { worker, task } => {
                    ui.active_tool_traces.push(ToolTraceEntry {
                        tool: format!("delegate_worker:{worker}"),
                        detail: task,
                        done: false,
                        ok: true,
                        elapsed_ms: 0,
                        summary: String::new(),
                        expanded: false,
                    });
                }
                CoalescedUiEvent::WorkerFinished {
                    worker,
                    ok,
                    summary,
                } => {
                    finish_tool_trace(
                        &mut ui.active_tool_traces,
                        format!("delegate_worker:{worker}"),
                        ok,
                        None,
                        summary,
                    );
                }
                CoalescedUiEvent::ContextCompacted {
                    before_tokens,
                    after_tokens,
                    turns_folded,
                } => {
                    let limit = ui
                        .llm_config
                        .context_limit_tokens
                        .max(MIN_CONTEXT_WINDOW_TOKENS);
                    let next_count = ui
                        .context_budget
                        .map_or(1, |b| b.compacted_count.saturating_add(1));
                    let pct = compute_context_percent(after_tokens, limit);
                    ui.context_budget = Some(ContextBudgetStatus {
                        used_tokens: after_tokens,
                        limit_tokens: limit,
                        percent: pct,
                        compacted_count: next_count,
                    });
                    ui.compact_note = Some(if turns_folded > 0 {
                        format!(
                            "Compacted {} -> {} tokens ({turns_folded} turns folded)",
                            format_token_count(before_tokens),
                            format_token_count(after_tokens)
                        )
                    } else {
                        format!(
                            "Compacted {} -> {} tokens",
                            format_token_count(before_tokens),
                            format_token_count(after_tokens)
                        )
                    });
                }
                CoalescedUiEvent::AssistantReply(reply) => {
                    let traces = std::mem::take(&mut ui.active_tool_traces);
                    let elapsed_ms = elapsed_ms_since(turn_started);
                    ui.finish_streaming(AssistantMessage::assistant(
                        reply,
                        traces,
                        Some(elapsed_ms),
                    ));
                    finalized = true;
                }
                CoalescedUiEvent::Error(err_msg) => {
                    let traces = std::mem::take(&mut ui.active_tool_traces);
                    let elapsed_ms = elapsed_ms_since(turn_started);
                    let text = if ui.streaming_buffer.is_empty() {
                        format!("Error: {err_msg}")
                    } else {
                        format!("{}\n\nError: {err_msg}", ui.streaming_buffer)
                    };
                    ui.finish_streaming(AssistantMessage::assistant(
                        text,
                        traces,
                        Some(elapsed_ms),
                    ));
                    finalized = true;
                }
                CoalescedUiEvent::Cancelled => {
                    let traces = std::mem::take(&mut ui.active_tool_traces);
                    let elapsed_ms = elapsed_ms_since(turn_started);
                    let text = if ui.streaming_buffer.is_empty() {
                        "Turn cancelled.".to_owned()
                    } else {
                        format!("{}\n\n*Turn cancelled.*", ui.streaming_buffer)
                    };
                    ui.finish_streaming(AssistantMessage::assistant(
                        text,
                        traces,
                        Some(elapsed_ms),
                    ));
                    finalized = true;
                }
            }
        }

        if !finalized {
            let mut ui = assistant.write();
            if ui.is_streaming {
                let traces = std::mem::take(&mut ui.active_tool_traces);
                let buffered = std::mem::take(&mut ui.streaming_buffer);
                let elapsed_ms = elapsed_ms_since(turn_started);
                let text = if buffered.is_empty() {
                    "Turn finished.".to_owned()
                } else {
                    buffered
                };
                ui.finish_streaming(AssistantMessage::assistant(text, traces, Some(elapsed_ms)));
            }
        }

        let sync = done_rx.await.ok();
        let allow_cam = assistant.peek().llm_config.allow_camera_control;
        if let Some(ref s) = sync {
            assistant.write().context_budget = Some(s.budget);
        }

        let needs_engine_sync = sync
            .as_ref()
            .is_some_and(|s| s.engine_revision != initial_rev)
            || app_state.peek().engine.revision() != initial_rev;
        if !allow_cam {
            let _ = engine.drain_camera_commands();
        }
        if needs_engine_sync || allow_cam {
            let mut app = app_state.write();
            if let Err(err) = app.sync_from_engine() {
                app.status_message = format!("Engine sync error: {err}");
            }
            sync_bridge(&bridge.read(), &app);
        }
        sync_automation_snapshots(&app_state.read(), &assistant.read(), None);
    });
}

fn dispatch_assistant_compact(
    app_state: Signal<AppState>,
    mut assistant: Signal<AssistantUiState>,
) {
    let (engine, workspace_root) = {
        let app = app_state.read();
        (Arc::clone(&app.engine), app.assistant_workspace_root())
    };
    let (runtime_arc, config) = {
        let mut ui = assistant.write();
        if ui.is_streaming || ui.is_compacting {
            return;
        }
        ui.is_compacting = true;
        (Arc::clone(&ui.runtime), ui.llm_config.clone())
    };

    let rt = match shared_axp_tokio_rt() {
        Ok(rt) => rt,
        Err(err) => {
            let mut ui = assistant.write();
            ui.is_compacting = false;
            ui.compact_note = Some(format!("Compact failed: {err}"));
            return;
        }
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<
        Result<(ContextBudgetStatus, CompactionReport), String>,
    >();
    rt.spawn(async move {
        let mut guard = runtime_arc.lock().await;
        let outcome = async {
            let rt_state = ensure_persistent_runtime(&mut guard, engine, workspace_root).await?;
            let report = rt_state
                .harness
                .compact_now(&config)
                .await
                .map_err(|err| err.to_string())?;
            let _ = rt_state.harness.save_session_rkyv(&rt_state.session_path);
            let budget = rt_state.harness.context_usage(&config);
            Ok((budget, report))
        }
        .await;
        let _ = tx.send(outcome);
    });

    dioxus_native::prelude::spawn(async move {
        if let Some(res) = rx.recv().await {
            let mut ui = assistant.write();
            ui.is_compacting = false;
            match res {
                Ok((budget, report)) => {
                    ui.context_budget = Some(budget);
                    ui.compact_note = Some(if report.skipped {
                        "Nothing to compact yet.".to_owned()
                    } else {
                        format!(
                            "Compacted {} -> {} tokens",
                            format_token_count(report.before_tokens),
                            format_token_count(report.after_tokens)
                        )
                    });
                }
                Err(err) => {
                    ui.compact_note = Some(format!("Compact failed: {err}"));
                }
            }
        }
    });
}

fn trigger_test_connection(mut assistant: Signal<AssistantUiState>) {
    let config = {
        let mut ui = assistant.write();
        ui.is_testing_connection = true;
        ui.connection_status = None;
        ui.settings_feedback = None;
        ui.llm_config.clone()
    };

    let rt = match shared_axp_tokio_rt() {
        Ok(rt) => rt,
        Err(err) => {
            let mut ui = assistant.write();
            ui.is_testing_connection = false;
            ui.connection_status = Some(err.to_string());
            return;
        }
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    rt.spawn(async move {
        let msg = match test_connection(&config).await {
            Ok(res) if res.ok => {
                format!(
                    "Connected ({} OK · {} ms · {})",
                    res.status_code, res.latency_ms, res.message
                )
            }
            Ok(res) => res.message,
            Err(err) => err.to_string(),
        };
        let _ = tx.send(msg);
    });

    dioxus_native::prelude::spawn(async move {
        if let Some(msg) = rx.recv().await {
            let mut ui = assistant.write();
            ui.is_testing_connection = false;
            ui.connection_status = Some(msg);
        }
    });
}

fn reset_assistant_thread(app_state: Signal<AppState>, mut assistant: Signal<AssistantUiState>) {
    let runtime_arc = {
        let mut ui = assistant.write();
        ui.reset_thread_ui();
        ui.active_tab = AssistantTab::Chat;
        Arc::clone(&ui.runtime)
    };
    if let Ok(rt) = shared_axp_tokio_rt() {
        rt.spawn(async move {
            let mut guard = runtime_arc.lock().await;
            if let Some(rt_state) = guard.as_mut() {
                rt_state.reset_thread();
            }
        });
    }
    sync_automation_snapshots(&app_state.read(), &assistant.read(), None);
}

fn run_aec_playbook(
    app_state: Signal<AppState>,
    mut assistant: Signal<AssistantUiState>,
    bridge: CopyValue<SharedViewportBridge>,
    playbook: AecPlaybookKind,
) {
    if assistant.peek().is_streaming {
        return;
    }
    assistant.write().active_tab = AssistantTab::Chat;

    if playbook == AecPlaybookKind::FullCodeAndClashAudit {
        let started = Instant::now();
        let (engine, bus) = {
            let app = app_state.read();
            app.sync_to_engine();
            (Arc::clone(&app.engine), Arc::clone(&app.activity_bus))
        };
        let _ = bus.publish(
            ActorKind::Assistant,
            ActivityPhase::ToolRunning {
                tool: "aec.audit_model".to_owned(),
                label: "Auditing BIM model".to_owned(),
            },
            None,
        );
        let report = run_full_model_audit(&engine);
        let elapsed_ms = u64::try_from(started.elapsed().as_millis())
            .unwrap_or(1)
            .max(1);
        let markdown = format_model_audit_markdown(&report);
        let trace = ToolTraceEntry {
            tool: "aec.audit_model".to_owned(),
            detail: format!("rev {}", report.revision),
            done: true,
            ok: true,
            elapsed_ms,
            summary: format!("{} finding(s)", report.total_findings),
            expanded: false,
        };
        {
            let mut ui = assistant.write();
            ui.messages.push(AssistantMessage::user(playbook.title()));
            ui.messages.push(AssistantMessage::assistant(
                markdown,
                vec![trace],
                Some(elapsed_ms),
            ));
        }
        let _ = bus.publish(
            ActorKind::Assistant,
            ActivityPhase::Responded {
                rev: engine.revision_tag(),
                actions: 1,
                elapsed_ms,
            },
            None,
        );
        sync_automation_snapshots(&app_state.read(), &assistant.read(), None);
        return;
    }

    dispatch_assistant_turn(app_state, assistant, bridge, playbook.prompt().to_owned());
}

fn format_model_audit_markdown(report: &ModelAuditReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "### Full Code & Clash Audit (Rev {})", report.revision);
    let _ = writeln!(
        out,
        "\nCompleted deterministic 5-auditor inspection across `{}` nodes with **{} finding(s)**.\n",
        report.hygiene.inspected_nodes, report.total_findings
    );
    let _ = writeln!(out, "| Auditor | Metric | Findings |");
    let _ = writeln!(out, "| --- | --- | --- |");
    let _ = writeln!(
        out,
        "| Verification | {} checks ({} failed) | {} |",
        report.verification.total_checks,
        report.verification.failed_checks,
        report.verification.findings.len()
    );
    let _ = writeln!(
        out,
        "| Clashes | {} total ({} open) | {} |",
        report.clashes.total_clashes,
        report.clashes.open_clashes,
        report.clashes.findings.len()
    );
    let code_status = if report.code_compliance.evaluated {
        format!("{} violations", report.code_compliance.violation_count)
    } else {
        "Not run".to_owned()
    };
    let _ = writeln!(
        out,
        "| Code Compliance | {code_status} | {} |",
        report.code_compliance.findings.len()
    );
    let _ = writeln!(
        out,
        "| Drawing Readiness | {} levels · {} grids · {} solids | {} |",
        report.drawing.level_count,
        report.drawing.grid_count,
        report.drawing.drawable_count,
        report.drawing.findings.len()
    );
    let _ = writeln!(
        out,
        "| BIM Hygiene | {} nodes inspected | {} |",
        report.hygiene.inspected_nodes,
        report.hygiene.findings.len()
    );

    let mut all_findings = report
        .verification
        .findings
        .iter()
        .chain(report.clashes.findings.iter())
        .chain(report.code_compliance.findings.iter())
        .chain(report.drawing.findings.iter())
        .chain(report.hygiene.findings.iter())
        .take(5)
        .peekable();

    if all_findings.peek().is_some() {
        let _ = writeln!(out, "\n#### Top Findings\n");
        for f in all_findings {
            let _ = writeln!(out, "- `{}` ({}): {}", f.code, f.category, f.message);
        }
    }
    out
}

fn detach_server_slot() -> &'static tokio::sync::Mutex<Option<LoopbackServerHandle>> {
    static DETACH_HANDLE: OnceLock<tokio::sync::Mutex<Option<LoopbackServerHandle>>> =
        OnceLock::new();
    DETACH_HANDLE.get_or_init(|| tokio::sync::Mutex::new(None))
}

fn detach_assistant_window(app_state: Signal<AppState>, assistant: Signal<AssistantUiState>) {
    detach_studio_window(DetachedWindowMode::Assistant, app_state, Some(assistant));
}

/// Spawns a secondary native OS window (`Assistant`, `Plan`, or `Schedule`) connected over
/// loopback `aecr_axp::serve_loopback_axp` without duplicating 3D `wgpu::Device` VRAM.
pub fn detach_studio_window(
    mode: DetachedWindowMode,
    mut app_state: Signal<AppState>,
    assistant: Option<Signal<AssistantUiState>>,
) {
    let (engine, workspace_root) = {
        let app = app_state.read();
        app.sync_to_engine();
        (Arc::clone(&app.engine), app.assistant_workspace_root())
    };
    let Ok(rt) = shared_axp_tokio_rt() else {
        app_state.write().status_message = "Detach error: Tokio runtime unavailable".to_owned();
        return;
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<(String, String), String>>();
    rt.spawn(async move {
        match serve_loopback_axp(engine, workspace_root, "127.0.0.1:0").await {
            Ok(handle) => {
                let endpoint = format!("http://{}", handle.addr());
                let token = handle.token().to_owned();
                let mut slot = detach_server_slot().lock().await;
                if let Some(prev) = slot.take() {
                    let _ = prev.shutdown().await;
                }
                *slot = Some(handle);
                let _ = tx.send(Ok((endpoint, token)));
            }
            Err(err) => {
                let _ = tx.send(Err(err.to_string()));
            }
        }
    });

    dioxus_native::prelude::spawn(async move {
        let Some(res) = rx.recv().await else {
            return;
        };
        match res {
            Ok((endpoint, token)) => {
                let exe = match std::env::current_exe() {
                    Ok(exe) => exe,
                    Err(err) => {
                        app_state.write().status_message = format!("Detach failed: {err}");
                        return;
                    }
                };
                match std::process::Command::new(exe)
                    .arg(mode.cli_flag())
                    .arg("--endpoint")
                    .arg(&endpoint)
                    .env("AECR_ASSISTANT_TOKEN", token)
                    .spawn()
                {
                    Ok(_child) => {
                        app_state.write().status_message =
                            format!("{} detached to native window", mode.label());
                        if mode == DetachedWindowMode::Assistant
                            && let Some(mut assistant_sig) = assistant
                        {
                            let mut ui = assistant_sig.write();
                            ui.open = false;
                            ui.detached = true;
                            ui.detached_endpoint = Some(endpoint);
                            sync_automation_snapshots(&app_state.read(), &ui, None);
                        }
                    }
                    Err(err) => {
                        app_state.write().status_message = format!("Detach spawn failed: {err}");
                    }
                }
            }
            Err(err) => {
                app_state.write().status_message = format!("Detach server failed: {err}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use aecr_axp::{AssistantStreamEvent, BimSessionEngine, run_full_model_audit};

    use super::{
        CoalescedUiEvent, format_model_audit_markdown, friendly_tool_label,
        mask_api_key_write_only, run_coalescing_forwarder,
    };
    use crate::assistant_state::shared_axp_tokio_rt;
    use crate::error::AppError;

    #[test]
    fn mask_api_key_write_only_reveals_only_last_four_chars() {
        assert_eq!(
            mask_api_key_write_only(Some("ol_cloud_demo_masked_sM5P"), false),
            "••••••••••••sM5P"
        );
        assert_eq!(mask_api_key_write_only(Some("abcd"), false), "••••••••••••");
        assert_eq!(mask_api_key_write_only(None, false), "(not set)");
        assert_eq!(
            mask_api_key_write_only(Some("   "), true),
            "•••••••••••• (env)"
        );
    }

    #[test]
    fn friendly_tool_label_maps_aec_capabilities_and_workers() {
        assert_eq!(
            friendly_tool_label("aec.query_elements"),
            "Inspecting BIM model"
        );
        assert_eq!(
            friendly_tool_label("aec.get_cost_summary"),
            "Calculating 5D BOQ"
        );
        assert_eq!(
            friendly_tool_label("aec.propose_add_wall"),
            "Staging Spatial Diff"
        );
        assert_eq!(friendly_tool_label("aec.audit_model"), "Auditing BIM model");
        assert_eq!(
            friendly_tool_label("aec.set_camera"),
            "Adjusting camera view"
        );
        assert_eq!(
            friendly_tool_label("run_tool:aec.analyze_sewerage"),
            "Checking sanitary sewerage"
        );
        assert_eq!(friendly_tool_label("read_state"), "Checking project state");
        assert_eq!(
            friendly_tool_label("delegate_worker:modeler"),
            "Running specialist worker"
        );
    }

    #[test]
    fn coalescing_forwarder_batches_rapid_token_deltas_within_33ms() -> Result<(), AppError> {
        let rt = shared_axp_tokio_rt()?;
        rt.block_on(async {
            let (raw_tx, raw_rx) = tokio::sync::mpsc::unbounded_channel();
            let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
            let forwarder = tokio::spawn(run_coalescing_forwarder(raw_rx, ui_tx, Instant::now()));

            let _ = raw_tx.send(AssistantStreamEvent::TokenDelta {
                delta: "Checked ".to_owned(),
            });
            let _ = raw_tx.send(AssistantStreamEvent::TokenDelta {
                delta: "Column ".to_owned(),
            });
            let _ = raw_tx.send(AssistantStreamEvent::TokenDelta {
                delta: "C-204.".to_owned(),
            });
            tokio::time::sleep(Duration::from_millis(55)).await;
            let _ = raw_tx.send(AssistantStreamEvent::AssistantReply {
                reply: "Checked Column C-204.".to_owned(),
                rounds: 1,
            });
            drop(raw_tx);

            let mut events = Vec::new();
            while let Some(ev) = ui_rx.recv().await {
                events.push(ev);
            }
            let _ = forwarder.await;

            assert_eq!(
                events,
                vec![
                    CoalescedUiEvent::TokenBatch("Checked Column C-204.".to_owned()),
                    CoalescedUiEvent::AssistantReply("Checked Column C-204.".to_owned()),
                ]
            );
        });
        Ok(())
    }

    #[test]
    fn full_model_audit_playbook_formats_markdown_table() {
        let engine = BimSessionEngine::new_seeded_demo();
        let report = run_full_model_audit(&engine);
        let md = format_model_audit_markdown(&report);
        assert!(md.contains("### Full Code & Clash Audit"));
        assert!(md.contains("| Auditor | Metric | Findings |"));
        assert!(md.contains("| BIM Hygiene |"));
    }
}
