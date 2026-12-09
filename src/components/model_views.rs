//! Dedicated full-canvas AECR Studio views for 2D Plan Sheet, 5D Cost BOQ, Code Audit,
//! AI Spatial Diff split review, ISO 19650 Sync & CDE, and transactional Command Log.

use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aecr::coordination::{ClashKind, ClashRecord, ClashStatus, DisciplineTag, LinkedModel};
use aecr::script::{ScriptNodeKind, ScriptValue};
use aecr_ai::DiffReviewStatus;
use aecr_arch::{SlabSpec, WallSpec};
use aecr_cost::{BarBendingSchedule, BoqLineItem, CurrencyCode, format_minor_units};
use aecr_draw::dossier::BeamDiagramSeries;
use aecr_draw::{DrawingLayer, OpeningScheduleCategory, SheetPrimitive, TextAlign};
use aecr_pig::{
    NodeId, NodeKind, NodePayload, PigGraph, PigNode, SketchConstraint, SketchFormOp,
    VerificationState,
};
use aecr_sync::{CdeState, ConflictKind};
use aecr_view::OrbitCamera;
use dioxus_native::prelude::*;
use serde::Deserialize as _;

use crate::cde::PromotionDecision;
use crate::components::assistant::AssistantDrawer;
use crate::components::cde_panel::CdePanel;
use crate::components::icons::{IconPlay, IconRedo, IconUndo};
use crate::components::viewport::Viewport;
use crate::dxf_underlay::DxfUnderlay;
use crate::io::{
    CivilSheetExportFormat, SheetExportFormat, compile_pavilion_bbs,
    compile_project_framing_cut_list, compile_project_opening_schedule, export_bbs_csv,
    export_bcf3_file, export_boq_csv, export_boq_xlsx, export_civil_sheet_file,
    export_cobie_24_xlsx, export_dossier_pdf, export_framing_cut_list_csv, export_pdf_binder,
    export_saf_file, export_sheet_file, export_sld_svg_file, export_with_dialog_status,
    pavilion_duct_summary, pick_open_ids_path,
};
use crate::state::{
    AppState, CivilSheetMode, CodeAuditMode, ConflictResolution, OrthoViewMode, PlanScopeBoxPreset,
    ScheduleField, ScheduleRowSpec, ScheduleViewMode, StudioView, ThemeMode, TimeLinerChartTab,
    resolve_active_plan_level,
};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};
use crate::virtual_table::{
    ColumnarFilterCache, ColumnarTextIndex, VirtualTableWindow, compute_virtual_slice,
};

const BOQ_ROW_HEIGHT_PX: f64 = 32.0;
const BOQ_VIEWPORT_HEIGHT_PX: f64 = 384.0;
const BOQ_OVERSCAN_ROWS: usize = 6;
const SCHEDULE_ROW_HEIGHT_PX: f64 = 34.0;
const SCHEDULE_VIEWPORT_HEIGHT_PX: f64 = 544.0;

struct BoqDataset {
    revision: u64,
    total_label: String,
    line_count: usize,
    region_code: String,
    currency_code: String,
    lines: Vec<BoqLineItem>,
    currency: Option<CurrencyCode>,
    bbs: Option<BarBendingSchedule>,
    index: ColumnarTextIndex,
}

impl PartialEq for BoqDataset {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
    }
}

/// Full-canvas 2D architectural plan sheet view rendered live via `aecr-draw` as native RSX SVG.
#[component]
pub fn PlanSheet2DView() -> Element {
    let mut state = use_context::<Signal<AppState>>();

    let (evaluated_sheet, rev, node_count, active_scope_box, clip_annotations) = {
        let app = state.read();
        (
            app.evaluate_plan_sheet().ok(),
            app.bus.graph().revision().get(),
            app.bus.graph().nodes().len(),
            app.plan_scope_box,
            app.plan_clip_annotations,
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
                    div { style: "margin-left: auto; display: inline-flex; align-items: center; gap: 6px;",
                        div { class: "segmented-group",
                            for preset in PlanScopeBoxPreset::ALL {
                                {
                                    let btn_cls = if preset == active_scope_box {
                                        "seg-btn seg-btn-active"
                                    } else {
                                        "seg-btn"
                                    };
                                    rsx! {
                                        button {
                                            key: "sb-{preset.label()}",
                                            class: "{btn_cls}",
                                            r#type: "button",
                                            onclick: move |_| {
                                                state.write().set_plan_scope_box(preset);
                                            },
                                            "{preset.label()}"
                                        }
                                    }
                                }
                            }
                        }
                        {
                            let clip_cls = if clip_annotations {
                                "pill-badge badge-accent"
                            } else {
                                "pill-badge badge-muted"
                            };
                            rsx! {
                                button {
                                    class: "{clip_cls}",
                                    r#type: "button",
                                    onclick: move |_| {
                                        let next = !state.read().plan_clip_annotations;
                                        state.write().set_plan_clip_annotations(next);
                                    },
                                    "Clip Anno"
                                }
                            }
                        }
                    }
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
                                        if active_scope_box == PlanScopeBoxPreset::None {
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
                                        // Revision cloud delta callout (REV 01 · C-204) & linked Title Block Revision Table
                                        g {
                                            line {
                                                x1: "296.0",
                                                y1: "178.0",
                                                x2: "305.0",
                                                y2: "178.0",
                                                stroke: "#dc2626",
                                                stroke_width: "0.6",
                                            }
                                            polygon {
                                                points: "310.0 172.8 305.5 180.6 314.5 180.6",
                                                fill: "#fef2f2",
                                                stroke: "#dc2626",
                                                stroke_width: "0.7",
                                                stroke_linejoin: "round",
                                            }
                                            // Linked Revision Schedule table seated directly atop the ISO title block
                                            rect {
                                                x: "292.0",
                                                y: "211.0",
                                                width: "118.0",
                                                height: "16.0",
                                                fill: "#ffffff",
                                                stroke: "#1e293b",
                                                stroke_width: "0.55",
                                            }
                                            rect {
                                                x: "292.0",
                                                y: "211.0",
                                                width: "118.0",
                                                height: "6.5",
                                                fill: "#f8fafc",
                                                stroke: "#1e293b",
                                                stroke_width: "0.45",
                                            }
                                            rect {
                                                x: "292.0",
                                                y: "217.5",
                                                width: "118.0",
                                                height: "9.5",
                                                fill: "rgba(220,38,38,0.06)",
                                                stroke: "#dc2626",
                                                stroke_width: "0.45",
                                            }
                                            line {
                                                x1: "312.0",
                                                y1: "211.0",
                                                x2: "312.0",
                                                y2: "227.0",
                                                stroke: "#1e293b",
                                                stroke_width: "0.4",
                                            }
                                            line {
                                                x1: "338.0",
                                                y1: "211.0",
                                                x2: "338.0",
                                                y2: "227.0",
                                                stroke: "#1e293b",
                                                stroke_width: "0.4",
                                            }
                                            polygon {
                                                points: "297.2 219.8 294.7 224.2 299.7 224.2",
                                                fill: "#fef2f2",
                                                stroke: "#dc2626",
                                                stroke_width: "0.5",
                                                stroke_linejoin: "round",
                                            }
                                        }
                                        }
                                    }
                                    for (idx, prim) in text_prims.into_iter().enumerate() {
                                        {render_sheet_text_overlay(idx, prim, w, h)}
                                    }
                                    if active_scope_box == PlanScopeBoxPreset::None {
                                    // Crisp Section A-A target labels, North Arrow label & structural member tags
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 16.190%; top: 49.158%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 8.5px; font-weight: 500; color: #0f172a; transform: translate(-50%, -50%);",
                                        "A"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 75.714%; top: 49.158%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 8.5px; font-weight: 500; color: #0f172a; transform: translate(-50%, -50%);",
                                        "A"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 75.714%; top: 51.55%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 6.8px; font-weight: 500; color: #0f172a; transform: translate(-50%, -50%);",
                                        "A–A"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 89.05%; top: 18.2%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 9.5px; font-weight: 500; color: #0f172a; transform: translate(-50%, -50%);",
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
                                    // Revision cloud callout & linked Title Block Revision Table labels
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 73.81%; top: 60.05%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 7.2px; font-weight: 500; color: #dc2626; transform: translate(-50%, -50%);",
                                        "1"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 75.4%; top: 59.95%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 7.2px; font-weight: 500; color: #dc2626; transform: translate(0, -50%);",
                                        "REV 01 · C-204 BEAM-COLUMN JOINT"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 70.1%; top: 72.15%; font-family: \"Geist\", sans-serif; font-size: 6.8px; font-weight: 500; color: #334155; transform: translate(0, -50%);",
                                        "REV"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 74.8%; top: 72.15%; font-family: \"Geist\", sans-serif; font-size: 6.8px; font-weight: 500; color: #334155; transform: translate(0, -50%);",
                                        "DATE"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 81.1%; top: 72.15%; font-family: \"Geist\", sans-serif; font-size: 6.8px; font-weight: 500; color: #334155; transform: translate(0, -50%);",
                                        "REVISION DESCRIPTION"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 71.75%; top: 74.85%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 7.0px; font-weight: 500; color: #dc2626; transform: translate(0, -50%);",
                                        "01"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 74.8%; top: 74.85%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 6.8px; font-weight: 500; color: #0f172a; transform: translate(0, -50%);",
                                        "2026-12-06"
                                    }
                                    span {
                                        class: "sheet-text-label",
                                        style: "left: 81.1%; top: 74.85%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: 6.8px; font-weight: 500; color: #dc2626; transform: translate(0, -50%);",
                                        "C-204 BEAM-COLUMN JOINT"
                                    }
                                    }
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

/// Full-canvas Civil engineering production sheet view (`C-101` Plan & Profile, `C-201` Sanitary
/// Sewerage L-Section, `C-202` Manhole & Gravity Sewer Schedule) rendered live via `aecr-draw`.
#[component]
pub fn CivilSheetView() -> Element {
    let mut state = use_context::<Signal<AppState>>();

    let (
        evaluated_sheet,
        rev,
        corridor_len_m,
        station_count,
        cut_m3,
        fill_m3,
        active_mode,
        sewer_preset,
    ) = {
        let app = state.read();
        let summary = crate::civil_detail::meridian_civil_site()
            .ok()
            .map(crate::civil_detail::CivilSiteReport::summary);
        (
            app.evaluate_active_civil_sheet().ok(),
            app.bus.graph().revision().get(),
            summary.as_ref().map_or(50.0, |s| s.corridor_length_m),
            summary.as_ref().map_or(0, |s| s.corridor_stations),
            summary.as_ref().map_or(0.0, |s| s.corridor_cut_m3),
            summary.as_ref().map_or(0.0, |s| s.corridor_fill_m3),
            app.civil_sheet_mode,
            app.sewer_code_preset,
        )
    };

    let (view_title, view_subtitle, meta_title, meta_spec) = match active_mode {
        CivilSheetMode::PlanProfile => (
            "Civil Plan & Profile Sheet",
            format!(
                "Sheet C-101 · Access Road CL-01 · {corridor_len_m:.1} m · {station_count} stations · Cut {cut_m3:.1} m³ / Fill {fill_m3:.1} m³ · Rev R{rev}"
            ),
            "ACCESS ROAD PLAN & PROFILE",
            "ISO A3 Landscape · H 1:200 · V 10x · EG/PG Profile + 4-Row Data Band",
        ),
        CivilSheetMode::SewerLongSection => (
            "Sanitary Sewerage L-Section",
            format!(
                "Sheet C-201 · Trunk Line SAN-1 (SAN-MH1 → SAN-SPS) · {} · Rev R{rev}",
                sewer_preset.label()
            ),
            "SANITARY SEWERAGE L-SECTION",
            "ISO A3 Landscape · H 1:200 · V 10x · Ground/Invert/HGL Profile + Data Band",
        ),
        CivilSheetMode::SewerSchedule => (
            "Manhole & Gravity Sewer Schedule",
            format!(
                "Sheet C-202 · Meridian Office Sanitary Network (4 MHs · 3 Pipes · 180 PE) · {} · Rev R{rev}",
                sewer_preset.label()
            ),
            "MANHOLE & GRAVITY SEWER SCHEDULE",
            "ISO A3 Landscape · Coordinates, Inverts, Manning Hydraulics & Cover Compliance",
        ),
    };

    let run_export = move |format: CivilSheetExportFormat,
                           ext: &'static str,
                           filter_label: &'static str,
                           label: &'static str| {
        let stem = state.read().civil_sheet_mode.export_stem();
        let default_name = format!("{stem}.{ext}");
        export_with_dialog(
            state,
            &default_name,
            filter_label,
            &[ext],
            label,
            label,
            |app, path| export_civil_sheet_file(app, path, format),
        );
    };

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "{view_title}" }
                    span { class: "view-subtitle tabular-nums", "{view_subtitle}" }
                }
                div { class: "view-actions",
                    button {
                        class: "btn btn-active",
                        onclick: move |_| {
                            run_export(CivilSheetExportFormat::Pdf, "pdf", "PDF Document", "PDF")
                        },
                        "Export PDF"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            run_export(
                                CivilSheetExportFormat::DxfR2018,
                                "dxf",
                                "AutoCAD DXF R2018",
                                "DXF R2018",
                            )
                        },
                        "Export DXF R2018"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            run_export(CivilSheetExportFormat::Svg, "svg", "SVG Drawing", "SVG")
                        },
                        "Export SVG"
                    }
                }
            }

            div { class: "studio-card plan-sheet-frame",
                div { class: "plan-sheet-meta",
                    span { class: "pill-badge badge-accent", "{active_mode.sheet_code()}" }
                    span { class: "field-value-mono", "{meta_title}" }
                    span { class: "field-label", "{meta_spec}" }
                    div {
                        class: "segmented-group",
                        style: "margin-left: auto;",
                        for mode in CivilSheetMode::ALL {
                            {
                                let btn_cls = if mode == active_mode {
                                    "seg-btn seg-btn-active"
                                } else {
                                    "seg-btn"
                                };
                                rsx! {
                                    button {
                                        key: "civil-mode-{mode.sheet_code()}",
                                        class: "{btn_cls}",
                                        r#type: "button",
                                        onclick: move |_| {
                                            state.write().set_civil_sheet_mode(mode);
                                        },
                                        "{mode.label()}"
                                    }
                                }
                            }
                        }
                    }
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
                                    }
                                    for (idx, prim) in text_prims.into_iter().enumerate() {
                                        {render_civil_sheet_text_overlay(idx, prim, w, h)}
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "empty-hint", "No civil plan-and-profile geometry available." }
                    }
                }
            }
        }
    }
}

const PLAN_SVG_W: f64 = 430.0;
const PLAN_SVG_H: f64 = 700.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlanElementKind {
    Slab,
    Beam,
    Wall,
    Column,
    Family,
}

#[derive(Debug, Clone)]
enum PlanRawShape {
    Polygon(Vec<[f64; 2]>),
    Circle { center: [f64; 2], radius: f64 },
}

#[derive(Debug, Clone)]
struct PlanRawElement {
    node_id: NodeId,
    name: String,
    kind: PlanElementKind,
    shape: PlanRawShape,
    selected: bool,
}

#[derive(Debug, Clone)]
struct PlanGridSvg {
    node_id: NodeId,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    bubble_x: f64,
    bubble_y: f64,
    label_left_pct: f64,
    label_top_pct: f64,
    label: String,
    selected: bool,
}

#[derive(Debug, Clone)]
struct PlanPolySvg {
    node_id: NodeId,
    points: String,
    selected: bool,
}

#[derive(Debug, Clone)]
enum PlanColumnGeometry {
    Rect { x: f64, y: f64, w: f64, h: f64 },
    Circle { cx: f64, cy: f64, r: f64 },
    Polygon(String),
}

#[derive(Debug, Clone)]
struct PlanColumnSvg {
    node_id: NodeId,
    geom: PlanColumnGeometry,
    selected: bool,
}

