//! Hierarchical Model Browser tree grouping PIG elements by `Level -> Category -> Element`,
//! with discipline-aware MEP Systems and Civil Site trees when MEP/Civil modes are active.

use std::collections::{BTreeMap, BTreeSet};

use aecr_pig::{NodeId, NodeKind, NodePayload, PigNode};
use aecr_view::OverlayState;
use dioxus_native::prelude::*;

use crate::assistant_state::{AssistantUiState, SidebarDragItem};
use crate::civil_detail::{PAD_ELEVATION_M, ROAD_WIDTH_M, meridian_civil_site};
use crate::electrical_detail::meridian_electrical_system;
use crate::mep_detail::meridian_mep_system;
use crate::state::AppState;
use crate::thermal_detail::{ThermalOrientation, meridian_thermal_envelope};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Discipline mode governing which hierarchy renders in the Left Browser `Model` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisciplineTreeMode {
    /// Structural PIG `Level -> Category -> Element` tree (default & Rebar mode).
    Structure,
    /// MEP HVAC Supply, Chilled Water, and Fire Protection systems browser.
    Mep,
    /// Civil TIN terrain, road corridor, and stormwater drainage browser.
    Civil,
    /// Electrical power supply, sub-boards, cable trays, and LED lighting browser.
    Electrical,
    /// Thermal envelope OTTV/RTTV facade and roof orientation browser.
    Thermal,
}

/// Resolves the active [`DisciplineTreeMode`] from the viewport overlay flags.
#[must_use]
pub const fn resolve_discipline_tree_mode(
    show_mep_systems: bool,
    show_civil_site: bool,
    show_electrical: bool,
    show_thermal_envelope: bool,
) -> DisciplineTreeMode {
    if show_mep_systems {
        DisciplineTreeMode::Mep
    } else if show_civil_site {
        DisciplineTreeMode::Civil
    } else if show_electrical {
        DisciplineTreeMode::Electrical
    } else if show_thermal_envelope {
        DisciplineTreeMode::Thermal
    } else {
        DisciplineTreeMode::Structure
    }
}

/// Single interactive leaf row inside a discipline-specific Left Browser tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisciplineBrowserItem {
    /// Stable row identifier.
    pub id: &'static str,
    /// Display label rendered in the Left Browser tree.
    pub label: String,
    /// CSS swatch dot classes paired with the 3D viewport legend.
    pub dot_class: &'static str,
}

/// System/category group inside a discipline-specific Left Browser tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisciplineBrowserGroup {
    /// Group header title.
    pub title: &'static str,
    /// Ordered child items under this group.
    pub items: Vec<DisciplineBrowserItem>,
}

/// Default active item identifier in the MEP Systems Browser (`AHU-01 (Rooftop)`).
pub const DEFAULT_MEP_ITEM_ID: &str = "ahu-01";

/// Default active item identifier in the Civil Site Browser (`Meridian TIN`).
pub const DEFAULT_CIVIL_ITEM_ID: &str = "tin";

/// Default active item identifier in the Electrical Browser (`MSB-01 1600 A`).
pub const DEFAULT_ELECTRICAL_ITEM_ID: &str = "msb-01";

/// Default active item identifier in the Thermal Envelope Browser (`West Facade (Peak)`).
pub const DEFAULT_THERMAL_ITEM_ID: &str = "west";

