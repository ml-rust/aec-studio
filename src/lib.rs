//! Pure-Rust Dioxus Native desktop AEC/BIM studio (`AEC Studio`) built on `aecr`.

#![forbid(unsafe_code)]

pub mod ai_bridge;
pub mod ai_client;
pub mod assistant_state;
pub mod authoring;
pub mod automation;
pub mod axp;
pub mod cde;
pub mod civil_detail;
pub mod command_bar;
pub mod components;
pub mod dxf_underlay;
pub mod electrical_detail;
pub mod error;
pub mod fonts;
pub mod gpu_compositor;
pub mod io;
pub mod live_mcp;
pub mod mep_detail;
pub mod rebar_detail;
pub mod screenshots;
pub mod shortcuts;
pub mod state;
pub mod sync_http;
pub mod thermal_detail;
pub mod viewport_bridge;
pub mod virtual_table;

pub use ai_bridge::{
    AiLogEntry, list_mcp_tools, run_ai_boq_summary, run_ai_tool_call, run_ai_tool_json,
};
pub use ai_client::{
    AiCompletionOutcome, AiEndpointConfig, apply_ai_outcome, axp_meta_tool_definitions,
    build_axp_chat_request, build_chat_request, parse_chat_tool_calls, send_ai_prompt,
};
pub use assistant_state::{
    AssistantMessage, AssistantRole, AssistantTab, AssistantUiState, ContextMention,
    ContextMentionKind, PersistentAssistantRuntime, PopupDragMode, PopupDragState, PopupRect,
    SidebarDragItem, ToolTraceEntry, config_dir_path, default_llm_config_path,
    default_session_rkyv_path, format_token_count, shared_axp_tokio_rt,
};
pub use authoring::{
    AuthoringSession, AuthoringTool, DEFAULT_AUTHORING_SNAP_TOLERANCE_M, ray_intersect_z_plane,
};
pub use automation::{
    AutomationManifest, AutomationServerGuard, automation_run_dir, build_studio_automation_state,
    compute_ui_tree, is_automation_enabled, latest_manifest_path, prune_stale_manifests,
    start_automation_server, start_automation_server_in, sync_automation_snapshots,
};
pub use axp::{AecAxpHost, build_loopback_axp_router};
pub use cde::{CdeSession, PromotionDecision};
pub use command_bar::{ParsedCommand, execute_command_line, parse_command_line};
pub use components::{RootApp, StudioRoot, StudioRootProps};
pub use dxf_underlay::{DxfUnderlay, DxfUnderlaySegment, DxfUnits};
pub use error::AppError;
pub use fonts::{
    INTER_MEDIUM_TTF, INTER_REGULAR_TTF, JETBRAINS_MONO_TTF, build_bundled_font_context,
    register_bundled_fonts,
};
pub use gpu_compositor::{FrameUniforms, GpuCompositor};
pub use io::{
    PavilionDuctSummary, SheetExportFormat, autosave_project_draft, clear_project_draft_wal,
    compile_plan_sheet_bytes, export_boq_csv, export_ifc_file, export_member_rebar_ifc43,
    export_selected_rebar_ifc43, export_sheet_file, export_sld_svg_file, import_ifc_file,
    open_project_store, pavilion_duct_summary, pick_export_file_path, pick_import_ifc_path,
    pick_open_aecr_path, pick_save_aecr_path, recover_project_store, save_project_store,
    set_headless_file_dialogs,
};
pub use live_mcp::{handle_live_mcp_rpc, live_mcp_router, live_studio_mcp_tools};
pub use shortcuts::{KeyChord, ShortcutAction, match_shortcut, match_shortcut_for_focus};
pub use state::{
    AppState, AppearanceProfile, AppearanceRule, CameraSignalState, DockTab, DraftRecoveryBanner,
    MeasureResult, MeasureState, NavigationMode, SelectionSignalState, StudioView, ThemeMode,
    WorkspaceRole,
};
pub use sync_http::{
    sync_health, sync_remote_borrow, sync_remote_pull, sync_remote_push, sync_remote_push_as,
    sync_remote_release,
};
pub use viewport_bridge::{
    AecrViewportWidget, SharedViewportBridge, ViewportBridgeState, ViewportSnapshot,
    render_cpu_rgba8,
};
pub use virtual_table::{
    VirtualRowBuffer, VirtualSlice, VirtualTableWindow, compute_virtual_slice,
};
