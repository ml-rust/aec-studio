//! Root AEC Studio canonical 144px-chrome shell component.
//!
//! Layout stack:
//! - Top Bar (`44px`)
//! - Single Docked Action Toolstrip (`40px`)
//! - Middle Workbench Band (`248px` Left Browser | Center Viewport Stack with `32px` Tab Bar +
//!   Canvas + Collapsible `210px` Bottom Drawer | `288px` Right Inspector)
//! - Bottom Status Bar (`28px`)

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use aecr_axp::{ActivityBus, WindowGeometry};
use aecr_pig::{FamilyParamValue, SnapCandidate, SnapKind};
use aecr_view::{FACE_MAX_X, FACE_MAX_Z, ProjectionMode, RenderMode};
use dioxus_native::prelude::*;
use dioxus_native::winit::data_transfer::TypeHint;
use dioxus_native::winit::event::{ElementState, WindowEvent};
use dioxus_native::winit::event_loop::{AsyncRequestSerial, DndAction};
use dioxus_native::winit::keyboard::ModifiersState;
use dioxus_native::winit::window::Window;

use crate::assistant_state::{AssistantUiState, PopupDragState};
use crate::authoring::{AuthoringTool, DEFAULT_AUTHORING_SNAP_TOLERANCE_M};
use crate::automation::sync_automation_snapshots;
use crate::components::bottom_drawer::BottomDrawer;
use crate::components::command_palette::CommandPalette;
use crate::components::header::Header;
use crate::components::inspector::Inspector;
use crate::components::model_views::{
    AiDiffView, CivilSheetView, ClashCoordView, CodeAuditView, CommandLogView, CostBoq5DView,
    FamilyStudioView, PlanSheet2DView, PlanViewportPane, ScheduleView, SyncCdeView, TimeLinerView,
    VisualScriptView,
};
use crate::components::sidebar::Sidebar;
use crate::components::status_bar::StatusBar;
use crate::components::toolstrip::Toolstrip;
use crate::components::viewport::Viewport;
use crate::gpu_sentinel::{GpuFallbackBanner, dismiss_fallback_banner, fallback_banner};
use crate::shortcuts::{
    KeyChord, ShortcutAction, match_shortcut_for_focus, resolve_two_letter_chord_step,
};
use crate::state::{
    AppState, BottomDrawerTab, BrowserTab, DraftRecoveryBanner, InspectorTab, NavigationMode,
    OrthoViewMode, StudioView, ThemeMode, WorkspaceRole,
};
use crate::viewport_bridge::{SharedViewportBridge, new_shared_bridge, sync_bridge};

const TOKENS_CSS: &str = include_str!("../../assets/tokens.css");
const LAYOUT_CSS: &str = include_str!("../../assets/layout.css");
const THEME_CSS: &str = include_str!("../../assets/theme.css");

/// Launch configuration for [`StudioRoot`] allowing preset views, themes, and tool/panel states.
#[derive(Props, Clone, PartialEq, Eq)]
pub struct StudioRootProps {
    /// Initial workspace view rendered in the main studio canvas.
    #[props(default = StudioView::Model3D)]
    pub initial_view: StudioView,
    /// Initial color theme (`Dark` or `Light`).
    #[props(default = ThemeMode::Dark)]
    pub initial_theme: ThemeMode,
    /// Whether the `Ctrl+K` command palette modal starts open.
    #[props(default)]
    pub open_command_palette: bool,
    /// Initial active authoring tool (defaults to `Select`).
    #[props(default = AuthoringTool::Select)]
    pub initial_tool: AuthoringTool,
    /// Whether to seed an active `pending_start` anchor for live authoring ghost preview.
    #[props(default)]
    pub seed_authoring_ghost: bool,
    /// Whether the `[Model | Analysis | Rebar | MEP | Civil]` FEA overlay mode starts enabled.
    #[props(default)]
    pub initial_analysis_overlay: bool,
    /// Whether live 3D rebar cage and X-ray concrete mode starts enabled.
    #[props(default)]
    pub initial_show_rebar_cages: bool,
    /// Whether live 3D MEP ductwork, chilled water piping, and fire riser mode starts enabled.
    #[props(default)]
    pub initial_show_mep_systems: bool,
    /// Whether live 3D civil TIN terrain, road corridor, and OSD pond mode starts enabled.
    #[props(default)]
    pub initial_show_civil_site: bool,
    /// Whether live 3D electrical switchgear, rising busbar, cable trays, and LED panel mode starts enabled.
    #[props(default)]
    pub initial_show_electrical: bool,
    /// Whether live 3D thermal envelope OTTV/RTTV facade heat-gain mode starts enabled.
    #[props(default)]
    pub initial_show_thermal_envelope: bool,
    /// Initial Left Browser tab (`Model | Views | Coord`).
    #[props(default = BrowserTab::Model)]
    pub initial_browser_tab: BrowserTab,
    /// Initial Right Inspector tab (`Properties | Results | Meta`).
    #[props(default = InspectorTab::Properties)]
    pub initial_inspector_tab: InspectorTab,
    /// Initial collapsible bottom drawer tab (`None` = closed).
    #[props(default)]
    pub initial_bottom_drawer: Option<BottomDrawerTab>,
    /// Whether the Electrical SLD bottom drawer starts toggled to the DB-L02 Panel Schedule view.
    #[props(default)]
    pub initial_electrical_panel_schedule: bool,
    /// Whether side-by-side multi-view split (`Level 02 Plan` + `3D Structure`) starts active.
    #[props(default)]
    pub initial_multiview_split: bool,
    /// Whether the 3D section box starts enabled (cut through Level 02).
    #[props(default)]
    pub initial_section_cut: bool,
    /// Optional element name to select on launch (e.g. `"Beam B-201"` for FEA results).
    #[props(default)]
    pub initial_selected_name: Option<&'static str>,
    /// Whether to seed placed showcase families (Plaza Bench, Gable Roof, Straight Stair) and
    /// open `PlaceFamily` mode for the `studio-family-library` screenshot.
    #[props(default)]
    pub seed_family_library_demo: bool,
    /// Whether the floating AI Assistant drawer starts open on launch.
    #[props(default)]
    pub initial_assistant_open: bool,
    /// Whether to seed a representative AI Assistant demonstration transcript with Markdown table,
    /// collapsed action trace pill, and attached `@mention` chip for headless screenshot capture.
    #[props(default)]
    pub seed_assistant_demo: bool,
}

/// Returns the discipline-aware title for the active 3D viewport tab.
#[must_use]
pub const fn active_3d_tab_title(
    show_mep_systems: bool,
    show_civil_site: bool,
    show_electrical: bool,
    show_thermal_envelope: bool,
    show_rebar_cages: bool,
) -> &'static str {
    if show_mep_systems {
        "3D MEP"
    } else if show_civil_site {
        "3D Civil"
    } else if show_electrical {
        "3D Electrical"
    } else if show_thermal_envelope {
        "3D Thermal"
    } else if show_rebar_cages {
        "3D Rebar"
    } else {
        "3D Structure"
    }
}

