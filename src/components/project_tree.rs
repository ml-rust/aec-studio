//! Hierarchical Model Browser tree grouping PIG elements by `Level -> Category -> Element`,
//! with `Datums` collapsed by default and zero `OK` badge spam.

use std::collections::{BTreeMap, BTreeSet};

use aecr_pig::{NodeId, NodeKind, NodePayload, PigNode};
use aecr_view::OverlayState;
use dioxus_native::prelude::*;

use crate::state::AppState;
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Hierarchical `Level -> Category -> Element` browser inside the Left Browser `Model` tab.
#[component]
pub fn ProjectTree() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut datums_expanded = use_signal(|| false);

    let (levels_grouped, datums, selected, overlay_map) = {
        let app = state.read();
        let mut by_level: BTreeMap<&'static str, BTreeMap<&'static str, Vec<PigNode>>> =
            BTreeMap::new();
        let mut datum_nodes = Vec::new();

        for node in app.bus.graph().nodes().values() {
            if matches!(node.kind, NodeKind::Datum | NodeKind::Parameter) {
                datum_nodes.push(node.clone());
                continue;
            }
            let level_label = infer_level_label(node);
            let category_label = infer_category_label(node);
            by_level
                .entry(level_label)
                .or_default()
                .entry(category_label)
                .or_default()
                .push(node.clone());
        }

        (
            by_level,
            datum_nodes,
            app.selected.clone(),
            app.overlay_states.clone(),
        )
    };

    let show_datums = *datums_expanded.read();
    let datum_count = datums.len();

    // Canonical monotonic bottom-up architectural order.
    let level_order = ["Level 01", "Level 02", "Level 03", "Roof", "Core & Site"];

    rsx! {
        div { class: "model-tree-list",
            for level_name in level_order {
                if let Some(categories) = levels_grouped.get(level_name) {
                    {
                        let count: usize = categories.values().map(Vec::len).sum();
                        let has_sel = categories
                            .values()
                            .flatten()
                            .any(|n| selected.contains(&n.id));
                        rsx! {
                            div { key: "lvl-{level_name}", class: "tree-level-block",
                                div {
                                    class: if has_sel {
                                        "tree-level-header tree-level-active"
                                    } else {
                                        "tree-level-header"
                                    },
                                    span { class: "tree-chevron", "▾" }
                                    span { class: "tree-level-title", "{level_name}" }
                                    span { class: "tree-count tabular-nums", "{count}" }
                                }
                                for (cat_name, nodes) in categories {
                                    {render_category_group(
                                        level_name,
                                        cat_name,
                                        nodes,
                                        &selected,
                                        &overlay_map,
                                        state,
                                        bridge,
                                    )}
                                }
                            }
                        }
                    }
                }
            }

            div { class: "tree-level-block",
                button {
                    class: "tree-level-header tree-level-toggle",
                    r#type: "button",
                    onclick: move |_| {
                        let next = !*datums_expanded.read();
                        datums_expanded.set(next);
                    },
                    span { class: "tree-chevron", if show_datums { "▾" } else { "▸" } }
                    span { class: "tree-level-title", "Datums & Grids" }
                    span { class: "tree-count tabular-nums", "{datum_count}" }
                }
                if show_datums {
                    for node in datums {
                        {
                            let id = node.id;
                            let is_selected = selected.contains(&id);
                            let row_class = if is_selected {
                                "tree-row tree-row-indent tree-row-selected"
                            } else {
                                "tree-row tree-row-indent"
                            };
                            rsx! {
                                div {
                                    key: "datum-{id.get()}",
                                    class: "{row_class}",
                                    onclick: move |_| {
                                        let mut app = state.write();
                                        app.select_node(Some(id));
                                        sync_bridge(&bridge.read(), &app);
                                    },
                                    span { class: "tree-row-name", "{node.name}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn render_category_group(
    level_name: &'static str,
    cat_name: &'static str,
    nodes: &[PigNode],
    selected: &BTreeSet<NodeId>,
    overlay_map: &BTreeMap<NodeId, OverlayState>,
    mut state: Signal<AppState>,
    bridge: CopyValue<SharedViewportBridge>,
) -> Element {
    // Keep the tree compact and scannable: show selected item + up to 4 items per category,
    // with a clean "+N more" summary when a storey has 12 columns.
    let max_visible = if cat_name == "Columns" && nodes.len() > 4 {
        2
    } else {
        4
    };
    let mut visible: Vec<PigNode> = Vec::new();
    for node in nodes {
        if selected.contains(&node.id) {
            visible.push(node.clone());
        }
    }
    for node in nodes {
        if visible.len() >= max_visible {
            break;
        }
        if !visible.iter().any(|v| v.id == node.id) {
            visible.push(node.clone());
        }
    }
    visible.sort_by(|a, b| a.name.cmp(&b.name));
    let hidden_count = nodes.len().saturating_sub(visible.len());

    rsx! {
        div { key: "cat-{level_name}-{cat_name}", class: "tree-cat-block",
            div { class: "tree-cat-header",
                span { "{cat_name}" }
                span { class: "tree-count tabular-nums", "{nodes.len()}" }
            }
            for node in visible {
                {
                    let id = node.id;
                    let is_selected = selected.contains(&id);
                    let overlay = overlay_map
                        .get(&id)
                        .copied()
                        .unwrap_or(OverlayState::Unchanged);
                    let row_class = if is_selected {
                        "tree-row tree-row-indent tree-row-selected"
                    } else {
                        "tree-row tree-row-indent"
                    };
                    let badge = non_ok_badge(overlay);
                    rsx! {
                        div {
                            key: "node-{id.get()}",
                            class: "{row_class}",
                            onclick: move |_| {
                                let mut app = state.write();
                                app.select_node(Some(id));
                                sync_bridge(&bridge.read(), &app);
                            },
                            span { class: "tree-row-name", "{node.name}" }
                            if let Some((badge_class, badge_text)) = badge {
                                span { class: "pill-badge {badge_class}", "{badge_text}" }
                            }
                        }
                    }
                }
            }
            if hidden_count > 0 {
                div { class: "tree-more-hint tabular-nums", "+{hidden_count} more {cat_name}" }
            }
        }
    }
}

fn infer_level_label(node: &PigNode) -> &'static str {
    let lower = node.name.to_ascii_lowercase();
    if lower.contains("apron") || lower.contains("plaza") || lower.contains("tree") {
        return "Core & Site";
    }
    if lower.contains("core") {
        return "Level 01";
    }
    if lower.contains("roof") || lower.contains("b-4") {
        return "Roof";
    }
    if lower.contains("level 03") || lower.contains("c-3") || lower.contains("b-3") {
        return "Level 03";
    }
    if lower.contains("level 02") || lower.contains("c-2") || lower.contains("b-2") {
        return "Level 02";
    }
    if lower.contains("level 01") || lower.contains("c-1") || lower.contains("b-1") {
        return "Level 01";
    }
    let z = match &node.payload {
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
    match z {
        Some(elev) if elev >= 10.0 => "Roof",
        Some(elev) if elev >= 6.5 => "Level 03",
        Some(elev) if elev >= 3.0 => "Level 02",
        _ => "Level 01",
    }
}

fn infer_category_label(node: &PigNode) -> &'static str {
    if let NodePayload::CustomJson(val) = &node.payload
        && let Some(cat) = val.get("category").and_then(serde_json::Value::as_str)
    {
        return match cat {
            "wall" => "Walls",
            "column" => "Columns",
            "beam" => "Beams",
            "slab" => "Slabs",
            "roof" => "Roofs",
            "stair" | "ramp" => "Stairs",
            "furniture" => "Furniture",
            "site_landscape" => "Site",
            "foundation" => "Footings",
            _ => "Elements",
        };
    }
    let lower = node.name.to_ascii_lowercase();
    if lower.contains("col") {
        "Columns"
    } else if lower.contains("beam") {
        "Beams"
    } else if lower.contains("slab") {
        "Slabs"
    } else if lower.contains("wall") {
        "Walls"
    } else if lower.contains("apron") || lower.contains("plaza") {
        "Site"
    } else if lower.contains("roof") {
        "Roofs"
    } else {
        "Elements"
    }
}

fn non_ok_badge(state: OverlayState) -> Option<(&'static str, &'static str)> {
    match state {
        OverlayState::Unchanged | OverlayState::Selected => None,
        OverlayState::Added => Some(("badge-success", "ADD")),
        OverlayState::Modified => Some(("badge-warning", "MOD")),
        OverlayState::Deleted => Some(("badge-danger", "DEL")),
        OverlayState::FailingCheck => Some(("badge-danger", "FAIL")),
    }
}
