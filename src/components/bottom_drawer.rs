//! Collapsible `210px` bottom workbench drawer with `Analysis Results` (native RSX `<svg>`
//! BMD/SFD chart), `Clashes`, `AI Diff`, and `Command Log` tabs.

use aecr::coordination::ClashStatus;
use aecr_ai::DiffReviewStatus;
use aecr_pig::NodePayload;
use dioxus_native::prelude::*;

use crate::rebar_detail::{
    BEAM_GOVERNING_M_ED_NEG_KNM, BEAM_GOVERNING_M_ED_POS_KNM, BEAM_GOVERNING_V_ED_KN,
    beam_ec2_capacities_for_payload,
};
use crate::state::{AppState, BottomDrawerTab, StudioView};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Collapsible `210px` bottom drawer mounted beneath the center viewport when active.
#[component]
pub fn BottomDrawer() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (
        active_tab,
        load_case,
        selected_name,
        selected_beam_payload,
        clashes,
        pending_diffs,
        diff_groups,
        history,
    ) = {
        let app = state.read();
        let selected_node = app
            .primary_selected()
            .and_then(|id| app.bus.graph().get(id));
        let sel_name = selected_node
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "Column C-204".to_owned());
        let beam_payload: Option<NodePayload> = selected_node
            .filter(|n| n.name.to_ascii_lowercase().contains("beam"))
            .map(|n| n.payload.clone());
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
            beam_payload,
            app.clash_session.clashes().to_vec(),
            diffs,
            app.diff_session.groups().to_vec(),
            app.bus.history().to_vec(),
        )
    };

    let (m_rd_pos_knm, m_rd_neg_knm, v_rds_kn) =
        beam_ec2_capacities_for_payload(selected_beam_payload.as_ref());
    let m_pos_dc = if m_rd_pos_knm > 0.0 {
        BEAM_GOVERNING_M_ED_POS_KNM / m_rd_pos_knm
    } else {
        0.0
    };
    let m_neg_dc = if m_rd_neg_knm > 0.0 {
        BEAM_GOVERNING_M_ED_NEG_KNM.abs() / m_rd_neg_knm
    } else {
        0.0
    };
    let m_dc = m_pos_dc.max(m_neg_dc);
    let v_dc = if v_rds_kn > 0.0 {
        BEAM_GOVERNING_V_ED_KN / v_rds_kn
    } else {
        0.0
    };
    let m_badge_cls = if m_dc <= 1.0 {
        "pill-badge badge-success"
    } else {
        "pill-badge badge-danger"
    };
    let m_badge_txt = format!(
        "M D/C {m_dc:.2} {}",
        if m_dc <= 1.0 { "PASS" } else { "FAIL" }
    );
    let v_badge_cls = if v_dc <= 1.0 {
        "pill-badge badge-success"
    } else {
        "pill-badge badge-danger"
    };
    let v_badge_txt = format!(
        "V D/C {v_dc:.2} {}",
        if v_dc <= 1.0 { "PASS" } else { "FAIL" }
    );
    let m_neg_label = format!("M_Ed,neg = {BEAM_GOVERNING_M_ED_NEG_KNM:.1} kN·m");
    let m_pos_label = format!("M_Ed,pos = +{BEAM_GOVERNING_M_ED_POS_KNM:.1} kN·m");
    let v_max_label = format!("V_Ed,max = +{BEAM_GOVERNING_V_ED_KN:.1} kN");
    let v_min_label = format!("V_Ed,min = -{BEAM_GOVERNING_V_ED_KN:.1} kN");
    let v_rds_label = format!("±V_Rd,s = ±{v_rds_kn:.1} kN");
    let sfd_scale_max = (v_rds_kn.max(BEAM_GOVERNING_V_ED_KN) * 1.12).max(1.0);
    let sfd_half_h = 37.0_f64;
    let sfd_y_zero = 46.0_f64;
    let sfd_y_cap_pos = sfd_y_zero - sfd_half_h * (v_rds_kn / sfd_scale_max);
    let sfd_y_cap_neg = sfd_y_zero + sfd_half_h * (v_rds_kn / sfd_scale_max);
    let sfd_y_ed_pos = sfd_y_zero - sfd_half_h * (BEAM_GOVERNING_V_ED_KN / sfd_scale_max);
    let sfd_y_ed_neg = sfd_y_zero + sfd_half_h * (BEAM_GOVERNING_V_ED_KN / sfd_scale_max);
    let sfd_poly_d =
        format!("M 28 46 L 28 {sfd_y_ed_pos:.1} L 186 46 L 344 {sfd_y_ed_neg:.1} L 344 46 Z");
    let sfd_cap_pos_lbl = format!("+V_Rd,s +{v_rds_kn:.1}");
    let sfd_cap_neg_lbl = format!("-V_Rd,s -{v_rds_kn:.1}");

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
                                    span { class: "field-value-mono", "BMD — M_Ed (kN·m) · {selected_name}" }
                                    div { class: "drawer-chart-badges",
                                        span { class: "pill-badge badge-accent", "{load_case}" }
                                        span { class: "{m_badge_cls}", "{m_badge_txt}" }
                                    }
                                }
                                div { class: "drawer-svg-wrap",
                                    svg {
                                        class: "drawer-svg-chart",
                                        width: "360",
                                        height: "96",
                                        view_box: "0 0 360 96",
                                        fill: "none",
                                        // Baseline axis + 0 tick + station ticks (0 m, 3 m, 6 m)
                                        line { x1: "28", y1: "46", x2: "344", y2: "46", stroke: "#475569", stroke_width: "1", stroke_dasharray: "3 3" }
                                        line { x1: "24", y1: "46", x2: "28", y2: "46", stroke: "#64748b", stroke_width: "1" }
                                        line { x1: "28", y1: "12", x2: "28", y2: "86", stroke: "#475569", stroke_width: "1" }
                                        line { x1: "186", y1: "42", x2: "186", y2: "86", stroke: "#475569", stroke_width: "0.8", stroke_dasharray: "2 2" }
                                        line { x1: "344", y1: "12", x2: "344", y2: "86", stroke: "#475569", stroke_width: "1" }
                                        // Exact equilibrium parabola: M_Ed,neg = -64.2 kN·m, M_Ed,pos = +74.7 kN·m (sum = 138.9 = wL²/8)
                                        path {
                                            d: "M 28 20 Q 186 132 344 20 L 344 46 L 28 46 Z",
                                            fill: "rgba(59, 130, 246, 0.22)",
                                            stroke: "#3b82f6",
                                            stroke_width: "2",
                                        }
                                        circle { cx: "186", cy: "76", r: "3.5", fill: "#3b82f6" }
                                        circle { cx: "28", cy: "20", r: "3", fill: "#f59e0b" }
                                        circle { cx: "344", cy: "20", r: "3", fill: "#f59e0b" }
                                    }
                                    span { class: "drawer-axis-zero tabular-nums", "0" }
                                }
                                div { class: "drawer-station-ticks tabular-nums",
                                    span { "0 m" }
                                    span { "3 m" }
                                    span { "6 m" }
                                }
                                div { class: "drawer-chart-metrics tabular-nums",
                                    span { "{m_neg_label}" }
                                    span { "{m_pos_label}" }
                                    span { "SLS 01: δ = 4.2 mm" }
                                }
                            }
                            div { class: "drawer-fea-chart-card",
                                div { class: "drawer-chart-header",
                                    span { class: "field-value-mono", "SFD — V_Ed (kN) · {selected_name}" }
                                    span { class: "{v_badge_cls}", "{v_badge_txt}" }
                                }
                                div { class: "drawer-svg-wrap",
                                    svg {
                                        class: "drawer-svg-chart",
                                        width: "360",
                                        height: "96",
                                        view_box: "0 0 360 96",
                                        fill: "none",
                                        line { x1: "28", y1: "46", x2: "344", y2: "46", stroke: "#475569", stroke_width: "1", stroke_dasharray: "3 3" }
                                        line { x1: "24", y1: "46", x2: "28", y2: "46", stroke: "#64748b", stroke_width: "1" }
                                        line { x1: "28", y1: "12", x2: "28", y2: "86", stroke: "#475569", stroke_width: "1" }
                                        line { x1: "186", y1: "42", x2: "186", y2: "86", stroke: "#475569", stroke_width: "0.8", stroke_dasharray: "2 2" }
                                        line { x1: "344", y1: "12", x2: "344", y2: "86", stroke: "#475569", stroke_width: "1" }
                                        // Dashed ±V_Rd,s shear capacity envelope lines
                                        line {
                                            x1: "28",
                                            y1: "{sfd_y_cap_pos:.1}",
                                            x2: "344",
                                            y2: "{sfd_y_cap_pos:.1}",
                                            stroke: "#f59e0b",
                                            stroke_width: "1.2",
                                            stroke_dasharray: "5 3",
                                            opacity: "0.85",
                                        }
                                        line {
                                            x1: "28",
                                            y1: "{sfd_y_cap_neg:.1}",
                                            x2: "344",
                                            y2: "{sfd_y_cap_neg:.1}",
                                            stroke: "#f59e0b",
                                            stroke_width: "1.2",
                                            stroke_dasharray: "5 3",
                                            opacity: "0.85",
                                        }
                                        // Linear shear force diagram (+92.6 kN left, -92.6 kN right)
                                        path {
                                            d: "{sfd_poly_d}",
                                            fill: "rgba(16, 185, 129, 0.20)",
                                            stroke: "#10b981",
                                            stroke_width: "2",
                                        }
                                        circle { cx: "28", cy: "{sfd_y_ed_pos:.1}", r: "3.5", fill: "#10b981" }
                                        circle { cx: "344", cy: "{sfd_y_ed_neg:.1}", r: "3.5", fill: "#10b981" }
                                    }
                                    span { class: "drawer-axis-zero tabular-nums", "0" }
                                    span { class: "drawer-sfd-cap-pos tabular-nums", "{sfd_cap_pos_lbl}" }
                                    span { class: "drawer-sfd-cap-neg tabular-nums", "{sfd_cap_neg_lbl}" }
                                }
                                div { class: "drawer-station-ticks tabular-nums",
                                    span { "0 m" }
                                    span { "3 m" }
                                    span { "6 m" }
                                }
                                div { class: "drawer-chart-metrics tabular-nums",
                                    span { "{v_max_label}" }
                                    span { "{v_min_label}" }
                                    span { "{v_rds_label}" }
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