/// Top-level zero-arg Dioxus Native component for desktop launcher and default tests.
#[component]
pub fn RootApp() -> Element {
    rsx! {
        StudioRoot {
            initial_view: StudioView::Model3D,
            initial_theme: ThemeMode::Dark,
        }
    }
}

/// Canonical 144px-chrome AEC Studio shell.
#[component]
pub fn StudioRoot(props: StudioRootProps) -> Element {
    let initial_view = props.initial_view;
    let initial_theme = props.initial_theme;
    let open_command_palette = props.open_command_palette;
    let initial_tool = props.initial_tool;
    let seed_authoring_ghost = props.seed_authoring_ghost;
    let initial_analysis_overlay = props.initial_analysis_overlay;
    let initial_show_rebar_cages = props.initial_show_rebar_cages;
    let initial_show_mep_systems = props.initial_show_mep_systems;
    let initial_show_civil_site = props.initial_show_civil_site;
    let initial_show_electrical = props.initial_show_electrical;
    let initial_show_thermal_envelope = props.initial_show_thermal_envelope;
    let initial_browser_tab = props.initial_browser_tab;
    let initial_inspector_tab = props.initial_inspector_tab;
    let initial_bottom_drawer = props.initial_bottom_drawer;
    let initial_electrical_panel_schedule = props.initial_electrical_panel_schedule;
    let initial_multiview_split = props.initial_multiview_split;
    let initial_section_cut = props.initial_section_cut;
    let initial_selected_name = props.initial_selected_name;
    let seed_family_library_demo = props.seed_family_library_demo;
    let initial_assistant_open = props.initial_assistant_open;
    let seed_assistant_demo = props.seed_assistant_demo;
    let external_activity_bus = try_consume_context::<Option<Arc<ActivityBus>>>()
        .flatten()
        .or_else(try_consume_context::<Arc<ActivityBus>>);

    let init_result = use_hook(|| {
        AppState::with_rich_demo_scene()
            .map(|mut s| {
                if let Some(bus) = external_activity_bus {
                    s.activity_bus = bus;
                }
                s.set_viewport_size(904, 728);
                s.set_theme(initial_theme);
                s.set_studio_view(initial_view);
                s.set_command_palette_open(open_command_palette);
                s.set_browser_tab(initial_browser_tab);
                s.set_inspector_tab(initial_inspector_tab);
                s.set_bottom_drawer_tab(initial_bottom_drawer);
                s.set_multiview_split(initial_multiview_split);
                if initial_multiview_split {
                    s.camera.distance = 42.0;
                    s.bump_overlay_revision_pub();
                }
                if initial_view == StudioView::TimeLiner && initial_selected_name.is_none() {
                    s.select_node(None);
                }
                if let Some(target_name) = initial_selected_name
                    && let Some(found_id) = s
                        .bus
                        .graph()
                        .nodes()
                        .values()
                        .find(|n| n.name == target_name)
                        .map(|n| n.id)
                {
                    s.select_node(Some(found_id));
                }
                if initial_tool != AuthoringTool::Select {
                    s.set_authoring_tool(initial_tool);
                    if seed_authoring_ghost {
                        s.authoring.pending_start = Some([6.0, 3.0, 3.6]);
                        s.authoring.preview_cursor = Some([12.0, 3.0, 3.6]);
                        s.authoring.last_snap = Some(SnapCandidate {
                            kind: SnapKind::Midpoint,
                            point: [12.0, 3.0, 3.6],
                            distance_m: 0.0,
                            source_node: None,
                            secondary_node: None,
                        });
                        s.bump_overlay_revision_pub();
                    }
                }
                if initial_analysis_overlay {
                    let _ = s.run_tier2_verification();
                    s.set_analysis_overlay(true);
                }
                if initial_show_rebar_cages {
                    s.set_show_rebar_cages(true);
                }
                if initial_show_mep_systems {
                    s.set_workspace_role(WorkspaceRole::Mep);
                    s.set_show_mep_systems(true);
                    if initial_selected_name.is_none() && !s.selected.is_empty() {
                        s.select_node(None);
                    }
                }
                if initial_show_civil_site {
                    s.set_workspace_role(WorkspaceRole::Civil);
                    s.set_show_civil_site(true);
                    if initial_selected_name.is_none() && !s.selected.is_empty() {
                        s.select_node(None);
                    }
                }
                if initial_show_electrical {
                    s.set_workspace_role(WorkspaceRole::Mep);
                    s.set_show_electrical(true);
                    if initial_selected_name.is_none() && !s.selected.is_empty() {
                        s.select_node(None);
                    }
                }
                if initial_show_thermal_envelope {
                    s.set_workspace_role(WorkspaceRole::Mep);
                    s.set_show_thermal_envelope(true);
                    if initial_selected_name.is_none() && !s.selected.is_empty() {
                        s.select_node(None);
                    }
                }
                if initial_section_cut {
                    s.toggle_section_box();
                    let _ = s.set_section_face_offset(FACE_MAX_X, 12.60);
                    let _ = s.set_section_face_offset(FACE_MAX_Z, 6.90);
                    if initial_selected_name.is_none()
                        && let Some(c203_id) = s
                            .bus
                            .graph()
                            .nodes()
                            .values()
                            .find(|n| n.name == "Column C-203")
                            .map(|n| n.id)
                    {
                        s.select_node(Some(c203_id));
                    }
                }
                if seed_family_library_demo {
                    s.set_workspace_role(WorkspaceRole::Architecture);
                    s.authoring.snap_tolerance_m = 0.0;

                    // Full-footprint 18.0 m x 12.0 m gable pitched roof (+0.6 m eaves/rake overhangs)
                    // seated cleanly above the Roof Slab top (z = 11.02) to avoid Z-fighting.
                    s.set_placement_level("Roof");
                    s.set_placement_rotation_deg(0);
                    s.select_library_family("roof-gable-pitched", "25deg-metal");
                    let mut roof_overrides = BTreeMap::new();
                    roof_overrides.insert("width_m".to_owned(), FamilyParamValue::LengthM(18.0));
                    roof_overrides.insert("depth_m".to_owned(), FamilyParamValue::LengthM(12.0));
                    roof_overrides.insert("height_m".to_owned(), FamilyParamValue::LengthM(3.0));
                    let _ = s.place_family_with_overrides(
                        "roof-gable-pitched",
                        "25deg-metal",
                        [0.0, 0.0, 11.05],
                        false,
                        roof_overrides,
                    );

                    // Architectural concrete plaza paving aprons (z = -0.10..0.0) in front of the
                    // building and beneath the East stair landing.
                    let _ = s.create_box_solid(
                        "Plaza Concrete Apron",
                        [-0.30, -6.80, -0.10],
                        [25.30, 6.50, 0.10],
                    );
                    let _ = s.create_box_solid(
                        "East Stair Concrete Apron",
                        [18.30, -0.30, -0.10],
                        [6.70, 5.10, 0.10],
                    );

                    // Straight RC stair connected flush into the East edge of Level 02 Slab (X = 18.25,
                    // Z = 3.60..3.82) centered in bay 4A-4B (Y = 2.40..3.60), landing on z = 0.0 apron.
                    s.set_placement_level("Level 01");
                    s.select_library_family("stair-straight-rc", "1200-commercial");
                    s.set_placement_rotation_deg(90);
                    let mut stair_overrides = BTreeMap::new();
                    stair_overrides.insert("height_m".to_owned(), FamilyParamValue::LengthM(3.82));
                    let _ = s.place_family_with_overrides(
                        "stair-straight-rc",
                        "1200-commercial",
                        [24.13, 2.40, 0.0],
                        false,
                        stair_overrides,
                    );

                    // Precast concrete plaza bench & raised-planter broadleaf shade tree seated on
                    // the concrete plaza apron, clear of grid bubbles and right inspector divider.
                    s.set_placement_rotation_deg(0);
                    s.select_library_family("furn-plaza-bench", "2200-backless");
                    let _ = s.handle_viewport_world_click([8.2, -3.2, 0.0]);
                    s.select_library_family("site-broadleaf-tree", "medium-6m");
                    let _ = s.handle_viewport_world_click([19.95, -5.85, 0.0]);

                    s.authoring.snap_tolerance_m = DEFAULT_AUTHORING_SNAP_TOLERANCE_M;
                    s.select_node(None);
                    s.select_library_family("furn-plaza-bench", "2200-backless");
                    s.set_placement_level("Level 01");
                    s.authoring.preview_cursor = Some([4.5, -2.8, 0.0]);
                    s.set_browser_tab(BrowserTab::Library);
                    let _ = s.fit_view();
                }
                s
            })
            .map_err(|e| e.to_string())
    });

    let initial_state = match init_result {
        Ok(state) => state,
        Err(err) => {
            return rsx! {
                style { "{TOKENS_CSS}" }
                style { "{LAYOUT_CSS}" }
                style { "{THEME_CSS}" }
                if let Some(ref css) = crate::fonts::font_override_css() {
                    style { "{css}" }
                }
                div { class: "studio-shell", "data-theme": initial_theme.as_attr(),
                    div { class: "empty-hint", "Failed to initialize AEC Studio: {err}" }
                }
            };
        }
    };

    let mut state = use_context_provider(|| Signal::new(initial_state));
    let mut camera_signal = use_context_provider(|| {
        let snapshot = state.peek();
        Signal::new(snapshot.camera_signal_state())
    });
    let mut selection_signal = use_context_provider(|| {
        let snapshot = state.peek();
        Signal::new(snapshot.selection_signal_state())
    });
    let bridge: CopyValue<SharedViewportBridge> = use_context_provider(|| {
        let snapshot = state.peek();
        CopyValue::new(new_shared_bridge(&snapshot))
    });
    let mut assistant_state: Signal<AssistantUiState> = use_context_provider(|| {
        let mut ui = if seed_assistant_demo {
            AssistantUiState::default()
        } else {
            AssistantUiState::with_persisted_config()
        };
        ui.open = initial_assistant_open;
        if seed_assistant_demo {
            crate::screenshots::seed_assistant_demo_conversation(&mut ui);
        }
        Signal::new(ui)
    });
    let mut popup_drag: Signal<Option<PopupDragState>> = use_context_provider(|| Signal::new(None));
    let mut gpu_fallback_banner: Signal<Option<GpuFallbackBanner>> = use_signal(fallback_banner);

    let (
        active_view,
        active_theme,
        palette_open,
        multiview_split,
        has_drawer,
        tab_3d_title,
        plan_pane_title,
        plan_pane_scale,
        pending_recovery,
        status_message,
    ) = {
        let current = state.read();
        sync_bridge(&bridge.read(), &current);
        sync_automation_snapshots(&current, &assistant_state.peek(), None);
        let next_cam = current.camera_signal_state();
        if *camera_signal.peek() != next_cam {
            camera_signal.set(next_cam);
        }
        let next_sel = current.selection_signal_state();
        if *selection_signal.peek() != next_sel {
            selection_signal.set(next_sel);
        }
        let (_, plan_lvl_name, plan_lvl_elev) = current.active_plan_level();
        let ortho_mode = current.ortho_view_mode;
        let plan_title = match ortho_mode {
            OrthoViewMode::Plan => {
                if plan_lvl_elev.abs() < 1e-6 {
                    format!("{plan_lvl_name} Plan (0.0 m)")
                } else {
                    format!("{plan_lvl_name} Plan ({plan_lvl_elev:+.1} m)")
                }
            }
            OrthoViewMode::SectionAA => "Section A–A · X–Z Cut".to_owned(),
            OrthoViewMode::NorthElevation => "North Elevation · Grids 1–4".to_owned(),
            OrthoViewMode::Callout => {
                let focus_name = current
                    .selected_ids
                    .last()
                    .and_then(|&id| current.bus.graph().get(id))
                    .map_or("Column C-204", |n| n.name.as_str());
                format!("Callout · {focus_name}")
            }
        };
        let plan_scale = ortho_mode.scale_label();
        (
            current.studio_view,
            current.theme,
            current.command_palette_open,
            current.multiview_split,
            current.bottom_drawer_tab.is_some(),
            active_3d_tab_title(
                current.show_mep_systems,
                current.show_civil_site,
                current.show_electrical,
                current.show_thermal_envelope,
                current.show_rebar_cages,
            ),
            plan_title,
            plan_scale,
            current.pending_draft_recovery.clone(),
            current.status_message.clone(),
        )
    };

    let show_inspector = matches!(active_view, StudioView::Model3D);
    let body_class = if show_inspector {
        "studio-body studio-body-3col"
    } else {
        "studio-body studio-body-2col"
    };

    let has_window = try_consume_context::<Arc<dyn Window>>().is_some();

    rsx! {
        style { "{TOKENS_CSS}" }
        style { "{LAYOUT_CSS}" }
        style { "{THEME_CSS}" }
        if let Some(ref css) = crate::fonts::font_override_css() {
            style { "{css}" }
        }
        if has_window {
            GlobalShortcutsHost {}
        }
        div {
            class: "studio-shell",
            "data-theme": active_theme.as_attr(),
            onmouseup: move |_| {
                if popup_drag.peek().is_some() {
                    popup_drag.set(None);
                }
                if assistant_state.peek().sidebar_drag_item.is_some() {
                    assistant_state.write().sidebar_drag_item = None;
                }
            },
            Header {}
            Toolstrip {}
            div { class: "{body_class}",
                Sidebar {}
                div { class: "studio-center-col",
                    if let Some(banner) = pending_recovery {
                        DraftRecoveryBannerBar { banner }
                    }
                    if let Some(gpu_banner) = gpu_fallback_banner.read().clone() {
                        GpuFallbackBannerBar {
                            banner: gpu_banner,
                            on_dismiss: move |_| {
                                dismiss_fallback_banner();
                                gpu_fallback_banner.set(None);
                            },
                        }
                    }
                    if is_error_status_message(&status_message) {
                        ErrorToastBannerBar { message: status_message }
                    }
                    CenterTabBar {}
                    main { class: "studio-center-main",
                        match active_view {
                            StudioView::Model3D => {
                                if multiview_split {
                                    rsx! {
                                        div { class: "multiview-split-grid",
                                            div { class: "multiview-pane",
                                                div { class: "multiview-pane-header",
                                                    span { class: "field-value-mono", "{plan_pane_title}" }
                                                    div { class: "multiview-pane-actions",
                                                        span { class: "pill-badge badge-muted tabular-nums", "{plan_pane_scale}" }
                                                        button {
                                                            class: "pane-icon-btn",
                                                            title: "Maximize Plan Sheet",
                                                            onclick: move |_| {
                                                                let mut app = state.write();
                                                                app.set_multiview_split(false);
                                                                app.set_studio_view(StudioView::PlanSheet2D);
                                                                sync_bridge(&bridge.read(), &app);
                                                            },
                                                            svg {
                                                                class: "studio-icon",
                                                                width: "10",
                                                                height: "10",
                                                                view_box: "0 0 16 16",
                                                                fill: "none",
                                                                stroke: "currentColor",
                                                                stroke_width: "1.7",
                                                                stroke_linecap: "round",
                                                                stroke_linejoin: "round",
                                                                polyline { points: "10 2 14 2 14 6" }
                                                                polyline { points: "6 14 2 14 2 10" }
                                                                line { x1: "14", y1: "2", x2: "9.5", y2: "6.5" }
                                                                line { x1: "2", y1: "14", x2: "6.5", y2: "9.5" }
                                                            }
                                                        }
                                                        button {
                                                            class: "pane-icon-btn",
                                                            title: "Close Split Pane",
                                                            onclick: move |_| {
                                                                let mut app = state.write();
                                                                app.set_multiview_split(false);
                                                                app.camera.distance = 28.0;
                                                                app.bump_overlay_revision_pub();
                                                                sync_bridge(&bridge.read(), &app);
                                                            },
                                                            "×"
                                                        }
                                                    }
                                                }
                                                PlanViewportPane {}
                                            }
                                            div { class: "multiview-pane",
                                                div { class: "multiview-pane-header",
                                                    span { class: "field-value-mono", "{tab_3d_title} — Meridian Office" }
                                                    div { class: "multiview-pane-actions",
                                                        span { class: "pill-badge badge-accent", "3D" }
                                                        button {
                                                            class: "pane-icon-btn",
                                                            title: "Maximize 3D View",
                                                            onclick: move |_| {
                                                                let mut app = state.write();
                                                                app.set_multiview_split(false);
                                                                app.camera.distance = 28.0;
                                                                app.bump_overlay_revision_pub();
                                                                sync_bridge(&bridge.read(), &app);
                                                            },
                                                            svg {
                                                                class: "studio-icon",
                                                                width: "10",
                                                                height: "10",
                                                                view_box: "0 0 16 16",
                                                                fill: "none",
                                                                stroke: "currentColor",
                                                                stroke_width: "1.7",
                                                                stroke_linecap: "round",
                                                                stroke_linejoin: "round",
                                                                polyline { points: "10 2 14 2 14 6" }
                                                                polyline { points: "6 14 2 14 2 10" }
                                                                line { x1: "14", y1: "2", x2: "9.5", y2: "6.5" }
                                                                line { x1: "2", y1: "14", x2: "6.5", y2: "9.5" }
                                                            }
                                                        }
                                                    }
                                                }
                                                Viewport {}
                                            }
                                        }
                                    }
                                } else {
                                    rsx! { Viewport {} }
                                }
                            }
                            StudioView::PlanSheet2D => rsx! { PlanSheet2DView {} },
                            StudioView::CivilSheet => rsx! { CivilSheetView {} },
                            StudioView::CostBoq5D => rsx! { CostBoq5DView {} },
                            StudioView::Schedule => rsx! { ScheduleView {} },
                            StudioView::CodeAudit => rsx! { CodeAuditView {} },
                            StudioView::AiDiff => rsx! { AiDiffView {} },
                            StudioView::SyncCde => rsx! { SyncCdeView {} },
                            StudioView::ClashCoord => rsx! { ClashCoordView {} },
                            StudioView::TimeLiner => rsx! { TimeLinerView {} },
                            StudioView::VisualScript => rsx! { VisualScriptView {} },
                            StudioView::CommandLog => rsx! { CommandLogView {} },
                            StudioView::FamilyStudio => rsx! { FamilyStudioView {} },
                        }
                    }
                    if has_drawer {
                        BottomDrawer { initial_panel_schedule: initial_electrical_panel_schedule }
                    }
                }
                if show_inspector {
                    Inspector {}
                }
            }
            StatusBar {}
            if palette_open {
                CommandPalette {}
            }
        }
    }
}

