//! Pure-Rust headless screenshot capture for `AEC Studio` via `DioxusDocument`,
//! `blitz-paint`, `anyrender_vello_cpu`, and `png`.
//!
//! Captures the two-part 24-shot zero-overlap suite across Dark and Light themes (`48 PNGs`).

use std::path::{Path, PathBuf};

use aecr_axp::ContextBudgetStatus;
use anyrender::ImageRenderer as _;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::Document as _;
use blitz_traits::shell::{ColorScheme, Viewport};
use dioxus_native::prelude::VirtualDom;
use dioxus_native::{DioxusDocument, DocumentConfig};

use crate::assistant_state::{
    AssistantMessage, AssistantTab, AssistantUiState, ContextMention, ToolTraceEntry,
};
use crate::authoring::AuthoringTool;
use crate::components::{StudioRoot, StudioRootProps};
use crate::error::AppError;
use crate::state::{BottomDrawerTab, BrowserTab, InspectorTab, StudioView, ThemeMode};

/// Default logical width in pixels for studio documentation screenshots.
pub const DEFAULT_SHOT_WIDTH: u32 = 1440;

/// Default logical height in pixels for studio documentation screenshots.
pub const DEFAULT_SHOT_HEIGHT: u32 = 900;

/// Declarative specification for a single headless `AEC Studio` screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenshotSpec {
    /// File stem (without `.png`) under `<out_dir>/<theme>/<slug>.png`.
    pub slug: &'static str,
    /// Studio workspace view to mount in [`StudioRoot`].
    pub view: StudioView,
    /// Visual theme (`Dark` or `Light`).
    pub theme: ThemeMode,
    /// Output image width in physical pixels.
    pub width: u32,
    /// Output image height in physical pixels.
    pub height: u32,
    /// Whether the `Ctrl+K` command palette modal overlay is open during capture.
    pub open_command_palette: bool,
    /// Active authoring tool preset (`Select` by default).
    pub tool: AuthoringTool,
    /// Whether to seed an active `pending_start` anchor for live authoring ghost preview.
    pub seed_authoring_ghost: bool,
    /// Whether the `[Model | Analysis | Rebar | MEP | Civil]` FEA overlay is enabled.
    pub analysis_overlay: bool,
    /// Whether live 3D BS 8666 rebar cages and X-ray concrete shells are active.
    pub show_rebar_cages: bool,
    /// Whether live 3D MEP ductwork, chilled water piping, and fire risers are active.
    pub show_mep_systems: bool,
    /// Whether live 3D civil TIN terrain, road corridor, and OSD pond are active.
    pub show_civil_site: bool,
    /// Whether live 3D electrical switchgear, rising busbar, cable trays, and LED panels are active.
    pub show_electrical: bool,
    /// Whether live 3D thermal envelope OTTV/RTTV facade heat-gain shading is active.
    pub show_thermal_envelope: bool,
    /// Initial Left Browser tab (`Model | Views | Library | Coord`).
    pub browser_tab: BrowserTab,
    /// Initial Right Inspector tab (`Properties | Results | Meta`).
    pub inspector_tab: InspectorTab,
    /// Optional collapsible bottom drawer tab (`None` = closed).
    pub bottom_drawer: Option<BottomDrawerTab>,
    /// Whether the Electrical SLD bottom drawer starts toggled to the DB-L02 Panel Schedule view.
    pub initial_electrical_panel_schedule: bool,
    /// Whether side-by-side multi-view split (`Level 02 Plan` + `3D Structure`) is enabled.
    pub multiview_split: bool,
    /// Whether the 3D section box cut is active.
    pub section_cut: bool,
    /// Optional element name to select before capture (e.g. `"Beam B-201"`).
    pub selected_name: Option<&'static str>,
    /// Whether to seed placed showcase families and activate `PlaceFamily` mode.
    pub seed_family_library_demo: bool,
    /// Whether the floating AI Assistant drawer starts open during capture.
    pub initial_assistant_open: bool,
    /// Whether to seed a representative Assistant conversation with Markdown table,
    /// collapsed action trace pill, and attached `@mention` chip.
    pub seed_assistant_demo: bool,
}

