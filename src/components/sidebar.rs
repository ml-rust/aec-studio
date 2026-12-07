//! Canonical `248px` Left Studio Browser with 4 tabs: `Model`, `Views`, `Library`, and `Coord`.
//!
//! Active view highlights stay strictly synced with the center viewport tab bar.

use aecr_ai::DiffReviewStatus;
use aecr_pig::FamilyCategory;
use aecr_sync::CdeState;
use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::components::icons::{
    IconCompass, IconCube, IconGitBranch, IconLayers, IconShield, IconSparkles, IconTable,
    IconTerminal,
};
use crate::components::project_tree::ProjectTree;
use crate::state::{AppState, BrowserTab, StudioView};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Left `248px` Studio Browser hosting `Model | Views | Library | Coord` tabs.
#[component]
pub fn Sidebar() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (
        browser_tab,
        active_view,
        multiview_split,
        section_enabled,
        audit_badge,
        pending_diffs,
        active_clashes,
        link_count,
        cde_state,
    ) = {
        let app = state.read();
        let (_, fail, pending) = app.verification_summary();
        let diff_count = app
            .diff_session
            .groups()
            .iter()
            .filter(|g| g.status == DiffReviewStatus::Pending)
            .count();
        (
            app.browser_tab,
            app.studio_view,
            app.multiview_split,
            app.section_enabled,
            fail + pending,
            diff_count,
            app.active_clash_count(),
            app.linked_models.len(),
            app.cde.state(),
        )
    };

    let coord_badge = active_clashes + pending_diffs;

    let cde_dot_class = match cde_state {
        CdeState::WorkInProgress => "status-dot dot-warning",
        CdeState::Shared => "status-dot dot-accent",
        CdeState::Published => "status-dot dot-success",
        CdeState::Archived => "status-dot dot-muted",
    };

    let mut select_view = move |view: StudioView| {
        let mut app = state.write();
        app.set_multiview_split(false);
        app.set_studio_view(view);
        sync_bridge(&bridge.read(), &app);
    };

    let tab_btn = |tab: BrowserTab| -> &'static str {
        if browser_tab == tab {
            "browser-tab browser-tab-active"
        } else {
            "browser-tab"
        }
    };

    rsx! {
        aside { class: "studio-browser",
            div { class: "browser-tabs",
                button {
                    class: tab_btn(BrowserTab::Model),
                    onclick: move |_| state.write().set_browser_tab(BrowserTab::Model),
                    "Model"
                }
                button {
                    class: tab_btn(BrowserTab::Views),
                    onclick: move |_| state.write().set_browser_tab(BrowserTab::Views),
                    "Views"
                }
                button {
                    class: tab_btn(BrowserTab::Library),
                    onclick: move |_| state.write().set_browser_tab(BrowserTab::Library),
                    "Library"
                }
                button {
                    class: tab_btn(BrowserTab::Coord),
                    onclick: move |_| state.write().set_browser_tab(BrowserTab::Coord),
                    span { "Coord" }
                    if coord_badge > 0 {
                        span { class: "browser-tab-count tabular-nums", "{coord_badge}" }
                    }
                }
            }

            div { class: "browser-scroll",
                match browser_tab {
                    BrowserTab::Model => rsx! { ProjectTree {} },
                    BrowserTab::Library => rsx! { FamilyLibraryPane {} },
                    BrowserTab::Views => rsx! {
                        div { class: "rail-section",
                            div { class: "rail-section-label", "VIEWS" }
                            button {
                                class: nav_item_class(
                                    active_view == StudioView::Model3D
                                        && !multiview_split
                                        && !section_enabled,
                                ),
                                onclick: move |_| {
                                    let mut app = state.write();
                                    app.set_multiview_split(false);
                                    if app.section_enabled {
                                        app.toggle_section_box();
                                    }
                                    app.set_studio_view(StudioView::Model3D);
                                    sync_bridge(&bridge.read(), &app);
                                },
                                span { class: "nav-item-main",
                                    IconCube {}
                                    span { "3D Structure" }
                                }
                            }
                            button {
                                class: nav_item_class(
                                    active_view == StudioView::Model3D && multiview_split,
                                ),
                                onclick: move |_| {
                                    let mut app = state.write();
                                    app.set_studio_view(StudioView::Model3D);
                                    app.set_multiview_split(true);
                                    sync_bridge(&bridge.read(), &app);
                                },
                                span { class: "nav-item-main",
                                    IconLayers {}
                                    span { "Level 02 Plan" }
                                }
                            }
                            button {
                                class: nav_item_class(
                                    active_view == StudioView::Model3D
                                        && !multiview_split
                                        && section_enabled,
                                ),
                                onclick: move |_| {
                                    let mut app = state.write();
                                    app.set_multiview_split(false);
                                    if !app.section_enabled {
                                        app.toggle_section_box();
                                    }
                                    app.set_studio_view(StudioView::Model3D);
                                    sync_bridge(&bridge.read(), &app);
                                },
                                span { class: "nav-item-main",
                                    IconCompass {}
                                    span { "Section A-A" }
                                }
                            }
                        }

                        div { class: "rail-section",
                            div { class: "rail-section-label", "SHEETS" }
                            button {
                                class: nav_item_class(active_view == StudioView::PlanSheet2D),
                                onclick: move |_| select_view(StudioView::PlanSheet2D),
                                span { class: "nav-item-main",
                                    IconLayers {}
                                    span { "S-101 Framing Plan" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::CivilSheet),
                                onclick: move |_| select_view(StudioView::CivilSheet),
                                span { class: "nav-item-main",
                                    IconLayers {}
                                    span { "Civil P&P Sheet" }
                                }
                            }
                        }

                        div { class: "rail-section",
                            div { class: "rail-section-label", "SCHEDULES" }
                            button {
                                class: nav_item_class(active_view == StudioView::Schedule),
                                onclick: move |_| select_view(StudioView::Schedule),
                                span { class: "nav-item-main",
                                    IconTable {}
                                    span { "Element Schedule" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::CostBoq5D),
                                onclick: move |_| select_view(StudioView::CostBoq5D),
                                span { class: "nav-item-main",
                                    IconTable {}
                                    span { "5D Cost BOQ" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::TimeLiner),
                                onclick: move |_| select_view(StudioView::TimeLiner),
                                span { class: "nav-item-main",
                                    IconCompass {}
                                    span { "4D TimeLiner" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::VisualScript),
                                onclick: move |_| select_view(StudioView::VisualScript),
                                span { class: "nav-item-main",
                                    IconGitBranch {}
                                    span { "Visual Script" }
                                }
                            }
                            button {
                                class: nav_item_class(false),
                                onclick: move |_| select_view(StudioView::CostBoq5D),
                                span { class: "nav-item-main",
                                    IconTable {}
                                    span { "BS 8666 BBS" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::CodeAudit),
                                onclick: move |_| select_view(StudioView::CodeAudit),
                                span { class: "nav-item-main",
                                    IconShield {}
                                    span { "Code Audit" }
                                }
                                if audit_badge > 0 {
                                    span { class: "rail-badge badge-warning", "{audit_badge}" }
                                }
                            }
                        }
                    },
                    BrowserTab::Coord => rsx! {
                        div { class: "rail-section",
                            div { class: "rail-section-label", "COORDINATION" }
                            button {
                                class: nav_item_class(false),
                                onclick: move |_| select_view(StudioView::ClashCoord),
                                span { class: "nav-item-main",
                                    IconLayers {}
                                    span { "Links" }
                                }
                                if link_count > 0 {
                                    span { class: "rail-badge badge-muted tabular-nums", "{link_count}" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::ClashCoord),
                                onclick: move |_| select_view(StudioView::ClashCoord),
                                span { class: "nav-item-main",
                                    IconCompass {}
                                    span { "Clashes" }
                                }
                                if active_clashes > 0 {
                                    span { class: "rail-badge badge-danger tabular-nums", "{active_clashes}" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::AiDiff),
                                onclick: move |_| select_view(StudioView::AiDiff),
                                span { class: "nav-item-main",
                                    IconSparkles {}
                                    span { "AI Spatial Diff" }
                                }
                                if pending_diffs > 0 {
                                    span { class: "rail-badge badge-accent tabular-nums", "{pending_diffs}" }
                                }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::SyncCde),
                                onclick: move |_| select_view(StudioView::SyncCde),
                                span { class: "nav-item-main",
                                    IconGitBranch {}
                                    span { "Sync & CDE" }
                                }
                                span { class: "{cde_dot_class}" }
                            }
                            button {
                                class: nav_item_class(active_view == StudioView::CommandLog),
                                onclick: move |_| select_view(StudioView::CommandLog),
                                span { class: "nav-item-main",
                                    IconTerminal {}
                                    span { "Command Log" }
                                }
                            }
                        }
                    },
                }
            }
        }
    }
}

fn nav_item_class(active: bool) -> &'static str {
    if active {
        "rail-item rail-item-active"
    } else {
        "rail-item"
    }
}

#[derive(Clone)]
struct LibraryCardItem {
    family_id: String,
    name: String,
    category_badge: &'static str,
    types: Vec<(String, String)>,
}

/// Searchable 54-family parametric component library panel inside the Left Browser.
#[component]
fn FamilyLibraryPane() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();

    let (
        search_query,
        category_filter,
        total_count,
        active_tool,
        active_family_id,
        active_type_id,
        items,
    ) = {
        let app = state.read();
        let total = app.family_catalog.families().len();
        let query = app.library_search_query.clone();
        let filter = app.library_category_filter;
        let mut matched = app.family_catalog.search(&query, filter);
        if query.trim().is_empty() && filter.is_none() {
            matched.sort_by_key(|def| featured_library_rank(&def.family_id));
        }
        let cards: Vec<LibraryCardItem> = matched
            .into_iter()
            .map(|def| LibraryCardItem {
                family_id: def.family_id.clone(),
                name: def.name.clone(),
                category_badge: short_category_label(def.category),
                types: def
                    .types
                    .values()
                    .map(|ft| (ft.type_id.clone(), ft.type_id.clone()))
                    .collect(),
            })
            .collect();
        (
            query,
            filter,
            total,
            app.authoring.active_tool,
            app.active_family_id.clone(),
            app.active_family_type_id.clone(),
            cards,
        )
    };

    let matched_count = items.len();
    let count_caption = if matched_count == total_count {
        format!("{total_count} PARAMETRIC FAMILIES")
    } else {
        format!("{matched_count} OF {total_count} FAMILIES")
    };

    let category_pills: [(&str, Option<FamilyCategory>); 14] = [
        ("All (54)", None),
        ("Roof", Some(FamilyCategory::Roof)),
        ("Stair", Some(FamilyCategory::Stair)),
        ("Ramp", Some(FamilyCategory::Ramp)),
        ("Wall", Some(FamilyCategory::Wall)),
        ("Door", Some(FamilyCategory::Door)),
        ("Window", Some(FamilyCategory::Window)),
        ("Column", Some(FamilyCategory::Column)),
        ("Beam", Some(FamilyCategory::Beam)),
        ("Footing", Some(FamilyCategory::Foundation)),
        ("Railing", Some(FamilyCategory::Railing)),
        ("Furniture", Some(FamilyCategory::Furniture)),
        ("Site", Some(FamilyCategory::SiteLandscape)),
        ("MEP", Some(FamilyCategory::Equipment)),
    ];

    rsx! {
        div { class: "lib-pane",
            div { class: "lib-search-wrap",
                input {
                    class: "lib-search-input",
                    r#type: "text",
                    placeholder: "Search 54 families...",
                    value: "{search_query}",
                    onfocusin: move |_| state.write().set_text_input_focused(true),
                    onfocusout: move |_| state.write().set_text_input_focused(false),
                    oninput: move |evt| {
                        state.write().set_library_search_query(evt.value());
                    },
                }
                if search_query.is_empty() {
                    span { class: "lib-search-placeholder", "Search 54 families (roof, stair, bench)..." }
                }
            }

            div { class: "lib-cat-pills",
                for (label, cat_opt) in category_pills {
                    {
                        let is_active = category_filter == cat_opt;
                        let pill_cls = if is_active {
                            "lib-cat-pill lib-cat-pill-active"
                        } else {
                            "lib-cat-pill"
                        };
                        rsx! {
                            button {
                                key: "cat-{label}",
                                class: "{pill_cls}",
                                onclick: move |_| {
                                    state.write().set_library_category_filter(cat_opt);
                                },
                                "{label}"
                            }
                        }
                    }
                }
            }

            div { class: "rail-section-label tabular-nums", "{count_caption}" }

            if items.is_empty() {
                div { class: "empty-hint", "No matching families." }
            } else {
                div { class: "lib-card-list",
                    for card in items {
                        {
                            let is_card_active = active_tool == AuthoringTool::PlaceFamily
                                && active_family_id == card.family_id;
                            let card_cls = if is_card_active {
                                "lib-family-card lib-family-card-active"
                            } else {
                                "lib-family-card"
                            };
                            let fam_id_hdr = card.family_id.clone();
                            let first_type_id = card
                                .types
                                .first()
                                .map(|(tid, _)| tid.clone())
                                .unwrap_or_default();
                            rsx! {
                                div { key: "{card.family_id}", class: "{card_cls}",
                                    button {
                                        class: "lib-family-header",
                                        onclick: move |_| {
                                            let mut app = state.write();
                                            app.select_library_family(&fam_id_hdr, &first_type_id);
                                            sync_bridge(&bridge.read(), &app);
                                        },
                                        span {
                                            class: "lib-family-name",
                                            "{card.name}"
                                        }
                                    }
                                    div { class: "lib-meta-row",
                                        div { class: "lib-type-row",
                                            for (tid, tlabel) in card.types {
                                                {
                                                    let is_type_active = is_card_active
                                                        && active_type_id == tid;
                                                    let t_cls = if is_type_active {
                                                        "lib-type-pill lib-type-pill-active"
                                                    } else {
                                                        "lib-type-pill"
                                                    };
                                                    let fam_id_btn = card.family_id.clone();
                                                    let tid_btn = tid.clone();
                                                    rsx! {
                                                        button {
                                                            key: "{card.family_id}-{tid}",
                                                            class: "{t_cls}",
                                                            onclick: move |_| {
                                                                let mut app = state.write();
                                                                app.select_library_family(
                                                                    &fam_id_btn,
                                                                    &tid_btn,
                                                                );
                                                                sync_bridge(&bridge.read(), &app);
                                                            },
                                                            "{tlabel}"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        span { class: "lib-cat-badge", "{card.category_badge}" }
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

fn featured_library_rank(family_id: &str) -> usize {
    match family_id {
        "furn-plaza-bench" => 0,
        "roof-gable-pitched" => 1,
        "stair-straight-rc" => 2,
        "site-broadleaf-tree" => 3,
        "struct-pad-footing" => 4,
        "furn-timber-bench" => 5,
        "railing-glass-balustrade" => 6,
        "mep-ahu-unit" => 7,
        _ => 100,
    }
}

fn short_category_label(category: FamilyCategory) -> &'static str {
    match category {
        FamilyCategory::Wall => "Wall",
        FamilyCategory::Door => "Door",
        FamilyCategory::Window => "Window",
        FamilyCategory::Column => "Column",
        FamilyCategory::Beam => "Beam",
        FamilyCategory::Slab => "Slab",
        FamilyCategory::Roof => "Roof",
        FamilyCategory::Ceiling => "Ceiling",
        FamilyCategory::Stair => "Stair",
        FamilyCategory::Ramp => "Ramp",
        FamilyCategory::Railing => "Railing",
        FamilyCategory::Elevator => "Elevator",
        FamilyCategory::CurtainWall => "Curtain",
        FamilyCategory::Furniture => "Furniture",
        FamilyCategory::Foundation => "Footing",
        FamilyCategory::SiteLandscape => "Site",
        FamilyCategory::Equipment => "MEP",
        FamilyCategory::PlumbingFixture => "Plumb",
        FamilyCategory::LightingFixture => "Light",
        FamilyCategory::HvacTerminal => "HVAC",
        FamilyCategory::FireProtection => "Fire",
        FamilyCategory::GenericModel => "Generic",
    }
}
