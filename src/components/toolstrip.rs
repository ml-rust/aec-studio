//! Docked `68px` Icon-Over-Label CAD/BIM Ribbon directly under the `44px` Top Bar.
//!
//! Tool groups adapt to the active [`WorkspaceRole`] discipline (`Structure`, `Architecture`,
//! `MEP`, `Civil`) with crisp `18x18` native RSX SVG icons, flyout carets (`▾`), vertical group
//! dividers, and centered `9px` uppercase group captions.

use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::components::icons::{RibbonIcon, RibbonToolIcon};
use crate::state::{AppState, BottomDrawerTab, BrowserTab, StudioView, WorkspaceRole};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

#[derive(Clone, Copy)]
enum ToolAction {
    Authoring(AuthoringTool),
    PlaceFamily(&'static str, &'static str),
    OpenLibrary,
    ToggleSection,
    ToggleRebarCages,
    SetMepSystems(bool),
    SetCivilSite(bool),
    SetElectrical { toggle: bool, open_sld: bool },
    SetThermalEnvelope(bool),
    OpenAnalysis,
    OpenView(StudioView),
}

#[derive(Clone, Copy)]
struct ToolItem {
    label: &'static str,
    icon: RibbonIcon,
    has_flyout: bool,
    action: ToolAction,
}

#[derive(Clone, Copy)]
struct ToolGroup {
    title: &'static str,
    items: &'static [ToolItem],
}

const STRUCTURE_GROUPS: &[ToolGroup] = &[
    ToolGroup {
        title: "STRUCTURE",
        items: &[
            ToolItem {
                label: "Column",
                icon: RibbonIcon::Column,
                has_flyout: true,
                action: ToolAction::Authoring(AuthoringTool::PlaceColumn),
            },
            ToolItem {
                label: "Beam",
                icon: RibbonIcon::Beam,
                has_flyout: true,
                action: ToolAction::Authoring(AuthoringTool::PlaceBeam),
            },
            ToolItem {
                label: "Brace",
                icon: RibbonIcon::Brace,
                has_flyout: false,
                action: ToolAction::PlaceFamily("struct-steel-brace", "shs-150x10"),
            },
            ToolItem {
                label: "Slab",
                icon: RibbonIcon::Slab,
                has_flyout: false,
                action: ToolAction::PlaceFamily("site-precast-pad", "2400x1800"),
            },
            ToolItem {
                label: "Wall",
                icon: RibbonIcon::Wall,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::DrawWall),
            },
            ToolItem {
                label: "Footing",
                icon: RibbonIcon::Footing,
                has_flyout: true,
                action: ToolAction::PlaceFamily("struct-pad-footing", "2000x2000"),
            },
            ToolItem {
                label: "Rebar",
                icon: RibbonIcon::Rebar,
                has_flyout: false,
                action: ToolAction::ToggleRebarCages,
            },
            ToolItem {
                label: "Opening",
                icon: RibbonIcon::Opening,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::PlaceOpening),
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                icon: RibbonIcon::Select,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                icon: RibbonIcon::Move,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
            ToolItem {
                label: "Copy",
                icon: RibbonIcon::Copy,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Copy),
            },
            ToolItem {
                label: "Rotate",
                icon: RibbonIcon::Rotate,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Rotate),
            },
            ToolItem {
                label: "Mirror",
                icon: RibbonIcon::Mirror,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Mirror),
            },
            ToolItem {
                label: "Array",
                icon: RibbonIcon::Array,
                has_flyout: true,
                action: ToolAction::Authoring(AuthoringTool::Array),
            },
            ToolItem {
                label: "Align",
                icon: RibbonIcon::Align,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Align),
            },
            ToolItem {
                label: "Trim",
                icon: RibbonIcon::Trim,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Trim),
            },
            ToolItem {
                label: "Split",
                icon: RibbonIcon::Split,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Split),
            },
            ToolItem {
                label: "Pin",
                icon: RibbonIcon::Pin,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Pin),
            },
        ],
    },
    ToolGroup {
        title: "DATUM",
        items: &[
            ToolItem {
                label: "Grid",
                icon: RibbonIcon::Grid,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::PlaceGrid),
            },
            ToolItem {
                label: "Level",
                icon: RibbonIcon::Level,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::PlaceLevel),
            },
        ],
    },
    ToolGroup {
        title: "ANALYSIS",
        items: &[
            ToolItem {
                label: "Supports",
                icon: RibbonIcon::Supports,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::AssignSupports),
            },
            ToolItem {
                label: "Loads",
                icon: RibbonIcon::Loads,
                has_flyout: true,
                action: ToolAction::Authoring(AuthoringTool::AssignLoads),
            },
            ToolItem {
                label: "Cases",
                icon: RibbonIcon::LoadCases,
                has_flyout: false,
                action: ToolAction::OpenAnalysis,
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                icon: RibbonIcon::Measure,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                icon: RibbonIcon::Section,
                has_flyout: false,
                action: ToolAction::ToggleSection,
            },
        ],
    },
];

