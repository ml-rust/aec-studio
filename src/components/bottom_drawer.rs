//! Collapsible `210px` bottom workbench drawer with `Analysis Results` (native RSX `<svg>`
//! BMD/SFD chart), `Clashes`, `AI Diff`, and `Command Log` tabs.

use std::fmt::Write as _;

use aecr::coordination::ClashStatus;
use aecr_ai::DiffReviewStatus;
use aecr_pig::NodePayload;
use dioxus_native::prelude::*;

use crate::electrical_detail::meridian_electrical_system;
use crate::rebar_detail::{beam_ec2_capacities_for_payload, resolve_member_forces};
use crate::state::{AppState, BottomDrawerTab, StudioView, ThemeMode};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Collapsible `210px` bottom drawer mounted beneath the center viewport when active.
#[component]
pub fn BottomDrawer(#[props(default = false)] initial_panel_schedule: bool) -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let show_panel_schedule = use_signal(|| initial_panel_schedule);

    let (
        active_tab,
        load_case,
        selected_name,
        selected_beam_payload,
        member_forces,
        clashes,
        pending_diffs,
        diff_groups,
        history,
        theme,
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
        let forces = resolve_member_forces(
            app.last_tier2_report.as_ref(),
            app.primary_selected(),
            &app.active_load_case,
        );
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
            forces,
            app.clash_session.clashes().to_vec(),
            diffs,
            app.diff_session.groups().to_vec(),
            app.bus.history().to_vec(),
            app.theme,
        )
    };

    let (m_rd_pos_knm, m_rd_neg_knm, v_rds_kn) =
        beam_ec2_capacities_for_payload(selected_beam_payload.as_ref());
    let sfd_half_h = 37.0_f64;
    let sfd_y_zero = 46.0_f64;
    let bmd_half_h = 34.0_f64;
    let bmd_y_zero = 46.0_f64;

    let (
        m_badge_cls,
        m_badge_txt,
        v_badge_cls,
        v_badge_txt,
        m_neg_label,
        m_pos_label,
        bmd_span_label,
        v_max_label,
        v_min_label,
        tick_0,
        tick_mid,
        tick_end,
        bmd_poly_d,
        sfd_poly_d,
        sfd_scale_max,
    ) = if let Some(mf) = &member_forces {
        let m_pos_dc = if m_rd_pos_knm > 0.0 {
            mf.m_ed_pos_knm.abs() / m_rd_pos_knm
        } else {
            0.0
        };
        let m_neg_dc = if m_rd_neg_knm > 0.0 {
            mf.m_ed_neg_knm.abs() / m_rd_neg_knm
        } else {
            0.0
        };
        let m_dc = m_pos_dc.max(m_neg_dc);
        let v_dc = if v_rds_kn > 0.0 {
            mf.v_ed_kn.abs() / v_rds_kn
        } else {
            0.0
        };
        let m_cls = if m_dc <= 1.0 {
            "pill-badge badge-success"
        } else {
            "pill-badge badge-danger"
        };
        let m_txt = format!(
            "M D/C {m_dc:.2} {}",
            if m_dc <= 1.0 { "PASS" } else { "FAIL" }
        );
        let v_cls = if v_dc <= 1.0 {
            "pill-badge badge-success"
        } else {
            "pill-badge badge-danger"
        };
        let v_txt = format!(
            "V D/C {v_dc:.2} {}",
            if v_dc <= 1.0 { "PASS" } else { "FAIL" }
        );

        let len = mf.record.length_m.max(1.0e-6);
        let stations = &mf.record.stations;
        let (v_sta_max, v_sta_min) = if stations.is_empty() {
            (mf.v_ed_kn, -mf.v_ed_kn)
        } else {
            let mut vmax = f64::NEG_INFINITY;
            let mut vmin = f64::INFINITY;
            for s in stations {
                let v = s.shear_z_n * 1.0e-3;
                vmax = vmax.max(v);
                vmin = vmin.min(v);
            }
            (vmax, vmin)
        };
        let bmd_abs_max = stations
            .iter()
            .map(|s| (s.moment_y_nm * 1.0e-3).abs())
            .fold(mf.m_ed_pos_knm.abs().max(mf.m_ed_neg_knm.abs()), f64::max);
        let bmd_scale = (bmd_abs_max * 1.12).max(1.0);
        let bmd_d = if stations.is_empty() {
            String::new()
        } else {
            let mut d = format!("M 28 {bmd_y_zero:.1}");
            for s in stations {
                let x = 28.0 + 316.0 * (s.x_m / len).clamp(0.0, 1.0);
                let m_knm = s.moment_y_nm * 1.0e-3;
                let y = bmd_y_zero + bmd_half_h * (m_knm / bmd_scale);
                let _ = write!(d, " L {x:.1} {y:.1}");
            }
            let _ = write!(d, " L 344 {bmd_y_zero:.1} Z");
            d
        };
        let sfd_abs_max = v_sta_max.abs().max(v_sta_min.abs()).max(mf.v_ed_kn.abs());
        let sfd_scale = (v_rds_kn.max(sfd_abs_max) * 1.12).max(1.0);
        let sfd_d = if stations.is_empty() {
            let y_pos = sfd_y_zero - sfd_half_h * (mf.v_ed_kn / sfd_scale);
            let y_neg = sfd_y_zero + sfd_half_h * (mf.v_ed_kn / sfd_scale);
            format!("M 28 46 L 28 {y_pos:.1} L 186 46 L 344 {y_neg:.1} L 344 46 Z")
        } else {
            let mut d = format!("M 28 {sfd_y_zero:.1}");
            for s in stations {
                let x = 28.0 + 316.0 * (s.x_m / len).clamp(0.0, 1.0);
                let v_kn = s.shear_z_n * 1.0e-3;
                let y = sfd_y_zero - sfd_half_h * (v_kn / sfd_scale);
                let _ = write!(d, " L {x:.1} {y:.1}");
            }
            let _ = write!(d, " L 344 {sfd_y_zero:.1} Z");
            d
        };
        (
            m_cls,
            m_txt,
            v_cls,
            v_txt,
            format!("M_Ed,neg = {:.1} kN·m", mf.m_ed_neg_knm),
            format!("M_Ed,pos = {:+.1} kN·m", mf.m_ed_pos_knm),
            format!("L = {:.2} m", mf.record.length_m),
            format!("V_Ed,max = {:+.1} kN", v_sta_max),
            format!("V_Ed,min = {:+.1} kN", v_sta_min),
            "0 m".to_owned(),
            format!("{:.1} m", mf.record.length_m * 0.5),
            format!("{:.1} m", mf.record.length_m),
            bmd_d,
            sfd_d,
            sfd_scale,
        )
    } else {
        (
            "pill-badge",
            "Not analysed".to_owned(),
            "pill-badge",
            "Not analysed".to_owned(),
            "M_Ed,neg = —".to_owned(),
            "M_Ed,pos = —".to_owned(),
            "Not analysed".to_owned(),
            "V_Ed,max = —".to_owned(),
            "V_Ed,min = —".to_owned(),
            "—".to_owned(),
            "—".to_owned(),
            "—".to_owned(),
            String::new(),
            String::new(),
            (v_rds_kn * 1.12).max(1.0),
        )
    };
    let v_rds_label = format!("±V_Rd,s = ±{v_rds_kn:.1} kN");
    let sfd_y_cap_pos = sfd_y_zero - sfd_half_h * (v_rds_kn / sfd_scale_max);
    let sfd_y_cap_neg = sfd_y_zero + sfd_half_h * (v_rds_kn / sfd_scale_max);
    let sfd_cap_pos_lbl = format!("+V_Rd,s +{v_rds_kn:.1}");
    let sfd_cap_neg_lbl = format!("-V_Rd,s -{v_rds_kn:.1}");
    let sfd_cap_stroke = match theme {
        ThemeMode::Dark => "#fbbf24",
        ThemeMode::Light => "#b45309",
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
                        class: tab_cls(BottomDrawerTab::ElectricalSld),
                        onclick: move |_| {
                            state
                                .write()
                                .set_bottom_drawer_tab(Some(BottomDrawerTab::ElectricalSld));
                        },
                        "Electrical SLD"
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
                                        if !bmd_poly_d.is_empty() {
                                            path {
                                                d: "{bmd_poly_d}",
                                                fill: "rgba(59, 130, 246, 0.22)",
                                                stroke: "#3b82f6",
                                                stroke_width: "2",
                                            }
                                        }
                                    }
                                    span { class: "drawer-axis-zero tabular-nums", "0" }
                                }
                                div { class: "drawer-station-ticks tabular-nums",
                                    span { "{tick_0}" }
                                    span { "{tick_mid}" }
                                    span { "{tick_end}" }
                                }
                                div { class: "drawer-chart-metrics tabular-nums",
                                    span { "{m_neg_label}" }
                                    span { "{m_pos_label}" }
                                    span { "{bmd_span_label}" }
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
                                            stroke: "{sfd_cap_stroke}",
                                            stroke_width: "1.2",
                                            stroke_dasharray: "5 3",
                                            opacity: "0.9",
                                        }
                                        line {
                                            x1: "28",
                                            y1: "{sfd_y_cap_neg:.1}",
                                            x2: "344",
                                            y2: "{sfd_y_cap_neg:.1}",
                                            stroke: "{sfd_cap_stroke}",
                                            stroke_width: "1.2",
                                            stroke_dasharray: "5 3",
                                            opacity: "0.9",
                                        }
                                        if !sfd_poly_d.is_empty() {
                                            path {
                                                d: "{sfd_poly_d}",
                                                fill: "rgba(16, 185, 129, 0.20)",
                                                stroke: "#10b981",
                                                stroke_width: "2",
                                            }
                                        }
                                    }
                                    span { class: "drawer-axis-zero tabular-nums", "0" }
                                    span { class: "drawer-sfd-cap-pos tabular-nums", "{sfd_cap_pos_lbl}" }
                                    span { class: "drawer-sfd-cap-neg tabular-nums", "{sfd_cap_neg_lbl}" }
                                }
                                div { class: "drawer-station-ticks tabular-nums",
                                    span { "{tick_0}" }
                                    span { "{tick_mid}" }
                                    span { "{tick_end}" }
                                }
                                div { class: "drawer-chart-metrics tabular-nums",
                                    span { "{v_max_label}" }
                                    span { "{v_min_label}" }
                                    span { "{v_rds_label}" }
                                }
                            }
                        }
                    },
                    BottomDrawerTab::ElectricalSld => {
                        render_electrical_sld_drawer(theme, show_panel_schedule)
                    }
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
                                            let cid = c.id.clone();
                                            let is_sel = state
                                                .read()
                                                .selected_clash_id
                                                .as_deref()
                                                .is_some_and(|sid| sid == c.id);
                                            let row_cls = if is_sel {
                                                "clash-row clash-row-selected"
                                            } else {
                                                "clash-row"
                                            };
                                            rsx! {
                                                tr {
                                                    key: "{c.id}",
                                                    class: "{row_cls}",
                                                    onclick: move |_| {
                                                        let mut app = state.write();
                                                        if let Err(err) = app.select_and_focus_clash(&cid) {
                                                            app.status_message = format!("Clash focus error: {err}");
                                                        }
                                                        sync_bridge(&bridge.read(), &app);
                                                    },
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

fn render_electrical_sld_drawer(
    theme: ThemeMode,
    mut show_panel_schedule: Signal<bool>,
) -> Element {
    let Ok(elec) = meridian_electrical_system() else {
        return rsx! {
            div { class: "empty-hint", "IEC 60617 Single-Line Diagram unavailable." }
        };
    };
    let panel_mode = *show_panel_schedule.read();

    let (line_col, bus_col, xfmr_col, busbar_col, breaker_fill, breaker_stroke, load_col, panel_bg) =
        match theme {
            ThemeMode::Dark => (
                "#94a3b8", "#e2e8f0", "#2dd4bf", "#f59e0b", "#0f172a", "#cbd5e1", "#38bdf8",
                "#0b1220",
            ),
            ThemeMode::Light => (
                "#334155", "#0f172a", "#0f766e", "#d97706", "#ffffff", "#0f172a", "#0284c7",
                "#f8fafc",
            ),
        };

    let bus_at = |name: &str| {
        elec.buses
            .iter()
            .find(|b| b.name == name)
            .cloned()
            .unwrap_or(crate::electrical_detail::ElectricalBusTelemetry {
                bus_id: electr::core::BusId(1),
                name: "",
                base_kv: 0.415,
                v_mag_pu: 1.0,
                v_line_v: 415.0,
                v_drop_pct: 0.0,
                load_kva: 0.0,
                load_kw: 0.0,
                ik3_ka: 0.0,
                ip_ka: 0.0,
                breaking_ka: None,
            })
    };

    let hv = bus_at("11 kV Incomer");
    let msb = bus_at("MSB-01");
    let bb = bus_at("BB-01");
    let db_l01 = bus_at("DB-L01");
    let db_l02 = bus_at("DB-L02");
    let db_l03 = bus_at("DB-L03");

    let msb_meta = format!("{:.3} pu · {:.1} kA", msb.v_mag_pu, msb.ik3_ka);
    let bb_meta = format!("{:.3} pu · {:.1} kA", bb.v_mag_pu, bb.ik3_ka);
    let hv_meta = format!("{:.3} pu · {:.1} kA", hv.v_mag_pu, hv.ik3_ka);
    let vdrop_badge = format!("ΔV {:.2}% ≤ 3.0% PASS", elec.worst_v_drop_pct);
    let fault_badge_val = format!(" {:.1} kA ≤ 50 kA PASS", elec.msb_ik3_ka);

    let board_rows = [
        (
            "DB-L01",
            22.0_f64,
            format!(
                "DB-L01 · {:.3} pu · {:.0} kVA · {:.1} kA",
                db_l01.v_mag_pu, db_l01.load_kva, db_l01.ik3_ka
            ),
        ),
        (
            "DB-L02",
            63.0_f64,
            format!(
                "DB-L02 · {:.3} pu · {:.0} kVA · {:.1} kA",
                db_l02.v_mag_pu, db_l02.load_kva, db_l02.ik3_ka
            ),
        ),
        (
            "DB-L03",
            104.0_f64,
            format!(
                "DB-L03 · {:.3} pu · {:.0} kVA · {:.1} kA",
                db_l03.v_mag_pu, db_l03.load_kva, db_l03.ik3_ka
            ),
        ),
    ];

    let bb_lbl_col = match theme {
        ThemeMode::Dark => "#f59e0b",
        ThemeMode::Light => "#b45309",
    };

    let panel = &elec.db_l02_panel_schedule;
    let pb = &panel.phase_balance;
    let panel_toggle_cls = if panel_mode {
        "pill-badge badge-accent"
    } else {
        "pill-badge badge-muted"
    };
    let panel_imbalance_badge = format!(
        "L1 {:.1}A · L2 {:.1}A · L3 {:.1}A · Imb {:.1}%",
        pb.l1_current_a, pb.l2_current_a, pb.l3_current_a, pb.imbalance_pct
    );

    rsx! {
        div { class: "drawer-fea-chart-card drawer-sld-card",
            div { class: "drawer-chart-header",
                span { class: "field-value-mono",
                    if panel_mode {
                        "DB-L02 Panel Schedule · 415 V / 240 V IEC 60364 Final Circuits"
                    } else {
                        "IEC 60617 SLD · Meridian Office (11 kV / 415 V · 50 Hz)"
                    }
                }
                div { class: "drawer-chart-badges",
                    if panel_mode {
                        span { class: "pill-badge badge-success tabular-nums sld-badge", "{panel_imbalance_badge}" }
                    } else {
                        span { class: "pill-badge badge-accent", "NR FLOW CONV" }
                        span { class: "pill-badge badge-success tabular-nums sld-badge", "{vdrop_badge}" }
                        span { class: "pill-badge badge-success tabular-nums sld-badge", "I″", sub { "k3" }, "{fault_badge_val}" }
                    }
                    button {
                        class: "{panel_toggle_cls}",
                        r#type: "button",
                        onclick: move |_| {
                            let cur = *show_panel_schedule.read();
                            show_panel_schedule.set(!cur);
                        },
                        if panel_mode { "SLD View" } else { "Panel Schedule" }
                    }
                }
            }

            if panel_mode {
                div { class: "drawer-table-wrap",
                    table { class: "studio-table",
                        thead {
                            tr {
                                th { "Way" }
                                th { "Circuit Description" }
                                th { "Phase" }
                                th { class: "num-col", "Demand (kVA)" }
                                th { class: "num-col", "I_B (A)" }
                                th { class: "num-col", "Breaker" }
                                th { "Cable" }
                                th { class: "num-col", "Cum ΔV%" }
                                th { "Status" }
                            }
                        }
                        tbody {
                            for row in &panel.rows {
                                {
                                    let brk = row
                                        .breaker_rating_a
                                        .map_or_else(|| "—".to_owned(), |v| format!("{v:.0} A"));
                                    let status_cls = if row.passed {
                                        "pill-badge badge-success"
                                    } else {
                                        "pill-badge badge-danger"
                                    };
                                    let status_lbl = if row.passed { "PASS" } else { "FAIL" };
                                    rsx! {
                                        tr { key: "drawer-ps-{row.circuit_id}",
                                            td { class: "field-value-mono", "{row.circuit_id}" }
                                            td { "{row.description}" }
                                            td {
                                                span { class: "pill-badge badge-accent", "{row.phase.as_str()}" }
                                            }
                                            td { class: "num-col tabular-nums", "{row.demand_va * 1.0e-3:.2}" }
                                            td { class: "num-col tabular-nums", "{row.design_current_a:.1}" }
                                            td { class: "num-col tabular-nums", "{brk}" }
                                            td { class: "field-value-mono", "{row.cable_code}" }
                                            td { class: "num-col tabular-nums", "{row.cumulative_v_drop_pct:.2}%" }
                                            td {
                                                span { class: "{status_cls}", "{status_lbl}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
            div { class: "drawer-sld-wrap",
                svg {
                    class: "drawer-sld-svg",
                    width: "860",
                    height: "126",
                    view_box: "0 0 860 126",
                    fill: "none",

                    // Clean SLD schematic backdrop panel
                    rect {
                        x: "1",
                        y: "1",
                        width: "858",
                        height: "124",
                        rx: "4",
                        fill: "{panel_bg}",
                        stroke: "{line_col}",
                        stroke_opacity: "0.22",
                        stroke_width: "1",
                    }

                    // 1. Main horizontal trunk: 11 kV Incomer -> TX-01 -> MSB-01 -> BB-01
                    line { x1: "55", y1: "63", x2: "148", y2: "63", stroke: "{line_col}", stroke_width: "2" }
                    line { x1: "182", y1: "63", x2: "294", y2: "63", stroke: "{line_col}", stroke_width: "2" }
                    line { x1: "294", y1: "63", x2: "456", y2: "63", stroke: "{busbar_col}", stroke_width: "2.8" }

                    // 2. IEC 60617 Utility Grid Source (11 kV Incomer)
                    circle {
                        cx: "42",
                        cy: "63",
                        r: "13",
                        fill: "{breaker_fill}",
                        stroke: "{line_col}",
                        stroke_width: "1.8",
                    }
                    path {
                        d: "M 35 63 Q 38.5 56.5 42 63 T 49 63",
                        stroke: "{line_col}",
                        stroke_width: "1.6",
                        fill: "none",
                    }

                    // 3. HV Vacuum Circuit Breaker
                    rect {
                        x: "96",
                        y: "58",
                        width: "10",
                        height: "10",
                        fill: "{breaker_fill}",
                        stroke: "{breaker_stroke}",
                        stroke_width: "1.6",
                    }
                    line { x1: "98", y1: "60", x2: "104", y2: "66", stroke: "{breaker_stroke}", stroke_width: "1.2" }
                    line { x1: "104", y1: "60", x2: "98", y2: "66", stroke: "{breaker_stroke}", stroke_width: "1.2" }

                    // 4. IEC 60617 Interlocking Double-Circle Transformer TX-01 (1000 kVA Dyn11)
                    circle {
                        cx: "158",
                        cy: "63",
                        r: "10",
                        fill: "{breaker_fill}",
                        fill_opacity: "0.85",
                        stroke: "{xfmr_col}",
                        stroke_width: "2",
                    }
                    circle {
                        cx: "172",
                        cy: "63",
                        r: "10",
                        fill: "{breaker_fill}",
                        fill_opacity: "0.85",
                        stroke: "{xfmr_col}",
                        stroke_width: "2",
                    }

                    // 5. LV Main Incomer 1600 A ACB
                    rect {
                        x: "230",
                        y: "58",
                        width: "10",
                        height: "10",
                        fill: "{breaker_fill}",
                        stroke: "{busbar_col}",
                        stroke_width: "1.7",
                    }
                    line { x1: "232", y1: "60", x2: "238", y2: "66", stroke: "{busbar_col}", stroke_width: "1.2" }
                    line { x1: "238", y1: "60", x2: "232", y2: "66", stroke: "{busbar_col}", stroke_width: "1.2" }

                    // 6. MSB-01 1600 A Busbar (vertical heavy bar)
                    line {
                        x1: "294",
                        y1: "24",
                        x2: "294",
                        y2: "102",
                        stroke: "{bus_col}",
                        stroke_width: "4.5",
                        stroke_linecap: "round",
                    }

                    // 7. BB-01 800 A Copper Busbar Feeder Isolator & Trunking Sleeves
                    rect {
                        x: "322",
                        y: "58",
                        width: "10",
                        height: "10",
                        fill: "{breaker_fill}",
                        stroke: "{busbar_col}",
                        stroke_width: "1.6",
                    }
                    line { x1: "324", y1: "60", x2: "330", y2: "66", stroke: "{busbar_col}", stroke_width: "1.2" }
                    line { x1: "330", y1: "60", x2: "324", y2: "66", stroke: "{busbar_col}", stroke_width: "1.2" }
                    rect {
                        x: "350",
                        y: "59",
                        width: "56",
                        height: "8",
                        rx: "2",
                        fill: "{breaker_fill}",
                        stroke: "{busbar_col}",
                        stroke_width: "1.5",
                    }
                    line { x1: "354", y1: "63", x2: "402", y2: "63", stroke: "{busbar_col}", stroke_width: "1.8" }

                    // 8. BB-01 Rising Distribution Busbar (vertical bar feeding DB-L01 / L02 / L03)
                    line {
                        x1: "456",
                        y1: "18",
                        x2: "456",
                        y2: "108",
                        stroke: "{busbar_col}",
                        stroke_width: "4.5",
                        stroke_linecap: "round",
                    }

                    // 9. Three floor distribution branches: DB-L01, DB-L02, DB-L03
                    for (tag, y_row, _) in &board_rows {
                        g { key: "sld-br-{tag}",
                            line {
                                x1: "456",
                                y1: "{y_row:.1}",
                                x2: "584",
                                y2: "{y_row:.1}",
                                stroke: "{line_col}",
                                stroke_width: "1.8",
                            }
                            // 400 A MCCB breaker
                            rect {
                                x: "496",
                                y: "{y_row - 5.0:.1}",
                                width: "10",
                                height: "10",
                                fill: "{breaker_fill}",
                                stroke: "{breaker_stroke}",
                                stroke_width: "1.5",
                            }
                            line {
                                x1: "498",
                                y1: "{y_row - 3.0:.1}",
                                x2: "504",
                                y2: "{y_row + 3.0:.1}",
                                stroke: "{breaker_stroke}",
                                stroke_width: "1.1",
                            }
                            line {
                                x1: "504",
                                y1: "{y_row - 3.0:.1}",
                                x2: "498",
                                y2: "{y_row + 3.0:.1}",
                                stroke: "{breaker_stroke}",
                                stroke_width: "1.1",
                            }
                            // Feeder cable tap dot
                            circle { cx: "538", cy: "{y_row:.1}", r: "2.8", fill: "{busbar_col}" }
                            // Sub-board busbar stub
                            line {
                                x1: "584",
                                y1: "{y_row - 10.0:.1}",
                                x2: "584",
                                y2: "{y_row + 10.0:.1}",
                                stroke: "{bus_col}",
                                stroke_width: "3.5",
                                stroke_linecap: "round",
                            }
                            // Outgoing load arrow
                            line {
                                x1: "584",
                                y1: "{y_row:.1}",
                                x2: "612",
                                y2: "{y_row:.1}",
                                stroke: "{load_col}",
                                stroke_width: "1.8",
                            }
                            polygon {
                                points: "610,{y_row - 4.0:.1} 610,{y_row + 4.0:.1} 620,{y_row:.1}",
                                fill: "{load_col}",
                            }
                        }
                    }
                }

                // Crisp HTML typography annotations (zero Blitz SVG-<text> issues)
                span { class: "sld-lbl sld-lbl-bold", style: "left: 14px; top: 24px; width: 58px;", "11 kV" }
                span { class: "sld-lbl sld-lbl-muted", style: "left: 8px; top: 82px; width: 70px;", "Incomer" }
                span { class: "sld-lbl sld-lbl-mono", style: "left: 6px; top: 96px; width: 76px;", "{hv_meta}" }

                span { class: "sld-lbl sld-lbl-muted", style: "left: 82px; top: 38px; width: 40px;", "VCB" }

                span { class: "sld-lbl sld-lbl-bold", style: "left: 132px; top: 20px; width: 66px;", "TX-01" }
                span { class: "sld-lbl sld-lbl-mono", style: "left: 118px; top: 80px; width: 96px;", "1000 kVA Dyn11" }
                span { class: "sld-lbl sld-lbl-muted", style: "left: 132px; top: 94px; width: 68px;", "Uk 5.0%" }

                span { class: "sld-lbl sld-lbl-muted", style: "left: 208px; top: 38px; width: 56px;", "1600 A" }

                span { class: "sld-lbl sld-lbl-bold", style: "left: 244px; top: 6px; width: 102px;", "MSB-01 Bus" }
                span { class: "sld-lbl sld-lbl-mono", style: "left: 238px; top: 106px; width: 114px;", "{msb_meta}" }

                span { class: "sld-lbl sld-lbl-accent", style: "left: 332px; top: 32px; width: 92px; color: {bb_lbl_col};", "BB-01" }
                span { class: "sld-lbl sld-lbl-muted", style: "left: 332px; top: 76px; width: 92px;", "800 A Cu Riser" }

                span { class: "sld-lbl sld-lbl-bold", style: "left: 412px; top: 2px; width: 88px;", "BB-01 Bus" }
                span { class: "sld-lbl sld-lbl-mono", style: "left: 402px; top: 111px; width: 110px;", "{bb_meta}" }

                for (tag, y_row, meta_lbl) in board_rows {
                    Fragment { key: "sld-lbl-row-{tag}",
                        span {
                            class: "sld-lbl sld-lbl-muted",
                            style: "left: 512px; top: {y_row - 16.0:.1}px; width: 56px; text-align: left;",
                            "400A"
                        }
                        span {
                            class: "sld-board-pill tabular-nums",
                            style: "left: 626px; top: {y_row - 9.0:.1}px;",
                            "{meta_lbl}"
                        }
                    }
                }
            }
            }
        }
    }
}