/// Builds the live MEP Systems Browser groups backed by [`meridian_mep_system`].
#[must_use]
pub fn mep_browser_groups() -> Vec<DisciplineBrowserGroup> {
    let (shaft, trunk, diffuser_count) = match meridian_mep_system() {
        Ok(mep) => (
            mep.main_shaft_size_mm,
            mep.main_trunk_size_mm,
            mep.diffuser_count,
        ),
        Err(_) => ([600, 400], [500, 300], 8),
    };

    vec![
        DisciplineBrowserGroup {
            title: "HVAC Supply",
            items: vec![
                DisciplineBrowserItem {
                    id: "ahu-01",
                    label: "AHU-01 (Rooftop)".to_owned(),
                    dot_class: "rebar-dot mep-dot-duct",
                },
                DisciplineBrowserItem {
                    id: "shaft-sa01",
                    label: format!("Supply Shaft SA-01 ({}×{})", shaft[0], shaft[1]),
                    dot_class: "rebar-dot mep-dot-duct",
                },
                DisciplineBrowserItem {
                    id: "trunk-l03",
                    label: format!("L03 Plenum Trunk ({}×{})", trunk[0], trunk[1]),
                    dot_class: "rebar-dot mep-dot-duct",
                },
                DisciplineBrowserItem {
                    id: "trunk-l02",
                    label: format!("L02 Plenum Trunk ({}×{})", trunk[0], trunk[1]),
                    dot_class: "rebar-dot mep-dot-duct",
                },
                DisciplineBrowserItem {
                    id: "diffusers",
                    label: format!("{diffuser_count} × Supply Diffusers (600×600)"),
                    dot_class: "rebar-dot mep-dot-diffuser",
                },
            ],
        },
        DisciplineBrowserGroup {
            title: "Chilled Water",
            items: vec![
                DisciplineBrowserItem {
                    id: "chw-s",
                    label: "CHW-S Supply Loop (DN80)".to_owned(),
                    dot_class: "rebar-dot mep-dot-chw-s",
                },
                DisciplineBrowserItem {
                    id: "chw-r",
                    label: "CHW-R Return Loop (DN80)".to_owned(),
                    dot_class: "rebar-dot mep-dot-chw-r",
                },
            ],
        },
        DisciplineBrowserGroup {
            title: "Fire Protection",
            items: vec![DisciplineBrowserItem {
                id: "fire-r",
                label: "FIRE-R Wet Riser (DN100)".to_owned(),
                dot_class: "rebar-dot mep-dot-fire",
            }],
        },
    ]
}

/// Builds the live Civil Site Browser groups backed by [`meridian_civil_site`].
#[must_use]
pub fn civil_browser_groups() -> Vec<DisciplineBrowserGroup> {
    let (tin_faces, osd_vol_m3) = match meridian_civil_site() {
        Ok(site) => (site.proposed_tin.triangles.len(), site.osd_capacity_m3),
        Err(_) => (474, 80.7),
    };

    vec![
        DisciplineBrowserGroup {
            title: "Terrain & Grading",
            items: vec![
                DisciplineBrowserItem {
                    id: "tin",
                    label: format!("Meridian TIN ({tin_faces} faces)"),
                    dot_class: "rebar-dot civil-dot-tin",
                },
                DisciplineBrowserItem {
                    id: "contours",
                    label: "Iso-Contours (0.5 m / 1.0 m)".to_owned(),
                    dot_class: "rebar-dot civil-dot-contour",
                },
                DisciplineBrowserItem {
                    id: "pad",
                    label: format!("Building Pad ({PAD_ELEVATION_M:+.2} m)"),
                    dot_class: "rebar-dot civil-dot-pad",
                },
            ],
        },
        DisciplineBrowserGroup {
            title: "Corridors",
            items: vec![DisciplineBrowserItem {
                id: "road",
                label: format!("South Access Road ({ROAD_WIDTH_M:.1} m)"),
                dot_class: "rebar-dot civil-dot-road",
            }],
        },
        DisciplineBrowserGroup {
            title: "Stormwater Drainage",
            items: vec![
                DisciplineBrowserItem {
                    id: "osd-pond",
                    label: format!("East OSD Pond ({osd_vol_m3:.1} m³)"),
                    dot_class: "rebar-dot civil-dot-water",
                },
                DisciplineBrowserItem {
                    id: "osd-headwall",
                    label: "Outlet Headwall & Ø100 Orifice".to_owned(),
                    dot_class: "rebar-dot civil-dot-headwall",
                },
            ],
        },
    ]
}

