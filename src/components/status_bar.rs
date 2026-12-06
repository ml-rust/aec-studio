//! Canonical `28px` bottom status bar with drawer toggle buttons, CDE status, cursor coordinates,
//! `Snaps` / `Ortho` toggles, units, and view scale.

use aecr_ai::DiffReviewStatus;
use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::state::{AppState, BottomDrawerTab};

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
        units,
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
        let cursor = app
            .authoring
            .pending_start
            .or_else(|| app.authoring.last_snap.map(|s| s.point))
            .unwrap_or(app.camera.target);
        (
            app.bus.graph().revision().get(),
            app.bottom_drawer_tab,
            app.active_clash_count(),
            diffs,
            cursor,
            app.snaps_enabled,
            app.ortho_enabled,
            app.display_units.clone(),
            app.view_scale.clone(),
            app.authoring.active_tool,
        )
    };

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
                    "X: {target[0] * 1000.0:.0}  Y: {target[1] * 1000.0:.0}  Z: {target[2] * 1000.0:.0}"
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
                    "Ortho"
                }
                span { class: "status-sep", "|" }
                span { class: "tabular-nums", "Units: {units}" }
                span { class: "status-sep", "|" }
                span { class: "tabular-nums", "{scale}" }
            }
        }
    }
}