#[derive(Debug, Clone)]
struct PlanDimTickSvg {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

#[derive(Debug, Clone)]
struct PlanDimLabel {
    left_pct: f64,
    top_pct: f64,
    text: String,
}

#[derive(Debug, Clone)]
struct PlanDimChainSvg {
    key: &'static str,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    ticks: Vec<PlanDimTickSvg>,
    labels: Vec<PlanDimLabel>,
}

#[derive(Debug, Clone)]
struct PlanCalloutSvg {
    node_id: NodeId,
    left_pct: f64,
    top_pct: f64,
    label: String,
}

#[derive(Debug, Clone)]
struct PlanUnderlaySegmentSvg {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

#[derive(Debug, Clone)]
struct PlanViewportScene {
    level_name: String,
    underlay_segments: Vec<PlanUnderlaySegmentSvg>,
    underlay_opacity: f32,
    grids: Vec<PlanGridSvg>,
    slabs: Vec<PlanPolySvg>,
    beams: Vec<PlanPolySvg>,
    walls: Vec<PlanPolySvg>,
    families: Vec<PlanPolySvg>,
    columns: Vec<PlanColumnSvg>,
    dims: Vec<PlanDimChainSvg>,
    callouts: Vec<PlanCalloutSvg>,
    is_empty: bool,
}

fn short_plan_callout(name: &str) -> String {
    let trimmed = name
        .strip_prefix("Column ")
        .or_else(|| name.strip_prefix("Beam "))
        .unwrap_or(name)
        .trim();
    if trimmed.chars().count() <= 18 {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(17).collect();
        out.push('…');
        out
    }
}

fn format_mm_label(span_m: f64) -> String {
    let mm = (span_m * 1000.0).round() as i64;
    format_with_commas(&format!("{mm}"))
}

fn extract_node_z_span(node: &PigNode) -> Option<[f64; 2]> {
    match &node.payload {
        NodePayload::BoxSolid { origin, size } => {
            (origin[2].is_finite() && size[2].is_finite() && size[2] > 0.0)
                .then_some([origin[2], origin[2] + size[2]])
        }
        NodePayload::CylinderSolid {
            origin,
            axis,
            height,
            ..
        } => {
            if !origin[2].is_finite() || !axis[2].is_finite() || !height.is_finite() {
                return None;
            }
            let z_end = origin[2] + axis[2] * *height;
            Some([origin[2].min(z_end), origin[2].max(z_end)])
        }
        NodePayload::CustomJson(val) => {
            if let Ok(wall) = WallSpec::deserialize(val) {
                return Some([wall.base_elevation_m, wall.base_elevation_m + wall.height_m]);
            }
            if let Ok(slab) = SlabSpec::deserialize(val) {
                return Some([slab.elevation_m - slab.thickness_m, slab.elevation_m]);
            }
            let oz = val
                .get("origin")
                .and_then(serde_json::Value::as_array)
                .and_then(|arr| arr.get(2))
                .and_then(serde_json::Value::as_f64)?;
            let dz = val
                .get("dimensions_m")
                .and_then(serde_json::Value::as_array)
                .and_then(|arr| arr.get(2))
                .and_then(serde_json::Value::as_f64)?;
            (oz.is_finite() && dz.is_finite() && dz > 0.0).then_some([oz, oz + dz])
        }
        _ => None,
    }
}

fn node_belongs_on_plan_level(
    node: &PigNode,
    all_level_ids: &BTreeSet<NodeId>,
    target_level_id: Option<NodeId>,
    level_elev: f64,
    z_span: [f64; 2],
) -> bool {
    let cut_z = level_elev + 1.2;
    let explicit_lvl = node
        .inputs
        .iter()
        .copied()
        .find(|id| all_level_ids.contains(id))
        .or_else(|| {
            if let NodePayload::CustomJson(val) = &node.payload {
                val.get("level_id")
                    .and_then(serde_json::Value::as_u64)
                    .map(NodeId)
                    .filter(|id| all_level_ids.contains(id))
            } else {
                None
            }
        });

    if let Some(lvl_id) = explicit_lvl {
        if Some(lvl_id) == target_level_id {
            return true;
        }
        // Multi-storey vertical members (e.g. core shear walls) anchored on lower levels
        // still appear on upper plans when they pass cleanly through the active cut plane.
        return z_span[0] <= cut_z - 0.05 && z_span[1] >= cut_z + 0.05;
    }

    z_span[0] <= cut_z + 0.25 && z_span[1] >= level_elev - 0.75
}

fn classify_plan_box_kind(name: &str, size: [f64; 3]) -> PlanElementKind {
    let lower = name.to_ascii_lowercase();
    if lower.contains("slab") || lower.contains("apron") {
        PlanElementKind::Slab
    } else if lower.contains("wall") || lower.contains("core") {
        PlanElementKind::Wall
    } else if lower.contains("col") {
        PlanElementKind::Column
    } else if lower.contains("beam") || lower.contains("girder") || lower.contains("brace") {
        PlanElementKind::Beam
    } else if size[0] > 3.0 && size[1] > 3.0 && size[2] <= 0.6 {
        PlanElementKind::Slab
    } else if size[0] <= 1.2 && size[1] <= 1.2 && size[2] > 1.5 {
        PlanElementKind::Column
    } else {
        PlanElementKind::Beam
    }
}

fn extract_raw_plan_element(node: &PigNode, selected: bool) -> Option<PlanRawElement> {
    match &node.payload {
        NodePayload::BoxSolid { origin, size } => {
            if !origin.iter().all(|v| v.is_finite())
                || !size.iter().all(|v| v.is_finite() && *v > 0.0)
            {
                return None;
            }
            let pts = vec![
                [origin[0], origin[1]],
                [origin[0] + size[0], origin[1]],
                [origin[0] + size[0], origin[1] + size[1]],
                [origin[0], origin[1] + size[1]],
            ];
            Some(PlanRawElement {
                node_id: node.id,
                name: node.name.clone(),
                kind: classify_plan_box_kind(&node.name, *size),
                shape: PlanRawShape::Polygon(pts),
                selected,
            })
        }
        NodePayload::CylinderSolid { origin, radius, .. } => {
            if !origin.iter().all(|v| v.is_finite()) || !radius.is_finite() || *radius <= 0.0 {
                return None;
            }
            Some(PlanRawElement {
                node_id: node.id,
                name: node.name.clone(),
                kind: PlanElementKind::Column,
                shape: PlanRawShape::Circle {
                    center: [origin[0], origin[1]],
                    radius: *radius,
                },
                selected,
            })
        }
        NodePayload::CustomJson(val) => {
            if let Ok(wall) = WallSpec::deserialize(val) {
                let dx = wall.end[0] - wall.start[0];
                let dy = wall.end[1] - wall.start[1];
                let len = dx.hypot(dy);
                if len <= 1e-6 {
                    return None;
                }
                let thick = wall.assembly.total_thickness_m().max(0.05);
                let nx = -dy / len * (thick * 0.5);
                let ny = dx / len * (thick * 0.5);
                let pts = vec![
                    [wall.start[0] - nx, wall.start[1] - ny],
                    [wall.end[0] - nx, wall.end[1] - ny],
                    [wall.end[0] + nx, wall.end[1] + ny],
                    [wall.start[0] + nx, wall.start[1] + ny],
                ];
                return Some(PlanRawElement {
                    node_id: node.id,
                    name: node.name.clone(),
                    kind: PlanElementKind::Wall,
                    shape: PlanRawShape::Polygon(pts),
                    selected,
                });
            }
            if let Ok(slab) = SlabSpec::deserialize(val) {
                if slab.boundary_2d.len() < 3 {
                    return None;
                }
                return Some(PlanRawElement {
                    node_id: node.id,
                    name: node.name.clone(),
                    kind: PlanElementKind::Slab,
                    shape: PlanRawShape::Polygon(slab.boundary_2d),
                    selected,
                });
            }
            let origin_arr = val.get("origin").and_then(serde_json::Value::as_array)?;
            let dims_arr = val
                .get("dimensions_m")
                .and_then(serde_json::Value::as_array)?;
            if origin_arr.len() < 2 || dims_arr.len() < 2 {
                return None;
            }
            let ox = origin_arr[0].as_f64()?;
            let oy = origin_arr[1].as_f64()?;
            let dx = dims_arr[0].as_f64()?;
            let dy = dims_arr[1].as_f64()?;
            if ![ox, oy, dx, dy].iter().all(|v| v.is_finite()) || dx <= 1e-4 || dy <= 1e-4 {
                return None;
            }
            let rot = val
                .get("rotation_rad")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);
            let (s, c) = rot.sin_cos();
            let pts = [(0.0, 0.0), (dx, 0.0), (dx, dy), (0.0, dy)]
                .into_iter()
                .map(|(lx, ly)| [ox + lx * c - ly * s, oy + lx * s + ly * c])
                .collect();
            let cat = val
                .get("category")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let kind = match cat {
                "slab" => PlanElementKind::Slab,
                "wall" | "curtain_wall" => PlanElementKind::Wall,
                "beam" => PlanElementKind::Beam,
                "column" => PlanElementKind::Column,
                _ => PlanElementKind::Family,
            };
            Some(PlanRawElement {
                node_id: node.id,
                name: node.name.clone(),
                kind,
                shape: PlanRawShape::Polygon(pts),
                selected,
            })
        }
        _ => None,
    }
}

fn inflate_rect_to_min_svg(pts: &[[f64; 2]], min_w: f64, min_h: f64) -> Vec<[f64; 2]> {
    if pts.len() != 4 {
        return pts.to_vec();
    }
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &[x, y] in pts {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let w = max_x - min_x;
    let h = max_y - min_y;
    let cx = 0.5 * (min_x + max_x);
    let cy = 0.5 * (min_y + max_y);
    let is_axis_aligned = pts.iter().all(|&[x, y]| {
        ((x - min_x).abs() < 1e-3 || (x - max_x).abs() < 1e-3)
            && ((y - min_y).abs() < 1e-3 || (y - max_y).abs() < 1e-3)
    });
    if is_axis_aligned && (w < min_w || h < min_h) {
        let hw = 0.5 * w.max(min_w);
        let hh = 0.5 * h.max(min_h);
        return vec![
            [cx - hw, cy - hh],
            [cx + hw, cy - hh],
            [cx + hw, cy + hh],
            [cx - hw, cy + hh],
        ];
    }
    pts.to_vec()
}

fn format_svg_points(pts: &[[f64; 2]]) -> String {
    let mut out = String::new();
    for (idx, &[x, y]) in pts.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{x:.1} {y:.1}");
    }
    out
}

#[cfg_attr(not(test), allow(dead_code))]
fn extract_plan_viewport_scene(graph: &PigGraph, selected: &BTreeSet<NodeId>) -> PlanViewportScene {
    extract_plan_viewport_scene_with_underlay(graph, selected, None)
}

fn extract_plan_viewport_scene_with_underlay(
    graph: &PigGraph,
    selected: &BTreeSet<NodeId>,
    underlay: Option<&DxfUnderlay>,
) -> PlanViewportScene {
    let (level_id, level_name, level_elev) = resolve_active_plan_level(graph, selected);
    let all_level_ids: BTreeSet<NodeId> = graph
        .nodes()
        .values()
        .filter(|n| matches!(n.payload, NodePayload::Level { .. }))
        .map(|n| n.id)
        .collect();

    struct RawGrid {
        node_id: NodeId,
        start: [f64; 2],
        end: [f64; 2],
        label: String,
        is_vertical: bool,
        is_horizontal: bool,
        selected: bool,
    }

    let mut raw_grids = Vec::new();
    let mut raw_elements = Vec::new();

    for node in graph.nodes().values() {
        let is_sel = selected.contains(&node.id);
        match &node.payload {
            NodePayload::GridAxis { start, end, label }
                if start.iter().all(|v| v.is_finite()) && end.iter().all(|v| v.is_finite()) =>
            {
                let dx = (end[0] - start[0]).abs();
                let dy = (end[1] - start[1]).abs();
                raw_grids.push(RawGrid {
                    node_id: node.id,
                    start: *start,
                    end: *end,
                    label: label.clone(),
                    is_vertical: dy > dx * 2.0,
                    is_horizontal: dx > dy * 2.0,
                    selected: is_sel,
                });
            }
            _ => {
                if matches!(
                    node.kind,
                    NodeKind::Datum
                        | NodeKind::Parameter
                        | NodeKind::SketchConstraint
                        | NodeKind::Space
                ) {
                    continue;
                }
                if let Some(z_span) = extract_node_z_span(node)
                    && node_belongs_on_plan_level(
                        node,
                        &all_level_ids,
                        level_id,
                        level_elev,
                        z_span,
                    )
                    && let Some(elem) = extract_raw_plan_element(node, is_sel)
                {
                    raw_elements.push(elem);
                }
            }
        }
    }

    let raw_underlay: Vec<([f64; 2], [f64; 2])> = underlay
        .map(|u| u.visible_segments().map(|s| (s.start, s.end)).collect())
        .unwrap_or_default();
    let underlay_opacity = underlay.map_or(0.45, |u| u.opacity);

    if raw_grids.is_empty() && raw_elements.is_empty() && raw_underlay.is_empty() {
        return PlanViewportScene {
            level_name,
            underlay_segments: Vec::new(),
            underlay_opacity,
            grids: Vec::new(),
            slabs: Vec::new(),
            beams: Vec::new(),
            walls: Vec::new(),
            families: Vec::new(),
            columns: Vec::new(),
            dims: Vec::new(),
            callouts: Vec::new(),
            is_empty: true,
        };
    }

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut elem_min_x = f64::INFINITY;
    let mut elem_max_x = f64::NEG_INFINITY;
    let mut elem_min_y = f64::INFINITY;
    let mut elem_max_y = f64::NEG_INFINITY;

    let mut include_world = |x: f64, y: f64, is_elem: bool| {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
        if is_elem {
            elem_min_x = elem_min_x.min(x);
            elem_max_x = elem_max_x.max(x);
            elem_min_y = elem_min_y.min(y);
            elem_max_y = elem_max_y.max(y);
        }
    };

    for g in &raw_grids {
        include_world(g.start[0], g.start[1], false);
        include_world(g.end[0], g.end[1], false);
    }
    for el in &raw_elements {
        match &el.shape {
            PlanRawShape::Polygon(pts) => {
                for &[x, y] in pts {
                    include_world(x, y, true);
                }
            }
            PlanRawShape::Circle { center, radius } => {
                include_world(center[0] - radius, center[1] - radius, true);
                include_world(center[0] + radius, center[1] + radius, true);
            }
        }
    }

    for &(s, e) in &raw_underlay {
        include_world(s[0], s[1], false);
        include_world(e[0], e[1], false);
    }

    // Uniform scale preserving aspect ratio with safe margins for bubbles (left/top) and dims (right/bottom).
    const PLOT_X0: f64 = 44.0;
    const PLOT_X1: f64 = 372.0;
    const PLOT_Y0: f64 = 186.0;
    const PLOT_Y1: f64 = 514.0;
    let avail_w = PLOT_X1 - PLOT_X0;
    let avail_h = PLOT_Y1 - PLOT_Y0;
    let span_x = (max_x - min_x).max(0.5);
    let span_y = (max_y - min_y).max(0.5);
    let scale = (avail_w / span_x).min(avail_h / span_y);
    let off_x = PLOT_X0 + 0.5 * (avail_w - span_x * scale);
    let off_y = PLOT_Y0 + 0.5 * (avail_h - span_y * scale);
    let map_pt = |wx: f64, wy: f64| -> [f64; 2] {
        [off_x + (wx - min_x) * scale, off_y + (max_y - wy) * scale]
    };

    let mut grids = Vec::with_capacity(raw_grids.len());
    let mut x_grid_positions: Vec<(f64, f64, f64)> = Vec::new();
    let mut y_grid_positions: Vec<(f64, f64, f64)> = Vec::new();

    for g in &raw_grids {
        let p0 = map_pt(g.start[0], g.start[1]);
        let p1 = map_pt(g.end[0], g.end[1]);
        let (bx, by) = if g.is_vertical {
            let top_y = p0[1].min(p1[1]);
            let bot_y = p0[1].max(p1[1]);
            let sx = 0.5 * (p0[0] + p1[0]);
            x_grid_positions.push((0.5 * (g.start[0] + g.end[0]), sx, bot_y));
            (sx, (top_y - 16.0).max(20.0))
        } else if g.is_horizontal {
            let left_x = p0[0].min(p1[0]);
            let right_x = p0[0].max(p1[0]);
            let sy = 0.5 * (p0[1] + p1[1]);
            y_grid_positions.push((0.5 * (g.start[1] + g.end[1]), sy, right_x));
            ((left_x - 16.0).max(16.0), sy)
        } else {
            let ddx = p1[0] - p0[0];
            let ddy = p1[1] - p0[1];
            let len = ddx.hypot(ddy).max(1.0);
            (
                (p1[0] + ddx / len * 16.0).clamp(16.0, PLAN_SVG_W - 16.0),
                (p1[1] + ddy / len * 16.0).clamp(20.0, PLAN_SVG_H - 20.0),
            )
        };
        grids.push(PlanGridSvg {
            node_id: g.node_id,
            x1: p0[0],
            y1: p0[1],
            x2: p1[0],
            y2: p1[1],
            bubble_x: bx,
            bubble_y: by,
            label_left_pct: bx / PLAN_SVG_W * 100.0,
            label_top_pct: by / PLAN_SVG_H * 100.0,
            label: g.label.clone(),
            selected: g.selected,
        });
    }

    // Build horizontal & vertical bay dimension chains directly from live GridAxis coordinates.
    let mut dims = Vec::new();
    x_grid_positions.sort_by(|a, b| a.0.total_cmp(&b.0));
    x_grid_positions.dedup_by(|b, a| (b.0 - a.0).abs() < 0.01);
    if x_grid_positions.len() >= 2 {
        let max_grid_bot = x_grid_positions.iter().map(|g| g.2).fold(0.0_f64, f64::max);
        let elem_bot = if elem_min_y.is_finite() {
            map_pt(min_x, elem_min_y)[1] + 24.0
        } else {
            0.0
        };
        let dim_y = max_grid_bot.max(elem_bot).clamp(80.0, PLAN_SVG_H - 42.0) + 14.0;
        let x_start = x_grid_positions[0].1;
        let x_end = x_grid_positions[x_grid_positions.len() - 1].1;
        let ticks = x_grid_positions
            .iter()
            .map(|&(_, sx, _)| PlanDimTickSvg {
                x1: sx,
                y1: dim_y - 5.0,
                x2: sx,
                y2: dim_y + 5.0,
            })
            .collect();
        let mut labels = Vec::new();
        for pair in x_grid_positions.windows(2) {
            let span_m = (pair[1].0 - pair[0].0).abs();
            if span_m > 0.01 {
                let mid_sx = 0.5 * (pair[0].1 + pair[1].1);
                labels.push(PlanDimLabel {
                    left_pct: mid_sx / PLAN_SVG_W * 100.0,
                    top_pct: (dim_y + 14.0) / PLAN_SVG_H * 100.0,
                    text: format_mm_label(span_m),
                });
            }
        }
        dims.push(PlanDimChainSvg {
            key: "dim-x",
            x1: x_start,
            y1: dim_y,
            x2: x_end,
            y2: dim_y,
            ticks,
            labels,
        });
    }

    y_grid_positions.sort_by(|a, b| a.0.total_cmp(&b.0));
    y_grid_positions.dedup_by(|b, a| (b.0 - a.0).abs() < 0.01);
    if y_grid_positions.len() >= 2 {
        let max_grid_right = y_grid_positions.iter().map(|g| g.2).fold(0.0_f64, f64::max);
        let elem_right = if elem_max_x.is_finite() {
            map_pt(elem_max_x, min_y)[0] + 20.0
        } else {
            0.0
        };
        let dim_x = (max_grid_right.max(elem_right) + 12.0).clamp(60.0, PLAN_SVG_W - 44.0);
        let y_start = y_grid_positions[0].1;
        let y_end = y_grid_positions[y_grid_positions.len() - 1].1;
        let ticks = y_grid_positions
            .iter()
            .map(|&(_, sy, _)| PlanDimTickSvg {
                x1: dim_x - 5.0,
                y1: sy,
                x2: dim_x + 5.0,
                y2: sy,
            })
            .collect();
        let mut labels = Vec::new();
        for pair in y_grid_positions.windows(2) {
            let span_m = (pair[1].0 - pair[0].0).abs();
            if span_m > 0.01 {
                let mid_sy = 0.5 * (pair[0].1 + pair[1].1);
                labels.push(PlanDimLabel {
                    left_pct: (dim_x + 22.0) / PLAN_SVG_W * 100.0,
                    top_pct: mid_sy / PLAN_SVG_H * 100.0,
                    text: format_mm_label(span_m),
                });
            }
        }
        dims.push(PlanDimChainSvg {
            key: "dim-y",
            x1: dim_x,
            y1: y_start,
            x2: dim_x,
            y2: y_end,
            ticks,
            labels,
        });
    }

    let mut slabs = Vec::new();
    let mut beams = Vec::new();
    let mut walls = Vec::new();
    let mut families = Vec::new();
    let mut columns = Vec::new();
    let mut callouts = Vec::new();

    for el in &raw_elements {
        let centroid_svg = match &el.shape {
            PlanRawShape::Polygon(pts) => {
                let mapped: Vec<[f64; 2]> = pts.iter().map(|&[x, y]| map_pt(x, y)).collect();
                let adjusted = match el.kind {
                    PlanElementKind::Column => inflate_rect_to_min_svg(&mapped, 10.0, 10.0),
                    PlanElementKind::Beam => inflate_rect_to_min_svg(&mapped, 6.0, 6.0),
                    PlanElementKind::Wall => inflate_rect_to_min_svg(&mapped, 5.5, 5.5),
                    PlanElementKind::Slab | PlanElementKind::Family => mapped,
                };
                let n = (adjusted.len() as f64).max(1.0);
                let cx = adjusted.iter().map(|p| p[0]).sum::<f64>() / n;
                let cy = adjusted.iter().map(|p| p[1]).sum::<f64>() / n;
                let pts_str = format_svg_points(&adjusted);
                match el.kind {
                    PlanElementKind::Slab => slabs.push(PlanPolySvg {
                        node_id: el.node_id,
                        points: pts_str,
                        selected: el.selected,
                    }),
                    PlanElementKind::Beam => beams.push(PlanPolySvg {
                        node_id: el.node_id,
                        points: pts_str,
                        selected: el.selected,
                    }),
                    PlanElementKind::Wall => walls.push(PlanPolySvg {
                        node_id: el.node_id,
                        points: pts_str,
                        selected: el.selected,
                    }),
                    PlanElementKind::Family => families.push(PlanPolySvg {
                        node_id: el.node_id,
                        points: pts_str,
                        selected: el.selected,
                    }),
                    PlanElementKind::Column => {
                        let geom = if adjusted.len() == 4 {
                            let mut x0 = f64::INFINITY;
                            let mut x1 = f64::NEG_INFINITY;
                            let mut y0 = f64::INFINITY;
                            let mut y1 = f64::NEG_INFINITY;
                            for &[x, y] in &adjusted {
                                x0 = x0.min(x);
                                x1 = x1.max(x);
                                y0 = y0.min(y);
                                y1 = y1.max(y);
                            }
                            PlanColumnGeometry::Rect {
                                x: x0,
                                y: y0,
                                w: (x1 - x0).max(1.0),
                                h: (y1 - y0).max(1.0),
                            }
                        } else {
                            PlanColumnGeometry::Polygon(pts_str)
                        };
                        columns.push(PlanColumnSvg {
                            node_id: el.node_id,
                            geom,
                            selected: el.selected,
                        });
                    }
                }
                [cx, cy]
            }
            PlanRawShape::Circle { center, radius } => {
                let c = map_pt(center[0], center[1]);
                let r = (*radius * scale).max(5.0);
                columns.push(PlanColumnSvg {
                    node_id: el.node_id,
                    geom: PlanColumnGeometry::Circle {
                        cx: c[0],
                        cy: c[1],
                        r,
                    },
                    selected: el.selected,
                });
                c
            }
        };

        if el.selected {
            let lbl_x = (centroid_svg[0] - 32.0).clamp(36.0, PLAN_SVG_W - 60.0);
            let lbl_y = (centroid_svg[1] - 24.0).clamp(28.0, PLAN_SVG_H - 36.0);
            callouts.push(PlanCalloutSvg {
                node_id: el.node_id,
                left_pct: lbl_x / PLAN_SVG_W * 100.0,
                top_pct: lbl_y / PLAN_SVG_H * 100.0,
                label: short_plan_callout(&el.name),
            });
        }
    }

    let underlay_segments: Vec<PlanUnderlaySegmentSvg> = raw_underlay
        .iter()
        .map(|&(s, e)| {
            let p0 = map_pt(s[0], s[1]);
            let p1 = map_pt(e[0], e[1]);
            PlanUnderlaySegmentSvg {
                x1: p0[0],
                y1: p0[1],
                x2: p1[0],
                y2: p1[1],
            }
        })
        .collect();

    PlanViewportScene {
        level_name,
        underlay_segments,
        underlay_opacity,
        grids,
        slabs,
        beams,
        walls,
        families,
        columns,
        dims,
        callouts,
        is_empty: false,
    }
}

/// Live 2D structural framing CAD viewport pane driven directly by `state.bus.graph()` and
/// `state.selected` on the active level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrthoElemKind {
    Slab,
    Column,
    Beam,
    Wall,
    Family,
}

#[derive(Debug, Clone)]
struct OrthoRawSolid {
    node_id: NodeId,
    name: String,
    kind: OrthoElemKind,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
    min_z: f64,
    max_z: f64,
    selected: bool,
}

#[derive(Debug, Clone)]
struct OrthoRectSvg {
    node_id: NodeId,
    kind: OrthoElemKind,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    is_cut: bool,
    selected: bool,
}

#[derive(Debug, Clone)]
struct OrthoLevelSvg {
    node_id: NodeId,
    y: f64,
    x1: f64,
    x2: f64,
    label_left_pct: f64,
    label_top_pct: f64,
    label: String,
}

#[derive(Debug, Clone)]
struct OrthoGridSvg {
    node_id: NodeId,
    x: f64,
    y1: f64,
    y2: f64,
    bubble_x: f64,
    bubble_y: f64,
    label_left_pct: f64,
    label_top_pct: f64,
    label: String,
    selected: bool,
}

#[derive(Debug, Clone)]
struct OrthoViewportScene {
    mode: OrthoViewMode,
    subtitle: String,
    levels: Vec<OrthoLevelSvg>,
    grids: Vec<OrthoGridSvg>,
    elements: Vec<OrthoRectSvg>,
    dims: Vec<PlanDimChainSvg>,
    callouts: Vec<PlanCalloutSvg>,
    ground_y: Option<f64>,
    is_empty: bool,
}

fn short_level_marker(name: &str, elev_m: f64) -> String {
    let lower = name.to_ascii_lowercase();
    let tag = if lower.contains("roof") {
        "Roof".to_owned()
    } else if let Some(rest) = lower.strip_prefix("level ") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            name.split('(').next().unwrap_or(name).trim().to_owned()
        } else {
            format!("L{digits}")
        }
    } else {
        name.split('(').next().unwrap_or(name).trim().to_owned()
    };
    let sign = if elev_m >= 0.0 { "+" } else { "" };
    format!("{tag} {sign}{elev_m:.1} m")
}

fn extract_ortho_raw_solid(node: &PigNode, selected: bool) -> Option<OrthoRawSolid> {
    match &node.payload {
        NodePayload::BoxSolid { origin, size } => {
            if !origin.iter().all(|v| v.is_finite())
                || !size.iter().all(|v| v.is_finite())
                || size[0] <= 1e-4
                || size[1] <= 1e-4
                || size[2] <= 1e-4
            {
                return None;
            }
            let lower = node.name.to_ascii_lowercase();
            let kind = if lower.contains("slab")
                || (size[2] <= 0.45 && size[0] >= 2.0 && size[1] >= 2.0)
            {
                OrthoElemKind::Slab
            } else if lower.contains("column")
                || (size[2] > size[0].max(size[1]) * 1.5 && size[0] <= 1.5 && size[1] <= 1.5)
            {
                OrthoElemKind::Column
            } else if lower.contains("beam")
                || (size[2] <= 1.2 && (size[0] >= 1.5 || size[1] >= 1.5))
            {
                OrthoElemKind::Beam
            } else {
                OrthoElemKind::Wall
            };
            Some(OrthoRawSolid {
                node_id: node.id,
                name: node.name.clone(),
                kind,
                min_x: origin[0],
                max_x: origin[0] + size[0],
                min_y: origin[1],
                max_y: origin[1] + size[1],
                min_z: origin[2],
                max_z: origin[2] + size[2],
                selected,
            })
        }
        NodePayload::CylinderSolid {
            origin,
            axis,
            radius,
            height,
        } => {
            if !origin.iter().all(|v| v.is_finite())
                || !axis.iter().all(|v| v.is_finite())
                || !radius.is_finite()
                || !height.is_finite()
                || *radius <= 1e-4
                || *height <= 1e-4
            {
                return None;
            }
            let z_end = origin[2] + axis[2] * *height;
            Some(OrthoRawSolid {
                node_id: node.id,
                name: node.name.clone(),
                kind: OrthoElemKind::Column,
                min_x: origin[0] - *radius,
                max_x: origin[0] + *radius,
                min_y: origin[1] - *radius,
                max_y: origin[1] + *radius,
                min_z: origin[2].min(z_end),
                max_z: origin[2].max(z_end),
                selected,
            })
        }
        NodePayload::CustomJson(val) => {
            if let Ok(wall) = WallSpec::deserialize(val) {
                let ht = 0.5 * wall.assembly.total_thickness_m().max(0.05);
                return Some(OrthoRawSolid {
                    node_id: node.id,
                    name: node.name.clone(),
                    kind: OrthoElemKind::Wall,
                    min_x: wall.start[0].min(wall.end[0]) - ht,
                    max_x: wall.start[0].max(wall.end[0]) + ht,
                    min_y: wall.start[1].min(wall.end[1]) - ht,
                    max_y: wall.start[1].max(wall.end[1]) + ht,
                    min_z: wall.base_elevation_m,
                    max_z: wall.base_elevation_m + wall.height_m,
                    selected,
                });
            }
            if let Ok(slab) = SlabSpec::deserialize(val) {
                let mut min_x = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for &[x, y] in &slab.boundary_2d {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
                if !min_x.is_finite() || !min_y.is_finite() {
                    return None;
                }
                return Some(OrthoRawSolid {
                    node_id: node.id,
                    name: node.name.clone(),
                    kind: OrthoElemKind::Slab,
                    min_x,
                    max_x,
                    min_y,
                    max_y,
                    min_z: slab.elevation_m - slab.thickness_m,
                    max_z: slab.elevation_m,
                    selected,
                });
            }
            let origin_arr = val.get("origin")?.as_array()?;
            let dims_arr = val.get("dimensions_m")?.as_array()?;
            if origin_arr.len() < 3 || dims_arr.len() < 3 {
                return None;
            }
            let ox = origin_arr[0].as_f64()?;
            let oy = origin_arr[1].as_f64()?;
            let oz = origin_arr[2].as_f64()?;
            let dx = dims_arr[0].as_f64()?;
            let dy = dims_arr[1].as_f64()?;
            let dz = dims_arr[2].as_f64()?;
            if ![ox, oy, oz, dx, dy, dz].iter().all(|v| v.is_finite())
                || dx <= 1e-4
                || dy <= 1e-4
                || dz <= 1e-4
            {
                return None;
            }
            let cat = val
                .get("category")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let kind = match cat {
                "slab" => OrthoElemKind::Slab,
                "wall" | "curtain_wall" => OrthoElemKind::Wall,
                "beam" => OrthoElemKind::Beam,
                "column" => OrthoElemKind::Column,
                _ => OrthoElemKind::Family,
            };
            Some(OrthoRawSolid {
                node_id: node.id,
                name: node.name.clone(),
                kind,
                min_x: ox,
                max_x: ox + dx,
                min_y: oy,
                max_y: oy + dy,
                min_z: oz,
                max_z: oz + dz,
                selected,
            })
        }
        _ => None,
    }
}

fn extract_ortho_xz_scene(
    graph: &PigGraph,
    selected: &BTreeSet<NodeId>,
    mode: OrthoViewMode,
) -> OrthoViewportScene {
    let mut raw_levels: Vec<(NodeId, String, f64)> = Vec::new();
    let mut raw_grids: Vec<(NodeId, f64, String, bool)> = Vec::new();
    let mut raw_solids: Vec<OrthoRawSolid> = Vec::new();

    for node in graph.nodes().values() {
        let is_sel = selected.contains(&node.id);
        match &node.payload {
            NodePayload::Level { elevation_m, .. } if elevation_m.is_finite() => {
                raw_levels.push((
                    node.id,
                    short_level_marker(&node.name, *elevation_m),
                    *elevation_m,
                ));
            }
            NodePayload::GridAxis { start, end, label }
                if start.iter().all(|v| v.is_finite()) && end.iter().all(|v| v.is_finite()) =>
            {
                let dx = (end[0] - start[0]).abs();
                let dy = (end[1] - start[1]).abs();
                if dy > dx * 2.0 {
                    raw_grids.push((node.id, 0.5 * (start[0] + end[0]), label.clone(), is_sel));
                }
            }
            _ => {
                if !matches!(
                    node.kind,
                    NodeKind::Datum
                        | NodeKind::Parameter
                        | NodeKind::SketchConstraint
                        | NodeKind::Space
                ) && let Some(solid) = extract_ortho_raw_solid(node, is_sel)
                {
                    raw_solids.push(solid);
                }
            }
        }
    }

    raw_levels.sort_by(|a, b| a.2.total_cmp(&b.2));
    raw_grids.sort_by(|a, b| a.1.total_cmp(&b.1));

    if raw_solids.is_empty() && raw_levels.is_empty() && raw_grids.is_empty() {
        return OrthoViewportScene {
            mode,
            subtitle: mode.title().to_owned(),
            levels: Vec::new(),
            grids: Vec::new(),
            elements: Vec::new(),
            dims: Vec::new(),
            callouts: Vec::new(),
            ground_y: None,
            is_empty: true,
        };
    }

    // Determine world X/Z window and cut plane depending on mode.
    let (win_min_x, win_max_x, win_min_z, win_max_z, cut_y, subtitle, focus_solid) = match mode {
        OrthoViewMode::Callout => {
            let target = raw_solids
                .iter()
                .find(|s| s.selected)
                .or_else(|| {
                    raw_solids
                        .iter()
                        .find(|s| s.name.contains("C-204") || s.kind == OrthoElemKind::Column)
                })
                .or_else(|| raw_solids.first())
                .cloned();
            if let Some(ref tgt) = target {
                let cx = 0.5 * (tgt.min_x + tgt.max_x);
                let cy = 0.5 * (tgt.min_y + tgt.max_y);
                let cz = if tgt.kind == OrthoElemKind::Column {
                    tgt.max_z - 0.35
                } else {
                    0.5 * (tgt.min_z + tgt.max_z)
                };
                let half_x = 1.65;
                let half_z = 1.85;
                let sub = format!("{} · 1:20 Joint Detail", short_plan_callout(&tgt.name));
                (
                    cx - half_x,
                    cx + half_x,
                    cz - half_z,
                    cz + half_z,
                    cy,
                    sub,
                    Some(tgt.clone()),
                )
            } else {
                (
                    -1.0,
                    4.0,
                    0.0,
                    5.0,
                    0.0,
                    "Callout Detail 1:20".to_owned(),
                    None,
                )
            }
        }
        OrthoViewMode::SectionAA | OrthoViewMode::NorthElevation => {
            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut min_z = f64::INFINITY;
            let mut max_z = f64::NEG_INFINITY;
            for &(_, gx, _, _) in &raw_grids {
                min_x = min_x.min(gx);
                max_x = max_x.max(gx);
            }
            for &(_, _, ez) in &raw_levels {
                min_z = min_z.min(ez);
                max_z = max_z.max(ez);
            }
            for s in &raw_solids {
                min_x = min_x.min(s.min_x);
                max_x = max_x.max(s.max_x);
                min_z = min_z.min(s.min_z);
                max_z = max_z.max(s.max_z);
            }
            let cut_y = raw_solids
                .iter()
                .find(|s| s.selected && s.kind != OrthoElemKind::Slab)
                .map_or(0.0, |s| 0.5 * (s.min_y + s.max_y));
            let sub = if mode == OrthoViewMode::SectionAA {
                format!("Section A–A · Cut Y = {cut_y:.1} m")
            } else {
                "North Elevation · Exterior Facade".to_owned()
            };
            (min_x, max_x, min_z, max_z, cut_y, sub, None)
        }
        OrthoViewMode::Plan => (0.0, 18.0, 0.0, 12.0, 0.0, "Plan".to_owned(), None),
    };

    const PLOT_X0: f64 = 48.0;
    const PLOT_X1: f64 = 342.0;
    const PLOT_Y0: f64 = 160.0;
    const PLOT_Y1: f64 = 520.0;
    let avail_w = PLOT_X1 - PLOT_X0;
    let avail_h = PLOT_Y1 - PLOT_Y0;
    let span_x = (win_max_x - win_min_x).max(0.5);
    let span_z = (win_max_z - win_min_z).max(0.5);
    let scale = (avail_w / span_x).min(avail_h / span_z);
    let off_x = PLOT_X0 + 0.5 * (avail_w - span_x * scale);
    let off_y = PLOT_Y0 + 0.5 * (avail_h - span_z * scale);
    let map_xz = |wx: f64, wz: f64| -> [f64; 2] {
        [
            off_x + (wx - win_min_x) * scale,
            off_y + (win_max_z - wz) * scale,
        ]
    };

    let plot_left = map_xz(win_min_x, win_min_z)[0];
    let plot_right = map_xz(win_max_x, win_min_z)[0];
    let plot_top = map_xz(win_min_x, win_max_z)[1];
    let plot_bot = map_xz(win_min_x, win_min_z)[1];

    // Grid bubbles (vertical axes 1–4)
    let mut grids = Vec::new();
    for &(gid, gx, ref label, is_sel) in &raw_grids {
        if gx < win_min_x - 0.25 || gx > win_max_x + 0.25 {
            continue;
        }
        let sx = map_xz(gx, win_min_z)[0];
        let y1 = (plot_top - 22.0).max(56.0);
        let y2 = (plot_bot + 16.0).min(PLAN_SVG_H - 64.0);
        let by = (y1 - 14.0).max(38.0);
        grids.push(OrthoGridSvg {
            node_id: gid,
            x: sx,
            y1,
            y2,
            bubble_x: sx,
            bubble_y: by,
            label_left_pct: sx / PLAN_SVG_W * 100.0,
            label_top_pct: by / PLAN_SVG_H * 100.0,
            label: label.clone(),
            selected: is_sel,
        });
    }

    // Horizontal Level datum lines and elevation markers
    let mut levels = Vec::new();
    for &(lid, ref label, elev_m) in &raw_levels {
        if elev_m < win_min_z - 0.4 || elev_m > win_max_z + 0.4 {
            continue;
        }
        let sy = map_xz(win_min_x, elev_m)[1];
        let x1 = (plot_left - 12.0).max(16.0);
        let x2 = (plot_right + 18.0).min(PLAN_SVG_W - 76.0);
        let lbl_x = (x2 + 38.0).min(PLAN_SVG_W - 36.0);
        levels.push(OrthoLevelSvg {
            node_id: lid,
            y: sy,
            x1,
            x2,
            label_left_pct: lbl_x / PLAN_SVG_W * 100.0,
            label_top_pct: sy / PLAN_SVG_H * 100.0,
            label: label.clone(),
        });
    }

    // Filter, classify cut vs background, and sort back-to-front for crisp legibility.
    let mut filtered: Vec<(f64, bool, &OrthoRawSolid)> = Vec::new();
    for s in &raw_solids {
        if s.max_x < win_min_x || s.min_x > win_max_x || s.max_z < win_min_z || s.min_z > win_max_z
        {
            continue;
        }
        if mode == OrthoViewMode::Callout && (s.max_y < cut_y - 1.4 || s.min_y > cut_y + 1.4) {
            continue;
        }
        let is_cut = match mode {
            OrthoViewMode::SectionAA | OrthoViewMode::Callout => {
                s.kind == OrthoElemKind::Slab
                    || (s.min_y <= cut_y + 0.85 && s.max_y >= cut_y - 0.85)
            }
            OrthoViewMode::NorthElevation => {
                // Exterior facade elements near south/north perimeter or slabs/beams
                s.kind != OrthoElemKind::Wall || s.max_y >= 9.0 || s.min_y <= 1.0
            }
            OrthoViewMode::Plan => true,
        };
        let depth_key = match mode {
            OrthoViewMode::NorthElevation => -0.5 * (s.min_y + s.max_y),
            _ => (0.5 * (s.min_y + s.max_y) - cut_y).abs(),
        };
        filtered.push((depth_key, is_cut, s));
    }

    // Draw background first, cut elements on top, selected elements last.
    filtered.sort_by(|a, b| {
        a.2.selected
            .cmp(&b.2.selected)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| b.0.total_cmp(&a.0))
            .then_with(|| {
                let rank = |k: OrthoElemKind| match k {
                    OrthoElemKind::Wall => 0_u8,
                    OrthoElemKind::Family => 1,
                    OrthoElemKind::Slab => 2,
                    OrthoElemKind::Beam => 3,
                    OrthoElemKind::Column => 4,
                };
                rank(a.2.kind).cmp(&rank(b.2.kind))
            })
    });

    let mut elements = Vec::with_capacity(filtered.len());
    let mut callouts = Vec::new();
    for (_, is_cut, s) in &filtered {
        let cx0 = s.min_x.max(win_min_x);
        let cx1 = s.max_x.min(win_max_x);
        let cz0 = s.min_z.max(win_min_z);
        let cz1 = s.max_z.min(win_max_z);
        let p_tl = map_xz(cx0, cz1);
        let p_br = map_xz(cx1, cz0);
        let w = (p_br[0] - p_tl[0]).max(3.0);
        let h = (p_br[1] - p_tl[1]).max(3.0);
        let rx = p_tl[0] - 0.5 * (w - (p_br[0] - p_tl[0])).max(0.0);
        let ry = p_tl[1] - 0.5 * (h - (p_br[1] - p_tl[1])).max(0.0);
        elements.push(OrthoRectSvg {
            node_id: s.node_id,
            kind: s.kind,
            x: rx,
            y: ry,
            w,
            h,
            is_cut: *is_cut,
            selected: s.selected,
        });
        if s.selected && callouts.len() < 2 {
            let cx_svg = (rx + 0.5 * w).clamp(62.0, PLAN_SVG_W - 62.0);
            let cy_svg = (ry - 14.0).clamp(44.0, PLAN_SVG_H - 44.0);
            callouts.push(PlanCalloutSvg {
                node_id: s.node_id,
                left_pct: cx_svg / PLAN_SVG_W * 100.0,
                top_pct: cy_svg / PLAN_SVG_H * 100.0,
                label: short_plan_callout(&s.name),
            });
        }
    }

    // Build live dimension chains from PIG geometry
    let mut dims = Vec::new();
    match mode {
        OrthoViewMode::SectionAA | OrthoViewMode::NorthElevation => {
            if grids.len() >= 2 {
                let dim_y = (plot_bot + 28.0).clamp(120.0, PLAN_SVG_H - 46.0);
                let ticks = grids
                    .iter()
                    .map(|g| PlanDimTickSvg {
                        x1: g.x,
                        y1: dim_y - 5.0,
                        x2: g.x,
                        y2: dim_y + 5.0,
                    })
                    .collect();
                let mut labels = Vec::new();
                for pair in raw_grids.windows(2) {
                    let span_m = (pair[1].1 - pair[0].1).abs();
                    if span_m > 0.01 {
                        let mid_sx = 0.5
                            * (map_xz(pair[0].1, win_min_z)[0] + map_xz(pair[1].1, win_min_z)[0]);
                        labels.push(PlanDimLabel {
                            left_pct: mid_sx / PLAN_SVG_W * 100.0,
                            top_pct: (dim_y + 14.0) / PLAN_SVG_H * 100.0,
                            text: format_mm_label(span_m),
                        });
                    }
                }
                dims.push(PlanDimChainSvg {
                    key: "ortho-dim-x",
                    x1: grids[0].x,
                    y1: dim_y,
                    x2: grids[grids.len() - 1].x,
                    y2: dim_y,
                    ticks,
                    labels,
                });
            }
            if levels.len() >= 2 {
                let dim_x = (plot_left - 22.0).clamp(22.0, 44.0);
                let ticks = levels
                    .iter()
                    .map(|l| PlanDimTickSvg {
                        x1: dim_x - 4.0,
                        y1: l.y,
                        x2: dim_x + 4.0,
                        y2: l.y,
                    })
                    .collect();
                let mut labels = Vec::new();
                for pair in raw_levels.windows(2) {
                    let span_m = (pair[1].2 - pair[0].2).abs();
                    if span_m > 0.05 {
                        let mid_sy = 0.5
                            * (map_xz(win_min_x, pair[0].2)[1] + map_xz(win_min_x, pair[1].2)[1]);
                        labels.push(PlanDimLabel {
                            left_pct: (dim_x - 2.0).max(16.0) / PLAN_SVG_W * 100.0,
                            top_pct: mid_sy / PLAN_SVG_H * 100.0,
                            text: format_mm_label(span_m),
                        });
                    }
                }
                dims.push(PlanDimChainSvg {
                    key: "ortho-dim-z",
                    x1: dim_x,
                    y1: levels[levels.len() - 1].y,
                    x2: dim_x,
                    y2: levels[0].y,
                    ticks,
                    labels,
                });
            }
        }
        OrthoViewMode::Callout => {
            if let Some(ref tgt) = focus_solid {
                // Exact mm width dimension for the focused element
                let p0 = map_xz(tgt.min_x.max(win_min_x), tgt.min_z.max(win_min_z));
                let p1 = map_xz(tgt.max_x.min(win_max_x), tgt.min_z.max(win_min_z));
                let dim_y = (plot_bot + 26.0).clamp(160.0, PLAN_SVG_H - 54.0);
                let width_mm = format!("{} mm", format_mm_label(tgt.max_x - tgt.min_x));
                dims.push(PlanDimChainSvg {
                    key: "callout-dim-w",
                    x1: p0[0],
                    y1: dim_y,
                    x2: p1[0],
                    y2: dim_y,
                    ticks: vec![
                        PlanDimTickSvg {
                            x1: p0[0],
                            y1: dim_y - 6.0,
                            x2: p0[0],
                            y2: dim_y + 6.0,
                        },
                        PlanDimTickSvg {
                            x1: p1[0],
                            y1: dim_y - 6.0,
                            x2: p1[0],
                            y2: dim_y + 6.0,
                        },
                    ],
                    labels: vec![PlanDimLabel {
                        left_pct: (0.5 * (p0[0] + p1[0])) / PLAN_SVG_W * 100.0,
                        top_pct: (dim_y + 15.0) / PLAN_SVG_H * 100.0,
                        text: width_mm,
                    }],
                });

                // Exact mm depth dimension for an intersecting slab or beam in the joint window
                if let Some((_, _, adj)) = filtered.iter().find(|(_, _, s)| {
                    s.kind == OrthoElemKind::Beam || s.kind == OrthoElemKind::Slab
                }) {
                    let z_top = map_xz(win_min_x, adj.max_z.min(win_max_z))[1];
                    let z_bot = map_xz(win_min_x, adj.min_z.max(win_min_z))[1];
                    let dim_x = (plot_left - 18.0).clamp(24.0, 48.0);
                    let depth_mm = format!("{} mm", format_mm_label(adj.max_z - adj.min_z));
                    dims.push(PlanDimChainSvg {
                        key: "callout-dim-d",
                        x1: dim_x,
                        y1: z_top,
                        x2: dim_x,
                        y2: z_bot,
                        ticks: vec![
                            PlanDimTickSvg {
                                x1: dim_x - 5.0,
                                y1: z_top,
                                x2: dim_x + 5.0,
                                y2: z_top,
                            },
                            PlanDimTickSvg {
                                x1: dim_x - 5.0,
                                y1: z_bot,
                                x2: dim_x + 5.0,
                                y2: z_bot,
                            },
                        ],
                        labels: vec![PlanDimLabel {
                            left_pct: (dim_x + 2.0) / PLAN_SVG_W * 100.0,
                            top_pct: (0.5 * (z_top + z_bot)) / PLAN_SVG_H * 100.0,
                            text: depth_mm,
                        }],
                    });
                }
            }
        }
        OrthoViewMode::Plan => {}
    }

    let ground_y = if mode == OrthoViewMode::NorthElevation || mode == OrthoViewMode::SectionAA {
        (win_min_z <= 0.05 && win_max_z >= -0.5).then(|| map_xz(win_min_x, 0.0)[1])
    } else {
        None
    };

    OrthoViewportScene {
        mode,
        subtitle,
        levels,
        grids,
        elements,
        dims,
        callouts,
        ground_y,
        is_empty: false,
    }
}

