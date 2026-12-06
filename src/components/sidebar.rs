//! Canonical `248px` Left Studio Browser with 3 tabs: `Model`, `Views`, and `Coord`.
//!
//! Active view highlights stay strictly synced with the center viewport tab bar.

use aecr_ai::DiffReviewStatus;
use aecr_sync::CdeState;
use dioxus_native::prelude::*;

use crate::components::icons::{
    IconCompass, IconCube, IconGitBranch, IconLayers, IconShield, IconSparkles, IconTable,
    IconTerminal,
};
use crate::components::project_tree::ProjectTree;
use crate::state::{AppState, BrowserTab, StudioView};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Left `248px` Studio Browser hosting `Model | Views | Coord` tabs.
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
                        }

                        div { class: "rail-section",
                            div { class: "rail-section-label", "SCHEDULES" }
                            button {
                                class: nav_item_class(active_view == StudioView::CostBoq5D),
                                onclick: move |_| select_view(StudioView::CostBoq5D),
                                span { class: "nav-item-main",
                                    IconTable {}
                                    span { "5D Cost BOQ" }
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