const ARCHITECTURE_GROUPS: &[ToolGroup] = &[
    ToolGroup {
        title: "BUILD",
        items: &[
            ToolItem {
                label: "Wall",
                icon: RibbonIcon::Wall,
                has_flyout: true,
                action: ToolAction::Authoring(AuthoringTool::DrawWall),
            },
            ToolItem {
                label: "Door",
                icon: RibbonIcon::Door,
                has_flyout: true,
                action: ToolAction::PlaceFamily("door-single-flush", "900x2100"),
            },
            ToolItem {
                label: "Window",
                icon: RibbonIcon::Window,
                has_flyout: true,
                action: ToolAction::PlaceFamily("window-casement", "1200x1500"),
            },
            ToolItem {
                label: "Curtain",
                icon: RibbonIcon::CurtainWall,
                has_flyout: false,
                action: ToolAction::PlaceFamily("curtain-wall-panel", "1500x3200"),
            },
            ToolItem {
                label: "Slab",
                icon: RibbonIcon::Slab,
                has_flyout: false,
                action: ToolAction::PlaceFamily("site-precast-pad", "2400x1800"),
            },
            ToolItem {
                label: "Roof",
                icon: RibbonIcon::Roof,
                has_flyout: false,
                action: ToolAction::PlaceFamily("roof-gable-pitched", "25deg-metal"),
            },
            ToolItem {
                label: "Stair",
                icon: RibbonIcon::Stair,
                has_flyout: false,
                action: ToolAction::PlaceFamily("stair-straight-rc", "1200-commercial"),
            },
            ToolItem {
                label: "Room",
                icon: RibbonIcon::Room,
                has_flyout: false,
                action: ToolAction::PlaceFamily("ceiling-acoustic-grid", "600x600-grid"),
            },
            ToolItem {
                label: "Family",
                icon: RibbonIcon::Family,
                has_flyout: false,
                action: ToolAction::OpenLibrary,
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                icon: RibbonIcon::Select,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                icon: RibbonIcon::Move,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
            ToolItem {
                label: "Copy",
                icon: RibbonIcon::Copy,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Copy),
            },
            ToolItem {
                label: "Rotate",
                icon: RibbonIcon::Rotate,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Rotate),
            },
            ToolItem {
                label: "Mirror",
                icon: RibbonIcon::Mirror,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Mirror),
            },
            ToolItem {
                label: "Array",
                icon: RibbonIcon::Array,
                has_flyout: true,
                action: ToolAction::Authoring(AuthoringTool::Array),
            },
            ToolItem {
                label: "Align",
                icon: RibbonIcon::Align,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Align),
            },
            ToolItem {
                label: "Trim",
                icon: RibbonIcon::Trim,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Trim),
            },
            ToolItem {
                label: "Split",
                icon: RibbonIcon::Split,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Split),
            },
            ToolItem {
                label: "Pin",
                icon: RibbonIcon::Pin,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Pin),
            },
        ],
    },
    ToolGroup {
        title: "DATUM",
        items: &[
            ToolItem {
                label: "Grid",
                icon: RibbonIcon::Grid,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::PlaceGrid),
            },
            ToolItem {
                label: "Level",
                icon: RibbonIcon::Level,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::PlaceLevel),
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                icon: RibbonIcon::Measure,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                icon: RibbonIcon::Section,
                has_flyout: false,
                action: ToolAction::ToggleSection,
            },
        ],
    },
    ToolGroup {
        title: "ANNOTATE",
        items: &[
            ToolItem {
                label: "Dim",
                icon: RibbonIcon::Dim,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Tag",
                icon: RibbonIcon::Tag,
                has_flyout: false,
                action: ToolAction::OpenView(StudioView::PlanSheet2D),
            },
            ToolItem {
                label: "Keynote",
                icon: RibbonIcon::Keynote,
                has_flyout: false,
                action: ToolAction::OpenView(StudioView::PlanSheet2D),
            },
        ],
    },
];