impl ScreenshotSpec {
    /// Constructs a baseline `ScreenshotSpec` at `width x height` with default panel states.
    #[must_use]
    pub const fn new(
        slug: &'static str,
        view: StudioView,
        theme: ThemeMode,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            slug,
            view,
            theme,
            width,
            height,
            open_command_palette: false,
            tool: AuthoringTool::Select,
            seed_authoring_ghost: false,
            analysis_overlay: false,
            show_rebar_cages: false,
            show_mep_systems: false,
            show_civil_site: false,
            show_electrical: false,
            show_thermal_envelope: false,
            browser_tab: BrowserTab::Model,
            inspector_tab: InspectorTab::Properties,
            bottom_drawer: None,
            initial_electrical_panel_schedule: false,
            multiview_split: false,
            section_cut: false,
            selected_name: None,
            seed_family_library_demo: false,
            initial_assistant_open: false,
            seed_assistant_demo: false,
        }
    }
}

/// Seeds a deterministic AI Assistant demonstration transcript exclusively for headless
/// visual review screenshots (never invoked in interactive user sessions).
pub fn seed_assistant_demo_conversation(ui: &mut AssistantUiState) {
    ui.active_tab = AssistantTab::Chat;
    ui.messages = vec![
        AssistantMessage::user(
            "Stage an east transfer wall on Level 02 along grid 4 and summarize quantity and cost delta.",
        ),
        AssistantMessage::assistant(
            "### Staged East Transfer Wall\n\nStaged non-destructive proposal along Grid 4 (`Level 02`, **250 mm RC wall**). Review diff before committing:\n\n| Metric | Baseline | Proposed |\n| --- | --- | --- |\n| Concrete Volume | 42.80 m³ | 47.53 m³ |\n| Utilization (EC2) | 0.81 | **0.64** |",
            vec![
                ToolTraceEntry {
                    tool: "read_state".to_owned(),
                    detail: String::new(),
                    done: true,
                    ok: true,
                    elapsed_ms: 180,
                    summary: "Meridian Office Rev 1".to_owned(),
                    expanded: false,
                },
                ToolTraceEntry {
                    tool: "aec.propose_add_wall".to_owned(),
                    detail: "Level 02 · 250 mm RC".to_owned(),
                    done: true,
                    ok: true,
                    elapsed_ms: 1_220,
                    summary: "Staged Spatial Diff #1".to_owned(),
                    expanded: false,
                },
            ],
            Some(1_400),
        ),
    ];
    ui.mentions = vec![ContextMention::topic("@selection", "Column C-204 (#14)")];
    ui.context_budget = Some(ContextBudgetStatus {
        used_tokens: 1_840,
        limit_tokens: 128_000,
        percent: 1,
        compacted_count: 0,
    });
}

