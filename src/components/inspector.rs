//! Canonical `288px` docked Right Inspector with zero duplication.
//!
//! - When `active_tool != AuthoringTool::Select`, switches to active tool placement mode
//!   (`Family`, `Type`, `Material`, `Reference Level`, `Offset`, `Chain`, `Cancel (Esc)`).
//! - When `active_tool == AuthoringTool::Select`, displays selected element header and
//!   `Properties | Results | Meta` tabs.

use std::collections::BTreeMap;

use aecr_arch::WallSpec;
use aecr_pig::{FamilyParamValue, NodeId, NodePayload, PigNode, SnapKind};
use aecr_view::SectionBox;
use dioxus_native::prelude::*;
use serde::Deserialize as _;

use crate::authoring::{AuthoringTool, WallLocationLine};
use crate::civil_detail::{
    CivilSewerageSummary, PAD_ELEVATION_M, ROAD_WIDTH_M, SewerCodePreset,
    compute_meridian_sewerage_summary, meridian_civil_site,
};
use crate::components::icons::IconTrash;
use crate::electrical_detail::{ElectricalElementKind, meridian_electrical_system};
use crate::error::AppError;
use crate::io::{export_member_rebar_ifc43, export_with_dialog_status};
use crate::mep_detail::{MepElementKind, meridian_mep_system};
use crate::rebar_detail::{
    beam_ec2_capacities_for_payload, build_member_rebar_schedule, resolve_member_forces,
};
use crate::state::{AppState, InspectorTab};
use crate::thermal_detail::{ThermalOrientation, meridian_thermal_envelope};
use crate::units::{DisplayUnitSystem, format_input_si, parse_length_to_si};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Canonical `288px` right-docked Property & Tool Placement Inspector.
#[component]
pub fn Inspector() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut chain_enabled = use_signal(|| true);

    let (
        active_tool,
        active_tab,
        selected_node,
        selected_nodes,
        has_selection,
        load_case,
        pending_start,
        preview_cursor,
        last_snap,
        show_rebar_cages,
        show_mep_systems,
        show_civil_site,
        show_electrical,
        show_thermal_envelope,
        section_enabled,
        section_box,
    ) = {
        let app = state.read();
        let node = app
            .primary_selected()
            .and_then(|id| app.bus.graph().get(id).cloned());
        let multi_nodes: Vec<PigNode> = if !app.selected_ids.is_empty() {
            app.selected_ids
                .iter()
                .filter_map(|id| app.bus.graph().get(*id).cloned())
                .collect()
        } else {
            app.selected
                .iter()
                .filter_map(|id| app.bus.graph().get(*id).cloned())
                .collect()
        };
        (
            app.authoring.active_tool,
            app.inspector_tab,
            node,
            multi_nodes,
            !app.selected.is_empty(),
            app.active_load_case.clone(),
            app.authoring.pending_start,
            app.authoring.preview_cursor,
            app.authoring.last_snap,
            app.show_rebar_cages,
            app.show_mep_systems,
            app.show_civil_site,
            app.show_electrical,
            app.show_thermal_envelope,
            app.section_enabled,
            app.section_box,
        )
    };

    // Dedicated Place Family mode driven by the 54-Family Parametric Library.
    if active_tool == AuthoringTool::PlaceFamily {
        let family_panel = {
            let app = state.read();
            let fam_id = app.active_family_id.clone();
            let type_id = app.active_family_type_id.clone();
            let active_level_name = app.placement_level_name.clone();
            let rotation_deg = app.placement_rotation_deg;
            let offset_mm = app.placement_offset_mm;
            let level_choices = collect_placement_levels(&app);
            app.family_catalog.family(&fam_id).map(|def| {
                let active_type = def
                    .types
                    .get(&type_id)
                    .or_else(|| def.types.values().next());
                let resolved_type_id = active_type
                    .map(|t| t.type_id.clone())
                    .unwrap_or_else(|| type_id.clone());

                let params = app.effective_active_family_params();

                let mut dim_fields: Vec<(&'static str, &'static str, String, f64)> = Vec::new();
                if let Some(w) = params
                    .get("width_m")
                    .and_then(FamilyParamValue::as_length_m)
                {
                    let step = if w <= 0.65 { 0.05 } else { 0.10 };
                    dim_fields.push(("Width", "width_m", format_mm(w), step));
                }
                for (key, lbl) in [
                    ("length_m", "Length"),
                    ("span_m", "Span"),
                    ("depth_m", "Depth"),
                    ("thickness_m", "Thick."),
                ] {
                    if let Some(val_m) = params.get(key).and_then(FamilyParamValue::as_length_m) {
                        let step = if key == "thickness_m" || val_m <= 0.80 {
                            0.05
                        } else {
                            0.10
                        };
                        dim_fields.push((lbl, key, format_mm(val_m), step));
                        break;
                    }
                }
                if let Some(h) = params
                    .get("height_m")
                    .and_then(FamilyParamValue::as_length_m)
                {
                    let step = if h <= 0.80 { 0.05 } else { 0.10 };
                    dim_fields.push(("Height", "height_m", format_mm(h), step));
                }
                if let Some(dia) = params
                    .get("diameter_m")
                    .and_then(FamilyParamValue::as_length_m)
                {
                    dim_fields.push(("Diameter", "diameter_m", format_mm(dia), 0.05));
                } else if let Some(r) = params
                    .get("radius_m")
                    .and_then(FamilyParamValue::as_length_m)
                {
                    dim_fields.push(("Diameter", "radius_m", format_mm(r * 2.0), 0.025));
                }

                let material_str = params
                    .get("material")
                    .and_then(|v| match v {
                        FamilyParamValue::Material(m) | FamilyParamValue::Text(m) => {
                            Some(humanize_identifier(m))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| "Standard".to_owned());

                let types_list: Vec<(String, String)> = def
                    .types
                    .values()
                    .map(|ft| (ft.type_id.clone(), ft.name.clone()))
                    .collect();

                (
                    def.family_id.clone(),
                    def.name.clone(),
                    def.category.display_label(),
                    def.hosted,
                    resolved_type_id,
                    dim_fields,
                    material_str,
                    active_level_name,
                    rotation_deg,
                    offset_mm,
                    level_choices,
                    types_list,
                )
            })
        };

        if let Some((
            fam_id,
            fam_name,
            cat_label,
            hosted,
            resolved_type_id,
            dim_fields,
            material_str,
            active_level_name,
            rotation_deg,
            offset_mm,
            level_choices,
            types_list,
        )) = family_panel
        {
            let sub_hint = if hosted {
                format!("{resolved_type_id} · Click wall to place")
            } else {
                format!("{resolved_type_id} · Click viewport to place")
            };
            return rsx! {
                aside { class: "studio-inspector",
                    div { class: "inspector-elem-header",
                        div { class: "inspector-elem-title-row",
                            span { class: "inspector-elem-name", "{fam_name}" }
                            span { class: "pill-badge badge-accent", "ACTIVE TOOL" }
                        }
                        span { class: "inspector-elem-sub", "{sub_hint}" }
                    }

                    div { class: "inspector-scroll",
                        div { class: "section-subtitle-row",
                            span { class: "section-subtitle", "Family Type" }
                            button {
                                class: "lib-type-pill",
                                title: "Clone active family type with parametric formulas",
                                onclick: move |_| {
                                    let mut app = state.write();
                                    let next_idx = app
                                        .family_catalog
                                        .family(&app.active_family_id)
                                        .map_or(1, |f| f.types.len() + 1);
                                    let new_name = format!("Custom Type {next_idx}");
                                    if let Err(err) = app.clone_active_family_type(&new_name, None) {
                                        app.status_message = format!("Clone error: {err}");
                                    }
                                    sync_bridge(&bridge.read(), &app);
                                },
                                "+ Clone Type"
                            }
                        }
                        div { class: "inspector-type-pills",
                            for (tid, tname) in types_list {
                                {
                                    let is_active = tid == resolved_type_id;
                                    let pill_cls = if is_active {
                                        "lib-type-pill lib-type-pill-active"
                                    } else {
                                        "lib-type-pill"
                                    };
                                    let fid_click = fam_id.clone();
                                    let tid_click = tid.clone();
                                    rsx! {
                                        button {
                                            key: "insp-type-{tid}",
                                            class: "{pill_cls}",
                                            onclick: move |_| {
                                                let mut app = state.write();
                                                app.select_library_family(&fid_click, &tid_click);
                                                sync_bridge(&bridge.read(), &app);
                                            },
                                            "{tname}"
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "section-subtitle", "Ref Level" }
                        div { class: "inspector-type-pills",
                            for (lvl_name, short_label) in level_choices {
                                {
                                    let is_active =
                                        lvl_name.eq_ignore_ascii_case(&active_level_name);
                                    let pill_cls = if is_active {
                                        "lib-type-pill lib-type-pill-active"
                                    } else {
                                        "lib-type-pill"
                                    };
                                    let lvl_click = lvl_name.clone();
                                    rsx! {
                                        button {
                                            key: "insp-lvl-{lvl_name}",
                                            class: "{pill_cls}",
                                            onclick: move |_| {
                                                let mut app = state.write();
                                                app.set_placement_level(&lvl_click);
                                                sync_bridge(&bridge.read(), &app);
                                            },
                                            "{short_label}"
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "section-subtitle", "Rotation" }
                        div { class: "inspector-type-pills",
                            for deg in [0_u16, 90, 180, 270] {
                                {
                                    let is_active = rotation_deg == deg;
                                    let pill_cls = if is_active {
                                        "lib-type-pill lib-type-pill-active"
                                    } else {
                                        "lib-type-pill"
                                    };
                                    rsx! {
                                        button {
                                            key: "insp-rot-{deg}",
                                            class: "{pill_cls}",
                                            onclick: move |_| {
                                                let mut app = state.write();
                                                app.set_placement_rotation_deg(deg);
                                                sync_bridge(&bridge.read(), &app);
                                            },
                                            "{deg}°"
                                        }
                                    }
                                }
                            }
                        }

                        div { class: "section-subtitle", "Parametric Dimensions" }
                        div { class: "form-grid",
                            span { class: "field-label", "Category" }
                            span { class: "field-value-mono", "{cat_label}" }
                            for (lbl, param_key, val_str, step_m) in dim_fields {
                                span { key: "dim-lbl-{param_key}", class: "field-label", "{lbl}" }
                                div { class: "dim-stepper",
                                    button {
                                        class: "dim-step-btn",
                                        title: "Decrease {lbl}",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            app.adjust_family_length_param(param_key, -step_m);
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        "-"
                                    }
                                    span { class: "dim-step-val tabular-nums", "{val_str}" }
                                    button {
                                        class: "dim-step-btn",
                                        title: "Increase {lbl}",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            app.adjust_family_length_param(param_key, step_m);
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        "+"
                                    }
                                }
                            }
                            span { class: "field-label", "Material" }
                            span { class: "field-value-mono truncate", "{material_str}" }
                            span { class: "field-label", "Offset" }
                            div { class: "dim-stepper",
                                button {
                                    class: "dim-step-btn",
                                    title: "Decrease Offset",
                                    onclick: move |_| {
                                        let mut app = state.write();
                                        app.adjust_placement_offset_mm(-50);
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    "-"
                                }
                                span { class: "dim-step-val tabular-nums", "{offset_mm} mm" }
                                button {
                                    class: "dim-step-btn",
                                    title: "Increase Offset",
                                    onclick: move |_| {
                                        let mut app = state.write();
                                        app.adjust_placement_offset_mm(50);
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    "+"
                                }
                            }
                            span { class: "field-label", "Placement" }
                            span { class: "field-value-mono",
                                if hosted { "Hosted (Auto Wall)" } else { "Click-to-Place" }
                            }
                        }
                    }

                    div { class: "inspector-footer",
                        button {
                            class: "btn",
                            onclick: move |_| {
                                let mut app = state.write();
                                let z = app.placement_level_z_m();
                                let target = app
                                    .authoring
                                    .preview_cursor
                                    .map_or([3.0, -3.0, z], |c| [c[0], c[1], z]);
                                if let Err(err) = app.handle_viewport_world_click(target) {
                                    app.status_message = format!("Place error: {err}");
                                }
                                sync_bridge(&bridge.read(), &app);
                            },
                            "Place at Plaza"
                        }
                        button {
                            class: "btn btn-danger",
                            onclick: move |_| {
                                let mut app = state.write();
                                app.cancel_authoring_tool();
                                sync_bridge(&bridge.read(), &app);
                            },
                            "Cancel (Esc)"
                        }
                    }
                }
            };
        }
    }

    // Tool Placement Mode: zero duplication with canvas!
    if active_tool != AuthoringTool::Select {
        let (title, family, type_name, material, ref_level, offset_mm) =
            tool_placement_defaults(active_tool);
        let is_chain = *chain_enabled.read();
        let snap_label = last_snap
            .map(|s| snap_kind_label(s.kind))
            .unwrap_or("Endpoint");
        let prompt_hint = if pending_start.is_some() {
            format!("Pick end point on Level 02 work plane (Snap: {snap_label})")
        } else {
            "Pick start point on Level 02 work plane".to_owned()
        };

        return rsx! {
            aside { class: "studio-inspector",
                div { class: "inspector-elem-header",
                    div { class: "inspector-elem-title-row",
                        span { class: "inspector-elem-name", "{title}" }
                        span { class: "pill-badge badge-accent", "ACTIVE TOOL" }
                    }
                    span { class: "inspector-elem-sub", "{prompt_hint}" }
                }

                div { class: "inspector-scroll",
                    div { class: "section-subtitle", "Placement Parameters" }
                    div { class: "form-grid",
                        span { class: "field-label", "Family" }
                        div { class: "inspector-select-field",
                            span { class: "truncate", "{family}" }
                            span { class: "inspector-select-caret", "▾" }
                        }
                        span { class: "field-label", "Type" }
                        div { class: "inspector-select-field",
                            span { class: "truncate", "{type_name}" }
                            span { class: "inspector-select-caret", "▾" }
                        }
                        span { class: "field-label", "Material" }
                        div { class: "inspector-select-field",
                            span { class: "truncate", "{material}" }
                            span { class: "inspector-select-caret", "▾" }
                        }
                        span { class: "field-label", "Ref Level" }
                        div { class: "inspector-select-field",
                            span { class: "truncate", "{ref_level}" }
                            span { class: "inspector-select-caret", "▾" }
                        }
                        span { class: "field-label", "Offset" }
                        div { class: "inspector-input-field tabular-nums", "{offset_mm}" }
                        span { class: "field-label", "Chain" }
                        div { class: "inspector-switch-row",
                            button {
                                class: if is_chain { "pill-switch pill-switch-on" } else { "pill-switch" },
                                onclick: move |_| {
                                    let next = !*chain_enabled.read();
                                    chain_enabled.set(next);
                                },
                                span { class: "pill-switch-thumb" }
                            }
                            span { class: "field-value-mono",
                                if is_chain { "On" } else { "Off" }
                            }
                        }
                    }

                    if let Some(pt) = pending_start {
                        {
                            let end_pt = preview_cursor
                                .or_else(|| last_snap.map(|s| s.point))
                                .unwrap_or([pt[0] + 6.0, pt[1], pt[2]]);
                            let span_m = (end_pt[0] - pt[0])
                                .hypot(end_pt[1] - pt[1])
                                .hypot(end_pt[2] - pt[2]);
                            let span_label = format_mm(span_m);
                            rsx! {
                                div { class: "section-subtitle", "Active Anchor" }
                                div { class: "form-grid",
                                    span { class: "field-label", "Start XYZ" }
                                    span { class: "field-value-mono tabular-nums",
                                        "({pt[0] * 1000.0:.0}, {pt[1] * 1000.0:.0}, {pt[2] * 1000.0:.0}) mm"
                                    }
                                    span { class: "field-label", "End XYZ" }
                                    span { class: "field-value-mono tabular-nums",
                                        "({end_pt[0] * 1000.0:.0}, {end_pt[1] * 1000.0:.0}, {end_pt[2] * 1000.0:.0}) mm"
                                    }
                                    span { class: "field-label", "Span" }
                                    span { class: "field-value-mono tabular-nums", "{span_label}" }
                                    span { class: "field-label", "Snap" }
                                    span { class: "pill-badge badge-success", "{snap_label}" }
                                }
                            }
                        }
                    }
                }

                div { class: "inspector-footer",
                    button {
                        class: "btn btn-danger",
                        onclick: move |_| {
                            let mut app = state.write();
                            app.cancel_authoring_tool();
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Cancel (Esc)"
                    }
                }
            }
        };
    }

    let tab_cls = |t: InspectorTab| -> &'static str {
        if active_tab == t {
            "card-tab card-tab-active"
        } else {
            "card-tab"
        }
    };

    let is_multi_select = selected_nodes.len() > 1;
    let (shared_category, shared_level) = if is_multi_select {
        summarize_multi_selection(&selected_nodes)
    } else {
        (String::new(), String::new())
    };

    let (elem_title, elem_sub, header_badge) = if show_mep_systems {
        (
            "Meridian MEP Systems".to_owned(),
            "AHU-01 · L02/L03 Plenums · CHW + Fire".to_owned(),
            Some("mepr 0.2".to_owned()),
        )
    } else if show_civil_site {
        (
            "Meridian Civil Site".to_owned(),
            "TIN 0.5m · Road Corridor · OSD Pond".to_owned(),
            Some("aecr-civil".to_owned()),
        )
    } else if show_electrical {
        (
            "Meridian Electrical".to_owned(),
            "11 kV / 415 V · 1000 kVA · 3-Storey".to_owned(),
            Some("ELECTR 0.2".to_owned()),
        )
    } else if show_thermal_envelope {
        (
            "Meridian Thermal".to_owned(),
            "OTTV · RTTV · ASHRAE RTS · 3-Storey".to_owned(),
            Some("MEPR 0.2".to_owned()),
        )
    } else if is_multi_select {
        (
            format!("MULTI-SELECTION ({} elements)", selected_nodes.len()),
            format!("{shared_category} · {shared_level}"),
            Some(format!("{} sel", selected_nodes.len())),
        )
    } else {
        match &selected_node {
            Some(node) => (
                node.name.clone(),
                infer_element_subtitle(&node.name),
                Some(format!("#{}", node.id.get())),
            ),
            None => (
                "No Selection".to_owned(),
                "Pick an element in 3D or Browser".to_owned(),
                None,
            ),
        }
    };

    rsx! {
        aside { class: "studio-inspector",
            div { class: "inspector-elem-header",
                div { class: "inspector-elem-title-row",
                    span { class: "inspector-elem-name truncate", "{elem_title}" }
                    if let Some(badge) = header_badge {
                        span { class: "pill-badge badge-accent tabular-nums", "{badge}" }
                    }
                }
                span { class: "inspector-elem-sub", "{elem_sub}" }
            }

            div { class: "card-tabs",
                button {
                    class: tab_cls(InspectorTab::Properties),
                    onclick: move |_| state.write().set_inspector_tab(InspectorTab::Properties),
                    "Properties"
                }
                button {
                    class: tab_cls(InspectorTab::Results),
                    onclick: move |_| state.write().set_inspector_tab(InspectorTab::Results),
                    "Results"
                }
                button {
                    class: tab_cls(InspectorTab::Meta),
                    onclick: move |_| state.write().set_inspector_tab(InspectorTab::Meta),
                    "Meta"
                }
            }

            div { class: "inspector-scroll",
                if show_mep_systems && active_tab != InspectorTab::Meta {
                    {render_mep_telemetry_panel()}
                } else if show_civil_site && active_tab != InspectorTab::Meta {
                    {render_civil_telemetry_panel(state)}
                } else if show_electrical && active_tab != InspectorTab::Meta {
                    {render_electrical_telemetry_panel()}
                } else if show_thermal_envelope && active_tab != InspectorTab::Meta {
                    {render_thermal_telemetry_panel()}
                } else {
                match active_tab {
                    InspectorTab::Properties => {
                        let show_section_card = section_enabled
                            && !show_mep_systems
                            && !show_civil_site
                            && !show_electrical
                            && !show_thermal_envelope;
                        if is_multi_select {
                            let count = selected_nodes.len();
                            let preview_names: Vec<(u64, String)> = selected_nodes
                                .iter()
                                .take(6)
                                .map(|n| (n.id.get(), n.name.clone()))
                                .collect();
                            let extra_count = count.saturating_sub(preview_names.len());
                            rsx! {
                                div { class: "section-subtitle", "MULTI-SELECTION ({count} elements)" }
                                div { class: "form-grid form-grid-spec",
                                    span { class: "field-label", "Category" }
                                    span { class: "field-value-mono", "{shared_category}" }
                                    span { class: "field-label", "Level" }
                                    span { class: "field-value-mono", "{shared_level}" }
                                    span { class: "field-label", "Count" }
                                    span { class: "field-value-mono tabular-nums", "{count} element(s)" }
                                }
                                div { class: "section-subtitle", "Batch Actions" }
                                div { class: "multi-select-actions",
                                    button {
                                        class: "btn btn-block",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            if let Err(err) = app.copy_selected_to_clipboard() {
                                                app.status_message = format!("Copy error: {err}");
                                            }
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        "Copy Selected"
                                    }
                                    button {
                                        class: "btn btn-block",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            if let Err(err) = app.shift_selected_level_z(3.6) {
                                                app.status_message = format!("Shift level error: {err}");
                                            }
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        "Shift Level (+3.6 m)"
                                    }
                                    button {
                                        class: "btn btn-danger btn-block",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            if let Err(err) = app.delete_selected() {
                                                app.status_message = format!("Delete error: {err}");
                                            }
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        IconTrash {}
                                        span { "Delete Selected" }
                                    }
                                }
                                div { class: "section-subtitle", "Selected Elements" }
                                div { class: "multi-select-list",
                                    for (nid, name) in preview_names {
                                        div {
                                            key: "ms-{nid}",
                                            class: "multi-select-row",
                                            span { class: "truncate", "{name}" }
                                            span { class: "field-value-mono tabular-nums", "#{nid}" }
                                        }
                                    }
                                    if extra_count > 0 {
                                        div { class: "empty-hint", "+{extra_count} more element(s)" }
                                    }
                                }
                            }
                        } else if let Some(node) = selected_node.clone() {
                            let specs =
                                structural_specs_for(&node.name, &node.payload, show_rebar_cages);
                            let rebar_schedule = if show_rebar_cages {
                                build_member_rebar_schedule(&node).ok().flatten()
                            } else {
                                None
                            };
                            let export_node = node.clone();
                            rsx! {
                                div { class: "section-subtitle", "Structural Specification" }
                                div { class: "form-grid form-grid-spec",
                                    span { class: "field-label", "Section" }
                                    span { class: "field-value-mono tabular-nums", "{specs.section}" }
                                    span { class: "field-label", "Material" }
                                    span { class: "field-value-mono", "{specs.material}" }
                                    span { class: "field-label", "{specs.level_1_label}" }
                                    span { class: "field-value-mono", "{specs.level_1_value}" }
                                    span { class: "field-label", "{specs.level_2_label}" }
                                    span { class: "field-value-mono", "{specs.level_2_value}" }
                                    span { class: "field-label", "Height" }
                                    span { class: "field-value-mono tabular-nums", "{specs.height}" }
                                    span { class: "field-label", "Rebar" }
                                    span { class: "field-value-mono", "{specs.rebar}" }
                                }
                                if let Some(sched) = rebar_schedule {
                                    {
                                        let export_ref = sched.member_ref.clone();
                                        rsx! {
                                            div { class: "section-subtitle section-subtitle-action rebar-schedule-subtitle",
                                                span { "BS 8666:2020 Bar Schedule" }
                                                button {
                                                    class: "btn-compact-export",
                                                    r#type: "button",
                                                    title: "Export BS 8666:2020 3D rebar cage as IFC4.3",
                                                    onclick: move |_| {
                                                        let mut app = state.write();
                                                        let default_name = format!(
                                                            "aecr_rebar_{}.ifc",
                                                            export_ref.to_ascii_lowercase().replace('-', "")
                                                        );
                                                        export_with_dialog_status(
                                                            &mut app,
                                                            &default_name,
                                                            "IFC4.3 STEP",
                                                            &["ifc"],
                                                            "IFC4.3 Rebar",
                                                            "IFC4.3 Rebar",
                                                            |_st, path| export_member_rebar_ifc43(&export_node, path),
                                                        );
                                                    },
                                                    "Export IFC4.3"
                                                }
                                            }
                                            div { class: "rebar-schedule-card",
                                                div { class: "rebar-spec-bar",
                                                    span { class: "pill-badge badge-accent", "{sched.grade_label}" }
                                                    span { class: "pill-badge badge-muted rebar-cover-pill tabular-nums", "c_nom = {sched.cover_mm} mm" }
                                                    span { class: "field-value-mono", "{sched.member_ref}" }
                                                }
                                                div { class: "rebar-kpi-grid",
                                                    div { class: "rebar-kpi-cell",
                                                        span { class: "rebar-kpi-lbl", "Total Mass" }
                                                        span { class: "rebar-kpi-val tabular-nums", "{sched.total_mass_kg:.1} kg" }
                                                    }
                                                    div { class: "rebar-kpi-cell",
                                                        span { class: "rebar-kpi-lbl", "Bar Count" }
                                                        span { class: "rebar-kpi-val tabular-nums", "{sched.bar_count}" }
                                                    }
                                                    div { class: "rebar-kpi-cell",
                                                        span { class: "rebar-kpi-lbl", "Rebar Ratio" }
                                                        span { class: "rebar-kpi-val tabular-nums", "{sched.rebar_ratio_kg_per_m3:.1} kg/m³" }
                                                    }
                                                }
                                                div { class: "rebar-marks-list",
                                                    for (idx, mark) in sched.marks.into_iter().enumerate() {
                                                        {
                                                            let dot_cls = if mark.shape_code == "51" {
                                                                "rebar-dot rebar-dot-link"
                                                            } else {
                                                                "rebar-dot rebar-dot-main"
                                                            };
                                                            let cut_len = format_u32_mm(mark.cutting_length_mm);
                                                            let shape_detail = if let Some(sp) = mark.spacing_note {
                                                                format!("Shape {} · {} · L={}", mark.shape_code, sp, cut_len)
                                                            } else {
                                                                format!("Shape {} · L={}", mark.shape_code, cut_len)
                                                            };
                                                            rsx! {
                                                                div { key: "mark-{idx}-{mark.bar_mark}-{mark.cutting_length_mm}", class: "rebar-mark-row",
                                                                    div { class: "rebar-mark-top",
                                                                        div { class: "rebar-mark-id",
                                                                            span { class: "{dot_cls}" }
                                                                            span { class: "pill-badge badge-muted tabular-nums", "{mark.bar_mark}" }
                                                                            span { class: "field-value-mono", "{mark.role} · {mark.count} {mark.type_size}" }
                                                                        }
                                                                        span { class: "field-value-mono tabular-nums", "{mark.total_mass_kg:.1} kg" }
                                                                    }
                                                                    div { class: "rebar-mark-sub tabular-nums", "{shape_detail}" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    PayloadEditor { node_id: node.id, payload: node.payload }
                                    if show_section_card {
                                        {render_section_cutaway_card(section_box, state, bridge)}
                                    }
                                }
                            }
                        } else if show_section_card {
                            render_section_cutaway_card(section_box, state, bridge)
                        } else {
                            rsx! {
                                div { class: "empty-hint", "Select an element in the Model Browser or 3D Viewport." }
                            }
                        }
                    }
                    InspectorTab::Results => {
                        let is_beam = selected_node
                            .as_ref()
                            .is_some_and(|n| n.name.to_ascii_lowercase().contains("beam"));
                        let (m_rd_pos_knm, m_rd_neg_knm, v_rds_kn) = beam_ec2_capacities_for_payload(
                            selected_node
                                .as_ref()
                                .filter(|_| is_beam)
                                .map(|n| &n.payload),
                        );
                        let (member_forces, mp_structural) = {
                            let app = state.read();
                            let mf = resolve_member_forces(
                                app.last_tier2_report.as_ref(),
                                selected_node.as_ref().map(|n| n.id),
                                &load_case,
                            );
                            let mp = app
                                .last_tier2_report
                                .as_ref()
                                .and_then(|r| r.structural_summary)
                                .filter(|s| {
                                    s.seismic_base_shear_kn.is_some() || s.foundations_checked > 0
                                });
                            (mf, mp)
                        };
                        let (
                            dc_value_txt,
                            badge_cls,
                            badge_lbl,
                            span_txt,
                            m_pos_summary,
                            m_neg_summary,
                            v_summary,
                            n_ed_txt,
                            m_ed_y_txt,
                            m_ed_z_txt,
                            v_ed_y_txt,
                            v_ed_z_txt,
                        ) = if let Some(mf) = &member_forces {
                            let m_pos_dc = if m_rd_pos_knm > 0.0 {
                                mf.m_ed_pos_knm.abs() / m_rd_pos_knm
                            } else {
                                0.0
                            };
                            let m_neg_abs = mf.m_ed_neg_knm.abs();
                            let m_neg_dc = if m_rd_neg_knm > 0.0 {
                                m_neg_abs / m_rd_neg_knm
                            } else {
                                0.0
                            };
                            let m_dc = m_pos_dc.max(m_neg_dc);
                            let v_dc = if v_rds_kn > 0.0 {
                                mf.v_ed_kn.abs() / v_rds_kn
                            } else {
                                0.0
                            };
                            let (dc_txt, b_cls, b_lbl) = if is_beam {
                                let gov_dc = m_dc.max(v_dc);
                                let (cls, lbl) = if gov_dc <= 1.0 {
                                    ("pill-badge badge-success", "PASS")
                                } else {
                                    ("pill-badge badge-danger", "FAIL")
                                };
                                (format!("D/C = {gov_dc:.2}"), cls, lbl)
                            } else {
                                ("Analysed".to_owned(), "pill-badge badge-accent", "OK")
                            };
                            let n_ed_kn = mf.record.n_ed_n * 1.0e-3;
                            let m_ed_y_knm = mf
                                .record
                                .m_ed_pos_nm
                                .abs()
                                .max(mf.record.m_ed_neg_nm.abs())
                                * 1.0e-3;
                            let m_ed_z_knm = mf
                                .record
                                .m_ed_z_pos_nm
                                .abs()
                                .max(mf.record.m_ed_z_neg_nm.abs())
                                * 1.0e-3;
                            let v_ed_y_kn = mf.record.v_ed_y_n * 1.0e-3;
                            let v_ed_z_kn = mf.record.v_ed_z_n * 1.0e-3;
                            (
                                dc_txt,
                                b_cls,
                                b_lbl,
                                format!("{:.0} mm", mf.record.length_m * 1_000.0),
                                format!(
                                    "{:.1} / {m_rd_pos_knm:.1} kN·m ({m_pos_dc:.2})",
                                    mf.m_ed_pos_knm
                                ),
                                format!("{m_neg_abs:.1} / {m_rd_neg_knm:.1} kN·m ({m_neg_dc:.2})"),
                                format!("{:.1} / {v_rds_kn:.1} kN ({v_dc:.2})", mf.v_ed_kn),
                                format!("{n_ed_kn:.1} kN"),
                                format!("{m_ed_y_knm:.1} kN·m"),
                                format!("{m_ed_z_knm:.1} kN·m"),
                                format!("{v_ed_y_kn:.1} kN"),
                                format!("{v_ed_z_kn:.1} kN"),
                            )
                        } else {
                            (
                                "—".to_owned(),
                                "pill-badge",
                                "Run structural analysis",
                                "—".to_owned(),
                                "—".to_owned(),
                                "—".to_owned(),
                                "—".to_owned(),
                                "—".to_owned(),
                                "—".to_owned(),
                                "—".to_owned(),
                                "—".to_owned(),
                                "—".to_owned(),
                            )
                        };
                        rsx! {
                            div { class: "section-subtitle", "Eurocode 2 Design Check" }
                            div { class: "dc-ratio-banner",
                                div { class: "dc-ratio-main",
                                    span { class: "field-label", "Utilization Ratio" }
                                    span { class: "dc-ratio-value tabular-nums", "{dc_value_txt}" }
                                }
                                span { class: "{badge_cls}", "{badge_lbl}" }
                            }
                            if is_beam {
                                div { class: "form-grid form-grid-ec2",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "{load_case}" }
                                    span { class: "field-label", "Span Length" }
                                    span { class: "field-value-mono tabular-nums", "{span_txt}" }
                                    span { class: "field-label", "M_Ed+ / M_Rd+" }
                                    span { class: "field-value-mono tabular-nums", "{m_pos_summary}" }
                                    span { class: "field-label", "M_Ed- / M_Rd-" }
                                    span { class: "field-value-mono tabular-nums", "{m_neg_summary}" }
                                    span { class: "field-label", "V_Ed / V_Rd,s" }
                                    span { class: "field-value-mono tabular-nums", "{v_summary}" }
                                }
                                div { class: "section-subtitle", "Serviceability (SLS 01)" }
                                div { class: "form-grid form-grid-ec2",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "SLS 01" }
                                    span { class: "field-label", "δ_SLS" }
                                    span { class: "field-value-mono tabular-nums", "—" }
                                }
                            } else {
                                div { class: "form-grid",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "{load_case}" }
                                    span { class: "field-label", "N_Ed" }
                                    span { class: "field-value-mono tabular-nums", "{n_ed_txt}" }
                                    span { class: "field-label", "M_Ed,y" }
                                    span { class: "field-value-mono tabular-nums", "{m_ed_y_txt}" }
                                    span { class: "field-label", "M_Ed,z" }
                                    span { class: "field-value-mono tabular-nums", "{m_ed_z_txt}" }
                                    span { class: "field-label", "V_Ed,y" }
                                    span { class: "field-value-mono tabular-nums", "{v_ed_y_txt}" }
                                    span { class: "field-label", "V_Ed,z" }
                                    span { class: "field-value-mono tabular-nums", "{v_ed_z_txt}" }
                                }
                                div { class: "section-subtitle", "Serviceability (SLS 01)" }
                                div { class: "form-grid",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "SLS 01" }
                                    span { class: "field-label", "δ_SLS" }
                                    span { class: "field-value-mono tabular-nums", "—" }
                                }
                            }
                            if let Some(s) = mp_structural {
                                div { class: "section-subtitle", "Seismic & Foundations" }
                                div { class: "form-grid",
                                    if let Some(vb) = s.seismic_base_shear_kn {
                                        span { class: "field-label", "Seismic V_b" }
                                        span { class: "field-value-mono tabular-nums", "{vb:.1} kN" }
                                    }
                                    if let Some(mu) = s.pushover_ductility_demand {
                                        span { class: "field-label", "Pushover μ" }
                                        span { class: "field-value-mono tabular-nums", "{mu:.2}" }
                                    }
                                    if s.foundations_checked > 0 {
                                        span { class: "field-label", "Foundations" }
                                        span { class: "field-value-mono tabular-nums",
                                            "{s.foundations_checked} · D/C {s.max_foundation_utilization.unwrap_or(0.0):.2}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    InspectorTab::Meta => {
                        let (
                            crs_label,
                            survey_pt_str,
                            true_north_str,
                            survey_pt_val,
                            true_north_deg,
                            has_point_cloud,
                            pc_summary,
                            pc_dev_summary,
                        ) = {
                            let app = state.read();
                            let coords = *app.bus.graph().shared_coords();
                            let crs_label = coords
                                .crs_epsg
                                .map_or_else(|| "Local".to_owned(), |code| format!("EPSG:{code}"));
                            let sp = coords.survey_point_m;
                            let survey_pt_str =
                                format!("{:.2}, {:.2}, {:.2} m", sp[0], sp[1], sp[2]);
                            let tn_deg = coords.true_north_rad.to_degrees();
                            let true_north_str = format!("{tn_deg:.2}°");
                            let has_pc = app.point_cloud_stream.is_some()
                                || !app.point_cloud_tiles.is_empty();
                            let pc_summary = if let Some(stream) = app.point_cloud_stream.as_ref() {
                                format!(
                                    "{} ({} pts · {} active)",
                                    stream.source_name,
                                    stream.total_points,
                                    app.point_cloud_tiles.len()
                                )
                            } else if !app.point_cloud_tiles.is_empty() {
                                format!("{} active tile(s)", app.point_cloud_tiles.len())
                            } else {
                                "None loaded".to_owned()
                            };
                            let pc_dev_summary = app.point_cloud_deviation.as_ref().map(|dev| {
                                format!(
                                    "OK {} · Warn {} · Fail {} · RMS {:.1} mm",
                                    dev.ok_count, dev.warn_count, dev.fail_count, dev.rms_mm
                                )
                            });
                            (
                                crs_label,
                                survey_pt_str,
                                true_north_str,
                                sp,
                                tn_deg,
                                has_pc,
                                pc_summary,
                                pc_dev_summary,
                            )
                        };
                        rsx! {
                            if let Some(node) = selected_node {
                                {
                                    let short_hash: String =
                                        node.content_hash.to_hex().chars().take(12).collect();
                                    let guid_str = node.guid.as_str().to_owned();
                                    rsx! {
                                        div { class: "section-subtitle", "Parametric Intent Graph" }
                                        div { class: "form-grid",
                                            span { class: "field-label", "Node ID" }
                                            span { class: "field-value-mono tabular-nums", "#{node.id.get()}" }
                                            span { class: "field-label", "Kind" }
                                            span { class: "field-value-mono", "{node.kind:?}" }
                                            span { class: "field-label", "GUID" }
                                            span { class: "field-value-mono truncate", "{guid_str}" }
                                            span { class: "field-label", "Merkle Hash" }
                                            span { class: "field-value-mono tabular-nums", "{short_hash}" }
                                            span { class: "field-label", "Inputs" }
                                            span { class: "field-value-mono tabular-nums", "{node.inputs.len()} dep(s)" }
                                        }
                                    }
                                }
                            } else {
                                div { class: "empty-hint", "Select an element to inspect PIG metadata." }
                            }

                            div { class: "section-subtitle", "Georeferencing (CRS) & Reality Capture" }
                            div { class: "form-grid",
                                span { class: "field-label", "CRS" }
                                span { class: "field-value-mono tabular-nums", "{crs_label}" }
                                span { class: "field-label", "Survey Point" }
                                span { class: "field-value-mono tabular-nums", "{survey_pt_str}" }
                                span { class: "field-label", "True North" }
                                span { class: "field-value-mono tabular-nums", "{true_north_str}" }
                                span { class: "field-label", "Point Cloud" }
                                span { class: "field-value-mono truncate", "{pc_summary}" }
                                if let Some(dev_str) = pc_dev_summary {
                                    span { class: "field-label", "Deviation" }
                                    span { class: "field-value-mono tabular-nums", "{dev_str}" }
                                }
                            }
                            div { class: "inspector-type-pills",
                                button {
                                    class: "lib-type-pill",
                                    onclick: move |_| {
                                        let mut app = state.write();
                                        if let Err(err) = app.set_project_crs(
                                            32647,
                                            survey_pt_val,
                                            true_north_deg,
                                        ) {
                                            app.status_message = format!("CRS error: {err}");
                                        }
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    "Set UTM 47N"
                                }
                                if has_point_cloud {
                                    button {
                                        class: "lib-type-pill",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            if let Err(err) =
                                                app.run_point_cloud_deviation_heatmap()
                                            {
                                                app.status_message =
                                                    format!("Deviation error: {err}");
                                            }
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        "Deviation Map"
                                    }
                                    button {
                                        class: "lib-type-pill",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            if let Err(err) = app.run_scan_to_bim_extract() {
                                                app.status_message =
                                                    format!("Scan-to-BIM error: {err}");
                                            }
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        "Scan-to-BIM"
                                    }
                                }
                            }
                        }
                    }
                }
                }
            }

            if active_tab == InspectorTab::Meta {
                div { class: "inspector-footer",
                    button {
                        class: "btn",
                        disabled: !has_selection,
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.borrow_selected() {
                                app.status_message = format!("Borrow error: {err}");
                            }
                        },
                        "Borrow"
                    }
                    button {
                        class: "btn btn-danger",
                        disabled: !has_selection,
                        onclick: move |_| {
                            let mut app = state.write();
                            if let Err(err) = app.delete_selected() {
                                app.status_message = format!("Delete error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                        },
                        IconTrash {}
                        span { "Delete" }
                    }
                }
            }
        }
    }
}

fn render_mep_telemetry_panel() -> Element {
    let Ok(mep) = meridian_mep_system() else {
        return rsx! {
            div { class: "empty-hint", "MEP system telemetry unavailable." }
        };
    };
    let (badge_cls, badge_lbl) = if mep.code_compliant {
        ("pill-badge badge-success", "PASS")
    } else {
        ("pill-badge badge-danger", "FAIL")
    };
    let code_status = if mep.code_compliant {
        "ASHRAE 90.1 · PASS"
    } else {
        "ASHRAE 90.1 · FAIL"
    };
    let code_subtitle = if mep.code_compliant {
        "MS 1525 Compliant"
    } else {
        "MS 1525 Non-Compliant"
    };
    let airflow_val = format!(
        "{:.2} m³/s ({:.0} L/s)",
        mep.ahu_airflow_m3_s, mep.ahu_airflow_ls
    );
    let shaft_val = format!(
        "{} × {} mm",
        mep.main_shaft_size_mm[0], mep.main_shaft_size_mm[1]
    );
    let trunk_val = format!(
        "{} × {} mm",
        mep.main_trunk_size_mm[0], mep.main_trunk_size_mm[1]
    );
    let branch_val = format!("{} × {} mm", mep.branch_size_mm[0], mep.branch_size_mm[1]);
    let vel_val = format!("{:.2} m/s <= 6.0 m/s", mep.peak_velocity_m_s);
    let dp_val = format!("{:.0} Pa", mep.index_run_pressure_drop_pa);
    let fan_val = format!("{:.2} kW", mep.fan_power_kw);
    let chw_val = format!(
        "{:.2} L/s · {:.1} kPa",
        mep.chw_flow_ls, mep.chw_loop_dp_kpa
    );

    rsx! {
        div { class: "section-subtitle mep-section-subtitle", "MEP System Telemetry" }
        div { class: "dc-ratio-banner mep-dc-banner",
            div { class: "dc-ratio-main",
                span { class: "field-label", "{code_subtitle}" }
                span { class: "dc-ratio-value tabular-nums", "{code_status}" }
            }
            span { class: "{badge_cls}", "{badge_lbl}" }
        }
        div { class: "form-grid form-grid-ec2 form-grid-mep",
            span { class: "field-label", "AHU-01 Airflow" }
            span { class: "field-value-mono tabular-nums", "{airflow_val}" }
            span { class: "field-label", "Supply Shaft" }
            span { class: "field-value-mono tabular-nums", "{shaft_val}" }
            span { class: "field-label", "Main Trunk" }
            span { class: "field-value-mono tabular-nums", "{trunk_val}" }
            span { class: "field-label", "Zone Branch" }
            span { class: "field-value-mono tabular-nums", "{branch_val}" }
            span { class: "field-label", "Peak Velocity" }
            span { class: "field-value-mono tabular-nums", "{vel_val}" }
            span { class: "field-label", "Index Run ΔP" }
            span { class: "field-value-mono tabular-nums", "{dp_val}" }
            span { class: "field-label", "Fan Power" }
            span { class: "field-value-mono tabular-nums", "{fan_val}" }
            span { class: "field-label", "CHW Loop ΔP" }
            span { class: "field-value-mono tabular-nums", "{chw_val}" }
            span { class: "field-label", "Diffusers" }
            span { class: "field-value-mono tabular-nums", "{mep.diffuser_count} × 600×600 mm" }
        }
        div { class: "section-subtitle mep-section-subtitle", "Duct & Piping Schedule" }
        div { class: "rebar-schedule-card mep-schedule-card",
            div { class: "rebar-marks-list",
                for row in &mep.run_rows {
                    {
                        let dot_cls = match row.tag {
                            "CHW-S/R" => "rebar-dot mep-dot-chw-s",
                            "FIRE-R" => "rebar-dot mep-dot-fire",
                            _ => "rebar-dot mep-dot-duct",
                        };
                        let sub = format!(
                            "{} · {:.2} m/s · {}",
                            row.flow_label, row.velocity_m_s, row.dp_label
                        );
                        let _ = MepElementKind::SupplyTrunk;
                        rsx! {
                            div { key: "mep-row-{row.tag}", class: "rebar-mark-row",
                                div { class: "rebar-mark-top",
                                    div { class: "rebar-mark-id",
                                        span { class: "{dot_cls}" }
                                        span { class: "pill-badge badge-muted tabular-nums", "{row.tag}" }
                                        span { class: "field-value-mono", "{row.size_label}" }
                                    }
                                }
                                div { class: "rebar-mark-sub tabular-nums", "{sub}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_civil_telemetry_panel(mut state: Signal<AppState>) -> Element {
    let Ok(site) = meridian_civil_site() else {
        return rsx! {
            div { class: "empty-hint", "Civil site telemetry unavailable." }
        };
    };
    let (active_sewer_preset, cached_sewer) = {
        let app = state.read();
        (app.sewer_code_preset, app.sewerage_summary.clone())
    };
    let sewer: Option<CivilSewerageSummary> =
        cached_sewer.or_else(|| compute_meridian_sewerage_summary(active_sewer_preset).ok());
    let summary = site.summary();
    let all_pass = site.osd_eval.compliant && summary.pipe_passes_all_checks;
    let (badge_cls, badge_lbl) = if all_pass {
        ("pill-badge badge-success", "PASS")
    } else {
        ("pill-badge badge-danger", "FAIL")
    };
    let code_status = if all_pass {
        "MSMA / HGL PASS"
    } else {
        "MSMA / HGL FAIL"
    };
    let tri_count = site.proposed_tin.triangles.len();
    let pad_elev = format!("{PAD_ELEVATION_M:+.2}\u{00A0}m");
    let cut_fill_vol = format!(
        "{:.1} / {:.1}\u{00A0}m³",
        site.earthworks.cut_m3, site.earthworks.fill_m3
    );
    let net_vol = format!(
        "{:+.1}\u{00A0}m³ ({})",
        site.earthworks.net_m3,
        if site.earthworks.net_m3 >= 0.0 {
            "Cut"
        } else {
            "Fill"
        }
    );
    let osd_vol = format!(
        "{:.1}\u{00A0}m³ (Peak {:.1}\u{00A0}m³)",
        site.osd_capacity_m3, site.osd_eval.peak_storage_m3
    );
    let q100_flow = format!(
        "{:.1} → {:.1}\u{00A0}L/s",
        site.q_100_peak_runoff_ls, site.q_100_detained_ls
    );
    let road_spec = format!(
        "{ROAD_WIDTH_M:.1}m × {:.1}m ({}\u{00A0}stn)",
        summary.corridor_length_m, summary.corridor_stations
    );
    let corr_vols = format!(
        "Cut {:.1} · Fill {:.1} · Pave {:.1}\u{00A0}m³",
        summary.corridor_cut_m3, summary.corridor_fill_m3, summary.corridor_pavement_m3
    );
    let grade_spec = format!(
        "{} daylight pts · Cut {:.1} / Fill {:.1}\u{00A0}m³",
        summary.grading_daylight_vertices, summary.grading_cut_m3, summary.grading_fill_m3
    );
    let (pipe_badge_cls, pipe_badge_lbl) = if summary.pipe_passes_all_checks {
        ("pill-badge badge-success", "HGL PASS")
    } else {
        ("pill-badge badge-danger", "HGL FAIL")
    };
    let pipe_spec = format!(
        "{}×Ø375 · {:.1}m · {:.0}\u{00A0}L/s",
        summary.pipe_count, summary.pipe_total_length_m, summary.pipe_max_capacity_ls
    );
    let pipe_hydraulics = format!(
        "v {:.2}–{:.2}\u{00A0}m/s · Cov ≥{:.2}m · HGL {:+.2}m",
        summary.pipe_min_velocity_ms,
        summary.pipe_max_velocity_ms,
        summary.pipe_min_cover_m,
        summary.pipe_max_hgl_m
    );
    let elev_range = format!("{:+.2}..{:+.2}m", site.min_elev_m, site.max_elev_m);

    let (sewer_badge_cls, sewer_badge_lbl, sewer_flow, sewer_hydraulics, sewer_sps) =
        if let Some(ref sw) = sewer {
            let (cls, lbl) = if sw.passes_all_checks {
                ("pill-badge badge-success", "PASS".to_owned())
            } else {
                (
                    "pill-badge badge-warning",
                    format!("{}\u{00A0}WARN", sw.violation_count),
                )
            };
            (
                cls,
                lbl,
                format!(
                    "{:.0}\u{00A0}PE · {:.2}\u{00A0}L/s",
                    sw.total_pe, sw.outfall_pwwf_ls
                ),
                format!(
                    "d/D\u{00A0}{:.2} · {:.2}\u{00A0}m/s · {:.1}\u{00A0}Pa",
                    sw.max_depth_ratio, sw.min_velocity_ms, sw.min_tractive_shear_pa
                ),
                format!(
                    "TDH\u{00A0}{:.1}m · {:.2}m³ · {:.2}\u{00A0}kW",
                    sw.sps_tdh_m, sw.sps_wet_well_m3, sw.sps_per_pump_input_kw
                ),
            )
        } else {
            (
                "pill-badge badge-muted",
                "N/A".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
            )
        };

    rsx! {
        div { class: "section-subtitle civil-section-subtitle", "Civil Site & Drainage Telemetry" }
        div { class: "dc-ratio-banner civil-dc-banner",
            div { class: "dc-ratio-main",
                span { class: "field-label", "MSMA / HDS-5 & Pipe HGL" }
                span { class: "dc-ratio-value tabular-nums", "{code_status}" }
            }
            span { class: "{badge_cls}", "{badge_lbl}" }
        }
        div { class: "form-grid form-grid-ec2 form-grid-civil",
            span { class: "field-label", "TIN / Pad" }
            span { class: "field-value-mono tabular-nums", "{tri_count} faces · {pad_elev}" }
            span { class: "field-label", "Cut / Fill" }
            span { class: "field-value-mono tabular-nums", "{cut_fill_vol}" }
            span { class: "field-label", "Net Earthworks" }
            span { class: "field-value-mono tabular-nums", "{net_vol}" }
            span { class: "field-label", "OSD Volume" }
            span { class: "field-value-mono tabular-nums", "{osd_vol}" }
            span { class: "field-label", "Q_100 Outflow" }
            span { class: "field-value-mono tabular-nums", "{q100_flow}" }
        }
        div { class: "section-subtitle civil-section-subtitle", "Corridor, Grading & Pipe Network" }
        div { class: "rebar-schedule-card civil-schedule-card",
            div { class: "rebar-marks-list civil-marks-list",
                div { class: "rebar-mark-row civil-mark-row",
                    div { class: "rebar-mark-top",
                        div { class: "rebar-mark-id",
                            span { class: "rebar-dot civil-dot-road" }
                            span { class: "pill-badge badge-muted", "CORR" }
                            span { class: "field-value-mono tabular-nums", "{road_spec}" }
                        }
                    }
                    div { class: "rebar-mark-sub tabular-nums", "{corr_vols}" }
                }
                div { class: "rebar-mark-row civil-mark-row",
                    div { class: "rebar-mark-top",
                        div { class: "rebar-mark-id",
                            span { class: "rebar-dot civil-dot-water" }
                            span { class: "pill-badge badge-muted", "PIPE" }
                            span { class: "field-value-mono tabular-nums", "{pipe_spec}" }
                        }
                        span { class: "{pipe_badge_cls}", "{pipe_badge_lbl}" }
                    }
                    div { class: "rebar-mark-sub tabular-nums", "{pipe_hydraulics}" }
                }
                div { class: "rebar-mark-row civil-mark-row",
                    div { class: "rebar-mark-top",
                        div { class: "rebar-mark-id",
                            span { class: "rebar-dot civil-dot-road" }
                            span { class: "pill-badge badge-muted", "GRADE" }
                            span { class: "field-value-mono tabular-nums", "Pad {pad_elev} (2H:1V)" }
                        }
                    }
                    div { class: "rebar-mark-sub tabular-nums", "{grade_spec}" }
                }
                div { class: "rebar-mark-row civil-mark-row",
                    div { class: "rebar-mark-top",
                        div { class: "rebar-mark-id",
                            span { class: "rebar-dot civil-dot-water" }
                            span { class: "pill-badge badge-muted", "OSD" }
                            span { class: "field-value-mono tabular-nums", "Depth {site.osd_eval.max_pond_depth_m:.2}\u{00A0}m / 1.55\u{00A0}m" }
                        }
                    }
                    div { class: "rebar-mark-sub tabular-nums", "Ø100mm orifice · 1.5m weir · TIN {elev_range}" }
                }
            }
        }
        div { class: "sewer-header",
            div { class: "section-subtitle civil-section-subtitle sewer-title", "Sanitary Sewerage" }
            span { class: "{sewer_badge_cls}", "{sewer_badge_lbl}" }
        }
        div { class: "rebar-schedule-card sewer-card",
            div { class: "sewer-seg-group",
                for preset in SewerCodePreset::ALL {
                    {
                        let btn_cls = if preset == active_sewer_preset {
                            "sewer-seg-btn sewer-seg-btn-active"
                        } else {
                            "sewer-seg-btn"
                        };
                        rsx! {
                            button {
                                key: "sewer-preset-{preset.slug()}",
                                class: "{btn_cls}",
                                onclick: move |_| {
                                    state.write().set_sewer_code_preset(preset);
                                },
                                "{preset.short_label()}"
                            }
                        }
                    }
                }
            }
            div { class: "form-grid form-grid-sewer",
                span { class: "field-label", "Design Flow" }
                span { class: "field-value-mono tabular-nums", "{sewer_flow}" }
                span { class: "field-label", "Hydraulics" }
                span { class: "field-value-mono tabular-nums", "{sewer_hydraulics}" }
                span { class: "field-label", "Pump Station" }
                span { class: "field-value-mono tabular-nums", "{sewer_sps}" }
            }
        }
    }
}

fn render_electrical_telemetry_panel() -> Element {
    let Ok(elec) = meridian_electrical_system() else {
        return rsx! {
            div { class: "empty-hint", "Electrical telemetry unavailable." }
        };
    };

    let (badge_cls, badge_lbl, banner_title, banner_sub) = if elec.code_compliant {
        (
            "pill-badge badge-success",
            "PASS",
            "IEC 60364 / 60909",
            "NR Flow · Fault Check",
        )
    } else {
        (
            "pill-badge badge-danger",
            "FAIL",
            "IEC 60364 / 60909",
            "NR Flow · Fault Check",
        )
    };

    let connected_lbl = format!(
        "{:.0} kVA / {:.0} kW",
        elec.connected_load_kva, elec.connected_load_kw
    );
    let demand_lbl = format!(
        "{:.0} kVA · {:.1} kW (0.90)",
        elec.demand_load_kva, elec.demand_load_kw
    );
    let worst_v_lbl = format!(
        "{} {:.3} pu ({:.0} V)",
        elec.worst_bus_name, elec.worst_bus_v_pu, elec.worst_bus_v_v
    );
    let vdrop_lbl = format!("ΔV {:.2}% ≤ 3.0%", elec.worst_v_drop_pct);
    let msb_ik_lbl = format!("{:.1} kA ≤ {:.0} kA", elec.msb_ik3_ka, elec.msb_breaking_ka);
    let dbl03_ik_prefix = format!("{:.1} kA (", elec.db_l03_ik3_ka);
    let dbl03_ip_suffix = format!(" {:.1} kA)", elec.db_l03_ip_ka);
    let led_short = format!("{} × 600×600 mm", elec.led_panel_count);

    rsx! {
        div { class: "section-subtitle elec-section-subtitle", "Power Flow & Fault Telemetry" }
        div { class: "dc-ratio-banner elec-dc-banner",
            div { class: "dc-ratio-main",
                span { class: "field-label", "{banner_sub}" }
                span { class: "dc-ratio-value elec-banner-value tabular-nums", "{banner_title}" }
            }
            span { class: "{badge_cls}", "{badge_lbl}" }
        }
        div { class: "form-grid form-grid-ec2 form-grid-elec",
            span { class: "field-label", "Connected" }
            span { class: "field-value-mono tabular-nums", "{connected_lbl}" }
            span { class: "field-label", "Demand Load" }
            span { class: "field-value-mono tabular-nums", "{demand_lbl}" }
            span { class: "field-label", "Worst Bus V" }
            span { class: "field-value-mono tabular-nums", "{worst_v_lbl}" }
            span { class: "field-label", "Voltage Drop" }
            span { class: "field-value-mono tabular-nums", "{vdrop_lbl}" }
            span { class: "field-label", "MSB-01 I″", sub { "k3" } }
            span { class: "field-value-mono tabular-nums", "{msb_ik_lbl}" }
            span { class: "field-label", "DB-L03 I″", sub { "k3" } }
            span { class: "field-value-mono tabular-nums", "{dbl03_ik_prefix}i", sub { "p" }, "{dbl03_ip_suffix}" }
            span { class: "field-label", "LED Panels" }
            span { class: "field-value-mono tabular-nums", "{led_short}" }
        }
        div { class: "section-subtitle elec-section-subtitle", "Feeder & Board Schedule" }
        div { class: "rebar-schedule-card elec-schedule-card",
            div { class: "rebar-marks-list",
                for row in &elec.schedule_rows {
                    {
                        let dot_cls = match row.kind {
                            ElectricalElementKind::Transformer => "rebar-dot elec-dot-xfmr",
                            ElectricalElementKind::Switchboard
                            | ElectricalElementKind::SwitchgearAccent => "rebar-dot elec-dot-msb",
                            ElectricalElementKind::RisingBusbar => "rebar-dot elec-dot-busbar",
                            ElectricalElementKind::DistributionBoard => "rebar-dot elec-dot-db",
                            ElectricalElementKind::CableTray => "rebar-dot elec-dot-tray",
                            ElectricalElementKind::LedPanel | ElectricalElementKind::LedBezel => {
                                "rebar-dot elec-dot-led"
                            }
                        };
                        rsx! {
                            div { key: "elec-row-{row.tag}", class: "rebar-mark-row",
                                div { class: "rebar-mark-top",
                                    div { class: "rebar-mark-id",
                                        span { class: "{dot_cls}" }
                                        span { class: "pill-badge badge-muted tabular-nums", "{row.tag}" }
                                        span { class: "field-value-mono tabular-nums", "{row.rating_label}" }
                                    }
                                }
                                div { class: "rebar-mark-sub tabular-nums", "{row.metrics_label}" }
                            }
                        }
                    }
                }
            }
        }
        {
            let panel = &elec.db_l02_panel_schedule;
            let pb = &panel.phase_balance;
            let panel_badge_cls = if panel.passed {
                "pill-badge badge-success"
            } else {
                "pill-badge badge-danger"
            };
            let panel_badge_lbl = if panel.passed { "BALANCED PASS" } else { "CHECK FAIL" };
            let phase_amps_lbl = format!(
                "L1 {:.1} A · L2 {:.1} A · L3 {:.1} A",
                pb.l1_current_a, pb.l2_current_a, pb.l3_current_a
            );
            let imbalance_lbl = format!(
                "{:.1}% · Max Cum ΔV {:.2}% / {:.1}%",
                pb.imbalance_pct,
                panel.max_observed_cumulative_v_drop_pct,
                panel.max_cumulative_v_drop_pct
            );
            let demand_kva_lbl = format!(
                "{:.1} kVA ({} ways)",
                panel.total_demand_va * 1.0e-3,
                panel.rows.len()
            );
            rsx! {
                div { class: "section-subtitle elec-section-subtitle",
                    "DB-L02 Panel Schedule & Phase Balance"
                }
                div { class: "rebar-schedule-card elec-schedule-card",
                    div { class: "rebar-mark-top",
                        span { class: "field-value-mono tabular-nums", "{demand_kva_lbl}" }
                        span { class: "{panel_badge_cls}", "{panel_badge_lbl}" }
                    }
                    div { class: "form-grid form-grid-ec2 form-grid-elec",
                        span { class: "field-label", "Phase Load" }
                        span { class: "field-value-mono tabular-nums", "{phase_amps_lbl}" }
                        span { class: "field-label", "Imbalance" }
                        span { class: "field-value-mono tabular-nums", "{imbalance_lbl}" }
                    }
                    div { class: "rebar-marks-list",
                        for row in &panel.rows {
                            {
                                let breaker_txt = row
                                    .breaker_rating_a
                                    .map_or_else(|| "—".to_owned(), |v| format!("{v:.0}A"));
                                let sub_txt = format!(
                                    "{} · {:.1} A · {} · {} · ΔV {:.2}%",
                                    row.description,
                                    row.design_current_a,
                                    breaker_txt,
                                    row.cable_code,
                                    row.cumulative_v_drop_pct
                                );
                                rsx! {
                                    div { key: "db-l02-{row.circuit_id}", class: "rebar-mark-row",
                                        div { class: "rebar-mark-top",
                                            div { class: "rebar-mark-id",
                                                span { class: "pill-badge badge-muted tabular-nums", "{row.circuit_id}" }
                                                span { class: "pill-badge badge-accent tabular-nums", "{row.phase.as_str()}" }
                                                span { class: "field-value-mono tabular-nums", "{row.demand_va * 1.0e-3:.2} kVA" }
                                            }
                                        }
                                        div { class: "rebar-mark-sub tabular-nums", "{sub_txt}" }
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

fn render_section_cutaway_card(
    section_box: SectionBox,
    mut state: Signal<AppState>,
    bridge: CopyValue<SharedViewportBridge>,
) -> Element {
    let step_axes = [
        ("X Max", 0_usize, 0.50_f64),
        ("Y Max", 1_usize, 0.50_f64),
        ("Z Max", 2_usize, 0.30_f64),
    ];

    rsx! {
        div { class: "section-subtitle", "Section Box Cutaway" }
        div { class: "rebar-schedule-card section-cut-card",
            div { class: "form-grid section-cut-grid",
                for (lbl, axis, step_m) in step_axes {
                    span { key: "sc-lbl-{axis}", class: "field-label", "{lbl}" }
                    div { class: "dim-stepper",
                        button {
                            class: "dim-step-btn",
                            r#type: "button",
                            title: "Decrease {lbl}",
                            onclick: move |_| {
                                let mut app = state.write();
                                if let Err(err) = app.adjust_section_face_max(axis, -step_m) {
                                    app.status_message = format!("Section error: {err}");
                                }
                                sync_bridge(&bridge.read(), &app);
                            },
                            "-"
                        }
                        span { class: "dim-step-val tabular-nums", "{section_box.max[axis]:.2} m" }
                        button {
                            class: "dim-step-btn",
                            r#type: "button",
                            title: "Increase {lbl}",
                            onclick: move |_| {
                                let mut app = state.write();
                                if let Err(err) = app.adjust_section_face_max(axis, step_m) {
                                    app.status_message = format!("Section error: {err}");
                                }
                                sync_bridge(&bridge.read(), &app);
                            },
                            "+"
                        }
                    }
                }
            }
            button {
                class: "btn section-reset-btn",
                r#type: "button",
                onclick: move |_| {
                    let mut app = state.write();
                    if let Err(err) = app.reset_section_box() {
                        app.status_message = format!("Section reset error: {err}");
                    }
                    sync_bridge(&bridge.read(), &app);
                },
                "Reset Cutaway"
            }
        }
    }
}

fn render_thermal_telemetry_panel() -> Element {
    let Ok(therm) = meridian_thermal_envelope() else {
        return rsx! {
            div { class: "empty-hint", "Thermal envelope telemetry unavailable." }
        };
    };

    let (badge_cls, badge_lbl, banner_title) = if therm.code_compliant {
        ("pill-badge badge-success", "PASS", "MS 1525 / ASHRAE 90.1")
    } else {
        ("pill-badge badge-danger", "FAIL", "MS 1525 / ASHRAE 90.1")
    };

    let ottv_lbl = format!(
        "{:.1} W/m² ≤ {:.0}",
        therm.overall_ottv_w_m2, therm.max_ottv_w_m2
    );
    let rttv_lbl = format!(
        "{:.1} W/m² ≤ {:.0}",
        therm.overall_rttv_w_m2, therm.max_rttv_w_m2
    );
    let cooling_lbl = format!(
        "{:.1} kW (Hr {:02}:00)",
        therm.peak_cooling_kw, therm.peak_cooling_hour
    );
    let shgc_lbl = format!(
        "{:.2} (Low-E · WWR {:.0}%)",
        therm.glazing_shgc,
        therm.overall_wwr * 100.0
    );
    let uval_lbl = format!(
        "{:.2} / {:.2} W/m²K",
        therm.wall_u_value, therm.roof_u_value
    );

    rsx! {
        div { class: "section-subtitle elec-section-subtitle", "Envelope Thermal Compliance" }
        div { class: "dc-ratio-banner elec-dc-banner",
            div { class: "dc-ratio-main",
                span { class: "field-label", "OTTV / RTTV · RTS 24h" }
                span { class: "dc-ratio-value thermal-banner-value tabular-nums", "{banner_title}" }
            }
            span { class: "{badge_cls}", "{badge_lbl}" }
        }
        div { class: "form-grid form-grid-ec2 form-grid-elec",
            span { class: "field-label", "Overall OTTV" }
            span { class: "field-value-mono tabular-nums", "{ottv_lbl}" }
            span { class: "field-label", "Roof RTTV" }
            span { class: "field-value-mono tabular-nums", "{rttv_lbl}" }
            span { class: "field-label", "Peak Cooling" }
            span { class: "field-value-mono tabular-nums", "{cooling_lbl}" }
            span { class: "field-label", "Glazing SHGC" }
            span { class: "field-value-mono tabular-nums", "{shgc_lbl}" }
            span { class: "field-label", "Wall / Roof U" }
            span { class: "field-value-mono tabular-nums", "{uval_lbl}" }
        }
        div { class: "section-subtitle elec-section-subtitle", "Orientation Breakdown" }
        div { class: "rebar-schedule-card elec-schedule-card",
            div { class: "rebar-marks-list",
                for surf in &therm.surfaces {
                    {
                        let dot_cls = match surf.orientation {
                            ThermalOrientation::North => "rebar-dot thermal-dot-north",
                            ThermalOrientation::South => "rebar-dot thermal-dot-south",
                            ThermalOrientation::East => "rebar-dot thermal-dot-east",
                            ThermalOrientation::West => "rebar-dot thermal-dot-west",
                            ThermalOrientation::Roof => "rebar-dot thermal-dot-roof",
                        };
                        let ratio_lbl = if surf.orientation == ThermalOrientation::Roof {
                            "SRR"
                        } else {
                            "WWR"
                        };
                        let row_name = if surf.is_peak {
                            "West (Peak)"
                        } else {
                            surf.label
                        };
                        let val_lbl = format!("{:.1} W/m²", surf.heat_gain_w_m2);
                        let sub_lbl = format!(
                            "{ratio_lbl} {:.0}% · U {:.2} · Cond {:.1} · Sol {:.1}",
                            surf.opening_ratio * 100.0,
                            surf.opaque_u_value,
                            surf.conduction_w_m2,
                            surf.solar_w_m2,
                        );
                        rsx! {
                            div { key: "therm-row-{surf.id}", class: "rebar-mark-row",
                                div { class: "rebar-mark-top",
                                    div { class: "rebar-mark-id",
                                        span { class: "{dot_cls}" }
                                        span { class: "pill-badge badge-muted tabular-nums", "{surf.short_tag}" }
                                        span { class: "field-value-mono thermal-surf-label", "{row_name}" }
                                    }
                                    span { class: "field-value-mono thermal-gain-val tabular-nums", "{val_lbl}" }
                                }
                                div { class: "rebar-mark-sub tabular-nums", "{sub_lbl}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

struct ElementSpecs {
    section: String,
    material: &'static str,
    level_1_label: &'static str,
    level_1_value: String,
    level_2_label: &'static str,
    level_2_value: String,
    height: String,
    rebar: &'static str,
}

fn format_elev_m(z_m: f64) -> String {
    if z_m.abs() < 1.0e-6 {
        "0.0 m".to_owned()
    } else {
        format!("{z_m:+.2} m")
    }
}

fn structural_specs_for(
    name: &str,
    payload: &NodePayload,
    rebar_cage_active: bool,
) -> ElementSpecs {
    let lower = name.to_ascii_lowercase();
    let (base_level, top_level) = if lower.contains("c-1") || lower.contains("level 01") {
        ("Level 01 (0.0 m)", "Level 02 (+3.6 m)")
    } else if lower.contains("c-3") || lower.contains("level 03") || lower.contains("b-3") {
        ("Level 03 (+7.2 m)", "Roof (+10.8 m)")
    } else if lower.contains("roof") || lower.contains("b-4") {
        ("Roof (+10.8 m)", "Roof (+11.0 m)")
    } else {
        ("Level 02 (+3.6 m)", "Level 03 (+7.2 m)")
    };

    if lower.contains("col") {
        let (w, d) = match payload {
            NodePayload::BoxSolid { size, .. } => (
                (size[0] * 1000.0).round() as i64,
                (size[1] * 1000.0).round() as i64,
            ),
            NodePayload::CylinderSolid { radius, .. } => {
                let dia = (radius * 2000.0).round() as i64;
                (dia, dia)
            }
            _ => (400, 400),
        };
        ElementSpecs {
            section: format!("{w} × {d} mm"),
            material: "C30/37",
            level_1_label: "Base Level",
            level_1_value: base_level.to_owned(),
            level_2_label: "Top Level",
            level_2_value: top_level.to_owned(),
            height: "3,600 mm".to_owned(),
            rebar: if rebar_cage_active {
                "8B20 / B10@100-200"
            } else {
                "8B20 / B10@150"
            },
        }
    } else if lower.contains("beam") {
        let (w_mm, h_mm, soffit_m) = match payload {
            NodePayload::BoxSolid { origin, size } => (
                (size[0].abs().min(size[1].abs()) * 1000.0).round() as i64,
                (size[2].abs() * 1000.0).round() as i64,
                origin[2],
            ),
            _ => {
                let z = if lower.contains("b-3") || lower.contains("level 03") {
                    6.65
                } else if lower.contains("b-4") || lower.contains("roof") {
                    10.25
                } else {
                    3.05
                };
                (300, 550, z)
            }
        };
        let reference_level = if lower.contains("b-3") || lower.contains("level 03") {
            "Level 03 (+7.2 m)"
        } else if lower.contains("b-4") || lower.contains("roof") {
            "Roof (+10.8 m)"
        } else {
            "Level 02 (+3.6 m)"
        };
        ElementSpecs {
            section: format!("{w_mm} × {h_mm} mm"),
            material: "C30/37",
            level_1_label: "Reference Level",
            level_1_value: reference_level.to_owned(),
            level_2_label: "Soffit Elev",
            level_2_value: format_elev_m(soffit_m),
            height: format!("{h_mm} mm"),
            rebar: "3B20T + 3B25B / B10@200-250",
        }
    } else if lower.contains("wall") {
        ElementSpecs {
            section: "300 mm Shear Wall".to_owned(),
            material: "C35/45",
            level_1_label: "Base Level",
            level_1_value: "Level 01 (0.0 m)".to_owned(),
            level_2_label: "Top Level",
            level_2_value: "Roof (+10.8 m)".to_owned(),
            height: "10,550 mm".to_owned(),
            rebar: "B16@150 EF / B12@200",
        }
    } else {
        let soffit_elev = match payload {
            NodePayload::BoxSolid { origin, .. } => format_elev_m(origin[2]),
            _ => "+3.38 m".to_owned(),
        };
        ElementSpecs {
            section: "220 mm RC Slab".to_owned(),
            material: "C30/37",
            level_1_label: "Reference Level",
            level_1_value: base_level.to_owned(),
            level_2_label: "Soffit Elev",
            level_2_value: soffit_elev,
            height: "220 mm".to_owned(),
            rebar: "B12@200 T&B",
        }
    }
}

fn humanize_identifier(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 4);
    let mut prev_lower = false;
    for ch in raw.chars() {
        if ch == '_' || ch == '-' {
            out.push(' ');
            prev_lower = false;
            continue;
        }
        if prev_lower && ch.is_ascii_uppercase() {
            out.push(' ');
        }
        out.push(ch);
        prev_lower = ch.is_ascii_lowercase();
    }
    out
}

fn infer_element_subtitle(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let lvl = if lower.contains("c-1") || lower.contains("level 01") {
        "Level 01"
    } else if lower.contains("c-3") || lower.contains("level 03") || lower.contains("b-3") {
        "Level 03"
    } else if lower.contains("roof") || lower.contains("b-4") {
        "Roof"
    } else if lower.contains("core") {
        "Core"
    } else {
        "Level 02"
    };
    format!("{lvl} · Reinforced concrete")
}

fn tool_placement_defaults(
    tool: AuthoringTool,
) -> (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
) {
    match tool {
        AuthoringTool::PlaceBeam => (
            "Place Beam",
            "RC Rectangular Beam",
            "300 × 550 mm",
            "Concrete C30/37",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::PlaceColumn => (
            "Place Column",
            "RC Rectangular Column",
            "400 × 400 mm",
            "Concrete C30/37",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::DrawWall => (
            "Draw Wall",
            "RC Shear / Partition Wall",
            "250 mm Core",
            "Concrete C30/37",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::PlaceDoor => (
            "Place Door",
            "Single Flush Door",
            "900 × 2,100 mm",
            "Timber FD30",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::PlaceWindow => (
            "Place Window",
            "Aluminium Casement",
            "1,200 × 1,500 mm",
            "Double Glazed",
            "Level 02 (+3.6 m)",
            "900 mm",
        ),
        AuthoringTool::PlaceFamily => (
            "Place Family",
            "Parametric Library",
            "Active Type",
            "Standard",
            "Level 01 (0.0 m)",
            "0 mm",
        ),
        AuthoringTool::Measure => (
            "Measure Distance",
            "3D Tape",
            "Point-to-Point",
            "—",
            "Active Plane",
            "0 mm",
        ),
        AuthoringTool::Move => (
            "Move Elements",
            "Transform",
            "Translation",
            "—",
            "Active Plane",
            "0 mm",
        ),
        AuthoringTool::PlaceBrace => (
            "Place Brace",
            "Steel SHS Diagonal",
            "150 × 150 × 8 mm",
            "Steel S355",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::PlaceSlab => (
            "Place Slab",
            "RC Two-Way Slab",
            "220 mm Structural",
            "Concrete C30/37",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::PlaceFooting => (
            "Place Footing",
            "Isolated Pad Footing",
            "1,800 × 1,800 × 500 mm",
            "Concrete C30/37",
            "Level 01 (0.0 m)",
            "-500 mm",
        ),
        AuthoringTool::PlaceRebar => (
            "Place Rebar",
            "Reinforcement Cage",
            "8B20 / B10@150",
            "Rebar B500B",
            "Host Member",
            "35 mm cover",
        ),
        AuthoringTool::PlaceOpening => (
            "Place Opening",
            "Slab / Wall Opening",
            "1,200 × 1,200 mm",
            "Void Cut",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::Copy => (
            "Copy Elements",
            "Modify",
            "Base-to-Target Copy",
            "—",
            "Active Plane",
            "0 mm",
        ),
        AuthoringTool::Rotate => (
            "Rotate Elements",
            "Modify",
            "Pivot + Angle",
            "—",
            "Active Plane",
            "0 deg",
        ),
        AuthoringTool::Mirror => (
            "Mirror Elements",
            "Modify",
            "Pick Mirror Axis",
            "—",
            "Active Plane",
            "0 mm",
        ),
        AuthoringTool::Array => (
            "Parametric Array",
            "Modify",
            "Linear · 4× @ 6,000 mm",
            "—",
            "Active Plane",
            "6,000 mm",
        ),
        AuthoringTool::Align => (
            "Align Elements",
            "Modify",
            "Face / Grid Reference",
            "—",
            "Active Plane",
            "0 mm",
        ),
        AuthoringTool::Trim => (
            "Trim / Extend",
            "Modify",
            "Corner / Boundary",
            "—",
            "Active Plane",
            "0 mm",
        ),
        AuthoringTool::Split => (
            "Split Element",
            "Modify",
            "Split at Pick Point",
            "—",
            "Active Plane",
            "0 mm",
        ),
        AuthoringTool::Pin => (
            "Pin / Lock",
            "Constraint",
            "Pin Registry Toggle",
            "—",
            "Selection",
            "—",
        ),
        AuthoringTool::PlaceGrid => (
            "Place Grid Axis",
            "Datum",
            "Bubble Head 6.5 mm",
            "—",
            "All Levels",
            "0 mm",
        ),
        AuthoringTool::PlaceLevel => (
            "Place Level Datum",
            "Datum",
            "Elevation Head",
            "—",
            "Global Z",
            "+3,600 mm",
        ),
        AuthoringTool::AssignSupports => (
            "Assign Supports",
            "Boundary Condition",
            "Fixed (Ux,Uy,Uz,Rx,Ry,Rz)",
            "—",
            "Level 01 (0.0 m)",
            "0 mm",
        ),
        AuthoringTool::AssignLoads => (
            "Assign Loads",
            "Area / Line Load",
            "Gk 2.0 + Qk 3.0 kN/m²",
            "ULS 01",
            "Level 02 (+3.6 m)",
            "0 mm",
        ),
        AuthoringTool::Offset => (
            "Offset",
            "Modify · Parallel Copy",
            "Wall Centerline",
            "—",
            "Active Work Plane",
            "1,000 mm",
        ),
        AuthoringTool::Unpin => (
            "Unpin",
            "Modify · Unlock",
            "Pin Registry",
            "—",
            "Selected Elements",
            "0 mm",
        ),
        AuthoringTool::Select => ("Select", "—", "—", "—", "—", "—"),
    }
}

fn snap_kind_label(kind: SnapKind) -> &'static str {
    match kind {
        SnapKind::Endpoint => "Endpoint",
        SnapKind::GridIntersection => "Grid",
        SnapKind::Intersection => "Intersect",
        SnapKind::Midpoint => "Midpoint",
        SnapKind::Center => "Center",
        SnapKind::Perpendicular => "Perp",
        SnapKind::PointCloud => "Point Cloud",
        SnapKind::Nearest => "Nearest",
    }
}

fn format_mm(meters: f64) -> String {
    let mm = (meters * 1000.0).round() as i64;
    if mm >= 1000 {
        format!("{},{:03} mm", mm / 1000, mm % 1000)
    } else {
        format!("{mm} mm")
    }
}

fn format_u32_mm(mm: u32) -> String {
    if mm >= 1000 {
        format!("{},{:03} mm", mm / 1000, mm % 1000)
    } else {
        format!("{mm} mm")
    }
}

fn collect_placement_levels(app: &AppState) -> Vec<(String, String)> {
    let mut levels: Vec<(f64, String)> = app
        .bus
        .graph()
        .nodes()
        .values()
        .filter_map(|node| match &node.payload {
            NodePayload::Level { elevation_m, name } if elevation_m.is_finite() => {
                Some((*elevation_m, name.clone()))
            }
            _ => None,
        })
        .collect();
    levels.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    if levels.is_empty() {
        return vec![
            ("Level 01".to_owned(), "L01".to_owned()),
            ("Level 02".to_owned(), "L02".to_owned()),
            ("Level 03".to_owned(), "L03".to_owned()),
            ("Roof".to_owned(), "Roof".to_owned()),
        ];
    }
    levels
        .into_iter()
        .map(|(_, name)| {
            let short = short_level_pill_label(&name);
            (name, short)
        })
        .collect()
}

fn short_level_pill_label(name: &str) -> String {
    let trimmed = name.trim();
    if let Some(rest) = trimmed.strip_prefix("Level ") {
        format!("L{}", rest.trim())
    } else {
        trimmed.to_owned()
    }
}

/// Buffered text draft for a single SI (`f64` meter) numeric field in [`PayloadEditor`].
///
/// Untouched fields (`dirty == false`) retain their exact canonical [`Self::source_si`] value on
/// commit, preventing rounded display formatting (such as `0.00 m` for a `3 mm` layer) from
/// silently corrupting geometry when another field is edited.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldDraft {
    /// Current formatted or user-edited input text.
    pub text: String,
    /// Whether the user edited this field since the last sync/commit.
    pub dirty: bool,
    /// Canonical SI meter value from the PIG payload.
    pub source_si: f64,
}

fn payload_si_entries(payload: &NodePayload) -> Vec<(String, f64)> {
    match payload {
        NodePayload::BoxSolid { origin, size } => vec![
            ("origin.0".to_owned(), origin[0]),
            ("origin.1".to_owned(), origin[1]),
            ("origin.2".to_owned(), origin[2]),
            ("size.0".to_owned(), size[0]),
            ("size.1".to_owned(), size[1]),
            ("size.2".to_owned(), size[2]),
        ],
        NodePayload::CylinderSolid { radius, height, .. } => vec![
            ("cyl.radius".to_owned(), *radius),
            ("cyl.height".to_owned(), *height),
        ],
        NodePayload::CustomJson(val) => {
            let Ok(wall) = WallSpec::deserialize(val) else {
                return Vec::new();
            };
            let mut entries = Vec::with_capacity(1 + wall.assembly.layers.len());
            entries.push(("wall.height_m".to_owned(), wall.height_m));
            for (idx, layer) in wall.assembly.layers.iter().enumerate() {
                entries.push((format!("wall.layer.{idx}.thickness_m"), layer.thickness_m));
            }
            entries
        }
        _ => Vec::new(),
    }
}

/// Synchronizes `drafts` with `payload` in `unit_sys`, resetting untouched fields or on node/unit changes.
pub fn sync_payload_drafts(
    drafts: &mut BTreeMap<String, FieldDraft>,
    unit_sys: DisplayUnitSystem,
    payload: &NodePayload,
    force_reset: bool,
) {
    let entries = payload_si_entries(payload);
    if force_reset {
        drafts.clear();
    }
    for (key, canonical_si) in entries {
        let should_update = match drafts.get(&key) {
            None => true,
            Some(existing) => !existing.dirty && (existing.source_si - canonical_si).abs() > 1e-12,
        };
        if should_update {
            drafts.insert(
                key,
                FieldDraft {
                    text: format_input_si(canonical_si, unit_sys),
                    dirty: false,
                    source_si: canonical_si,
                },
            );
        }
    }
}

/// Marks `key` as dirty with user-entered `text`.
pub fn set_field_draft_text(drafts: &mut BTreeMap<String, FieldDraft>, key: &str, text: String) {
    if let Some(draft) = drafts.get_mut(key) {
        draft.text = text;
        draft.dirty = true;
    } else {
        drafts.insert(
            key.to_owned(),
            FieldDraft {
                text,
                dirty: true,
                source_si: 0.0,
            },
        );
    }
}

/// Restores `key` back to its canonical `source_si` formatted in `unit_sys`.
pub fn reset_field_draft(
    drafts: &mut BTreeMap<String, FieldDraft>,
    key: &str,
    unit_sys: DisplayUnitSystem,
) {
    if let Some(draft) = drafts.get_mut(key) {
        draft.text = format_input_si(draft.source_si, unit_sys);
        draft.dirty = false;
    }
}

fn resolve_draft_value(
    drafts: &BTreeMap<String, FieldDraft>,
    key: &str,
    fallback_si: f64,
    unit_sys: DisplayUnitSystem,
    positive_only: bool,
) -> Result<(bool, f64), AppError> {
    let Some(draft) = drafts.get(key) else {
        return Ok((false, fallback_si));
    };
    if !draft.dirty {
        return Ok((false, draft.source_si));
    }
    let parsed = parse_length_to_si(&draft.text, unit_sys)?;
    if !parsed.is_finite() || (positive_only && parsed <= 0.0) {
        return Err(AppError::InvalidInput(format!(
            "field '{key}' must be finite{}",
            if positive_only { " and > 0" } else { "" }
        )));
    }
    Ok((true, parsed))
}

/// Commits only `dirty == true` fields from `drafts` into an updated [`NodePayload`], preserving
/// every untouched field at its exact canonical `f64` [`FieldDraft::source_si`].
pub fn commit_payload_drafts(
    payload: &NodePayload,
    drafts: &mut BTreeMap<String, FieldDraft>,
    unit_sys: DisplayUnitSystem,
) -> Result<Option<NodePayload>, AppError> {
    let next_payload = match payload {
        NodePayload::BoxSolid { origin, size } => {
            let mut any_dirty = false;
            let mut next_origin = *origin;
            let mut next_size = *size;
            for axis in 0..3 {
                let o_key = format!("origin.{axis}");
                let (o_dirty, o_val) =
                    resolve_draft_value(drafts, &o_key, origin[axis], unit_sys, false)?;
                any_dirty |= o_dirty;
                next_origin[axis] = o_val;

                let s_key = format!("size.{axis}");
                let (s_dirty, s_val) =
                    resolve_draft_value(drafts, &s_key, size[axis], unit_sys, true)?;
                any_dirty |= s_dirty;
                next_size[axis] = s_val;
            }
            if !any_dirty {
                return Ok(None);
            }
            NodePayload::BoxSolid {
                origin: next_origin,
                size: next_size,
            }
        }
        NodePayload::CylinderSolid {
            origin,
            axis,
            radius,
            height,
        } => {
            let (r_dirty, next_r) =
                resolve_draft_value(drafts, "cyl.radius", *radius, unit_sys, true)?;
            let (h_dirty, next_h) =
                resolve_draft_value(drafts, "cyl.height", *height, unit_sys, true)?;
            if !r_dirty && !h_dirty {
                return Ok(None);
            }
            NodePayload::CylinderSolid {
                origin: *origin,
                axis: *axis,
                radius: next_r,
                height: next_h,
            }
        }
        NodePayload::CustomJson(val) => {
            let Ok(mut wall) = WallSpec::deserialize(val) else {
                return Ok(None);
            };
            let mut any_dirty = false;
            let (h_dirty, next_h) =
                resolve_draft_value(drafts, "wall.height_m", wall.height_m, unit_sys, true)?;
            any_dirty |= h_dirty;
            wall.height_m = next_h;

            for (idx, layer) in wall.assembly.layers.iter_mut().enumerate() {
                let key = format!("wall.layer.{idx}.thickness_m");
                let (l_dirty, next_t) =
                    resolve_draft_value(drafts, &key, layer.thickness_m, unit_sys, true)?;
                any_dirty |= l_dirty;
                layer.thickness_m = next_t;
            }
            if !any_dirty {
                return Ok(None);
            }
            let mut next_val = serde_json::to_value(&wall).map_err(|err| {
                AppError::InvalidInput(format!("failed to serialize wall spec: {err}"))
            })?;
            if let Some(loc_line) = val.get("location_line")
                && let Some(obj) = next_val.as_object_mut()
            {
                obj.insert("location_line".to_owned(), loc_line.clone());
            }
            NodePayload::CustomJson(next_val)
        }
        _ => return Ok(None),
    };

    sync_payload_drafts(drafts, unit_sys, &next_payload, true);
    Ok(Some(next_payload))
}

/// Extracts [`WallLocationLine`] from a `WallSpec` `CustomJson` object, defaulting to `Centerline`.
#[must_use]
pub fn wall_location_line_from_json(val: &serde_json::Value) -> WallLocationLine {
    val.get("location_line")
        .and_then(serde_json::Value::as_str)
        .and_then(WallLocationLine::from_code)
        .unwrap_or(WallLocationLine::Centerline)
}

/// Returns a cloned `WallSpec` JSON payload with `"location_line"` updated without mutating
/// layer thicknesses or wall dimensions.
#[must_use]
pub fn with_wall_location_line(
    val: &serde_json::Value,
    line: WallLocationLine,
) -> serde_json::Value {
    let mut next = val.clone();
    if let Some(obj) = next.as_object_mut() {
        obj.insert(
            "location_line".to_owned(),
            serde_json::Value::String(line.code().to_owned()),
        );
    }
    next
}

fn commit_inspector_drafts(
    mut state: Signal<AppState>,
    bridge: CopyValue<SharedViewportBridge>,
    mut drafts: Signal<BTreeMap<String, FieldDraft>>,
    node_id: NodeId,
    payload: &NodePayload,
) {
    let mut app = state.write();
    let unit_sys = app.display_unit_system;
    let mut map = drafts.peek().clone();
    match commit_payload_drafts(payload, &mut map, unit_sys) {
        Ok(Some(next_payload)) => {
            if let Err(err) = app.set_payload(node_id, next_payload) {
                app.status_message = format!("Edit error: {err}");
            } else {
                drafts.set(map);
            }
        }
        Ok(None) => {}
        Err(err) => {
            app.status_message = format!("Edit error: {err}");
        }
    }
    sync_bridge(&bridge.read(), &app);
}

fn draft_value_for(drafts: &BTreeMap<String, FieldDraft>, key: &str) -> String {
    drafts.get(key).map(|d| d.text.clone()).unwrap_or_default()
}

fn render_scalar_draft_input(
    mut state: Signal<AppState>,
    bridge: CopyValue<SharedViewportBridge>,
    mut drafts: Signal<BTreeMap<String, FieldDraft>>,
    node_id: NodeId,
    payload: &NodePayload,
    field_key: String,
    val_str: String,
) -> Element {
    let key_input = field_key.clone();
    let key_esc = field_key;
    let payload_change = payload.clone();
    let payload_enter = payload.clone();
    rsx! {
        input {
            class: "num-input tabular-nums",
            r#type: "text",
            value: "{val_str}",
            onfocusin: move |_| state.write().set_text_input_focused(true),
            onfocusout: move |_| state.write().set_text_input_focused(false),
            oninput: move |evt| {
                let mut map = drafts.peek().clone();
                set_field_draft_text(&mut map, &key_input, evt.value());
                drafts.set(map);
            },
            onchange: move |_| {
                commit_inspector_drafts(state, bridge, drafts, node_id, &payload_change);
            },
            onkeydown: move |evt| {
                match evt.key() {
                    Key::Named(NamedKey::Enter) => {
                        commit_inspector_drafts(state, bridge, drafts, node_id, &payload_enter);
                    }
                    Key::Named(NamedKey::Escape) => {
                        let unit_sys = state.read().display_unit_system;
                        let mut map = drafts.peek().clone();
                        reset_field_draft(&mut map, &key_esc, unit_sys);
                        drafts.set(map);
                    }
                    _ => {}
                }
            },
        }
    }
}

fn render_vec3_draft_row(
    state: Signal<AppState>,
    bridge: CopyValue<SharedViewportBridge>,
    drafts: Signal<BTreeMap<String, FieldDraft>>,
    draft_snapshot: &BTreeMap<String, FieldDraft>,
    node_id: NodeId,
    payload: &NodePayload,
    key_prefix: &str,
) -> Element {
    const AXIS_LABELS: [&str; 3] = ["X", "Y", "Z"];
    const AXIS_CLASSES: [&str; 3] = [
        "vec3-axis vec3-axis-x",
        "vec3-axis vec3-axis-y",
        "vec3-axis vec3-axis-z",
    ];
    rsx! {
        div { class: "vec3-row",
            for axis in 0..3 {
                {
                    let key = format!("{key_prefix}.{axis}");
                    let val_str = draft_value_for(draft_snapshot, &key);
                    let axis_lbl = AXIS_LABELS[axis];
                    let axis_cls = AXIS_CLASSES[axis];
                    rsx! {
                        div { key: "{key_prefix}-{axis}", class: "vec3-cell",
                            span { class: "{axis_cls}", "{axis_lbl}" }
                            {render_scalar_draft_input(state, bridge, drafts, node_id, payload, key, val_str)}
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PayloadEditor(node_id: NodeId, payload: NodePayload) -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut drafts = use_signal(BTreeMap::<String, FieldDraft>::new);
    let mut sync_key = use_signal(|| (NodeId(0), DisplayUnitSystem::Mm, 0_u64));

    let (unit_sys, graph_rev) = {
        let app = state.read();
        (app.display_unit_system, app.bus.graph().revision().get())
    };
    let desired_sync = (node_id, unit_sys, graph_rev);
    let prev_sync = *sync_key.peek();
    if prev_sync != desired_sync {
        let force_reset = prev_sync.0 != node_id || prev_sync.2 != graph_rev;
        let unit_changed = prev_sync.1 != unit_sys;
        let mut map = drafts.peek().clone();
        if force_reset {
            sync_payload_drafts(&mut map, unit_sys, &payload, true);
        } else if unit_changed {
            for draft in map.values_mut() {
                if !draft.dirty {
                    draft.text = format_input_si(draft.source_si, unit_sys);
                }
            }
            sync_payload_drafts(&mut map, unit_sys, &payload, false);
        }
        drafts.set(map);
        sync_key.set(desired_sync);
    }

    let draft_snapshot = drafts.read().clone();
    let unit_label = unit_sys.short_label();

    match &payload {
        NodePayload::BoxSolid { .. } => {
            rsx! {
                div { class: "section-subtitle", "Geometry ({unit_label})" }
                div { class: "vec3-stack",
                    div { class: "vec3-field",
                        span { class: "field-label vec3-field-label", "Origin" }
                        {render_vec3_draft_row(state, bridge, drafts, &draft_snapshot, node_id, &payload, "origin")}
                    }
                    div { class: "vec3-field",
                        span { class: "field-label vec3-field-label", "Size" }
                        {render_vec3_draft_row(state, bridge, drafts, &draft_snapshot, node_id, &payload, "size")}
                    }
                }
            }
        }
        NodePayload::CylinderSolid { .. } => {
            let rad_val = draft_value_for(&draft_snapshot, "cyl.radius");
            let ht_val = draft_value_for(&draft_snapshot, "cyl.height");
            rsx! {
                div { class: "section-subtitle", "Cylinder Geometry ({unit_label})" }
                div { class: "form-grid",
                    span { class: "field-label", "Radius" }
                    {render_scalar_draft_input(state, bridge, drafts, node_id, &payload, "cyl.radius".to_owned(), rad_val)}
                    span { class: "field-label", "Height" }
                    {render_scalar_draft_input(state, bridge, drafts, node_id, &payload, "cyl.height".to_owned(), ht_val)}
                }
            }
        }
        NodePayload::CustomJson(val) => {
            let Ok(wall) = WallSpec::deserialize(val) else {
                return rsx! {};
            };
            let active_line = wall_location_line_from_json(val);
            let height_val = draft_value_for(&draft_snapshot, "wall.height_m");
            let val_for_lines = val.clone();
            rsx! {
                div { class: "section-subtitle", "Wall Geometry ({unit_label})" }
                div { class: "form-grid",
                    span { class: "field-label", "Height" }
                    {render_scalar_draft_input(state, bridge, drafts, node_id, &payload, "wall.height_m".to_owned(), height_val)}
                    span { class: "field-label", "Loc. Line" }
                    div { class: "inspector-type-pills",
                        for line in WallLocationLine::ALL {
                            {
                                let pill_cls = if line == active_line {
                                    "lib-type-pill lib-type-pill-active"
                                } else {
                                    "lib-type-pill"
                                };
                                let json_src = val_for_lines.clone();
                                rsx! {
                                    button {
                                        key: "wll-{line.code()}",
                                        class: "{pill_cls}",
                                        r#type: "button",
                                        title: "{line.label()}",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            let next_json = with_wall_location_line(&json_src, line);
                                            if let Err(err) = app.set_payload(
                                                node_id,
                                                NodePayload::CustomJson(next_json),
                                            ) {
                                                app.status_message = format!("Edit error: {err}");
                                            }
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        "{line.short_label()}"
                                    }
                                }
                            }
                        }
                    }
                    for (idx, layer) in wall.assembly.layers.iter().enumerate() {
                        {
                            let key = format!("wall.layer.{idx}.thickness_m");
                            let val_str = draft_value_for(&draft_snapshot, &key);
                            let layer_lbl = if layer.name.is_empty() {
                                format!("Layer {}", idx + 1)
                            } else {
                                layer.name.clone()
                            };
                            rsx! {
                                span { key: "wl-lbl-{idx}", class: "field-label truncate", "{layer_lbl}" }
                                div { class: "wall-layer-row",
                                    {render_scalar_draft_input(state, bridge, drafts, node_id, &payload, key, val_str)}
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => rsx! {},
    }
}

fn summarize_multi_selection(nodes: &[PigNode]) -> (String, String) {
    let mut categories = std::collections::BTreeSet::new();
    let mut levels = std::collections::BTreeSet::new();
    for node in nodes {
        let lower = node.name.to_ascii_lowercase();
        let cat = if lower.contains("beam") {
            "Structural Framing"
        } else if lower.contains("col") {
            "Structural Columns"
        } else if lower.contains("slab") {
            "Structural Floors"
        } else if lower.contains("wall") {
            "Structural Walls"
        } else {
            "Parametric Elements"
        };
        categories.insert(cat);

        let z_m = match &node.payload {
            NodePayload::BoxSolid { origin, .. } | NodePayload::CylinderSolid { origin, .. } => {
                Some(origin[2])
            }
            NodePayload::CustomJson(val) => val
                .get("origin")
                .and_then(serde_json::Value::as_array)
                .and_then(|arr| arr.get(2))
                .and_then(serde_json::Value::as_f64),
            _ => None,
        };
        let level_label = match z_m {
            Some(z) if z < 1.8 => "Level 01 (0.0 m)",
            Some(z) if z < 5.4 => "Level 02 (+3.6 m)",
            Some(z) if z < 9.0 => "Level 03 (+7.2 m)",
            Some(_) => "Roof (+10.8 m)",
            None => "Project Datum",
        };
        levels.insert(level_label);
    }
    let cat_summary = if categories.len() == 1 {
        categories
            .iter()
            .next()
            .copied()
            .unwrap_or("Mixed Categories")
            .to_owned()
    } else {
        format!("Mixed ({} categories)", categories.len())
    };
    let level_summary = if levels.len() == 1 {
        levels
            .iter()
            .next()
            .copied()
            .unwrap_or("Multiple Levels")
            .to_owned()
    } else {
        format!("Multiple ({} levels)", levels.len())
    };
    (cat_summary, level_summary)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use aecr_arch::{LayerFunction, WallAssembly, WallLayer, WallSpec};
    use aecr_cost::WorkSection;
    use aecr_pig::{DatumAnchor, ElementGuid, NodeId, NodePayload};
    use serde::Deserialize as _;

    use super::{
        FieldDraft, commit_payload_drafts, set_field_draft_text, sync_payload_drafts,
        wall_location_line_from_json, with_wall_location_line,
    };
    use crate::authoring::WallLocationLine;
    use crate::error::AppError;
    use crate::units::DisplayUnitSystem;

    #[test]
    fn dirty_field_guard_preserves_3mm_wall_layer_when_editing_in_meters() -> Result<(), AppError> {
        let spec = WallSpec {
            id: "W-3MM".to_owned(),
            guid: ElementGuid::from_seed(b"w-3mm-test"),
            start: [0.0, 0.0],
            end: [5.0, 0.0],
            base_anchor: DatumAnchor::LevelDatum {
                level_id: NodeId(1),
                elevation_offset_m: 0.0,
            },
            top_anchor: None,
            start_grid: None,
            end_grid: None,
            base_elevation_m: 0.0,
            height_m: 3.2,
            assembly: WallAssembly {
                name: "Compound Wall".to_owned(),
                layers: vec![
                    WallLayer::new("Skim Coat", LayerFunction::FinishExterior, 0.003, "Plaster"),
                    WallLayer::new("Core", LayerFunction::Core, 0.200, "Masonry"),
                ],
            },
            openings: Vec::new(),
            work_section: WorkSection::BrickworkAndBlockwork,
            rate_code: "ISO-BRK-115".to_owned(),
            phase: None,
        };
        let json_val = serde_json::to_value(&spec)
            .map_err(|err| AppError::InvalidInput(format!("serialize wall failed: {err}")))?;
        let payload = NodePayload::CustomJson(json_val);

        // Sync drafts in Meters: 0.003 m displays rounded as "0.00"!
        let mut drafts: BTreeMap<String, FieldDraft> = BTreeMap::new();
        sync_payload_drafts(&mut drafts, DisplayUnitSystem::M, &payload, true);
        let layer0 = drafts
            .get("wall.layer.0.thickness_m")
            .ok_or_else(|| AppError::InvalidInput("missing wall.layer.0 draft".to_owned()))?;
        assert_eq!(layer0.text, "0.00");
        assert!(!layer0.dirty);
        assert!((layer0.source_si - 0.003).abs() < 1e-12);

        // Edit ONLY wall.height_m to "4 m" (or "4000 mm") and commit.
        set_field_draft_text(&mut drafts, "wall.height_m", "4.0".to_owned());
        let updated = commit_payload_drafts(&payload, &mut drafts, DisplayUnitSystem::M)?
            .ok_or_else(|| AppError::InvalidInput("expected updated wall payload".to_owned()))?;
        let NodePayload::CustomJson(updated_json) = updated else {
            return Err(AppError::InvalidInput("expected CustomJson".to_owned()));
        };
        let committed_wall = WallSpec::deserialize(&updated_json)
            .map_err(|err| AppError::InvalidInput(format!("deserialize failed: {err}")))?;

        // Height updated to 4.0 m while untouched 3 mm (0.003 m) layer survived exact!
        assert!((committed_wall.height_m - 4.0).abs() < 1e-12);
        assert!((committed_wall.assembly.layers[0].thickness_m - 0.003).abs() < 1e-12);
        assert!((committed_wall.assembly.layers[1].thickness_m - 0.200).abs() < 1e-12);

        // Location line updates preserve canonical thicknesses.
        let with_loc = with_wall_location_line(&updated_json, WallLocationLine::CoreFaceExterior);
        assert_eq!(
            wall_location_line_from_json(&with_loc),
            WallLocationLine::CoreFaceExterior
        );
        Ok(())
    }

    #[test]
    fn dirty_field_guard_preserves_untouched_box_axes_in_meters() -> Result<(), AppError> {
        let payload = NodePayload::BoxSolid {
            origin: [0.003, 1.5, 0.0],
            size: [0.4, 0.4, 3.6],
        };
        let mut drafts = BTreeMap::new();
        sync_payload_drafts(&mut drafts, DisplayUnitSystem::M, &payload, true);
        assert_eq!(
            drafts.get("origin.0").map(|d| d.text.as_str()),
            Some("0.00")
        );

        set_field_draft_text(&mut drafts, "size.2", "4200 mm".to_owned());
        let updated = commit_payload_drafts(&payload, &mut drafts, DisplayUnitSystem::M)?
            .ok_or_else(|| AppError::InvalidInput("expected updated box payload".to_owned()))?;
        let NodePayload::BoxSolid { origin, size } = updated else {
            return Err(AppError::InvalidInput("expected BoxSolid".to_owned()));
        };
        assert!((origin[0] - 0.003).abs() < 1e-12);
        assert!((origin[1] - 1.5).abs() < 1e-12);
        assert!((size[2] - 4.2).abs() < 1e-12);
        Ok(())
    }
}