const MEP_GROUPS: &[ToolGroup] = &[
    ToolGroup {
        title: "SYSTEMS",
        items: &[
            ToolItem {
                label: "Duct",
                icon: RibbonIcon::Duct,
                has_flyout: true,
                action: ToolAction::SetMepSystems(false),
            },
            ToolItem {
                label: "Pipe",
                icon: RibbonIcon::Pipe,
                has_flyout: true,
                action: ToolAction::SetMepSystems(false),
            },
            ToolItem {
                label: "Conduit",
                icon: RibbonIcon::Conduit,
                has_flyout: false,
                action: ToolAction::PlaceFamily("elec-led-panel", "600x600"),
            },
            ToolItem {
                label: "Tray",
                icon: RibbonIcon::CableTray,
                has_flyout: false,
                action: ToolAction::SetElectrical {
                    toggle: false,
                    open_sld: false,
                },
            },
            ToolItem {
                label: "Diffuser",
                icon: RibbonIcon::Diffuser,
                has_flyout: false,
                action: ToolAction::PlaceFamily("hvac-supply-diffuser", "600x600"),
            },
            ToolItem {
                label: "Sprinkler",
                icon: RibbonIcon::Sprinkler,
                has_flyout: false,
                action: ToolAction::PlaceFamily("fire-hose-reel", "30m-swing"),
            },
            ToolItem {
                label: "Panel",
                icon: RibbonIcon::Panel,
                has_flyout: false,
                action: ToolAction::SetElectrical {
                    toggle: false,
                    open_sld: false,
                },
            },
            ToolItem {
                label: "Equip",
                icon: RibbonIcon::Equipment,
                has_flyout: false,
                action: ToolAction::PlaceFamily("mep-ahu-unit", "10000cfm"),
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                icon: RibbonIcon::Select,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                icon: RibbonIcon::Move,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
            ToolItem {
                label: "Copy",
                icon: RibbonIcon::Copy,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Copy),
            },
            ToolItem {
                label: "Rotate",
                icon: RibbonIcon::Rotate,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Rotate),
            },
            ToolItem {
                label: "Align",
                icon: RibbonIcon::Align,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Align),
            },
            ToolItem {
                label: "Trim",
                icon: RibbonIcon::Trim,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Trim),
            },
            ToolItem {
                label: "Split",
                icon: RibbonIcon::Split,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Split),
            },
        ],
    },
    ToolGroup {
        title: "ANALYSIS",
        items: &[
            ToolItem {
                label: "Load Flow",
                icon: RibbonIcon::LoadFlow,
                has_flyout: false,
                action: ToolAction::SetElectrical {
                    toggle: true,
                    open_sld: true,
                },
            },
            ToolItem {
                label: "Fault",
                icon: RibbonIcon::Fault,
                has_flyout: false,
                action: ToolAction::SetElectrical {
                    toggle: false,
                    open_sld: true,
                },
            },
            ToolItem {
                label: "Duct Size",
                icon: RibbonIcon::DuctSize,
                has_flyout: false,
                action: ToolAction::SetMepSystems(true),
            },
            ToolItem {
                label: "Thermal",
                icon: RibbonIcon::Loads,
                has_flyout: false,
                action: ToolAction::SetThermalEnvelope(true),
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                icon: RibbonIcon::Measure,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                icon: RibbonIcon::Section,
                has_flyout: false,
                action: ToolAction::ToggleSection,
            },
        ],
    },
];

