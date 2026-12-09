//! Commercial-grade `Cmd+K` Command Palette modal with categorized fuzzy-filtered actions,
//! crisp inline SVG icons, right-aligned shortcut chips, and live workbench dispatch.

use dioxus_native::prelude::*;

use crate::components::icons::{
    IconCompass, IconCube, IconFilePlus, IconFolderOpen, IconGitBranch, IconLayers, IconMoon,
    IconPlay, IconRedo, IconSave, IconSearch, IconShield, IconSparkles, IconSun, IconTable,
    IconTerminal, IconUndo,
};
use crate::io::{
    export_bbs_csv, export_bcf3_file, export_boq_xlsx, export_dossier_pdf, export_saf_file,
    export_selected_rebar_ifc43, export_sld_svg_file, export_with_dialog_status,
};
use crate::state::{
    AppState, AppearanceProfile, LightingPreset, NavigationMode, OrthoViewMode, StudioView,
    ThemeMode,
};
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaletteCategory {
    File,
    Navigation,
    AuthoringAndView,
    EngineeringAndExports,
}

impl PaletteCategory {
    const ALL: [Self; 4] = [
        Self::File,
        Self::Navigation,
        Self::AuthoringAndView,
        Self::EngineeringAndExports,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::File => "FILE & PROJECT",
            Self::Navigation => "NAVIGATION",
            Self::AuthoringAndView => "AUTHORING & VIEW",
            Self::EngineeringAndExports => "ENGINEERING & EXPORTS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaletteIcon {
    FilePlus,
    FolderOpen,
    Save,
    Cube,
    Layers,
    Table,
    Shield,
    Sparkles,
    GitBranch,
    Undo,
    Redo,
    Compass,
    SectionBox,
    Theme,
    Play,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaletteAction {
    NewBlankProject,
    OpenProject,
    SaveProject,
    SaveProjectAs,
    ImportIfc,
    Navigate(StudioView),
    Undo,
    Redo,
    CopySelected,
    PasteSelected,
    FitView,
    SetNavigationMode(NavigationMode),
    SetOrthoViewMode(OrthoViewMode),
    SetAppearanceProfile(AppearanceProfile),
    SetLightingPreset(LightingPreset),
    ToggleMeasure3D,
    ToggleSectionBox,
    LoadDemoDxfUnderlay,
    ToggleDxfUnderlay,
    ToggleTheme,
    RunTier2Physics,
    RunMultiphysicsAudit,
    ExportBoqXlsx,
    ExportBbsCsv,
    ExportIfcRebar,
    ExportDossierPdf,
    ExportSafJson,
    ExportSldSvg,
    ExportBcfZip,
}

#[derive(Debug, Clone, Copy)]
struct PaletteEntry {
    id: &'static str,
    category: PaletteCategory,
    label: &'static str,
    shortcut: Option<&'static str>,
    icon: PaletteIcon,
    action: PaletteAction,
}

const PALETTE_ENTRIES: &[PaletteEntry] = &[
    PaletteEntry {
        id: "file-new-blank",
        category: PaletteCategory::File,
        label: "New Blank Metric Project",
        shortcut: None,
        icon: PaletteIcon::FilePlus,
        action: PaletteAction::NewBlankProject,
    },
    PaletteEntry {
        id: "file-open-aecr",
        category: PaletteCategory::File,
        label: "Open Project (.aecr)...",
        shortcut: Some("Ctrl+O"),
        icon: PaletteIcon::FolderOpen,
        action: PaletteAction::OpenProject,
    },
    PaletteEntry {
        id: "file-save-aecr",
        category: PaletteCategory::File,
        label: "Save Project",
        shortcut: Some("Ctrl+S"),
        icon: PaletteIcon::Save,
        action: PaletteAction::SaveProject,
    },
    PaletteEntry {
        id: "file-save-as-aecr",
        category: PaletteCategory::File,
        label: "Save Project As...",
        shortcut: Some("Ctrl+Shift+S"),
        icon: PaletteIcon::Save,
        action: PaletteAction::SaveProjectAs,
    },
    PaletteEntry {
        id: "file-import-ifc",
        category: PaletteCategory::File,
        label: "Import IFC4 / IFC4.3 STEP...",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::ImportIfc,
    },
    PaletteEntry {
        id: "nav-3d-model",
        category: PaletteCategory::Navigation,
        label: "3D Model",
        shortcut: None,
        icon: PaletteIcon::Cube,
        action: PaletteAction::Navigate(StudioView::Model3D),
    },
    PaletteEntry {
        id: "nav-2d-sheet",
        category: PaletteCategory::Navigation,
        label: "2D Plan Sheet",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::Navigate(StudioView::PlanSheet2D),
    },
    PaletteEntry {
        id: "nav-civil-sheet",
        category: PaletteCategory::Navigation,
        label: "Open Civil Plan & Profile Sheet",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::Navigate(StudioView::CivilSheet),
    },
    PaletteEntry {
        id: "nav-5d-boq",
        category: PaletteCategory::Navigation,
        label: "5D Cost BOQ",
        shortcut: None,
        icon: PaletteIcon::Table,
        action: PaletteAction::Navigate(StudioView::CostBoq5D),
    },
    PaletteEntry {
        id: "nav-schedule",
        category: PaletteCategory::Navigation,
        label: "Element Schedule (Two-Way)",
        shortcut: None,
        icon: PaletteIcon::Table,
        action: PaletteAction::Navigate(StudioView::Schedule),
    },
    PaletteEntry {
        id: "nav-code-audit",
        category: PaletteCategory::Navigation,
        label: "Code Audit & Physics",
        shortcut: None,
        icon: PaletteIcon::Shield,
        action: PaletteAction::Navigate(StudioView::CodeAudit),
    },
    PaletteEntry {
        id: "nav-ai-diff",
        category: PaletteCategory::Navigation,
        label: "AI Spatial Diff",
        shortcut: None,
        icon: PaletteIcon::Sparkles,
        action: PaletteAction::Navigate(StudioView::AiDiff),
    },
    PaletteEntry {
        id: "nav-sync-cde",
        category: PaletteCategory::Navigation,
        label: "Sync & ISO 19650 CDE",
        shortcut: None,
        icon: PaletteIcon::GitBranch,
        action: PaletteAction::Navigate(StudioView::SyncCde),
    },
    PaletteEntry {
        id: "nav-clash-coord",
        category: PaletteCategory::Navigation,
        label: "Clash & Linked Models",
        shortcut: None,
        icon: PaletteIcon::Compass,
        action: PaletteAction::Navigate(StudioView::ClashCoord),
    },
    PaletteEntry {
        id: "nav-timeliner-4d",
        category: PaletteCategory::Navigation,
        label: "Open 4D/5D TimeLiner",
        shortcut: None,
        icon: PaletteIcon::Play,
        action: PaletteAction::Navigate(StudioView::TimeLiner),
    },
    PaletteEntry {
        id: "nav-visual-script",
        category: PaletteCategory::Navigation,
        label: "Open Visual Scripting DAG",
        shortcut: None,
        icon: PaletteIcon::GitBranch,
        action: PaletteAction::Navigate(StudioView::VisualScript),
    },
    PaletteEntry {
        id: "act-undo",
        category: PaletteCategory::AuthoringAndView,
        label: "Undo Last Command",
        shortcut: Some("Ctrl+Z"),
        icon: PaletteIcon::Undo,
        action: PaletteAction::Undo,
    },
    PaletteEntry {
        id: "act-redo",
        category: PaletteCategory::AuthoringAndView,
        label: "Redo Command",
        shortcut: Some("Ctrl+Y"),
        icon: PaletteIcon::Redo,
        action: PaletteAction::Redo,
    },
    PaletteEntry {
        id: "act-copy-selected",
        category: PaletteCategory::AuthoringAndView,
        label: "Copy Selected",
        shortcut: Some("Ctrl+C"),
        icon: PaletteIcon::Layers,
        action: PaletteAction::CopySelected,
    },
    PaletteEntry {
        id: "act-paste-selected",
        category: PaletteCategory::AuthoringAndView,
        label: "Paste Selected",
        shortcut: Some("Ctrl+V"),
        icon: PaletteIcon::Layers,
        action: PaletteAction::PasteSelected,
    },
    PaletteEntry {
        id: "act-fit-view",
        category: PaletteCategory::AuthoringAndView,
        label: "Fit Camera to Scene",
        shortcut: Some("F"),
        icon: PaletteIcon::Compass,
        action: PaletteAction::FitView,
    },
    PaletteEntry {
        id: "act-cam-orbit",
        category: PaletteCategory::AuthoringAndView,
        label: "Switch to Orbit Camera",
        shortcut: None,
        icon: PaletteIcon::Compass,
        action: PaletteAction::SetNavigationMode(NavigationMode::Orbit),
    },
    PaletteEntry {
        id: "act-cam-walk",
        category: PaletteCategory::AuthoringAndView,
        label: "Switch to Walk Camera",
        shortcut: Some("WASD"),
        icon: PaletteIcon::Compass,
        action: PaletteAction::SetNavigationMode(NavigationMode::Walk),
    },
    PaletteEntry {
        id: "act-cam-fly",
        category: PaletteCategory::AuthoringAndView,
        label: "Switch to Fly Camera",
        shortcut: Some("WASD+QE"),
        icon: PaletteIcon::Compass,
        action: PaletteAction::SetNavigationMode(NavigationMode::Fly),
    },
    PaletteEntry {
        id: "act-ortho-section",
        category: PaletteCategory::AuthoringAndView,
        label: "Switch 2D Pane to Section A–A",
        shortcut: None,
        icon: PaletteIcon::SectionBox,
        action: PaletteAction::SetOrthoViewMode(OrthoViewMode::SectionAA),
    },
    PaletteEntry {
        id: "act-ortho-north-elev",
        category: PaletteCategory::AuthoringAndView,
        label: "Switch 2D Pane to North Elevation",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::SetOrthoViewMode(OrthoViewMode::NorthElevation),
    },
    PaletteEntry {
        id: "act-ortho-callout",
        category: PaletteCategory::AuthoringAndView,
        label: "Switch 2D Pane to Callout",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::SetOrthoViewMode(OrthoViewMode::Callout),
    },
    PaletteEntry {
        id: "act-measure-3d",
        category: PaletteCategory::AuthoringAndView,
        label: "Measure 3D Distance",
        shortcut: Some("M"),
        icon: PaletteIcon::Compass,
        action: PaletteAction::ToggleMeasure3D,
    },
    PaletteEntry {
        id: "act-appear-default",
        category: PaletteCategory::AuthoringAndView,
        label: "Appearance Profile: Default",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::SetAppearanceProfile(AppearanceProfile::Default),
    },
    PaletteEntry {
        id: "act-appear-discipline",
        category: PaletteCategory::AuthoringAndView,
        label: "Appearance Profile: By Discipline",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::SetAppearanceProfile(AppearanceProfile::ByDiscipline),
    },
    PaletteEntry {
        id: "act-appear-level",
        category: PaletteCategory::AuthoringAndView,
        label: "Appearance Profile: By Level",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::SetAppearanceProfile(AppearanceProfile::ByLevel),
    },
    PaletteEntry {
        id: "act-appear-role",
        category: PaletteCategory::AuthoringAndView,
        label: "Appearance Profile: By Structural Role",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::SetAppearanceProfile(AppearanceProfile::ByStructuralRole),
    },
    PaletteEntry {
        id: "act-appear-clash-xray",
        category: PaletteCategory::AuthoringAndView,
        label: "Appearance Profile: Clash X-Ray",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::SetAppearanceProfile(AppearanceProfile::ClashXRay),
    },
    PaletteEntry {
        id: "act-section-box",
        category: PaletteCategory::AuthoringAndView,
        label: "Toggle Section Box",
        shortcut: Some("X"),
        icon: PaletteIcon::SectionBox,
        action: PaletteAction::ToggleSectionBox,
    },
    PaletteEntry {
        id: "act-load-demo-dxf",
        category: PaletteCategory::AuthoringAndView,
        label: "Load Demo DXF Underlay",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::LoadDemoDxfUnderlay,
    },
    PaletteEntry {
        id: "act-toggle-dxf",
        category: PaletteCategory::AuthoringAndView,
        label: "Toggle DXF Underlay",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::ToggleDxfUnderlay,
    },
    PaletteEntry {
        id: "act-theme",
        category: PaletteCategory::AuthoringAndView,
        label: "Switch Dark / Light Theme",
        shortcut: None,
        icon: PaletteIcon::Theme,
        action: PaletteAction::ToggleTheme,
    },
    PaletteEntry {
        id: "act-light-daylight",
        category: PaletteCategory::AuthoringAndView,
        label: "Lighting: Daylight Architectural",
        shortcut: None,
        icon: PaletteIcon::Theme,
        action: PaletteAction::SetLightingPreset(LightingPreset::Daylight),
    },
    PaletteEntry {
        id: "act-light-overcast",
        category: PaletteCategory::AuthoringAndView,
        label: "Lighting: Overcast Studio",
        shortcut: None,
        icon: PaletteIcon::Theme,
        action: PaletteAction::SetLightingPreset(LightingPreset::Overcast),
    },
    PaletteEntry {
        id: "act-light-golden",
        category: PaletteCategory::AuthoringAndView,
        label: "Lighting: Golden Hour",
        shortcut: None,
        icon: PaletteIcon::Theme,
        action: PaletteAction::SetLightingPreset(LightingPreset::GoldenHour),
    },
    PaletteEntry {
        id: "eng-tier2-physics",
        category: PaletteCategory::EngineeringAndExports,
        label: "Run Tier 2 Physics Verification",
        shortcut: None,
        icon: PaletteIcon::Play,
        action: PaletteAction::RunTier2Physics,
    },
    PaletteEntry {
        id: "eng-multiphysics-audit",
        category: PaletteCategory::EngineeringAndExports,
        label: "Run Multiphysics Audit (Seismic, Energy, Daylight, Acoustics)",
        shortcut: None,
        icon: PaletteIcon::Play,
        action: PaletteAction::RunMultiphysicsAudit,
    },
    PaletteEntry {
        id: "eng-export-boq-xlsx",
        category: PaletteCategory::EngineeringAndExports,
        label: "Export BOQ (.xlsx)",
        shortcut: None,
        icon: PaletteIcon::Table,
        action: PaletteAction::ExportBoqXlsx,
    },
    PaletteEntry {
        id: "eng-export-bbs-csv",
        category: PaletteCategory::EngineeringAndExports,
        label: "Export Bar Bending Schedule (BS 8666 CSV)",
        shortcut: None,
        icon: PaletteIcon::Table,
        action: PaletteAction::ExportBbsCsv,
    },
    PaletteEntry {
        id: "eng-export-ifc-rebar",
        category: PaletteCategory::EngineeringAndExports,
        label: "Export Member Rebar Cage (IFC4.3)",
        shortcut: None,
        icon: PaletteIcon::Layers,
        action: PaletteAction::ExportIfcRebar,
    },
    PaletteEntry {
        id: "eng-export-dossier-pdf",
        category: PaletteCategory::EngineeringAndExports,
        label: "Export Calculation Dossier (PDF/A-2b)",
        shortcut: None,
        icon: PaletteIcon::Shield,
        action: PaletteAction::ExportDossierPdf,
    },
    PaletteEntry {
        id: "eng-export-saf-json",
        category: PaletteCategory::EngineeringAndExports,
        label: "Export Structural Analytical Format (SAF JSON)",
        shortcut: None,
        icon: PaletteIcon::Terminal,
        action: PaletteAction::ExportSafJson,
    },
    PaletteEntry {
        id: "eng-export-sld-svg",
        category: PaletteCategory::EngineeringAndExports,
        label: "Export Electrical Single-Line Diagram (SLD SVG)",
        shortcut: None,
        icon: PaletteIcon::Shield,
        action: PaletteAction::ExportSldSvg,
    },
    PaletteEntry {
        id: "eng-export-bcf-zip",
        category: PaletteCategory::EngineeringAndExports,
        label: "Export BCF 3.0 Issues (.bcfzip)",
        shortcut: None,
        icon: PaletteIcon::Compass,
        action: PaletteAction::ExportBcfZip,
    },
];

/// Centered `Cmd+K` Command Palette modal overlay.
#[component]
pub fn CommandPalette() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut query = use_signal(String::new);

    let active_theme = state.read().theme;
    let query_text = query.read().clone();

    let matching_entries: Vec<&'static PaletteEntry> = PALETTE_ENTRIES
        .iter()
        .filter(|entry| {
            fuzzy_matches(&query_text, entry.label)
                || fuzzy_matches(&query_text, entry.category.label())
        })
        .collect();
    let total_matches = matching_entries.len();
    let first_match_action = matching_entries.first().map(|entry| entry.action);
    let first_match_id = matching_entries.first().map(|entry| entry.id);

    let mut run_action = move |action: PaletteAction| {
        let mut app = state.write();
        execute_palette_action(&mut app, action);
        app.set_command_palette_open(false);
        sync_bridge(&bridge.read(), &app);
    };

    rsx! {
        div {
            class: "cmd-palette-backdrop",
            onclick: move |_| {
                state.write().set_command_palette_open(false);
            },
            div {
                class: "cmd-palette-card",
                onclick: move |evt| {
                    evt.stop_propagation();
                },
                div { class: "cmd-palette-search",
                    span { class: "cmd-palette-search-icon",
                        IconSearch {}
                    }
                    div { class: "cmd-palette-input-wrap",
                        input {
                            class: "cmd-palette-input",
                            r#type: "text",
                            placeholder: "Type a command or search actions...",
                            value: "{query_text}",
                            onfocusin: move |_| state.write().set_text_input_focused(true),
                            onfocusout: move |_| state.write().set_text_input_focused(false),
                            oninput: move |evt| query.set(evt.value()),
                            onkeydown: move |evt| {
                                match evt.key() {
                                    Key::Named(NamedKey::Escape) => {
                                        state.write().set_command_palette_open(false);
                                    }
                                    Key::Named(NamedKey::Enter) => {
                                        if let Some(action) = first_match_action {
                                            run_action(action);
                                        }
                                    }
                                    _ => {}
                                }
                            },
                        }
                        if query_text.is_empty() {
                            span {
                                class: "cmd-palette-placeholder",
                                "Type a command or search actions..."
                            }
                        }
                    }
                    button {
                        class: "cmd-palette-esc",
                        r#type: "button",
                        title: "Close Command Palette (Esc)",
                        onclick: move |_| {
                            state.write().set_command_palette_open(false);
                        },
                        "ESC"
                    }
                }

                div { class: "cmd-palette-body",
                    if matching_entries.is_empty() {
                        div { class: "cmd-palette-empty",
                            "No commands match \"{query_text}\""
                        }
                    } else {
                        for category in PaletteCategory::ALL {
                            {
                                let cat_items: Vec<&'static PaletteEntry> = matching_entries
                                    .iter()
                                    .copied()
                                    .filter(|entry| entry.category == category)
                                    .collect();
                                if cat_items.is_empty() {
                                    rsx! {}
                                } else {
                                    let cat_label = category.label();
                                    rsx! {
                                        div { key: "{cat_label}", class: "cmd-palette-group",
                                            div { class: "cmd-palette-group-label", "{cat_label}" }
                                            for entry in cat_items {
                                                {
                                                    let is_first = first_match_id == Some(entry.id);
                                                    let row_class = if is_first {
                                                        "cmd-palette-row cmd-palette-row-active"
                                                    } else {
                                                        "cmd-palette-row"
                                                    };
                                                    let action = entry.action;
                                                    let icon = entry.icon;
                                                    let label = entry.label;
                                                    let shortcut = entry.shortcut;
                                                    rsx! {
                                                        button {
                                                            key: "{entry.id}",
                                                            class: "{row_class}",
                                                            r#type: "button",
                                                            onclick: move |_| run_action(action),
                                                            span { class: "cmd-palette-row-main",
                                                                span { class: "cmd-palette-icon",
                                                                    {render_palette_icon(icon, active_theme)}
                                                                }
                                                                span { class: "cmd-palette-label truncate", "{label}" }
                                                            }
                                                            if let Some(kbd) = shortcut {
                                                                kbd { class: "cmd-palette-kbd", "{kbd}" }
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

                div { class: "cmd-palette-footer",
                    div { class: "cmd-palette-footer-hints",
                        span { class: "cmd-palette-hint",
                            kbd { class: "cmd-palette-kbd", "Enter" }
                            " Run action"
                        }
                        span { class: "cmd-palette-hint",
                            kbd { class: "cmd-palette-kbd", "Esc" }
                            " Close"
                        }
                    }
                    span { class: "cmd-palette-count tabular-nums",
                        "{total_matches} actions"
                    }
                }
            }
        }
    }
}

fn render_palette_icon(icon: PaletteIcon, theme: ThemeMode) -> Element {
    match icon {
        PaletteIcon::FilePlus => rsx! { IconFilePlus {} },
        PaletteIcon::FolderOpen => rsx! { IconFolderOpen {} },
        PaletteIcon::Save => rsx! { IconSave {} },
        PaletteIcon::Cube => rsx! { IconCube {} },
        PaletteIcon::Layers | PaletteIcon::SectionBox => rsx! { IconLayers {} },
        PaletteIcon::Table => rsx! { IconTable {} },
        PaletteIcon::Shield => rsx! { IconShield {} },
        PaletteIcon::Sparkles => rsx! { IconSparkles {} },
        PaletteIcon::GitBranch => rsx! { IconGitBranch {} },
        PaletteIcon::Undo => rsx! { IconUndo {} },
        PaletteIcon::Redo => rsx! { IconRedo {} },
        PaletteIcon::Compass => rsx! { IconCompass {} },
        PaletteIcon::Theme => match theme {
            ThemeMode::Dark => rsx! { IconSun {} },
            ThemeMode::Light => rsx! { IconMoon {} },
        },
        PaletteIcon::Play => rsx! { IconPlay {} },
        PaletteIcon::Terminal => rsx! { IconTerminal {} },
    }
}

/// Case-insensitive subsequence fuzzy match ignoring query whitespace.
fn fuzzy_matches(query: &str, candidate: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let mut cand_chars = candidate.chars().map(|ch| ch.to_ascii_lowercase());
    trimmed
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_lowercase())
        .all(|q_ch| cand_chars.any(|c_ch| c_ch == q_ch))
}

fn execute_palette_action(app: &mut AppState, action: PaletteAction) {
    match action {
        PaletteAction::NewBlankProject => match AppState::new_blank_project() {
            Ok(blank) => *app = blank,
            Err(err) => app.status_message = format!("New project error: {err}"),
        },
        PaletteAction::OpenProject => {
            if let Err(err) = app.open_project_with_dialog() {
                app.status_message = format!("Open error: {err}");
            }
        }
        PaletteAction::SaveProject => {
            if let Err(err) = app.save_active_project() {
                app.status_message = format!("Save error: {err}");
            }
        }
        PaletteAction::SaveProjectAs => {
            if let Err(err) = app.save_active_project_as() {
                app.status_message = format!("Save As error: {err}");
            }
        }
        PaletteAction::ImportIfc => {
            if let Err(err) = app.import_ifc_with_dialog() {
                app.status_message = format!("Import IFC error: {err}");
            }
        }
        PaletteAction::Navigate(view) => {
            app.set_studio_view(view);
            app.status_message = format!("View: {}", view.label());
        }
        PaletteAction::Undo => {
            if let Err(err) = app.undo() {
                app.status_message = format!("Undo error: {err}");
            }
        }
        PaletteAction::Redo => {
            if let Err(err) = app.redo() {
                app.status_message = format!("Redo error: {err}");
            }
        }
        PaletteAction::FitView => {
            if let Err(err) = app.fit_view() {
                app.status_message = format!("Fit camera error: {err}");
            }
        }
        PaletteAction::SetNavigationMode(mode) => {
            app.set_navigation_mode(mode);
        }
        PaletteAction::SetOrthoViewMode(mode) => {
            app.set_studio_view(StudioView::Model3D);
            app.set_multiview_split(true);
            app.set_ortho_view_mode(mode);
        }
        PaletteAction::SetAppearanceProfile(profile) => {
            app.set_appearance_profile(profile);
        }
        PaletteAction::SetLightingPreset(preset) => {
            app.set_lighting_preset(preset);
        }
        PaletteAction::ToggleMeasure3D => {
            app.toggle_measure_tool();
        }
        PaletteAction::ToggleSectionBox => {
            app.toggle_section_box();
        }
        PaletteAction::LoadDemoDxfUnderlay => {
            if let Err(err) = app.load_demo_dxf_underlay() {
                app.status_message = format!("DXF underlay error: {err}");
            }
        }
        PaletteAction::ToggleDxfUnderlay => {
            let _ = app.toggle_dxf_underlay();
        }
        PaletteAction::CopySelected => {
            if let Err(err) = app.copy_selected_to_clipboard() {
                app.status_message = format!("Copy error: {err}");
            }
        }
        PaletteAction::PasteSelected => {
            if let Err(err) = app.paste_clipboard_offset(1.0, 0.0, 0.0) {
                app.status_message = format!("Paste error: {err}");
            }
        }
        PaletteAction::ToggleTheme => {
            app.toggle_theme();
        }
        PaletteAction::RunTier2Physics => {
            if let Err(err) = app.run_tier2_verification() {
                app.status_message = format!("Physics error: {err}");
            }
        }
        PaletteAction::RunMultiphysicsAudit => {
            if let Err(err) = app.run_multiphysics_audit() {
                app.status_message = format!("Multiphysics error: {err}");
            }
        }
        PaletteAction::ExportBoqXlsx => {
            export_with_dialog_status(
                app,
                "aecr_boq.xlsx",
                "Excel Workbook",
                &["xlsx"],
                "BOQ XLSX",
                "XLSX",
                export_boq_xlsx,
            );
        }
        PaletteAction::ExportBbsCsv => {
            export_with_dialog_status(
                app,
                "aecr_bbs.csv",
                "CSV Schedule",
                &["csv"],
                "BBS CSV",
                "BBS",
                export_bbs_csv,
            );
        }
        PaletteAction::ExportIfcRebar => {
            export_with_dialog_status(
                app,
                "aecr_rebar.ifc",
                "IFC4.3 STEP",
                &["ifc"],
                "IFC4.3 Rebar Cage",
                "IFC4.3 Rebar",
                export_selected_rebar_ifc43,
            );
        }
        PaletteAction::ExportDossierPdf => {
            export_with_dialog_status(
                app,
                "aecr_dossier.pdf",
                "PDF/A-2b Dossier",
                &["pdf"],
                "Calculation Dossier PDF/A-2b",
                "Dossier",
                export_dossier_pdf,
            );
        }
        PaletteAction::ExportSafJson => {
            export_with_dialog_status(
                app,
                "aecr_structural.saf.json",
                "SAF JSON",
                &["json"],
                "SAF JSON",
                "SAF",
                export_saf_file,
            );
        }
        PaletteAction::ExportSldSvg => {
            export_with_dialog_status(
                app,
                "aecr_sld.svg",
                "SVG Diagram",
                &["svg"],
                "Electrical SLD SVG",
                "SLD",
                export_sld_svg_file,
            );
        }
        PaletteAction::ExportBcfZip => {
            export_with_dialog_status(
                app,
                "aecr_clashes.bcfzip",
                "BCF 3.0 Archive",
                &["bcfzip"],
                "BCF 3.0 Issues",
                "BCF",
                export_bcf3_file,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PALETTE_ENTRIES, PaletteAction, execute_palette_action, fuzzy_matches};
    use crate::error::AppError;
    use crate::state::{AppState, StudioView, ThemeMode};

    #[test]
    fn fuzzy_matcher_handles_empty_subsequence_and_misses() {
        assert!(fuzzy_matches("", "3D Model"));
        assert!(fuzzy_matches("   ", "5D Cost BOQ"));
        assert!(fuzzy_matches("boq", "Export BOQ (.xlsx)"));
        assert!(fuzzy_matches(
            "bbs",
            "Export Bar Bending Schedule (BS 8666 CSV)"
        ));
        assert!(fuzzy_matches("t2p", "Run Tier 2 Physics Verification"));
        assert!(!fuzzy_matches("zzz", "3D Model"));
    }

    #[test]
    fn palette_entries_cover_all_commands() {
        assert_eq!(PALETTE_ENTRIES.len(), 49);
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Run Multiphysics Audit (Seismic, Energy, Daylight, Acoustics)")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Switch 2D Pane to Section A–A")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Switch 2D Pane to North Elevation")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Switch 2D Pane to Callout")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Open Civil Plan & Profile Sheet")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Load Demo DXF Underlay")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Toggle DXF Underlay")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Open 4D/5D TimeLiner")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Open Visual Scripting DAG")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Lighting: Daylight Architectural")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Lighting: Overcast Studio")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Lighting: Golden Hour")
        );
        assert!(PALETTE_ENTRIES.iter().any(|e| e.label == "Copy Selected"));
        assert!(PALETTE_ENTRIES.iter().any(|e| e.label == "Paste Selected"));
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Element Schedule (Two-Way)")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Switch to Orbit Camera")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Switch to Walk Camera")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Switch to Fly Camera")
        );
        assert!(
            PALETTE_ENTRIES
                .iter()
                .any(|e| e.label == "Measure 3D Distance")
        );
    }

    #[test]
    fn palette_actions_dispatch_navigation_view_physics_and_exports() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;

        execute_palette_action(&mut state, PaletteAction::Navigate(StudioView::CostBoq5D));
        assert_eq!(state.studio_view, StudioView::CostBoq5D);

        execute_palette_action(&mut state, PaletteAction::ToggleSectionBox);
        assert!(state.section_enabled);

        execute_palette_action(&mut state, PaletteAction::ToggleTheme);
        assert_eq!(state.theme, ThemeMode::Light);

        execute_palette_action(&mut state, PaletteAction::RunTier2Physics);
        assert!(state.last_tier2_report.is_some());

        execute_palette_action(&mut state, PaletteAction::ExportBoqXlsx);
        assert!(state.status_message.starts_with("Exported BOQ XLSX"));

        execute_palette_action(&mut state, PaletteAction::ExportBbsCsv);
        assert!(state.status_message.starts_with("Exported BBS CSV"));

        execute_palette_action(&mut state, PaletteAction::ExportIfcRebar);
        assert!(
            state
                .status_message
                .starts_with("Exported IFC4.3 Rebar Cage")
        );

        execute_palette_action(&mut state, PaletteAction::ExportDossierPdf);
        assert!(
            state
                .status_message
                .starts_with("Exported Calculation Dossier PDF/A-2b")
        );

        execute_palette_action(&mut state, PaletteAction::ExportSafJson);
        assert!(state.status_message.starts_with("Exported SAF JSON"));

        execute_palette_action(&mut state, PaletteAction::ExportSldSvg);
        assert!(
            state
                .status_message
                .starts_with("Exported Electrical SLD SVG")
        );

        execute_palette_action(&mut state, PaletteAction::Navigate(StudioView::ClashCoord));
        assert_eq!(state.studio_view, StudioView::ClashCoord);

        execute_palette_action(&mut state, PaletteAction::ExportBcfZip);
        assert!(state.status_message.starts_with("Exported BCF 3.0 Issues"));

        execute_palette_action(&mut state, PaletteAction::NewBlankProject);
        assert_eq!(state.bus.graph().nodes().len(), 1);
        assert!(state.world_bounds.is_empty());
        Ok(())
    }
}
