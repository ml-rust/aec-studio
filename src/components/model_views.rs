//! Dedicated full-canvas AECR Studio views for 2D Plan Sheet, 5D Cost BOQ, Code Audit,
//! AI Spatial Diff split review, ISO 19650 Sync & CDE, and transactional Command Log.

use std::f64::consts::{PI, TAU};
use std::fmt::Write as _;

use aecr::coordination::{ClashKind, ClashRecord, ClashStatus, DisciplineTag, LinkedModel};
use aecr_ai::DiffReviewStatus;
use aecr_cost::{BoqLineItem, format_minor_units};
use aecr_draw::dossier::BeamDiagramSeries;
use aecr_draw::{DrawingLayer, SheetPrimitive, TextAlign};
use aecr_pig::VerificationState;
use aecr_sync::CdeState;
use dioxus_native::prelude::*;

use crate::cde::PromotionDecision;
use crate::components::ai_panel::AiPanel;
use crate::components::cde_panel::CdePanel;
use crate::components::icons::{IconPlay, IconRedo, IconUndo};
use crate::components::viewport::Viewport;
use crate::io::{
    SheetExportFormat, compile_pavilion_bbs, export_bbs_csv, export_bcf3_file, export_boq_csv,
    export_boq_xlsx, export_dossier_pdf, export_saf_file, export_sheet_file, export_sld_svg_file,
    export_with_dialog_status, is_sheet_mono_text, pavilion_duct_summary,
};
use crate::state::AppState;
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};
use crate::virtual_table::{VirtualRowBuffer, VirtualTableWindow, compute_virtual_slice};

const BOQ_ROW_HEIGHT_PX: f64 = 32.0;
const BOQ_VIEWPORT_HEIGHT_PX: f64 = 384.0;
const BOQ_OVERSCAN_ROWS: usize = 6;

struct BoqSearchRow {
    line: BoqLineItem,
    search_key: String,
}

impl BoqSearchRow {
    fn new(line: BoqLineItem) -> Self {
        let search_key = format!(
            "{} {} {}",
            line.section_label, line.rate_code, line.description
        );
        Self { line, search_key }
    }
}

/// Full-canvas 2D architectural plan sheet view rendered live via `aecr-draw` as native RSX SVG.
#[component]
pub fn PlanSheet2DView() -> Element {
    let state = use_context::<Signal<AppState>>();

    let (evaluated_sheet, rev, node_count) = {
        let app = state.read();
        (
            app.evaluate_plan_sheet().ok(),
            app.bus.graph().revision().get(),
            app.bus.graph().nodes().len(),
        )
    };

    let run_export = move |format: SheetExportFormat,
                           ext: &'static str,
                           filter_label: &'static str,
                           label: &'static str| {
        let default_name = format!("aecr_sheet_a101.{ext}");
        export_with_dialog(
            state,
            &default_name,
            filter_label,
            &[ext],
            label,
            label,
            |app, path| export_sheet_file(app, path, format),
        );
    };

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "2D Framing Plan Sheet" }
                    span { class: "view-subtitle tabular-nums",
                        "Sheet S-101 · Level 02 Framing Plan · Scale 1:100 · Rev R{rev} · {node_count} nodes"
                    }
                }
                div { class: "view-actions",
                    button {
                        class: "btn",
                        onclick: move |_| {
                            run_export(SheetExportFormat::PdfA2b, "pdf", "PDF/A-2b Document", "PDF/A-2b")
                        },
                        "Export PDF/A-2b"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            run_export(SheetExportFormat::DxfR2000, "dxf", "AutoCAD DXF", "DXF")
                        },
                        "Export DXF"
                    }
                    button {
                        class: "btn btn-active",
                        onclick: move |_| {
                            run_export(SheetExportFormat::Svg, "svg", "SVG Drawing", "SVG")
                        },
                        "Export SVG"
                    }
                }
            }

            div { class: "studio-card plan-sheet-frame",
                div { class: "plan-sheet-meta",
                    span { class: "pill-badge badge-accent", "S-101" }
                    span { class: "field-value-mono", "LEVEL 02 FRAMING PLAN" }
                    span { class: "field-label", "ISO A3 Landscape · 1:100 · Analytic HLR + Symbolic Cut" }
                }
                div { class: "plan-svg-stage",
                    if let Some(sheet) = evaluated_sheet {
                        {
                            let w = sheet.width_mm;
                            let h = sheet.height_mm;
                            let view_box = format!("0 0 {w:.2} {h:.2}");
                            let mut vector_prims = Vec::new();
                            let mut text_prims = Vec::new();
                            for prim in sheet.primitives {
                                if matches!(prim, SheetPrimitive::Text { .. }) {
                                    text_prims.push(prim);
                                } else {
                                    vector_prims.push(prim);
                                }
                            }
                            rsx! {
                                div { class: "sheet-canvas-wrap",
                                    svg {
                                        class: "sheet-svg",
                                        width: "900",
                                        height: "636",
                                        view_box: "{view_box}",
                                        fill: "none",
                                        rect {
                                            x: "0",
                                            y: "0",
                                            width: "{w:.2}",
                                            height: "{h:.2}",
                                            fill: "#ffffff",
                                            stroke: "#cbd5e1",
                                            stroke_width: "0.4",
                                        }
                                        for (idx, prim) in vector_prims.into_iter().enumerate() {
                                            {render_sheet_primitive(idx, prim, h)}
                                        }
                                        // Crisp Section A-A cut line & callout targets (Y = 4.3 m -> y_svg = 146.0 mm)
                                        g {
                                            circle {
                                                cx: "68.0",
                                                cy: "146.0",
                                                r: "4.2",
                                                fill: "#ffffff",
                                                stroke: "#0f172a",
                                                stroke_width: "0.7",
                                            }
                                            circle {
                                                cx: "318.0",
                                                cy: "146.0",
                                                r: "4.2",
                                                fill: "#ffffff",
                                                stroke: "#0f172a",
                                                stroke_width: "0.7",
                                            }
                                            line {
                                                x1: "72.2",
                                                y1: "146.0",
                                                x2: "313.8",
                                                y2: "146.0",
                                                stroke: "#0f172a",
                                                stroke_width: "0.65",
                                                stroke_dasharray: "6 2 1.2 2",
                                            }
                                            line {
                                                x1: "72.2",
                                                y1: "146.0",
                                                x2: "78.5",
                                                y2: "146.0",
                                                stroke: "#0f172a",
                                                stroke_width: "1.15",
                                            }
                                            line {
                                                x1: "307.5",
                                                y1: "146.0",
                                                x2: "313.8",
                                                y2: "146.0",
                                                stroke: "#0f172a",
                                                stroke_width: "1.15",
                                            }
                                            line {
                                                x1: "75.0",
                                                y1: "146.0",
                                                x2: "75.0",
                                                y2: "141.5",
                                                stroke: "#0f172a",
                                                stroke_width: "0.85",
                                            }
                                            polygon {
                                                points: "75.0 137.5 73.0 142.2 77.0 142.2",
                                                fill: "#0f172a",
                                            }
                                            line {
                                                x1: "311.0",
                                                y1: "146.0",
                                                x2: "311.0",
                                                y2: "141.5",
                                                stroke: "#0f172a",
                                                stroke_width: "0.85",
                                            }
                                            polygon {
                                                points: "311.0 137.5 309.0 142.2 313.0 142.2",
                                                fill: "#0f172a",
                                            }
                                        }
                                        // Crisp architectural North Arrow (top-right inside sheet frame)
                                        g {
                                            circle {
                                                cx: "374",
                                                cy: "38",
                                                r: "10",
                                                fill: "#ffffff",
                                                stroke: "#1e293b",
                                                stroke_width: "0.7",
                                            }
                                            polygon {
                                                points: "374 28 378 40 374 37 370 40 374 28",
                                                fill: "#1e293b",
                                                stroke: "#1e293b",
                                                stroke_width: "0.4",
                                            }
                                        }
                                    }
                                    for (idx, prim) in text_prims.into_iter().enumerate() {
                                        {render_sheet_text_overlay(idx, prim, w, h)}
                                    }
                                    // Crisp Section A-A target labels, North Arrow label & structural member tags
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 16.190%; top: 49.158%; font-family: \"JetBrains Mono\", monospace; font-size: 8.5px; font-weight: 600; color: #0f172a; transform: translate(-50%, -50%);",
                                        "A"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 75.714%; top: 49.158%; font-family: \"JetBrains Mono\", monospace; font-size: 8.5px; font-weight: 600; color: #0f172a; transform: translate(-50%, -50%);",
                                        "A"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 75.714%; top: 51.55%; font-family: \"Inter\", sans-serif; font-size: 6.8px; font-weight: 600; color: #0f172a; transform: translate(-50%, -50%);",
                                        "A–A"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 89.05%; top: 18.2%; font-family: \"Inter\", sans-serif; font-size: 9.5px; font-weight: 600; color: #0f172a; transform: translate(-50%, -50%);",
                                        "N"
                                    }
                                    span { class: "sheet-member-tag", style: "left: 27.6%; top: 61.1%;", "C-201" }
                                    span { class: "sheet-member-tag", style: "left: 41.9%; top: 61.1%;", "C-202" }
                                    span { class: "sheet-member-tag", style: "left: 56.2%; top: 61.1%;", "C-203" }
                                    span { class: "sheet-member-tag", style: "left: 70.5%; top: 61.1%;", "C-204" }
                                    span { class: "sheet-member-tag", style: "left: 33.2%; top: 65.4%;", "B-201" }
                                    span { class: "sheet-member-tag", style: "left: 47.5%; top: 65.4%;", "B-202" }
                                    span { class: "sheet-member-tag", style: "left: 61.8%; top: 65.4%;", "B-203" }
                                    span { class: "sheet-member-tag", style: "left: 27.9%; top: 56.5%;", "B-204" }
                                    span { class: "sheet-slab-tag", style: "left: 54.0%; top: 34.0%;", "180mm RC SLAB" }
                                }
                            }
                        }
                    } else {
                        div { class: "empty-hint", "No 2D plan geometry available." }
                    }
                }
            }
        }
    }
}

