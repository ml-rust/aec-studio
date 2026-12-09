//! Canonical `28px` bottom status bar with drawer toggle buttons, CDE status, cursor coordinates,
//! `Snaps` / `Axis Lock` toggles, units, and view scale.

use aecr_ai::DiffReviewStatus;
use aecr_pig::{NodePayload, PigNode};
use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::state::{AppState, BottomDrawerTab};
use crate::units::format_length_si;

fn selected_node_anchor(node: &PigNode) -> Option<[f64; 3]> {
    match &node.payload {
        NodePayload::BoxSolid { origin, size } => {
            let z = if node.name.to_ascii_lowercase().contains("beam") {
                origin[2] + size[2]
            } else {
                origin[2] + size[2] * 0.5
            };
            Some([origin[0] + size[0] * 0.5, origin[1] + size[1] * 0.5, z])
        }
        NodePayload::CylinderSolid {
            origin,
            axis,
            height,
            ..
        } => Some([
            origin[0] + axis[0] * height * 0.5,
            origin[1] + axis[1] * height * 0.5,
            origin[2] + axis[2] * height * 0.5,
        ]),
        NodePayload::CustomJson(val) => {
            let arr = val.get("origin")?.as_array()?;
            if arr.len() < 3 {
                return None;
            }
            Some([arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?])
        }
        NodePayload::Level { elevation_m, .. } => Some([0.0, 0.0, *elevation_m]),
        _ => None,
    }
}

/// Bottom `28px` studio status bar.
#[component]
pub fn StatusBar() -> Element {
    let mut state = use_context::<Signal<AppState>>();

    let (
        rev,
        active_drawer,
        active_clashes,
        pending_diffs,
        target,
        snaps_enabled,
        ortho_enabled,
        unit_sys,
        scale,
        active_tool,
    ) = {
        let app = state.read();
        let diffs = app
            .diff_session
            .groups()
            .iter()
            .filter(|g| g.status == DiffReviewStatus::Pending)
            .count();
        let cursor = if let Some(pt) = app.authoring.preview_cursor {
            if app.authoring.active_tool == AuthoringTool::PlaceFamily {
                [pt[0], pt[1], app.placement_level_z_m()]
            } else {
                pt
            }
        } else if let Some(snap) = app.authoring.last_snap {
            snap.point
        } else if let Some(start) = app.authoring.pending_start {
            start
        } else if app.authoring.active_tool == AuthoringTool::PlaceFamily {
            [
                app.camera.target[0],
                app.camera.target[1],
                app.placement_level_z_m(),
            ]
        } else if app.authoring.active_tool == AuthoringTool::Select
            && let Some(anchor) = app
                .primary_selected()
                .and_then(|id| app.bus.graph().get(id))
                .and_then(selected_node_anchor)
        {
            anchor
        } else {
            app.camera.target
        };
        (
            app.bus.graph().revision().get(),
            app.bottom_drawer_tab,
            app.active_clash_count(),
            diffs,
            cursor,
            app.snaps_enabled,
            app.ortho_enabled,
            app.display_unit_system,
            app.view_scale.clone(),
            app.authoring.active_tool,
        )
    };
    let x_lbl = format_length_si(target[0], unit_sys);
    let y_lbl = format_length_si(target[1], unit_sys);
    let z_lbl = format_length_si(target[2], unit_sys);

    let drawer_btn = |tab: BottomDrawerTab| -> &'static str {
        if active_drawer == Some(tab) {
            "status-toggle status-toggle-active"
        } else {
            "status-toggle"
        }
    };

    rsx! {
        footer { class: "studio-status-bar",
            div { class: "status-group",
                button {
                    class: drawer_btn(BottomDrawerTab::AnalysisResults),
                    onclick: move |_| {
                        state
                            .write()
                            .toggle_bottom_drawer(BottomDrawerTab::AnalysisResults);
                    },
                    "Results"
                }
                button {
                    class: drawer_btn(BottomDrawerTab::ElectricalSld),
                    onclick: move |_| {
                        state
                            .write()
                            .toggle_bottom_drawer(BottomDrawerTab::ElectricalSld);
                    },
                    "SLD"
                }
                button {
                    class: drawer_btn(BottomDrawerTab::Clashes),
                    onclick: move |_| {
                        state.write().toggle_bottom_drawer(BottomDrawerTab::Clashes);
                    },
                    if active_clashes > 0 {
                        "Clashes ({active_clashes})"
                    } else {
                        "Clashes"
                    }
                }
                button {
                    class: drawer_btn(BottomDrawerTab::AiDiff),
                    onclick: move |_| {
                        state.write().toggle_bottom_drawer(BottomDrawerTab::AiDiff);
                    },
                    if pending_diffs > 0 {
                        "AI Diff ({pending_diffs})"
                    } else {
                        "AI Diff"
                    }
                }
                button {
                    class: drawer_btn(BottomDrawerTab::CommandLog),
                    onclick: move |_| {
                        state
                            .write()
                            .toggle_bottom_drawer(BottomDrawerTab::CommandLog);
                    },
                    "Log"
                }
                span { class: "status-sep", "|" }
                span { class: "status-dot dot-success" }
                span { class: "tabular-nums", "Connected · Rev {rev}" }
                if active_tool != AuthoringTool::Select {
                    span { class: "status-sep", "|" }
                    span { class: "status-tool-chip", "{active_tool.label()}" }
                }
            }

            div { class: "status-group",
                span { class: "status-coords tabular-nums",
                    "X: {x_lbl}  Y: {y_lbl}  Z: {z_lbl}"
                }
                span { class: "status-sep", "|" }
                button {
                    class: if snaps_enabled {
                        "status-toggle status-toggle-active"
                    } else {
                        "status-toggle"
                    },
                    onclick: move |_| {
                        let mut app = state.write();
                        app.snaps_enabled = !app.snaps_enabled;
                        app.authoring.snap_tolerance_m = if app.snaps_enabled { 0.5 } else { 0.0 };
                    },
                    "Snaps"
                }
                button {
                    class: if ortho_enabled {
                        "status-toggle status-toggle-active"
                    } else {
                        "status-toggle"
                    },
                    onclick: move |_| {
                        let mut app = state.write();
                        app.ortho_enabled = !app.ortho_enabled;
                    },
                    "Axis Lock"
                }
                span { class: "status-sep", "|" }
                button {
                    class: "status-toggle status-units-btn tabular-nums",
                    r#type: "button",
                    title: "Cycle display unit system (mm / cm / m / ft-in / dec-ft)",
                    onclick: move |_| {
                        let mut app = state.write();
                        let next = app.display_unit_system.next();
                        app.set_display_unit_system(next);
                    },
                    span { "Units: {unit_sys.short_label()}" }
                    svg {
                        class: "status-units-caret",
                        width: "8",
                        height: "8",
                        view_box: "0 0 8 8",
                        fill: "none",
                        stroke: "currentColor",
                        stroke_width: "1.4",
                        stroke_linecap: "round",
                        stroke_linejoin: "round",
                        polyline { points: "1.5 2.75 4 5.25 6.5 2.75" }
                    }
                }
                span { class: "status-sep", "|" }
                span { class: "tabular-nums", "{scale}" }
            }
        }
    }
}
