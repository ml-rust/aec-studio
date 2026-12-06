//! Single docked `40px` horizontal Action Toolstrip directly under the Top Bar.
//!
//! Groups adapt to the active [`WorkspaceRole`] discipline with zero duplicate floating toolbars
//! on the 3D canvas.

use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::state::{AppState, BottomDrawerTab, StudioView, WorkspaceRole};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

#[derive(Clone, Copy)]
enum ToolAction {
    Authoring(AuthoringTool),
    ToggleSection,
    OpenAnalysis,
    OpenClashes,
    StatusHint(&'static str),
}

#[derive(Clone, Copy)]
struct ToolItem {
    label: &'static str,
    action: ToolAction,
}

#[derive(Clone, Copy)]
struct ToolGroup {
    title: &'static str,
    items: &'static [ToolItem],
}

const STRUCTURE_GROUPS: &[ToolGroup] = &[
    ToolGroup {
        title: "PLACE",
        items: &[
            ToolItem {
                label: "Column",
                action: ToolAction::Authoring(AuthoringTool::PlaceColumn),
            },
            ToolItem {
                label: "Beam",
                action: ToolAction::Authoring(AuthoringTool::PlaceBeam),
            },
            ToolItem {
                label: "Slab",
                action: ToolAction::StatusHint("Slab boundary tool ready — pick closed grid loop"),
            },
            ToolItem {
                label: "Wall",
                action: ToolAction::Authoring(AuthoringTool::DrawWall),
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
            ToolItem {
                label: "Copy",
                action: ToolAction::StatusHint("Copy: select element and pick base displacement"),
            },
            ToolItem {
                label: "Rotate",
                action: ToolAction::StatusHint("Rotate: pick center of rotation on work plane"),
            },
            ToolItem {
                label: "Align",
                action: ToolAction::StatusHint("Align: pick reference grid or face"),
            },
            ToolItem {
                label: "Trim",
                action: ToolAction::StatusHint("Trim/Extend: pick boundary member"),
            },
        ],
    },
    ToolGroup {
        title: "DATUM",
        items: &[
            ToolItem {
                label: "Grid",
                action: ToolAction::StatusHint("Grid axis tool ready — pick start/end points"),
            },
            ToolItem {
                label: "Level",
                action: ToolAction::StatusHint("Level datum tool ready — specify elevation"),
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                action: ToolAction::ToggleSection,
            },
        ],
    },
    ToolGroup {
        title: "ANALYSIS",
        items: &[
            ToolItem {
                label: "Supports",
                action: ToolAction::OpenAnalysis,
            },
            ToolItem {
                label: "Loads",
                action: ToolAction::OpenAnalysis,
            },
            ToolItem {
                label: "Cases",
                action: ToolAction::OpenAnalysis,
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
                action: ToolAction::Authoring(AuthoringTool::DrawWall),
            },
            ToolItem {
                label: "Door",
                action: ToolAction::Authoring(AuthoringTool::PlaceDoor),
            },
            ToolItem {
                label: "Window",
                action: ToolAction::Authoring(AuthoringTool::PlaceWindow),
            },
            ToolItem {
                label: "Column",
                action: ToolAction::Authoring(AuthoringTool::PlaceColumn),
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
            ToolItem {
                label: "Copy",
                action: ToolAction::StatusHint("Copy: select element and pick base displacement"),
            },
            ToolItem {
                label: "Align",
                action: ToolAction::StatusHint("Align: pick reference line or face"),
            },
        ],
    },
    ToolGroup {
        title: "DATUM",
        items: &[
            ToolItem {
                label: "Grid",
                action: ToolAction::StatusHint("Grid axis tool ready"),
            },
            ToolItem {
                label: "Level",
                action: ToolAction::StatusHint("Level datum tool ready"),
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                action: ToolAction::ToggleSection,
            },
        ],
    },
];

const MEP_GROUPS: &[ToolGroup] = &[
    ToolGroup {
        title: "ROUTE",
        items: &[
            ToolItem {
                label: "Duct",
                action: ToolAction::StatusHint("MEP Duct routing ready — pick supply trunk"),
            },
            ToolItem {
                label: "Pipe",
                action: ToolAction::StatusHint("MEP Pipe routing ready — pick riser axis"),
            },
            ToolItem {
                label: "Conduit",
                action: ToolAction::StatusHint("Electrical conduit routing ready"),
            },
            ToolItem {
                label: "Equipment",
                action: ToolAction::StatusHint("Place MEP AHU / panel equipment"),
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                action: ToolAction::ToggleSection,
            },
            ToolItem {
                label: "Clashes",
                action: ToolAction::OpenClashes,
            },
        ],
    },
];

const CIVIL_GROUPS: &[ToolGroup] = &[
    ToolGroup {
        title: "SITE",
        items: &[
            ToolItem {
                label: "Grading",
                action: ToolAction::StatusHint("Civil TIN surface grading tool ready"),
            },
            ToolItem {
                label: "Alignment",
                action: ToolAction::StatusHint("Horizontal alignment polyline tool ready"),
            },
            ToolItem {
                label: "Drainage",
                action: ToolAction::StatusHint("Stormwater pipe network tool ready"),
            },
        ],
    },
    ToolGroup {
        title: "MODIFY",
        items: &[
            ToolItem {
                label: "Select",
                action: ToolAction::Authoring(AuthoringTool::Select),
            },
            ToolItem {
                label: "Move",
                action: ToolAction::Authoring(AuthoringTool::Move),
            },
        ],
    },
    ToolGroup {
        title: "INSPECT",
        items: &[
            ToolItem {
                label: "Measure",
                action: ToolAction::Authoring(AuthoringTool::Measure),
            },
            ToolItem {
                label: "Section",
                action: ToolAction::ToggleSection,
            },
        ],
    },
];

/// Single docked `40px` Action Toolstrip positioned directly below the `44px` Top Bar.
#[component]
pub fn Toolstrip() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (role, active_tool, section_enabled, analysis_overlay) = {
        let app = state.read();
        (
            app.workspace_role,
            app.authoring.active_tool,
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
                div { key: "{group.title}", class: "toolstrip-group",
                    if g_idx > 0 {
                        span { class: "toolstrip-divider" }
                    }
                    span { class: "toolstrip-group-label", "{group.title}" }
                    for item in group.items {
                        {
                            let action = item.action;
                            let is_active = match action {
                                ToolAction::Authoring(t) => active_tool == t,
                                ToolAction::ToggleSection => section_enabled,
                                ToolAction::OpenAnalysis => {
                                    analysis_overlay && item.label == "Cases"
                                }
                                ToolAction::OpenClashes | ToolAction::StatusHint(_) => false,
                            };
                            let btn_cls = if is_active {
                                "tool-btn tool-btn-active"
                            } else {
                                "tool-btn"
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
                                            ToolAction::OpenClashes => {
                                                app.set_studio_view(StudioView::ClashCoord);
                                            }
                                            ToolAction::StatusHint(msg) => {
                                                app.status_message = msg.to_owned();
                                            }
                                        }
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    "{item.label}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
