//! Top studio header (`44px`) with brand mark, ISO 19650 project pill, discipline selector,
//! command search (`Ctrl+K`), undo/redo, `Run Analysis`, and theme toggle.

use aecr_sync::CdeState;
use dioxus_native::prelude::*;

use crate::assistant_state::AssistantUiState;
use crate::authoring::AuthoringTool;
use crate::automation::sync_automation_snapshots;
use crate::command_bar::execute_command_line;
use crate::components::icons::{
    IconCube, IconFolderOpen, IconMoon, IconPlay, IconRedo, IconSave, IconSearch, IconSparkles,
    IconSun, IconUndo,
};
use crate::state::{AppState, BottomDrawerTab, InspectorTab, StudioView, ThemeMode, WorkspaceRole};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

/// Canonical `44px` top studio bar.
#[component]
pub fn Header() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut command_draft = use_signal(String::new);

    let (
        container_code,
        cde_state,
        active_role,
        can_undo,
        can_redo,
        undo_depth,
        redo_depth,
        theme,
        project_title,
        project_dirty,
        active_path_label,
    ) = {
        let app = state.read();
        let path_label = app
            .active_project_path
            .as_ref()
            .map(|p| p.display().to_string());
        (
            app.cde.container_id().canonical_code(),
            app.cde.state(),
            app.workspace_role,
            app.bus.can_undo(),
            app.bus.can_redo(),
            app.undo_depth(),
            app.redo_depth(),
            app.theme,
            app.project_title.clone(),
            app.project_dirty,
            path_label,
        )
    };
    let save_title = match (&active_path_label, project_dirty) {
        (Some(path), true) => format!("Save Project (Ctrl+S · Unsaved changes -> {path})"),
        (Some(path), false) => format!("Save Project (Ctrl+S · Saved at {path})"),
        (None, true) => "Save Project As (Ctrl+S · Unsaved changes)".to_owned(),
        (None, false) => "Save Project As (Ctrl+S)".to_owned(),
    };
    let undo_title = if undo_depth > 0 {
        format!(
            "Undo (Ctrl+Z · {undo_depth} step{})",
            if undo_depth == 1 { "" } else { "s" }
        )
    } else {
        "Undo (Ctrl+Z)".to_owned()
    };
    let redo_title = if redo_depth > 0 {
        format!(
            "Redo (Ctrl+Y · {redo_depth} step{})",
            if redo_depth == 1 { "" } else { "s" }
        )
    } else {
        "Redo (Ctrl+Y)".to_owned()
    };

    let (cde_pill_class, cde_short, dot_class) = match cde_state {
        CdeState::WorkInProgress => ("pill-badge badge-warning", "WIP", "status-dot dot-warning"),
        CdeState::Shared => ("pill-badge badge-accent", "SHARED", "status-dot dot-accent"),
        CdeState::Published => (
            "pill-badge badge-success",
            "PUBLISHED",
            "status-dot dot-success",
        ),
        CdeState::Archived => ("pill-badge badge-muted", "ARCHIVED", "status-dot dot-muted"),
    };

    let disciplines = [
        (WorkspaceRole::Architecture, "Architecture"),
        (WorkspaceRole::Structure, "Structure"),
        (WorkspaceRole::Mep, "MEP"),
        (WorkspaceRole::Civil, "Civil"),
    ];

    let draft_val = command_draft.read().clone();

    rsx! {
        header { class: "studio-header",
            div { class: "header-left",
                div { class: "header-brand",
                    div { class: "brand-mark-sm",
                        IconCube {}
                    }
                    span { class: "brand-title", "AEC Studio" }
                }

                div { class: "container-pill",
                    span { class: "{dot_class}" }
                    span { class: "container-project", "{project_title}" }
                    if project_dirty {
                        span {
                            class: "project-dirty-star",
                            title: "Unsaved changes (Ctrl+S)",
                            "*"
                        }
                    }
                    span { class: "container-sep", "·" }
                    span { class: "container-code", "{container_code}" }
                    span { class: "{cde_pill_class}", "{cde_short}" }
                }

                div { class: "discipline-seg",
                    for (role, label) in disciplines {
                        button {
                            key: "{label}",
                            class: if active_role == role {
                                "disc-btn disc-btn-active"
                            } else {
                                "disc-btn"
                            },
                            onclick: move |_| {
                                let mut app = state.write();
                                app.set_workspace_role(role);
                                match role {
                                    WorkspaceRole::Mep => {
                                        app.set_authoring_tool(AuthoringTool::Select);
                                        app.set_show_mep_systems(true);
                                    }
                                    WorkspaceRole::Civil => {
                                        app.set_authoring_tool(AuthoringTool::Select);
                                        app.set_show_civil_site(true);
                                    }
                                    WorkspaceRole::Architecture | WorkspaceRole::Structure => {
                                        if app.show_mep_systems {
                                            app.set_show_mep_systems(false);
                                        }
                                        if app.show_civil_site {
                                            app.set_show_civil_site(false);
                                        }
                                        if app.show_electrical {
                                            app.set_show_electrical(false);
                                        }
                                        if app.show_thermal_envelope {
                                            app.set_show_thermal_envelope(false);
                                        }
                                    }
                                    _ => {}
                                }
                                sync_bridge(&bridge.read(), &app);
                            },
                            "{label}"
                        }
                    }
                }
            }

            div { class: "header-center",
                div { class: "command-pill",
                    IconSearch {}
                    div { class: "header-search-wrap",
                        input {
                            class: "command-pill-input",
                            r#type: "text",
                            placeholder: "Search commands…",
                            value: "{draft_val}",
                            onfocusin: move |_| state.write().set_text_input_focused(true),
                            onfocusout: move |_| state.write().set_text_input_focused(false),
                            oninput: move |evt| command_draft.set(evt.value()),
                            onkeydown: move |evt| {
                                if evt.key() == Key::Named(NamedKey::Enter) {
                                    let line = command_draft.read().trim().to_owned();
                                    if line.is_empty() {
                                        return;
                                    }
                                    command_draft.set(String::new());
                                    let mut app = state.write();
                                    if let Err(err) = execute_command_line(&mut app, &line) {
                                        app.status_message = format!("Command error: {err}");
                                    }
                                    sync_bridge(&bridge.read(), &app);
                                }
                            },
                        }
                        if draft_val.is_empty() {
                            span { class: "header-search-placeholder", "Search commands…" }
                        }
                    }
                    button {
                        class: "kbd-chip kbd-chip-btn",
                        r#type: "button",
                        title: "Open Command Palette (Ctrl+K)",
                        onclick: move |_| {
                            state.write().toggle_command_palette();
                        },
                        "Ctrl+K"
                    }
                }
            }

            div { class: "header-right",
                button {
                    class: "icon-btn",
                    title: "Open AECR Project (Ctrl+O)",
                    onclick: move |_| {
                        let mut app = state.write();
                        if let Err(err) = app.open_project_with_dialog() {
                            app.status_message = format!("Open error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                    },
                    IconFolderOpen {}
                }
                button {
                    class: "icon-btn icon-btn-badged",
                    title: "{save_title}",
                    onclick: move |_| {
                        let mut app = state.write();
                        if let Err(err) = app.save_active_project() {
                            app.status_message = format!("Save error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                    },
                    IconSave {}
                    if project_dirty {
                        span { class: "header-dirty-dot" }
                    }
                }
                button {
                    class: "icon-btn icon-btn-badged",
                    title: "{undo_title}",
                    disabled: !can_undo,
                    onclick: move |_| {
                        let mut app = state.write();
                        if let Err(err) = app.undo() {
                            app.status_message = format!("Undo error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                    },
                    IconUndo {}
                    if undo_depth > 0 {
                        span { class: "header-undo-badge tabular-nums", "{undo_depth}" }
                    }
                }
                button {
                    class: "icon-btn icon-btn-badged",
                    title: "{redo_title}",
                    disabled: !can_redo,
                    onclick: move |_| {
                        let mut app = state.write();
                        if let Err(err) = app.redo() {
                            app.status_message = format!("Redo error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                    },
                    IconRedo {}
                    if redo_depth > 0 {
                        span { class: "header-undo-badge tabular-nums", "{redo_depth}" }
                    }
                }
                button {
                    class: "btn-primary-pill",
                    onclick: move |_| {
                        let mut app = state.write();
                        if let Err(err) = app.run_tier2_verification() {
                            app.status_message = format!("Analysis error: {err}");
                        } else {
                            app.set_analysis_overlay(true);
                            app.set_inspector_tab(InspectorTab::Results);
                            app.set_bottom_drawer_tab(Some(BottomDrawerTab::AnalysisResults));
                        }
                        sync_bridge(&bridge.read(), &app);
                    },
                    IconPlay {}
                    span { "Run Analysis" }
                }
                AssistantToggleButton {}
                button {
                    class: "icon-btn",
                    title: if theme == ThemeMode::Dark {
                        "Switch to Light Theme"
                    } else {
                        "Switch to Dark Theme"
                    },
                    onclick: move |_| {
                        let mut app = state.write();
                        app.toggle_theme();
                        sync_bridge(&bridge.read(), &app);
                    },
                    if theme == ThemeMode::Dark {
                        IconSun {}
                    } else {
                        IconMoon {}
                    }
                }
            }
        }
    }
}

#[component]
fn AssistantToggleButton() -> Element {
    let app_state = use_context::<Signal<AppState>>();
    let mut assistant = try_consume_context::<Signal<AssistantUiState>>();
    let is_open = assistant.as_ref().is_some_and(|sig| sig.read().open)
        || matches!(app_state.read().studio_view, StudioView::AiDiff);
    let cls = if is_open {
        "btn-assistant-toggle active"
    } else {
        "btn-assistant-toggle"
    };

    rsx! {
        button {
            class: "{cls}",
            r#type: "button",
            title: "Toggle AI Assistant",
            onclick: move |_| {
                if let Some(ref mut ui) = assistant {
                    ui.write().toggle_open();
                    sync_automation_snapshots(&app_state.read(), &ui.read(), None);
                }
            },
            IconSparkles {}
            span { "Assistant" }
        }
    }
}