const CIVIL_GROUPS: &[ToolGroup] = &[
    ToolGroup {
        title: "SITE & INFRA",
        items: &[
            ToolItem {
                label: "Surface",
                icon: RibbonIcon::Surface,
                has_flyout: false,
                action: ToolAction::SetCivilSite(false),
            },
            ToolItem {
                label: "Pad",
                icon: RibbonIcon::Pad,
                has_flyout: false,
                action: ToolAction::PlaceFamily("site-precast-pad", "2400x1800"),
            },
            ToolItem {
                label: "Align",
                icon: RibbonIcon::Alignment,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::DrawWall),
            },
            ToolItem {
                label: "Corridor",
                icon: RibbonIcon::Corridor,
                has_flyout: false,
                action: ToolAction::PlaceFamily("ramp-accessible-1-12", "1500-single"),
            },
            ToolItem {
                label: "Grading",
                icon: RibbonIcon::Grading,
                has_flyout: false,
                action: ToolAction::PlaceFamily("site-retaining-wall", "h1800"),
            },
            ToolItem {
                label: "Pond",
                icon: RibbonIcon::Pond,
                has_flyout: false,
                action: ToolAction::PlaceFamily("site-planter-box", "2400x1200"),
            },
            ToolItem {
                label: "Culvert",
                icon: RibbonIcon::Culvert,
                has_flyout: false,
                action: ToolAction::PlaceFamily("struct-pad-footing", "2000x2000"),
            },
            ToolItem {
                label: "Pipe Net",
                icon: RibbonIcon::PipeNet,
                has_flyout: false,
                action: ToolAction::PlaceFamily("mep-booster-pump", "duplex-15ls"),
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                icon: RibbonIcon::Select,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                icon: RibbonIcon::Move,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
            ToolItem {
                label: "Copy",
                icon: RibbonIcon::Copy,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Copy),
            },
            ToolItem {
                label: "Trim",
                icon: RibbonIcon::Trim,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Trim),
            },
        ],
    },
    ToolGroup {
        title: "ANALYSIS",
        items: &[
            ToolItem {
                label: "Cut/Fill",
                icon: RibbonIcon::CutFill,
                has_flyout: false,
                action: ToolAction::SetCivilSite(true),
            },
            ToolItem {
                label: "Storm",
                icon: RibbonIcon::Storm,
                has_flyout: false,
                action: ToolAction::SetCivilSite(false),
            },
            ToolItem {
                label: "Runoff",
                icon: RibbonIcon::Runoff,
                has_flyout: false,
                action: ToolAction::SetCivilSite(false),
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                icon: RibbonIcon::Measure,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                icon: RibbonIcon::Section,
                has_flyout: false,
                action: ToolAction::ToggleSection,
            },
        ],
    },
];