/// Returns the two-part 24-shot zero-overlap `AEC Studio` suite across both `Dark` and `Light`
/// themes at `1440 x 900` (`48 PNGs` total).
#[must_use]
pub fn default_studio_shots() -> Vec<ScreenshotSpec> {
    let mut shots = Vec::with_capacity(48);
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        // Part 1 (Hero — 6 shots)
        let mut beam = ScreenshotSpec::new(
            "studio-authoring-beam",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        beam.tool = AuthoringTool::PlaceBeam;
        beam.seed_authoring_ghost = true;
        beam.browser_tab = BrowserTab::Model;
        shots.push(beam);

        let mut fea = ScreenshotSpec::new(
            "studio-fea-results",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        fea.analysis_overlay = true;
        fea.inspector_tab = InspectorTab::Results;
        fea.bottom_drawer = Some(BottomDrawerTab::AnalysisResults);
        fea.selected_name = Some("Beam B-201");
        shots.push(fea);

        let mut sheet = ScreenshotSpec::new(
            "studio-2d-sheet",
            StudioView::PlanSheet2D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        sheet.browser_tab = BrowserTab::Views;
        shots.push(sheet);

        let mut boq = ScreenshotSpec::new(
            "studio-5d-boq-bbs",
            StudioView::CostBoq5D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        boq.browser_tab = BrowserTab::Views;
        shots.push(boq);

        let mut schedule = ScreenshotSpec::new(
            "studio-schedule",
            StudioView::Schedule,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        schedule.browser_tab = BrowserTab::Views;
        shots.push(schedule);

        let mut clash = ScreenshotSpec::new(
            "studio-clash-coord",
            StudioView::ClashCoord,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        clash.browser_tab = BrowserTab::Coord;
        shots.push(clash);

        let mut diff = ScreenshotSpec::new(
            "studio-spatial-diff",
            StudioView::AiDiff,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        diff.browser_tab = BrowserTab::Coord;
        diff.seed_assistant_demo = true;
        shots.push(diff);

        let mut assistant_overlay = ScreenshotSpec::new(
            "studio-ai-assistant",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        assistant_overlay.browser_tab = BrowserTab::Model;
        assistant_overlay.inspector_tab = InspectorTab::Properties;
        assistant_overlay.initial_assistant_open = true;
        assistant_overlay.seed_assistant_demo = true;
        shots.push(assistant_overlay);

        // Part 2 (Feature Coverage — 6 shots)
        let mut split = ScreenshotSpec::new(
            "studio-multiview-split",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        split.multiview_split = true;
        split.browser_tab = BrowserTab::Views;
        shots.push(split);

        let mut section = ScreenshotSpec::new(
            "studio-section-cut",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        section.section_cut = true;
        section.browser_tab = BrowserTab::Views;
        section.inspector_tab = InspectorTab::Properties;
        shots.push(section);

        let mut audit = ScreenshotSpec::new(
            "studio-code-audit",
            StudioView::CodeAudit,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        audit.browser_tab = BrowserTab::Views;
        shots.push(audit);

        let mut props = ScreenshotSpec::new(
            "studio-properties-inspector",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        props.browser_tab = BrowserTab::Model;
        props.inspector_tab = InspectorTab::Properties;
        shots.push(props);

        let mut cde = ScreenshotSpec::new(
            "studio-sync-cde",
            StudioView::SyncCde,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        cde.browser_tab = BrowserTab::Coord;
        shots.push(cde);

        let mut palette = ScreenshotSpec::new(
            "studio-command-palette",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        palette.open_command_palette = true;
        palette.browser_tab = BrowserTab::Model;
        shots.push(palette);

        let mut family_lib = ScreenshotSpec::new(
            "studio-family-library",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        family_lib.browser_tab = BrowserTab::Library;
        family_lib.tool = AuthoringTool::PlaceFamily;
        family_lib.seed_family_library_demo = true;
        shots.push(family_lib);

        let mut rebar_cage = ScreenshotSpec::new(
            "studio-rebar-cage",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        rebar_cage.show_rebar_cages = true;
        rebar_cage.browser_tab = BrowserTab::Model;
        rebar_cage.inspector_tab = InspectorTab::Properties;
        rebar_cage.selected_name = Some("Beam B-201");
        shots.push(rebar_cage);

        let mut mep_systems = ScreenshotSpec::new(
            "studio-mep-systems",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        mep_systems.show_mep_systems = true;
        mep_systems.browser_tab = BrowserTab::Model;
        mep_systems.inspector_tab = InspectorTab::Properties;
        mep_systems.selected_name = None;
        shots.push(mep_systems);

        let mut civil_site = ScreenshotSpec::new(
            "studio-civil-site",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        civil_site.show_civil_site = true;
        civil_site.browser_tab = BrowserTab::Model;
        civil_site.inspector_tab = InspectorTab::Properties;
        civil_site.selected_name = None;
        shots.push(civil_site);

        let mut electrical_sld = ScreenshotSpec::new(
            "studio-electrical-sld",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        electrical_sld.show_electrical = true;
        electrical_sld.browser_tab = BrowserTab::Model;
        electrical_sld.inspector_tab = InspectorTab::Properties;
        electrical_sld.bottom_drawer = Some(BottomDrawerTab::ElectricalSld);
        electrical_sld.selected_name = None;
        shots.push(electrical_sld);

        let mut panel_schedule = ScreenshotSpec::new(
            "studio-panel-schedule",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        panel_schedule.show_electrical = true;
        panel_schedule.browser_tab = BrowserTab::Model;
        panel_schedule.inspector_tab = InspectorTab::Properties;
        panel_schedule.bottom_drawer = Some(BottomDrawerTab::ElectricalSld);
        panel_schedule.initial_electrical_panel_schedule = true;
        panel_schedule.selected_name = None;
        shots.push(panel_schedule);

        let mut thermal_env = ScreenshotSpec::new(
            "studio-thermal-envelope",
            StudioView::Model3D,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        thermal_env.show_thermal_envelope = true;
        thermal_env.browser_tab = BrowserTab::Model;
        thermal_env.inspector_tab = InspectorTab::Properties;
        thermal_env.selected_name = None;
        shots.push(thermal_env);

        let mut timeliner = ScreenshotSpec::new(
            "studio-timeliner-4d",
            StudioView::TimeLiner,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        timeliner.browser_tab = BrowserTab::Views;
        timeliner.selected_name = None;
        shots.push(timeliner);

        let mut visual_script = ScreenshotSpec::new(
            "studio-visual-script",
            StudioView::VisualScript,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        visual_script.browser_tab = BrowserTab::Views;
        visual_script.selected_name = None;
        shots.push(visual_script);

        let mut civil_sheet = ScreenshotSpec::new(
            "studio-civil-sheet",
            StudioView::CivilSheet,
            theme,
            DEFAULT_SHOT_WIDTH,
            DEFAULT_SHOT_HEIGHT,
        );
        civil_sheet.browser_tab = BrowserTab::Views;
        civil_sheet.selected_name = None;
        shots.push(civil_sheet);
    }
    shots
}

/// Renders a single [`ScreenshotSpec`] headlessly into straight-alpha RGBA8 pixels
/// (`width * height * 4` bytes).
///
/// # Errors
///
/// Returns [`AppError::InvalidInput`] if `width` or `height` is zero or exceeds `u16::MAX`.
pub fn render_shot_rgba8(spec: &ScreenshotSpec) -> Result<Vec<u8>, AppError> {
    if spec.width == 0 || spec.height == 0 {
        return Err(AppError::InvalidInput(format!(
            "screenshot dimensions must be non-zero, got {}x{}",
            spec.width, spec.height
        )));
    }
    if spec.width > u32::from(u16::MAX) || spec.height > u32::from(u16::MAX) {
        return Err(AppError::InvalidInput(format!(
            "screenshot dimensions exceed u16::MAX, got {}x{}",
            spec.width, spec.height
        )));
    }

    let vdom = VirtualDom::new_with_props(
        StudioRoot,
        StudioRootProps {
            initial_view: spec.view,
            initial_theme: spec.theme,
            open_command_palette: spec.open_command_palette,
            initial_tool: spec.tool,
            seed_authoring_ghost: spec.seed_authoring_ghost,
            initial_analysis_overlay: spec.analysis_overlay,
            initial_show_rebar_cages: spec.show_rebar_cages,
            initial_show_mep_systems: spec.show_mep_systems,
            initial_show_civil_site: spec.show_civil_site,
            initial_show_electrical: spec.show_electrical,
            initial_show_thermal_envelope: spec.show_thermal_envelope,
            initial_browser_tab: spec.browser_tab,
            initial_inspector_tab: spec.inspector_tab,
            initial_bottom_drawer: spec.bottom_drawer,
            initial_electrical_panel_schedule: spec.initial_electrical_panel_schedule,
            initial_multiview_split: spec.multiview_split,
            initial_section_cut: spec.section_cut,
            initial_selected_name: spec.selected_name,
            seed_family_library_demo: spec.seed_family_library_demo,
            initial_assistant_open: spec.initial_assistant_open,
            seed_assistant_demo: spec.seed_assistant_demo,
        },
    );

    let color_scheme = match spec.theme {
        ThemeMode::Dark => ColorScheme::Dark,
        ThemeMode::Light => ColorScheme::Light,
    };

    let config = DocumentConfig {
        viewport: Some(Viewport::new(spec.width, spec.height, 1.0, color_scheme)),
        font_ctx: Some(crate::fonts::build_bundled_font_context()),
        ..Default::default()
    };

    let mut doc = DioxusDocument::new(vdom, config);
    doc.initial_build();
    doc.resolve_and_settle(0.0, None);

    let mut renderer = VelloCpuImageRenderer::new(spec.width, spec.height);
    let mut rgba = Vec::new();
    renderer.render_to_vec(
        |painter| {
            let mut inner = doc.inner.borrow_mut();
            blitz_paint::paint_scene(painter, &mut inner, 1.0, spec.width, spec.height, 0, 0);
        },
        &mut rgba,
    );

    unpremultiply_rgba8(&mut rgba);
    Ok(rgba)
}

/// Renders a single [`ScreenshotSpec`] headlessly and encodes the result as an 8-bit RGBA PNG.
///
/// # Errors
///
/// Returns [`AppError::InvalidInput`] for invalid dimensions or [`AppError::Screenshot`] if
/// PNG encoding fails.
pub fn render_shot_png(spec: &ScreenshotSpec) -> Result<Vec<u8>, AppError> {
    let rgba = render_shot_rgba8(spec)?;
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, spec.width, spec.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| AppError::Screenshot(format!("PNG header error: {err}")))?;
        writer
            .write_image_data(&rgba)
            .map_err(|err| AppError::Screenshot(format!("PNG data error: {err}")))?;
    }
    Ok(out)
}

/// Renders every shot from [`default_studio_shots`] and writes `<out_dir>/dark/<slug>.png`
/// and `<out_dir>/light/<slug>.png`.
///
/// # Errors
///
/// Returns [`AppError::Io`] if directory creation or file writing fails, or
/// [`AppError::Screenshot`] if rendering or PNG encoding fails.
pub fn capture_all_shots(out_dir: &Path) -> Result<Vec<PathBuf>, AppError> {
    crate::io::set_headless_file_dialogs(true);
    let dark_dir = out_dir.join("dark");
    let light_dir = out_dir.join("light");
    std::fs::create_dir_all(&dark_dir)?;
    std::fs::create_dir_all(&light_dir)?;

    let shots = default_studio_shots();
    let mut written = Vec::with_capacity(shots.len());

    for shot in &shots {
        let theme_dir = match shot.theme {
            ThemeMode::Dark => &dark_dir,
            ThemeMode::Light => &light_dir,
        };
        let path = theme_dir.join(format!("{}.png", shot.slug));
        let png_bytes = render_shot_png(shot)?;
        std::fs::write(&path, png_bytes)?;
        written.push(path);
    }

    Ok(written)
}

/// Converts premultiplied RGBA8 pixels in-place to straight-alpha RGBA8.
fn unpremultiply_rgba8(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let a16 = u16::from(a);
            let half = a16 / 2;
            px[0] = ((u16::from(px[0]) * 255 + half) / a16).min(255) as u8;
            px[1] = ((u16::from(px[1]) * 255 + half) / a16).min(255) as u8;
            px[2] = ((u16::from(px[2]) * 255 + half) / a16).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{ScreenshotSpec, default_studio_shots, render_shot_png, render_shot_rgba8};
    use crate::error::AppError;
    use crate::state::{BottomDrawerTab, StudioView, ThemeMode};

    #[test]
    fn default_studio_shots_covers_eighteen_views_in_both_themes() {
        let shots = default_studio_shots();
        assert_eq!(shots.len(), 48);
        let dark_count = shots.iter().filter(|s| s.theme == ThemeMode::Dark).count();
        let light_count = shots.iter().filter(|s| s.theme == ThemeMode::Light).count();
        assert_eq!(dark_count, 24);
        assert_eq!(light_count, 24);

        let dark_slugs: HashSet<&str> = shots
            .iter()
            .filter(|s| s.theme == ThemeMode::Dark)
            .map(|s| s.slug)
            .collect();
        assert_eq!(dark_slugs.len(), 24);
        assert!(dark_slugs.contains("studio-panel-schedule"));
        assert!(dark_slugs.contains("studio-civil-sheet"));
        assert!(dark_slugs.contains("studio-authoring-beam"));
        assert!(dark_slugs.contains("studio-fea-results"));
        assert!(dark_slugs.contains("studio-2d-sheet"));
        assert!(dark_slugs.contains("studio-5d-boq-bbs"));
        assert!(dark_slugs.contains("studio-schedule"));
        assert!(dark_slugs.contains("studio-clash-coord"));
        assert!(dark_slugs.contains("studio-spatial-diff"));
        assert!(dark_slugs.contains("studio-ai-assistant"));
        assert!(dark_slugs.contains("studio-multiview-split"));
        assert!(dark_slugs.contains("studio-section-cut"));
        assert!(dark_slugs.contains("studio-code-audit"));
        assert!(dark_slugs.contains("studio-properties-inspector"));
        assert!(dark_slugs.contains("studio-sync-cde"));
        assert!(dark_slugs.contains("studio-command-palette"));
        assert!(dark_slugs.contains("studio-family-library"));
        assert!(dark_slugs.contains("studio-rebar-cage"));
        assert!(dark_slugs.contains("studio-mep-systems"));
        assert!(dark_slugs.contains("studio-civil-site"));
        assert!(dark_slugs.contains("studio-electrical-sld"));
        assert!(dark_slugs.contains("studio-thermal-envelope"));
        assert!(dark_slugs.contains("studio-timeliner-4d"));
        assert!(dark_slugs.contains("studio-visual-script"));

        let rebar_shots = shots
            .iter()
            .filter(|s| {
                s.slug == "studio-rebar-cage"
                    && s.show_rebar_cages
                    && s.selected_name == Some("Beam B-201")
            })
            .count();
        assert_eq!(rebar_shots, 2);

        let mep_shots = shots
            .iter()
            .filter(|s| {
                s.slug == "studio-mep-systems" && s.show_mep_systems && s.selected_name.is_none()
            })
            .count();
        assert_eq!(mep_shots, 2);

        let civil_shots = shots
            .iter()
            .filter(|s| {
                s.slug == "studio-civil-site" && s.show_civil_site && s.selected_name.is_none()
            })
            .count();
        assert_eq!(civil_shots, 2);

        let electrical_shots = shots
            .iter()
            .filter(|s| {
                s.slug == "studio-electrical-sld"
                    && s.show_electrical
                    && s.bottom_drawer == Some(BottomDrawerTab::ElectricalSld)
                    && !s.initial_electrical_panel_schedule
                    && s.selected_name.is_none()
            })
            .count();
        assert_eq!(electrical_shots, 2);

        let panel_schedule_shots = shots
            .iter()
            .filter(|s| {
                s.slug == "studio-panel-schedule"
                    && s.show_electrical
                    && s.bottom_drawer == Some(BottomDrawerTab::ElectricalSld)
                    && s.initial_electrical_panel_schedule
                    && s.selected_name.is_none()
            })
            .count();
        assert_eq!(panel_schedule_shots, 2);

        let thermal_shots = shots
            .iter()
            .filter(|s| {
                s.slug == "studio-thermal-envelope"
                    && s.show_thermal_envelope
                    && s.selected_name.is_none()
            })
            .count();
        assert_eq!(thermal_shots, 2);

        let palette_shots = shots
            .iter()
            .filter(|s| s.slug == "studio-command-palette" && s.open_command_palette)
            .count();
        assert_eq!(palette_shots, 2);

        let assistant_shots = shots
            .iter()
            .filter(|s| {
                s.slug == "studio-ai-assistant" && s.initial_assistant_open && s.seed_assistant_demo
            })
            .count();
        assert_eq!(assistant_shots, 2);
    }

    #[test]
    fn renders_studio_shot_png_headlessly() -> Result<(), AppError> {
        let spec = ScreenshotSpec::new(
            "studio-properties-inspector",
            StudioView::Model3D,
            ThemeMode::Dark,
            640,
            400,
        );

        let rgba = render_shot_rgba8(&spec)?;
        assert_eq!(rgba.len(), 640 * 400 * 4);

        let distinct_colors: HashSet<[u8; 3]> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .step_by(17)
            .map(|px| [px[0], px[1], px[2]])
            .collect();
        assert!(
            distinct_colors.len() > 8,
            "expected non-uniform rendered pixels, got {} distinct colors",
            distinct_colors.len()
        );

        let png_bytes = render_shot_png(&spec)?;
        assert!(
            png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "rendered bytes must start with PNG magic header"
        );
        assert!(png_bytes.len() > 1024);
        Ok(())
    }
}
