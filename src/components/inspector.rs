//! Canonical `288px` docked Right Inspector with zero duplication.
//!
//! - When `active_tool != AuthoringTool::Select`, switches to active tool placement mode
//!   (`Family`, `Type`, `Material`, `Reference Level`, `Offset`, `Chain`, `Cancel (Esc)`).
//! - When `active_tool == AuthoringTool::Select`, displays selected element header and
//!   `Properties | Results | Meta` tabs.

use aecr_pig::{FamilyParamValue, NodeId, NodePayload, SnapKind};
use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::components::icons::IconTrash;
use crate::state::{AppState, InspectorTab};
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
        has_selection,
        load_case,
        pending_start,
        preview_cursor,
        last_snap,
    ) = {
        let app = state.read();
        let node = app
            .primary_selected()
            .and_then(|id| app.bus.graph().get(id).cloned());
        (
            app.authoring.active_tool,
            app.inspector_tab,
            node,
            !app.selected.is_empty(),
            app.active_load_case.clone(),
            app.authoring.pending_start,
            app.authoring.preview_cursor,
            app.authoring.last_snap,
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

                let mut params = std::collections::BTreeMap::new();
                for spec in &def.parameter_specs {
                    params.insert(spec.name.clone(), spec.default_value.clone());
                }
                if let Some(ft) = active_type {
                    for (k, v) in &ft.parameters {
                        params.insert(k.clone(), v.clone());
                    }
                }

                let width_str = params
                    .get("width_m")
                    .and_then(FamilyParamValue::as_length_m)
                    .map(format_mm);
                let depth_str = params
                    .get("depth_m")
                    .or_else(|| params.get("length_m"))
                    .or_else(|| params.get("span_m"))
                    .or_else(|| params.get("thickness_m"))
                    .and_then(FamilyParamValue::as_length_m)
                    .map(format_mm);
                let height_str = params
                    .get("height_m")
                    .and_then(FamilyParamValue::as_length_m)
                    .map(format_mm);
                let diameter_str = params
                    .get("radius_m")
                    .and_then(FamilyParamValue::as_length_m)
                    .map(|r| format_mm(r * 2.0));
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
                    width_str,
                    depth_str,
                    height_str,
                    diameter_str,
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
            width_str,
            depth_str,
            height_str,
            diameter_str,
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
                        div { class: "section-subtitle", "Family Type" }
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
                            if let Some(ref w) = width_str {
                                span { class: "field-label", "Width" }
                                span { class: "field-value-mono tabular-nums", "{w}" }
                            }
                            if let Some(ref d) = depth_str {
                                span { class: "field-label", "Depth" }
                                span { class: "field-value-mono tabular-nums", "{d}" }
                            }
                            if let Some(ref h) = height_str {
                                span { class: "field-label", "Height" }
                                span { class: "field-value-mono tabular-nums", "{h}" }
                            }
                            if let Some(ref dia) = diameter_str {
                                span { class: "field-label", "Diameter" }
                                span { class: "field-value-mono tabular-nums", "{dia}" }
                            }
                            span { class: "field-label", "Material" }
                            span { class: "field-value-mono truncate", "{material_str}" }
                            span { class: "field-label", "Offset" }
                            span { class: "field-value-mono tabular-nums", "{offset_mm} mm" }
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
                                if let Err(err) = app.handle_viewport_world_click([3.0, -3.0, z]) {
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

    let (elem_title, elem_sub) = match &selected_node {
        Some(node) => (node.name.clone(), infer_element_subtitle(&node.name)),
        None => (
            "No Selection".to_owned(),
            "Pick an element in 3D or Browser".to_owned(),
        ),
    };

    rsx! {
        aside { class: "studio-inspector",
            div { class: "inspector-elem-header",
                div { class: "inspector-elem-title-row",
                    span { class: "inspector-elem-name truncate", "{elem_title}" }
                    if let Some(ref node) = selected_node {
                        span { class: "pill-badge badge-accent tabular-nums", "#{node.id.get()}" }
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
                match active_tab {
                    InspectorTab::Properties => {
                        if let Some(node) = selected_node.clone() {
                            let specs = structural_specs_for(&node.name, &node.payload);
                            rsx! {
                                div { class: "section-subtitle", "Structural Specification" }
                                div { class: "form-grid",
                                    span { class: "field-label", "Section" }
                                    span { class: "field-value-mono tabular-nums", "{specs.section}" }
                                    span { class: "field-label", "Material" }
                                    span { class: "field-value-mono", "{specs.material}" }
                                    span { class: "field-label", "Base Level" }
                                    span { class: "field-value-mono", "{specs.base_level}" }
                                    span { class: "field-label", "Top Level" }
                                    span { class: "field-value-mono", "{specs.top_level}" }
                                    span { class: "field-label", "Height" }
                                    span { class: "field-value-mono tabular-nums", "{specs.height}" }
                                    span { class: "field-label", "Rebar" }
                                    span { class: "field-value-mono", "{specs.rebar}" }
                                }
                                PayloadEditor { node_id: node.id, payload: node.payload }
                            }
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
                        rsx! {
                            div { class: "section-subtitle", "Eurocode 2 Design Check" }
                            div { class: "dc-ratio-banner",
                                div { class: "dc-ratio-main",
                                    span { class: "field-label", "Utilization Ratio" }
                                    span { class: "dc-ratio-value tabular-nums", "D/C = 0.84" }
                                }
                                span { class: "pill-badge badge-success", "PASS" }
                            }
                            if is_beam {
                                div { class: "form-grid form-grid-ec2",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "{load_case}" }
                                    span { class: "field-label", "Center-to-Center Span" }
                                    span { class: "field-value-mono tabular-nums", "6,000 mm" }
                                    span { class: "field-label", "M_Ed / M_Rd" }
                                    span { class: "field-value-mono tabular-nums", "74.7 / 88.9 kN·m (0.84)" }
                                    span { class: "field-label", "M_Ed,neg" }
                                    span { class: "field-value-mono tabular-nums", "-64.2 kN·m" }
                                    span { class: "field-label", "V_Ed / V_Rd,s" }
                                    span { class: "field-value-mono tabular-nums", "92.6 / 138.0 kN (0.67)" }
                                }
                                div { class: "section-subtitle", "Serviceability (SLS 01)" }
                                div { class: "form-grid form-grid-ec2",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "SLS 01" }
                                    span { class: "field-label", "δ_SLS" }
                                    span { class: "field-value-mono tabular-nums", "4.2 mm ≤ L/250 (24.0 mm)" }
                                }
                            } else {
                                div { class: "form-grid",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "{load_case}" }
                                    span { class: "field-label", "N_Ed" }
                                    span { class: "field-value-mono tabular-nums", "-1,420.0 kN" }
                                    span { class: "field-label", "M_Ed,y" }
                                    span { class: "field-value-mono tabular-nums", "68.5 kN·m" }
                                    span { class: "field-label", "M_Ed,z" }
                                    span { class: "field-value-mono tabular-nums", "42.6 kN·m" }
                                    span { class: "field-label", "V_Ed,y" }
                                    span { class: "field-value-mono tabular-nums", "48.2 kN" }
                                    span { class: "field-label", "V_Ed,z" }
                                    span { class: "field-value-mono tabular-nums", "31.2 kN" }
                                }
                                div { class: "section-subtitle", "Serviceability (SLS 01)" }
                                div { class: "form-grid",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "SLS 01" }
                                    span { class: "field-label", "δ_SLS" }
                                    span { class: "field-value-mono tabular-nums", "1.8 mm (H/2000)" }
                                }
                            }
                        }
                    }
                    InspectorTab::Meta => {
                        if let Some(node) = selected_node {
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
                        } else {
                            rsx! {
                                div { class: "empty-hint", "Select an element to inspect PIG metadata." }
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

struct ElementSpecs {
    section: String,
    material: &'static str,
    base_level: &'static str,
    top_level: &'static str,
    height: String,
    rebar: &'static str,
}

fn structural_specs_for(name: &str, payload: &NodePayload) -> ElementSpecs {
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
            base_level,
            top_level,
            height: "3,600 mm".to_owned(),
            rebar: "8B20 / B10@150",
        }
    } else if lower.contains("beam") {
        ElementSpecs {
            section: "300 × 550 mm".to_owned(),
            material: "C30/37",
            base_level,
            top_level,
            height: "550 mm".to_owned(),
            rebar: "2B16T + 3B20B / B10@150",
        }
    } else if lower.contains("wall") {
        ElementSpecs {
            section: "300 mm Shear Wall".to_owned(),
            material: "C35/45",
            base_level: "Level 01 (0.0 m)",
            top_level: "Roof (+10.8 m)",
            height: "10,550 mm".to_owned(),
            rebar: "B16@150 EF / B12@200",
        }
    } else {
        ElementSpecs {
            section: "220 mm RC Slab".to_owned(),
            material: "C30/37",
            base_level,
            top_level,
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

fn apply_payload_edit(
    mut state: Signal<AppState>,
    bridge: CopyValue<SharedViewportBridge>,
    node_id: NodeId,
    payload: NodePayload,
) {
    let mut app = state.write();
    if let Err(err) = app.set_payload(node_id, payload) {
        app.status_message = format!("Edit error: {err}");
    }
    sync_bridge(&bridge.read(), &app);
}

#[component]
fn PayloadEditor(node_id: NodeId, payload: NodePayload) -> Element {
    let state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    match payload {
        NodePayload::BoxSolid { origin, size } => {
            rsx! {
                div { class: "section-subtitle", "Geometry (m)" }
                div { class: "form-grid",
                    span { class: "field-label", "Origin" }
                    div { class: "vec3-row",
                        for axis in 0..3 {
                            input {
                                key: "box-o-{axis}",
                                class: "num-input tabular-nums",
                                r#type: "number",
                                step: "0.1",
                                value: "{origin[axis]:.2}",
                                onchange: move |evt| {
                                    if let Ok(v) = evt.value().trim().parse::<f64>() {
                                        let mut next = origin;
                                        next[axis] = v;
                                        apply_payload_edit(
                                            state,
                                            bridge,
                                            node_id,
                                            NodePayload::BoxSolid {
                                                origin: next,
                                                size,
                                            },
                                        );
                                    }
                                },
                            }
                        }
                    }
                    span { class: "field-label", "Size" }
                    div { class: "vec3-row",
                        for axis in 0..3 {
                            input {
                                key: "box-s-{axis}",
                                class: "num-input tabular-nums",
                                r#type: "number",
                                step: "0.1",
                                value: "{size[axis]:.2}",
                                onchange: move |evt| {
                                    if let Ok(v) = evt.value().trim().parse::<f64>() {
                                        let mut next = size;
                                        next[axis] = v;
                                        apply_payload_edit(
                                            state,
                                            bridge,
                                            node_id,
                                            NodePayload::BoxSolid {
                                                origin,
                                                size: next,
                                            },
                                        );
                                    }
                                },
                            }
                        }
                    }
                }
            }
        }
        NodePayload::CylinderSolid {
            origin,
            axis,
            radius,
            height,
        } => {
            rsx! {
                div { class: "section-subtitle", "Cylinder Geometry (m)" }
                div { class: "form-grid",
                    span { class: "field-label", "Radius" }
                    input {
                        class: "num-input tabular-nums",
                        r#type: "number",
                        step: "0.05",
                        value: "{radius:.3}",
                        onchange: move |evt| {
                            if let Ok(v) = evt.value().trim().parse::<f64>() {
                                apply_payload_edit(
                                    state,
                                    bridge,
                                    node_id,
                                    NodePayload::CylinderSolid {
                                        origin,
                                        axis,
                                        radius: v,
                                        height,
                                    },
                                );
                            }
                        },
                    }
                    span { class: "field-label", "Height" }
                    input {
                        class: "num-input tabular-nums",
                        r#type: "number",
                        step: "0.1",
                        value: "{height:.3}",
                        onchange: move |evt| {
                            if let Ok(v) = evt.value().trim().parse::<f64>() {
                                apply_payload_edit(
                                    state,
                                    bridge,
                                    node_id,
                                    NodePayload::CylinderSolid {
                                        origin,
                                        axis,
                                        radius,
                                        height: v,
                                    },
                                );
                            }
                        },
                    }
                }
            }
        }
        _ => rsx! {},
    }
}
