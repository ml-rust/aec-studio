//! Collapsible `210px` bottom workbench drawer with `Analysis Results` (native RSX `<svg>`
//! BMD/SFD chart), `Clashes`, `AI Diff`, and `Command Log` tabs.

use aecr::coordination::ClashStatus;
use aecr_ai::DiffReviewStatus;
use dioxus_native::prelude::*;

use crate::state::{AppState, BottomDrawerTab, StudioView};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Collapsible `210px` bottom drawer mounted beneath the center viewport when active.
#[component]
pub fn BottomDrawer() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (active_tab, load_case, selected_name, clashes, pending_diffs, diff_groups, history) = {
        let app = state.read();
        let sel_name = app
            .primary_selected()
            .and_then(|id| app.bus.graph().get(id).map(|n| n.name.clone()))
            .unwrap_or_else(|| "Column C-204".to_owned());
        let diffs = app
            .diff_session
            .groups()
            .iter()
            .filter(|g| g.status == DiffReviewStatus::Pending)
            .count();
        (
            app.bottom_drawer_tab,
            app.active_load_case.clone(),
            sel_name,
            app.clash_session.clashes().to_vec(),
            diffs,
            app.diff_session.groups().to_vec(),
            app.bus.history().to_vec(),
        )
    };

    let Some(tab) = active_tab else {
        return rsx! {};
    };

    let tab_cls = |t: BottomDrawerTab| -> &'static str {
        if tab == t {
            "drawer-tab drawer-tab-active"
        } else {
            "drawer-tab"
        }
    };

    rsx! {
        section { class: "bottom-drawer",
            div { class: "drawer-header",
                div { class: "drawer-tabs",
                    button {
                        class: tab_cls(BottomDrawerTab::AnalysisResults),
                        onclick: move |_| {
                            state
                                .write()
                                .set_bottom_drawer_tab(Some(BottomDrawerTab::AnalysisResults));
                        },
                        "Analysis Results"
                    }
                    button {
                        class: tab_cls(BottomDrawerTab::Clashes),
                        onclick: move |_| {
                            state
                                .write()
                                .set_bottom_drawer_tab(Some(BottomDrawerTab::Clashes));
                        },
                        "Clashes ({clashes.len()})"
                    }
                    button {
                        class: tab_cls(BottomDrawerTab::AiDiff),
                        onclick: move |_| {
                            state
                                .write()
                                .set_bottom_drawer_tab(Some(BottomDrawerTab::AiDiff));
                        },
                        "AI Diff ({pending_diffs})"
                    }
                    button {
                        class: tab_cls(BottomDrawerTab::CommandLog),
                        onclick: move |_| {
                            state
                                .write()
                                .set_bottom_drawer_tab(Some(BottomDrawerTab::CommandLog));
                        },
                        "Command Log"
                    }
                }
                button {
                    class: "drawer-close-btn",
                    title: "Close Drawer",
                    onclick: move |_| {
                        state.write().set_bottom_drawer_tab(None);
                    },
                    "×"
                }
            }

            div { class: "drawer-body",
                match tab {
                    BottomDrawerTab::AnalysisResults => rsx! {
                        div { class: "drawer-fea-grid",
                            div { class: "drawer-fea-chart-card",
                                div { class: "drawer-chart-header",
                                    span { class: "field-value-mono", "BMD — M_ed (kN·m) · {selected_name}" }
                                    span { class: "pill-badge badge-accent", "{load_case}" }
                                }
                                svg {
                                    class: "drawer-svg-chart",
                                    width: "360",
                                    height: "112",
                                    view_box: "0 0 360 112",
                                    fill: "none",
                                    // Baseline axis
                                    line { x1: "28", y1: "56", x2: "344", y2: "56", stroke: "#475569", stroke_width: "1", stroke_dasharray: "3 3" }
                                    line { x1: "28", y1: "16", x2: "28", y2: "98", stroke: "#475569", stroke_width: "1" }
                                    line { x1: "344", y1: "16", x2: "344", y2: "98", stroke: "#475569", stroke_width: "1" }
                                    // Filled parabolic bending moment diagram
                                    path {
                                        d: "M 28 32 Q 186 122 344 32 L 344 56 L 28 56 Z",
                                        fill: "rgba(59, 130, 246, 0.22)",
                                        stroke: "#3b82f6",
                                        stroke_width: "2",
                                    }
                                    // Peak markers
                                    circle { cx: "186", cy: "77", r: "3.5", fill: "#3b82f6" }
                                    circle { cx: "28", cy: "32", r: "3", fill: "#f59e0b" }
                                    circle { cx: "344", cy: "32", r: "3", fill: "#f59e0b" }
                                }
                                div { class: "drawer-chart-metrics tabular-nums",
                                    span { "M_neg = -64.2 kN·m" }
                                    span { "M_pos = +118.4 kN·m" }
                                    span { "δ_max = 4.2 mm (L/1428)" }
                                }
                            }
                            div { class: "drawer-fea-chart-card",
                                div { class: "drawer-chart-header",
                                    span { class: "field-value-mono", "SFD — V_ed (kN) · {selected_name}" }
                                    span { class: "pill-badge badge-success", "D/C 0.84 PASS" }
                                }
                                svg {
                                    class: "drawer-svg-chart",
                                    width: "360",
                                    height: "112",
                                    view_box: "0 0 360 112",
                                    fill: "none",
                                    line { x1: "28", y1: "56", x2: "344", y2: "56", stroke: "#475569", stroke_width: "1", stroke_dasharray: "3 3" }
                                    line { x1: "28", y1: "16", x2: "28", y2: "98", stroke: "#475569", stroke_width: "1" }
                                    line { x1: "344", y1: "16", x2: "344", y2: "98", stroke: "#475569", stroke_width: "1" }
                                    // Linear shear force diagram (positive left, negative right)
                                    path {
                                        d: "M 28 56 L 28 20 L 186 56 L 344 92 L 344 56 Z",
                                        fill: "rgba(16, 185, 129, 0.20)",
                                        stroke: "#10b981",
                                        stroke_width: "2",
                                    }
                                    circle { cx: "28", cy: "20", r: "3.5", fill: "#10b981" }
                                    circle { cx: "344", cy: "92", r: "3.5", fill: "#10b981" }
                                }
                                div { class: "drawer-chart-metrics tabular-nums",
                                    span { "V_max = +92.6 kN" }
                                    span { "V_min = -92.6 kN" }
                                    span { "V_Rd,c = 138.0 kN" }
                                }
                            }
                        }
                    },
                    BottomDrawerTab::Clashes => rsx! {
                        div { class: "drawer-table-wrap",
                            table { class: "studio-table",
                                thead {
                                    tr {
                                        th { "ID" }
                                        th { "Rule" }
                                        th { "Clash Point (m)" }
                                        th { "Status" }
                                    }
                                }
                                tbody {
                                    for c in clashes {
                                        {
                                            let badge = match c.status {
                                                ClashStatus::Active => "badge-danger",
                                                ClashStatus::Reviewed => "badge-warning",
                                                ClashStatus::Approved | ClashStatus::Resolved => "badge-success",
                                            };
                                            let [cx, cy, cz] = c.clash_point;
                                            let pt_label = format!("({cx:.2}, {cy:.2}, {cz:.2})");
                                            rsx! {
                                                tr { key: "{c.id}",
                                                    td { class: "field-value-mono", "{c.id}" }
                                                    td { "{c.rule_name}" }
                                                    td { class: "field-value-mono tabular-nums", "{pt_label}" }
                                                    td {
                                                        span { class: "pill-badge {badge}", "{c.status}" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    BottomDrawerTab::AiDiff => rsx! {
                        div { class: "drawer-list",
                            for g in diff_groups {
                                {
                                    let gid = g.id;
                                    let summary = format!(
                                        "+{} / ~{} / -{} node(s)",
                                        g.added_nodes.len(),
                                        g.modified_nodes.len(),
                                        g.removed_nodes.len(),
                                    );
                                    rsx! {
                                        div { key: "diff-{gid}", class: "drawer-row",
                                            span { class: "field-value-mono", "#{gid}" }
                                            span { class: "drawer-row-main", "{summary}" }
                                            span { class: "pill-badge badge-accent", "{g.status:?}" }
                                            button {
                                                class: "btn",
                                                onclick: move |_| {
                                                    let mut app = state.write();
                                                    app.set_studio_view(StudioView::AiDiff);
                                                    sync_bridge(&bridge.read(), &app);
                                                },
                                                "Review"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    BottomDrawerTab::CommandLog => rsx! {
                        div { class: "drawer-list",
                            for rec in history.iter().rev().take(6) {
                                div { key: "rev-{rec.revision.get()}", class: "drawer-row",
                                    span { class: "pill-badge badge-muted tabular-nums", "Rev {rec.revision.get()}" }
                                    span { class: "field-value-mono", "{rec.actor.as_str()}" }
                                    span { class: "drawer-row-main tabular-nums", "{rec.affected_nodes.len()} node(s) affected" }
                                }
                            }
                        }
                    },
                }
            }
        }
    }
}