/// Canonical `32px` multi-view tab bar atop the center viewport stack.
#[component]
fn CenterTabBar() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (
        active_view,
        multiview_split,
        section_enabled,
        analysis_overlay,
        show_rebar_cages,
        show_mep_systems,
        show_civil_site,
        show_electrical,
        show_thermal_envelope,
        render_mode,
        is_ortho,
    ) = {
        let app = state.read();
        (
            app.studio_view,
            app.multiview_split,
            app.section_enabled,
            app.analysis_overlay,
            app.show_rebar_cages,
            app.show_mep_systems,
            app.show_civil_site,
            app.show_electrical,
            app.show_thermal_envelope,
            app.render_mode,
            matches!(app.camera.projection, ProjectionMode::Orthographic { .. }),
        )
    };

    let is_3d_active = active_view == StudioView::Model3D;
    let any_overlay = analysis_overlay
        || show_rebar_cages
        || show_mep_systems
        || show_civil_site
        || show_electrical
        || show_thermal_envelope;
    let tab_3d_title = active_3d_tab_title(
        show_mep_systems,
        show_civil_site,
        show_electrical,
        show_thermal_envelope,
        show_rebar_cages,
    );

    let render_modes = [
        (RenderMode::PbrLite, "PBR"),
        (RenderMode::Clay, "Clay"),
        (RenderMode::Wireframe, "Wire"),
        (RenderMode::DiffOverlay, "Diff"),
    ];

    let tab_cls = |active: bool| -> &'static str {
        if active {
            "vp-tab vp-tab-active"
        } else {
            "vp-tab"
        }
    };

    let seg_cls = |active: bool| -> &'static str {
        if active {
            "vp-seg-btn vp-seg-btn-active"
        } else {
            "vp-seg-btn"
        }
    };

    rsx! {
        div { class: "center-tab-bar",
            div { class: "vp-tabs-left",
                button {
                    class: tab_cls(
                        active_view == StudioView::Model3D && !multiview_split && !section_enabled,
                    ),
                    onclick: move |_| {
                        let mut app = state.write();
                        app.set_multiview_split(false);
                        if app.section_enabled {
                            app.toggle_section_box();
                        }
                        app.set_studio_view(StudioView::Model3D);
                        sync_bridge(&bridge.read(), &app);
                    },
                    "{tab_3d_title}"
                }
                if active_view == StudioView::Model3D && !multiview_split && section_enabled {
                    button {
                        class: "vp-tab vp-tab-active",
                        "Section A-A"
                    }
                }
                button {
                    class: tab_cls(active_view == StudioView::Model3D && multiview_split),
                    onclick: move |_| {
                        let mut app = state.write();
                        app.set_studio_view(StudioView::Model3D);
                        app.set_multiview_split(true);
                        sync_bridge(&bridge.read(), &app);
                    },
                    "Level 02 Plan"
                }
                button {
                    class: tab_cls(active_view == StudioView::PlanSheet2D),
                    onclick: move |_| {
                        let mut app = state.write();
                        app.set_multiview_split(false);
                        app.set_studio_view(StudioView::PlanSheet2D);
                        sync_bridge(&bridge.read(), &app);
                    },
                    "S-101"
                }
                button {
                    class: tab_cls(active_view == StudioView::CostBoq5D),
                    onclick: move |_| {
                        let mut app = state.write();
                        app.set_multiview_split(false);
                        app.set_studio_view(StudioView::CostBoq5D);
                        sync_bridge(&bridge.read(), &app);
                    },
                    "5D BOQ"
                }
                if !matches!(
                    active_view,
                    StudioView::Model3D | StudioView::PlanSheet2D | StudioView::CostBoq5D
                ) {
                    button {
                        class: "vp-tab vp-tab-active",
                        "{active_view.label()}"
                    }
                }
            }

            if is_3d_active {
                div { class: "vp-tabs-right",
                div { class: "vp-seg-group",
                    button {
                        class: seg_cls(!any_overlay),
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_analysis_overlay(false);
                            app.set_show_rebar_cages(false);
                            app.set_show_mep_systems(false);
                            app.set_show_civil_site(false);
                            app.set_show_electrical(false);
                            app.set_show_thermal_envelope(false);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Model"
                    }
                    button {
                        class: seg_cls(analysis_overlay),
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_analysis_overlay(true);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Analysis"
                    }
                    button {
                        class: seg_cls(show_rebar_cages),
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_show_rebar_cages(true);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Rebar"
                    }
                    button {
                        class: seg_cls(show_mep_systems),
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_workspace_role(WorkspaceRole::Mep);
                            app.set_authoring_tool(AuthoringTool::Select);
                            app.set_show_mep_systems(true);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "MEP"
                    }
                    button {
                        class: seg_cls(show_electrical),
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_workspace_role(WorkspaceRole::Mep);
                            app.set_authoring_tool(AuthoringTool::Select);
                            app.set_show_electrical(true);
                            app.set_bottom_drawer_tab(Some(BottomDrawerTab::ElectricalSld));
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Elec"
                    }
                    button {
                        class: seg_cls(show_civil_site),
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_workspace_role(WorkspaceRole::Civil);
                            app.set_authoring_tool(AuthoringTool::Select);
                            app.set_show_civil_site(true);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Civil"
                    }
                    button {
                        class: seg_cls(show_thermal_envelope),
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_workspace_role(WorkspaceRole::Mep);
                            app.set_authoring_tool(AuthoringTool::Select);
                            app.set_show_thermal_envelope(true);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Therm"
                    }
                }

                div { class: "vp-seg-group",
                    for (mode, label) in render_modes {
                        button {
                            key: "rm-{label}",
                            class: seg_cls(!any_overlay && render_mode == mode),
                            onclick: move |_| {
                                let mut app = state.write();
                                app.set_analysis_overlay(false);
                                app.set_show_rebar_cages(false);
                                app.set_show_mep_systems(false);
                                app.set_show_civil_site(false);
                                app.set_show_electrical(false);
                                app.set_show_thermal_envelope(false);
                                app.set_render_mode(mode);
                                sync_bridge(&bridge.read(), &app);
                            },
                            "{label}"
                        }
                    }
                }

                div { class: "vp-seg-group",
                    button {
                        class: seg_cls(!is_ortho),
                        onclick: move |_| {
                            let mut app = state.write();
                            if matches!(app.camera.projection, ProjectionMode::Orthographic { .. })
                                && let Err(err) = app.toggle_projection()
                            {
                                app.status_message = format!("Projection error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Persp"
                    }
                    button {
                        class: seg_cls(is_ortho),
                        onclick: move |_| {
                            let mut app = state.write();
                            if matches!(app.camera.projection, ProjectionMode::Perspective { .. })
                                && let Err(err) = app.toggle_projection()
                            {
                                app.status_message = format!("Projection error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Ortho"
                    }
                }
                }
            }
        }
    }
}

/// Returns `true` when `msg` represents an actionable error toast/status message.
#[must_use]
pub fn is_error_status_message(msg: &str) -> bool {
    let lower = msg.trim().to_ascii_lowercase();
    !lower.is_empty()
        && (lower.contains("error:")
            || lower.contains("failed:")
            || lower.starts_with("error ")
            || lower.starts_with("failed "))
}

/// Non-intrusive crash-recovery startup prompt rendered when `DRAFT_WAL` contains an unrecovered draft.
#[component]
fn DraftRecoveryBannerBar(banner: DraftRecoveryBanner) -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let badge_text = if banner.matches_head {
        "CRASH DRAFT READY"
    } else {
        "STALE DRAFT"
    };
    let summary_text = banner.summary;

    rsx! {
        div { class: "draft-recovery-banner",
            div { class: "draft-recovery-info",
                span { class: "pill-badge badge-warning", "{badge_text}" }
                input {
                    class: "draft-recovery-input tabular-nums",
                    r#type: "text",
                    readonly: true,
                    value: "{summary_text}",
                    onfocusin: move |_| state.write().set_text_input_focused(true),
                    onfocusout: move |_| state.write().set_text_input_focused(false),
                }
            }
            div { class: "draft-recovery-actions",
                button {
                    class: "btn btn-accept",
                    r#type: "button",
                    onclick: move |_| {
                        let mut app = state.write();
                        if let Err(err) = app.recover_pending_draft() {
                            app.status_message = format!("Draft recovery error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                    },
                    "Recover Draft"
                }
                button {
                    class: "btn btn-reject",
                    r#type: "button",
                    onclick: move |_| {
                        let mut app = state.write();
                        if let Err(err) = app.discard_pending_draft() {
                            app.status_message = format!("Discard draft error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                    },
                    "Discard Draft"
                }
            }
        }
    }
}

/// Dismissible banner surfaced when a prior GPU driver crash forced a backend step-down.
#[component]
fn GpuFallbackBannerBar(banner: GpuFallbackBanner, on_dismiss: EventHandler<()>) -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let log_path_display = banner.log_path.display().to_string();
    let diag_summary = banner.diagnostic_summary;

    rsx! {
        div { class: "gpu-fallback-banner",
            div { class: "gpu-fallback-info",
                span { class: "pill-badge badge-warning", "GPU FALLBACK" }
                span { class: "gpu-fallback-label",
                    "{banner.previous_backend} → {banner.active_backend}"
                }
                input {
                    class: "gpu-fallback-diag-input tabular-nums",
                    r#type: "text",
                    readonly: true,
                    value: "{diag_summary}",
                    onfocusin: move |_| state.write().set_text_input_focused(true),
                    onfocusout: move |_| state.write().set_text_input_focused(false),
                }
                span {
                    class: "gpu-fallback-log-path truncate tabular-nums",
                    title: "{log_path_display}",
                    "Log: {log_path_display}"
                }
            }
            div { class: "draft-recovery-actions",
                button {
                    class: "btn",
                    r#type: "button",
                    onclick: move |_| on_dismiss.call(()),
                    "Dismiss"
                }
            }
        }
    }
}

/// Dismissible error toast banner with selectable read-only copyable diagnostic details.
#[component]
fn ErrorToastBannerBar(message: String) -> Element {
    let mut state = use_context::<Signal<AppState>>();

    rsx! {
        div { class: "error-toast-banner",
            div { class: "error-toast-info",
                span { class: "pill-badge badge-danger", "ERROR" }
                input {
                    class: "error-toast-input tabular-nums",
                    r#type: "text",
                    readonly: true,
                    value: "{message}",
                    onfocusin: move |_| state.write().set_text_input_focused(true),
                    onfocusout: move |_| state.write().set_text_input_focused(false),
                }
            }
            div { class: "draft-recovery-actions",
                button {
                    class: "btn",
                    r#type: "button",
                    onclick: move |_| {
                        state.write().status_message = "Ready".to_owned();
                    },
                    "Dismiss"
                }
            }
        }
    }
}

/// Decodes a `file://` URI string (including percent-encoded bytes) into a local [`PathBuf`].
#[must_use]
pub fn parse_file_uri(uri: &str) -> Option<PathBuf> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw_path = if let Some(rest) = trimmed.strip_prefix("file://localhost") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("file://") {
        rest
    } else if trimmed.starts_with('/') {
        trimmed
    } else {
        return None;
    };

    let bytes = raw_path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut idx = 0_usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' && idx + 2 < bytes.len() {
            let hi = (bytes[idx + 1] as char).to_digit(16);
            let lo = (bytes[idx + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                decoded.push(((h << 4) | l) as u8);
                idx += 3;
                continue;
            }
        }
        decoded.push(bytes[idx]);
        idx += 1;
    }

    let path_str = String::from_utf8(decoded).ok()?;
    let normalized = if path_str.len() >= 3
        && path_str.as_bytes()[0] == b'/'
        && path_str.as_bytes()[1].is_ascii_alphabetic()
        && path_str.as_bytes()[2] == b':'
    {
        &path_str[1..]
    } else {
        path_str.as_str()
    };
    if normalized.is_empty() {
        None
    } else {
        Some(PathBuf::from(normalized))
    }
}

#[component]
fn GlobalShortcutsHost() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let assistant_ctx = try_consume_context::<Signal<AssistantUiState>>();
    let window_ctx = try_consume_context::<Arc<dyn Window>>();
    let mut modifiers = use_signal(ModifiersState::empty);
    let mut pending_chord: Signal<Option<(char, Instant)>> = use_signal(|| None);
    let mut pending_drop_serial: Signal<Option<AsyncRequestSerial>> = use_signal(|| None);

    dioxus_native::use_window_event(move |event, target| match event {
        WindowEvent::Focused(focused) => {
            if !focused {
                pending_chord.set(None);
                state.write().set_drop_zone_active(false);
            }
        }
        WindowEvent::DragEntered { id, .. } => {
            let has_uris = target
                .data_transfer(*id)
                .ok()
                .is_none_or(|dt| dt.has_type(&TypeHint::UriList));
            if has_uris {
                let _ = target.set_valid_dnd_actions(*id, &[DndAction::Copy]);
                state.write().set_drop_zone_active(true);
            }
        }
        WindowEvent::DragLeft { .. } => {
            state.write().set_drop_zone_active(false);
        }
        WindowEvent::DragDropped { id, .. } => {
            state.write().set_drop_zone_active(false);
            match target.fetch_data_transfer(*id, &TypeHint::UriList) {
                Ok(serial) => pending_drop_serial.set(Some(serial)),
                Err(err) => {
                    state.write().status_message =
                        format!("Import error: failed to fetch dropped file URI ({err})");
                }
            }
        }
        WindowEvent::DataTransferReceived { serial, value, .. } => {
            if *pending_drop_serial.peek() != Some(*serial) {
                return;
            }
            pending_drop_serial.set(None);
            match value.try_as_uris() {
                Ok(uris) => {
                    let mut app = state.write();
                    let mut imported_any = false;
                    for uri in uris {
                        if let Some(path) = parse_file_uri(&uri) {
                            imported_any = true;
                            if let Err(err) = app.import_dropped_file(&path) {
                                app.status_message = format!("Import error: {err}");
                                break;
                            }
                        }
                    }
                    if !imported_any {
                        app.status_message =
                            "Import error: dropped item contained no local file URI".to_owned();
                    }
                    sync_bridge(&bridge.read(), &app);
                }
                Err(err) => {
                    state.write().status_message =
                        format!("Import error: failed to decode dropped URI list ({err})");
                }
            }
        }
        WindowEvent::Moved(_)
        | WindowEvent::SurfaceResized(_)
        | WindowEvent::ScaleFactorChanged { .. } => {
            if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = event {
                state.write().set_viewport_scale_factor(*scale_factor);
            }
            if let Some(ref win) = window_ctx {
                let pos = win.outer_position().map_or((0, 0), |p| (p.x, p.y));
                let sz = win.surface_size();
                let scale = win.scale_factor() as f32;
                let geom = WindowGeometry {
                    x: pos.0,
                    y: pos.1,
                    w: sz.width.max(1),
                    h: sz.height.max(1),
                    scale: if scale.is_finite() && scale > 0.0 {
                        scale
                    } else {
                        1.0
                    },
                };
                if let Some(assistant_sig) = assistant_ctx {
                    sync_automation_snapshots(&state.peek(), &assistant_sig.peek(), Some(geom));
                }
            }
        }
        WindowEvent::ModifiersChanged(mods) => {
            modifiers.set(mods.state());
        }
        WindowEvent::KeyboardInput {
            event: key_event, ..
        } => {
            if key_event.state != ElementState::Pressed {
                return;
            }
            let (text_focused, nav_mode) = {
                let app = state.read();
                (app.text_input_focused, app.navigation_mode)
            };
            if text_focused {
                pending_chord.set(None);
            }
            let Some(chord) = KeyChord::from_winit(key_event, *modifiers.read()) else {
                return;
            };
            if chord.key == "escape" {
                pending_chord.set(None);
            }
            if nav_mode != NavigationMode::Orbit
                && !text_focused
                && !chord.primary_mod
                && !chord.alt
            {
                pending_chord.set(None);
                let step = if chord.shift { 1.5 } else { 0.5 };
                let delta = match chord.key.as_str() {
                    "w" => Some((step, 0.0, 0.0)),
                    "s" => Some((-step, 0.0, 0.0)),
                    "d" => Some((0.0, step, 0.0)),
                    "a" => Some((0.0, -step, 0.0)),
                    "e" => Some((0.0, 0.0, step)),
                    "q" => Some((0.0, 0.0, -step)),
                    _ => None,
                };
                if let Some((fwd, right, up)) = delta {
                    let mut app = state.write();
                    if let Err(err) = app.step_camera_walk_fly(fwd, right, up, 0.0, 0.0) {
                        app.status_message = format!("Navigation error: {err}");
                    }
                    sync_bridge(&bridge.read(), &app);
                    return;
                }
            }
            if !text_focused
                && !chord.primary_mod
                && !chord.alt
                && !chord.shift
                && let Some(ch) = chord.key.chars().next()
                && chord.key.len() == 1
                && ch.is_ascii_alphabetic()
            {
                if !key_event.repeat {
                    let mut buffered = *pending_chord.peek();
                    let action_opt =
                        resolve_two_letter_chord_step(&mut buffered, ch, Instant::now());
                    pending_chord.set(buffered);
                    if let Some(action) = action_opt {
                        let mut app = state.write();
                        if let Err(err) = app.execute_shortcut(action) {
                            app.status_message = format!("Shortcut error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                        return;
                    }
                    if buffered.is_some() {
                        return;
                    }
                }
            } else {
                pending_chord.set(None);
            }
            if let Some(action) = match_shortcut_for_focus(&chord, text_focused) {
                let allow_repeat = matches!(action, ShortcutAction::NudgeSelected { .. });
                if !key_event.repeat || allow_repeat {
                    let mut app = state.write();
                    if let Err(err) = app.execute_shortcut(action) {
                        app.status_message = format!("Shortcut error: {err}");
                    }
                    sync_bridge(&bridge.read(), &app);
                }
            }
        }
        _ => {}
    });

    rsx! {}
}

#[cfg(test)]
mod tests {
    use dioxus_native::prelude::*;

    use super::{RootApp, StudioRoot, StudioRootProps, active_3d_tab_title};
    use crate::assistant_state::{AssistantUiState, PopupDragState};
    use crate::authoring::AuthoringTool;
    use crate::components::assistant::AssistantDrawer;
    use crate::components::cde_panel::CdePanel;
    use crate::error::AppError;
    use crate::state::{AppState, BrowserTab, InspectorTab, StudioView, ThemeMode};
    use crate::viewport_bridge::{SharedViewportBridge, new_shared_bridge};

    #[test]
    fn active_3d_tab_title_tracks_discipline_modes() {
        assert_eq!(
            active_3d_tab_title(false, false, false, false, false),
            "3D Structure"
        );
        assert_eq!(
            active_3d_tab_title(true, false, false, false, false),
            "3D MEP"
        );
        assert_eq!(
            active_3d_tab_title(false, true, false, false, false),
            "3D Civil"
        );
        assert_eq!(
            active_3d_tab_title(false, false, true, false, false),
            "3D Electrical"
        );
        assert_eq!(
            active_3d_tab_title(false, false, false, true, false),
            "3D Thermal"
        );
        assert_eq!(
            active_3d_tab_title(false, false, false, false, true),
            "3D Rebar"
        );
    }

    #[test]
    fn mep_civil_electrical_and_thermal_modes_clear_structural_selection() -> Result<(), AppError> {
        let mut state = AppState::with_rich_demo_scene()?;
        assert!(!state.selected.is_empty());

        state.set_show_mep_systems(true);
        assert!(state.selected.is_empty());

        let mut civil_state = AppState::with_rich_demo_scene()?;
        assert!(!civil_state.selected.is_empty());
        civil_state.set_show_civil_site(true);
        assert!(civil_state.selected.is_empty());

        let mut elec_state = AppState::with_rich_demo_scene()?;
        assert!(!elec_state.selected.is_empty());
        elec_state.set_show_electrical(true);
        assert!(elec_state.selected.is_empty());

        let mut therm_state = AppState::with_rich_demo_scene()?;
        assert!(!therm_state.selected.is_empty());
        therm_state.set_show_thermal_envelope(true);
        assert!(therm_state.selected.is_empty());
        Ok(())
    }

    #[test]
    fn discipline_modes_rebuild_vdom_cleanly() {
        for (rebar, mep, civil, elec, therm, sel) in [
            (true, false, false, false, false, Some("Beam B-201")),
            (false, true, false, false, false, None),
            (false, false, true, false, false, None),
            (false, false, false, true, false, None),
            (false, false, false, false, true, None),
        ] {
            let mut dom = VirtualDom::new_with_props(
                StudioRoot,
                StudioRootProps {
                    initial_view: StudioView::Model3D,
                    initial_theme: ThemeMode::Dark,
                    open_command_palette: false,
                    initial_tool: AuthoringTool::Select,
                    seed_authoring_ghost: false,
                    initial_analysis_overlay: false,
                    initial_show_rebar_cages: rebar,
                    initial_show_mep_systems: mep,
                    initial_show_civil_site: civil,
                    initial_show_electrical: elec,
                    initial_show_thermal_envelope: therm,
                    initial_browser_tab: BrowserTab::Model,
                    initial_inspector_tab: InspectorTab::Properties,
                    initial_bottom_drawer: None,
                    initial_electrical_panel_schedule: false,
                    initial_multiview_split: false,
                    initial_section_cut: false,
                    initial_selected_name: sel,
                    seed_family_library_demo: false,
                    initial_assistant_open: false,
                    seed_assistant_demo: false,
                },
            );
            dom.rebuild_in_place();
        }
    }

    #[test]
    fn root_app_headless_vdom_rebuilds_without_window() {
        let mut dom = VirtualDom::new(RootApp);
        dom.rebuild_in_place();
    }

    #[test]
    fn all_studio_views_and_both_themes_rebuild_cleanly() {
        for theme in [ThemeMode::Dark, ThemeMode::Light] {
            for view in StudioView::ALL {
                let mut dom = VirtualDom::new_with_props(
                    StudioRoot,
                    StudioRootProps {
                        initial_view: view,
                        initial_theme: theme,
                        open_command_palette: false,
                        initial_tool: AuthoringTool::Select,
                        seed_authoring_ghost: false,
                        initial_analysis_overlay: false,
                        initial_show_rebar_cages: false,
                        initial_show_mep_systems: false,
                        initial_show_civil_site: false,
                        initial_show_electrical: false,
                        initial_show_thermal_envelope: false,
                        initial_browser_tab: BrowserTab::Model,
                        initial_inspector_tab: InspectorTab::Properties,
                        initial_bottom_drawer: None,
                        initial_electrical_panel_schedule: false,
                        initial_multiview_split: false,
                        initial_section_cut: false,
                        initial_selected_name: None,
                        seed_family_library_demo: false,
                        initial_assistant_open: false,
                        seed_assistant_demo: false,
                    },
                );
                dom.rebuild_in_place();
            }
            let mut palette_dom = VirtualDom::new_with_props(
                StudioRoot,
                StudioRootProps {
                    initial_view: StudioView::Model3D,
                    initial_theme: theme,
                    open_command_palette: true,
                    initial_tool: AuthoringTool::Select,
                    seed_authoring_ghost: false,
                    initial_analysis_overlay: false,
                    initial_show_rebar_cages: false,
                    initial_show_mep_systems: false,
                    initial_show_civil_site: false,
                    initial_show_electrical: false,
                    initial_show_thermal_envelope: false,
                    initial_browser_tab: BrowserTab::Model,
                    initial_inspector_tab: InspectorTab::Properties,
                    initial_bottom_drawer: None,
                    initial_electrical_panel_schedule: false,
                    initial_multiview_split: false,
                    initial_section_cut: false,
                    initial_selected_name: None,
                    seed_family_library_demo: false,
                    initial_assistant_open: false,
                    seed_assistant_demo: false,
                },
            );
            palette_dom.rebuild_in_place();

            let mut assistant_dom = VirtualDom::new_with_props(
                StudioRoot,
                StudioRootProps {
                    initial_view: StudioView::Model3D,
                    initial_theme: theme,
                    open_command_palette: false,
                    initial_tool: AuthoringTool::Select,
                    seed_authoring_ghost: false,
                    initial_analysis_overlay: false,
                    initial_show_rebar_cages: false,
                    initial_show_mep_systems: false,
                    initial_show_civil_site: false,
                    initial_show_electrical: false,
                    initial_show_thermal_envelope: false,
                    initial_browser_tab: BrowserTab::Model,
                    initial_inspector_tab: InspectorTab::Properties,
                    initial_bottom_drawer: None,
                    initial_electrical_panel_schedule: false,
                    initial_multiview_split: false,
                    initial_section_cut: false,
                    initial_selected_name: None,
                    seed_family_library_demo: false,
                    initial_assistant_open: true,
                    seed_assistant_demo: true,
                },
            );
            assistant_dom.rebuild_in_place();
        }
    }

    #[component]
    fn CdeAndAiPanelsHarness() -> Element {
        let Ok(initial_state) = AppState::with_demo_scene() else {
            return rsx! {};
        };
        let state = use_context_provider(|| Signal::new(initial_state));
        let _bridge: CopyValue<SharedViewportBridge> = use_context_provider(|| {
            let snapshot = state.read();
            CopyValue::new(new_shared_bridge(&snapshot))
        });
        let _assistant = use_context_provider(|| {
            let ui = AssistantUiState {
                open: true,
                ..Default::default()
            };
            Signal::new(ui)
        });
        let _popup_drag = use_context_provider(|| Signal::new(None::<PopupDragState>));
        rsx! {
            CdePanel {}
            AssistantDrawer { docked: true }
        }
    }

    #[test]
    fn cde_and_ai_panels_headless_vdom_rebuild_cleanly() {
        let mut dom = VirtualDom::new(CdeAndAiPanelsHarness);
        dom.rebuild_in_place();
    }

    #[component]
    fn DraftRecoveryBannerHarness() -> Element {
        let Ok(mut initial_state) = AppState::with_demo_scene() else {
            return rsx! {};
        };
        initial_state.pending_draft_recovery = Some(crate::state::DraftRecoveryBanner {
            store_path: std::path::PathBuf::from("/tmp/mock_recovery.aecr"),
            base_revision: 1,
            saved_at_ms: 1_700_000_000_000,
            matches_head: true,
            payload_json: r#"{"pending_command":"wall W-99 0,0 4,0 3.2"}"#.to_owned(),
            summary: "Uncommitted crash-recovery draft found at rev 1".to_owned(),
        });
        let state = use_context_provider(|| Signal::new(initial_state));
        let _bridge: CopyValue<SharedViewportBridge> = use_context_provider(|| {
            let snapshot = state.read();
            CopyValue::new(new_shared_bridge(&snapshot))
        });
        let banner = state.read().pending_draft_recovery.clone();
        rsx! {
            if let Some(b) = banner {
                super::DraftRecoveryBannerBar { banner: b }
            }
        }
    }

    #[test]
    fn draft_recovery_banner_headless_vdom_rebuilds_cleanly() {
        let mut dom = VirtualDom::new(DraftRecoveryBannerHarness);
        dom.rebuild_in_place();
    }

    #[component]
    fn GpuFallbackBannerHarness() -> Element {
        let Ok(initial_state) = AppState::with_demo_scene() else {
            return rsx! {};
        };
        let _state = use_context_provider(|| Signal::new(initial_state));
        let banner = crate::gpu_sentinel::GpuFallbackBanner {
            previous_backend: "vulkan".to_owned(),
            active_backend: "gl".to_owned(),
            log_path: std::path::PathBuf::from("/tmp/gpu_startup.log"),
            diagnostic_summary:
                "aec-studio | prior gpu crash on vulkan -> stepped down to WGPU_BACKEND=gl"
                    .to_owned(),
        };
        rsx! {
            super::GpuFallbackBannerBar {
                banner,
                on_dismiss: move |_| {},
            }
        }
    }

    #[test]
    fn gpu_fallback_banner_headless_vdom_rebuilds_cleanly() {
        let mut dom = VirtualDom::new(GpuFallbackBannerHarness);
        dom.rebuild_in_place();
    }

    #[component]
    fn ErrorToastBannerHarness() -> Element {
        let Ok(initial_state) = AppState::with_demo_scene() else {
            return rsx! {};
        };
        let _state = use_context_provider(|| Signal::new(initial_state));
        rsx! {
            super::ErrorToastBannerBar {
                message: "Edit error: invalid length 'xyz'".to_owned(),
            }
        }
    }

    #[test]
    fn error_toast_banner_renders_selectable_readonly_details() {
        assert!(super::is_error_status_message(
            "Edit error: invalid length 'xyz'"
        ));
        assert!(!super::is_error_status_message(
            "Ready — Meridian Office loaded"
        ));
        let mut dom = VirtualDom::new(ErrorToastBannerHarness);
        dom.rebuild_in_place();
    }
}