/// Single docked `68px` Icon-Over-Label CAD/BIM Ribbon directly below the `44px` Top Bar.
#[component]
pub fn Toolstrip() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (
        role,
        active_tool,
        active_family_id,
        section_enabled,
        analysis_overlay,
        show_rebar_cages,
        show_mep_systems,
        show_civil_site,
        show_electrical,
        show_thermal_envelope,
        studio_view,
    ) = {
        let app = state.read();
        (
            app.workspace_role,
            app.authoring.active_tool,
            app.active_family_id.clone(),
            app.section_enabled,
            app.analysis_overlay,
            app.show_rebar_cages,
            app.show_mep_systems,
            app.show_civil_site,
            app.show_electrical,
            app.show_thermal_envelope,
            app.studio_view,
        )
    };

    let groups = match role {
        WorkspaceRole::Architecture => ARCHITECTURE_GROUPS,
        WorkspaceRole::Mep => MEP_GROUPS,
        WorkspaceRole::Civil => CIVIL_GROUPS,
        WorkspaceRole::Structure | WorkspaceRole::CostQs | WorkspaceRole::CodeReviewer => {
            STRUCTURE_GROUPS
        }
    };

    let has_specific_family_match = groups.iter().flat_map(|g| g.items.iter()).any(
        |item| matches!(item.action, ToolAction::PlaceFamily(fid, _) if fid == active_family_id),
    );

    rsx! {
        div { class: "studio-toolstrip",
            for (g_idx, group) in groups.iter().enumerate() {
                div { key: "{group.title}", class: "ribbon-group-wrap",
                    if g_idx > 0 {
                        span { class: "ribbon-divider" }
                    }
                    div { class: "ribbon-group",
                        div { class: "ribbon-group-items",
                        for item in group.items {
                            {
                                let action = item.action;
                                let is_active = match action {
                                    ToolAction::Authoring(t) => active_tool == t,
                                    ToolAction::PlaceFamily(fid, _) => {
                                        active_tool == AuthoringTool::PlaceFamily
                                            && active_family_id == fid
                                    }
                                    ToolAction::OpenLibrary => {
                                        active_tool == AuthoringTool::PlaceFamily
                                            && !has_specific_family_match
                                    }
                                    ToolAction::ToggleSection => section_enabled,
                                    ToolAction::ToggleRebarCages => show_rebar_cages,
                                    ToolAction::SetMepSystems(toggle) => {
                                        toggle && show_mep_systems
                                    }
                                    ToolAction::SetCivilSite(toggle) => toggle && show_civil_site,
                                    ToolAction::SetElectrical { toggle, .. } => {
                                        toggle && show_electrical
                                    }
                                    ToolAction::SetThermalEnvelope(toggle) => {
                                        toggle && show_thermal_envelope
                                    }
                                    ToolAction::OpenAnalysis => {
                                        analysis_overlay
                                            && active_tool != AuthoringTool::Select
                                            && item.label == "Cases"
                                    }
                                    ToolAction::OpenView(view) => {
                                        studio_view == view
                                            && matches!(item.label, "Cut/Fill" | "Tag")
                                    }
                                };
                                let btn_cls = if is_active {
                                    "ribbon-btn ribbon-btn-active"
                                } else {
                                    "ribbon-btn"
                                };
                                rsx! {
                                    button {
                                        key: "{group.title}-{item.label}",
                                        class: "{btn_cls}",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            match action {
                                                ToolAction::Authoring(tool) => {
                                                    app.set_authoring_tool(tool);
                                                }
                                                ToolAction::PlaceFamily(family_id, type_id) => {
                                                    app.select_library_family(family_id, type_id);
                                                }
                                                ToolAction::OpenLibrary => {
                                                    app.set_browser_tab(BrowserTab::Library);
                                                    let fam_id = app.active_family_id.clone();
                                                    let type_id = app.active_family_type_id.clone();
                                                    app.select_library_family(&fam_id, &type_id);
                                                }
                                                ToolAction::ToggleSection => {
                                                    app.toggle_section_box();
                                                }
                                                ToolAction::ToggleRebarCages => {
                                                    app.set_studio_view(StudioView::Model3D);
                                                    app.toggle_show_rebar_cages();
                                                }
                                                ToolAction::SetMepSystems(toggle) => {
                                                    app.set_studio_view(StudioView::Model3D);
                                                    app.set_authoring_tool(AuthoringTool::Select);
                                                    if toggle {
                                                        app.toggle_show_mep_systems();
                                                    } else {
                                                        app.set_show_mep_systems(true);
                                                    }
                                                }
                                                ToolAction::SetCivilSite(toggle) => {
                                                    app.set_studio_view(StudioView::Model3D);
                                                    app.set_authoring_tool(AuthoringTool::Select);
                                                    if toggle {
                                                        app.toggle_show_civil_site();
                                                    } else {
                                                        app.set_show_civil_site(true);
                                                    }
                                                }
                                                ToolAction::SetElectrical { toggle, open_sld } => {
                                                    app.set_studio_view(StudioView::Model3D);
                                                    app.set_authoring_tool(AuthoringTool::Select);
                                                    if toggle {
                                                        app.toggle_show_electrical();
                                                    } else {
                                                        app.set_show_electrical(true);
                                                    }
                                                    if open_sld && app.show_electrical {
                                                        app.set_bottom_drawer_tab(Some(
                                                            BottomDrawerTab::ElectricalSld,
                                                        ));
                                                    } else if !app.show_electrical
                                                        && app.bottom_drawer_tab
                                                            == Some(BottomDrawerTab::ElectricalSld)
                                                    {
                                                        app.set_bottom_drawer_tab(None);
                                                    }
                                                }
                                                ToolAction::SetThermalEnvelope(toggle) => {
                                                    app.set_studio_view(StudioView::Model3D);
                                                    app.set_authoring_tool(AuthoringTool::Select);
                                                    if toggle {
                                                        app.toggle_show_thermal_envelope();
                                                    } else {
                                                        app.set_show_thermal_envelope(true);
                                                    }
                                                }
                                                ToolAction::OpenAnalysis => {
                                                    app.set_studio_view(StudioView::Model3D);
                                                    app.set_analysis_overlay(true);
                                                    app.set_bottom_drawer_tab(Some(
                                                        BottomDrawerTab::AnalysisResults,
                                                    ));
                                                }
                                                ToolAction::OpenView(view) => {
                                                    app.set_studio_view(view);
                                                }
                                            }
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        span { class: "ribbon-btn-icon",
                                            RibbonToolIcon { icon: item.icon }
                                        }
                                        span { class: "ribbon-btn-label",
                                            "{item.label}"
                                            if item.has_flyout {
                                                span { class: "ribbon-flyout-caret", "▾" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    span { class: "ribbon-group-caption", "{group.title}" }
                    }
                }
            }
        }
    }
}