/// Builds the live Electrical Distribution Browser groups backed by [`meridian_electrical_system`].
#[must_use]
pub fn electrical_browser_groups() -> Vec<DisciplineBrowserGroup> {
    let led_count = match meridian_electrical_system() {
        Ok(elec) => elec.led_panel_count,
        Err(_) => 8,
    };

    vec![
        DisciplineBrowserGroup {
            title: "Power Supply",
            items: vec![
                DisciplineBrowserItem {
                    id: "tx-01",
                    label: "TX-01 1000 kVA".to_owned(),
                    dot_class: "rebar-dot elec-dot-xfmr",
                },
                DisciplineBrowserItem {
                    id: DEFAULT_ELECTRICAL_ITEM_ID,
                    label: "MSB-01 1600 A".to_owned(),
                    dot_class: "rebar-dot elec-dot-msb",
                },
                DisciplineBrowserItem {
                    id: "bb-01",
                    label: "Busbar BB-01 800 A".to_owned(),
                    dot_class: "rebar-dot elec-dot-busbar",
                },
            ],
        },
        DisciplineBrowserGroup {
            title: "Sub-Boards",
            items: vec![
                DisciplineBrowserItem {
                    id: "db-l01",
                    label: "DB-L01".to_owned(),
                    dot_class: "rebar-dot elec-dot-db",
                },
                DisciplineBrowserItem {
                    id: "db-l02",
                    label: "DB-L02".to_owned(),
                    dot_class: "rebar-dot elec-dot-db",
                },
                DisciplineBrowserItem {
                    id: "db-l03",
                    label: "DB-L03".to_owned(),
                    dot_class: "rebar-dot elec-dot-db",
                },
            ],
        },
        DisciplineBrowserGroup {
            title: "Containment & Lighting",
            items: vec![
                DisciplineBrowserItem {
                    id: "cable-trays",
                    label: "L02/L03 Cable Trays".to_owned(),
                    dot_class: "rebar-dot elec-dot-tray",
                },
                DisciplineBrowserItem {
                    id: "led-panels",
                    label: format!("{led_count} × LED Panels (600×600)"),
                    dot_class: "rebar-dot elec-dot-led",
                },
            ],
        },
    ]
}

/// Builds the live Thermal Envelope Browser groups backed by [`meridian_thermal_envelope`].
#[must_use]
pub fn thermal_browser_groups() -> Vec<DisciplineBrowserGroup> {
    let items = match meridian_thermal_envelope() {
        Ok(therm) => therm
            .surfaces
            .iter()
            .map(|surf| {
                let dot_class = match surf.orientation {
                    ThermalOrientation::North => "rebar-dot thermal-dot-north",
                    ThermalOrientation::South => "rebar-dot thermal-dot-south",
                    ThermalOrientation::East => "rebar-dot thermal-dot-east",
                    ThermalOrientation::West => "rebar-dot thermal-dot-west",
                    ThermalOrientation::Roof => "rebar-dot thermal-dot-roof",
                };
                DisciplineBrowserItem {
                    id: surf.id,
                    label: surf.label.to_owned(),
                    dot_class,
                }
            })
            .collect(),
        Err(_) => vec![
            DisciplineBrowserItem {
                id: "north",
                label: "North Facade".to_owned(),
                dot_class: "rebar-dot thermal-dot-north",
            },
            DisciplineBrowserItem {
                id: "south",
                label: "South Facade".to_owned(),
                dot_class: "rebar-dot thermal-dot-south",
            },
            DisciplineBrowserItem {
                id: "east",
                label: "East Facade".to_owned(),
                dot_class: "rebar-dot thermal-dot-east",
            },
            DisciplineBrowserItem {
                id: DEFAULT_THERMAL_ITEM_ID,
                label: "West Facade (Peak)".to_owned(),
                dot_class: "rebar-dot thermal-dot-west",
            },
            DisciplineBrowserItem {
                id: "roof",
                label: "Roof Assembly".to_owned(),
                dot_class: "rebar-dot thermal-dot-roof",
            },
        ],
    };

    vec![DisciplineBrowserGroup {
        title: "Thermal Envelope",
        items,
    }]
}