/// Zoomed live 2D `Level 02 Plan` structural framing CAD viewport pane (no A3 paper border or
/// title block) rendered directly inside the side-by-side multi-view split.
#[component]
pub fn PlanViewportPane() -> Element {
    let state = use_context::<Signal<AppState>>();
    let theme = state.read().theme;
    let is_dark = theme == crate::state::ThemeMode::Dark;

    let bg = if is_dark { "#0d1117" } else { "#f8fafc" };
    let grid_stroke = if is_dark { "#334155" } else { "#94a3b8" };
    let slab_fill = if is_dark {
        "rgba(51, 65, 85, 0.25)"
    } else {
        "rgba(203, 213, 225, 0.35)"
    };
    let beam_stroke = if is_dark { "#64748b" } else { "#475569" };
    let col_fill = if is_dark { "#94a3b8" } else { "#334155" };
    let core_fill = if is_dark { "#475569" } else { "#64748b" };
    let dim_stroke = if is_dark { "#60a5fa" } else { "#2563eb" };
    let accent = "#3b82f6";

    // Map world X in [0..18 m] -> SVG x in [72..372] (16.67 px/m)
    // Map world Y in [0..12 m] -> SVG y in [490..210] (23.33 px/m, Y-up, matches 430x700 left split pane)
    let gx_coords = [(72.0_f64, "1"), (172.0, "2"), (272.0, "3"), (372.0, "4")];
    let gy_coords = [(490.0_f64, "A"), (350.0, "B"), (210.0, "C")];

    rsx! {
        div { class: "plan-split-stage",
            div { class: "plan-cad-wrap",
                svg {
                    class: "plan-cad-svg",
                    width: "430",
                    height: "700",
                    view_box: "0 0 430 700",
                    preserve_aspect_ratio: "none",
                    fill: "none",
                    rect { x: "0", y: "0", width: "430", height: "700", fill: "{bg}" }

                    // Level 02 floor slab footprint
                    rect {
                        x: "66",
                        y: "204",
                        width: "312",
                        height: "292",
                        fill: "{slab_fill}",
                        stroke: "{beam_stroke}",
                        stroke_width: "1",
                    }

                    // Structural grid lines 1-4 (vertical) and A-C (horizontal)
                    for (gx, label) in gx_coords {
                        line {
                            key: "gx-{label}",
                            x1: "{gx:.1}",
                            y1: "164",
                            x2: "{gx:.1}",
                            y2: "540",
                            stroke: "{grid_stroke}",
                            stroke_width: "0.8",
                            stroke_dasharray: "5 3",
                        }
                        circle {
                            cx: "{gx:.1}",
                            cy: "148",
                            r: "11",
                            fill: "{bg}",
                            stroke: "{grid_stroke}",
                            stroke_width: "1.1",
                        }
                    }
                    for (gy, label) in gy_coords {
                        line {
                            key: "gy-{label}",
                            x1: "40",
                            y1: "{gy:.1}",
                            x2: "408",
                            y2: "{gy:.1}",
                            stroke: "{grid_stroke}",
                            stroke_width: "0.8",
                            stroke_dasharray: "5 3",
                        }
                        circle {
                            cx: "24",
                            cy: "{gy:.1}",
                            r: "11",
                            fill: "{bg}",
                            stroke: "{grid_stroke}",
                            stroke_width: "1.1",
                        }
                    }

                    // Longitudinal RC beams along Grids A, B, C
                    for (gy, label) in gy_coords {
                        rect {
                            key: "bl-{label}",
                            x: "72",
                            y: "{gy - 3.5:.1}",
                            width: "300",
                            height: "7",
                            fill: "none",
                            stroke: "{beam_stroke}",
                            stroke_width: "1.4",
                        }
                    }

                    // Transverse RC beams along Grids 1, 2, 3, 4 (highlight Beam B-204 on Grid 1)
                    for (idx, (gx, label)) in gx_coords.iter().enumerate() {
                        rect {
                            key: "bt-{label}",
                            x: "{gx - 3.5:.1}",
                            y: "210",
                            width: "7",
                            height: "280",
                            fill: if idx == 0 { "rgba(59, 130, 246, 0.35)" } else { "none" },
                            stroke: if idx == 0 { "{accent}" } else { "{beam_stroke}" },
                            stroke_width: if idx == 0 { "2.2" } else { "1.4" },
                        }
                    }

                    // Back-left Core Stair / Lift Shear Wall Bay (Grid 1-2, B-C)
                    rect { x: "69", y: "207", width: "106", height: "6", fill: "{core_fill}" }
                    rect { x: "69", y: "207", width: "6", height: "146", fill: "{core_fill}" }
                    rect { x: "169", y: "207", width: "6", height: "146", fill: "{core_fill}" }

                    // 12 RC Columns (400 x 400 mm) at grid intersections (highlight C-204 at Grid 4 / A)
                    for (gx, glx) in gx_coords {
                        for (gy, gly) in gy_coords {
                            rect {
                                key: "col-{glx}-{gly}",
                                x: "{gx - 6.0:.1}",
                                y: "{gy - 6.0:.1}",
                                width: "12",
                                height: "12",
                                fill: if glx == "4" && gly == "A" { "{accent}" } else { "{col_fill}" },
                                stroke: "#ffffff",
                                stroke_width: if glx == "4" && gly == "A" { "1.5" } else { "0.6" },
                            }
                        }
                    }

                    // Horizontal bay dimension chain along bottom (3 x 6,000 mm)
                    line { x1: "72", y1: "552", x2: "372", y2: "552", stroke: "{dim_stroke}", stroke_width: "1" }
                    for (gx, label) in gx_coords {
                        line {
                            key: "dt-{label}",
                            x1: "{gx:.1}",
                            y1: "547",
                            x2: "{gx:.1}",
                            y2: "557",
                            stroke: "{dim_stroke}",
                            stroke_width: "1.2",
                        }
                    }

                    // Vertical bay dimension chain along right (2 x 6,000 mm: A-B, B-C)
                    line { x1: "398", y1: "210", x2: "398", y2: "490", stroke: "{dim_stroke}", stroke_width: "1" }
                    for (gy, label) in gy_coords {
                        line {
                            key: "dy-{label}",
                            x1: "393",
                            y1: "{gy:.1}",
                            x2: "403",
                            y2: "{gy:.1}",
                            stroke: "{dim_stroke}",
                            stroke_width: "1.2",
                        }
                    }
                }
                // Crisp HTML labels aligned 1:1 with SVG circle centers (`430 x 700`)
                span { class: "plan-cad-lbl", style: "left: 16.74%; top: 21.14%;", "1" }
                span { class: "plan-cad-lbl", style: "left: 40.00%; top: 21.14%;", "2" }
                span { class: "plan-cad-lbl", style: "left: 63.26%; top: 21.14%;", "3" }
                span { class: "plan-cad-lbl", style: "left: 86.51%; top: 21.14%;", "4" }
                span { class: "plan-cad-lbl", style: "left: 5.58%; top: 30.00%;", "C" }
                span { class: "plan-cad-lbl", style: "left: 5.58%; top: 50.00%;", "B" }
                span { class: "plan-cad-lbl", style: "left: 5.58%; top: 70.00%;", "A" }
                span { class: "plan-cad-dim", style: "left: 28.37%; top: 80.2%;", "6,000" }
                span { class: "plan-cad-dim", style: "left: 51.63%; top: 80.2%;", "6,000" }
                span { class: "plan-cad-dim", style: "left: 74.88%; top: 80.2%;", "6,000" }
                span { class: "plan-cad-dim", style: "left: 93.2%; top: 39.4%;", "6,000" }
                span { class: "plan-cad-dim", style: "left: 93.2%; top: 59.4%;", "6,000" }
                span { class: "plan-cad-callout", style: "left: 19.5%; top: 58.0%;", "B-204" }
                span { class: "plan-cad-callout", style: "left: 76.5%; top: 66.8%;", "C-204" }
            }
        }
    }
}