/// Interactive 2D orthographic viewport pane for the side-by-side multi-view split.
/// Supports live bidirectional `Plan`, `Section A–A`, `North Elev`, and `Callout` views
/// extracted directly from `PigGraph` with synchronized 3D selection.
#[component]
pub fn PlanViewportPane() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (theme, ortho_mode, plan_scene, ortho_scene) = {
        let app = state.read();
        let mode = app.ortho_view_mode;
        if mode == OrthoViewMode::Plan {
            (
                app.theme,
                mode,
                Some(extract_plan_viewport_scene_with_underlay(
                    app.bus.graph(),
                    &app.selected,
                    app.dxf_underlay.as_ref(),
                )),
                None,
            )
        } else {
            (
                app.theme,
                mode,
                None,
                Some(extract_ortho_xz_scene(app.bus.graph(), &app.selected, mode)),
            )
        }
    };
    let is_dark = theme == ThemeMode::Dark;

    let bg = if is_dark { "#0d1117" } else { "#f8fafc" };
    let underlay_stroke = if is_dark { "#5eead4" } else { "#0f766e" };
    let grid_stroke = if is_dark { "#334155" } else { "#94a3b8" };
    let slab_fill = if is_dark {
        "rgba(51, 65, 85, 0.35)"
    } else {
        "rgba(203, 213, 225, 0.55)"
    };
    let slab_cut_fill = if is_dark { "#475569" } else { "#94a3b8" };
    let beam_stroke = if is_dark { "#64748b" } else { "#475569" };
    let beam_fill = if is_dark {
        "rgba(100, 116, 139, 0.38)"
    } else {
        "rgba(148, 163, 184, 0.42)"
    };
    let col_fill = if is_dark { "#94a3b8" } else { "#334155" };
    let core_fill = if is_dark { "#475569" } else { "#64748b" };
    let bg_elem_fill = if is_dark {
        "rgba(71, 85, 105, 0.22)"
    } else {
        "rgba(148, 163, 184, 0.22)"
    };
    let family_fill = if is_dark {
        "rgba(148, 163, 184, 0.30)"
    } else {
        "rgba(100, 116, 139, 0.25)"
    };
    let dim_stroke = if is_dark { "#60a5fa" } else { "#2563eb" };
    let level_stroke = if is_dark { "#38bdf8" } else { "#0284c7" };
    let accent = "#3b82f6";

    let mut select_elem = move |node_id: NodeId| {
        let mut app = state.write();
        app.select_node(Some(node_id));
        sync_bridge(&bridge.read(), &app);
    };

    rsx! {
        div { class: "plan-split-stage",
            div { class: "ortho-mode-bar",
                div { class: "ortho-segmented",
                    for mode in OrthoViewMode::ALL {
                        {
                            let active = mode == ortho_mode;
                            rsx! {
                                button {
                                    key: "{mode.short_label()}",
                                    class: if active {
                                        "ortho-seg-btn ortho-seg-active"
                                    } else {
                                        "ortho-seg-btn"
                                    },
                                    onclick: move |_| {
                                        let mut app = state.write();
                                        app.set_ortho_view_mode(mode);
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    "{mode.short_label()}"
                                }
                            }
                        }
                    }
                }
                if let Some(ref oscene) = ortho_scene {
                    span { class: "ortho-mode-caption tabular-nums", "{oscene.subtitle}" }
                }
            }

            if let Some(scene) = plan_scene {
                if scene.is_empty {
                    div { class: "empty-hint", "No plan elements on {scene.level_name}." }
                } else {
                    div { class: "plan-cad-wrap",
                        svg {
                            class: "plan-cad-svg",
                            width: "430",
                            height: "700",
                            view_box: "0 0 430 700",
                            preserve_aspect_ratio: "none",
                            fill: "none",
                            rect { x: "0", y: "0", width: "430", height: "700", fill: "{bg}" }

                            // 2D DXF tracing underlay (rendered behind live PIG elements)
                            if !scene.underlay_segments.is_empty() {
                                g {
                                    class: "dxf-underlay-layer",
                                    opacity: "{scene.underlay_opacity:.2}",
                                    for (idx, seg) in scene.underlay_segments.iter().enumerate() {
                                        line {
                                            key: "dxf-{idx}",
                                            x1: "{seg.x1:.1}",
                                            y1: "{seg.y1:.1}",
                                            x2: "{seg.x2:.1}",
                                            y2: "{seg.y2:.1}",
                                            stroke: "{underlay_stroke}",
                                            stroke_width: "0.9",
                                            stroke_dasharray: "4 3",
                                        }
                                    }
                                }
                            }

                            // Floor slabs
                            for slab in &scene.slabs {
                                {
                                    let nid = slab.node_id;
                                    let sel = slab.selected;
                                    rsx! {
                                        polygon {
                                            key: "slab-{nid.get()}",
                                            points: "{slab.points}",
                                            fill: if sel { "rgba(59, 130, 246, 0.20)" } else { "{slab_fill}" },
                                            stroke: if sel { "{accent}" } else { "{beam_stroke}" },
                                            stroke_width: if sel { "1.8" } else { "1" },
                                            onclick: move |evt| {
                                                evt.stop_propagation();
                                                select_elem(nid);
                                            },
                                        }
                                    }
                                }
                            }

                            // Structural GridAxis lines and datum bubbles
                            for grid in &scene.grids {
                                {
                                    let gid = grid.node_id;
                                    let sel = grid.selected;
                                    let stroke_col = if sel { accent } else { grid_stroke };
                                    rsx! {
                                        g {
                                            key: "grid-{gid.get()}",
                                            line {
                                                x1: "{grid.x1:.1}",
                                                y1: "{grid.y1:.1}",
                                                x2: "{grid.x2:.1}",
                                                y2: "{grid.y2:.1}",
                                                stroke: "{stroke_col}",
                                                stroke_width: if sel { "1.3" } else { "0.8" },
                                                stroke_dasharray: "5 3",
                                            }
                                            circle {
                                                cx: "{grid.bubble_x:.1}",
                                                cy: "{grid.bubble_y:.1}",
                                                r: "11",
                                                fill: "{bg}",
                                                stroke: "{stroke_col}",
                                                stroke_width: if sel { "1.6" } else { "1.1" },
                                                onclick: move |evt| {
                                                    evt.stop_propagation();
                                                    select_elem(gid);
                                                },
                                            }
                                        }
                                    }
                                }
                            }

                            // Structural beams
                            for beam in &scene.beams {
                                {
                                    let nid = beam.node_id;
                                    let sel = beam.selected;
                                    rsx! {
                                        polygon {
                                            key: "beam-{nid.get()}",
                                            points: "{beam.points}",
                                            fill: if sel { "rgba(59, 130, 246, 0.35)" } else { "none" },
                                            stroke: if sel { "{accent}" } else { "{beam_stroke}" },
                                            stroke_width: if sel { "2.2" } else { "1.4" },
                                            onclick: move |evt| {
                                                evt.stop_propagation();
                                                select_elem(nid);
                                            },
                                        }
                                    }
                                }
                            }

                            // Structural shear walls and architectural walls
                            for wall in &scene.walls {
                                {
                                    let nid = wall.node_id;
                                    let sel = wall.selected;
                                    rsx! {
                                        polygon {
                                            key: "wall-{nid.get()}",
                                            points: "{wall.points}",
                                            fill: if sel { "{accent}" } else { "{core_fill}" },
                                            stroke: if sel { "#ffffff" } else { "none" },
                                            stroke_width: if sel { "1.1" } else { "0" },
                                            onclick: move |evt| {
                                                evt.stop_propagation();
                                                select_elem(nid);
                                            },
                                        }
                                    }
                                }
                            }

                            // Placed parametric families on the active level
                            for fam in &scene.families {
                                {
                                    let nid = fam.node_id;
                                    let sel = fam.selected;
                                    rsx! {
                                        polygon {
                                            key: "fam-{nid.get()}",
                                            points: "{fam.points}",
                                            fill: if sel { "rgba(59, 130, 246, 0.35)" } else { "{family_fill}" },
                                            stroke: if sel { "{accent}" } else { "{beam_stroke}" },
                                            stroke_width: if sel { "1.8" } else { "1.0" },
                                            onclick: move |evt| {
                                                evt.stop_propagation();
                                                select_elem(nid);
                                            },
                                        }
                                    }
                                }
                            }

                            // Structural columns (rendered on top for crisp plan legibility)
                            for col in &scene.columns {
                                {
                                    let nid = col.node_id;
                                    let sel = col.selected;
                                    let fill_col = if sel { accent } else { col_fill };
                                    let stroke_w = if sel { "1.5" } else { "0.6" };
                                    match &col.geom {
                                        PlanColumnGeometry::Rect { x, y, w, h } => rsx! {
                                            rect {
                                                key: "col-{nid.get()}",
                                                x: "{x:.1}",
                                                y: "{y:.1}",
                                                width: "{w:.1}",
                                                height: "{h:.1}",
                                                fill: "{fill_col}",
                                                stroke: "#ffffff",
                                                stroke_width: "{stroke_w}",
                                                onclick: move |evt| {
                                                    evt.stop_propagation();
                                                    select_elem(nid);
                                                },
                                            }
                                        },
                                        PlanColumnGeometry::Circle { cx, cy, r } => rsx! {
                                            circle {
                                                key: "col-{nid.get()}",
                                                cx: "{cx:.1}",
                                                cy: "{cy:.1}",
                                                r: "{r:.1}",
                                                fill: "{fill_col}",
                                                stroke: "#ffffff",
                                                stroke_width: "{stroke_w}",
                                                onclick: move |evt| {
                                                    evt.stop_propagation();
                                                    select_elem(nid);
                                                },
                                            }
                                        },
                                        PlanColumnGeometry::Polygon(pts) => rsx! {
                                            polygon {
                                                key: "col-{nid.get()}",
                                                points: "{pts}",
                                                fill: "{fill_col}",
                                                stroke: "#ffffff",
                                                stroke_width: "{stroke_w}",
                                                onclick: move |evt| {
                                                    evt.stop_propagation();
                                                    select_elem(nid);
                                                },
                                            }
                                        },
                                    }
                                }
                            }

                            // Live grid-to-grid bay dimension chains
                            for dim in &scene.dims {
                                g { key: "{dim.key}",
                                    line {
                                        x1: "{dim.x1:.1}",
                                        y1: "{dim.y1:.1}",
                                        x2: "{dim.x2:.1}",
                                        y2: "{dim.y2:.1}",
                                        stroke: "{dim_stroke}",
                                        stroke_width: "1",
                                    }
                                    for (tidx, tick) in dim.ticks.iter().enumerate() {
                                        line {
                                            key: "{dim.key}-t-{tidx}",
                                            x1: "{tick.x1:.1}",
                                            y1: "{tick.y1:.1}",
                                            x2: "{tick.x2:.1}",
                                            y2: "{tick.y2:.1}",
                                            stroke: "{dim_stroke}",
                                            stroke_width: "1.2",
                                        }
                                    }
                                }
                            }
                        }

                        // Crisp HTML labels aligned 1:1 with SVG bubbles, dimension chains, and selected callouts
                        for grid in &scene.grids {
                            span {
                                key: "glbl-{grid.node_id.get()}",
                                class: "plan-cad-lbl",
                                style: "left: {grid.label_left_pct:.2}%; top: {grid.label_top_pct:.2}%;",
                                "{grid.label}"
                            }
                        }
                        for dim in &scene.dims {
                            for (lidx, lbl) in dim.labels.iter().enumerate() {
                                span {
                                    key: "dlbl-{dim.key}-{lidx}",
                                    class: "plan-cad-dim",
                                    style: "left: {lbl.left_pct:.2}%; top: {lbl.top_pct:.2}%;",
                                    "{lbl.text}"
                                }
                            }
                        }
                        for callout in &scene.callouts {
                            span {
                                key: "clbl-{callout.node_id.get()}",
                                class: "plan-cad-callout",
                                style: "left: {callout.left_pct:.2}%; top: {callout.top_pct:.2}%;",
                                "{callout.label}"
                            }
                        }
                    }
                }
            } else if let Some(oscene) = ortho_scene {
                if oscene.is_empty {
                    div { class: "empty-hint", "No geometry for {oscene.mode.title()}." }
                } else {
                    div { class: "plan-cad-wrap",
                        svg {
                            class: "plan-cad-svg",
                            width: "430",
                            height: "700",
                            view_box: "0 0 430 700",
                            preserve_aspect_ratio: "none",
                            fill: "none",
                            rect { x: "0", y: "0", width: "430", height: "700", fill: "{bg}" }

                            // Ground datum line
                            if let Some(gy) = oscene.ground_y {
                                line {
                                    x1: "16",
                                    y1: "{gy:.1}",
                                    x2: "414",
                                    y2: "{gy:.1}",
                                    stroke: "{beam_stroke}",
                                    stroke_width: "1.6",
                                }
                            }

                            // Vertical GridAxis lines and datum bubbles (1–4)
                            for grid in &oscene.grids {
                                {
                                    let gid = grid.node_id;
                                    let sel = grid.selected;
                                    let stroke_col = if sel { accent } else { grid_stroke };
                                    rsx! {
                                        g {
                                            key: "ogrid-{gid.get()}",
                                            line {
                                                x1: "{grid.x:.1}",
                                                y1: "{grid.y1:.1}",
                                                x2: "{grid.x:.1}",
                                                y2: "{grid.y2:.1}",
                                                stroke: "{stroke_col}",
                                                stroke_width: if sel { "1.3" } else { "0.8" },
                                                stroke_dasharray: "5 3",
                                            }
                                            circle {
                                                cx: "{grid.bubble_x:.1}",
                                                cy: "{grid.bubble_y:.1}",
                                                r: "10",
                                                fill: "{bg}",
                                                stroke: "{stroke_col}",
                                                stroke_width: if sel { "1.6" } else { "1.1" },
                                                onclick: move |evt| {
                                                    evt.stop_propagation();
                                                    select_elem(gid);
                                                },
                                            }
                                        }
                                    }
                                }
                            }

                            // Horizontal Level datum lines
                            for lvl in &oscene.levels {
                                line {
                                    key: "olvl-{lvl.node_id.get()}",
                                    x1: "{lvl.x1:.1}",
                                    y1: "{lvl.y:.1}",
                                    x2: "{lvl.x2:.1}",
                                    y2: "{lvl.y:.1}",
                                    stroke: "{level_stroke}",
                                    stroke_width: "0.9",
                                    stroke_dasharray: "6 3",
                                    opacity: "0.75",
                                }
                            }

                            // Projected / cut X–Z structural & architectural solids
                            for el in &oscene.elements {
                                {
                                    let nid = el.node_id;
                                    let sel = el.selected;
                                    let (fill_c, stroke_c, sw) = if sel {
                                        (accent, "#ffffff", "1.6")
                                    } else if !el.is_cut {
                                        (bg_elem_fill, grid_stroke, "0.7")
                                    } else {
                                        match el.kind {
                                            OrthoElemKind::Slab => (slab_cut_fill, beam_stroke, "1.2"),
                                            OrthoElemKind::Column => (col_fill, "#ffffff", "0.8"),
                                            OrthoElemKind::Beam => (beam_fill, beam_stroke, "1.1"),
                                            OrthoElemKind::Wall => (core_fill, beam_stroke, "1.0"),
                                            OrthoElemKind::Family => (family_fill, beam_stroke, "1.0"),
                                        }
                                    };
                                    rsx! {
                                        rect {
                                            key: "oelem-{nid.get()}",
                                            x: "{el.x:.1}",
                                            y: "{el.y:.1}",
                                            width: "{el.w:.1}",
                                            height: "{el.h:.1}",
                                            fill: "{fill_c}",
                                            stroke: "{stroke_c}",
                                            stroke_width: "{sw}",
                                            onclick: move |evt| {
                                                evt.stop_propagation();
                                                select_elem(nid);
                                            },
                                        }
                                    }
                                }
                            }

                            // Live dimension chains
                            for dim in &oscene.dims {
                                g { key: "{dim.key}",
                                    line {
                                        x1: "{dim.x1:.1}",
                                        y1: "{dim.y1:.1}",
                                        x2: "{dim.x2:.1}",
                                        y2: "{dim.y2:.1}",
                                        stroke: "{dim_stroke}",
                                        stroke_width: "1",
                                    }
                                    for (tidx, tick) in dim.ticks.iter().enumerate() {
                                        line {
                                            key: "{dim.key}-t-{tidx}",
                                            x1: "{tick.x1:.1}",
                                            y1: "{tick.y1:.1}",
                                            x2: "{tick.x2:.1}",
                                            y2: "{tick.y2:.1}",
                                            stroke: "{dim_stroke}",
                                            stroke_width: "1.2",
                                        }
                                    }
                                }
                            }
                        }

                        // Crisp HTML grid bubble labels, level markers, dimensions, and callouts
                        for grid in &oscene.grids {
                            span {
                                key: "oglbl-{grid.node_id.get()}",
                                class: "plan-cad-lbl",
                                style: "left: {grid.label_left_pct:.2}%; top: {grid.label_top_pct:.2}%;",
                                "{grid.label}"
                            }
                        }
                        for lvl in &oscene.levels {
                            span {
                                key: "ollbl-{lvl.node_id.get()}",
                                class: "ortho-level-lbl tabular-nums",
                                style: "left: {lvl.label_left_pct:.2}%; top: {lvl.label_top_pct:.2}%;",
                                "{lvl.label}"
                            }
                        }
                        for dim in &oscene.dims {
                            for (lidx, lbl) in dim.labels.iter().enumerate() {
                                span {
                                    key: "odlbl-{dim.key}-{lidx}",
                                    class: "plan-cad-dim",
                                    style: "left: {lbl.left_pct:.2}%; top: {lbl.top_pct:.2}%;",
                                    "{lbl.text}"
                                }
                            }
                        }
                        for callout in &oscene.callouts {
                            span {
                                key: "oclbl-{callout.node_id.get()}",
                                class: "plan-cad-callout",
                                style: "left: {callout.left_pct:.2}%; top: {callout.top_pct:.2}%;",
                                "{callout.label}"
                            }
                        }
                    }
                }
            }
        }
    }
}