/// Hierarchical browser inside the Left Browser `Model` tab (`Structure`, `MEP`, `Civil`, or `Electrical`).
#[component]
pub fn ProjectTree() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut assistant = try_consume_context::<Signal<AssistantUiState>>();
    let mut datums_expanded = use_signal(|| false);
    let selected_mep_id = use_signal(|| DEFAULT_MEP_ITEM_ID);
    let selected_civil_id = use_signal(|| DEFAULT_CIVIL_ITEM_ID);
    let selected_elec_id = use_signal(|| DEFAULT_ELECTRICAL_ITEM_ID);
    let selected_thermal_id = use_signal(|| DEFAULT_THERMAL_ITEM_ID);

    let (tree_mode, levels_grouped, level_ids, datums, selected, overlay_map) = {
        let app = state.read();
        let mode = resolve_discipline_tree_mode(
            app.show_mep_systems,
            app.show_civil_site,
            app.show_electrical,
            app.show_thermal_envelope,
        );
        if mode != DisciplineTreeMode::Structure {
            (
                mode,
                BTreeMap::new(),
                BTreeMap::new(),
                Vec::new(),
                BTreeSet::new(),
                BTreeMap::new(),
            )
        } else {
            let mut by_level: BTreeMap<&'static str, BTreeMap<&'static str, Vec<PigNode>>> =
                BTreeMap::new();
            let mut lvl_id_map: BTreeMap<String, NodeId> = BTreeMap::new();
            let mut datum_nodes = Vec::new();

            for node in app.bus.graph().nodes().values() {
                if let NodePayload::Level { name, .. } = &node.payload {
                    lvl_id_map.insert(name.clone(), node.id);
                }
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
                mode,
                by_level,
                lvl_id_map,
                datum_nodes,
                app.selected.clone(),
                app.overlay_states.clone(),
            )
        }
    };

    match tree_mode {
        DisciplineTreeMode::Mep => {
            return render_discipline_browser("mep", mep_browser_groups(), selected_mep_id, state);
        }
        DisciplineTreeMode::Civil => {
            return render_discipline_browser(
                "civil",
                civil_browser_groups(),
                selected_civil_id,
                state,
            );
        }
        DisciplineTreeMode::Electrical => {
            return render_discipline_browser(
                "elec",
                electrical_browser_groups(),
                selected_elec_id,
                state,
            );
        }
        DisciplineTreeMode::Thermal => {
            return render_discipline_browser(
                "therm",
                thermal_browser_groups(),
                selected_thermal_id,
                state,
            );
        }
        DisciplineTreeMode::Structure => {}
    }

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
                        let lvl_node_id = level_ids.get(level_name).map_or(0, |id| id.get());
                        rsx! {
                            div { key: "lvl-{level_name}", class: "tree-level-block",
                                div {
                                    class: if has_sel {
                                        "tree-level-header tree-level-active"
                                    } else {
                                        "tree-level-header"
                                    },
                                    onmousedown: move |_| {
                                        if let Some(ref mut ui) = assistant {
                                            ui.write().sidebar_drag_item = Some(SidebarDragItem::Level {
                                                name: level_name.to_owned(),
                                                node_id: lvl_node_id,
                                            });
                                        }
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
                                        assistant,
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

#[allow(clippy::too_many_arguments)]
fn render_category_group(
    level_name: &'static str,
    cat_name: &'static str,
    nodes: &[PigNode],
    selected: &BTreeSet<NodeId>,
    overlay_map: &BTreeMap<NodeId, OverlayState>,
    mut state: Signal<AppState>,
    bridge: CopyValue<SharedViewportBridge>,
    mut assistant: Option<Signal<AssistantUiState>>,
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
                    let drag_name = node.name.clone();
                    rsx! {
                        div {
                            key: "node-{id.get()}",
                            class: "{row_class}",
                            onmousedown: move |_| {
                                if let Some(ref mut ui) = assistant {
                                    ui.write().sidebar_drag_item = Some(SidebarDragItem::Element {
                                        name: drag_name.clone(),
                                        node_id: id.get(),
                                    });
                                }
                            },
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

fn render_discipline_browser(
    prefix: &'static str,
    groups: Vec<DisciplineBrowserGroup>,
    mut active_id_sig: Signal<&'static str>,
    mut state: Signal<AppState>,
) -> Element {
    let active_id = *active_id_sig.read();

    rsx! {
        div { class: "model-tree-list",
            for group in groups {
                {
                    let count = group.items.len();
                    let has_active = group.items.iter().any(|item| item.id == active_id);
                    rsx! {
                        div { key: "{prefix}-{group.title}", class: "tree-level-block",
                            div {
                                class: if has_active {
                                    "tree-level-header tree-level-active"
                                } else {
                                    "tree-level-header"
                                },
                                span { class: "tree-chevron", "▾" }
                                span { class: "tree-level-title", "{group.title}" }
                                span { class: "tree-count tabular-nums", "{count}" }
                            }
                            for item in group.items {
                                {
                                    let is_selected = item.id == active_id;
                                    let row_class = if is_selected {
                                        "tree-row tree-row-indent tree-row-selected"
                                    } else {
                                        "tree-row tree-row-indent"
                                    };
                                    let item_id = item.id;
                                    let item_label = item.label.clone();
                                    rsx! {
                                        div {
                                            key: "{prefix}-{item.id}",
                                            class: "{row_class}",
                                            onclick: move |_| {
                                                active_id_sig.set(item_id);
                                                state.write().status_message =
                                                    format!("Focused {item_label}");
                                            },
                                            span { class: "tree-row-main",
                                                span { class: "{item.dot_class}" }
                                                span { class: "tree-row-name", "{item.label}" }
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

fn non_ok_badge(state: OverlayState) -> Option<(&'static str, &'static str)> {
    match state {
        OverlayState::Unchanged
        | OverlayState::Selected
        | OverlayState::BorrowedBySelf
        | OverlayState::BorrowedByPeer => None,
        OverlayState::Added => Some(("badge-success", "ADD")),
        OverlayState::Modified => Some(("badge-warning", "MOD")),
        OverlayState::Deleted => Some(("badge-danger", "DEL")),
        OverlayState::FailingCheck => Some(("badge-danger", "FAIL")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_CIVIL_ITEM_ID, DEFAULT_ELECTRICAL_ITEM_ID, DEFAULT_MEP_ITEM_ID,
        DEFAULT_THERMAL_ITEM_ID, DisciplineTreeMode, civil_browser_groups,
        electrical_browser_groups, mep_browser_groups, resolve_discipline_tree_mode,
        thermal_browser_groups,
    };

    #[test]
    fn discipline_tree_mode_tracks_mep_civil_electrical_thermal_and_structure() {
        assert_eq!(
            resolve_discipline_tree_mode(false, false, false, false),
            DisciplineTreeMode::Structure
        );
        assert_eq!(
            resolve_discipline_tree_mode(true, false, false, false),
            DisciplineTreeMode::Mep
        );
        assert_eq!(
            resolve_discipline_tree_mode(false, true, false, false),
            DisciplineTreeMode::Civil
        );
        assert_eq!(
            resolve_discipline_tree_mode(false, false, true, false),
            DisciplineTreeMode::Electrical
        );
        assert_eq!(
            resolve_discipline_tree_mode(false, false, false, true),
            DisciplineTreeMode::Thermal
        );
    }

    #[test]
    fn thermal_browser_groups_include_five_orientations_with_west_peak_default() {
        let groups = thermal_browser_groups();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "Thermal Envelope");
        assert_eq!(groups[0].items.len(), 5);
        assert_eq!(groups[0].items[0].label, "North Facade");
        assert_eq!(groups[0].items[1].label, "South Facade");
        assert_eq!(groups[0].items[2].label, "East Facade");
        assert_eq!(groups[0].items[3].id, DEFAULT_THERMAL_ITEM_ID);
        assert_eq!(groups[0].items[3].label, "West Facade (Peak)");
        assert_eq!(groups[0].items[4].label, "Roof Assembly");
    }

    #[test]
    fn electrical_browser_groups_include_supply_subboards_and_lighting() {
        let groups = electrical_browser_groups();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].title, "Power Supply");
        assert_eq!(groups[0].items.len(), 3);
        assert_eq!(groups[0].items[0].label, "TX-01 1000 kVA");
        assert_eq!(groups[0].items[1].id, DEFAULT_ELECTRICAL_ITEM_ID);
        assert_eq!(groups[0].items[1].label, "MSB-01 1600 A");
        assert_eq!(groups[0].items[2].label, "Busbar BB-01 800 A");

        assert_eq!(groups[1].title, "Sub-Boards");
        assert_eq!(groups[1].items.len(), 3);
        assert_eq!(groups[1].items[0].label, "DB-L01");
        assert_eq!(groups[1].items[1].label, "DB-L02");
        assert_eq!(groups[1].items[2].label, "DB-L03");

        assert_eq!(groups[2].title, "Containment & Lighting");
        assert_eq!(groups[2].items.len(), 2);
        assert_eq!(groups[2].items[0].label, "L02/L03 Cable Trays");
        assert_eq!(groups[2].items[1].label, "8 × LED Panels (600×600)");
    }

    #[test]
    fn mep_browser_groups_include_all_systems_and_ahu_default() {
        let groups = mep_browser_groups();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].title, "HVAC Supply");
        assert_eq!(groups[0].items.len(), 5);
        assert_eq!(groups[0].items[0].id, DEFAULT_MEP_ITEM_ID);
        assert_eq!(groups[0].items[0].label, "AHU-01 (Rooftop)");
        assert_eq!(groups[0].items[1].label, "Supply Shaft SA-01 (600×400)");
        assert_eq!(groups[0].items[2].label, "L03 Plenum Trunk (500×300)");
        assert_eq!(groups[0].items[3].label, "L02 Plenum Trunk (500×300)");
        assert_eq!(groups[0].items[4].label, "8 × Supply Diffusers (600×600)");

        assert_eq!(groups[1].title, "Chilled Water");
        assert_eq!(groups[1].items.len(), 2);
        assert_eq!(groups[1].items[0].label, "CHW-S Supply Loop (DN80)");
        assert_eq!(groups[1].items[1].label, "CHW-R Return Loop (DN80)");

        assert_eq!(groups[2].title, "Fire Protection");
        assert_eq!(groups[2].items.len(), 1);
        assert_eq!(groups[2].items[0].label, "FIRE-R Wet Riser (DN100)");
    }

    #[test]
    fn civil_browser_groups_include_tin_corridors_and_drainage() {
        let groups = civil_browser_groups();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].title, "Terrain & Grading");
        assert_eq!(groups[0].items.len(), 3);
        assert_eq!(groups[0].items[0].id, DEFAULT_CIVIL_ITEM_ID);
        assert!(groups[0].items[0].label.starts_with("Meridian TIN ("));
        assert!(groups[0].items[0].label.ends_with(" faces)"));
        assert_eq!(groups[0].items[1].label, "Iso-Contours (0.5 m / 1.0 m)");
        assert_eq!(groups[0].items[2].label, "Building Pad (+0.00 m)");

        assert_eq!(groups[1].title, "Corridors");
        assert_eq!(groups[1].items.len(), 1);
        assert_eq!(groups[1].items[0].label, "South Access Road (6.5 m)");

        assert_eq!(groups[2].title, "Stormwater Drainage");
        assert_eq!(groups[2].items.len(), 2);
        assert_eq!(groups[2].items[0].label, "East OSD Pond (80.7 m³)");
        assert_eq!(groups[2].items[1].label, "Outlet Headwall & Ø100 Orifice");
    }
}