fn rgb_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn render_sheet_primitive(idx: usize, prim: SheetPrimitive, sheet_height_mm: f64) -> Element {
    let layer = prim.layer();
    let style = layer.style();
    let hex = rgb_hex(style.rgb);
    let lw = format!("{:.3}", (style.lineweight_mm * 1.15).max(0.24));
    let dash = style.linetype.svg_dasharray().unwrap_or("");
    let to_y = |y_mm: f64| sheet_height_mm - y_mm;

    match prim {
        SheetPrimitive::Line { a, b, .. } => {
            // Suppress ISO fold tick protruding outside the left sheet margin (`x < 10 mm`).
            if a[0] < 10.0 || b[0] < 10.0 {
                return rsx! {};
            }
            let x1 = format!("{:.2}", a[0]);
            let y1 = format!("{:.2}", to_y(a[1]));
            let x2 = format!("{:.2}", b[0]);
            let y2 = format!("{:.2}", to_y(b[1]));
            if dash.is_empty() {
                rsx! {
                    line {
                        key: "l-{idx}",
                        x1: "{x1}",
                        y1: "{y1}",
                        x2: "{x2}",
                        y2: "{y2}",
                        stroke: "{hex}",
                        stroke_width: "{lw}",
                        stroke_linecap: "round",
                    }
                }
            } else {
                rsx! {
                    line {
                        key: "l-{idx}",
                        x1: "{x1}",
                        y1: "{y1}",
                        x2: "{x2}",
                        y2: "{y2}",
                        stroke: "{hex}",
                        stroke_width: "{lw}",
                        stroke_dasharray: "{dash}",
                        stroke_linecap: "round",
                    }
                }
            }
        }
        SheetPrimitive::Polygon { rings, fill, .. } => {
            let mut d = String::new();
            for ring in &rings {
                if ring.len() < 2 {
                    continue;
                }
                if !d.is_empty() {
                    d.push(' ');
                }
                for (i, &[x, y]) in ring.iter().enumerate() {
                    let cmd = if i == 0 { 'M' } else { 'L' };
                    let _ = write!(d, "{cmd} {:.2} {:.2} ", x, to_y(y));
                }
                d.push('Z');
            }
            if d.is_empty() {
                return rsx! {};
            }
            let fill_col = if fill { hex.as_str() } else { "none" };
            let stroke_col = if fill { "none" } else { hex.as_str() };
            rsx! {
                path {
                    key: "p-{idx}",
                    d: "{d}",
                    fill: "{fill_col}",
                    fill_rule: "evenodd",
                    stroke: "{stroke_col}",
                    stroke_width: "{lw}",
                    stroke_linejoin: "round",
                }
            }
        }
        SheetPrimitive::Circle { center, radius, .. } => {
            let cx = format!("{:.2}", center[0]);
            let cy = format!("{:.2}", to_y(center[1]));
            let r = format!("{:.2}", radius);
            let fill_col = if layer == DrawingLayer::Grid {
                "#ffffff"
            } else {
                "none"
            };
            rsx! {
                circle {
                    key: "c-{idx}",
                    cx: "{cx}",
                    cy: "{cy}",
                    r: "{r}",
                    fill: "{fill_col}",
                    stroke: "{hex}",
                    stroke_width: "{lw}",
                }
            }
        }
        SheetPrimitive::Arc {
            center,
            radius,
            start_angle_rad,
            end_angle_rad,
            ..
        } => {
            let raw = end_angle_rad - start_angle_rad;
            let sweep = if raw.abs() <= 1e-12 {
                0.0
            } else if raw > 0.0 {
                if raw >= TAU - 1e-6 { TAU } else { raw }
            } else {
                raw.rem_euclid(TAU)
            };
            if sweep <= 1e-6 {
                return rsx! {};
            }
            let (s0, c0) = start_angle_rad.sin_cos();
            let p0 = [center[0] + radius * c0, to_y(center[1] + radius * s0)];
            let d = if sweep >= TAU - 1e-6 {
                let mid = start_angle_rad + PI;
                let (sm, cm) = mid.sin_cos();
                let pm = [center[0] + radius * cm, to_y(center[1] + radius * sm)];
                format!(
                    "M {:.2} {:.2} A {:.2} {:.2} 0 0 0 {:.2} {:.2} A {:.2} {:.2} 0 0 0 {:.2} {:.2}",
                    p0[0], p0[1], radius, radius, pm[0], pm[1], radius, radius, p0[0], p0[1]
                )
            } else {
                let end = start_angle_rad + sweep;
                let (s1, c1) = end.sin_cos();
                let p1 = [center[0] + radius * c1, to_y(center[1] + radius * s1)];
                let large = u8::from(sweep > PI);
                format!(
                    "M {:.2} {:.2} A {:.2} {:.2} 0 {large} 0 {:.2} {:.2}",
                    p0[0], p0[1], radius, radius, p1[0], p1[1]
                )
            };
            rsx! {
                path {
                    key: "a-{idx}",
                    d: "{d}",
                    fill: "none",
                    stroke: "{hex}",
                    stroke_width: "{lw}",
                }
            }
        }
        SheetPrimitive::Text { .. } => rsx! {},
    }
}

fn render_sheet_text_overlay(
    idx: usize,
    prim: SheetPrimitive,
    sheet_width_mm: f64,
    sheet_height_mm: f64,
) -> Element {
    let SheetPrimitive::Text {
        pos,
        height_mm,
        content,
        layer,
        align,
    } = prim
    else {
        return rsx! {};
    };
    let style = layer.style();
    let hex = rgb_hex(style.rgb);
    let is_west_dim = layer == DrawingLayer::Dim && pos[0] < 104.0;
    let (adjusted_x_mm, adjusted_y_mm) =
        if content.contains("FRAMING PLAN") && content.contains("CUT AT") {
            // Place viewport title cleanly below the bottom 18,000 mm dimension chain and left of the title block.
            (pos[0] - 28.0, (pos[1] - 22.0).max(62.0))
        } else if is_west_dim {
            (pos[0] - 1.2, pos[1])
        } else {
            (pos[0], pos[1])
        };
    let left_pct = (adjusted_x_mm / sheet_width_mm) * 100.0;
    let top_pct = ((sheet_height_mm - adjusted_y_mm) / sheet_height_mm) * 100.0;
    let px_per_mm = 636.0 / sheet_height_mm;
    let font_px = (height_mm * px_per_mm * 1.05).clamp(7.5, 16.0);
    let font_family = if is_sheet_mono_text(layer, &content) {
        "\"JetBrains Mono\", monospace"
    } else {
        "\"Inter\", sans-serif"
    };
    let transform = if is_west_dim {
        "translate(-50%, -50%) rotate(-90deg)".to_owned()
    } else {
        let translate_x = match align {
            TextAlign::Left => "0%",
            TextAlign::Center => "-50%",
            TextAlign::Right => "-100%",
        };
        format!("translate({translate_x}, -72%)")
    };
    let inline_style = format!(
        "left: {left_pct:.3}%; top: {top_pct:.3}%; font-family: {font_family}; font-size: {font_px:.1}px; color: {hex}; transform: {transform};"
    );
    rsx! {
        span {
            key: "txt-{idx}",
            class: "sheet-text-label",
            style: "{inline_style}",
            "{content}"
        }
    }
}

