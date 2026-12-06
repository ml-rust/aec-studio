//! Docked `68px` Icon-Over-Label CAD/BIM Ribbon directly under the `44px` Top Bar.
//!
//! Tool groups adapt to the active [`WorkspaceRole`] discipline (`Structure`, `Architecture`,
//! `MEP`, `Civil`) with crisp `18x18` native RSX SVG icons, flyout carets (`▾`), vertical group
//! dividers, and centered `9px` uppercase group captions.

use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::components::icons::{RibbonIcon, RibbonToolIcon};
use crate::state::{AppState, BottomDrawerTab, StudioView, WorkspaceRole};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

#[derive(Clone, Copy)]
enum ToolAction {
    Authoring(AuthoringTool),
    PlaceFamily(&'static str, &'static str),
    ToggleSection,
    OpenAnalysis,
    StatusHint(&'static str),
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
                action: ToolAction::PlaceFamily("struct-pile-cap", "4-pile"),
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
                label: "Measure",
                icon: RibbonIcon::Measure,
                has_flyout: false,
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Dim",
                icon: RibbonIcon::Dim,
                has_flyout: false,
                action: ToolAction::StatusHint("Aligned dimension tool ready — pick references"),
            },
            ToolItem {
                label: "Tag",
                icon: RibbonIcon::Tag,
                has_flyout: false,
                action: ToolAction::StatusHint("Element tag tool ready — click host element"),
            },
            ToolItem {
                label: "Keynote",
                icon: RibbonIcon::Keynote,
                has_flyout: false,
                action: ToolAction::StatusHint("Keynote callout tool ready — pick leader point"),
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
                action: ToolAction::StatusHint("MEP Duct routing ready — pick supply trunk"),
            },
            ToolItem {
                label: "Pipe",
                icon: RibbonIcon::Pipe,
                has_flyout: true,
                action: ToolAction::StatusHint("MEP Pipe routing ready — pick riser axis"),
            },
            ToolItem {
                label: "Conduit",
                icon: RibbonIcon::Conduit,
                has_flyout: false,
                action: ToolAction::StatusHint("Electrical conduit routing ready"),
            },
            ToolItem {
                label: "Tray",
                icon: RibbonIcon::CableTray,
                has_flyout: false,
                action: ToolAction::StatusHint("Cable tray routing ready — pick rack elevation"),
            },
            ToolItem {
                label: "Diffuser",
                icon: RibbonIcon::Diffuser,
                has_flyout: false,
                action: ToolAction::StatusHint("Air terminal diffuser placement ready"),
            },
            ToolItem {
                label: "Sprinkler",
                icon: RibbonIcon::Sprinkler,
                has_flyout: false,
                action: ToolAction::StatusHint("Fire protection sprinkler placement ready"),
            },
            ToolItem {
                label: "Panel",
                icon: RibbonIcon::Panel,
                has_flyout: false,
                action: ToolAction::StatusHint("Electrical panelboard placement ready"),
            },
            ToolItem {
                label: "Equip",
                icon: RibbonIcon::Equipment,
                has_flyout: false,
                action: ToolAction::StatusHint("Mechanical AHU / pump equipment placement ready"),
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
                action: ToolAction::OpenAnalysis,
            },
            ToolItem {
                label: "Fault",
                icon: RibbonIcon::Fault,
                has_flyout: false,
                action: ToolAction::OpenAnalysis,
            },
            ToolItem {
                label: "Duct Size",
                icon: RibbonIcon::DuctSize,
                has_flyout: false,
                action: ToolAction::OpenAnalysis,
            },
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
                action: ToolAction::StatusHint("Civil TIN surface creation ready"),
            },
            ToolItem {
                label: "Pad",
                icon: RibbonIcon::Pad,
                has_flyout: false,
                action: ToolAction::StatusHint("Building pad plateau tool ready"),
            },
            ToolItem {
                label: "Align",
                icon: RibbonIcon::Alignment,
                has_flyout: false,
                action: ToolAction::StatusHint("Horizontal alignment polyline tool ready"),
            },
            ToolItem {
                label: "Corridor",
                icon: RibbonIcon::Corridor,
                has_flyout: false,
                action: ToolAction::StatusHint("Roadway corridor assembly tool ready"),
            },
            ToolItem {
                label: "Grading",
                icon: RibbonIcon::Grading,
                has_flyout: false,
                action: ToolAction::StatusHint("Daylight slope grading tool ready"),
            },
            ToolItem {
                label: "Pond",
                icon: RibbonIcon::Pond,
                has_flyout: false,
                action: ToolAction::StatusHint("Stormwater detention pond tool ready"),
            },
            ToolItem {
                label: "Culvert",
                icon: RibbonIcon::Culvert,
                has_flyout: false,
                action: ToolAction::StatusHint("Box / pipe culvert placement ready"),
            },
            ToolItem {
                label: "Pipe Net",
                icon: RibbonIcon::PipeNet,
                has_flyout: false,
                action: ToolAction::StatusHint("Stormwater pipe network tool ready"),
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
        title: "ANALYSIS",
        items: &[
            ToolItem {
                label: "Cut/Fill",
                icon: RibbonIcon::CutFill,
                has_flyout: false,
                action: ToolAction::OpenAnalysis,
            },
            ToolItem {
                label: "Storm",
                icon: RibbonIcon::Storm,
                has_flyout: false,
                action: ToolAction::OpenAnalysis,
            },
            ToolItem {
                label: "Runoff",
                icon: RibbonIcon::Runoff,
                has_flyout: false,
                action: ToolAction::OpenAnalysis,
            },
        ],
    },
];

/// Single docked `68px` Icon-Over-Label CAD/BIM Ribbon directly below the `44px` Top Bar.
#[component]
pub fn Toolstrip() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (role, active_tool, active_family_id, section_enabled, analysis_overlay) = {
        let app = state.read();
        (
            app.workspace_role,
            app.authoring.active_tool,
            app.active_family_id.clone(),
            app.section_enabled,
            app.analysis_overlay,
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
                                    ToolAction::ToggleSection => section_enabled,
                                    ToolAction::OpenAnalysis => {
                                        analysis_overlay
                                            && matches!(
                                                item.label,
                                                "Cases" | "Load Flow" | "Cut/Fill"
                                            )
                                    }
                                    ToolAction::StatusHint(_) => false,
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
                                                ToolAction::ToggleSection => {
                                                    app.toggle_section_box();
                                                }
                                                ToolAction::OpenAnalysis => {
                                                    app.set_studio_view(StudioView::Model3D);
                                                    app.set_analysis_overlay(true);
                                                    app.set_bottom_drawer_tab(Some(
                                                        BottomDrawerTab::AnalysisResults,
                                                    ));
                                                }
                                                ToolAction::StatusHint(msg) => {
                                                    app.status_message = msg.to_owned();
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
