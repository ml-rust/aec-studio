//! Pure-Rust Dioxus Native desktop AEC/BIM studio (`AEC Studio`) built on `aecr`.

#![forbid(unsafe_code)]

pub mod ai_bridge;
pub mod assistant_state;
pub mod authoring;
pub mod automation;
pub mod cde;
pub mod civil_detail;
pub mod command_bar;
pub mod components;
pub mod dxf_underlay;
pub mod electrical_detail;
pub mod error;
pub mod fonts;
pub mod gpu_compositor;
pub mod gpu_sentinel;
pub mod io;
pub mod mep_detail;
pub mod multiphysics_detail;
pub mod rebar_detail;
pub mod screenshots;
pub mod shortcuts;
pub mod state;
pub mod sync_http;
pub mod thermal_detail;
pub mod units;
pub mod viewport_bridge;
pub mod virtual_table;
pub mod walkthrough;

pub use ai_bridge::{
    AiLogEntry, list_mcp_tools, run_ai_boq_summary, run_ai_tool_call, run_ai_tool_json,
};
pub use assistant_state::{
    AssistantMessage, AssistantRole, AssistantTab, AssistantUiState, ContextMention,
    ContextMentionKind, PersistentAssistantRuntime, PopupDragMode, PopupDragState, PopupRect,
    SidebarDragItem, ToolTraceEntry, config_dir_path, default_llm_config_path,
    default_session_rkyv_path, format_token_count, shared_axp_tokio_rt,
};
pub use authoring::{
    AlignmentGuide, AuthoringSession, AuthoringTool, DEFAULT_AUTHORING_SNAP_TOLERANCE_M,
    WallLocationLine, ray_intersect_z_plane, snap_ray_to_point_cloud, wall_centerline_offset_m,
};
pub use automation::{
    AutomationManifest, AutomationServerGuard, automation_run_dir, build_studio_automation_state,
    compute_ui_tree, is_automation_enabled, latest_manifest_path, prune_stale_manifests,
    start_automation_server, start_automation_server_in, sync_automation_snapshots,
};
pub use cde::{CdeSession, PromotionDecision};
pub use command_bar::{ParsedCommand, execute_command_line, parse_command_line};
pub use components::{
    AssistantDrawer, DetachedAssistantProps, DetachedAssistantRoot, DetachedPlanProps,
    DetachedPlanRoot, DetachedScheduleProps, DetachedScheduleRoot, DetachedWindowMode, RootApp,
    StudioRoot, StudioRootProps, detach_studio_window,
};
pub use dxf_underlay::{DxfUnderlay, DxfUnderlaySegment, DxfUnits};
pub use error::AppError;
pub use fonts::{
    GEIST_BOLD_TTF, GEIST_MEDIUM_TTF, GEIST_REGULAR_TTF, GEIST_SEMIBOLD_TTF, JETBRAINS_MONO_TTF,
    build_bundled_font_context, font_override_css, register_bundled_fonts,
};
pub use gpu_compositor::{
    FrameUniforms, GpuCompositor, InstanceBatch, MeshSlice, PointCloudFrameUniforms,
    PointCloudGpuRing, PointCloudSlotTracker, PointCloudTilePayload, PointGpuVertex,
    PointSlotAllocation, PointSlotUniform, compute_rte_tile_cam_offset, pack_rgba8,
};
pub use gpu_sentinel::{
    GpuFallbackBanner, SentinelAction, dismiss_fallback_banner, fallback_banner,
    mark_first_frame_rendered, prepare_startup_sentinel,
};
pub use io::{
    DEFAULT_POINT_CLOUD_CACHE_BYTES, PavilionDuctSummary, PointCloudStreamHandle,
    SheetExportFormat, autosave_project_draft, build_point_cloud_stream_from_samples,
    clear_project_draft_wal, compile_plan_sheet_bytes, export_boq_csv, export_ifc_file,
    export_member_rebar_ifc43, export_selected_rebar_ifc43, export_sheet_file, export_sld_svg_file,
    import_ifc_file, load_point_cloud_e57_stream, load_point_cloud_las_stream, open_project_store,
    pavilion_duct_summary, pick_export_file_path, pick_import_ifc_path, pick_open_aecr_path,
    pick_save_aecr_path, recover_project_store, save_project_store, set_headless_file_dialogs,
};
pub use multiphysics_detail::{
    MultiphysicsAuditReport, run_multiphysics_suite, summarize_from_tier2,
};
pub use shortcuts::{
    KeyChord, NudgeStepKind, ShortcutAction, TWO_LETTER_CHORD_TIMEOUT_MS,
    is_two_letter_chord_prefix, match_shortcut, match_shortcut_for_focus, match_two_letter_chord,
    resolve_two_letter_chord_step,
};
pub use state::{
    AppState, AppearanceProfile, AppearanceRule, CameraSignalState, CurtainWallEditAction, DockTab,
    DraftRecoveryBanner, FamilyStudioState, FormulaMatrixRow, MeasureResult, MeasureState,
    NavigationMode, PointCloudDeviationVm, SelectionSignalState, StudioView, SunPathState,
    ThemeMode, WorkspaceRole,
};
pub use sync_http::{
    sync_health, sync_remote_borrow, sync_remote_pull, sync_remote_push, sync_remote_push_as,
    sync_remote_release,
};
pub use units::{DisplayUnitSystem, format_input_si, format_length_si, parse_length_to_si};
pub use viewport_bridge::{
    AecrViewportWidget, SharedViewportBridge, ViewportBridgeState, ViewportSnapshot,
    bridge_scale_factor, diagnostic_missing_material_rgba, logical_to_physical_coords,
    physical_to_logical_size, render_cpu_rgba8, sanitize_scale_factor,
};
pub use virtual_table::{
    ColumnarFilterCache, ColumnarTextIndex, VirtualRowBuffer, VirtualSlice, VirtualTableWindow,
    compute_virtual_slice,
};
#[cfg(feature = "video")]
pub use walkthrough::export_walkthrough_mp4;
pub use walkthrough::{
    WalkthroughExportConfig, WalkthroughExportReport, default_pavilion_camera_path,
};
