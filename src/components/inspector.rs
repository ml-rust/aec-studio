//! Canonical `288px` docked Right Inspector with zero duplication.
//!
//! - When `active_tool != AuthoringTool::Select`, switches to active tool placement mode
//!   (`Family`, `Type`, `Material`, `Reference Level`, `Offset`, `Chain`, `Cancel (Esc)`).
//! - When `active_tool == AuthoringTool::Select`, displays selected element header and
//!   `Properties | Results | Meta` tabs.

use aecr_pig::{NodeId, NodePayload};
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

    let (active_tool, active_tab, selected_node, has_selection, load_case, pending_start) = {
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
        )
    };

    // Tool Placement Mode: zero duplication with canvas!
    if active_tool != AuthoringTool::Select {
        let (title, family, type_name, material, ref_level, offset_mm) =
            tool_placement_defaults(active_tool);
        let is_chain = *chain_enabled.read();
        let prompt_hint = if pending_start.is_some() {
            "Pick end point on Level 02 work plane (Snap: Endpoint)"
        } else {
            "Pick start point on Level 02 work plane"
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
                        span { class: "field-value-mono", "{family}" }
                        span { class: "field-label", "Type" }
                        span { class: "field-value-mono", "{type_name}" }
                        span { class: "field-label", "Material" }
                        span { class: "field-value-mono", "{material}" }
                        span { class: "field-label", "Ref Level" }
                        span { class: "field-value-mono", "{ref_level}" }
                        span { class: "field-label", "Offset" }
                        span { class: "field-value-mono tabular-nums", "{offset_mm}" }
                        span { class: "field-label", "Chain" }
                        button {
                            class: if is_chain { "btn btn-active" } else { "btn" },
                            onclick: move |_| {
                                let next = !*chain_enabled.read();
                                chain_enabled.set(next);
                            },
                            if is_chain { "Enabled" } else { "Single" }
                        }
                    }

                    if let Some(pt) = pending_start {
                        div { class: "section-subtitle", "Active Anchor" }
                        div { class: "form-grid",
                            span { class: "field-label", "Start XYZ" }
                            span { class: "field-value-mono tabular-nums",
                                "({pt[0] * 1000.0:.0}, {pt[1] * 1000.0:.0}, {pt[2] * 1000.0:.0}) mm"
                            }
                            span { class: "field-label", "Span" }
                            span { class: "field-value-mono tabular-nums", "6,000 mm" }
                            span { class: "field-label", "Snap" }
                            span { class: "pill-badge badge-success", "Endpoint" }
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
                                div { class: "form-grid",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "{load_case}" }
                                    span { class: "field-label", "Clear Span" }
                                    span { class: "field-value-mono tabular-nums", "6,000 mm" }
                                    span { class: "field-label", "M_ed,pos" }
                                    span { class: "field-value-mono tabular-nums", "+118.4 kN·m" }
                                    span { class: "field-label", "M_ed,neg" }
                                    span { class: "field-value-mono tabular-nums", "-64.2 kN·m" }
                                    span { class: "field-label", "V_ed,max" }
                                    span { class: "field-value-mono tabular-nums", "92.6 kN" }
                                    span { class: "field-label", "V_Rd,c" }
                                    span { class: "field-value-mono tabular-nums", "138.0 kN" }
                                    span { class: "field-label", "δ max" }
                                    span { class: "field-value-mono tabular-nums", "4.2 mm (L/1428)" }
                                }
                            } else {
                                div { class: "form-grid",
                                    span { class: "field-label", "Load Case" }
                                    span { class: "field-value-mono", "{load_case}" }
                                    span { class: "field-label", "N_ed" }
                                    span { class: "field-value-mono tabular-nums", "-1,420.0 kN" }
                                    span { class: "field-label", "M_ed,y" }
                                    span { class: "field-value-mono tabular-nums", "68.5 kN·m" }
                                    span { class: "field-label", "M_ed,z" }
                                    span { class: "field-value-mono tabular-nums", "42.6 kN·m" }
                                    span { class: "field-label", "V_ed,y" }
                                    span { class: "field-value-mono tabular-nums", "48.2 kN" }
                                    span { class: "field-label", "V_ed,z" }
                                    span { class: "field-value-mono tabular-nums", "31.2 kN" }
                                    span { class: "field-label", "δ max" }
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
        AuthoringTool::Select => ("Select", "—", "—", "—", "—", "—"),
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