fn rgb_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn render_sheet_primitive(idx: usize, prim: SheetPrimitive, sheet_height_mm: f64) -> Element {
    render_sheet_primitive_inner(idx, prim, sheet_height_mm, true)
}

fn render_opening_thumbnail_svg(key_prefix: &str, prims: &[SheetPrimitive]) -> Element {
    let box_mm = 36.0_f64;
    let vector_prims: Vec<SheetPrimitive> = prims
        .iter()
        .filter(|p| !matches!(p, SheetPrimitive::Text { .. }))
        .cloned()
        .collect();
    rsx! {
        svg {
            key: "{key_prefix}",
            width: "56",
            height: "56",
            view_box: "0 0 36.00 36.00",
            fill: "none",
            style: "display: block; border: 1px solid var(--border-subtle); border-radius: 4px; background: #ffffff;",
            rect {
                x: "0",
                y: "0",
                width: "36.00",
                height: "36.00",
                fill: "#ffffff",
            }
            for (idx, prim) in vector_prims.into_iter().enumerate() {
                {render_sheet_primitive_inner(idx, prim, box_mm, false)}
            }
        }
    }
}

fn render_sheet_primitive_inner(
    idx: usize,
    prim: SheetPrimitive,
    sheet_height_mm: f64,
    clip_left_fold_tick: bool,
) -> Element {
    let layer = prim.layer();
    let style = layer.style();
    let hex = rgb_hex(style.rgb);
    let lw = format!("{:.3}", (style.lineweight_mm * 1.15).max(0.24));
    let dash = style.linetype.svg_dasharray().unwrap_or("");
    let to_y = |y_mm: f64| sheet_height_mm - y_mm;

    match prim {
        SheetPrimitive::Line { a, b, .. } => {
            // Suppress ISO fold tick protruding outside the left sheet margin (`x < 10 mm`).
            if clip_left_fold_tick && (a[0] < 10.0 || b[0] < 10.0) {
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
        SheetPrimitive::RevisionCloud {
            polygon,
            arc_radius_mm,
            ..
        } => {
            if polygon.len() < 3 || !arc_radius_mm.is_finite() || arc_radius_mm <= 0.0 {
                return rsx! {};
            }
            // Mirror aecr_draw::paper::revision_cloud_scallops (CCW 120-deg outward-bulging arcs).
            let mut signed_area2 = 0.0_f64;
            for i in 0..polygon.len() {
                let a = polygon[i];
                let b = polygon[(i + 1) % polygon.len()];
                signed_area2 += a[0] * b[1] - b[0] * a[1];
            }
            let mut pts = polygon;
            if signed_area2 < 0.0 {
                pts.reverse();
            }
            let sqrt3 = 3.0_f64.sqrt();
            let target_chord = 2.0 * arc_radius_mm;
            let mut d = String::new();
            let mut started = false;
            for i in 0..pts.len() {
                let p = pts[i];
                let q = pts[(i + 1) % pts.len()];
                let dx = q[0] - p[0];
                let dy = q[1] - p[1];
                let edge_len = dx.hypot(dy);
                if edge_len <= 1e-9 {
                    continue;
                }
                let n_seg = (edge_len / target_chord).round().max(1.0) as usize;
                let chord = edge_len / (n_seg as f64);
                let radius = chord / sqrt3;
                for k in 0..n_seg {
                    let t0 = (k as f64) / (n_seg as f64);
                    let t1 = ((k + 1) as f64) / (n_seg as f64);
                    let start = [p[0] + dx * t0, p[1] + dy * t0];
                    let end = if k + 1 == n_seg {
                        q
                    } else {
                        [p[0] + dx * t1, p[1] + dy * t1]
                    };
                    if !started {
                        let _ = write!(d, "M {:.2} {:.2}", start[0], to_y(start[1]));
                        started = true;
                    }
                    let _ = write!(
                        d,
                        " A {:.2} {:.2} 0 0 0 {:.2} {:.2}",
                        radius,
                        radius,
                        end[0],
                        to_y(end[1])
                    );
                }
            }
            if !started {
                return rsx! {};
            }
            d.push_str(" Z");
            rsx! {
                path {
                    key: "rc-{idx}",
                    d: "{d}",
                    fill: "rgba(220,38,38,0.06)",
                    stroke: "#dc2626",
                    stroke_width: "0.75",
                    stroke_linejoin: "round",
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
    let font_family = "\"Geist\", sans-serif";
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
        "left: {left_pct:.3}%; top: {top_pct:.3}%; font-family: {font_family}; font-variant-numeric: tabular-nums; font-size: {font_px:.1}px; color: {hex}; transform: {transform};"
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

fn render_civil_sheet_text_overlay(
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
    let left_pct = (pos[0] / sheet_width_mm) * 100.0;
    let top_pct = ((sheet_height_mm - pos[1]) / sheet_height_mm) * 100.0;
    let px_per_mm = 636.0 / sheet_height_mm;
    let font_px = (height_mm * px_per_mm * 1.05).clamp(6.8, 15.0);
    let translate_x = match align {
        TextAlign::Left => "0%",
        TextAlign::Center => "-50%",
        TextAlign::Right => "-100%",
    };
    let inline_style = format!(
        "left: {left_pct:.3}%; top: {top_pct:.3}%; font-family: \"Geist\", sans-serif; font-variant-numeric: tabular-nums; font-size: {font_px:.1}px; color: {hex}; transform: translate({translate_x}, -72%);"
    );
    rsx! {
        span {
            key: "ctxt-{idx}",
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
    let boq_rev_seq = use_hook(|| Arc::new(AtomicU64::new(0)));
    let boq_filter_cache = use_hook(|| Arc::new(Mutex::new(ColumnarFilterCache::new())));

    let boq_key = use_memo(move || {
        let app = state.read();
        let meta = app.boq.as_ref().map(|doc| {
            (
                doc.lines.len(),
                doc.total_minor,
                doc.region.as_str().to_owned(),
                doc.currency.0.clone(),
            )
        });
        (app.geometry_revision, meta)
    });

    let boq_rev_seq_clone = Arc::clone(&boq_rev_seq);
    let boq_dataset = use_memo(move || -> Arc<BoqDataset> {
        let _key = boq_key.read();
        let revision = boq_rev_seq_clone.fetch_add(1, Ordering::Relaxed) + 1;
        let app = state.peek();
        let bbs = compile_pavilion_bbs(&app).ok();
        let (total_label, line_count, region_code, currency_code, lines, currency) = match &app.boq
        {
            Some(doc) => (
                format!(
                    "{} {}",
                    doc.currency.0,
                    format_with_commas(&doc.total_formatted())
                ),
                doc.lines.len(),
                doc.region.as_str().to_owned(),
                doc.currency.0.clone(),
                doc.lines.clone(),
                Some(doc.currency.clone()),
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
        let mut index = ColumnarTextIndex::with_capacity(lines.len(), lines.len() * 48);
        for line in &lines {
            index.push_row_fields([
                line.section_label.as_str(),
                line.rate_code.as_str(),
                line.description.as_str(),
            ]);
        }
        Arc::new(BoqDataset {
            revision,
            total_label,
            line_count,
            region_code,
            currency_code,
            lines,
            currency,
            bbs,
            index,
        })
    });

    let boq_cache_clone = Arc::clone(&boq_filter_cache);
    let filtered_indices = use_memo(move || -> Arc<[usize]> {
        let ds = Arc::clone(&*boq_dataset.read());
        let query = search_query.read();
        match boq_cache_clone.lock() {
            Ok(mut cache) => cache.filter(&ds.index, ds.revision, &query),
            Err(_) => Arc::from([]),
        }
    });

    let (variation_delta_label, pending_groups) = {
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
        (delta_label, pending)
    };

    let ds = Arc::clone(&*boq_dataset.read());
    let total_label = ds.total_label.as_str();
    let line_count = ds.line_count;
    let region_code = ds.region_code.as_str();
    let currency_code = ds.currency_code.as_str();
    let currency = ds.currency.clone();
    let bbs = ds.bbs.as_ref();

    let query = search_query.read().clone();
    let matched_indices = filtered_indices.read().clone();
    let filtered_count = matched_indices.len();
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
    let visible_slice = matched_indices
        .get(slice.start_row..slice.end_row)
        .unwrap_or(&[]);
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
                                    for &row_idx in visible_slice {
                                        if let Some(line) = ds.lines.get(row_idx) {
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
                    if let Some(schedule) = bbs {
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
                                        for line in &schedule.lines {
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

/// Full-canvas Code Audit view with 3 KPI cards, Tier 1 & Tier 2 verification table, and
/// buildingSMART IDS 1.0 visual compliance audit runner.
#[component]
pub fn CodeAuditView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let ((pass, fail, stale), records, has_tier2, audit_mode, ids_audit, multiphysics_report) = {
        let app = state.read();
        let recs: Vec<_> = app.verification.records().values().cloned().collect();
        (
            app.verification_summary(),
            recs,
            app.last_tier2_report.is_some(),
            app.code_audit_mode,
            app.ids_audit.clone(),
            app.multiphysics_report.clone(),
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
                    div { class: "segmented-group",
                        for mode in CodeAuditMode::ALL {
                            {
                                let btn_cls = if mode == audit_mode {
                                    "seg-btn seg-btn-active"
                                } else {
                                    "seg-btn"
                                };
                                rsx! {
                                    button {
                                        key: "audit-mode-{mode.label()}",
                                        class: "{btn_cls}",
                                        r#type: "button",
                                        onclick: move |_| {
                                            state.write().set_code_audit_mode(mode);
                                        },
                                        "{mode.label()}"
                                    }
                                }
                            }
                        }
                    }
                    button {
                        class: "btn",
                        r#type: "button",
                        onclick: move |_| {
                            let Some(path) = pick_open_ids_path() else {
                                return;
                            };
                            match std::fs::read(&path) {
                                Ok(bytes) => {
                                    let source_name = path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("audit.ids")
                                        .to_owned();
                                    let mut app = state.write();
                                    if let Err(err) = app.run_ids_audit_bytes(&source_name, &bytes) {
                                        app.status_message = format!("IDS audit error: {err}");
                                    }
                                    sync_bridge(&bridge.read(), &app);
                                }
                                Err(err) => {
                                    state.write().status_message =
                                        format!("IDS read error: {err}");
                                }
                            }
                        },
                        "Load .ids"
                    }
                    if audit_mode == CodeAuditMode::PhysicsAndCode {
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
                    } else {
                        {
                            let all_failing = ids_audit
                                .as_ref()
                                .map(|a| a.all_failing_node_ids.clone())
                                .unwrap_or_default();
                            let has_failing = !all_failing.is_empty();
                            rsx! {
                                button {
                                    class: "btn btn-active",
                                    disabled: !has_failing,
                                    r#type: "button",
                                    onclick: move |_| {
                                        let mut app = state.write();
                                        app.select_and_isolate_ids_nodes(&all_failing, true);
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    "Isolate All Failing in 3D"
                                }
                                button {
                                    class: "btn",
                                    r#type: "button",
                                    onclick: move |_| {
                                        let mut app = state.write();
                                        app.show_all();
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    "Show All"
                                }
                            }
                        }
                    }
                }
            }

            if audit_mode == CodeAuditMode::PhysicsAndCode {
                div { class: "kpi-grid kpi-grid-3 audit-kpi-grid",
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

                if let Some(mp) = multiphysics_report.as_ref() {
                    {
                        let mp_badge_cls = if mp.passed {
                            "pill-badge badge-success"
                        } else {
                            "pill-badge badge-danger"
                        };
                        let mp_badge_lbl = if mp.passed { "PASS" } else { "FAIL" };
                        let mp_struct_line = format!(
                            "Seismic Vb {:.1} kN (meff {:.0}%) · Pushover {:.1} kN (μ {:.2}) · Fdn D/C {:.2} ({})",
                            mp.seismic_base_shear_kn,
                            mp.seismic_effective_mass_ratio * 100.0,
                            mp.pushover_peak_base_shear_kn,
                            mp.pushover_ductility_demand,
                            mp.max_foundation_utilization,
                            mp.foundations_checked,
                        );
                        let mp_env_line = format!(
                            "ISO 52016-1 Heat {:.0} / Cool {:.0} kWh · sDA {:.0}% / ASE {:.0}% · RT60 {:.2} s / STI {:.2}",
                            mp.annual_heating_kwh,
                            mp.annual_cooling_kwh,
                            mp.daylight_sda_percent,
                            mp.daylight_ase_percent,
                            mp.mid_freq_rt60_s,
                            mp.min_sti,
                        );
                        rsx! {
                            div { class: "studio-card audit-telemetry-card",
                                div { class: "card-header",
                                    span { class: "card-title", "Multiphysics Telemetry (Seismic · Energy · Daylight · Acoustics)" }
                                    span { class: "{mp_badge_cls}", "{mp_badge_lbl}" }
                                }
                                div { class: "card-body audit-telemetry-body",
                                    div { class: "plan-sheet-meta audit-telemetry-meta",
                                        span { class: "field-value-mono tabular-nums audit-nowrap", "{mp_struct_line}" }
                                        span { class: "field-label tabular-nums audit-nowrap", "{mp_env_line}" }
                                    }
                                }
                            }
                        }
                    }
                }

                div { class: "studio-card table-card audit-registry-card",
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
            } else {
                {
                    let total_specs = ids_audit.as_ref().map_or(0, |a| a.total_specs);
                    let passing_specs = ids_audit.as_ref().map_or(0, |a| a.passing_specs);
                    let failing_specs = ids_audit.as_ref().map_or(0, |a| a.failing_specs);
                    let failing_elements = ids_audit
                        .as_ref()
                        .map_or(0, |a| a.all_failing_node_ids.len());
                    let source_label = ids_audit
                        .as_ref()
                        .map(|a| a.source_name.clone())
                        .unwrap_or_else(|| "No .ids file loaded".to_owned());
                    let spec_rows = ids_audit
                        .as_ref()
                        .map(|a| a.specs.clone())
                        .unwrap_or_default();
                    let failure_rows = ids_audit
                        .as_ref()
                        .map(|a| a.failures.clone())
                        .unwrap_or_default();
                    rsx! {
                        div { class: "kpi-grid kpi-grid-4",
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Total Specs" }
                                span { class: "kpi-value tabular-nums", "{total_specs}" }
                                span { class: "kpi-meta", "{source_label}" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Passing Specs" }
                                span { class: "kpi-value kpi-value-success tabular-nums", "{passing_specs}" }
                                span { class: "kpi-meta", "IDS 1.0 compliant" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Failing Specs" }
                                span { class: "kpi-value kpi-value-danger tabular-nums", "{failing_specs}" }
                                span { class: "kpi-meta", "Requires model remediation" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Failing Elements" }
                                span { class: "kpi-value kpi-value-warning tabular-nums", "{failing_elements}" }
                                span { class: "kpi-meta", "Click row to isolate in 3D" }
                            }
                        }

                        if ids_audit.is_none() {
                            div { class: "studio-card ids-empty-card",
                                span { class: "card-title", "buildingSMART IDS 1.0 Visual Audit Runner" }
                                span { class: "view-subtitle",
                                    "Click 'Load .ids' or drag-and-drop an IDS 1.0 XML specification onto the window to validate the live IFC4.3 export."
                                }
                            }
                        } else {
                            div { class: "studio-card table-card",
                                div { class: "card-header",
                                    span { class: "card-title", "IDS 1.0 Specifications" }
                                    span { class: "pill-badge badge-muted tabular-nums", "{total_specs} specs" }
                                }
                                div { class: "card-scroll",
                                    table { class: "studio-table",
                                        thead {
                                            tr {
                                                th { "Specification" }
                                                th { "Status" }
                                                th { class: "num-col", "Applicable" }
                                                th { class: "num-col", "Passed" }
                                                th { class: "num-col", "Failed" }
                                                th { "3D Isolate" }
                                            }
                                        }
                                        tbody {
                                            for (idx, spec) in spec_rows.into_iter().enumerate() {
                                                {
                                                    let badge = if spec.passed { "badge-success" } else { "badge-danger" };
                                                    let status_txt = if spec.passed { "PASS" } else { "FAIL" };
                                                    let spec_nodes = spec.failing_node_ids;
                                                    let can_isolate = !spec_nodes.is_empty();
                                                    rsx! {
                                                        tr { key: "ids-spec-{idx}",
                                                            td { "{spec.name}" }
                                                            td { span { class: "pill-badge {badge}", "{status_txt}" } }
                                                            td { class: "num-col tabular-nums", "{spec.applicable_count}" }
                                                            td { class: "num-col tabular-nums", "{spec.passed_count}" }
                                                            td { class: "num-col tabular-nums", "{spec.failed_count}" }
                                                            td {
                                                                if can_isolate {
                                                                    button {
                                                                        class: "btn timeliner-step-btn",
                                                                        r#type: "button",
                                                                        onclick: move |_| {
                                                                            let mut app = state.write();
                                                                            app.select_and_isolate_ids_nodes(&spec_nodes, true);
                                                                            sync_bridge(&bridge.read(), &app);
                                                                        },
                                                                        "Isolate"
                                                                    }
                                                                } else {
                                                                    span { class: "field-value-mono", "-" }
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

                            div { class: "studio-card table-card audit-registry-card",
                                div { class: "card-header",
                                    span { class: "card-title", "Per-Facet Failures (Click to Isolate in 3D)" }
                                    span { class: "pill-badge badge-danger tabular-nums", "{failure_rows.len()} findings" }
                                }
                                div { class: "card-scroll",
                                    table { class: "studio-table",
                                        thead {
                                            tr {
                                                th { "Specification" }
                                                th { "STEP / Type" }
                                                th { "PIG Element" }
                                                th { "Facet" }
                                                th { "Reason" }
                                            }
                                        }
                                        tbody {
                                            for (idx, failure) in failure_rows.into_iter().enumerate() {
                                                {
                                                    let step_label = match (failure.entity_id, failure.entity_type.as_deref()) {
                                                        (Some(eid), Some(ty)) => format!("#{eid} {ty}"),
                                                        (Some(eid), None) => format!("#{eid}"),
                                                        (None, Some(ty)) => ty.to_owned(),
                                                        (None, None) => "Document".to_owned(),
                                                    };
                                                    let elem_label = failure
                                                        .element_name
                                                        .clone()
                                                        .unwrap_or_else(|| "-".to_owned());
                                                    let target_nid = failure.node_id;
                                                    let row_cls = if target_nid.is_some() {
                                                        "ids-failure-row"
                                                    } else {
                                                        ""
                                                    };
                                                    rsx! {
                                                        tr {
                                                            key: "ids-fail-{idx}",
                                                            class: "{row_cls}",
                                                            onclick: move |_| {
                                                                if let Some(nid) = target_nid {
                                                                    let mut app = state.write();
                                                                    app.select_and_isolate_ids_nodes(&[nid], true);
                                                                    sync_bridge(&bridge.read(), &app);
                                                                }
                                                            },
                                                            td { "{failure.spec_name}" }
                                                            td { class: "field-value-mono", "{step_label}" }
                                                            td { "{elem_label}" }
                                                            td { span { class: "pill-badge badge-warning", "{failure.facet_kind}" } }
                                                            td { "{failure.reason}" }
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

/// Split studio view pairing the live 3D diff viewport with the docked AI Assistant card.
#[component]
pub fn AiDiffView() -> Element {
    rsx! {
        div { class: "studio-split-view",
            div { class: "split-left",
                Viewport { compact: true }
            }
            div { class: "split-right",
                section { class: "studio-card full-height-card assistant-docked-card",
                    AssistantDrawer { docked: true }
                }
            }
        }
    }
}

/// ISO 19650 Common Data Environment lifecycle stepper, promotion gate checklist, and borrow locks.
#[component]
pub fn SyncCdeView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (cde_state, gate_decision, workset_rows, borrow_queue, conflicts, active_branch) = {
        let app = state.read();
        let st = app.cde.state();
        let decision = match st {
            CdeState::WorkInProgress => Some(app.check_cde_promotion(CdeState::Shared)),
            CdeState::Shared => Some(app.check_cde_promotion(CdeState::Published)),
            CdeState::Published | CdeState::Archived => None,
        };
        let ws_rows: Vec<(String, String, NodeId, String, Option<String>)> = app
            .workset_descriptors
            .iter()
            .map(|desc| {
                let owner = app
                    .workset_registry
                    .owner_of(desc.node_id)
                    .map(|a| a.as_str().to_owned());
                (
                    desc.name.clone(),
                    desc.discipline.clone(),
                    desc.node_id,
                    desc.element_label.clone(),
                    owner,
                )
            })
            .collect();
        let queue = app.workset_registry.pending_requests().to_vec();
        let conflicts = app.merge_conflicts.clone();
        let active_branch = app.active_branch.clone();
        (st, decision, ws_rows, queue, conflicts, active_branch)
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
    let active_conflict_count = conflicts.iter().filter(|c| c.resolved.is_none()).count();
    let leased_count = workset_rows.iter().filter(|r| r.4.is_some()).count();
    let queue_count = borrow_queue.len();

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "Sync & ISO 19650 CDE" }
                    span { class: "view-subtitle tabular-nums",
                        "Container lifecycle gates, {leased_count} active workset lease(s), {queue_count} borrow request(s), {active_conflict_count} active merge conflict(s)"
                    }
                }
                span { class: "pill-badge badge-accent tabular-nums",
                    "Branch: {active_branch}"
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

            div { class: "worksharing-grid",
                // Left column: Multi-discipline Workset Leases & Borrow Queue
                div { class: "studio-card worksharing-card",
                    div { class: "card-header",
                        span { class: "card-title", "Workset Leases & Borrow Queue" }
                        span { class: "pill-badge badge-accent tabular-nums",
                            "{leased_count} LEASED · {queue_count} QUEUED"
                        }
                    }
                    div { class: "card-body worksharing-body",
                        table { class: "dock-table workset-table",
                            thead {
                                tr {
                                    th { "Workset" }
                                    th { "Owner" }
                                    th { "Actions" }
                                }
                            }
                            tbody {
                                for (ws_name, ws_disc, ws_node, ws_elem, owner_opt) in workset_rows {
                                    {
                                        let is_leased = owner_opt.is_some();
                                        let owner_label = owner_opt
                                            .clone()
                                            .unwrap_or_else(|| "Available".to_owned());
                                        let ws_name_req = ws_name.clone();
                                        rsx! {
                                            tr { key: "ws-{ws_node.get()}",
                                                td {
                                                    div { class: "workset-name-cell",
                                                        span { class: "workset-name", "{ws_name}" }
                                                        span { class: "workset-meta tabular-nums", "{ws_disc} · {ws_elem}" }
                                                    }
                                                }
                                                td {
                                                    span {
                                                        class: if is_leased {
                                                            "pill-badge badge-warning"
                                                        } else {
                                                            "pill-badge badge-success"
                                                        },
                                                        "{owner_label}"
                                                    }
                                                }
                                                td {
                                                    div { class: "workset-actions-cell",
                                                        button {
                                                            class: "btn workset-btn",
                                                            onclick: move |_| {
                                                                let mut app = state.write();
                                                                let reason = format!(
                                                                    "Coordinate edit on {ws_name_req}"
                                                                );
                                                                if let Err(err) =
                                                                    app.request_workset_borrow(ws_node, &reason)
                                                                {
                                                                    app.status_message =
                                                                        format!("Borrow error: {err}");
                                                                }
                                                            },
                                                            if is_leased { "Request Borrow" } else { "Acquire" }
                                                        }
                                                        if is_leased {
                                                            button {
                                                                class: "btn workset-btn workset-btn-danger",
                                                                onclick: move |_| {
                                                                    let mut app = state.write();
                                                                    if let Err(err) = app.force_relinquish_workset(
                                                                        ws_node,
                                                                        "Admin release from Sync & CDE",
                                                                    ) {
                                                                        app.status_message =
                                                                            format!("Relinquish error: {err}");
                                                                    }
                                                                },
                                                                "Force Relinquish"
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

                        div { class: "borrow-queue-section",
                            div { class: "borrow-queue-hdr",
                                span { class: "field-label", "PENDING BORROW QUEUE" }
                                span { class: "field-label tabular-nums", "{queue_count} active" }
                            }
                            if borrow_queue.is_empty() {
                                div { class: "empty-hint", "No pending borrow requests." }
                            } else {
                                for req in borrow_queue {
                                    {
                                        let req_actor = req.requester.clone();
                                        let req_node = req.node_id;
                                        let req_name = req.requester.as_str().to_owned();
                                        let req_id = format!("{req_name}:{}", req_node.get());
                                        rsx! {
                                            div {
                                                key: "bq-{req_node.get()}-{req_name}",
                                                class: "borrow-queue-row",
                                                div { class: "borrow-queue-info",
                                                    span { class: "borrow-queue-title tabular-nums",
                                                        "{req_name} → Node #{req_node.get()}"
                                                    }
                                                    span { class: "borrow-queue-reason", "{req.reason}" }
                                                }
                                                div { class: "borrow-queue-actions",
                                                    button {
                                                        class: "btn btn-active workset-btn",
                                                        onclick: move |_| {
                                                            let mut app = state.write();
                                                            if let Err(err) = app.grant_workset_borrow(
                                                                &req_actor,
                                                                req_node,
                                                            ) {
                                                                app.status_message =
                                                                    format!("Grant error: {err}");
                                                            }
                                                            sync_bridge(&bridge.read(), &app);
                                                        },
                                                        "Grant"
                                                    }
                                                    button {
                                                        class: "btn workset-btn workset-btn-danger",
                                                        onclick: move |_| {
                                                            let mut app = state.write();
                                                            if let Err(err) =
                                                                app.deny_borrow_request(&req_id)
                                                            {
                                                                app.status_message =
                                                                    format!("Deny error: {err}");
                                                            }
                                                            sync_bridge(&bridge.read(), &app);
                                                        },
                                                        "Deny"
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

                // Right column: Deterministic 3D Merge Conflict Resolution
                div { class: "studio-card worksharing-card",
                    div { class: "card-header",
                        span { class: "card-title", "3D Branch Merge Conflicts" }
                        span {
                            class: if active_conflict_count == 0 {
                                "pill-badge badge-success tabular-nums"
                            } else {
                                "pill-badge badge-danger tabular-nums"
                            },
                            if active_conflict_count == 0 {
                                "0 CONFLICTS"
                            } else {
                                "{active_conflict_count} CONFLICT"
                            }
                        }
                    }
                    div { class: "card-body worksharing-body",
                        if conflicts.is_empty() {
                            div { class: "empty-hint", "Local and remote branches merged cleanly." }
                        } else {
                            for conflict in conflicts {
                                {
                                    let cid = conflict.entry.node_id;
                                    let local_hash_short = conflict
                                        .entry
                                        .local_hash
                                        .map(|h| format!("{h}"))
                                        .unwrap_or_else(|| "absent".to_owned());
                                    let remote_hash_short = conflict
                                        .entry
                                        .remote_hash
                                        .map(|h| format!("{h}"))
                                        .unwrap_or_else(|| "absent".to_owned());
                                    let local_h = local_hash_short
                                        .chars()
                                        .take(10)
                                        .collect::<String>();
                                    let remote_h = remote_hash_short
                                        .chars()
                                        .take(10)
                                        .collect::<String>();
                                    let resolved = conflict.resolved;
                                    let is_ri = matches!(
                                        conflict.entry.kind,
                                        ConflictKind::ReferentialIntegrity { .. }
                                    );
                                    rsx! {
                                        div {
                                            key: "mc-{cid.get()}",
                                            class: "merge-conflict-card",
                                            div { class: "merge-conflict-top",
                                                div { class: "merge-conflict-title-col",
                                                    span { class: "merge-conflict-name tabular-nums",
                                                        "{conflict.element_name} (#{cid.get()})"
                                                    }
                                                    span { class: "workset-meta", "{conflict.parameter_label}" }
                                                }
                                                div { class: "merge-conflict-badges",
                                                    if is_ri {
                                                        span { class: "pill-badge badge-warning",
                                                            "ReferentialIntegrity"
                                                        }
                                                    }
                                                    if let Some(res) = resolved {
                                                        span { class: "pill-badge badge-success",
                                                            match res {
                                                                ConflictResolution::KeepLocal => "KEPT LOCAL",
                                                                ConflictResolution::AcceptRemote => "ACCEPTED REMOTE",
                                                            }
                                                        }
                                                    } else {
                                                        span { class: "pill-badge badge-danger", "UNRESOLVED" }
                                                    }
                                                }
                                            }
                                            div { class: "merge-diff-grid",
                                                div { class: "merge-diff-pane",
                                                    span { class: "merge-diff-side", "LOCAL · {conflict.local_actor}" }
                                                    span { class: "merge-diff-val tabular-nums", "{conflict.local_value}" }
                                                    span { class: "field-value-mono merge-diff-hash", "{local_h}" }
                                                }
                                                div { class: "merge-diff-pane merge-diff-remote",
                                                    span { class: "merge-diff-side", "REMOTE · {conflict.remote_actor}" }
                                                    span { class: "merge-diff-val tabular-nums", "{conflict.remote_value}" }
                                                    span { class: "field-value-mono merge-diff-hash", "{remote_h}" }
                                                }
                                            }
                                            div { class: "merge-conflict-actions",
                                                button {
                                                    class: "btn workset-btn",
                                                    disabled: resolved.is_some(),
                                                    onclick: move |_| {
                                                        let mut app = state.write();
                                                        if let Err(err) = app.resolve_merge_conflict(
                                                            cid,
                                                            ConflictResolution::KeepLocal,
                                                        ) {
                                                            app.status_message =
                                                                format!("Merge resolve error: {err}");
                                                        }
                                                        sync_bridge(&bridge.read(), &app);
                                                    },
                                                    "Keep Local"
                                                }
                                                button {
                                                    class: "btn btn-active workset-btn",
                                                    disabled: resolved.is_some(),
                                                    onclick: move |_| {
                                                        let mut app = state.write();
                                                        if let Err(err) = app.resolve_merge_conflict(
                                                            cid,
                                                            ConflictResolution::AcceptRemote,
                                                        ) {
                                                            app.status_message =
                                                                format!("Merge resolve error: {err}");
                                                        }
                                                        sync_bridge(&bridge.read(), &app);
                                                    },
                                                    "Accept Remote"
                                                }
                                                button {
                                                    class: "btn workset-btn",
                                                    onclick: move |_| {
                                                        let mut app = state.write();
                                                        app.focus_node_in_3d(cid);
                                                        sync_bridge(&bridge.read(), &app);
                                                    },
                                                    "Focus in 3D"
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

    let (
        links,
        clashes,
        active_n,
        reviewed_n,
        approved_n,
        resolved_n,
        active_clash,
        active_clash_label,
        active_clash_badge_cls,
        active_clash_callout_cls,
        active_clash_callout,
        graph_snapshot,
    ) = {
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
        let focused = app.active_clash().cloned();
        let (badge_lbl, badge_cls, callout_cls, callout_txt) = if let Some(ref rec) = focused {
            let status_upper = match rec.status {
                ClashStatus::Active => "ACTIVE",
                ClashStatus::Reviewed => "REVIEWED",
                ClashStatus::Approved => "APPROVED",
                ClashStatus::Resolved => "RESOLVED",
            };
            let (b_cls, c_cls) = match rec.status {
                ClashStatus::Active => ("badge-danger", "clash-callout-pill"),
                ClashStatus::Reviewed => ("badge-warning", "clash-callout-pill callout-reviewed"),
                ClashStatus::Approved => ("badge-accent", "clash-callout-pill callout-approved"),
                ClashStatus::Resolved => ("badge-success", "clash-callout-pill callout-resolved"),
            };
            let grid_lvl = format_grid_level_in_graph(app.bus.graph(), rec.clash_point);
            let clearance = format_clash_clearance(rec.kind);
            (
                format!("{} {status_upper}", rec.id),
                b_cls,
                c_cls,
                format!("{} · {grid_lvl} · {clearance}", rec.id),
            )
        } else {
            (
                "0 ACTIVE".to_owned(),
                "badge-success",
                "clash-callout-pill",
                String::new(),
            )
        };
        let grid_levels: Vec<String> = all
            .iter()
            .map(|c| format_grid_level_in_graph(app.bus.graph(), c.clash_point))
            .collect();
        (
            app.linked_models.clone(),
            all.to_vec(),
            active,
            reviewed,
            approved,
            resolved,
            focused,
            badge_lbl,
            badge_cls,
            callout_cls,
            callout_txt,
            grid_levels,
        )
    };

    let link_count = links.len();
    let total_clashes = clashes.len();
    let selected_clash_id = active_clash.as_ref().map(|c| c.id.clone());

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
                        span { class: "pill-badge {active_clash_badge_cls}", "{active_clash_label}" }
                    }
                    div { class: "clash-vp-stage",
                        Viewport { compact: true }
                        if !active_clash_callout.is_empty() {
                            div { class: "{active_clash_callout_cls} tabular-nums",
                                "{active_clash_callout}"
                            }
                        }
                        if active_clash.is_some() {
                            div { class: "clash-pair-legend",
                                span { class: "clash-pair-dot clash-pair-a" }
                                span { "Element A" }
                                span { class: "clash-pair-dot clash-pair-b" }
                                span { "Element B" }
                            }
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
                                        let elem_count = link.elements.len();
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
                                for (row_idx, rec) in clashes.into_iter().enumerate() {
                                    {
                                        let (elem_a, elem_b) =
                                            resolve_clash_element_names(&links, &rec);
                                        let grid_level = graph_snapshot
                                            .get(row_idx)
                                            .cloned()
                                            .unwrap_or_else(|| format_grid_level(rec.clash_point));
                                        let clearance_label = format_clash_clearance(rec.kind);
                                        let status_badge = match rec.status {
                                            ClashStatus::Active => "badge-danger",
                                            ClashStatus::Reviewed => "badge-warning",
                                            ClashStatus::Approved => "badge-accent",
                                            ClashStatus::Resolved => "badge-success",
                                        };
                                        let is_selected = selected_clash_id
                                            .as_deref()
                                            .is_some_and(|sid| sid == rec.id);
                                        let row_cls = if is_selected {
                                            "clash-row clash-row-selected"
                                        } else {
                                            "clash-row"
                                        };
                                        let id_focus = rec.id.clone();
                                        let id_review = rec.id.clone();
                                        let id_approve = rec.id.clone();
                                        let is_reviewed = rec.status == ClashStatus::Reviewed;
                                        let is_approved = rec.status == ClashStatus::Approved;
                                        rsx! {
                                            tr {
                                                key: "{rec.id}",
                                                class: "{row_cls}",
                                                onclick: move |_| {
                                                    let mut app = state.write();
                                                    if let Err(err) = app.select_and_focus_clash(&id_focus) {
                                                        app.status_message = format!("Clash focus error: {err}");
                                                    }
                                                    sync_bridge(&bridge.read(), &app);
                                                },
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
                                                            onclick: move |evt| {
                                                                evt.stop_propagation();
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
                                                            onclick: move |evt| {
                                                                evt.stop_propagation();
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
                                            td { class: "merkle-hash tabular-nums", "{short_hash}" }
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
        div { class: "studio-card audit-beam-card",
            div { class: "card-header",
                span { class: "card-title", "Structural Beam Diagram · BM-01 Primary Roof Beam" }
                span { class: "pill-badge badge-success tabular-nums", "UTIL 72% · PASS" }
            }
            div { class: "card-body audit-beam-body",
                div { class: "plan-sheet-meta audit-beam-meta",
                    span { class: "field-value-mono tabular-nums audit-nowrap", "L = 6.00 m · w = 18.0 kN/m" }
                    span { class: "field-label tabular-nums audit-nowrap", "Vmax = ±54.0 kN (wL/2) · Mmax = 81.0 kN·m (wL²/8)" }
                }
                svg {
                    class: "audit-beam-svg",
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
        div { class: "kpi-grid kpi-grid-2 audit-telemetry-strip",
            div { class: "studio-card audit-telemetry-card",
                div { class: "card-header",
                    span { class: "card-title", "MEP HVAC Supply Duct Tree (mepr 0.2)" }
                    span { class: "{duct_badge_class}", "{duct_badge_text}" }
                }
                div { class: "card-body audit-telemetry-body",
                    div { class: "plan-sheet-meta audit-telemetry-meta",
                        span { class: "field-value-mono tabular-nums audit-nowrap",
                            "Total Airflow {airflow_label} · ΔP {dp_label} · Fan {fan_label}"
                        }
                        span { class: "field-label tabular-nums audit-nowrap",
                            "AHU Main -> North / South / Atrium ({sections_label})"
                        }
                    }
                }
            }
            div { class: "studio-card audit-telemetry-card",
                div { class: "card-header",
                    span { class: "card-title", "Electrical Distribution SLD (electr 0.2)" }
                    span { class: "pill-badge badge-success", "IEC 60617 SLD Ready" }
                }
                div { class: "card-body audit-telemetry-body",
                    div { class: "plan-sheet-meta audit-telemetry-meta",
                        span { class: "field-value-mono tabular-nums audit-nowrap",
                            "11 / 0.4 kV · 500 kVA Dyn11 · 4 Buses"
                        }
                        span { class: "field-label audit-nowrap",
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

fn format_clash_clearance(kind: ClashKind) -> String {
    match kind {
        ClashKind::Hard { penetration_m } => {
            format!("-{:.0} mm", penetration_m * 1000.0)
        }
        ClashKind::Clearance {
            distance_m,
            required_clearance_m,
        } => {
            let shortfall_mm = ((required_clearance_m - distance_m) * 1000.0).max(0.0);
            format!("-{shortfall_mm:.0} mm")
        }
        ClashKind::Duplicate => "0 mm".to_owned(),
    }
}

#[allow(dead_code)]
fn project_clash_reticle_pct(
    camera: &OrbitCamera,
    origin_shift_m: [f64; 3],
    point: [f64; 3],
    vp_w: u32,
    vp_h: u32,
) -> Option<(f64, f64)> {
    let wf = f64::from(vp_w.max(1));
    let hf = f64::from(vp_h.max(1));
    let vp = camera.view_proj_f32(wf / hf, origin_shift_m).ok()?;
    let sx = (point[0] - origin_shift_m[0]) as f32;
    let sy = (point[1] - origin_shift_m[1]) as f32;
    let sz = (point[2] - origin_shift_m[2]) as f32;
    let cx = vp[0][0] * sx + vp[1][0] * sy + vp[2][0] * sz + vp[3][0];
    let cy = vp[0][1] * sx + vp[1][1] * sy + vp[2][1] * sz + vp[3][1];
    let cz = vp[0][2] * sx + vp[1][2] * sy + vp[2][2] * sz + vp[3][2];
    let cw = vp[0][3] * sx + vp[1][3] * sy + vp[2][3] * sz + vp[3][3];
    if cw <= 1e-4 || cz < 0.0 || cz > cw {
        return None;
    }
    let left_pct = f64::from(cx / cw * 0.5 + 0.5) * 100.0;
    let top_pct = f64::from(0.5 - cy / cw * 0.5) * 100.0;
    (left_pct.is_finite()
        && top_pct.is_finite()
        && (3.0..=97.0).contains(&left_pct)
        && (5.0..=95.0).contains(&top_pct))
    .then_some((left_pct, top_pct))
}

fn format_grid_level_in_graph(graph: &PigGraph, pt: [f64; 3]) -> String {
    let mut best_x: Option<(f64, String)> = None;
    let mut best_y: Option<(f64, String)> = None;
    let mut levels: Vec<(f64, String)> = Vec::new();

    for node in graph.nodes().values() {
        match &node.payload {
            NodePayload::GridAxis { start, end, label } => {
                let dx = (end[0] - start[0]).abs();
                let dy = (end[1] - start[1]).abs();
                if dy > dx * 2.0 {
                    let gx = 0.5 * (start[0] + end[0]);
                    let dist = (pt[0] - gx).abs();
                    if best_x.as_ref().is_none_or(|(d, _)| dist < *d) {
                        best_x = Some((dist, label.clone()));
                    }
                } else if dx > dy * 2.0 {
                    let gy = 0.5 * (start[1] + end[1]);
                    let dist = (pt[1] - gy).abs();
                    if best_y.as_ref().is_none_or(|(d, _)| dist < *d) {
                        best_y = Some((dist, label.clone()));
                    }
                }
            }
            NodePayload::Level { elevation_m, name } if elevation_m.is_finite() => {
                levels.push((*elevation_m, name.clone()));
            }
            _ => {}
        }
    }

    levels.sort_by(|a, b| a.0.total_cmp(&b.0));
    let lvl = levels
        .iter()
        .rev()
        .find(|(elev, _)| *elev <= pt[2] + 0.4)
        .or_else(|| levels.first())
        .map_or_else(
            || {
                if pt[2] < 3.4 {
                    "Level 01".to_owned()
                } else if pt[2] < 7.0 {
                    "Level 02".to_owned()
                } else if pt[2] < 10.6 {
                    "Level 03".to_owned()
                } else {
                    "Roof".to_owned()
                }
            },
            |(_, n)| n.clone(),
        );

    match (best_x, best_y) {
        (Some((_, gx)), Some((_, gy))) => format!("Grid {gx}-{gy} · {lvl}"),
        _ => format!("({:.1}, {:.1}) · {lvl}", pt[0], pt[1]),
    }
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

struct ScheduleDataset {
    revision: u64,
    rows: Vec<ScheduleRowSpec>,
    structural_count: usize,
    index: ColumnarTextIndex,
}

impl PartialEq for ScheduleDataset {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
    }
}

fn collect_schedule_rows(app: &AppState) -> Vec<ScheduleRowSpec> {
    let mut rows = Vec::new();
    for node in app.bus.graph().nodes().values() {
        let (width_mm, depth_mm, length_m, z_m) = match &node.payload {
            NodePayload::BoxSolid { origin, size } => {
                if size[2] > size[0].max(size[1]) {
                    (
                        Some((size[0] * 1000.0).round() as i64),
                        Some((size[1] * 1000.0).round() as i64),
                        size[2],
                        origin[2],
                    )
                } else if size[0] >= size[1] {
                    (
                        Some((size[1] * 1000.0).round() as i64),
                        Some((size[2] * 1000.0).round() as i64),
                        size[0],
                        origin[2],
                    )
                } else {
                    (
                        Some((size[0] * 1000.0).round() as i64),
                        Some((size[2] * 1000.0).round() as i64),
                        size[1],
                        origin[2],
                    )
                }
            }
            NodePayload::CylinderSolid {
                origin,
                radius,
                height,
                ..
            } => (
                Some((radius * 2000.0).round() as i64),
                Some((height * 1000.0).round() as i64),
                *height,
                origin[2],
            ),
            NodePayload::CustomJson(val) => {
                let dims = val
                    .get("dimensions_m")
                    .and_then(serde_json::Value::as_array);
                let orig_z = val
                    .get("origin")
                    .and_then(serde_json::Value::as_array)
                    .and_then(|a| a.get(2))
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let (w, d, l) = if let Some(d_arr) = dims
                    && d_arr.len() >= 3
                {
                    let dx = d_arr[0].as_f64().unwrap_or(0.3);
                    let dy = d_arr[1].as_f64().unwrap_or(0.3);
                    let dz = d_arr[2].as_f64().unwrap_or(0.3);
                    (
                        Some((dx * 1000.0).round() as i64),
                        Some((dz * 1000.0).round() as i64),
                        dx.max(dy),
                    )
                } else {
                    (None, None, 0.0)
                };
                (w, d, l, orig_z)
            }
            _ => continue,
        };

        let lower = node.name.to_ascii_lowercase();
        let category = if lower.contains("beam") {
            "Beam"
        } else if lower.contains("col") {
            "Column"
        } else if lower.contains("slab") {
            "Slab"
        } else if lower.contains("wall") {
            "Wall"
        } else {
            "Element"
        };
        let level = if z_m < 1.8 {
            "Level 01"
        } else if z_m < 5.4 {
            "Level 02"
        } else if z_m < 9.0 {
            "Level 03"
        } else {
            "Roof"
        };
        let short_hash: String = node.content_hash.to_hex().chars().take(8).collect();
        rows.push(ScheduleRowSpec {
            id: node.id,
            category,
            level,
            name: node.name.clone(),
            width_mm,
            depth_mm,
            length_m,
            short_hash,
        });
    }
    rows
}

/// Full-canvas live two-way editable Element Schedule synchronized with the PIG graph.
#[component]
pub fn ScheduleView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut filter_query = use_signal(String::new);
    let mut scroll_top_px = use_signal(|| 0.0_f64);
    let mut focused_cell: Signal<Option<(NodeId, ScheduleField)>> = use_signal(|| None);
    let sched_rev_seq = use_hook(|| Arc::new(AtomicU64::new(0)));
    let sched_filter_cache = use_hook(|| Arc::new(Mutex::new(ColumnarFilterCache::new())));

    let sched_key = use_memo(move || {
        let app = state.read();
        (
            app.geometry_revision,
            app.bus.graph().revision().get(),
            app.bus.graph().root_hash(),
        )
    });

    let sched_rev_seq_clone = Arc::clone(&sched_rev_seq);
    let sched_dataset = use_memo(move || -> Arc<ScheduleDataset> {
        let _key = sched_key.read();
        let revision = sched_rev_seq_clone.fetch_add(1, Ordering::Relaxed) + 1;
        let app = state.peek();
        let rows = collect_schedule_rows(&app);
        let structural_count = rows
            .iter()
            .filter(|r| matches!(r.category, "Beam" | "Column" | "Wall"))
            .count();
        let mut index = ColumnarTextIndex::with_capacity(rows.len(), rows.len() * 48);
        let mut id_buf = String::with_capacity(16);
        for row in &rows {
            id_buf.clear();
            let _ = write!(id_buf, "{}", row.id.get());
            index.push_row_fields([row.name.as_str(), row.category, row.level, id_buf.as_str()]);
        }
        Arc::new(ScheduleDataset {
            revision,
            rows,
            structural_count,
            index,
        })
    });

    let sched_cache_clone = Arc::clone(&sched_filter_cache);
    let filtered_indices = use_memo(move || -> Arc<[usize]> {
        let ds = Arc::clone(&*sched_dataset.read());
        let query = filter_query.read();
        match sched_cache_clone.lock() {
            Ok(mut cache) => cache.filter(&ds.index, ds.revision, &query),
            Err(_) => Arc::from([]),
        }
    });

    let (
        rev,
        root_hash_short,
        can_undo,
        can_redo,
        selected_nodes,
        schedule_mode,
        opening_cat,
        format_rules_enabled,
    ) = {
        let app = state.read();
        let rev = app.bus.graph().revision().get();
        let root_hash_short: String = app
            .bus
            .graph()
            .root_hash()
            .to_hex()
            .chars()
            .take(12)
            .collect();
        (
            rev,
            root_hash_short,
            app.bus.can_undo(),
            app.bus.can_redo(),
            app.selected.clone(),
            app.schedule_view_mode,
            app.opening_category_filter,
            app.schedule_format_rules_enabled,
        )
    };

    let ds = Arc::clone(&*sched_dataset.read());
    let total_count = ds.rows.len();
    let structural_count = ds.structural_count;
    let query = filter_query.read().clone();
    let matched_indices = filtered_indices.read().clone();
    let shown_count = matched_indices.len();
    let total_height_px = (shown_count as f64) * SCHEDULE_ROW_HEIGHT_PX;
    let max_scroll_px = (total_height_px - SCHEDULE_VIEWPORT_HEIGHT_PX).max(0.0);
    let current_scroll_px = (*scroll_top_px.read()).clamp(0.0, max_scroll_px);
    let window = VirtualTableWindow {
        total_rows: shown_count,
        scroll_top_px: current_scroll_px,
        viewport_height_px: SCHEDULE_VIEWPORT_HEIGHT_PX,
        row_height_px: SCHEDULE_ROW_HEIGHT_PX,
        overscan_rows: BOQ_OVERSCAN_ROWS,
    };
    let slice = compute_virtual_slice(&window);
    let visible_slice = matched_indices
        .get(slice.start_row..slice.end_row)
        .unwrap_or(&[]);
    let count_badge = if query.trim().is_empty() {
        format!("{total_count} elements")
    } else {
        format!("{shown_count} / {total_count} elements")
    };

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar schedule-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "Element Schedule" }
                    span { class: "view-subtitle",
                        "Live two-way BIM schedule synchronized with PIG graph, 3D model, 2D plan, and Merkle hash"
                    }
                }
                div { class: "view-actions schedule-actions",
                    div { class: "segmented-group",
                        for mode in ScheduleViewMode::ALL {
                            {
                                let btn_cls = if mode == schedule_mode {
                                    "seg-btn seg-btn-active"
                                } else {
                                    "seg-btn"
                                };
                                rsx! {
                                    button {
                                        key: "sched-mode-{mode.label()}",
                                        class: "{btn_cls}",
                                        r#type: "button",
                                        onclick: move |_| {
                                            state.write().set_schedule_view_mode(mode);
                                        },
                                        "{mode.label()}"
                                    }
                                }
                            }
                        }
                    }
                    button {
                        class: "btn schedule-toolbar-btn",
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
                        class: "btn schedule-toolbar-btn",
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
                    button {
                        class: "btn schedule-toolbar-btn",
                        r#type: "button",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "meridian_cobie_24.xlsx",
                                "COBie 2.4 XLSX",
                                &["xlsx"],
                                "COBie 2.4 XLSX",
                                "COBie XLSX",
                                export_cobie_24_xlsx,
                            );
                        },
                        "COBie .xlsx"
                    }
                    button {
                        class: "btn schedule-toolbar-btn",
                        r#type: "button",
                        onclick: move |_| {
                            export_with_dialog(
                                state,
                                "meridian_drawing_binder.pdf",
                                "Unicode PDF Binder",
                                &["pdf"],
                                "PDF Binder",
                                "PDF Binder",
                                export_pdf_binder,
                            );
                        },
                        "PDF Binder"
                    }
                    button {
                        class: "btn btn-active schedule-toolbar-btn",
                        onclick: move |_| {
                            let mut app = state.write();
                            app.set_studio_view(StudioView::Model3D);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Inspect 3D"
                    }
                }
            }

            match schedule_mode {
                ScheduleViewMode::Elements => rsx! {
            div { class: "kpi-grid kpi-grid-4",
                div { class: "kpi-card",
                    span { class: "kpi-label", "Scheduled Elements" }
                    span { class: "kpi-value tabular-nums", "{total_count}" }
                    span { class: "kpi-meta", "Live PIG geometric solids" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Structural Members" }
                    span { class: "kpi-value tabular-nums", "{structural_count}" }
                    span { class: "kpi-meta", "Columns, beams & shear walls" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Active Revision" }
                    span { class: "kpi-value tabular-nums", "Rev {rev}" }
                    span { class: "kpi-meta", "CommandBus atomic commits" }
                }
                div { class: "kpi-card",
                    span { class: "kpi-label", "Merkle Root" }
                    span { class: "kpi-value kpi-value-accent kpi-value-mono tabular-nums", "{root_hash_short}" }
                    span { class: "kpi-meta", "Deterministic graph hash" }
                }
            }

            div { class: "studio-card table-card schedule-table-card",
                div { class: "card-header",
                    span { class: "card-title", "Two-Way Editable Element Schedule" }
                    div { class: "boq-filter-controls",
                        div { class: "boq-search-wrap",
                            input {
                                class: "boq-search-input",
                                r#type: "text",
                                placeholder: "Filter mark, category, or level...",
                                value: "{query}",
                                onfocusin: move |_| state.write().set_text_input_focused(true),
                                onfocusout: move |_| state.write().set_text_input_focused(false),
                                oninput: move |evt| {
                                    filter_query.set(evt.value());
                                    scroll_top_px.set(0.0);
                                },
                            }
                            if query.is_empty() {
                                span { class: "boq-search-placeholder", "Filter mark, category, or level..." }
                            }
                        }
                        if !query.is_empty() {
                            button {
                                class: "btn boq-clear-btn",
                                onclick: move |_| {
                                    filter_query.set(String::new());
                                    scroll_top_px.set(0.0);
                                },
                                "Clear"
                            }
                        }
                        button {
                            class: if format_rules_enabled {
                                "btn btn-active boq-clear-btn"
                            } else {
                                "btn boq-clear-btn"
                            },
                            r#type: "button",
                            onclick: move |_| {
                                state.write().toggle_schedule_format_rules();
                            },
                            "Format Rules"
                        }
                        span { class: "pill-badge badge-muted tabular-nums", "{count_badge}" }
                    }
                }
                div {
                    class: "card-scroll",
                    onwheel: move |evt| {
                        if max_scroll_px <= 0.0 {
                            return;
                        }
                        let delta_y = evt.delta().strip_units().y;
                        let step = if delta_y.abs() < 4.0 {
                            delta_y * SCHEDULE_ROW_HEIGHT_PX
                        } else {
                            delta_y
                        };
                        let next = (*scroll_top_px.read() + step).clamp(0.0, max_scroll_px);
                        scroll_top_px.set(next);
                    },
                    table { class: "studio-table schedule-table",
                        thead {
                            tr {
                                th { "#" }
                                th { "Category" }
                                th { "Level" }
                                th { "Label / Mark (Editable)" }
                                th { class: "num-col", "Width (mm)" }
                                th { class: "num-col", "Depth (mm)" }
                                th { class: "num-col", "Length (m)" }
                                th { "Merkle" }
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
                            for &row_idx in visible_slice {
                                if let Some(row) = ds.rows.get(row_idx) {
                                    {
                                        let nid = row.id;
                                        let row_cls = if selected_nodes.contains(&nid) {
                                            "schedule-row-selected"
                                        } else {
                                            ""
                                        };
                                     let width_str = row.width_mm.map(|v| v.to_string()).unwrap_or_else(|| "-".to_owned());
                                     let depth_str = row.depth_mm.map(|v| v.to_string()).unwrap_or_else(|| "-".to_owned());
                                     let has_width = row.width_mm.is_some();
                                     let has_depth = row.depth_mm.is_some();
                                     let (width_badges, depth_badges, length_badges) = if format_rules_enabled {
                                         let app = state.read();
                                         (
                                             app.evaluate_schedule_cell_badges(row, "width_mm"),
                                             app.evaluate_schedule_cell_badges(row, "depth_mm"),
                                             app.evaluate_schedule_cell_badges(row, "length_m"),
                                         )
                                     } else {
                                         (Vec::new(), Vec::new(), Vec::new())
                                     };
                                    let width_focused =
                                        *focused_cell.read() == Some((nid, ScheduleField::SectionWidthMm));
                                    let depth_focused =
                                        *focused_cell.read() == Some((nid, ScheduleField::SectionDepthMm));
                                    let width_input_cls = if width_focused {
                                        "schedule-cell-input schedule-num-input tabular-nums"
                                    } else {
                                        "schedule-cell-input schedule-num-input schedule-num-input-masked tabular-nums"
                                    };
                                    let depth_input_cls = if depth_focused {
                                        "schedule-cell-input schedule-num-input tabular-nums"
                                    } else {
                                        "schedule-cell-input schedule-num-input schedule-num-input-masked tabular-nums"
                                    };
                                    rsx! {
                                        tr {
                                            key: "sched-{nid.get()}",
                                            class: "{row_cls}",
                                            onclick: move |_| {
                                                let mut app = state.write();
                                                app.select_single_node(nid);
                                                sync_bridge(&bridge.read(), &app);
                                            },
                                            td { class: "tabular-nums", "#{nid.get()}" }
                                            td {
                                                span { class: "pill-badge badge-muted", "{row.category}" }
                                            }
                                            td { "{row.level}" }
                                            td {
                                                input {
                                                    class: "schedule-cell-input",
                                                    r#type: "text",
                                                    value: "{row.name}",
                                                    onfocusin: move |_| state.write().set_text_input_focused(true),
                                                    onfocusout: move |_| state.write().set_text_input_focused(false),
                                                    onchange: move |evt| {
                                                        let val = evt.value();
                                                        let mut app = state.write();
                                                        if let Err(err) = app.update_schedule_element_field(
                                                            nid,
                                                            ScheduleField::Name,
                                                            &val,
                                                        ) {
                                                            app.status_message = format!("Schedule edit error: {err}");
                                                        }
                                                        sync_bridge(&bridge.read(), &app);
                                                    },
                                                }
                                            }
                                             td { class: "num-col",
                                                 div { class: "schedule-cell-inline",
                                                     for (tag, tone) in &width_badges {
                                                         span { class: "schedule-cf-badge {tone}", "{tag}" }
                                                     }
                                                     if has_width {
                                                         div { class: "schedule-num-wrap",
                                                             input {
                                                                 class: "{width_input_cls}",
                                                                 r#type: "text",
                                                                 value: "{width_str}",
                                                                 onfocusin: move |_| {
                                                                     focused_cell.set(Some((nid, ScheduleField::SectionWidthMm)));
                                                                     state.write().set_text_input_focused(true);
                                                                 },
                                                                 onfocusout: move |_| {
                                                                     focused_cell.set(None);
                                                                     state.write().set_text_input_focused(false);
                                                                 },
                                                                 onchange: move |evt| {
                                                                     let val = evt.value();
                                                                     let mut app = state.write();
                                                                     if let Err(err) = app.update_schedule_element_field(
                                                                         nid,
                                                                         ScheduleField::SectionWidthMm,
                                                                         &val,
                                                                     ) {
                                                                         app.status_message = format!("Schedule edit error: {err}");
                                                                     }
                                                                     sync_bridge(&bridge.read(), &app);
                                                                 },
                                                             }
                                                             if !width_focused {
                                                                 span { class: "schedule-num-overlay tabular-nums", "{width_str}" }
                                                             }
                                                         }
                                                     } else {
                                                         span { class: "field-value-mono", "-" }
                                                     }
                                                 }
                                             }
                                             td { class: "num-col",
                                                 div { class: "schedule-cell-inline",
                                                     for (tag, tone) in &depth_badges {
                                                         span { class: "schedule-cf-badge {tone}", "{tag}" }
                                                     }
                                                     if has_depth {
                                                         div { class: "schedule-num-wrap",
                                                             input {
                                                                 class: "{depth_input_cls}",
                                                                 r#type: "text",
                                                                 value: "{depth_str}",
                                                                 onfocusin: move |_| {
                                                                     focused_cell.set(Some((nid, ScheduleField::SectionDepthMm)));
                                                                     state.write().set_text_input_focused(true);
                                                                 },
                                                                 onfocusout: move |_| {
                                                                     focused_cell.set(None);
                                                                     state.write().set_text_input_focused(false);
                                                                 },
                                                                 onchange: move |evt| {
                                                                     let val = evt.value();
                                                                     let mut app = state.write();
                                                                     if let Err(err) = app.update_schedule_element_field(
                                                                         nid,
                                                                         ScheduleField::SectionDepthMm,
                                                                         &val,
                                                                     ) {
                                                                         app.status_message = format!("Schedule edit error: {err}");
                                                                     }
                                                                     sync_bridge(&bridge.read(), &app);
                                                                 },
                                                             }
                                                             if !depth_focused {
                                                                 span { class: "schedule-num-overlay tabular-nums", "{depth_str}" }
                                                             }
                                                         }
                                                     } else {
                                                         span { class: "field-value-mono", "-" }
                                                     }
                                                 }
                                             }
                                             td { class: "num-col tabular-nums",
                                                 div { class: "schedule-cell-inline",
                                                     for (tag, tone) in &length_badges {
                                                         span { class: "schedule-cf-badge {tone}", "{tag}" }
                                                     }
                                                     span { "{row.length_m:.2}" }
                                                 }
                                             }
                                            td { class: "merkle-hash tabular-nums", "{row.short_hash}" }
                                        }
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
            }
                },
                ScheduleViewMode::Openings => {
                    let compiled = compile_project_opening_schedule(&state.read(), opening_cat).ok();
                    let type_count = compiled.as_ref().map_or(0, |c| c.thumbnails.len());
                    let instance_count: usize = compiled
                        .as_ref()
                        .map_or(0, |c| c.thumbnails.iter().map(|t| t.count).sum());
                    let door_count: usize = compiled.as_ref().map_or(0, |c| {
                        c.thumbnails
                            .iter()
                            .filter(|t| t.category == OpeningScheduleCategory::Doors)
                            .map(|t| t.count)
                            .sum()
                    });
                    let window_count: usize = compiled.as_ref().map_or(0, |c| {
                        c.thumbnails
                            .iter()
                            .filter(|t| t.category == OpeningScheduleCategory::Windows)
                            .map(|t| t.count)
                            .sum()
                    });
                    let categories = [
                        (OpeningScheduleCategory::All, "All"),
                        (OpeningScheduleCategory::Doors, "Doors"),
                        (OpeningScheduleCategory::Windows, "Windows"),
                    ];
                    rsx! {
                        div { class: "kpi-grid kpi-grid-4",
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Opening Types" }
                                span { class: "kpi-value tabular-nums", "{type_count}" }
                                span { class: "kpi-meta", "Deterministic D/W type marks" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Total Instances" }
                                span { class: "kpi-value tabular-nums", "{instance_count}" }
                                span { class: "kpi-meta", "Hosted envelope openings" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Door Units" }
                                span { class: "kpi-value tabular-nums", "{door_count}" }
                                span { class: "kpi-meta", "Single & double hinged leaves" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Window Units" }
                                span { class: "kpi-value kpi-value-accent tabular-nums", "{window_count}" }
                                span { class: "kpi-meta", "Glazed facade & clerestory units" }
                            }
                        }

                        div { class: "studio-card table-card schedule-table-card",
                            div { class: "card-header",
                                span { class: "card-title", "Door & Window Vector Thumbnail Schedule" }
                                div { class: "segmented-group",
                                    for (cat, lbl) in categories {
                                        {
                                            let btn_cls = if cat == opening_cat {
                                                "seg-btn seg-btn-active"
                                            } else {
                                                "seg-btn"
                                            };
                                            rsx! {
                                                button {
                                                    key: "op-cat-{lbl}",
                                                    class: "{btn_cls}",
                                                    r#type: "button",
                                                    onclick: move |_| {
                                                        state.write().set_opening_category_filter(cat);
                                                    },
                                                    "{lbl}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            div { class: "card-scroll",
                                if let Some(sched) = compiled {
                                    table { class: "studio-table schedule-table",
                                        thead {
                                            tr {
                                                th { "Mark" }
                                                th { "Category" }
                                                th { class: "num-col", "W × H (mm)" }
                                                th { class: "num-col", "Sill / Head (mm)" }
                                                th { class: "num-col", "Qty" }
                                                th { "Operation" }
                                                th { "Elevation" }
                                                th { "Plan" }
                                                th { "Section" }
                                            }
                                        }
                                        tbody {
                                            for thumb in &sched.thumbnails {
                                                {
                                                    let cat_lbl = match thumb.category {
                                                        OpeningScheduleCategory::Doors => "Door",
                                                        OpeningScheduleCategory::Windows => "Window",
                                                        OpeningScheduleCategory::All => "Opening",
                                                    };
                                                    let wh_lbl = format!(
                                                        "{:.0} × {:.0}",
                                                        thumb.width_m * 1000.0,
                                                        thumb.height_m * 1000.0
                                                    );
                                                    let sh_lbl = format!(
                                                        "{:.0} / {:.0}",
                                                        thumb.sill_m * 1000.0,
                                                        thumb.head_m * 1000.0
                                                    );
                                                    let elev_key = format!("op-elev-{}", thumb.type_mark);
                                                    let plan_key = format!("op-plan-{}", thumb.type_mark);
                                                    let sect_key = format!("op-sect-{}", thumb.type_mark);
                                                    rsx! {
                                                        tr { key: "op-row-{thumb.type_mark}",
                                                            td { class: "field-value-mono", "{thumb.type_mark}" }
                                                            td {
                                                                span { class: "pill-badge badge-muted", "{cat_lbl}" }
                                                            }
                                                            td { class: "num-col tabular-nums", "{wh_lbl}" }
                                                            td { class: "num-col tabular-nums", "{sh_lbl}" }
                                                            td { class: "num-col tabular-nums", "{thumb.count}" }
                                                            td { "{thumb.operation_label}" }
                                                            td { {render_opening_thumbnail_svg(&elev_key, &thumb.elevation_prims)} }
                                                            td { {render_opening_thumbnail_svg(&plan_key, &thumb.plan_section_prims)} }
                                                            td { {render_opening_thumbnail_svg(&sect_key, &thumb.vertical_section_prims)} }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    div { class: "empty-hint", "No hosted door or window openings available." }
                                }
                            }
                        }
                    }
                }
                ScheduleViewMode::Framing => {
                    let cut_list = compile_project_framing_cut_list(&state.read()).ok();
                    let group_count = cut_list.as_ref().map_or(0, |c| c.lines.len());
                    let total_net = cut_list.as_ref().map_or(0.0, |c| c.total_net_length_m);
                    let total_gross = cut_list.as_ref().map_or(0.0, |c| c.total_gross_stock_length_m);
                    let waste_pct = cut_list.as_ref().map_or(0.0, |c| c.overall_waste_percent);
                    let stock_len = cut_list.as_ref().map_or(4.8, |c| c.stock_length_m);
                    rsx! {
                        div { class: "kpi-grid kpi-grid-4",
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Framing Profiles" }
                                span { class: "kpi-value tabular-nums", "{group_count}" }
                                span { class: "kpi-meta", "Studs, plates & headers" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Net Cut Length" }
                                span { class: "kpi-value tabular-nums", "{total_net:.1} m" }
                                span { class: "kpi-meta", "Sum of exact framing members" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Gross Stock ({stock_len:.1} m)" }
                                span { class: "kpi-value tabular-nums", "{total_gross:.1} m" }
                                span { class: "kpi-meta", "FFD bin-packed stock bars" }
                            }
                            div { class: "kpi-card",
                                span { class: "kpi-label", "Offcut Waste" }
                                span { class: "kpi-value kpi-value-accent tabular-nums", "{waste_pct:.1}%" }
                                span { class: "kpi-meta", "Optimized stock utilization" }
                            }
                        }

                        div { class: "studio-card table-card schedule-table-card",
                            div { class: "card-header",
                                span { class: "card-title", "Wall Framing Stock-Bar Cut List" }
                                button {
                                    class: "btn btn-active",
                                    r#type: "button",
                                    onclick: move |_| {
                                        export_with_dialog(
                                            state,
                                            "aecr_framing_cut_list.csv",
                                            "CSV Cut List",
                                            &["csv"],
                                            "Framing Cut-List CSV",
                                            "Framing Cut-List CSV",
                                            export_framing_cut_list_csv,
                                        );
                                    },
                                    "Export Cut-List CSV"
                                }
                            }
                            div { class: "card-scroll",
                                if let Some(cl) = cut_list {
                                    table { class: "studio-table schedule-table",
                                        thead {
                                            tr {
                                                th { "Profile" }
                                                th { "Material" }
                                                th { "Rate Code" }
                                                th { class: "num-col", "Members" }
                                                th { class: "num-col", "Net (m)" }
                                                th { class: "num-col", "Stock Bars" }
                                                th { class: "num-col", "Gross (m)" }
                                                th { class: "num-col", "Waste (m)" }
                                                th { class: "num-col", "Waste %" }
                                            }
                                        }
                                        tbody {
                                            for line in &cl.lines {
                                                tr { key: "frm-{line.profile_name}-{line.rate_code}",
                                                    td { class: "field-value-mono", "{line.profile_name}" }
                                                    td { "{line.material}" }
                                                    td { class: "field-value-mono", "{line.rate_code}" }
                                                    td { class: "num-col tabular-nums", "{line.member_count}" }
                                                    td { class: "num-col tabular-nums", "{line.net_length_m:.2}" }
                                                    td { class: "num-col tabular-nums", "{line.stock_bars_required}" }
                                                    td { class: "num-col tabular-nums", "{line.gross_stock_length_m:.2}" }
                                                    td { class: "num-col tabular-nums", "{line.waste_length_m:.2}" }
                                                    td { class: "num-col tabular-nums", "{line.waste_percent:.1}%" }
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    div { class: "empty-hint", "No wall framing assemblies available." }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
struct TimeLinerRowVm {
    id: String,
    name: String,
    start_day: f64,
    end_day: f64,
    total_float: f64,
    is_critical: bool,
    planned_cost: f64,
    left_pct: f64,
    width_pct: f64,
    bar_class: &'static str,
    is_active: bool,
}

/// Interactive 4D/5D construction TimeLiner workspace with live 4D 3D viewport, CPM Gantt table,
/// interactive day scrubber, and SVG 5D cumulative cost S-curve chart.
#[component]
pub fn TimeLinerView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (
        day,
        is_playing,
        total_days,
        total_cost,
        cum_cost,
        active_task_count,
        critical_count,
        rows,
        scurve_points,
        theme,
        evm_snapshot,
        mc_result,
        chart_tab,
    ) = {
        let app = state.read();
        let total_d = app.timeliner_total_days();
        let cur_day = app.timeliner_day.clamp(0.0, total_d);
        let playing = app.timeliner_playing;
        let frame = app.evaluate_timeliner_frame();
        let total_c = app.timeliner.total_planned_cost().max(1.0);
        let cpm = app.timeliner_cpm.as_ref();

        let mut crit_n = 0_usize;
        let row_vms: Vec<TimeLinerRowVm> = app
            .timeliner
            .tasks
            .iter()
            .map(|task| {
                let (es, ef, float_d, is_crit) = cpm.and_then(|c| c.tasks.get(&task.id)).map_or(
                    (task.planned_start_day, task.planned_end_day, 0.0, true),
                    |r| (r.early_start, r.early_finish, r.total_float, r.is_critical),
                );
                if is_crit {
                    crit_n += 1;
                }
                let left_pct = (es / total_d * 100.0).clamp(0.0, 100.0);
                let width_pct = ((ef - es).max(1.0) / total_d * 100.0).clamp(1.5, 100.0 - left_pct);
                let is_active = cur_day >= es && cur_day < ef;
                let bar_class = if cur_day >= ef {
                    "gantt-bar gantt-bar-done"
                } else if is_active {
                    "gantt-bar gantt-bar-active"
                } else if is_crit {
                    "gantt-bar gantt-bar-crit"
                } else {
                    "gantt-bar gantt-bar-pending"
                };
                TimeLinerRowVm {
                    id: task.id.clone(),
                    name: task.name.clone(),
                    start_day: es,
                    end_day: ef,
                    total_float: float_d,
                    is_critical: is_crit,
                    planned_cost: task.planned_cost,
                    left_pct,
                    width_pct,
                    bar_class,
                    is_active,
                }
            })
            .collect();

        (
            cur_day,
            playing,
            total_d,
            total_c,
            frame.cumulative_cost,
            frame.active_task_ids.len(),
            crit_n,
            row_vms,
            app.timeliner_scurve.clone(),
            app.theme,
            app.timeliner_evm,
            app.timeliner_mc.clone(),
            app.timeliner_chart_tab,
        )
    };

    let day_i = day.round() as i64;
    let total_days_i = total_days.round() as i64;
    let pct_complete = (day / total_days * 100.0).clamp(0.0, 100.0);
    let cost_pct = (cum_cost / total_cost * 100.0).clamp(0.0, 100.0);
    let cum_m = cum_cost / 1_000_000.0;
    let total_m = total_cost / 1_000_000.0;
    let rem_m = (total_cost - cum_cost).max(0.0) / 1_000_000.0;
    let cursor_pct = (day / total_days * 100.0).clamp(0.0, 100.0);
    let hud_text = format!(
        "4D TIMELINER · Day {day_i} / {total_days_i} · {pct_complete:.0}% Complete · MYR {cum_m:.2}M"
    );

    // SVG 5D S-Curve geometry (`viewBox="0 0 460 220"`).
    let plot_x0 = 54.0_f64;
    let plot_x1 = 444.0_f64;
    let plot_y0 = 18.0_f64;
    let plot_y1 = 186.0_f64;
    let plot_w = plot_x1 - plot_x0;
    let plot_h = plot_y1 - plot_y0;

    let mut line_pts = String::new();
    let mut area_pts = format!("{plot_x0:.1},{plot_y1:.1}");
    for pt in &scurve_points {
        let sx = plot_x0 + (pt.day / total_days).clamp(0.0, 1.0) * plot_w;
        let sy = plot_y1 - (pt.cumulative_cost / total_cost).clamp(0.0, 1.0) * plot_h;
        if !line_pts.is_empty() {
            line_pts.push(' ');
        }
        line_pts.push_str(&format!("{sx:.1},{sy:.1}"));
        area_pts.push_str(&format!(" {sx:.1},{sy:.1}"));
    }
    area_pts.push_str(&format!(" {plot_x1:.1},{plot_y1:.1}"));

    let marker_x = plot_x0 + (day / total_days).clamp(0.0, 1.0) * plot_w;
    let marker_y = plot_y1 - (cum_cost / total_cost).clamp(0.0, 1.0) * plot_h;
    let callout_on_left = marker_x > plot_x0 + plot_w * 0.62;
    let callout_label = format!("D{day_i} · MYR {cum_m:.2}M");

    let slider_fill_style = format!("width: {cursor_pct:.2}%;");
    let slider_thumb_style = format!("left: {cursor_pct:.2}%;");
    let scurve_callout_style = if callout_on_left {
        format!(
            "left: {:.2}%; top: {:.2}%; transform: translate(-106%, -50%);",
            (marker_x / 460.0) * 100.0,
            (marker_y / 220.0) * 100.0,
        )
    } else {
        format!(
            "left: {:.2}%; top: {:.2}%; transform: translate(12px, -50%);",
            (marker_x / 460.0) * 100.0,
            (marker_y / 220.0) * 100.0,
        )
    };

    let (grid_stroke, axis_stroke, curve_stroke, area_fill, marker_stroke) = match theme {
        ThemeMode::Dark => (
            "rgba(148,163,184,0.16)",
            "rgba(148,163,184,0.36)",
            "#2ec773",
            "rgba(46,199,115,0.18)",
            "#f02938",
        ),
        ThemeMode::Light => (
            "rgba(51,65,85,0.14)",
            "rgba(51,65,85,0.34)",
            "#159957",
            "rgba(21,153,87,0.16)",
            "#dc2626",
        ),
    };

    let y_ticks: Vec<(f64, f64, String)> = (0..=4)
        .map(|k| {
            let frac = f64::from(k) / 4.0;
            let py = plot_y1 - frac * plot_h;
            let top_pct = (py / 220.0) * 100.0;
            let val_m = total_m * frac;
            (py, top_pct, format!("{val_m:.1}M"))
        })
        .collect();

    let x_ticks: Vec<(f64, f64, String)> = (0..=4)
        .map(|k| {
            let frac = f64::from(k) / 4.0;
            let px = plot_x0 + frac * plot_w;
            let left_pct = (px / 460.0) * 100.0;
            let d_val = (total_days * frac).round() as i64;
            (px, left_pct, format!("D{d_val}"))
        })
        .collect();

    rsx! {
        div { class: "timeliner-workspace",
            // Top half: Live 4D 3D Viewport + HUD pill + Color Legend + Day Scrubber bar.
            div { class: "studio-card timeliner-vp-card",
                div { class: "timeliner-vp-stage",
                    Viewport { compact: true }
                    div { class: "timeliner-hud-pill tabular-nums", "{hud_text}" }
                    div { class: "timeliner-legend",
                        span { class: "tl-dot tl-dot-done" }
                        span { "Completed" }
                        span { class: "tl-dot tl-dot-active" }
                        span { "Constructing" }
                        span { class: "tl-dot tl-dot-ghost" }
                        span { "Not Started" }
                    }
                }
                div { class: "timeliner-scrubber-bar",
                    div { class: "timeliner-scrubber-btns",
                        button {
                            class: if is_playing { "btn btn-active timeliner-play-btn" } else { "btn timeliner-play-btn" },
                            onclick: move |_| {
                                let mut app = state.write();
                                app.toggle_timeliner_playing();
                                if app.timeliner_playing {
                                    app.step_timeliner_day(1.0);
                                }
                                sync_bridge(&bridge.read(), &app);
                            },
                            IconPlay {}
                            span {
                                if is_playing { "Pause" } else { "Play" }
                            }
                        }
                        button {
                            class: "btn timeliner-step-btn",
                            onclick: move |_| {
                                let mut app = state.write();
                                app.step_timeliner_day(-5.0);
                                sync_bridge(&bridge.read(), &app);
                            },
                            "-5d"
                        }
                        button {
                            class: "btn timeliner-step-btn",
                            onclick: move |_| {
                                let mut app = state.write();
                                app.step_timeliner_day(5.0);
                                sync_bridge(&bridge.read(), &app);
                            },
                            "+5d"
                        }
                        button {
                            class: "btn timeliner-step-btn",
                            onclick: move |_| {
                                let mut app = state.write();
                                app.set_timeliner_day(0.0);
                                sync_bridge(&bridge.read(), &app);
                            },
                            "Reset"
                        }
                    }
                    div { class: "timeliner-slider-wrap",
                        div { class: "timeliner-slider-track",
                            div {
                                class: "timeliner-slider-fill",
                                style: "{slider_fill_style}",
                            }
                            div {
                                class: "timeliner-slider-thumb",
                                style: "{slider_thumb_style}",
                            }
                        }
                        input {
                            class: "timeliner-slider",
                            r#type: "range",
                            min: "0",
                            max: "{total_days_i}",
                            step: "1",
                            value: "{day_i}",
                            oninput: move |evt| {
                                if let Ok(parsed) = evt.value().trim().parse::<f64>() {
                                    let mut app = state.write();
                                    app.set_timeliner_day(parsed);
                                    sync_bridge(&bridge.read(), &app);
                                }
                            },
                        }
                    }
                    span { class: "timeliner-day-readout tabular-nums",
                        "Day {day_i} / {total_days_i} · {active_task_count} active · {cost_pct:.1}% spend"
                    }
                }
            }

            // Compact 32px 4D/5D EVM & Monte Carlo Risk Strip.
            div { class: "timeliner-evm-mc-strip tabular-nums",
                div { class: "timeliner-evm-group",
                    if let Some(evm) = evm_snapshot {
                        {
                            let spi_cls = if evm.spi >= 1.0 {
                                "pill-badge badge-success"
                            } else if evm.spi >= 0.9 {
                                "pill-badge badge-warning"
                            } else {
                                "pill-badge badge-danger"
                            };
                            let cpi_cls = if evm.cpi >= 1.0 {
                                "pill-badge badge-success"
                            } else if evm.cpi >= 0.9 {
                                "pill-badge badge-warning"
                            } else {
                                "pill-badge badge-danger"
                            };
                            let ev_m = evm.ev / 1_000_000.0;
                            let eac_m = evm.eac / 1_000_000.0;
                            rsx! {
                                span { class: "{spi_cls}", "SPI {evm.spi:.2}" }
                                span { class: "{cpi_cls}", "CPI {evm.cpi:.2}" }
                                span { class: "pill-badge badge-muted", "EV MYR {ev_m:.2}M" }
                                span { class: "pill-badge badge-muted", "EAC MYR {eac_m:.2}M" }
                            }
                        }
                    } else {
                        span { class: "pill-badge badge-muted", "EVM Pending" }
                    }
                }
                div { class: "timeliner-mc-group",
                    if let Some(ref mc) = mc_result {
                        span { class: "pill-badge badge-muted", "P50 D{mc.p50_days:.0}" }
                        span { class: "pill-badge badge-warning", "P80 D{mc.p80_days:.0}" }
                        span { class: "pill-badge badge-danger", "P95 D{mc.p95_days:.0}" }
                    } else {
                        span { class: "pill-badge badge-muted", "MC Pending" }
                    }
                    button {
                        class: "btn timeliner-step-btn",
                        r#type: "button",
                        onclick: move |_| {
                            state.write().run_timeliner_monte_carlo(2_000);
                        },
                        "Run MC"
                    }
                }
            }

            // Bottom half: Side-by-side CPM Gantt Table (Left) + 5D Cost S-Curve / Tornado (Right).
            div { class: "timeliner-bottom-grid",
                div { class: "studio-card timeliner-card",
                    div { class: "card-header",
                        span { class: "card-title", "CPM Construction Schedule & Gantt" }
                        span { class: "pill-badge badge-danger tabular-nums",
                            "{critical_count} CRIT · {total_days_i}d"
                        }
                    }
                    div { class: "card-scroll",
                        table { class: "studio-table timeliner-gantt-table",
                            thead {
                                tr {
                                    th { "ID" }
                                    th { "Activity" }
                                    th { class: "num-col", "Start-Fin" }
                                    th { class: "num-col", "Float" }
                                    th { "Path" }
                                    th { class: "num-col", "MYR" }
                                    th { "Timeline (D30 · D60 · D90)" }
                                }
                            }
                            tbody {
                                for row in rows {
                                    {
                                        let row_cls = if row.is_active {
                                            "tl-row tl-row-active"
                                        } else {
                                            "tl-row"
                                        };
                                        let cost_k = row.planned_cost / 1_000.0;
                                        let mid_day = 0.5 * (row.start_day + row.end_day);
                                        let bar_style = format!(
                                            "left: {:.2}%; width: {:.2}%;",
                                            row.left_pct, row.width_pct
                                        );
                                        let cursor_style = format!("left: {cursor_pct:.2}%;");
                                        rsx! {
                                            tr {
                                                key: "{row.id}",
                                                class: "{row_cls}",
                                                onclick: move |_| {
                                                    let mut app = state.write();
                                                    app.set_timeliner_day(mid_day);
                                                    sync_bridge(&bridge.read(), &app);
                                                },
                                                td { class: "field-value-mono", "{row.id}" }
                                                td { class: "tl-activity-name", "{row.name}" }
                                                td { class: "num-col tabular-nums",
                                                    "D{row.start_day:.0}-D{row.end_day:.0}"
                                                }
                                                td { class: "num-col tabular-nums", "{row.total_float:.0}d" }
                                                td {
                                                    if row.is_critical {
                                                        span { class: "pill-badge badge-danger", "CRIT" }
                                                    } else {
                                                        span { class: "pill-badge badge-muted", "FLOAT" }
                                                    }
                                                }
                                                td { class: "num-col tabular-nums", "{cost_k:.0}k" }
                                                td { class: "gantt-cell",
                                                    div { class: "gantt-track",
                                                        div { class: "gantt-gridline", style: "left: 25%;" }
                                                        div { class: "gantt-gridline", style: "left: 50%;" }
                                                        div { class: "gantt-gridline", style: "left: 75%;" }
                                                        div {
                                                            class: "{row.bar_class}",
                                                            style: "{bar_style}",
                                                        }
                                                        div {
                                                            class: "gantt-cursor",
                                                            style: "{cursor_style}",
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

                div { class: "studio-card timeliner-card",
                    div { class: "card-header",
                        span { class: "card-title",
                            if chart_tab == TimeLinerChartTab::SCurve {
                                "5D Cumulative Cost S-Curve"
                            } else {
                                "Monte Carlo Tornado Sensitivity"
                            }
                        }
                        div { class: "timeliner-chart-controls",
                            div { class: "segmented-group",
                                for tab in TimeLinerChartTab::ALL {
                                    {
                                        let btn_cls = if tab == chart_tab {
                                            "seg-btn seg-btn-active"
                                        } else {
                                            "seg-btn"
                                        };
                                        rsx! {
                                            button {
                                                key: "tl-chart-{tab.label()}",
                                                class: "{btn_cls}",
                                                r#type: "button",
                                                onclick: move |_| {
                                                    state.write().set_timeliner_chart_tab(tab);
                                                },
                                                "{tab.label()}"
                                            }
                                        }
                                    }
                                }
                            }
                            if chart_tab == TimeLinerChartTab::SCurve {
                                span { class: "pill-badge badge-success tabular-nums",
                                    "MYR {cum_m:.2}M ({cost_pct:.1}%)"
                                }
                            }
                        }
                    }
                    if chart_tab == TimeLinerChartTab::SCurve {
                    div { class: "scurve-body",
                        div { class: "scurve-chart-stage",
                            svg {
                                class: "scurve-svg",
                                view_box: "0 0 460 220",
                                preserve_aspect_ratio: "none",
                                // Horizontal gridlines
                                for (py, _, _) in &y_ticks {
                                    line {
                                        x1: "{plot_x0:.1}",
                                        y1: "{py:.1}",
                                        x2: "{plot_x1:.1}",
                                        y2: "{py:.1}",
                                        stroke: "{grid_stroke}",
                                        stroke_width: "1",
                                    }
                                }
                                // Vertical gridlines
                                for (px, _, _) in &x_ticks {
                                    line {
                                        x1: "{px:.1}",
                                        y1: "{plot_y0:.1}",
                                        x2: "{px:.1}",
                                        y2: "{plot_y1:.1}",
                                        stroke: "{grid_stroke}",
                                        stroke_width: "1",
                                    }
                                }
                                // Axes
                                line {
                                    x1: "{plot_x0:.1}",
                                    y1: "{plot_y0:.1}",
                                    x2: "{plot_x0:.1}",
                                    y2: "{plot_y1:.1}",
                                    stroke: "{axis_stroke}",
                                    stroke_width: "1.2",
                                }
                                line {
                                    x1: "{plot_x0:.1}",
                                    y1: "{plot_y1:.1}",
                                    x2: "{plot_x1:.1}",
                                    y2: "{plot_y1:.1}",
                                    stroke: "{axis_stroke}",
                                    stroke_width: "1.2",
                                }
                                // Shaded area fill
                                if !scurve_points.is_empty() {
                                    polygon {
                                        points: "{area_pts}",
                                        fill: "{area_fill}",
                                    }
                                    polyline {
                                        points: "{line_pts}",
                                        fill: "none",
                                        stroke: "{curve_stroke}",
                                        stroke_width: "2.4",
                                        stroke_linejoin: "round",
                                        stroke_linecap: "round",
                                    }
                                }
                                // Current-day vertical cursor marker
                                line {
                                    x1: "{marker_x:.1}",
                                    y1: "{plot_y0:.1}",
                                    x2: "{marker_x:.1}",
                                    y2: "{plot_y1:.1}",
                                    stroke: "{marker_stroke}",
                                    stroke_width: "1.6",
                                    stroke_dasharray: "4 3",
                                }
                                circle {
                                    cx: "{marker_x:.1}",
                                    cy: "{marker_y:.1}",
                                    r: "4.5",
                                    fill: "{marker_stroke}",
                                    stroke: "#ffffff",
                                    stroke_width: "1.5",
                                }
                            }
                            // Crisp HTML Y-axis unit & labels
                            span {
                                class: "scurve-y-unit",
                                "MYR"
                            }
                            for (_, top_pct, y_lbl) in &y_ticks {
                                {
                                    let y_style = format!("top: {top_pct:.2}%;");
                                    rsx! {
                                        span {
                                            class: "scurve-y-label tabular-nums",
                                            style: "{y_style}",
                                            "{y_lbl}"
                                        }
                                    }
                                }
                            }
                            // Crisp HTML X-axis labels
                            for (_, left_pct, x_lbl) in &x_ticks {
                                {
                                    let x_style = format!("left: {left_pct:.2}%;");
                                    rsx! {
                                        span {
                                            class: "scurve-x-label tabular-nums",
                                            style: "{x_style}",
                                            "{x_lbl}"
                                        }
                                    }
                                }
                            }
                            // Current-day floating readout pill next to curve marker
                            div {
                                class: "scurve-callout-pill tabular-nums",
                                style: "{scurve_callout_style}",
                                "{callout_label}"
                            }
                        }
                        div { class: "scurve-footer tabular-nums",
                            div { class: "scurve-stat",
                                span { class: "scurve-stat-label", "Accrued" }
                                span { class: "scurve-stat-val scurve-val-active", "MYR {cum_m:.2}M" }
                            }
                            div { class: "scurve-stat",
                                span { class: "scurve-stat-label", "Remaining" }
                                span { class: "scurve-stat-val", "MYR {rem_m:.2}M" }
                            }
                            div { class: "scurve-stat",
                                span { class: "scurve-stat-label", "Total 5D Budget" }
                                span { class: "scurve-stat-val", "MYR {total_m:.2}M" }
                            }
                        }
                    }
                    } else {
                        div { class: "tornado-body",
                            if let Some(ref mc) = mc_result {
                                div { class: "tornado-list",
                                    for item in mc.tornado_sensitivity.iter().take(5) {
                                        {
                                            let bar_pct = (item.abs_rank_corr.clamp(0.0, 1.0) * 100.0).max(4.0);
                                            let bar_style = format!("width: {bar_pct:.1}%;");
                                            rsx! {
                                                div {
                                                    key: "tornado-{item.task_id}",
                                                    class: "tornado-row",
                                                    div { class: "tornado-row-head",
                                                        span { class: "tornado-task-label", "{item.task_id} · {item.task_name}" }
                                                        span { class: "tornado-corr-val tabular-nums", "ρ {item.spearman_rank_corr:.2}" }
                                                    }
                                                    div { class: "tornado-track",
                                                        div {
                                                            class: "tornado-bar",
                                                            style: "{bar_style}",
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                div { class: "scurve-footer tabular-nums",
                                    div { class: "scurve-stat",
                                        span { class: "scurve-stat-label", "P50 Finish" }
                                        span { class: "scurve-stat-val", "Day {mc.p50_days:.0}" }
                                    }
                                    div { class: "scurve-stat",
                                        span { class: "scurve-stat-label", "P80 Finish" }
                                        span { class: "scurve-stat-val scurve-val-active", "Day {mc.p80_days:.0}" }
                                    }
                                    div { class: "scurve-stat",
                                        span { class: "scurve-stat-label", "P95 Finish" }
                                        span { class: "scurve-stat-val", "Day {mc.p95_days:.0}" }
                                    }
                                }
                            } else {
                                span { class: "view-subtitle", "Run Monte Carlo to compute Spearman task sensitivities." }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, PartialEq)]
enum VisualNodeEditable {
    None,
    Number(f64),
    Formula(String),
}

struct VisualNodeCardVm {
    id: String,
    label: String,
    category_tag: &'static str,
    header_class: &'static str,
    accent_hex: &'static str,
    raw_x: f64,
    raw_y: f64,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    inputs: Vec<&'static str>,
    params: Vec<(String, String)>,
    editable: VisualNodeEditable,
    output_summary: String,
}

struct VisualWireVm {
    key: String,
    path_d: String,
    stroke_hex: &'static str,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

struct TopoRowVm {
    step: usize,
    node_id: String,
    category_tag: &'static str,
    badge_class: &'static str,
    output_text: String,
}

fn format_script_value_short(val: &ScriptValue) -> String {
    match val {
        ScriptValue::Number(v) => format!("{v:.2}"),
        ScriptValue::Text(s) => format!("\"{s}\""),
        ScriptValue::Bool(b) => b.to_string(),
        ScriptValue::Point3(p) => format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]),
        ScriptValue::List(items) => {
            if items
                .first()
                .is_some_and(|v| matches!(v, ScriptValue::Point3(_)))
            {
                format!("{} Point3", items.len())
            } else {
                format!("List[{}]", items.len())
            }
        }
        ScriptValue::ElementSpecList(specs) => {
            if let Some(first) = specs.first()
                && specs.iter().all(|s| s.category == first.category)
            {
                format!("{} {}", specs.len(), first.category)
            } else {
                format!("{} Elements", specs.len())
            }
        }
    }
}

struct ScriptNodeMeta {
    category_tag: &'static str,
    header_class: &'static str,
    badge_class: &'static str,
    accent_hex: &'static str,
    inputs: Vec<&'static str>,
    params: Vec<(String, String)>,
}

struct NodeLayoutRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    inputs: Vec<&'static str>,
    accent_hex: &'static str,
}

fn script_node_meta(kind: &ScriptNodeKind) -> ScriptNodeMeta {
    let (category_tag, header_class, badge_class, accent_hex, inputs, params) = match kind {
        ScriptNodeKind::ConstantNumber(v) => (
            "INPUT",
            "vscript-hdr-input",
            "badge-accent",
            "#3b82f6",
            Vec::new(),
            vec![("value".to_owned(), format!("{v:.2} m"))],
        ),
        ScriptNodeKind::ConstantText(s) => (
            "INPUT",
            "vscript-hdr-input",
            "badge-accent",
            "#3b82f6",
            Vec::new(),
            vec![("text".to_owned(), s.clone())],
        ),
        ScriptNodeKind::Range { start, step, count } => (
            "INPUT",
            "vscript-hdr-input",
            "badge-accent",
            "#3b82f6",
            vec!["start", "step"],
            vec![
                ("start / step".to_owned(), format!("{start:.1} / {step:.1}")),
                ("count".to_owned(), count.to_string()),
            ],
        ),
        ScriptNodeKind::Math { op } => (
            "FORMULA",
            "vscript-hdr-formula",
            "badge-warning",
            "#f59e0b",
            vec!["a", "b"],
            vec![("op".to_owned(), format!("{op:?}"))],
        ),
        ScriptNodeKind::Formula { expr } => (
            "FORMULA",
            "vscript-hdr-formula",
            "badge-warning",
            "#f59e0b",
            vec!["span"],
            vec![("expr".to_owned(), expr.clone())],
        ),
        ScriptNodeKind::PointGrid {
            x_count,
            y_count,
            dx_m,
            dy_m,
            z_m,
        } => (
            "GEOMETRY",
            "vscript-hdr-geometry",
            "badge-success",
            "#10b981",
            vec!["dx_m"],
            vec![
                ("grid".to_owned(), format!("{x_count} × {y_count} pts")),
                ("spacing".to_owned(), format!("{dx_m:.1} × {dy_m:.1} m")),
                ("elev z".to_owned(), format!("{z_m:.1} m")),
            ],
        ),
        ScriptNodeKind::ColumnArray {
            width_m,
            depth_m,
            height_m,
            category,
        } => (
            "BIM",
            "vscript-hdr-bim",
            "badge-muted",
            "#8b5cf6",
            vec!["points", "height_m"],
            vec![
                (
                    "section".to_owned(),
                    format!("{:.0}×{:.0} mm", width_m * 1000.0, depth_m * 1000.0),
                ),
                ("height".to_owned(), format!("{height_m:.2} m")),
                ("cat".to_owned(), category.clone()),
            ],
        ),
        ScriptNodeKind::BeamSpan {
            width_m,
            depth_m,
            category,
        } => (
            "BIM",
            "vscript-hdr-bim",
            "badge-muted",
            "#8b5cf6",
            vec!["points"],
            vec![
                (
                    "section".to_owned(),
                    format!("{:.0}×{:.0} mm", width_m * 1000.0, depth_m * 1000.0),
                ),
                ("cat".to_owned(), category.clone()),
            ],
        ),
        ScriptNodeKind::FilterByElevation { min_z_m, max_z_m } => (
            "GEOMETRY",
            "vscript-hdr-geometry",
            "badge-success",
            "#10b981",
            vec!["in"],
            vec![(
                "range z".to_owned(),
                format!("{min_z_m:.1}..{max_z_m:.1} m"),
            )],
        ),
        ScriptNodeKind::Collect => (
            "BIM",
            "vscript-hdr-bim",
            "badge-muted",
            "#8b5cf6",
            vec!["in_a", "in_b"],
            vec![("mode".to_owned(), "Merge Streams".to_owned())],
        ),
    };
    ScriptNodeMeta {
        category_tag,
        header_class,
        badge_class,
        accent_hex,
        inputs,
        params,
    }
}

/// Interactive node-based Visual Scripting Studio powered by `aecr::script`.
#[component]
pub fn VisualScriptView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut dragging = use_signal(|| Option::<(String, f64, f64, f64, f64)>::None);
    let mut num_draft = use_signal(|| Option::<(String, String)>::None);
    let mut formula_draft = use_signal(|| Option::<(String, String)>::None);

    let (
        node_count,
        edge_count,
        is_valid,
        emitted_count,
        column_count,
        beam_count,
        node_vms,
        wire_vms,
        topo_rows,
        emitted_preview,
        json_preview,
        theme,
    ) = {
        let app = state.read();
        let graph = &app.script_graph;
        let eval = app.script_eval.as_ref();

        let canvas_w = 840.0_f64;
        let canvas_h = 560.0_f64;

        // Deterministic commercial Dynamo/Grasshopper layout coordinates in `840 x 560` space.
        let mut rect_by_id: std::collections::BTreeMap<String, NodeLayoutRect> =
            std::collections::BTreeMap::new();
        let mut cards = Vec::with_capacity(graph.nodes.len());

        for (idx, node) in graph.nodes.iter().enumerate() {
            let meta = script_node_meta(&node.kind);
            let (w, h) = match node.id.as_str() {
                "bay_span" => (174.0, 114.0),
                "point_grid" => (178.0, 152.0),
                "clear_height" => (178.0, 126.0),
                "column_array" => (178.0, 160.0),
                "beam_span" => (178.0, 146.0),
                "collect_bay" => (168.0, 134.0),
                _ => (174.0, 136.0),
            };
            let (x, y) = if node.position_xy[0].is_finite()
                && node.position_xy[1].is_finite()
                && (node.position_xy[0] > 0.0 || node.position_xy[1] > 0.0)
            {
                (node.position_xy[0], node.position_xy[1])
            } else {
                let col = (idx % 4) as f64;
                let row = (idx / 4) as f64;
                (24.0 + col * 204.0, 48.0 + row * 190.0)
            };
            let (editable, params) = match &node.kind {
                ScriptNodeKind::ConstantNumber(v) => (VisualNodeEditable::Number(*v), Vec::new()),
                ScriptNodeKind::Formula { expr } => {
                    (VisualNodeEditable::Formula(expr.clone()), Vec::new())
                }
                _ => (VisualNodeEditable::None, meta.params),
            };
            let out_summary = eval
                .and_then(|res| res.outputs.get(&node.id))
                .map_or_else(|| "pending".to_owned(), format_script_value_short);

            rect_by_id.insert(
                node.id.clone(),
                NodeLayoutRect {
                    x,
                    y,
                    w,
                    h,
                    inputs: meta.inputs.clone(),
                    accent_hex: meta.accent_hex,
                },
            );
            cards.push(VisualNodeCardVm {
                id: node.id.clone(),
                label: node.label.clone(),
                category_tag: meta.category_tag,
                header_class: meta.header_class,
                accent_hex: meta.accent_hex,
                raw_x: x,
                raw_y: y,
                x: x / canvas_w * 100.0,
                y: y / canvas_h * 100.0,
                w: w / canvas_w * 100.0,
                h: h / canvas_h * 100.0,
                inputs: meta.inputs,
                params,
                editable,
                output_summary: out_summary,
            });
        }

        let mut wires = Vec::with_capacity(graph.edges.len());
        for (idx, edge) in graph.edges.iter().enumerate() {
            if let (Some(from_rect), Some(to_rect)) = (
                rect_by_id.get(&edge.from_node),
                rect_by_id.get(&edge.to_node),
            ) {
                let x0 = from_rect.x + from_rect.w;
                let y0 = from_rect.y + from_rect.h * 0.56;
                let port_idx = to_rect
                    .inputs
                    .iter()
                    .position(|p| *p == edge.to_port.as_str())
                    .unwrap_or(0);
                let port_count = to_rect.inputs.len().max(1);
                let frac = if port_count == 1 {
                    0.52
                } else {
                    0.38 + (port_idx as f64 / (port_count - 1) as f64) * 0.34
                };
                let x1 = to_rect.x;
                let y1 = to_rect.y + to_rect.h * frac;
                let ctrl = ((x1 - x0).abs() * 0.52).max(28.0);
                let path_d = format!(
                    "M {x0:.1} {y0:.1} C {:.1} {y0:.1}, {:.1} {y1:.1}, {x1:.1} {y1:.1}",
                    x0 + ctrl,
                    x1 - ctrl
                );
                wires.push(VisualWireVm {
                    key: format!("w-{idx}-{}-{}", edge.from_node, edge.to_node),
                    path_d,
                    stroke_hex: from_rect.accent_hex,
                    x0,
                    y0,
                    x1,
                    y1,
                });
            }
        }

        let mut topo = Vec::new();
        if let Some(res) = eval {
            for (i, nid) in res.eval_order.iter().enumerate() {
                let (cat_tag, badge_cls) = graph.nodes.iter().find(|n| &n.id == nid).map_or(
                    ("NODE", "badge-muted"),
                    |n| {
                        let meta = script_node_meta(&n.kind);
                        (meta.category_tag, meta.badge_class)
                    },
                );
                let output_text = res
                    .outputs
                    .get(nid)
                    .map_or_else(|| "—".to_owned(), format_script_value_short);
                topo.push(TopoRowVm {
                    step: i + 1,
                    node_id: nid.clone(),
                    category_tag: cat_tag,
                    badge_class: badge_cls,
                    output_text,
                });
            }
        }

        let emitted = eval.map_or(&[][..], |r| r.emitted_elements.as_slice());
        let cols = emitted
            .iter()
            .filter(|e| e.category.to_ascii_lowercase().contains("column"))
            .count();
        let beams = emitted
            .iter()
            .filter(|e| e.category.to_ascii_lowercase().contains("beam"))
            .count();
        let preview_items: Vec<(String, String, String)> = emitted
            .iter()
            .take(5)
            .map(|e| {
                (
                    e.name.clone(),
                    e.category.clone(),
                    format!("{:.2}×{:.2}×{:.2} m", e.size_m[0], e.size_m[1], e.size_m[2]),
                )
            })
            .collect();

        let raw_json = graph.to_json_pretty().unwrap_or_else(|_| "{}".to_owned());
        let json_lines: String = raw_json.lines().take(16).collect::<Vec<_>>().join("\n");

        (
            graph.nodes.len(),
            graph.edges.len(),
            eval.is_some(),
            emitted.len(),
            cols,
            beams,
            cards,
            wires,
            topo,
            preview_items,
            json_lines,
            app.theme,
        )
    };

    let (grid_minor, grid_major, wire_glow) = match theme {
        ThemeMode::Dark => (
            "rgba(148,163,184,0.08)",
            "rgba(148,163,184,0.16)",
            "rgba(15,23,42,0.75)",
        ),
        ThemeMode::Light => (
            "rgba(51,65,85,0.07)",
            "rgba(51,65,85,0.15)",
            "rgba(255,255,255,0.85)",
        ),
    };

    rsx! {
        div { class: "vscript-workspace",
            // Top bar: Script title, DAG status badge, Evaluate & Apply to Model actions.
            div { class: "vscript-topbar",
                div { class: "vscript-topbar-left",
                    span { class: "vscript-title",
                        "Parametric Bay Generator · {node_count} nodes · {edge_count} wires"
                    }
                    if is_valid {
                        span { class: "pill-badge badge-success tabular-nums",
                            "DAG VALID · 0 cycles · {emitted_count} elements ready"
                        }
                    } else {
                        span { class: "pill-badge badge-danger",
                            "DAG ERROR · Check inputs"
                        }
                    }
                }
                div { class: "vscript-topbar-actions",
                    button {
                        class: "btn vscript-action-btn vscript-eval-btn",
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.evaluate_visual_script() {
                                app.status_message = format!("Evaluate error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        IconPlay {}
                        span { "Evaluate" }
                    }
                    button {
                        class: "btn btn-active vscript-action-btn",
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.apply_visual_script_to_model() {
                                app.status_message = format!("Apply error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        span { "Apply to Model" }
                    }
                }
            }

            // Main split: Node-Graph Canvas (Left/Center) + Live Evaluation Inspector (Right).
            div { class: "vscript-body-grid",
                div { class: "studio-card vscript-canvas-card",
                    div { class: "card-header",
                        span { class: "card-title", "Parametric DAG Canvas" }
                        div { class: "vscript-legend",
                            span { class: "vscript-legend-item",
                                span { class: "vscript-dot", style: "background: #3b82f6;" }
                                "Input"
                            }
                            span { class: "vscript-legend-item",
                                span { class: "vscript-dot", style: "background: #f59e0b;" }
                                "Formula"
                            }
                            span { class: "vscript-legend-item",
                                span { class: "vscript-dot", style: "background: #10b981;" }
                                "Geometry"
                            }
                            span { class: "vscript-legend-item",
                                span { class: "vscript-dot", style: "background: #8b5cf6;" }
                                "BIM"
                            }
                        }
                    }

                    div {
                        class: "vscript-stage",
                        onmousemove: move |evt| {
                            let active_drag = dragging.read().clone();
                            if let Some((nid, sx, sy, ox, oy)) = active_drag {
                                let c = evt.client_coordinates();
                                let _ = state
                                    .write()
                                    .move_script_node(&nid, ox + (c.x - sx), oy + (c.y - sy));
                            }
                        },
                        onmouseup: move |_| {
                            if dragging.read().is_some() {
                                dragging.set(None);
                            }
                        },
                        onmouseleave: move |_| {
                            if dragging.read().is_some() {
                                dragging.set(None);
                            }
                        },
                        // SVG Grid + Cubic Bezier Wires Layer (`840 x 560` logical space).
                        svg {
                            class: "vscript-svg-layer",
                            view_box: "0 0 840 560",
                            preserve_aspect_ratio: "none",
                            // Vertical grid lines
                            for gx in (40..840).step_by(40) {
                                line {
                                    key: "vg-{gx}",
                                    x1: "{gx}",
                                    y1: "0",
                                    x2: "{gx}",
                                    y2: "560",
                                    stroke: if gx % 160 == 0 { grid_major } else { grid_minor },
                                    stroke_width: "1",
                                }
                            }
                            // Horizontal grid lines
                            for gy in (40..560).step_by(40) {
                                line {
                                    key: "hg-{gy}",
                                    x1: "0",
                                    y1: "{gy}",
                                    x2: "840",
                                    y2: "{gy}",
                                    stroke: if gy % 160 == 0 { grid_major } else { grid_minor },
                                    stroke_width: "1",
                                }
                            }
                            // Cubic Bezier wires with halo + crisp foreground + port dots
                            for wire in wire_vms {
                                g { key: "{wire.key}",
                                    path {
                                        d: "{wire.path_d}",
                                        fill: "none",
                                        stroke: "{wire_glow}",
                                        stroke_width: "5",
                                        stroke_linecap: "round",
                                    }
                                    path {
                                        d: "{wire.path_d}",
                                        fill: "none",
                                        stroke: "{wire.stroke_hex}",
                                        stroke_width: "2.2",
                                        stroke_linecap: "round",
                                    }
                                    circle {
                                        cx: "{wire.x0:.1}",
                                        cy: "{wire.y0:.1}",
                                        r: "4.2",
                                        fill: "{wire.stroke_hex}",
                                        stroke: "{wire_glow}",
                                        stroke_width: "1.5",
                                    }
                                    circle {
                                        cx: "{wire.x1:.1}",
                                        cy: "{wire.y1:.1}",
                                        r: "4.2",
                                        fill: "{wire.stroke_hex}",
                                        stroke: "{wire_glow}",
                                        stroke_width: "1.5",
                                    }
                                }
                            }
                        }

                        // Positioned Node Cards Layer
                        for card in node_vms {
                            {
                                let card_style = format!(
                                    "left: {:.2}%; top: {:.2}%; width: {:.2}%; min-height: {:.2}%;",
                                    card.x, card.y, card.w, card.h
                                );
                                let out_dot_style = format!("background: {};", card.accent_hex);
                                let drag_id = card.id.clone();
                                let drag_x = card.raw_x;
                                let drag_y = card.raw_y;
                                let edit_id = card.id.clone();
                                let editable = card.editable;
                                rsx! {
                                    div {
                                        key: "{card.id}",
                                        class: "vscript-node",
                                        style: "{card_style}",
                                        div {
                                            class: "vscript-node-header {card.header_class}",
                                            onmousedown: move |evt| {
                                                let c = evt.client_coordinates();
                                                dragging.set(Some((
                                                    drag_id.clone(),
                                                    c.x,
                                                    c.y,
                                                    drag_x,
                                                    drag_y,
                                                )));
                                            },
                                            span { class: "vscript-node-cat", "{card.category_tag}" }
                                            span { class: "vscript-node-title", "{card.label}" }
                                        }
                                        div { class: "vscript-node-body",
                                            if !card.inputs.is_empty() {
                                                div { class: "vscript-port-row",
                                                    for port in card.inputs {
                                                        span { class: "vscript-port-chip", "▸ {port}" }
                                                    }
                                                }
                                            }
                                            match editable {
                                                VisualNodeEditable::Number(val) => {
                                                    let display_val = num_draft
                                                        .read()
                                                        .as_ref()
                                                        .filter(|(id, _)| id == &edit_id)
                                                        .map_or_else(
                                                            || format!("{val:.2}"),
                                                            |(_, txt)| txt.clone(),
                                                        );
                                                    let nid_in = edit_id.clone();
                                                    let nid_blur = edit_id.clone();
                                                    rsx! {
                                                        div { class: "vscript-param-row",
                                                            span { class: "vscript-param-key", "value" }
                                                            input {
                                                                class: "vscript-inline-input tabular-nums",
                                                                r#type: "text",
                                                                value: "{display_val}",
                                                                onfocusin: move |_| state.write().set_text_input_focused(true),
                                                                onfocusout: move |_| {
                                                                    state.write().set_text_input_focused(false);
                                                                    if num_draft.read().as_ref().is_some_and(|(id, _)| id == &nid_blur) {
                                                                        num_draft.set(None);
                                                                    }
                                                                },
                                                                oninput: move |evt| {
                                                                    let raw = evt.value();
                                                                    num_draft.set(Some((nid_in.clone(), raw.clone())));
                                                                    if let Ok(parsed) = raw.trim().parse::<f64>()
                                                                        && parsed.is_finite()
                                                                    {
                                                                        let mut app = state.write();
                                                                        let _ = app.update_script_node_number(&nid_in, parsed);
                                                                        sync_bridge(&bridge.read(), &app);
                                                                    }
                                                                },
                                                            }
                                                        }
                                                    }
                                                }
                                                VisualNodeEditable::Formula(expr) => {
                                                    let display_expr = formula_draft
                                                        .read()
                                                        .as_ref()
                                                        .filter(|(id, _)| id == &edit_id)
                                                        .map_or(expr, |(_, txt)| txt.clone());
                                                    let nid_in = edit_id.clone();
                                                    let nid_blur = edit_id.clone();
                                                    rsx! {
                                                        div { class: "vscript-param-row",
                                                            span { class: "vscript-param-key", "expr" }
                                                            input {
                                                                class: "vscript-inline-input vscript-inline-formula",
                                                                r#type: "text",
                                                                value: "{display_expr}",
                                                                onfocusin: move |_| state.write().set_text_input_focused(true),
                                                                onfocusout: move |_| {
                                                                    state.write().set_text_input_focused(false);
                                                                    if formula_draft.read().as_ref().is_some_and(|(id, _)| id == &nid_blur) {
                                                                        formula_draft.set(None);
                                                                    }
                                                                },
                                                                oninput: move |evt| {
                                                                    let raw = evt.value();
                                                                    formula_draft.set(Some((nid_in.clone(), raw.clone())));
                                                                    let mut app = state.write();
                                                                    let _ = app.update_script_node_formula(&nid_in, raw);
                                                                    sync_bridge(&bridge.read(), &app);
                                                                },
                                                            }
                                                        }
                                                    }
                                                }
                                                VisualNodeEditable::None => rsx! {},
                                            }
                                            for (k, v) in card.params {
                                                div { class: "vscript-param-row",
                                                    span { class: "vscript-param-key", "{k}" }
                                                    span { class: "vscript-param-val tabular-nums", "{v}" }
                                                }
                                            }
                                        }
                                        div { class: "vscript-node-footer",
                                            span { class: "vscript-out-val tabular-nums", "→ {card.output_summary}" }
                                            span { class: "vscript-out-port",
                                                "out"
                                                span { class: "vscript-port-dot", style: "{out_dot_style}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Right: Live Evaluation Inspector
                div { class: "vscript-inspector-col",
                    // 1. Topological Execution Order
                    div { class: "studio-card vscript-insp-card",
                        div { class: "card-header",
                            span { class: "card-title", "Topological Execution" }
                            span { class: "pill-badge badge-success tabular-nums", "Kahn · {topo_rows.len()}" }
                        }
                        div { class: "vscript-topo-list",
                            for row in topo_rows {
                                div { key: "topo-{row.node_id}", class: "vscript-topo-row",
                                    span { class: "vscript-topo-step tabular-nums", "{row.step}" }
                                    span { class: "vscript-topo-id", "{row.node_id}" }
                                    span { class: "pill-badge {row.badge_class} vscript-topo-cat", "{row.category_tag}" }
                                    span { class: "vscript-topo-out tabular-nums", "{row.output_text}" }
                                }
                            }
                        }
                    }

                    // 2. Emitted BIM Elements Summary
                    div { class: "studio-card vscript-insp-card",
                        div { class: "card-header",
                            span { class: "card-title", "Evaluated BIM Output" }
                            span { class: "pill-badge badge-accent tabular-nums", "{emitted_count} specs" }
                        }
                        div { class: "vscript-kpi-strip",
                            div { class: "vscript-kpi",
                                span { class: "vscript-kpi-label", "Columns" }
                                span { class: "vscript-kpi-val tabular-nums", "{column_count}" }
                            }
                            div { class: "vscript-kpi",
                                span { class: "vscript-kpi-label", "Beams" }
                                span { class: "vscript-kpi-val tabular-nums", "{beam_count}" }
                            }
                            div { class: "vscript-kpi",
                                span { class: "vscript-kpi-label", "Atomic Tx" }
                                span { class: "vscript-kpi-val tabular-nums", "{emitted_count}" }
                            }
                        }
                        div { class: "vscript-emit-list",
                            for (name, cat, dims) in emitted_preview {
                                div { key: "emit-{name}", class: "vscript-emit-row",
                                    span { class: "vscript-emit-name", "{name}" }
                                    span { class: "vscript-emit-cat", "{cat}" }
                                    span { class: "vscript-emit-dims tabular-nums", "{dims}" }
                                }
                            }
                        }
                    }

                    // 3. JSON Graph Export Preview
                    div { class: "studio-card vscript-insp-card vscript-json-card",
                        div { class: "card-header",
                            span { class: "card-title", "Graph JSON (.aecr-script.json)" }
                            span { class: "pill-badge badge-muted", "UTF-8" }
                        }
                        pre { class: "vscript-json-pre", "{json_preview}" }
                    }
                }
            }
        }
    }
}

/// Full-canvas 2D Constraint Sketcher & Parametric Family Studio view.
#[component]
pub fn FamilyStudioView() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let fs = state.read().family_studio.clone();
    let dof = fs.dof_report;
    let dof_badge_class = if dof.degrees_of_freedom == 0 && !dof.under_constrained {
        "pill-badge badge-ok tabular-nums"
    } else {
        "pill-badge badge-warn tabular-nums"
    };
    let dof_badge_label = if dof.degrees_of_freedom == 0 && !dof.under_constrained {
        if dof.over_constrained {
            "0 DOF · Over-Constrained".to_owned()
        } else {
            "0 DOF · Fully Constrained".to_owned()
        }
    } else {
        format!("{} DOF · Under-Constrained", dof.degrees_of_freedom)
    };

    let active_form_slug = match fs.form_op {
        SketchFormOp::Extrude { .. } => "extrude",
        SketchFormOp::Revolve { .. } => "revolve",
        SketchFormOp::Sweep { .. } => "sweep",
        SketchFormOp::Loft { .. } => "loft",
        SketchFormOp::VoidCut { .. } => "void_cut",
    };

    let verts = if fs.solved_vertices.is_empty() {
        fs.sketch
            .points
            .iter()
            .map(|p| [p.x, p.y])
            .collect::<Vec<_>>()
    } else {
        fs.solved_vertices.clone()
    };

    // Map solved 2D vertices into a clean 480x300 SVG viewport with generous padding.
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (0.0_f64, 1.2_f64, 0.0_f64, 0.8_f64);
    for &[x, y] in &verts {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let span_x = (max_x - min_x).max(0.2);
    let span_y = (max_y - min_y).max(0.2);
    let scale = (360.0 / span_x).min(200.0 / span_y);
    let ox = 60.0 + (360.0 - span_x * scale) * 0.5;
    let oy = 250.0 - (200.0 - span_y * scale) * 0.5;
    let to_svg =
        |x: f64, y: f64| -> (f64, f64) { (ox + (x - min_x) * scale, oy - (y - min_y) * scale) };

    let mut poly_points = String::new();
    let mut svg_nodes: Vec<(usize, f64, f64, bool, f64, f64)> = Vec::with_capacity(verts.len());
    for (idx, &[x, y]) in verts.iter().enumerate() {
        let (sx, sy) = to_svg(x, y);
        if !poly_points.is_empty() {
            poly_points.push(' ');
        }
        let _ = write!(poly_points, "{sx:.1},{sy:.1}");
        let is_fixed = fs.sketch.points.get(idx).is_some_and(|p| p.fixed);
        svg_nodes.push((idx, sx, sy, is_fixed, x, y));
    }

    let volume_label = fs
        .last_volume_m3
        .map_or_else(|| "—".to_owned(), |v| format!("{v:.3} m³"));

    let mut apply_constraint = move |constraint: SketchConstraint| {
        let mut app = state.write();
        if let Err(err) = app.add_family_sketch_constraint(constraint) {
            app.status_message = format!("Constraint error: {err}");
        }
    };

    let form_btn_class = |slug: &'static str| -> &'static str {
        if active_form_slug == slug {
            "btn btn-primary"
        } else {
            "btn"
        }
    };

    rsx! {
        div { class: "studio-view-canvas",
            div { class: "view-header-bar",
                div { class: "view-title-block",
                    h2 { class: "view-title", "Family Studio — 2D Constraint Sketcher" }
                    span { class: "view-subtitle tabular-nums",
                        {format!(
                            "{} · {} pts · {} constraints · residual {:.2e} · vol {volume_label}",
                            fs.sketch.name,
                            fs.sketch.points.len(),
                            fs.sketch.constraints.len(),
                            dof.residual
                        )}
                    }
                }
                div { class: "view-actions",
                    span { class: "{dof_badge_class}", "{dof_badge_label}" }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.solve_family_sketch() {
                                app.status_message = format!("Solve error: {err}");
                            }
                        },
                        "Solve"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.build_family_form_preview() {
                                app.status_message = format!("Form build error: {err}");
                            }
                        },
                        "Build Form"
                    }
                    button {
                        class: "btn btn-primary",
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.place_custom_sketch_family([4.0, 2.0, 0.0]) {
                                app.status_message = format!("Place family error: {err}");
                            } else {
                                app.set_studio_view(StudioView::Model3D);
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Place in 3D"
                    }
                }
            }

            div { class: "studio-card",
                div { class: "card-header",
                    span { class: "card-title", "Constraint Toolstrip & 3D Form Op" }
                    div { class: "view-actions",
                        button {
                            class: "btn",
                            title: "Add Horizontal constraint (P0-P1)",
                            onclick: move |_| apply_constraint(SketchConstraint::Horizontal { p0: 0, p1: 1 }),
                            "H"
                        }
                        button {
                            class: "btn",
                            title: "Add Vertical constraint (P1-P2)",
                            onclick: move |_| apply_constraint(SketchConstraint::Vertical { p0: 1, p1: 2 }),
                            "V"
                        }
                        button {
                            class: "btn",
                            title: "Add Coincident constraint (P0=P0)",
                            onclick: move |_| apply_constraint(SketchConstraint::Coincident { p1: 0, p2: 0 }),
                            "Coincident"
                        }
                        button {
                            class: "btn",
                            title: "Add Parallel constraint (P0-P1 || P3-P2)",
                            onclick: move |_| apply_constraint(SketchConstraint::Parallel {
                                line1: (0, 1),
                                line2: (3, 2),
                            }),
                            "Parallel"
                        }
                        button {
                            class: "btn",
                            title: "Add Perpendicular constraint (P0-P1 ⊥ P1-P2)",
                            onclick: move |_| apply_constraint(SketchConstraint::Perpendicular {
                                a0: 0,
                                a1: 1,
                                b0: 1,
                                b1: 2,
                            }),
                            "Perp"
                        }
                        button {
                            class: "btn",
                            title: "Add Distance constraint (P0-P1 = 1.20 m)",
                            onclick: move |_| apply_constraint(SketchConstraint::Distance {
                                p0: 0,
                                p1: 1,
                                distance_m: 1.20,
                            }),
                            "Dist"
                        }
                        button {
                            class: "btn",
                            title: "Add Angle constraint (90 deg)",
                            onclick: move |_| apply_constraint(SketchConstraint::Angle {
                                line1: (0, 1),
                                line2: (0, 3),
                                angle_rad: std::f64::consts::FRAC_PI_2,
                            }),
                            "Angle"
                        }
                    }
                }
                div { class: "view-actions", style: "padding: 8px 12px; gap: 6px; flex-wrap: wrap;",
                    span { class: "pill-badge badge-muted", "Form Op" }
                    button {
                        class: form_btn_class("extrude"),
                        onclick: move |_| {
                            state.write().set_family_form_op(SketchFormOp::Extrude {
                                height_m: 1.60,
                                symmetric: false,
                            });
                        },
                        "Extrude"
                    }
                    button {
                        class: form_btn_class("revolve"),
                        onclick: move |_| {
                            state.write().set_family_form_op(SketchFormOp::Revolve {
                                axis_origin: [-0.25, 0.0, 0.0],
                                axis_dir: [0.0, 0.0, 1.0],
                                angle_rad: TAU,
                            });
                        },
                        "Revolve"
                    }
                    button {
                        class: form_btn_class("sweep"),
                        onclick: move |_| {
                            state.write().set_family_form_op(SketchFormOp::Sweep {
                                spine_3d: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]],
                                closed_spine: false,
                            });
                        },
                        "Sweep"
                    }
                    button {
                        class: form_btn_class("loft"),
                        onclick: move |_| {
                            state.write().set_family_form_op(SketchFormOp::Loft {
                                sections_3d: vec![
                                    vec![
                                        [0.0, 0.0, 0.0],
                                        [1.2, 0.0, 0.0],
                                        [1.2, 0.8, 0.0],
                                        [0.0, 0.8, 0.0],
                                    ],
                                    vec![
                                        [0.2, 0.1, 1.6],
                                        [1.0, 0.1, 1.6],
                                        [1.0, 0.7, 1.6],
                                        [0.2, 0.7, 1.6],
                                    ],
                                ],
                            });
                        },
                        "Loft"
                    }
                    button {
                        class: form_btn_class("void_cut"),
                        onclick: move |_| {
                            state.write().set_family_form_op(SketchFormOp::VoidCut {
                                host_height_m: 1.60,
                                void_profile_2d: vec![
                                    [0.25, 0.20],
                                    [0.95, 0.20],
                                    [0.95, 0.60],
                                    [0.25, 0.60],
                                ],
                                void_z_min_m: -0.10,
                                void_z_max_m: 1.70,
                            });
                        },
                        "VoidCut"
                    }
                }
            }

            div { style: "display: grid; grid-template-columns: 1.3fr 1fr; gap: 12px; min-height: 0; flex: 1;",
                div { class: "studio-card",
                    div { class: "card-header",
                        span { class: "card-title", "2D Parametric Sketch Canvas (XY Plane)" }
                        span { class: "pill-badge badge-muted tabular-nums", "Vol: {volume_label}" }
                    }
                    div { style: "padding: 12px; display: flex; justify-content: center; align-items: center;",
                        svg {
                            width: "480",
                            height: "300",
                            view_box: "0 0 480 300",
                            rect {
                                x: "0",
                                y: "0",
                                width: "480",
                                height: "300",
                                rx: "6",
                                fill: "var(--bg-canvas, #12151a)",
                                stroke: "var(--border-subtle, #2a303c)",
                            }
                            line {
                                x1: "20",
                                y1: "{oy:.1}",
                                x2: "460",
                                y2: "{oy:.1}",
                                stroke: "#334155",
                                stroke_width: "1",
                                stroke_dasharray: "4 4",
                            }
                            line {
                                x1: "{ox:.1}",
                                y1: "20",
                                x2: "{ox:.1}",
                                y2: "280",
                                stroke: "#334155",
                                stroke_width: "1",
                                stroke_dasharray: "4 4",
                            }
                            polygon {
                                points: "{poly_points}",
                                fill: "rgba(56, 189, 248, 0.16)",
                                stroke: "#38bdf8",
                                stroke_width: "2.2",
                            }
                            for (idx, sx, sy, is_fixed, x, y) in svg_nodes {
                                g {
                                    circle {
                                        cx: "{sx:.1}",
                                        cy: "{sy:.1}",
                                        r: if is_fixed { "6" } else { "4.5" },
                                        fill: if is_fixed { "#f59e0b" } else { "#38bdf8" },
                                        stroke: "#0f172a",
                                        stroke_width: "1.5",
                                    }
                                    text {
                                        x: "{sx + 8.0:.1}",
                                        y: "{sy - 6.0:.1}",
                                        fill: "#cbd5e1",
                                        font_size: "11",
                                        "P{idx} ({x:.2}, {y:.2})"
                                    }
                                }
                            }
                        }
                    }
                }

                div { class: "studio-card table-card",
                    div { class: "card-header",
                        span { class: "card-title", "Parametric Formula Matrix" }
                        span { class: "pill-badge badge-muted tabular-nums", "{fs.formula_rows.len()} params" }
                    }
                    if let Some(ref err_msg) = fs.formula_error {
                        div { class: "pill-badge badge-warn", style: "margin: 8px 12px;", "Cycle / Formula Error: {err_msg}" }
                    }
                    div { class: "card-scroll",
                        table { class: "studio-table",
                            thead {
                                tr {
                                    th { "Parameter" }
                                    th { "Formula" }
                                    th { class: "num-col", "Value" }
                                    th { "Unit" }
                                }
                            }
                            tbody {
                                for row in fs.formula_rows {
                                    {
                                        let formula_text = row.formula.unwrap_or_else(|| "—".to_owned());
                                        rsx! {
                                            tr {
                                                td { class: "mono-cell", "{row.name}" }
                                                td { class: "mono-cell", "{formula_text}" }
                                                td { class: "num-col tabular-nums", "{row.value:.3}" }
                                                td { "{row.unit}" }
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

#[cfg(test)]
mod tests {
    use aecr_pig::{
        ActorId, Command, ContentHash, ElementGuid, NodeId, NodeKind, NodePayload, PigNode,
    };

    use super::{extract_plan_viewport_scene, project_clash_reticle_pct};
    use crate::error::AppError;
    use crate::state::AppState;

    #[test]
    fn plan_viewport_extracts_live_grids_elements_and_updates_on_edit_add_delete()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let scene = extract_plan_viewport_scene(state.bus.graph(), &state.selected);
        assert_eq!(scene.level_name, "Level 02");
        assert_eq!(scene.grids.len(), 7);
        assert_eq!(scene.columns.len(), 12);
        assert_eq!(scene.beams.len(), 7);
        assert_eq!(scene.walls.len(), 3);
        assert_eq!(scene.slabs.len(), 1);
        assert_eq!(scene.callouts.len(), 1);
        assert_eq!(scene.callouts[0].label, "C-204");

        // Add a new GridAxis '5' at X = 24.0 m and verify live plan updates.
        let grid5_id = state.next_node_id();
        state.apply_command(
            "test",
            Command::UpsertNode {
                node: PigNode {
                    id: grid5_id,
                    guid: ElementGuid::from_seed(b"test-grid-5"),
                    name: "Grid 5".to_owned(),
                    kind: NodeKind::Datum,
                    inputs: Vec::new(),
                    anchors: Vec::new(),
                    payload: NodePayload::GridAxis {
                        start: [24.0, -1.2],
                        end: [24.0, 13.2],
                        label: "5".to_owned(),
                    },
                    content_hash: ContentHash::ZERO,
                },
            },
        )?;
        let scene_added = extract_plan_viewport_scene(state.bus.graph(), &state.selected);
        assert_eq!(scene_added.grids.len(), 8);
        assert!(scene_added.grids.iter().any(|g| g.label == "5"));

        // Delete Column C-204 and verify column disappears from Level 02 plan.
        state.select_node(Some(NodeId(14)));
        let _ = state.delete_selected()?;
        let scene_deleted = extract_plan_viewport_scene(state.bus.graph(), &state.selected);
        assert_eq!(scene_deleted.columns.len(), 11);
        assert!(scene_deleted.callouts.is_empty());

        // Select a Beam on Level 02 and verify dynamic highlight & callout.
        let b204_id = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Beam B-204")
            .map(|n| n.id)
            .ok_or_else(|| AppError::InvalidInput("missing Beam B-204".to_owned()))?;
        state.select_node(Some(b204_id));
        let scene_beam = extract_plan_viewport_scene(state.bus.graph(), &state.selected);
        assert_eq!(scene_beam.callouts.len(), 1);
        assert_eq!(scene_beam.callouts[0].label, "B-204");
        assert!(
            scene_beam
                .beams
                .iter()
                .any(|b| b.node_id == b204_id && b.selected)
        );

        // Add an unlinked wall at Level 02 elevation and verify it appears in plan.
        let ts = state.alloc_timestamp();
        let wall_id = state.next_node_id();
        let _ = state.bus.apply(
            ActorId::new("test"),
            ts,
            Command::UpsertNode {
                node: PigNode {
                    id: wall_id,
                    guid: ElementGuid::from_seed(b"test-plan-wall"),
                    name: "Partition Wall P-201".to_owned(),
                    kind: NodeKind::SolidFeature,
                    inputs: vec![NodeId(2)],
                    anchors: Vec::new(),
                    payload: NodePayload::BoxSolid {
                        origin: [6.0, 3.0, 3.82],
                        size: [6.0, 0.20, 3.0],
                    },
                    content_hash: ContentHash::ZERO,
                },
            },
        )?;
        let scene_wall = extract_plan_viewport_scene(state.bus.graph(), &state.selected);
        assert_eq!(scene_wall.walls.len(), 4);
        assert!(scene_wall.walls.iter().any(|w| w.node_id == wall_id));
        Ok(())
    }

    #[test]
    fn clash_reticle_projects_active_clash_within_viewport_bounds() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let clash1 = state
            .active_clash()
            .cloned()
            .ok_or_else(|| AppError::InvalidInput("missing default active clash".to_owned()))?;
        let pct1 = project_clash_reticle_pct(
            &state.camera,
            state.effective_origin_shift_m(),
            clash1.clash_point,
            616,
            233,
        )
        .ok_or_else(|| AppError::InvalidInput("expected CLASH-0001 to project".to_owned()))?;
        assert!((pct1.0 - 39.58).abs() < 1.0 && (pct1.1 - 51.43).abs() < 1.0);

        state.select_and_focus_clash("CLASH-0002")?;
        let clash2 = state
            .active_clash()
            .cloned()
            .ok_or_else(|| AppError::InvalidInput("missing CLASH-0002".to_owned()))?;
        let pct2 = project_clash_reticle_pct(
            &state.camera,
            state.effective_origin_shift_m(),
            clash2.clash_point,
            594,
            244,
        )
        .ok_or_else(|| AppError::InvalidInput("focused CLASH-0002 failed projection".to_owned()))?;
        assert!((pct2.0 - 50.0).abs() < 1.0 && (pct2.1 - 50.0).abs() < 1.0);
        Ok(())
    }

    #[test]
    fn ortho_view_modes_extract_live_section_elevation_and_callout_from_pig() -> Result<(), AppError>
    {
        use super::{OrthoElemKind, extract_ortho_xz_scene};
        use crate::state::OrthoViewMode;

        let mut state = AppState::with_demo_scene()?;
        assert_eq!(state.ortho_view_mode, OrthoViewMode::Plan);

        // Section A–A: live levels (L01..Roof), grids (1..4), cut slabs/columns/beams, and selection highlight.
        state.set_ortho_view_mode(OrthoViewMode::SectionAA);
        let section =
            extract_ortho_xz_scene(state.bus.graph(), &state.selected, OrthoViewMode::SectionAA);
        assert!(!section.is_empty);
        assert!(section.levels.len() >= 4, "expected L01..Roof levels");
        assert!(section.grids.len() >= 4, "expected Grid 1..4 axes");
        assert!(
            section
                .elements
                .iter()
                .any(|e| e.kind == OrthoElemKind::Slab && e.is_cut),
            "expected cut slabs in Section A–A"
        );
        assert!(
            section
                .elements
                .iter()
                .any(|e| e.kind == OrthoElemKind::Column && e.selected),
            "expected selected Column C-204 highlighted in Section A–A"
        );
        assert!(
            section
                .elements
                .iter()
                .any(|e| e.kind == OrthoElemKind::Beam),
            "expected structural beams in Section A–A"
        );

        // North Elevation: exterior projection with grids 1–4, levels, ground line, and selection sync.
        state.set_ortho_view_mode(OrthoViewMode::NorthElevation);
        let elev = extract_ortho_xz_scene(
            state.bus.graph(),
            &state.selected,
            OrthoViewMode::NorthElevation,
        );
        assert!(!elev.is_empty);
        assert!(elev.ground_y.is_some());
        assert_eq!(elev.grids.len(), 4);
        assert!(elev.levels.len() >= 4);
        assert!(elev.elements.iter().any(|e| e.selected));

        // Callout: zoomed 1:20 detail around Column C-204 with exact mm dimensions.
        state.set_ortho_view_mode(OrthoViewMode::Callout);
        let callout =
            extract_ortho_xz_scene(state.bus.graph(), &state.selected, OrthoViewMode::Callout);
        assert!(!callout.is_empty);
        assert!(
            callout
                .elements
                .iter()
                .any(|e| e.node_id == NodeId(14) && e.selected)
        );
        assert!(
            callout
                .dims
                .iter()
                .flat_map(|d| d.labels.iter())
                .any(|l| l.text.contains("mm")),
            "expected exact mm dimension labels in Callout"
        );
        Ok(())
    }
}