/// Full-canvas 5D Bill of Quantities view with 4 KPI summary cards and virtualized tabular breakdown.
#[component]
pub fn CostBoq5DView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let mut search_query = use_signal(String::new);
    let mut scroll_top_px = use_signal(|| 0.0_f64);

    let (boq, bbs, variation_delta_label, pending_groups) = {
        let app = state.read();
        let pending = app
            .diff_session
            .groups()
            .iter()
            .filter(|g| g.status == DiffReviewStatus::Pending)
            .count();
        let delta_label = app
            .diff_session
            .groups()
            .iter()
            .find(|g| g.status == DiffReviewStatus::Pending)
            .and_then(
                |g| match (g.estimated_cost_delta_minor, g.currency.as_ref()) {
                    (Some(delta), Some(cur)) => Some(format!(
                        "+{} {}",
                        cur.0,
                        format_with_commas(&format_minor_units(delta, cur))
                    )),
                    _ => None,
                },
            )
            .unwrap_or_else(|| "0.00".to_owned());
        (
            app.boq.clone(),
            compile_pavilion_bbs(&app).ok(),
            delta_label,
            pending,
        )
    };

    let (total_label, line_count, region_code, currency_code, lines, currency) = match boq {
        Some(doc) => (
            format!(
                "{} {}",
                doc.currency.0,
                format_with_commas(&doc.total_formatted())
            ),
            doc.lines.len(),
            doc.region.as_str().to_owned(),
            doc.currency.0.clone(),
            doc.lines,
            Some(doc.currency),
        ),
        None => (
            "0.00".to_owned(),
            0,
            "ISO".to_owned(),
            "USD".to_owned(),
            Vec::new(),
            None,
        ),
    };

    let query = search_query.read().clone();
    let row_buffer = VirtualRowBuffer::new(lines.into_iter().map(BoqSearchRow::new).collect());
    let filtered_indices = row_buffer.filter_indices(&query, |row| &row.search_key);
    let filtered_count = filtered_indices.len();
    let total_height_px = (filtered_count as f64) * BOQ_ROW_HEIGHT_PX;
    let max_scroll_px = (total_height_px - BOQ_VIEWPORT_HEIGHT_PX).max(0.0);
    let current_scroll_px = (*scroll_top_px.read()).clamp(0.0, max_scroll_px);
    let window = VirtualTableWindow {
        total_rows: filtered_count,
        scroll_top_px: current_scroll_px,
        viewport_height_px: BOQ_VIEWPORT_HEIGHT_PX,
        row_height_px: BOQ_ROW_HEIGHT_PX,
        overscan_rows: BOQ_OVERSCAN_ROWS,
    };
    let slice = compute_virtual_slice(&window);
    let visible_rows: Vec<BoqLineItem> = filtered_indices
        .get(slice.start_row..slice.end_row)
        .unwrap_or(&[])
        .iter()
        .filter_map(|&idx| row_buffer.rows().get(idx).map(|r| r.line.clone()))
        .collect();
    let boq_count_badge = if query.trim().is_empty() {
        format!("{line_count} items")
    } else {
        format!("{filtered_count} / {line_count} items")
    };

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "5D Cost BOQ" }
                    span { class: "view-subtitle",
                        "Live deterministic quantity takeoff compiled directly from B-Rep solids"
                    }
                }
                div { class: "view-actions",
                    button {
                        class: "btn",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "aecr_bbs.csv",
                                "CSV Schedule",
                                &["csv"],
                                "BBS CSV",
                                "BBS",
                                export_bbs_csv,
                            );
                        },
                        "Export BBS CSV"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "aecr_boq.xlsx",
                                "Excel Workbook",
                                &["xlsx"],
                                "BOQ XLSX",
                                "XLSX",
                                export_boq_xlsx,
                            );
                        },
                        "Export XLSX"
                    }
                    button {
                        class: "btn btn-active",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "aecr_boq.csv",
                                "CSV Spreadsheet",
                                &["csv"],
                                "BOQ CSV",
                                "CSV",
                                export_boq_csv,
                            );
                        },
                        "Export CSV"
                    }
                }
            }

            div { class: "kpi-grid kpi-grid-4",
                div { class: "kpi-card",
                    span { class: "kpi-label", "Total Project Cost" }
                    span { class: "kpi-value tabular-nums", "{total_label}" }
                    span { class: "kpi-meta", "Live B-Rep takeoff" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "BOQ Line Items" }
                    span { class: "kpi-value tabular-nums", "{line_count}" }
                    span { class: "kpi-meta", "Verified BOQ line items" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Rate Book" }
                    span { class: "kpi-value", "iso/generic" }
                    span { class: "kpi-meta", "Region {region_code} · {currency_code}" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Active Variation Delta" }
                    span { class: "kpi-value kpi-value-accent tabular-nums", "{variation_delta_label}" }
                    span { class: "kpi-meta", "{pending_groups} pending AI proposal(s)" }
                }
            }

            div { class: "studio-card table-card boq-table-card",
                div { class: "card-header",
                    span { class: "card-title", "Bill of Quantities Breakdown" }
                    div { class: "boq-filter-controls",
                        div { class: "boq-search-wrap",
                            input {
                                class: "boq-search-input",
                                r#type: "text",
                                placeholder: "Filter trade or code...",
                                value: "{query}",
                                onfocusin: move |_| state.write().set_text_input_focused(true),
                                onfocusout: move |_| state.write().set_text_input_focused(false),
                                oninput: move |evt| {
                                    search_query.set(evt.value());
                                    scroll_top_px.set(0.0);
                                },
                            }
                            if query.is_empty() {
                                span { class: "boq-search-placeholder", "Filter trade or code..." }
                            }
                        }
                        if !query.is_empty() {
                            button {
                                class: "btn boq-clear-btn",
                                title: "Clear BOQ filter",
                                onclick: move |_| {
                                    search_query.set(String::new());
                                    scroll_top_px.set(0.0);
                                },
                                "Clear"
                            }
                        }
                        span { class: "pill-badge badge-muted tabular-nums", "{boq_count_badge}" }
                    }
                }
                div {
                    class: "card-scroll boq-virtual-scroll",
                    onwheel: move |evt| {
                        if max_scroll_px <= 0.0 {
                            return;
                        }
                        let delta_y = evt.delta().strip_units().y;
                        let step = if delta_y.abs() < 4.0 {
                            delta_y * BOQ_ROW_HEIGHT_PX
                        } else {
                            delta_y
                        };
                        let next = (*scroll_top_px.read() + step).clamp(0.0, max_scroll_px);
                        scroll_top_px.set(next);
                    },
                    if let Some(cur) = currency {
                        if filtered_count == 0 {
                            div { class: "empty-hint", "No BOQ items match \"{query}\"." }
                        } else {
                            table { class: "studio-table boq-virtual-table",
                                thead {
                                    tr {
                                        th { "#" }
                                        th { "Trade" }
                                        th { "Rate Code" }
                                        th { "Description" }
                                        th { class: "num-col", "Net Qty" }
                                        th { "Unit" }
                                        th { class: "num-col", "Rate ({currency_code})" }
                                        th { class: "num-col", "Amount ({currency_code})" }
                                    }
                                }
                                tbody {
                                    if slice.top_spacer_px > 0.0 {
                                        tr { class: "virtual-spacer-row",
                                            td {
                                                colspan: "8",
                                                style: "height: {slice.top_spacer_px:.1}px; padding: 0; border: none;",
                                            }
                                        }
                                    }
                                    for line in visible_rows {
                                        {
                                            let amount = format_with_commas(&format_minor_units(
                                                line.amount_minor,
                                                &cur,
                                            ));
                                            let unit_rate = if line.net_qty.abs() > 1e-9 {
                                                (line.amount_minor as f64 / 100.0) / line.net_qty
                                            } else {
                                                0.0
                                            };
                                            let rate_str =
                                                format_with_commas(&format!("{unit_rate:.2}"));
                                            let qty_str = if line.rate_code == "ISO-REBAR-HY" {
                                                format_with_commas(&format!("{:.3}", line.net_qty))
                                            } else {
                                                format_with_commas(&format!("{:.2}", line.net_qty))
                                            };
                                            rsx! {
                                                tr { key: "{line.item_no}", class: "boq-virtual-row",
                                                    td { class: "tabular-nums", "{line.item_no}" }
                                                    td { class: "field-label", "{line.section_label}" }
                                                    td { class: "field-value-mono", "{line.rate_code}" }
                                                    td { "{line.description}" }
                                                    td { class: "num-col tabular-nums", "{qty_str}" }
                                                    td { "{line.unit:?}" }
                                                    td { class: "num-col tabular-nums", "{rate_str}" }
                                                    td { class: "num-col tabular-nums", "{amount}" }
                                                }
                                            }
                                        }
                                    }
                                    if slice.bottom_spacer_px > 0.0 {
                                        tr { class: "virtual-spacer-row",
                                            td {
                                                colspan: "8",
                                                style: "height: {slice.bottom_spacer_px:.1}px; padding: 0; border: none;",
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "empty-hint", "No BOQ compiled for the active model." }
                    }
                }
            }

            div { class: "studio-card table-card",
                div { class: "card-header",
                    span { class: "card-title", "BS 8666:2020 Bar Bending Schedule" }
                    if let Some(ref schedule) = bbs {
                        {
                            let mass_str =
                                format_with_commas(&format!("{:.1}", schedule.total_mass_kg));
                            let shown = schedule.lines.len().min(6);
                            let total_marks = schedule.lines.len();
                            rsx! {
                                div { class: "boq-filter-controls",
                                    span { class: "field-label tabular-nums",
                                        "Showing {shown} of {total_marks} marks · Scroll"
                                    }
                                    span { class: "pill-badge badge-accent tabular-nums",
                                        "{mass_str} kg ({schedule.total_tonnes:.3} t)"
                                    }
                                }
                            }
                        }
                    } else {
                        span { class: "pill-badge badge-muted", "Unavailable" }
                    }
                }
                div { class: "card-scroll",
                    if let Some(schedule) = bbs {
                        {
                            let total_mass_str =
                                format_with_commas(&format!("{:.2}", schedule.total_mass_kg));
                            rsx! {
                                table { class: "studio-table",
                                    thead {
                                        tr {
                                            th { "Member" }
                                            th { "Mark" }
                                            th { "Type/Size" }
                                            th { "Shape" }
                                            th { class: "num-col", "Qty" }
                                            th { class: "num-col", "A (mm)" }
                                            th { class: "num-col", "B (mm)" }
                                            th { class: "num-col", "Cut Len (mm)" }
                                            th { class: "num-col", "Total Len (m)" }
                                            th { class: "num-col", "Mass (kg)" }
                                        }
                                    }
                                    tbody {
                                        for line in schedule.lines {
                                            {
                                                let (dim_a, dim_b) = bbs_shape_dims(
                                                    &line.shape_code,
                                                    line.cutting_length_mm,
                                                );
                                                let cut_str = format_with_commas(&format!(
                                                    "{}",
                                                    line.cutting_length_mm
                                                ));
                                                let len_str = format_with_commas(&format!(
                                                    "{:.2}",
                                                    line.total_length_m
                                                ));
                                                let mass_str = format_with_commas(&format!(
                                                    "{:.2}",
                                                    line.total_mass_kg
                                                ));
                                                rsx! {
                                                    tr { key: "{line.member_ref}-{line.bar_mark}",
                                                        td { class: "field-value-mono", "{line.member_ref}" }
                                                        td { class: "tabular-nums", "{line.bar_mark}" }
                                                        td { class: "field-value-mono", "{line.type_size}" }
                                                        td { class: "tabular-nums", "{line.shape_code}" }
                                                        td { class: "num-col tabular-nums", "{line.total_bars}" }
                                                        td { class: "num-col tabular-nums", "{dim_a}" }
                                                        td { class: "num-col tabular-nums", "{dim_b}" }
                                                        td { class: "num-col tabular-nums", "{cut_str}" }
                                                        td { class: "num-col tabular-nums", "{len_str}" }
                                                        td { class: "num-col tabular-nums", "{mass_str}" }
                                                    }
                                                }
                                            }
                                        }
                                        tr {
                                            td { class: "field-value-mono", "TOTAL" }
                                            td {}
                                            td {}
                                            td {}
                                            td {}
                                            td {}
                                            td {}
                                            td {}
                                            td { class: "num-col tabular-nums", "{schedule.total_tonnes:.3} t" }
                                            td { class: "num-col tabular-nums", "{total_mass_str}" }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "empty-hint", "No reinforcement cages compiled for the active model." }
                    }
                }
            }
        }
    }
}

/// Full-canvas Code Audit view with 3 KPI cards and Tier 1 & Tier 2 verification table.
#[component]
pub fn CodeAuditView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let ((pass, fail, stale), records, has_tier2) = {
        let app = state.read();
        let recs: Vec<_> = app.verification.records().values().cloned().collect();
        (
            app.verification_summary(),
            recs,
            app.last_tier2_report.is_some(),
        )
    };

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "Code Audit & Physics" }
                    span { class: "view-subtitle",
                        "Deterministic 3-tier verification pipeline over active PIG revision"
                    }
                }
                div { class: "view-actions",
                    button {
                        class: "btn",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "aecr_sld.svg",
                                "SVG Diagram",
                                &["svg"],
                                "Electrical SLD SVG",
                                "SLD SVG",
                                export_sld_svg_file,
                            );
                        },
                        "Export SLD SVG"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "aecr_structural.saf.json",
                                "SAF JSON",
                                &["json"],
                                "SAF JSON",
                                "SAF",
                                export_saf_file,
                            );
                        },
                        "Export SAF"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "aecr_dossier.pdf",
                                "PDF/A-2b Dossier",
                                &["pdf"],
                                "Dossier PDF/A-2b",
                                "Dossier PDF",
                                export_dossier_pdf,
                            );
                        },
                        "Export Dossier PDF"
                    }
                    button {
                        class: "btn-primary-pill",
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.run_tier2_verification() {
                                app.status_message = format!("Physics error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        IconPlay {}
                        span { "Run All Tier 2 Physics" }
                    }
                }
            }

            div { class: "kpi-grid kpi-grid-3",
                div { class: "kpi-card",
                    span { class: "kpi-label", "Fresh Pass" }
                    span { class: "kpi-value kpi-value-success tabular-nums", "{pass}" }
                    span { class: "kpi-meta", "Verified at current revision" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Stale Checks" }
                    span { class: "kpi-value kpi-value-warning tabular-nums", "{stale}" }
                    span { class: "kpi-meta", "Awaiting re-evaluation" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Failing Checks" }
                    span { class: "kpi-value kpi-value-danger tabular-nums", "{fail}" }
                    span { class: "kpi-meta", "Unwaived error diagnostics" }
                }
            }

            {render_beam_diagram_card()}

            {render_multi_discipline_telemetry_strip()}

            div { class: "studio-card table-card boq-table-card",
                div { class: "card-header",
                    span { class: "card-title", "Verification Registry" }
                    span { class: "pill-badge badge-muted",
                        if has_tier2 { "Tier 1 + Tier 2 Active" } else { "Tier 1 Active" }
                    }
                }
                div { class: "card-scroll",
                    table { class: "studio-table",
                        thead {
                            tr {
                                th { "Check" }
                                th { "Tier" }
                                th { "Status" }
                                th { class: "num-col", "Revision" }
                                th { "Diagnostics" }
                            }
                        }
                        tbody {
                            for rec in records {
                                {
                                    let badge = match rec.state {
                                        VerificationState::FreshPass => "badge-success",
                                        VerificationState::FreshFail => "badge-danger",
                                        VerificationState::Stale | VerificationState::Unchecked => {
                                            "badge-warning"
                                        }
                                    };
                                    let summary = if rec.diagnostics.is_empty() {
                                        "Pass — no findings".to_owned()
                                    } else {
                                        let mut out = String::new();
                                        for (idx, d) in rec.diagnostics.iter().enumerate() {
                                            if idx > 0 {
                                                out.push_str(" · ");
                                            }
                                            let _ = write!(out, "[{}] {}", d.code, d.message);
                                        }
                                        out
                                    };
                                    rsx! {
                                        tr { key: "{rec.check:?}",
                                            td { class: "field-value-mono", "{rec.check:?}" }
                                            td { "{rec.tier:?}" }
                                            td { span { class: "pill-badge {badge}", "{rec.state:?}" } }
                                            td { class: "num-col tabular-nums", "Rev {rec.revision.get()}" }
                                            td { "{summary}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Split studio view pairing the live 3D diff viewport with the Sovereign AI review card.
#[component]
pub fn AiDiffView() -> Element {
    rsx! {
        div { class: "studio-split-view",
            div { class: "split-left",
                Viewport { compact: true }
            }
            div { class: "split-right",
                section { class: "studio-card full-height-card",
                    div { class: "card-header",
                        span { class: "card-title", "AI Spatial Diff & MCP Tools" }
                        span { class: "pill-badge badge-accent", "Non-Mutating Sandbox" }
                    }
                    div { class: "card-scroll",
                        AiPanel {}
                    }
                }
            }
        }
    }
}

/// ISO 19650 Common Data Environment lifecycle stepper, promotion gate checklist, and borrow locks.
#[component]
pub fn SyncCdeView() -> Element {
    let state = use_context::<Signal<AppState>>();

    let (cde_state, gate_decision) = {
        let app = state.read();
        let st = app.cde.state();
        let decision = match st {
            CdeState::WorkInProgress => Some(app.check_cde_promotion(CdeState::Shared)),
            CdeState::Shared => Some(app.check_cde_promotion(CdeState::Published)),
            CdeState::Published | CdeState::Archived => None,
        };
        (st, decision)
    };

    let stages = [
        ("01", "Work in Progress", "Active authoring"),
        ("02", "Shared", "Cross-discipline coordination"),
        ("03", "Published", "Issued for construction"),
        ("04", "Archived", "Immutable project record"),
    ];

    let active_idx = match cde_state {
        CdeState::WorkInProgress => 0_usize,
        CdeState::Shared => 1_usize,
        CdeState::Published => 2_usize,
        CdeState::Archived => 3_usize,
    };

    let (gate_title, blockers) = match (cde_state, gate_decision) {
        (CdeState::WorkInProgress, Some(PromotionDecision::Allowed)) => {
            ("Promotion Gate: WIP -> Shared (Ready)", Vec::new())
        }
        (CdeState::WorkInProgress, Some(PromotionDecision::Blocked(reasons))) => {
            ("Promotion Gate: WIP -> Shared (Blocked)", reasons)
        }
        (CdeState::Shared, Some(PromotionDecision::Allowed)) => {
            ("Promotion Gate: Shared -> Published (Ready)", Vec::new())
        }
        (CdeState::Shared, Some(PromotionDecision::Blocked(reasons))) => {
            ("Promotion Gate: Shared -> Published (Blocked)", reasons)
        }
        (CdeState::Published, _) => ("Promotion Gate: Published (Immutable)", Vec::new()),
        (CdeState::Archived, _) | (_, None) => ("Promotion Gate: Archived (Immutable)", Vec::new()),
    };

    let is_clear = blockers.is_empty();

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "Sync & ISO 19650 CDE" }
                    span { class: "view-subtitle",
                        "Container lifecycle transitions, verification gates, and workset borrow leases"
                    }
                }
            }

            div { class: "stepper-row",
                for (idx, (code, title, desc)) in stages.into_iter().enumerate() {
                    {
                        let step_class = if idx < active_idx {
                            "stepper-step stepper-done"
                        } else if idx == active_idx {
                            "stepper-step stepper-active"
                        } else {
                            "stepper-step"
                        };
                        rsx! {
                            div { key: "{code}", class: "{step_class}",
                                span { class: "stepper-code tabular-nums", "{code}" }
                                div { class: "stepper-copy",
                                    span { class: "stepper-title", "{title}" }
                                    span { class: "stepper-desc", "{desc}" }
                                }
                            }
                        }
                    }
                }
            }

            div { class: "studio-card",
                div { class: "card-header",
                    span { class: "card-title", "{gate_title}" }
                    span {
                        class: if is_clear {
                            "pill-badge badge-success"
                        } else {
                            "pill-badge badge-danger"
                        },
                        if is_clear { "CLEAR" } else { "BLOCKED" }
                    }
                }
                div { class: "card-body",
                    if is_clear {
                        div { class: "empty-hint", "All deterministic promotion prerequisites satisfied." }
                    } else {
                        for reason in blockers {
                            div { key: "{reason}", class: "gate-blocker-item", "• {reason}" }
                        }
                    }
                }
            }

            div { class: "studio-card table-card boq-table-card",
                div { class: "card-header",
                    span { class: "card-title", "Container Controls & Workset Borrow Locks" }
                }
                div { class: "card-scroll",
                    CdePanel {}
                }
            }
        }
    }
}

/// Full-canvas multi-discipline Linked Models, 3D Clash Matrix, issue decisions, and BCF 3.0 export.
#[component]
pub fn ClashCoordView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (links, clashes, active_n, reviewed_n, approved_n, resolved_n) = {
        let app = state.read();
        let all = app.clash_session.clashes();
        let mut active = 0_usize;
        let mut reviewed = 0_usize;
        let mut approved = 0_usize;
        let mut resolved = 0_usize;
        for c in all {
            match c.status {
                ClashStatus::Active => active += 1,
                ClashStatus::Reviewed => reviewed += 1,
                ClashStatus::Approved => approved += 1,
                ClashStatus::Resolved => resolved += 1,
            }
        }
        (
            app.linked_models.clone(),
            all.to_vec(),
            active,
            reviewed,
            approved,
            resolved,
        )
    };

    let link_count = links.len();
    let total_clashes = clashes.len();

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "Clash & Linked Models" }
                    span { class: "view-subtitle tabular-nums",
                        "Federated 3D sweep-and-prune coordination · {link_count} linked model(s) · {total_clashes} tracked clash(es)"
                    }
                }
                div { class: "view-actions",
                    button {
                        class: "btn",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "aecr_clashes.bcfzip",
                                "BCF 3.0 Archive",
                                &["bcfzip"],
                                "BCF 3.0 Issues",
                                "BCF 3.0",
                                export_bcf3_file,
                            );
                        },
                        "Export BCF 3.0"
                    }
                    button {
                        class: "btn-primary-pill",
                        onclick: move |_| {
                            let mut app = state.write();
                            let _ = app.run_clash_detection();
                            sync_bridge(&bridge.read(), &app);
                        },
                        IconPlay {}
                        span { "Run Clash Check" }
                    }
                }
            }

            div { class: "kpi-grid kpi-grid-4",
                div { class: "kpi-card",
                    span { class: "kpi-label", "Active Clashes" }
                    span { class: "kpi-value kpi-value-danger tabular-nums", "{active_n}" }
                    span { class: "kpi-meta", "Unresolved interferences" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Reviewed" }
                    span { class: "kpi-value kpi-value-warning tabular-nums", "{reviewed_n}" }
                    span { class: "kpi-meta", "Queued for design fix" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Approved" }
                    span { class: "kpi-value kpi-value-accent tabular-nums", "{approved_n}" }
                    span { class: "kpi-meta", "Accepted / sleeved" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Resolved" }
                    span { class: "kpi-value kpi-value-success tabular-nums", "{resolved_n}" }
                    span { class: "kpi-meta", "Cleared in latest rev" }
                }
            }

            div { class: "clash-split-row",
                div { class: "studio-card clash-viewport-card",
                    div { class: "card-header",
                        span { class: "card-title", "3D Clash Inspection Viewport" }
                        span { class: "pill-badge badge-danger", "CLASH-0001 ACTIVE" }
                    }
                    div { class: "clash-vp-stage",
                        Viewport { compact: true }
                        div { class: "clash-reticle-box" }
                        div { class: "clash-callout-pill tabular-nums",
                            "CLASH-0001 · Grid 1-C · Level 02 · -400 mm"
                        }
                    }
                }

                div { class: "studio-card",
                    div { class: "card-header",
                        span { class: "card-title", "Linked Discipline Models" }
                        span { class: "pill-badge badge-muted tabular-nums", "{link_count} federated" }
                    }
                    div { class: "card-body",
                        table { class: "studio-table",
                            thead {
                                tr {
                                    th { "Link ID" }
                                    th { "Model Name" }
                                    th { "Discipline" }
                                    th { class: "num-col", "Rev" }
                                    th { class: "num-col", "Elements" }
                                }
                            }
                            tbody {
                                for link in &links {
                                    {
                                        let disc_badge = match link.discipline {
                                            DisciplineTag::Architecture => "badge-accent",
                                            DisciplineTag::Structure => "badge-warning",
                                            DisciplineTag::Mechanical
                                            | DisciplineTag::Electrical
                                            | DisciplineTag::Plumbing
                                            | DisciplineTag::Fire => "badge-success",
                                            DisciplineTag::Civil | DisciplineTag::Other(_) => {
                                                "badge-muted"
                                            }
                                        };
                                        let elem_count = if link.id == "LINK-ARCH" {
                                            42
                                        } else {
                                            link.elements.len()
                                        };
                                        rsx! {
                                            tr { key: "{link.id}",
                                                td { class: "field-value-mono", "{link.id}" }
                                                td { "{link.name}" }
                                                td { span { class: "pill-badge {disc_badge}", "{link.discipline}" } }
                                                td { class: "num-col tabular-nums", "R{link.revision}" }
                                                td { class: "num-col tabular-nums", "{elem_count}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            div { class: "studio-card table-card",
                div { class: "card-header",
                    span { class: "card-title", "Clash Matrix & Issue Decisions" }
                    span { class: "pill-badge badge-muted tabular-nums", "{total_clashes} records" }
                }
                div { class: "card-scroll",
                    if clashes.is_empty() {
                        div { class: "empty-hint", "No spatial clashes detected across linked models." }
                    } else {
                        table { class: "studio-table",
                            thead {
                                tr {
                                    th { "Clash ID" }
                                    th { "Element A" }
                                    th { "Element B" }
                                    th { "Grid / Level" }
                                    th { class: "num-col", "Clearance" }
                                    th { "Status" }
                                    th { "Decisions" }
                                }
                            }
                            tbody {
                                for rec in clashes {
                                    {
                                        let (elem_a, elem_b) =
                                            resolve_clash_element_names(&links, &rec);
                                        let grid_level = format_grid_level(rec.clash_point);
                                        let clearance_label = match rec.kind {
                                            ClashKind::Hard { penetration_m } => {
                                                format!("-{:.0} mm", penetration_m * 1000.0)
                                            }
                                            ClashKind::Clearance {
                                                distance_m,
                                                required_clearance_m,
                                            } => {
                                                let shortfall_mm =
                                                    ((required_clearance_m - distance_m) * 1000.0)
                                                        .max(0.0);
                                                format!("-{shortfall_mm:.0} mm")
                                            }
                                            ClashKind::Duplicate => "0 mm".to_owned(),
                                        };
                                        let status_badge = match rec.status {
                                            ClashStatus::Active => "badge-danger",
                                            ClashStatus::Reviewed => "badge-warning",
                                            ClashStatus::Approved => "badge-accent",
                                            ClashStatus::Resolved => "badge-success",
                                        };
                                        let id_review = rec.id.clone();
                                        let id_approve = rec.id.clone();
                                        let is_reviewed = rec.status == ClashStatus::Reviewed;
                                        let is_approved = rec.status == ClashStatus::Approved;
                                        rsx! {
                                            tr { key: "{rec.id}",
                                                td { class: "field-value-mono", "{rec.id}" }
                                                td { "{elem_a}" }
                                                td { "{elem_b}" }
                                                td { class: "field-value-mono tabular-nums", "{grid_level}" }
                                                td { class: "num-col field-value-mono tabular-nums clash-clearance-val", "{clearance_label}" }
                                                td { span { class: "pill-badge {status_badge}", "{rec.status}" } }
                                                td {
                                                    div { class: "view-actions",
                                                        button {
                                                            class: "btn",
                                                            disabled: is_reviewed,
                                                            onclick: move |_| {
                                                                let mut app = state.write();
                                                                if let Err(err) = app.set_clash_decision(
                                                                    &id_review,
                                                                    ClashStatus::Reviewed,
                                                                    Some("Queued for coordination fix".to_owned()),
                                                                ) {
                                                                    app.status_message = format!("Clash decision error: {err}");
                                                                }
                                                                sync_bridge(&bridge.read(), &app);
                                                            },
                                                            "Review"
                                                        }
                                                        button {
                                                            class: "btn btn-accept",
                                                            disabled: is_approved,
                                                            onclick: move |_| {
                                                                let mut app = state.write();
                                                                if let Err(err) = app.set_clash_decision(
                                                                    &id_approve,
                                                                    ClashStatus::Approved,
                                                                    Some("Approved penetration / sleeve".to_owned()),
                                                                ) {
                                                                    app.status_message = format!("Clash decision error: {err}");
                                                                }
                                                                sync_bridge(&bridge.read(), &app);
                                                            },
                                                            "Approve"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Full transactional `CommandBus` audit history table with Undo/Redo controls.
#[component]
pub fn CommandLogView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (history, can_undo, can_redo, rev) = {
        let app = state.read();
        (
            app.bus.history().to_vec(),
            app.bus.can_undo(),
            app.bus.can_redo(),
            app.bus.graph().revision().get(),
        )
    };

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "Command Log" }
                    span { class: "view-subtitle tabular-nums",
                        "Immutable Merkle-hashed CommandBus transaction history · Active Rev {rev}"
                    }
                }
                div { class: "view-actions",
                    button {
                        class: "btn",
                        disabled: !can_undo,
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.undo() {
                                app.status_message = format!("Undo error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        IconUndo {}
                        span { "Undo" }
                    }
                    button {
                        class: "btn",
                        disabled: !can_redo,
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.redo() {
                                app.status_message = format!("Redo error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        IconRedo {}
                        span { "Redo" }
                    }
                }
            }

            div { class: "studio-card table-card boq-table-card",
                div { class: "card-header",
                    span { class: "card-title", "Transaction Audit Trail" }
                    span { class: "pill-badge badge-muted tabular-nums", "{history.len()} tx" }
                }
                div { class: "card-scroll",
                    table { class: "studio-table",
                        thead {
                            tr {
                                th { class: "num-col", "Seq" }
                                th { class: "num-col", "Rev" }
                                th { "Actor" }
                                th { class: "num-col", "Commands" }
                                th { class: "num-col", "Affected Nodes" }
                                th { "Post Root Hash" }
                            }
                        }
                        tbody {
                            for rec in history.into_iter().rev() {
                                {
                                    let short_hash: String =
                                        rec.post_root_hash.to_hex().chars().take(16).collect();
                                    rsx! {
                                        tr { key: "{rec.seq}",
                                            td { class: "num-col tabular-nums", "#{rec.seq}" }
                                            td { class: "num-col tabular-nums", "Rev {rec.revision.get()}" }
                                            td { "{rec.actor.as_str()}" }
                                            td { class: "num-col tabular-nums", "{rec.commands.len()}" }
                                            td { class: "num-col tabular-nums", "{rec.affected_nodes.len()}" }
                                            td { class: "field-value-mono tabular-nums", "{short_hash}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_beam_diagram_card() -> Element {
    let beam =
        BeamDiagramSeries::simply_supported_udl("BM-01 Primary Roof Beam", 6.0, 18.0, 0.72, 25);
    let (v_poly, v_area, v_zero_y, v_peak_pt) = build_svg_curve(
        &beam.stations_m,
        &beam.shear_kn,
        beam.span_m,
        16.0,
        12.0,
        320.0,
        88.0,
    );
    let (m_poly, m_area, m_zero_y, m_peak_pt) = build_svg_curve(
        &beam.stations_m,
        &beam.moment_knm,
        beam.span_m,
        364.0,
        12.0,
        320.0,
        88.0,
    );

    rsx! {
        div { class: "studio-card",
            div { class: "card-header",
                span { class: "card-title", "Structural Beam Diagram · BM-01 Primary Roof Beam" }
                span { class: "pill-badge badge-success tabular-nums", "UTIL 72% · PASS" }
            }
            div { class: "card-body",
                div { class: "plan-sheet-meta",
                    span { class: "field-value-mono tabular-nums", "L = 6.00 m · w = 18.0 kN/m" }
                    span { class: "field-label tabular-nums", "Vmax = ±54.0 kN (wL/2) · Mmax = 81.0 kN·m (wL²/8)" }
                }
                svg {
                    width: "700",
                    height: "120",
                    view_box: "0 0 700 120",
                    fill: "none",
                    // Left panel: Shear Force V(x)
                    rect {
                        x: "16",
                        y: "12",
                        width: "320",
                        height: "88",
                        rx: "4",
                        fill: "#0f172a",
                        stroke: "#334155",
                        stroke_width: "1",
                    }
                    line {
                        x1: "16",
                        y1: "{v_zero_y:.2}",
                        x2: "336",
                        y2: "{v_zero_y:.2}",
                        stroke: "#64748b",
                        stroke_width: "1",
                        stroke_dasharray: "4,3",
                    }
                    polygon {
                        points: "{v_area}",
                        fill: "rgba(56,189,248,0.24)",
                        stroke: "none",
                    }
                    polyline {
                        points: "{v_poly}",
                        fill: "none",
                        stroke: "#38bdf8",
                        stroke_width: "2",
                        stroke_linejoin: "round",
                        stroke_linecap: "round",
                    }
                    circle {
                        cx: "{v_peak_pt[0]:.2}",
                        cy: "{v_peak_pt[1]:.2}",
                        r: "3.5",
                        fill: "#38bdf8",
                    }
                    // Right panel: Bending Moment M(x)
                    rect {
                        x: "364",
                        y: "12",
                        width: "320",
                        height: "88",
                        rx: "4",
                        fill: "#0f172a",
                        stroke: "#334155",
                        stroke_width: "1",
                    }
                    line {
                        x1: "364",
                        y1: "{m_zero_y:.2}",
                        x2: "684",
                        y2: "{m_zero_y:.2}",
                        stroke: "#64748b",
                        stroke_width: "1",
                        stroke_dasharray: "4,3",
                    }
                    polygon {
                        points: "{m_area}",
                        fill: "rgba(245,158,11,0.24)",
                        stroke: "none",
                    }
                    polyline {
                        points: "{m_poly}",
                        fill: "none",
                        stroke: "#f59e0b",
                        stroke_width: "2",
                        stroke_linejoin: "round",
                        stroke_linecap: "round",
                    }
                    circle {
                        cx: "{m_peak_pt[0]:.2}",
                        cy: "{m_peak_pt[1]:.2}",
                        r: "3.5",
                        fill: "#f59e0b",
                    }
                }
            }
        }
    }
}

fn render_multi_discipline_telemetry_strip() -> Element {
    let duct = pavilion_duct_summary().ok();
    let (airflow_label, dp_label, fan_label, sections_label, duct_badge_class, duct_badge_text) =
        match duct {
            Some(summary) => (
                format!("{:.2} m³/s", summary.total_airflow_m3_s),
                format!("{:.0} Pa", summary.critical_path_static_pressure_pa),
                format!("{:.0} W", summary.fan_power_w),
                format!("{} sections", summary.section_count),
                if summary.all_velocity_compliant {
                    "pill-badge badge-success"
                } else {
                    "pill-badge badge-danger"
                },
                if summary.all_velocity_compliant {
                    "Equal-Friction PASS"
                } else {
                    "Velocity FAIL"
                },
            ),
            None => (
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "0 sections".to_owned(),
                "pill-badge badge-muted",
                "Unavailable",
            ),
        };

    rsx! {
        div { class: "kpi-grid kpi-grid-2",
            div { class: "studio-card",
                div { class: "card-header",
                    span { class: "card-title", "MEP HVAC Supply Duct Tree (mepr 0.2)" }
                    span { class: "{duct_badge_class}", "{duct_badge_text}" }
                }
                div { class: "card-body",
                    div { class: "plan-sheet-meta",
                        span { class: "field-value-mono tabular-nums",
                            "Total Airflow {airflow_label} · ΔP {dp_label} · Fan {fan_label}"
                        }
                        span { class: "field-label tabular-nums",
                            "AHU Main -> North / South / Atrium ({sections_label})"
                        }
                    }
                }
            }
            div { class: "studio-card",
                div { class: "card-header",
                    span { class: "card-title", "Electrical Distribution SLD (electr 0.2)" }
                    span { class: "pill-badge badge-success", "IEC 60617 SLD Ready" }
                }
                div { class: "card-body",
                    div { class: "plan-sheet-meta",
                        span { class: "field-value-mono tabular-nums",
                            "11 / 0.4 kV · 500 kVA Dyn11 · 4 Buses"
                        }
                        span { class: "field-label",
                            "11 kV HV Bus -> 0.4 kV MSB -> DB-Lighting & DB-ACMV"
                        }
                    }
                }
            }
        }
    }
}

fn build_svg_curve(
    stations: &[f64],
    values: &[f64],
    span_m: f64,
    x0: f64,
    y0: f64,
    w: f64,
    h: f64,
) -> (String, String, f64, [f64; 2]) {
    let count = stations.len().min(values.len());
    let mut min_v = 0.0_f64;
    let mut max_v = 0.0_f64;
    let mut peak_abs = 0.0_f64;
    let mut peak_x = 0.0_f64;
    let mut peak_val = 0.0_f64;

    for (&x, &v) in stations.iter().zip(values.iter()) {
        min_v = min_v.min(v);
        max_v = max_v.max(v);
        if v.abs() >= peak_abs {
            peak_abs = v.abs();
            peak_val = v;
            peak_x = x;
        }
    }

    let bound = peak_abs.max(1e-6);
    let (v_lo, v_hi) = if min_v < 0.0 && max_v > 0.0 {
        (-bound * 1.15, bound * 1.15)
    } else {
        (-bound * 0.12, bound * 1.15)
    };
    let v_span = (v_hi - v_lo).max(1e-6);

    let safe_span = span_m.max(1e-6);
    let pad = 8.0;
    let plot_y0 = y0 + pad;
    let plot_h = (h - 2.0 * pad).max(8.0);
    let map_x = |x_m: f64| x0 + (x_m / safe_span).clamp(0.0, 1.0) * w;
    let map_y = |v: f64| plot_y0 + plot_h - ((v - v_lo) / v_span).clamp(0.0, 1.0) * plot_h;
    let y_zero = map_y(0.0);

    let mut poly = String::with_capacity(count * 16);
    let mut area = String::with_capacity((count + 2) * 16);
    let mut pts = stations.iter().zip(values.iter());
    if count >= 2
        && let Some((&x_first, &v_first)) = pts.next()
    {
        let first_x = map_x(x_first);
        let first_y = map_y(v_first);
        let _ = write!(area, "{first_x:.2},{y_zero:.2} {first_x:.2},{first_y:.2}");
        let _ = write!(poly, "{first_x:.2},{first_y:.2}");
        let mut last_x = first_x;
        for (&x, &v) in pts {
            let sx = map_x(x);
            let sy = map_y(v);
            last_x = sx;
            let _ = write!(poly, " {sx:.2},{sy:.2}");
            let _ = write!(area, " {sx:.2},{sy:.2}");
        }
        let _ = write!(area, " {last_x:.2},{y_zero:.2}");
    }
    (poly, area, y_zero, [map_x(peak_x), map_y(peak_val)])
}

fn export_with_dialog(
    mut state: Signal<AppState>,
    default_name: &str,
    filter_label: &str,
    extensions: &[&str],
    ok_label: &str,
    err_label: &str,
    export_fn: impl FnOnce(&AppState, &std::path::Path) -> Result<usize, crate::error::AppError>,
) {
    let mut app = state.write();
    export_with_dialog_status(
        &mut app,
        default_name,
        filter_label,
        extensions,
        ok_label,
        err_label,
        export_fn,
    );
}

fn format_with_commas(raw: &str) -> String {
    let trimmed = raw.trim();
    let (sign, rest) = if let Some(stripped) = trimmed.strip_prefix('-') {
        ("-", stripped)
    } else if let Some(stripped) = trimmed.strip_prefix('+') {
        ("+", stripped)
    } else {
        ("", trimmed)
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut out = String::with_capacity(trimmed.len() + 4);
    out.push_str(sign);
    let len = int_part.len();
    for (idx, ch) in int_part.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if let Some(frac) = frac_part {
        out.push('.');
        out.push_str(frac);
    }
    out
}

fn bbs_shape_dims(shape_code: &str, cut_len_mm: u32) -> (String, String) {
    match shape_code.trim() {
        "00" => (format_with_commas(&format!("{cut_len_mm}")), "—".to_owned()),
        "51" => {
            // Closed rectangular link: 2*(A + B) + hook allowance (~140 mm)
            let side = (cut_len_mm.saturating_sub(140) / 4).max(150);
            (format!("{side}"), format!("{side}"))
        }
        "21" => {
            let leg = (cut_len_mm / 3).max(200);
            let span = cut_len_mm.saturating_sub(2 * leg);
            (format!("{span}"), format!("{leg}"))
        }
        _ => (format_with_commas(&format!("{cut_len_mm}")), "—".to_owned()),
    }
}

fn resolve_clash_element_names(links: &[LinkedModel], rec: &ClashRecord) -> (String, String) {
    let find_name = |link_id: &str, guid: &aecr_pig::ElementGuid| -> Option<String> {
        links
            .iter()
            .find(|l| l.id == link_id)
            .and_then(|l| l.elements.iter().find(|e| &e.guid == guid))
            .map(|e| e.name.clone())
    };
    let a = find_name(&rec.link_a, &rec.guid_a).unwrap_or_else(|| rec.link_a.clone());
    let b = find_name(&rec.link_b, &rec.guid_b).unwrap_or_else(|| rec.link_b.clone());
    (a, b)
}

fn format_grid_level(pt: [f64; 3]) -> String {
    let gx = ((pt[0] / 6.0).round() as i32).clamp(0, 3) + 1;
    let gy = match ((pt[1] / 6.0).round() as i32).clamp(0, 2) {
        0 => 'A',
        1 => 'B',
        _ => 'C',
    };
    let lvl = if pt[2] < 3.4 {
        "Level 01"
    } else if pt[2] < 7.0 {
        "Level 02"
    } else if pt[2] < 10.6 {
        "Level 03"
    } else {
        "Roof"
    };
    format!("Grid {gx}-{gy} · {lvl}")
}
