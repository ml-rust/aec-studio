//! Headless reactive workbench state over `aecr-pig`, `aecr-view`, `aecr-cost`, and `aecr-ai`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aecr::coordination::{
    ClashReconcileReport, ClashRecord, ClashRule, ClashSession, ClashStatus, DisciplineTag,
    LinkedElement, LinkedModel,
};
use aecr::scan_to_bim::{ScanToBimConfig, extraction_to_proposal_batch};
use aecr::script::{
    DEFAULT_OUT_PORT, ScriptEdge, ScriptEngine, ScriptEvalResult, ScriptGraph, ScriptNode,
    ScriptNodeKind,
};
use aecr::timeliner::{
    AutoAttachRule, CpmScheduleResult, DependencyKind, EvmSnapshot, MonteCarloConfig,
    MonteCarloResult, SCurvePoint, ScheduleTask, TaskDependency, TaskKind, TaskProgressRecord,
    TimeLinerFrame, TimeLinerSchedule,
};
use aecr_ai::{DiffReviewStatus, SpatialDiffSession};
use aecr_arch::{
    CurtainGridSpacing, CurtainPanelKind, CurtainWallSpec, LayerFunction, MullionProfile,
    RoofProfile, RoofSpec, SkylightSpec, WallAssembly, WallLayer, WallSpec, curtain_wall_takeoff,
};
use aecr_axp::{
    ActiveViewSnapshot, ActivityBus, BimSessionEngine, BimWorld, CameraCommand, LlmConfig,
    WindowGeometry,
};
use aecr_civil::{
    CrsDefinition, DeviationTolerance, DxfContourImportConfig, GradingPad, OctreeTile,
    OctreeTileSource, RansacConfig, extract_primitives_from_tiles, import_dxf_contours_to_tin,
};
use aecr_cost::rebar::bbs_to_quantity_items;
use aecr_cost::{
    BoqCompiler, BoqDocument, ElementInput, ElementKind, RateBook, RegionCode, SlabTakeoff,
    WallTakeoff, WorkSection, from_pig_box_node,
};
use aecr_draw::{
    ConditionalCellStyle, ConditionalFormatOp, ConditionalFormatRule, DrawingSheet, EvaluatedSheet,
    KeynoteDatabase, OpeningScheduleCategory, ScheduleValue, ScopeBox, ViewRegistry,
    evaluate_conditional_rule, extract_walls_from_pig,
};
use aecr_pig::formula::evaluate_param_formula_set;
use aecr_pig::physics::{Tier2Config, Tier2Report, register_and_run_tier2_cpu};
use aecr_pig::{
    ActorId, AecrfPackage, CURRENT_AECRF_SCHEMA_VERSION, CadrGeometryCache, CheckKind, Command,
    CommandBus, ConstraintSketch2D, ContentHash, DatumAnchor, Diagnostic, DiagnosticSeverity,
    ElementGuid, FamilyCatalog, FamilyCategory, FamilyParamValue, NodeId, NodeKind, NodePayload,
    PbrMaterialSpec, PigGraph, PigNode, PinRegistry, PlaceInstanceSpec, RevisionId,
    SharedCoordinates, SketchConstraint, SketchDofReport, SketchFormOp, SnapMask,
    VerificationPipeline, VerificationState, VerificationTier, copy_nodes, move_nodes,
    rotate_nodes,
};
use aecr_sync::{
    CdeState, ConflictEntry, ConflictKind, PresenceFrame, SyncApplyOutcome, SyncEvent,
    WorksetRegistry, apply_delta, export_delta, merge_three_way,
};
use aecr_view::{
    CameraKeyframe, CameraPath, LightingConfig, LocalTriangle, MeshProto, MeshProtoId, OrbitCamera,
    OverlayState, PickHit, ProjectionMode, RenderMode, SceneBuilder, SceneBvh, SceneMesh,
    SectionBox, TlasInstance, TwoLevelBvh, VisibilityMode,
};
use cadr::hlr::Aabb3;
use ifcr::ids::{FacetKind, IdsStatus};
use numr::runtime::cpu::{CpuDevice, CpuRuntime};
use serde::Deserialize as _;

use crate::ai_bridge::AiLogEntry;
use crate::authoring::{
    AuthoringSession, AuthoringTool, WallLocationLine, wall_centerline_offset_m,
};
use crate::cde::{CdeSession, PromotionDecision};
use crate::civil_detail::{
    CivilSewerageSummary, CivilSiteSummary, SewerCodePreset, compute_meridian_sewerage_summary,
    meridian_civil_site,
};
use crate::dxf_underlay::DxfUnderlay;
use crate::error::AppError;
use crate::gpu_compositor::{PointCloudTilePayload, PointGpuVertex};
use crate::io::PointCloudStreamHandle;
use crate::shortcuts::{NudgeStepKind, ShortcutAction};
use crate::units::{DisplayUnitSystem, format_length_si};

const DEFAULT_RATE_PACK: &str = "iso/generic";
const DEFAULT_CONCRETE_RATE: &str = "ISO-CONC-C25";
const DEFAULT_FRAME_CONCRETE_RATE: &str = "ISO-CONC-C30";
const DEFAULT_SOFFIT_FORMWORK_RATE: &str = "ISO-FORM-SOFFIT";
const DEFAULT_REBAR_RATE: &str = "ISO-REBAR-HY";
const DEFAULT_WALL_RATE: &str = "ISO-BRK-115";
const DEFAULT_FINISH_RATE: &str = "ISO-PLST-20";
const DEFAULT_VIEWPORT_W: u32 = 960;
const DEFAULT_VIEWPORT_H: u32 = 600;
const ORBIT_SENSITIVITY_RAD_PER_PX: f64 = 0.008;
const PAN_FACTOR: f64 = 0.002;

/// Discipline-focused workbench role adapting default dock focus, palette, and status badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WorkspaceRole {
    /// Architectural spatial modeling, walls, levels, and AI design staging.
    #[default]
    Architecture,
    /// Structural framing, load paths, and global FEA verification.
    Structure,
    /// Civil site, grading, corridors, and earthworks.
    Civil,
    /// Mechanical, electrical, and plumbing systems verification.
    Mep,
    /// Quantity surveying and live 5D Bill of Quantities takeoff.
    CostQs,
    /// Regulatory code compliance and deterministic audit review.
    CodeReviewer,
}

impl WorkspaceRole {
    /// All supported workspace roles in canonical toolbar order.
    pub const ALL: [Self; 6] = [
        Self::Architecture,
        Self::Structure,
        Self::Civil,
        Self::Mep,
        Self::CostQs,
        Self::CodeReviewer,
    ];

    /// Human-readable display name for UI tabs and status messages.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Architecture => "Architecture",
            Self::Structure => "Structure",
            Self::Civil => "Civil",
            Self::Mep => "MEP",
            Self::CostQs => "Cost / QS",
            Self::CodeReviewer => "Code Reviewer",
        }
    }

    /// Short uppercase badge code rendered in the status bar.
    #[must_use]
    pub const fn short_code(self) -> &'static str {
        match self {
            Self::Architecture => "ARCH",
            Self::Structure => "STRUCT",
            Self::Civil => "CIVIL",
            Self::Mep => "MEP",
            Self::CostQs => "QS",
            Self::CodeReviewer => "CODES",
        }
    }

    /// Default [`DockTab`] activated when switching into this role.
    #[must_use]
    pub const fn default_dock_tab(self) -> DockTab {
        match self {
            Self::Architecture => DockTab::AiDiff,
            Self::Structure | Self::Civil | Self::Mep | Self::CodeReviewer => DockTab::Diagnostics,
            Self::CostQs => DockTab::CostBoq,
        }
    }

    /// Parses a CLI/command-bar role slug (`arch`, `struct`, `civil`, `mep`, `qs`, `codes`).
    #[must_use]
    pub fn parse_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "arch" | "architecture" => Some(Self::Architecture),
            "struct" | "structure" => Some(Self::Structure),
            "civil" => Some(Self::Civil),
            "mep" => Some(Self::Mep),
            "qs" | "cost" | "costqs" => Some(Self::CostQs),
            "codes" | "code" | "codereviewer" => Some(Self::CodeReviewer),
            _ => None,
        }
    }
}

/// Active studio color theme (`Dark` default, `Light` high-contrast CAD paper mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ThemeMode {
    /// Deep slate studio canvas with crisp high-contrast surfaces.
    #[default]
    Dark,
    /// Bright architectural paper theme for daylight review and documentation.
    Light,
}

impl ThemeMode {
    /// Returns the CSS `data-theme` attribute value (`"dark"` or `"light"`).
    #[must_use]
    pub const fn as_attr(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// Returns the human-readable display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    /// Returns the opposite [`ThemeMode`].
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Architectural lighting preset mapped to [`aecr_view::LightingConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LightingPreset {
    /// Crisp afternoon architectural daylight with cool sky fill and warm-neutral sun.
    #[default]
    Daylight,
    /// Soft, diffused overcast studio lighting for neutral clay and material review.
    Overcast,
    /// Low-angle warm golden-hour sunlight paired with cool twilight sky fill.
    GoldenHour,
}

impl LightingPreset {
    /// All supported architectural lighting presets in canonical UI order.
    pub const ALL: [Self; 3] = [Self::Daylight, Self::Overcast, Self::GoldenHour];

    /// Human-readable display label for toolbar controls, status bar, and `Cmd+K`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Daylight => "Daylight",
            Self::Overcast => "Overcast",
            Self::GoldenHour => "Golden Hour",
        }
    }

    /// Converts this preset into its canonical [`aecr_view::LightingConfig`].
    #[must_use]
    pub const fn to_config(self) -> LightingConfig {
        match self {
            Self::Daylight => LightingConfig::daylight_architectural(),
            Self::Overcast => LightingConfig::overcast_studio(),
            Self::GoldenHour => LightingConfig::golden_hour(),
        }
    }
}

/// Astronomical solar-path state computed via `mepr::thermal::solar` for directional sun shading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunPathState {
    /// Whether the astronomical sun vector overrides the active [`LightingPreset`] sun direction.
    pub enabled: bool,
    /// Site geographic latitude in decimal degrees (`-90.0..=90.0`, positive North).
    pub latitude_deg: f64,
    /// Site geographic longitude in decimal degrees (`-180.0..=180.0`, positive East).
    pub longitude_deg: f64,
    /// Time-zone standard meridian in decimal degrees (`15 * UTC_offset`, positive East).
    pub standard_meridian_deg: f64,
    /// Day of the year (`1..=365`).
    pub day_of_year: u16,
    /// Local standard clock time in decimal hours (`0.0..=24.0`).
    pub local_hour: f64,
    /// Computed solar altitude above the horizon in degrees.
    pub altitude_deg: f64,
    /// Computed solar compass azimuth in degrees clockwise from North (`0` = N, `90` = E).
    pub azimuth_deg: f64,
    /// Computed Z-up ENU unit sun direction vector `[east, north, up]`.
    pub sun_dir: [f32; 3],
}

impl Default for SunPathState {
    fn default() -> Self {
        let latitude_deg = 3.139;
        let longitude_deg = 101.687;
        let standard_meridian_deg = 120.0;
        let day_of_year = 172;
        let local_hour = 10.0;
        let (altitude_deg, azimuth_deg, sun_dir) = mepr::thermal::solar::apparent_solar_hour(
            local_hour,
            longitude_deg,
            standard_meridian_deg,
            day_of_year,
        )
        .and_then(|solar_hr| {
            mepr::thermal::solar::solar_position(latitude_deg, longitude_deg, day_of_year, solar_hr)
        })
        .map_or((0.0, 0.0, [0.42, 0.56, 0.71]), |pos| {
            let alt = pos.altitude_deg.to_radians();
            let az = pos.azimuth_deg.to_radians();
            (
                pos.altitude_deg,
                pos.azimuth_deg,
                [
                    (alt.cos() * az.sin()) as f32,
                    (alt.cos() * az.cos()) as f32,
                    alt.sin() as f32,
                ],
            )
        });
        Self {
            enabled: false,
            latitude_deg,
            longitude_deg,
            standard_meridian_deg,
            day_of_year,
            local_hour,
            altitude_deg,
            azimuth_deg,
            sun_dir,
        }
    }
}

/// Active primary workspace view selected in the AECR Studio navigation rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StudioView {
    /// Interactive 3D parametric BIM viewport with floating HUD, Project Tree, and Inspector.
    #[default]
    Model3D,
    /// Live 2D architectural plan sheet generated from the active PIG graph via `aecr-draw`.
    PlanSheet2D,
    /// Live Civil Plan-and-Profile production sheet (`C-101`) built from `aecr-civil` via `aecr-draw`.
    CivilSheet,
    /// Full-canvas 5D Bill of Quantities takeoff with KPI summary cards and tabular breakdown.
    CostBoq5D,
    /// Live two-way editable element schedule synchronized with the PIG graph and 3D/2D views.
    Schedule,
    /// Full-canvas Tier 1 and Tier 2 deterministic code and physics verification audit.
    CodeAudit,
    /// Split-screen AI Spatial Diff review with live 3D diff overlay and MCP tool runner.
    AiDiff,
    /// ISO 19650 Common Data Environment lifecycle stepper, promotion gate, and workset locks.
    SyncCde,
    /// Multi-discipline linked models, 3D clash matrix, issue decisions, and BCF 3.0 export.
    ClashCoord,
    /// Interactive 4D/5D construction TimeLiner with CPM Gantt, 5D cost S-curve, and 4D viewport.
    TimeLiner,
    /// Interactive node-based parametric Visual Scripting Studio powered by `aecr::script`.
    VisualScript,
    /// Immutable transactional Command Bus audit trail with revision hashes and undo/redo.
    CommandLog,
    /// Interactive 2D constraint sketcher and parametric family studio (`cadr::constraints`).
    FamilyStudio,
}

impl StudioView {
    /// All supported studio views in canonical navigation order.
    pub const ALL: [Self; 13] = [
        Self::Model3D,
        Self::PlanSheet2D,
        Self::CivilSheet,
        Self::CostBoq5D,
        Self::Schedule,
        Self::CodeAudit,
        Self::AiDiff,
        Self::SyncCde,
        Self::ClashCoord,
        Self::TimeLiner,
        Self::VisualScript,
        Self::CommandLog,
        Self::FamilyStudio,
    ];

    /// Human-readable navigation label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Model3D => "3D Model",
            Self::PlanSheet2D => "2D Plan Sheet",
            Self::CivilSheet => "Civil P&P Sheet",
            Self::CostBoq5D => "5D Cost BOQ",
            Self::Schedule => "Element Schedule",
            Self::CodeAudit => "Code Audit",
            Self::AiDiff => "AI Spatial Diff",
            Self::SyncCde => "Sync & CDE",
            Self::ClashCoord => "Clash & Links",
            Self::TimeLiner => "4D TimeLiner",
            Self::VisualScript => "Visual Script",
            Self::CommandLog => "Command Log",
            Self::FamilyStudio => "Family Studio",
        }
    }

    /// Stable lowercase slug for CLI presets and screenshot capture.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Model3D => "model-3d",
            Self::PlanSheet2D => "plan-2d",
            Self::CivilSheet => "civil-sheet",
            Self::CostBoq5D => "cost-boq",
            Self::Schedule => "schedule",
            Self::CodeAudit => "code-audit",
            Self::AiDiff => "ai-diff",
            Self::SyncCde => "sync-cde",
            Self::ClashCoord => "clash-coord",
            Self::TimeLiner => "timeliner-4d",
            Self::VisualScript => "visual-script",
            Self::CommandLog => "command-log",
            Self::FamilyStudio => "family-studio",
        }
    }
}

/// Single row in the Family Studio parametric formula matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct FormulaMatrixRow {
    /// Parameter identifier referenced by formulas (for example, `"width_m"`).
    pub name: String,
    /// Optional formula expression evaluated via `aecr_pig::formula::evaluate_param_formula_set`.
    pub formula: Option<String>,
    /// Current resolved scalar value in SI units.
    pub value: f64,
    /// Display unit label (for example, `"m"` or `"m²"`).
    pub unit: String,
}

/// Interactive 2D constraint-sketch & parametric family studio state.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyStudioState {
    /// Editable 2D constraint sketch driving the active parametric family profile.
    pub sketch: ConstraintSketch2D,
    /// Active 3D solid form generator applied to the solved sketch profile.
    pub form_op: SketchFormOp,
    /// Last solved degrees-of-freedom and residual report from `cadr::constraints`.
    pub dof_report: SketchDofReport,
    /// Last solved 2D closed-loop vertices `[x, y]` in meters for SVG rendering.
    pub solved_vertices: Vec<[f64; 2]>,
    /// Last built Euler-manifold 3D solid volume in cubic meters (`m³`), if built.
    pub last_volume_m3: Option<f64>,
    /// Ordered formula matrix rows backed by `aecr_pig::formula::evaluate_param_formula_set`.
    pub formula_rows: Vec<FormulaMatrixRow>,
    /// Last formula validation or Tarjan SCC cycle-detection error message, if any.
    pub formula_error: Option<String>,
}

impl FamilyStudioState {
    /// Builds a pre-seeded fully constrained (`0 DOF`) 4-point parametric bracket/window profile.
    #[must_use]
    pub fn seeded_bracket_window() -> Self {
        let mut sketch = ConstraintSketch2D::new("Parametric Bracket Window", 1.60);
        let p0 = sketch.add_fixed_point(0.0, 0.0);
        let p1 = sketch.add_point(1.20, 0.0);
        let p2 = sketch.add_point(1.20, 0.80);
        let p3 = sketch.add_point(0.0, 0.80);
        sketch
            .add_constraint(SketchConstraint::Horizontal { p0, p1 })
            .add_constraint(SketchConstraint::Vertical { p0: p1, p1: p2 })
            .add_constraint(SketchConstraint::Horizontal { p0: p2, p1: p3 })
            .add_constraint(SketchConstraint::Vertical { p0: p3, p1: p0 })
            .add_constraint(SketchConstraint::Distance {
                p0,
                p1,
                distance_m: 1.20,
            })
            .add_constraint(SketchConstraint::Distance {
                p0: p1,
                p1: p2,
                distance_m: 0.80,
            });

        let (solved_vertices, dof_report) = match sketch.solve_with_dof() {
            Ok((solved, dof)) => (solved.vertices, dof),
            Err(_) => (
                vec![[0.0, 0.0], [1.20, 0.0], [1.20, 0.80], [0.0, 0.80]],
                SketchDofReport {
                    degrees_of_freedom: 0,
                    under_constrained: false,
                    over_constrained: false,
                    residual: 0.0,
                },
            ),
        };

        let formula_rows = vec![
            FormulaMatrixRow {
                name: "width_m".to_owned(),
                formula: None,
                value: 1.20,
                unit: "m".to_owned(),
            },
            FormulaMatrixRow {
                name: "depth_m".to_owned(),
                formula: None,
                value: 0.80,
                unit: "m".to_owned(),
            },
            FormulaMatrixRow {
                name: "height_m".to_owned(),
                formula: Some("width_m * 1.25 + 0.10".to_owned()),
                value: 1.60,
                unit: "m".to_owned(),
            },
            FormulaMatrixRow {
                name: "profile_area_m2".to_owned(),
                formula: Some("width_m * depth_m".to_owned()),
                value: 0.96,
                unit: "m²".to_owned(),
            },
            FormulaMatrixRow {
                name: "perimeter_m".to_owned(),
                formula: Some("2.0 * (width_m + depth_m)".to_owned()),
                value: 4.00,
                unit: "m".to_owned(),
            },
        ];

        Self {
            sketch,
            form_op: SketchFormOp::Extrude {
                height_m: 1.60,
                symmetric: false,
            },
            dof_report,
            solved_vertices,
            last_volume_m3: None,
            formula_rows,
            formula_error: None,
        }
    }

    /// Evaluates all formula matrix rows via `evaluate_param_formula_set` with Tarjan SCC
    /// cycle detection, updating resolved values in place.
    pub fn evaluate_formulas(&mut self) -> Result<BTreeMap<String, f64>, AppError> {
        let mut base_params = BTreeMap::new();
        let mut formulas = BTreeMap::new();
        for row in &self.formula_rows {
            match &row.formula {
                Some(expr) if !expr.trim().is_empty() => {
                    formulas.insert(row.name.clone(), expr.clone());
                }
                _ => {
                    base_params.insert(row.name.clone(), row.value);
                }
            }
        }
        match evaluate_param_formula_set(&base_params, &formulas) {
            Ok(evaluated) => {
                for row in &mut self.formula_rows {
                    if let Some(&val) = evaluated.get(&row.name) {
                        row.value = val;
                    }
                }
                self.formula_error = None;
                Ok(evaluated)
            }
            Err(err) => {
                self.formula_error = Some(err.to_string());
                Err(AppError::Pig(err))
            }
        }
    }
}

impl Default for FamilyStudioState {
    fn default() -> Self {
        Self::seeded_bracket_window()
    }
}

/// Interactive curtain-wall grid and infill edit action dispatched to `aecr_arch::CurtainWallSpec`.
#[derive(Debug, Clone, PartialEq)]
pub enum CurtainWallEditAction {
    /// Splits vertical bay `col_idx` at fractional position `ratio` in `(0.05..0.95)`.
    SplitVertical {
        /// Zero-based vertical bay column index.
        col_idx: usize,
        /// Fractional split position in `(0.05..0.95)`.
        ratio: f64,
    },
    /// Merges adjacent bays starting at `(col, row)` with span `(col_span, row_span)`.
    MergeBays {
        /// Origin column index.
        col: usize,
        /// Origin row index.
        row: usize,
        /// Column span (`>= 1`).
        col_span: usize,
        /// Row span (`>= 1`).
        row_span: usize,
    },
    /// Swaps the mullion or transom profile on `grid_key` (for example, `"V1"` or `"H0"`).
    SwapMullion {
        /// Gridline key (`"V{idx}"` or `"H{idx}"`).
        grid_key: String,
        /// Replacement mullion face width in meters (`> 0`).
        width_m: f64,
        /// Replacement mullion depth in meters (`> 0`).
        depth_m: f64,
        /// Material specification identifier.
        material: String,
    },
    /// Replaces the panel at `(col, row)` with an integrated curtain-wall door leaf.
    ReplaceDoor {
        /// Target bay column index.
        col: usize,
        /// Target bay row index.
        row: usize,
        /// Door leaf width in meters (`> 0`).
        width_m: f64,
        /// Door leaf height in meters (`> 0`).
        height_m: f64,
    },
}

fn default_demo_curtain_wall() -> CurtainWallSpec {
    CurtainWallSpec {
        name: "CW-SOUTH-01".to_owned(),
        start_xy: [0.0, 0.0],
        end_xy: [12.0, 0.0],
        base_z_m: 0.0,
        height_m: 3.80,
        vertical_grid: CurtainGridSpacing::FixedCount(4),
        horizontal_grid: CurtainGridSpacing::FixedCount(2),
        mullion: MullionProfile {
            width_m: 0.06,
            depth_m: 0.15,
            material: "Anodized Aluminum 6063-T6".to_owned(),
        },
        default_panel: CurtainPanelKind::Glazed {
            thickness_m: 0.028,
            u_value_w_m2k: 1.4,
        },
        panel_overrides: BTreeMap::new(),
        merged_cells: BTreeMap::new(),
        mullion_overrides: BTreeMap::new(),
    }
}

fn default_demo_roof() -> RoofSpec {
    RoofSpec {
        id: "ROOF-MAIN".to_owned(),
        guid: ElementGuid::from_seed(b"meridian-roof-main-01"),
        eave_elevation_m: 11.40,
        min_xy: [0.0, 0.0],
        max_xy: [18.0, 12.0],
        overhang_m: 0.50,
        thickness_m: 0.25,
        profile: RoofProfile::Flat { slope_rad: 0.02 },
        rate_code: "ROOF-FLAT-RC".to_owned(),
        skylights: Vec::new(),
    }
}

/// Live mid-command typed dimension input buffer for exact parametric element placement.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TypedDimensionBuffer {
    /// Typed member length or span in millimeters (e.g. `"6000"`).
    pub length_mm: String,
    /// Typed plan azimuth angle in degrees counter-clockwise from +X (e.g. `"0"`, `"90"`).
    pub angle_deg: String,
    /// Whether the compact live dimension input pill is currently active.
    pub active: bool,
}

/// Editable element field supported by the two-way live Schedule table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScheduleField {
    /// Element display name / structural mark (e.g. `"Beam B-201"`).
    Name,
    /// Cross-section width or wall thickness in millimeters.
    SectionWidthMm,
    /// Cross-section depth or height in millimeters.
    SectionDepthMm,
}

/// Architectural 3D scope-box crop preset applied to the 2D Plan Sheet viewport (`S-101`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PlanScopeBoxPreset {
    /// Uncropped full Level 02 framing plan (default).
    #[default]
    None,
    /// Core shear-wall and electrical riser zone (`X = -0.5..6.8 m`, `Y = 5.5..12.8 m`).
    CoreZone,
    /// East wing structural bays (`X = 11.2..18.8 m`, `Y = -0.8..12.8 m`).
    EastWing,
    /// West wing structural bays (`X = -0.8..6.8 m`, `Y = -0.8..12.8 m`).
    WestWing,
}

impl PlanScopeBoxPreset {
    /// All supported scope-box crop presets in segmented-switcher order.
    pub const ALL: [Self; 4] = [Self::None, Self::CoreZone, Self::EastWing, Self::WestWing];

    /// Compact segmented-switcher display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "Full",
            Self::CoreZone => "Core",
            Self::EastWing => "East",
            Self::WestWing => "West",
        }
    }

    /// Converts this preset into an [`aecr_draw::ScopeBox`] volume, or `None` for full plan.
    #[must_use]
    pub fn to_scope_box(self) -> Option<ScopeBox> {
        match self {
            Self::None => None,
            Self::CoreZone => Some(ScopeBox {
                id: "sb-core".to_owned(),
                name: "Core Zone".to_owned(),
                min_m: [-0.5, 5.5, -1.0],
                max_m: [6.8, 12.8, 12.0],
                rotation_rad: 0.0,
                draw_boundary: true,
            }),
            Self::EastWing => Some(ScopeBox {
                id: "sb-east".to_owned(),
                name: "East Wing".to_owned(),
                min_m: [11.2, -0.8, -1.0],
                max_m: [18.8, 12.8, 12.0],
                rotation_rad: 0.0,
                draw_boundary: true,
            }),
            Self::WestWing => Some(ScopeBox {
                id: "sb-west".to_owned(),
                name: "West Wing".to_owned(),
                min_m: [-0.8, -0.8, -1.0],
                max_m: [6.8, 12.8, 12.0],
                rotation_rad: 0.0,
                draw_boundary: true,
            }),
        }
    }
}

/// Active schedule table tab inside [`StudioView::Schedule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ScheduleViewMode {
    /// Live two-way editable PIG element schedule (default).
    #[default]
    Elements,
    /// Automated Door & Window vector thumbnail schedule (`aecr_draw::compile_opening_schedule`).
    Openings,
    /// Rule-driven wall framing stock-bar cut list (`aecr_arch::FramingCutList`).
    Framing,
}

impl ScheduleViewMode {
    /// All supported schedule modes in segmented-switcher order.
    pub const ALL: [Self; 3] = [Self::Elements, Self::Openings, Self::Framing];

    /// Compact segmented-switcher display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Elements => "Elements",
            Self::Openings => "Openings",
            Self::Framing => "Framing",
        }
    }
}

/// Active audit mode inside [`StudioView::CodeAudit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CodeAuditMode {
    /// Deterministic 3-tier physics & structural code verification (default).
    #[default]
    PhysicsAndCode,
    /// buildingSMART IDS 1.0 XML compliance audit runner.
    IdsAudit,
}

impl CodeAuditMode {
    /// All supported audit modes in segmented-switcher order.
    pub const ALL: [Self; 2] = [Self::PhysicsAndCode, Self::IdsAudit];

    /// Compact segmented-switcher display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PhysicsAndCode => "Physics & Code",
            Self::IdsAudit => "IDS 1.0",
        }
    }
}

/// Resolved PIG/IFC failure record from a buildingSMART IDS 1.0 specification check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdsFailureTarget {
    /// Name of the owning IDS `<specification>`.
    pub spec_name: String,
    /// STEP Part 21 `#id` of the failing IFC entity, if applicable.
    pub entity_id: Option<u64>,
    /// Uppercase IFC entity type name (for example `"IFCBEAM"`), if available.
    pub entity_type: Option<String>,
    /// Resolved 22-character IFC GlobalId in the active PIG graph, if matched.
    pub element_guid: Option<ElementGuid>,
    /// Resolved [`NodeId`] in the active PIG graph for 3D selection/isolation, if matched.
    pub node_id: Option<NodeId>,
    /// Human-readable PIG element name, if matched.
    pub element_name: Option<String>,
    /// Facet category label (`"Entity"`, `"Attribute"`, `"Property"`, `"PartOf"`, `"Cardinality"`).
    pub facet_kind: String,
    /// Human-readable diagnostic reason from `ifcr::ids`.
    pub reason: String,
}

/// View-model summary for a single evaluated IDS 1.0 `<specification>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdsSpecResultVm {
    /// Specification display name.
    pub name: String,
    /// Optional specification identifier.
    pub identifier: Option<String>,
    /// `true` when the specification passed all requirements.
    pub passed: bool,
    /// Number of applicable IFC entities matched by `<applicability>`.
    pub applicable_count: usize,
    /// Number of applicable entities passing all requirements.
    pub passed_count: usize,
    /// Number of applicable entities failing requirements.
    pub failed_count: usize,
    /// Unique failing PIG [`NodeId`]s for this specification.
    pub failing_node_ids: Vec<NodeId>,
}

/// Cached result of the most recent buildingSMART IDS 1.0 audit run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdsAuditState {
    /// Display name or filename of the loaded `.ids` specification.
    pub source_name: String,
    /// `true` when every specification in the IDS document passed.
    pub all_passed: bool,
    /// Total number of `<specification>` entries evaluated.
    pub total_specs: usize,
    /// Number of specifications that passed.
    pub passing_specs: usize,
    /// Number of specifications that failed.
    pub failing_specs: usize,
    /// Unique failing PIG [`NodeId`]s across all specifications (sorted).
    pub all_failing_node_ids: Vec<NodeId>,
    /// Per-specification summaries in document order.
    pub specs: Vec<IdsSpecResultVm>,
    /// Flattened per-facet failure rows for interactive inspection and 3D isolation.
    pub failures: Vec<IdsFailureTarget>,
}

/// Active analytical chart tab in the right-hand card of [`StudioView::TimeLiner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimeLinerChartTab {
    /// 5D cumulative planned cost S-curve (default).
    #[default]
    SCurve,
    /// Monte Carlo Spearman rank-correlation tornado sensitivity chart.
    MonteCarloTornado,
}

impl TimeLinerChartTab {
    /// All supported chart tabs in segmented-switcher order.
    pub const ALL: [Self; 2] = [Self::SCurve, Self::MonteCarloTornado];

    /// Compact segmented-switcher display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SCurve => "S-Curve",
            Self::MonteCarloTornado => "Tornado",
        }
    }
}

/// Row specification for an element displayed in [`StudioView::Schedule`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleRowSpec {
    /// PIG node identifier.
    pub id: NodeId,
    /// Element discipline category (`"Beam"`, `"Column"`, `"Slab"`, `"Wall"`, `"Element"`).
    pub category: &'static str,
    /// Hosting building storey label.
    pub level: &'static str,
    /// Editable element mark / name.
    pub name: String,
    /// Section width in millimeters, if applicable.
    pub width_mm: Option<i64>,
    /// Section depth in millimeters, if applicable.
    pub depth_mm: Option<i64>,
    /// Element span or length in meters.
    pub length_m: f64,
    /// First 8 hex characters of the node's deterministic content hash.
    pub short_hash: String,
}

/// Conditional formatting rule view-model wrapping [`ConditionalFormatRule`] for the interactive
/// Element Schedule.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleFormatRuleVm {
    /// Underlying `aecr-draw` conditional formatting rule evaluated via
    /// [`evaluate_conditional_rule`].
    pub rule: ConditionalFormatRule,
    /// Short uppercase badge text rendered inside matching schedule cells.
    pub tag: String,
    /// CSS tone class (`"cf-tone-accent"`, `"cf-tone-warn"`, `"cf-tone-info"`).
    pub tone_class: &'static str,
}

/// Returns the default structural schedule conditional formatting rules (`LONG SPAN`, `SLENDER`,
/// `HEAVY`).
#[must_use]
pub fn default_schedule_format_rules() -> Vec<ScheduleFormatRuleVm> {
    vec![
        ScheduleFormatRuleVm {
            rule: ConditionalFormatRule {
                field_key: "length_m".to_owned(),
                op: ConditionalFormatOp::Between {
                    min: 6.0,
                    max: 1.0e9,
                },
                style: ConditionalCellStyle {
                    text_rgb: Some([56, 189, 248]),
                    fill_rgb: Some([14, 165, 233]),
                    bold: true,
                    label: Some("LONG SPAN".to_owned()),
                },
            },
            tag: "LONG SPAN".to_owned(),
            tone_class: "cf-tone-accent",
        },
        ScheduleFormatRuleVm {
            rule: ConditionalFormatRule {
                field_key: "depth_mm".to_owned(),
                op: ConditionalFormatOp::Lt(350.0),
                style: ConditionalCellStyle {
                    text_rgb: Some([251, 191, 36]),
                    fill_rgb: Some([245, 158, 11]),
                    bold: true,
                    label: Some("SLENDER".to_owned()),
                },
            },
            tag: "SLENDER".to_owned(),
            tone_class: "cf-tone-warn",
        },
        ScheduleFormatRuleVm {
            rule: ConditionalFormatRule {
                field_key: "width_mm".to_owned(),
                op: ConditionalFormatOp::Between {
                    min: 400.0,
                    max: 1.0e9,
                },
                style: ConditionalCellStyle {
                    text_rgb: Some([167, 139, 250]),
                    fill_rgb: Some([139, 92, 246]),
                    bold: true,
                    label: Some("HEAVY".to_owned()),
                },
            },
            tag: "HEAVY".to_owned(),
            tone_class: "cf-tone-info",
        },
    ]
}

const TIMELINER_MC_SEED: u64 = 0xAEC0_2026_0023;
const TIMELINER_MC_DEFAULT_TRIALS: usize = 2_000;
const TIMELINER_MC_DEFAULT_SPREAD: f64 = 0.20;

/// Active Civil engineering production sheet inside [`StudioView::CivilSheet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CivilSheetMode {
    /// Road alignment Plan & Profile production sheet (`C-101`, default).
    #[default]
    PlanProfile,
    /// Sanitary sewerage Longitudinal Section (`C-201`).
    SewerLongSection,
    /// Manhole & Gravity Sewer Schedule (`C-202`).
    SewerSchedule,
}

impl CivilSheetMode {
    /// All supported civil sheets in segmented-switcher order.
    pub const ALL: [Self; 3] = [
        Self::PlanProfile,
        Self::SewerLongSection,
        Self::SewerSchedule,
    ];

    /// ISO drawing sheet number (`"C-101"`, `"C-201"`, `"C-202"`).
    #[must_use]
    pub const fn sheet_code(self) -> &'static str {
        match self {
            Self::PlanProfile => "C-101",
            Self::SewerLongSection => "C-201",
            Self::SewerSchedule => "C-202",
        }
    }

    /// Compact switcher display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PlanProfile => "C-101 Plan & Profile",
            Self::SewerLongSection => "C-201 Sewer L-Section",
            Self::SewerSchedule => "C-202 MH Schedule",
        }
    }

    /// Default file stem used when exporting this civil sheet.
    #[must_use]
    pub const fn export_stem(self) -> &'static str {
        match self {
            Self::PlanProfile => "aecr_civil_c101",
            Self::SewerLongSection => "aecr_civil_c201",
            Self::SewerSchedule => "aecr_civil_c202",
        }
    }
}

/// Active tab displayed in the left Studio Browser (`248px`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BrowserTab {
    /// Hierarchical Model Browser (`Level -> Category -> Element`).
    #[default]
    Model,
    /// Project views, drawing sheets, and schedules.
    Views,
    /// Searchable 54-family parametric component library with click-to-place.
    Library,
    /// Multi-discipline coordination: links, clashes, AI Spatial Diff, and CDE sync.
    Coord,
}

/// Active tab displayed in the right Property Inspector (`288px`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InspectorTab {
    /// Element physical properties, geometry, and reinforcement specification.
    #[default]
    Properties,
    /// Structural analysis load case, D/C utilization badge, and factored member forces.
    Results,
    /// PIG graph identity metadata, Merkle hash, dependencies, and workset borrow/delete.
    Meta,
}

/// Active tab displayed in the collapsible bottom workbench drawer (`210px`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BottomDrawerTab {
    /// Structural FEA member diagrams (BMD/SFD) for the active load case.
    AnalysisResults,
    /// IEC 60617 Single-Line Diagram for the 415 V electrical distribution network.
    ElectricalSld,
    /// Active multi-discipline clash list and quick status review.
    Clashes,
    /// Pending AI Spatial Diff staged proposal review.
    AiDiff,
    /// Immutable Command Bus transaction log.
    CommandLog,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewportOverlaySlot {
    Analysis,
    Rebar,
    Mep,
    Civil,
    Electrical,
    Thermal,
}

/// Active tab displayed in the workbench bottom dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DockTab {
    /// Deterministic 3-tier verification diagnostics and check status.
    #[default]
    Diagnostics,
    /// Staged AI Spatial Diff proposals with Accept/Reject/Commit controls.
    AiDiff,
    /// Live 5D Bill of Quantities (BOQ) compiled from PIG solids.
    CostBoq,
    /// ISO 19650 Common Data Environment workset locks and promotion gate.
    CdeSync,
    /// Immutable Command Bus transaction audit log.
    CommandLog,
}

/// Unrecovered `DRAFT_WAL` crash-recovery prompt surfaced when opening an `.aecr` store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRecoveryBanner {
    /// Path to the `.aecr` project store holding the `DRAFT_WAL` record.
    pub store_path: PathBuf,
    /// Committed graph revision upon which the in-flight draft was recorded.
    pub base_revision: u64,
    /// Unix epoch timestamp in milliseconds when the draft was written.
    pub saved_at_ms: u64,
    /// Whether the draft's base revision and Merkle root match the reopened store head.
    pub matches_head: bool,
    /// Raw JSON draft payload stored in `DRAFT_WAL`.
    pub payload_json: String,
    /// Concise human-readable summary shown in the recovery prompt.
    pub summary: String,
}

/// Active 3D viewport camera navigation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NavigationMode {
    /// CAD turntable orbit around a 3D pivot target.
    #[default]
    Orbit,
    /// First-person horizontal walk locked to active level elevation plus `1.65 m` eye height.
    Walk,
    /// Free 3D flight along the full camera basis (`forward`, `right`, `up`).
    Fly,
}

impl NavigationMode {
    /// All available camera navigation modes in HUD switcher order.
    pub const ALL: [Self; 3] = [Self::Orbit, Self::Walk, Self::Fly];

    /// Short display label for viewport HUD pills and status messages.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Orbit => "Orbit",
            Self::Walk => "Walk",
            Self::Fly => "Fly",
        }
    }
}

/// Appearance Profiler color and opacity override preset for 3D elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AppearanceProfile {
    /// Standard architectural material shading and mode defaults.
    #[default]
    Default,
    /// Color-code elements by engineering discipline (Structure, Architecture, MEP, Electrical, Civil).
    ByDiscipline,
    /// Color-code elements by floor level elevation band.
    ByLevel,
    /// Color-code elements by structural member role (Column, Beam, Slab, Core Wall, Foundation).
    ByStructuralRole,
    /// Dim non-clashing structural/architectural shells to ~18% opacity while highlighting clashes.
    ClashXRay,
}

impl AppearanceProfile {
    /// All appearance profiler presets in HUD selector order.
    pub const ALL: [Self; 5] = [
        Self::Default,
        Self::ByDiscipline,
        Self::ByLevel,
        Self::ByStructuralRole,
        Self::ClashXRay,
    ];

    /// Short display label for HUD selectors and command palette entries.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::ByDiscipline => "By Discipline",
            Self::ByLevel => "By Level",
            Self::ByStructuralRole => "By Role",
            Self::ClashXRay => "Clash X-Ray",
        }
    }
}

/// Custom per-category RGBA override rule evaluated by the Appearance Profiler.
#[derive(Debug, Clone, PartialEq)]
pub struct AppearanceRule {
    /// Case-insensitive category or element-name matcher (e.g. `"column"`, `"beam"`, `"slab"`).
    pub match_category: String,
    /// Linear RGBA override `[r, g, b, a]` in `0.0..=1.0`.
    pub rgba: [f32; 4],
}

/// Exact 3D point-to-point distance breakdown in millimeters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasureResult {
    /// Signed X delta (`end.x - start.x`) in millimeters.
    pub dx_mm: f64,
    /// Signed Y delta (`end.y - start.y`) in millimeters.
    pub dy_mm: f64,
    /// Signed Z delta (`end.z - start.z`) in millimeters.
    pub dz_mm: f64,
    /// Euclidean 3D distance in millimeters.
    pub dist_mm: f64,
}

/// Interactive 3D point-to-point measurement tool state.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MeasureState {
    /// Whether the 3D point-to-point measure tool is currently active.
    pub active: bool,
    /// First picked 3D world point `[x, y, z]` in meters.
    pub start_m: Option<[f64; 3]>,
    /// Second picked 3D world point `[x, y, z]` in meters.
    pub end_m: Option<[f64; 3]>,
}

impl MeasureState {
    /// Computes the exact [`MeasureResult`] in millimeters when both endpoints are set.
    #[must_use]
    pub fn result(&self) -> Option<MeasureResult> {
        let s = self.start_m?;
        let e = self.end_m?;
        let dx_mm = (e[0] - s[0]) * 1000.0;
        let dy_mm = (e[1] - s[1]) * 1000.0;
        let dz_mm = (e[2] - s[2]) * 1000.0;
        let dist_mm = dx_mm.hypot(dy_mm).hypot(dz_mm);
        Some(MeasureResult {
            dx_mm,
            dy_mm,
            dz_mm,
            dist_mm,
        })
    }

    /// Formats a compact floating readout string (`L = 6,000 mm · ΔX 6,000 · ΔY 0 · ΔZ 0`).
    #[must_use]
    pub fn format_readout(&self) -> Option<String> {
        let r = self.result()?;
        Some(format!(
            "L = {} mm · ΔX {} · ΔY {} · ΔZ {}",
            format_mm_thousands(r.dist_mm.round() as i64),
            format_mm_thousands(r.dx_mm.round() as i64),
            format_mm_thousands(r.dy_mm.round() as i64),
            format_mm_thousands(r.dz_mm.round() as i64),
        ))
    }
}

fn format_mm_thousands(value: i64) -> String {
    let neg = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Summary of the most recent cloud-to-model deviation heatmap evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct PointCloudDeviationVm {
    /// Total number of evaluated point-cloud samples.
    pub sample_count: usize,
    /// Number of samples within `±5 mm` tolerance (green).
    pub ok_count: usize,
    /// Number of samples within `(5 mm, 15 mm]` tolerance (amber).
    pub warn_count: usize,
    /// Number of samples exceeding `15 mm` tolerance (red).
    pub fail_count: usize,
    /// Root-mean-square deviation in millimeters.
    pub rms_mm: f64,
    /// 95th percentile absolute deviation in millimeters.
    pub p95_abs_mm: f64,
    /// Maximum absolute deviation in millimeters.
    pub max_abs_mm: f64,
}

/// Fine-grained reactive camera and section-box state provided as a dedicated Dioxus `Signal`.
///
/// Kept synchronized with [`AppState`] so high-frequency viewport orbit, pan, zoom, walk/fly, and
/// section-handle drags re-render only viewport consumers without invalidating the sidebar,
/// inspector, or schedule panels.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraSignalState {
    /// Active Z-up CAD orbit camera.
    pub camera: OrbitCamera,
    /// Active 3D viewport camera navigation mode (`Orbit`, `Walk`, `Fly`).
    pub navigation_mode: NavigationMode,
    /// Six-plane axis-aligned section clipping box.
    pub section_box: SectionBox,
    /// Whether section box clipping is currently applied.
    pub section_enabled: bool,
    /// Last known viewport dimensions `(width, height)` in logical CSS pixels.
    pub viewport_size: (u32, u32),
    /// Active HiDPI display scale factor (`1.0`, `1.25`, `1.5`, `2.0`, ...) tracked from window events.
    pub viewport_scale_factor: f64,
    /// `true` while an OS file drag-and-drop operation is hovering over the studio window.
    pub drop_zone_active: bool,
    /// Loaded RTE GPU point-cloud tiles ready for [`crate::gpu_compositor::PointCloudGpuRing`].
    pub point_cloud_tiles: Vec<Arc<PointCloudTilePayload>>,
    /// Monotonic counter incremented whenever streamed point-cloud tiles or colors change.
    pub point_cloud_revision: u64,
    /// Monotonic camera/section revision incremented on every camera or section-box update.
    pub camera_rev: u64,
}

impl CameraSignalState {
    /// Captures a [`CameraSignalState`] snapshot from `app`.
    #[must_use]
    pub fn from_app_state(app: &AppState) -> Self {
        Self {
            camera: app.camera,
            navigation_mode: app.navigation_mode,
            section_box: app.section_box,
            section_enabled: app.section_enabled,
            viewport_size: app.viewport_size,
            viewport_scale_factor: app.viewport_scale_factor,
            drop_zone_active: app.drop_zone_active,
            point_cloud_tiles: app.point_cloud_tiles.clone(),
            point_cloud_revision: app.point_cloud_revision,
            camera_rev: app.camera_revision,
        }
    }

    /// Synchronizes this signal state from `app`, returning `true` when any field changed.
    pub fn sync_from_app_state(&mut self, app: &AppState) -> bool {
        let next = Self::from_app_state(app);
        if *self != next {
            *self = next;
            true
        } else {
            false
        }
    }

    /// Writes this camera/section state back into `app` and bumps revisions when changed.
    pub fn apply_to_app_state(&self, app: &mut AppState) {
        let changed = app.camera != self.camera
            || app.navigation_mode != self.navigation_mode
            || app.section_box != self.section_box
            || app.section_enabled != self.section_enabled
            || app.viewport_size != self.viewport_size;
        app.camera = self.camera;
        app.navigation_mode = self.navigation_mode;
        app.section_box = self.section_box;
        app.section_enabled = self.section_enabled;
        app.viewport_size = self.viewport_size;
        if changed {
            app.camera_revision = app.camera_revision.max(self.camera_rev).saturating_add(1);
            app.scene_revision = app.scene_revision.saturating_add(1);
            if app.point_cloud_stream.is_some() {
                let _ = app.refresh_point_cloud_frustum();
            }
            app.sync_active_view_to_engine();
        }
    }
}

/// Fine-grained reactive selection, hover, and active-tool state provided as a dedicated Dioxus
/// `Signal`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSignalState {
    /// Ordered list of currently selected PIG node identifiers (last entry is primary).
    pub selected_ids: Vec<NodeId>,
    /// Primary selected PIG node identifier, if any.
    pub primary_selected: Option<NodeId>,
    /// Currently hovered PIG node identifier under the viewport cursor, if any.
    pub hovered_id: Option<NodeId>,
    /// Currently active viewport authoring tool.
    pub active_tool: AuthoringTool,
    /// Whether an isolate/hide visibility filter is currently active (`visibility != All`).
    pub visibility_filtered: bool,
}

impl SelectionSignalState {
    /// Captures a [`SelectionSignalState`] snapshot from `app`.
    #[must_use]
    pub fn from_app_state(app: &AppState) -> Self {
        Self {
            selected_ids: app.selected_ids.clone(),
            primary_selected: app.primary_selected(),
            hovered_id: app.hovered_id,
            active_tool: app.authoring.active_tool,
            visibility_filtered: app.visibility != VisibilityMode::All,
        }
    }

    /// Synchronizes this signal state from `app`, returning `true` when any field changed.
    pub fn sync_from_app_state(&mut self, app: &AppState) -> bool {
        let next = Self::from_app_state(app);
        if *self != next {
            *self = next;
            true
        } else {
            false
        }
    }

    /// Writes this selection, hover, and active-tool state back into `app`.
    pub fn apply_to_app_state(&self, app: &mut AppState) {
        let sel_changed = app.selected_ids != self.selected_ids
            || app.hovered_id != self.hovered_id
            || app.authoring.active_tool != self.active_tool;
        app.selected_ids = self.selected_ids.clone();
        app.selected = self.selected_ids.iter().copied().collect();
        app.hovered_id = self.hovered_id;
        app.authoring.active_tool = self.active_tool;
        if sel_changed {
            app.recompute_overlay_states();
            app.overlay_revision = app.overlay_revision.saturating_add(1);
            app.scene_revision = app.scene_revision.saturating_add(1);
            app.sync_selection_to_engine();
        }
    }
}

/// Active 2D orthographic view mode rendered inside `PlanViewportPane` during multi-view split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OrthoViewMode {
    /// Horizontal level slice extracted at the active floor level.
    #[default]
    Plan,
    /// Vertical X–Z architectural/structural section cut through the building frame.
    SectionAA,
    /// Exterior North X–Z facade projection with grids and level elevation markers.
    NorthElevation,
    /// Zoomed 1:20 joint detail around the active selected element with exact mm dimensions.
    Callout,
}

impl OrthoViewMode {
    /// All supported orthographic 2D pane modes in segmented-switcher order.
    pub const ALL: [Self; 4] = [
        Self::Plan,
        Self::SectionAA,
        Self::NorthElevation,
        Self::Callout,
    ];

    /// Compact segmented-switcher label for the 2D pane header bar.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Plan => "Plan",
            Self::SectionAA => "Section A–A",
            Self::NorthElevation => "North Elev",
            Self::Callout => "Callout",
        }
    }

    /// Full pane title prefix for the active orthographic view mode.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Plan => "Level Plan",
            Self::SectionAA => "Section A–A",
            Self::NorthElevation => "North Elevation",
            Self::Callout => "Callout Detail",
        }
    }

    /// Drawing scale badge for the active orthographic view mode.
    #[must_use]
    pub const fn scale_label(self) -> &'static str {
        match self {
            Self::Plan | Self::SectionAA | Self::NorthElevation => "1:100",
            Self::Callout => "1:20",
        }
    }
}

/// Multi-discipline workset descriptor mapped to a representative PIG node in [`WorksetRegistry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorksetDescriptor {
    /// Human-readable workset name (e.g. `"Structural Frame"`).
    pub name: String,
    /// Discipline tag (e.g. `"Structural"`, `"MEP"`, `"Architecture"`).
    pub discipline: String,
    /// Representative PIG node tracked in [`AppState::workset_registry`].
    pub node_id: NodeId,
    /// Representative element label shown in the worksharing table.
    pub element_label: String,
}

/// Resolution choice applied to a branch merge conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictResolution {
    /// Retain the local branch node state and discard the incoming remote edit.
    KeepLocal,
    /// Accept the incoming remote branch node state and apply it to the local PIG graph.
    AcceptRemote,
}

/// Deterministic 3D branch merge conflict detected via `aecr_sync::apply_delta`.
#[derive(Debug, Clone, PartialEq)]
pub struct WorksharingConflict {
    /// Underlying `aecr-sync` Merkle conflict record (`node_id`, `local_hash`, `remote_hash`).
    pub entry: ConflictEntry,
    /// Human-readable element name (e.g. `"Column C-204"`).
    pub element_name: String,
    /// Conflicting engineering property summary (e.g. `"Cross-Section Dimensions"`).
    pub parameter_label: String,
    /// Local authoring actor identifier.
    pub local_actor: String,
    /// Formatted local branch value.
    pub local_value: String,
    /// Remote authoring actor identifier.
    pub remote_actor: String,
    /// Formatted remote branch value.
    pub remote_value: String,
    /// Remote `BoxSolid` dimensions in meters applied when `AcceptRemote` is chosen.
    pub remote_size_m: [f64; 3],
    /// Resolution outcome once the engineer resolves the conflict, or `None` while active.
    pub resolved: Option<ConflictResolution>,
}

/// Complete headless workbench state decoupled from display-server or GPU availability.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Single-authority headless BIM session engine shared across UI actions and `aecr-axp`.
    pub engine: Arc<BimSessionEngine>,
    /// Thread-safe in-process activity event bus for presence, SSE replay, and automation snapshots.
    pub activity_bus: Arc<ActivityBus>,
    /// Latest OS window geometry captured for physical UI-tree automation snapshots.
    pub automation_window_geometry: Arc<std::sync::Mutex<Option<WindowGeometry>>>,
    /// Last `BimSessionEngine::revision()` synchronized and built into CPU/GPU scene caches.
    pub rendered_revision: u64,
    /// Transactional Command Bus owning the Parametric Intent Graph and undo/redo stacks.
    pub bus: CommandBus,
    /// Registry of pinned PIG nodes protected from in-place CAD modification.
    pub pin_registry: PinRegistry,
    /// Parametric family catalog pre-populated with the 54 production starter families.
    pub family_catalog: FamilyCatalog,
    /// Active parametric family ID selected for [`AuthoringTool::PlaceFamily`].
    pub active_family_id: String,
    /// Active parametric family type ID selected for [`AuthoringTool::PlaceFamily`].
    pub active_family_type_id: String,
    /// Target reference level name used for family placement elevation (default `"Level 01"`).
    pub placement_level_name: String,
    /// Plan rotation angle in degrees (`0`, `90`, `180`, `270`) applied during family placement.
    pub placement_rotation_deg: u16,
    /// Vertical offset in millimeters relative to [`Self::placement_level_name`].
    pub placement_offset_mm: i32,
    /// Live parametric dimension overrides applied to newly placed [`AuthoringTool::PlaceFamily`] instances.
    pub family_param_overrides: BTreeMap<String, FamilyParamValue>,
    /// Live search query filtering the Left Browser `Library` tab.
    pub library_search_query: String,
    /// Optional BIM category filter for the Left Browser `Library` tab.
    pub library_category_filter: Option<FamilyCategory>,
    /// Multi-view registry managing plan, section, elevation, and 3D view definitions.
    pub view_registry: ViewRegistry,
    /// Project keynote database for sheet annotation legends and element keynote tags.
    pub keynote_db: KeynoteDatabase,
    /// Incremental B-Rep geometry cache synced with `bus.graph()`.
    pub cadr_cache: CadrGeometryCache,
    /// Stateful 3-tier verification tracker.
    pub verification: VerificationPipeline,
    /// Non-mutating AI Spatial Diff Staging session.
    pub diff_session: SpatialDiffSession,
    /// ISO 19650 Common Data Environment session, workset borrow locks, and promotion gate.
    pub cde: CdeSession,
    /// Live multi-discipline workset lease & borrow request registry (`aecr_sync::WorksetRegistry`).
    pub workset_registry: WorksetRegistry,
    /// Named multi-discipline worksets mapped to representative PIG nodes in [`Self::workset_registry`].
    pub workset_descriptors: Vec<WorksetDescriptor>,
    /// Active and resolved deterministic branch merge conflicts detected via `aecr_sync::apply_delta`.
    pub merge_conflicts: Vec<WorksharingConflict>,
    /// Live ephemeral peer presence frames keyed by remote [`ActorId`].
    pub peer_presences: BTreeMap<ActorId, PresenceFrame>,
    /// Currently active collaboration branch name (default `"main"`).
    pub active_branch: String,
    /// Known collaboration branch names in creation order (default `["main"]`).
    pub branches: Vec<String>,
    /// Stored `(base_bus, tip_bus)` CommandBus pairs keyed by branch name for 3-way Merkle merges.
    branch_buses: BTreeMap<String, (CommandBus, CommandBus)>,
    /// Count of offline sync outbox entries pending push to the remote server.
    pub outbox_pending_count: usize,
    /// Configured BCF 3.0 REST server base URL (empty when unconfigured).
    pub bcf_server_url: String,
    /// Configured BCF 3.0 REST project identifier (empty when unconfigured).
    pub bcf_project_id: String,
    /// Federated multi-discipline linked models transformed into host project coordinates.
    pub linked_models: Vec<LinkedModel>,
    /// Stateful 3D clash detection and revision-reconciliation session.
    pub clash_session: ClashSession,
    /// Currently selected / focused clash record identifier in [`Self::clash_session`].
    pub selected_clash_id: Option<String>,
    /// 4D/5D construction TimeLiner schedule with CPM precedence, costs, and BIM element links.
    pub timeliner: TimeLinerSchedule,
    /// Active 4D TimeLiner simulation day (`0.0..=project_duration_days`).
    pub timeliner_day: f64,
    /// Whether the 4D TimeLiner playback transport is currently playing.
    pub timeliner_playing: bool,
    /// Solved Critical Path Method (CPM) metrics for [`Self::timeliner`].
    pub timeliner_cpm: Option<CpmScheduleResult>,
    /// Sampled 5D cumulative planned cash-flow S-curve points for [`Self::timeliner`].
    pub timeliner_scurve: Vec<SCurvePoint>,
    /// Reported per-task execution progress and actual cost records for 4D/5D EVM.
    pub timeliner_progress: Vec<TaskProgressRecord>,
    /// Latest Earned Value Management snapshot evaluated at [`Self::timeliner_day`].
    pub timeliner_evm: Option<EvmSnapshot>,
    /// Latest deterministic Monte Carlo schedule risk simulation result.
    pub timeliner_mc: Option<MonteCarloResult>,
    /// Active chart tab in the right-hand card of [`StudioView::TimeLiner`].
    pub timeliner_chart_tab: TimeLinerChartTab,
    /// Live `aecr-civil` corridor sweep, pad grading, and gravity stormwater pipe network summary.
    pub civil_summary: Option<CivilSiteSummary>,
    /// Active global sanitary sewerage design code preset (`EN 752`, `Ten States`, `MSIG Vol. 3`).
    pub sewer_code_preset: SewerCodePreset,
    /// Live `aecr-civil::sewerage` gravity sewer and terminal SPS summary for [`Self::sewer_code_preset`].
    pub sewerage_summary: Option<CivilSewerageSummary>,
    /// Active parametric Visual Scripting DAG evaluated via [`aecr::script::ScriptEngine`].
    pub script_graph: ScriptGraph,
    /// Latest deterministic evaluation result for [`Self::script_graph`].
    pub script_eval: Option<ScriptEvalResult>,
    /// Active architectural lighting preset (`Daylight`, `Overcast`, or `GoldenHour`).
    pub lighting_preset: LightingPreset,
    /// Astronomical sun-path configuration and computed ENU sun direction vector.
    pub sun_path: SunPathState,
    /// Active Catmull-Rom walkthrough camera spline path for timeline preview and MP4 export.
    pub walkthrough_path: CameraPath,
    /// Chronological log of Sovereign AI MCP tool invocations and results.
    pub ai_log: Vec<AiLogEntry>,
    /// Active Sovereign AI (`blazr` / OpenAI-compatible) LLM configuration.
    pub llm_config: LlmConfig,
    /// Active cost rate book used for BOQ compilation and AI diff cost deltas.
    pub rate_book: RateBook,
    /// Active region code for cost scaling.
    pub region: RegionCode,
    /// Latest compiled 5D Bill of Quantities document.
    pub boq: Option<BoqDocument>,
    /// Active Z-up CAD orbit camera.
    pub camera: OrbitCamera,
    /// Active 3D viewport camera navigation mode (`Orbit`, `Walk`, `Fly`).
    pub navigation_mode: NavigationMode,
    /// Active Appearance Profiler color/opacity override preset.
    pub appearance_profile: AppearanceProfile,
    /// Custom per-category RGBA override rules evaluated by the Appearance Profiler.
    pub appearance_rules: Vec<AppearanceRule>,
    /// Interactive 3D point-to-point distance measurement state.
    pub measure: MeasureState,
    /// Active viewport shading/overlay mode.
    pub render_mode: RenderMode,
    /// Six-plane axis-aligned section clipping box.
    pub section_box: SectionBox,
    /// Whether section box clipping is currently applied to rendering and ray picking.
    pub section_enabled: bool,
    /// Currently selected PIG node identifiers (set view for `aecr-view` overlay evaluation).
    pub selected: BTreeSet<NodeId>,
    /// Ordered list of currently selected PIG node identifiers (last entry is the primary selection).
    pub selected_ids: Vec<NodeId>,
    /// Currently hovered PIG node identifier under the viewport cursor, if any.
    pub hovered_id: Option<NodeId>,
    /// Optional 2D DXF CAD tracing underlay rendered behind live plan elements.
    pub dxf_underlay: Option<DxfUnderlay>,
    /// Internal element clipboard storing PIG node IDs copied via `Ctrl/Cmd+C`.
    pub clipboard: Vec<NodeId>,
    /// Interactive click-to-draw authoring tool state, snap state, and measurement telemetry.
    pub authoring: AuthoringSession,
    /// Mid-command typed dimension input buffer for exact length/angle placement.
    pub typed_dim: TypedDimensionBuffer,
    /// CPU-side 12-bin SAH BVH for exact `f64` Möller-Trumbore ray picking.
    pub bvh: SceneBvh,
    /// Two-level SAH TLAS/BLAS acceleration structure for instanced `f64` ray picking.
    pub two_level_bvh: Option<TwoLevelBvh>,
    /// O(1) element isolate/hide visibility filter applied to picking and rendering.
    pub visibility: VisibilityMode,
    /// Tight world-space bounding box of the active scene in meters.
    pub world_bounds: Aabb3,
    /// Per-node resolved visual [`OverlayState`] matching `aecr-view` priority order.
    pub overlay_states: BTreeMap<NodeId, OverlayState>,
    /// Active discipline workspace role.
    pub workspace_role: WorkspaceRole,
    /// Latest Tier 2 multi-physics verification report, if executed.
    pub last_tier2_report: Option<Tier2Report>,
    /// Consolidated multiphysics audit report (seismic, pushover, foundations, annual energy,
    /// daylight autonomy, and room acoustics), if executed.
    pub multiphysics_report: Option<crate::multiphysics_detail::MultiphysicsAuditReport>,
    /// Active bottom dock tab.
    pub active_dock_tab: DockTab,
    /// Active UI color theme (`Dark` or `Light`).
    pub theme: ThemeMode,
    /// Active full-canvas AECR Studio view selected in the left navigation rail.
    pub studio_view: StudioView,
    /// Whether the `[Model | Analysis | Rebar | MEP | Civil]` FEA overlay mode is active in the viewport.
    pub analysis_overlay: bool,
    /// Whether live 3D [`aecr::rebar_cage::RebarCage3D`] reinforcement cages and X-ray concrete
    /// shells are displayed in the 3D viewport.
    pub show_rebar_cages: bool,
    /// Whether live 3D MEP ductwork, chilled water piping, and fire risers are displayed.
    pub show_mep_systems: bool,
    /// Whether live 3D civil TIN terrain, road corridor, and stormwater OSD pond are displayed.
    pub show_civil_site: bool,
    /// Whether live 3D electrical distribution switchgear, rising busbar, cable trays, and LED
    /// luminaires are displayed.
    pub show_electrical: bool,
    /// Whether live 3D thermal envelope OTTV/RTTV facade heat-gain shading is displayed.
    pub show_thermal_envelope: bool,
    /// Active structural analysis load combination label (default `"ULS 01"`).
    pub active_load_case: String,
    /// Active tab in the `248px` Left Browser (`Model | Views | Coord`).
    pub browser_tab: BrowserTab,
    /// Active tab in the `288px` Right Inspector (`Properties | Results | Meta`).
    pub inspector_tab: InspectorTab,
    /// Optional active tab in the collapsible `210px` Bottom Drawer (`None` = closed).
    pub bottom_drawer_tab: Option<BottomDrawerTab>,
    /// Whether orthogonal axis locking (`Axis Lock`) is enabled in the status bar.
    pub ortho_enabled: bool,
    /// Whether CAD object snapping (`Snaps`) is enabled in the status bar.
    pub snaps_enabled: bool,
    /// Per-category CAD object snap filter mask (including [`aecr_pig::SnapKind::PointCloud`]).
    pub snap_mask: SnapMask,
    /// Active global CAD display-unit system governing readouts and inspector inputs.
    pub display_unit_system: DisplayUnitSystem,
    /// Active engineering display units string (default `"mm"`).
    pub display_units: String,
    /// Active drawing/viewport reference scale label (default `"1:100"`).
    pub view_scale: String,
    /// Whether side-by-side multi-view split (`Level 02 Plan` + `3D Structure`) is active.
    pub multiview_split: bool,
    /// Active 2D orthographic view mode in the split pane (`Plan | Section A–A | North Elev | Callout`).
    pub ortho_view_mode: OrthoViewMode,
    /// Active 3D scope-box crop preset applied to the 2D Plan Sheet (`S-101`).
    pub plan_scope_box: PlanScopeBoxPreset,
    /// When `true`, clips 2D Plan Sheet annotations to the active scope-box crop polygon.
    pub plan_clip_annotations: bool,
    /// Active schedule view tab inside [`StudioView::Schedule`] (`Elements`, `Openings`, `Framing`).
    pub schedule_view_mode: ScheduleViewMode,
    /// Conditional formatting rules evaluated against [`ScheduleRowSpec`] cells.
    pub schedule_format_rules: Vec<ScheduleFormatRuleVm>,
    /// Whether conditional formatting badges are rendered inside [`StudioView::Schedule`].
    pub schedule_format_rules_enabled: bool,
    /// Active audit mode inside [`StudioView::CodeAudit`] (`PhysicsAndCode` or `IdsAudit`).
    pub code_audit_mode: CodeAuditMode,
    /// Cached result of the most recent buildingSMART IDS 1.0 audit run, if any.
    pub ids_audit: Option<IdsAuditState>,
    /// Category filter applied in the Door & Window vector thumbnail schedule.
    pub opening_category_filter: OpeningScheduleCategory,
    /// Active Civil production sheet (`C-101`, `C-201`, or `C-202`) inside [`StudioView::CivilSheet`].
    pub civil_sheet_mode: CivilSheetMode,
    /// Interactive 2D constraint-sketch & parametric family studio state.
    pub family_studio: FamilyStudioState,
    /// Parametric Meridian facade curtain wall specification edited by curtain-wall actions.
    pub demo_curtain_wall: CurtainWallSpec,
    /// Parametric Meridian main roof specification hosting validated skylights.
    pub demo_roof: RoofSpec,
    /// Cumulative horizontal glazed daylight area (`m²`) across all hosted roof skylights.
    pub skylight_daylight_total_m2: f64,
    /// Summary of the most recent civil grading-pad cut/fill balance run, if any.
    pub last_pad_balance_summary: Option<String>,
    /// Summary of the most recent ASCII DXF contour TIN import, if any.
    pub last_dxf_tin_summary: Option<String>,
    /// Whether the `Cmd+K` command palette modal overlay is currently open.
    pub command_palette_open: bool,
    /// Whether a text `<input>` or `<textarea>` control currently holds keyboard focus.
    pub text_input_focused: bool,
    /// Display title for the active project shown in the header container pill.
    pub project_title: String,
    /// Path to the currently open/saved `.aecr` project store, if any (`None` = untitled).
    pub active_project_path: Option<PathBuf>,
    /// Whether the project has uncommitted in-memory edits since the last save/open.
    pub project_dirty: bool,
    /// Pending `DRAFT_WAL` crash-recovery prompt detected on `.aecr` store open, if any.
    pub pending_draft_recovery: Option<DraftRecoveryBanner>,
    /// Human-readable status message shown in the status bar.
    pub status_message: String,
    /// Last known viewport dimensions `(width, height)` in logical CSS pixels.
    pub viewport_size: (u32, u32),
    /// Active HiDPI display scale factor (`1.0`, `1.25`, `1.5`, `2.0`, ...) tracked from window events.
    pub viewport_scale_factor: f64,
    /// `true` while an OS file drag-and-drop operation is hovering over the studio window.
    pub drop_zone_active: bool,
    /// Disk-backed out-of-core point-cloud streaming handle, when a `.las`/`.laz`/`.e57` scan is loaded.
    pub point_cloud_stream: Option<PointCloudStreamHandle>,
    /// Loaded RTE GPU point-cloud tiles ready for [`crate::gpu_compositor::PointCloudGpuRing`].
    pub point_cloud_tiles: Vec<Arc<PointCloudTilePayload>>,
    /// Monotonic counter incremented whenever streamed point-cloud tiles or colors change.
    pub point_cloud_revision: u64,
    /// Summary of the most recent cloud-to-model deviation heatmap evaluation, if run.
    pub point_cloud_deviation: Option<PointCloudDeviationVm>,
    /// Monotonic counter incremented only when PIG geometry, nodes, or transforms change.
    pub geometry_revision: u64,
    /// Monotonic counter incremented when selection, verification, clash, or diff overlays change.
    pub overlay_revision: u64,
    /// Monotonic counter incremented whenever the 3D scene or viewport parameters change.
    pub scene_revision: u64,
    /// Monotonic counter incremented whenever camera or section-box parameters change.
    pub camera_revision: u64,
    undo_depth: usize,
    redo_depth: usize,
    next_timestamp_ns: u64,
}

impl AppState {
    /// Constructs an initialized workbench populated with the deterministic 3-storey open RC frame
    /// demo model (`Meridian Office`: `Level 01..Roof`, Grids `1–4` × `A–C`, 36 RC columns, 21 RC
    /// beams, 4 slabs, and a back-left core shear wall bay).
    pub fn with_demo_scene() -> Result<Self, AppError> {
        let mut bus = CommandBus::new();
        let actor = ActorId::new("demo-init");

        let mut demo_nodes = vec![
            PigNode {
                id: NodeId(1),
                guid: ElementGuid::from_seed(b"meridian-level-01"),
                name: "Level 01 (0.0 m)".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::Level {
                    elevation_m: 0.0,
                    name: "Level 01".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(2),
                guid: ElementGuid::from_seed(b"meridian-level-02"),
                name: "Level 02 (+3.6 m)".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::Level {
                    elevation_m: 3.6,
                    name: "Level 02".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(3),
                guid: ElementGuid::from_seed(b"meridian-level-03"),
                name: "Level 03 (+7.2 m)".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::Level {
                    elevation_m: 7.2,
                    name: "Level 03".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(4),
                guid: ElementGuid::from_seed(b"meridian-level-roof"),
                name: "Roof (+10.8 m)".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::Level {
                    elevation_m: 10.8,
                    name: "Roof".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(5),
                guid: ElementGuid::from_seed(b"meridian-param-storey-h"),
                name: "Storey Height".to_owned(),
                kind: NodeKind::Parameter,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::ScalarParam {
                    value: 3.6,
                    unit: "m".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(6),
                guid: ElementGuid::from_seed(b"meridian-grid-1"),
                name: "Grid 1".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::GridAxis {
                    start: [0.0, -1.2],
                    end: [0.0, 13.2],
                    label: "1".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(7),
                guid: ElementGuid::from_seed(b"meridian-grid-2"),
                name: "Grid 2".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::GridAxis {
                    start: [6.0, -1.2],
                    end: [6.0, 13.2],
                    label: "2".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(8),
                guid: ElementGuid::from_seed(b"meridian-grid-3"),
                name: "Grid 3".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::GridAxis {
                    start: [12.0, -1.2],
                    end: [12.0, 13.2],
                    label: "3".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(9),
                guid: ElementGuid::from_seed(b"meridian-grid-4"),
                name: "Grid 4".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::GridAxis {
                    start: [18.0, -1.2],
                    end: [18.0, 13.2],
                    label: "4".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(10),
                guid: ElementGuid::from_seed(b"meridian-slab-l01"),
                name: "Level 01 Slab".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(1)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [-0.30, -0.30, 0.0],
                    size: [18.60, 12.60, 0.25],
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(11),
                guid: ElementGuid::from_seed(b"meridian-core-north"),
                name: "Core Shear Wall North".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(1), NodeId(5)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [0.0, 11.70, 0.25],
                    size: [6.0, 0.30, 10.55],
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(12),
                guid: ElementGuid::from_seed(b"meridian-core-west"),
                name: "Core Shear Wall West".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(1), NodeId(5)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [0.0, 6.0, 0.25],
                    size: [0.30, 5.70, 10.55],
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(13),
                guid: ElementGuid::from_seed(b"meridian-core-east"),
                name: "Core Shear Wall East".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(1), NodeId(5)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [5.70, 6.0, 0.25],
                    size: [0.30, 5.70, 10.55],
                },
                content_hash: ContentHash::ZERO,
            },
            // Default selected corner RC column on Level 02 (Grid 4 / A, front-right foreground).
            PigNode {
                id: NodeId(14),
                guid: ElementGuid::from_seed(b"meridian-col-c204"),
                name: "Column C-204".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(2), NodeId(5)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [17.80, -0.20, 3.82],
                    size: [0.40, 0.40, 3.38],
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(15),
                guid: ElementGuid::from_seed(b"meridian-slab-roof"),
                name: "Roof Slab".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(4)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [-0.25, -0.25, 10.80],
                    size: [18.50, 12.50, 0.22],
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(16),
                guid: ElementGuid::from_seed(b"meridian-slab-l02"),
                name: "Level 02 Slab".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(2)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [-0.25, -0.25, 3.60],
                    size: [18.50, 12.50, 0.22],
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(17),
                guid: ElementGuid::from_seed(b"meridian-slab-l03"),
                name: "Level 03 Slab".to_owned(),
                kind: NodeKind::SolidFeature,
                inputs: vec![NodeId(3)],
                anchors: Vec::new(),
                payload: NodePayload::BoxSolid {
                    origin: [-0.25, -0.25, 7.20],
                    size: [18.50, 12.50, 0.22],
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(18),
                guid: ElementGuid::from_seed(b"meridian-grid-a"),
                name: "Grid A".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::GridAxis {
                    start: [-1.2, 0.0],
                    end: [19.2, 0.0],
                    label: "A".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(19),
                guid: ElementGuid::from_seed(b"meridian-grid-b"),
                name: "Grid B".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::GridAxis {
                    start: [-1.2, 6.0],
                    end: [19.2, 6.0],
                    label: "B".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
            PigNode {
                id: NodeId(21),
                guid: ElementGuid::from_seed(b"meridian-grid-c"),
                name: "Grid C".to_owned(),
                kind: NodeKind::Datum,
                inputs: Vec::new(),
                anchors: Vec::new(),
                payload: NodePayload::GridAxis {
                    start: [-1.2, 12.0],
                    end: [19.2, 12.0],
                    label: "C".to_owned(),
                },
                content_hash: ContentHash::ZERO,
            },
        ];

        // 12 RC columns per storey (400 x 400 mm) across Grids 1..4 (X=0,6,12,18) x A..C (Y=0,6,12).
        let grid_x = [0.0_f64, 6.0, 12.0, 18.0];
        let grid_y = [0.0_f64, 6.0, 12.0];
        let storeys = [
            (1_u32, NodeId(1), 0.25_f64, 3.35_f64),
            (2_u32, NodeId(2), 3.82_f64, 3.38_f64),
            (3_u32, NodeId(3), 7.42_f64, 3.38_f64),
        ];
        let mut next_col_id = 30_u64;
        for (storey_no, level_id, z0, col_h) in storeys {
            let mut seq = 0_u32;
            for &gy in &grid_y {
                for &gx in &grid_x {
                    seq += 1;
                    let code = storey_no * 100 + seq;
                    // Column C-204 is already created at NodeId(14).
                    if code == 204 {
                        continue;
                    }
                    let id = NodeId(next_col_id);
                    next_col_id += 1;
                    let name = format!("Column C-{code}");
                    let seed = format!("meridian-col-c{code}");
                    demo_nodes.push(PigNode {
                        id,
                        guid: ElementGuid::from_seed(seed.as_bytes()),
                        name,
                        kind: NodeKind::SolidFeature,
                        inputs: vec![level_id, NodeId(5)],
                        anchors: Vec::new(),
                        payload: NodePayload::BoxSolid {
                            origin: [gx - 0.20, gy - 0.20, z0],
                            size: [0.40, 0.40, col_h],
                        },
                        content_hash: ContentHash::ZERO,
                    });
                }
            }
        }

        // Perimeter & interior RC beams (300 x 550 mm) framing under Level 02, Level 03, and Roof.
        let beam_levels = [
            (2_u32, NodeId(2), 3.05_f64),
            (3_u32, NodeId(3), 6.65_f64),
            (4_u32, NodeId(4), 10.25_f64),
        ];
        let mut next_beam_id = 100_u64;
        for (lvl_no, level_id, z_bot) in beam_levels {
            let mut bseq = 0_u32;
            // Longitudinal beams along Grids A, B, C (X = 0..18).
            for &gy in &grid_y {
                bseq += 1;
                let code = lvl_no * 100 + bseq;
                let id = NodeId(next_beam_id);
                next_beam_id += 1;
                let seed = format!("meridian-beam-b{code}");
                demo_nodes.push(PigNode {
                    id,
                    guid: ElementGuid::from_seed(seed.as_bytes()),
                    name: format!("Beam B-{code}"),
                    kind: NodeKind::SolidFeature,
                    inputs: vec![level_id, NodeId(5)],
                    anchors: Vec::new(),
                    payload: NodePayload::BoxSolid {
                        origin: [0.0, gy - 0.15, z_bot],
                        size: [18.0, 0.30, 0.55],
                    },
                    content_hash: ContentHash::ZERO,
                });
            }
            // Transverse beams along Grids 1, 2, 3, 4 (Y = 0..12).
            for &gx in &grid_x {
                bseq += 1;
                let code = lvl_no * 100 + bseq;
                let id = NodeId(next_beam_id);
                next_beam_id += 1;
                let seed = format!("meridian-beam-b{code}");
                demo_nodes.push(PigNode {
                    id,
                    guid: ElementGuid::from_seed(seed.as_bytes()),
                    name: format!("Beam B-{code}"),
                    kind: NodeKind::SolidFeature,
                    inputs: vec![level_id, NodeId(5)],
                    anchors: Vec::new(),
                    payload: NodePayload::BoxSolid {
                        origin: [gx - 0.15, 0.0, z_bot],
                        size: [0.30, 12.0, 0.55],
                    },
                    content_hash: ContentHash::ZERO,
                });
            }
        }

        let batch: Vec<Command> = demo_nodes
            .into_iter()
            .map(|node| Command::UpsertNode { node })
            .collect();
        let _ = bus.apply_batch(actor, 1, batch)?;

        let rate_book = RateBook::builtin_pack(DEFAULT_RATE_PACK)?;
        let region = RegionCode::default_region();
        let rev = bus.graph().revision();
        let mut verification = init_verification_pipeline(rev);
        let _ = verification.record_result(
            CheckKind::AlgebraicCodeCheck,
            rev,
            rev,
            vec![Diagnostic {
                node: Some(NodeId(11)),
                code: "EC2-SHEAR-01".to_owned(),
                message: "Core Shear Wall North boundary element confinement requires check"
                    .to_owned(),
                severity: DiagnosticSeverity::Warning,
            }],
        );

        let mut diff_session = SpatialDiffSession::new();
        let _ = diff_session.stage_commands(
            "Add Level 02 East Transfer Wall".to_owned(),
            vec![Command::UpsertNode {
                node: PigNode {
                    id: NodeId(20),
                    guid: ElementGuid::from_seed(b"meridian-wall-east-ai"),
                    name: "East Transfer Wall (Proposed)".to_owned(),
                    kind: NodeKind::SolidFeature,
                    inputs: vec![NodeId(2), NodeId(5)],
                    anchors: Vec::new(),
                    payload: NodePayload::BoxSolid {
                        origin: [17.75, 0.20, 3.82],
                        size: [0.25, 5.60, 3.38],
                    },
                    content_hash: ContentHash::ZERO,
                },
            }],
            &bus,
            Some(&rate_book),
            Some(&region),
        )?;

        let mut state = Self::build_from_bus(
            bus,
            rate_book,
            region,
            verification,
            diff_session,
            "Ready — Meridian Office 3-storey RC frame loaded",
        )?;
        state.init_demo_federation()?;
        state.init_demo_timeliner();
        state.init_demo_worksharing();
        state.project_title = "Meridian Office".to_owned();
        state.project_dirty = false;
        state.select_node(Some(NodeId(14)));
        state.status_message = "Ready — Meridian Office loaded (Column C-204 selected)".to_owned();
        state.sync_to_engine();
        state.rendered_revision = state.engine.revision();
        Ok(state)
    }

    /// Constructs a blank metric project with a single `Level 01 (0.0 m)` datum and clean
    /// untitled save metadata.
    pub fn new_blank_project() -> Result<Self, AppError> {
        let mut bus = CommandBus::new();
        let actor = ActorId::new("project-init");
        let level_node = PigNode {
            id: NodeId(1),
            guid: ElementGuid::from_seed(b"blank-metric-level-01"),
            name: "Level 01 (0.0 m)".to_owned(),
            kind: NodeKind::Datum,
            inputs: Vec::new(),
            anchors: Vec::new(),
            payload: NodePayload::Level {
                elevation_m: 0.0,
                name: "Level 01".to_owned(),
            },
            content_hash: ContentHash::ZERO,
        };
        let _ = bus.apply(actor, 1, Command::UpsertNode { node: level_node })?;
        let mut state = Self::from_bus(bus, "New blank metric project (Level 01 · 0.0 m)")?;
        state.project_title = "Untitled (Metric)".to_owned();
        state.active_project_path = None;
        state.project_dirty = false;
        state.undo_depth = 0;
        state.redo_depth = 0;
        state.sync_to_engine();
        state.rendered_revision = state.engine.revision();
        Ok(state)
    }

    /// Alias for [`Self::new_blank_project`].
    pub fn new_blank() -> Result<Self, AppError> {
        Self::new_blank_project()
    }

    /// Constructs the enriched multi-element architectural/structural pavilion demo scene with
    /// slabs, perimeter walls, structural columns, primary roof beam, entrance plinth, and a
    /// staged AI Spatial Diff proposal.
    pub fn with_rich_demo_scene() -> Result<Self, AppError> {
        Self::with_demo_scene()
    }

    /// Reconstructs a live [`AppState`] from an existing [`CommandBus`] (for example after loading
    /// a persisted `.aecr` store), rebuilding CPU BVH, BOQ, and Tier 1 verification state.
    pub fn from_bus(bus: CommandBus, status_message: impl Into<String>) -> Result<Self, AppError> {
        let rate_book = RateBook::builtin_pack(DEFAULT_RATE_PACK)?;
        let region = RegionCode::default_region();
        let rev = bus.graph().revision();
        let mut verification = init_verification_pipeline(rev);
        let _ = verification.record_result(CheckKind::AlgebraicCodeCheck, rev, rev, Vec::new());

        Self::build_from_bus(
            bus,
            rate_book,
            region,
            verification,
            SpatialDiffSession::new(),
            status_message,
        )
    }

    fn build_from_bus(
        bus: CommandBus,
        rate_book: RateBook,
        region: RegionCode,
        verification: VerificationPipeline,
        diff_session: SpatialDiffSession,
        status_message: impl Into<String>,
    ) -> Result<Self, AppError> {
        let next_ts = bus
            .history()
            .last()
            .map_or(1, |rec| rec.timestamp_utc_ns.saturating_add(1));
        let initial_undo_depth = if bus.can_undo() {
            bus.history().len().max(1)
        } else {
            0
        };
        let initial_redo_depth = usize::from(bus.can_redo());

        let camera = OrbitCamera::new(
            [9.0, 6.0, 5.4],
            -0.68,
            0.36,
            28.0,
            ProjectionMode::Perspective {
                fov_y_rad: FRAC_PI_4,
            },
        )?;

        let cde = CdeSession::new_default(bus.graph().revision(), bus.graph().root_hash())?;
        let script_graph = default_parametric_bay_script();
        let script_eval = ScriptEngine::evaluate(&script_graph).ok();
        let civil_summary = meridian_civil_site().ok().map(|s| s.summary());
        let sewerage_summary = compute_meridian_sewerage_summary(SewerCodePreset::En752).ok();

        let mut initial_world = BimWorld::blank("Untitled");
        initial_world.bus = bus.clone();
        initial_world.rate_book = rate_book.clone();
        initial_world.region = region.clone();
        initial_world.verification = verification.clone();
        initial_world.diff_session = diff_session.clone();
        initial_world.civil_summary = civil_summary.clone();
        initial_world.sewerage_summary = sewerage_summary.clone();
        let engine = Arc::new(BimSessionEngine::from_world(initial_world));
        let activity_bus = Arc::new(ActivityBus::new());
        let automation_window_geometry = Arc::new(std::sync::Mutex::new(None));
        let initial_engine_rev = engine.revision();

        let mut state = Self {
            engine,
            activity_bus,
            automation_window_geometry,
            rendered_revision: initial_engine_rev,
            bus,
            pin_registry: PinRegistry::new(),
            family_catalog: FamilyCatalog::with_starter_library(),
            active_family_id: "furn-plaza-bench".to_owned(),
            active_family_type_id: "2200-backless".to_owned(),
            placement_level_name: "Level 01".to_owned(),
            placement_rotation_deg: 0,
            placement_offset_mm: 0,
            family_param_overrides: BTreeMap::new(),
            library_search_query: String::new(),
            library_category_filter: None,
            view_registry: ViewRegistry::new(),
            keynote_db: KeynoteDatabase::new(),
            cadr_cache: CadrGeometryCache::new(),
            verification,
            diff_session,
            cde,
            workset_registry: WorksetRegistry::new(),
            workset_descriptors: Vec::new(),
            merge_conflicts: Vec::new(),
            peer_presences: BTreeMap::new(),
            active_branch: "main".to_owned(),
            branches: vec!["main".to_owned()],
            branch_buses: BTreeMap::new(),
            outbox_pending_count: 0,
            bcf_server_url: String::new(),
            bcf_project_id: String::new(),
            linked_models: Vec::new(),
            clash_session: ClashSession::new(),
            selected_clash_id: None,
            timeliner: TimeLinerSchedule::new("Construction Program"),
            timeliner_day: 54.0,
            timeliner_playing: false,
            timeliner_cpm: None,
            timeliner_scurve: Vec::new(),
            timeliner_progress: Vec::new(),
            timeliner_evm: None,
            timeliner_mc: None,
            timeliner_chart_tab: TimeLinerChartTab::SCurve,
            civil_summary,
            sewer_code_preset: SewerCodePreset::En752,
            sewerage_summary,
            script_graph,
            script_eval,
            lighting_preset: LightingPreset::Daylight,
            sun_path: SunPathState::default(),
            walkthrough_path: crate::walkthrough::default_pavilion_camera_path(),
            ai_log: Vec::new(),
            llm_config: LlmConfig::from_env(),
            rate_book,
            region,
            boq: None,
            camera,
            navigation_mode: NavigationMode::Orbit,
            appearance_profile: AppearanceProfile::Default,
            appearance_rules: Vec::new(),
            measure: MeasureState::default(),
            render_mode: RenderMode::PbrLite,
            section_box: SectionBox::unbounded(),
            section_enabled: false,
            selected: BTreeSet::new(),
            selected_ids: Vec::new(),
            hovered_id: None,
            dxf_underlay: None,
            clipboard: Vec::new(),
            authoring: AuthoringSession::default(),
            typed_dim: TypedDimensionBuffer::default(),
            bvh: SceneBvh::build(Vec::new()),
            two_level_bvh: None,
            visibility: VisibilityMode::All,
            world_bounds: Aabb3::empty(),
            overlay_states: BTreeMap::new(),
            workspace_role: WorkspaceRole::Structure,
            last_tier2_report: None,
            multiphysics_report: None,
            active_dock_tab: DockTab::Diagnostics,
            theme: ThemeMode::Dark,
            studio_view: StudioView::Model3D,
            analysis_overlay: false,
            show_rebar_cages: false,
            show_mep_systems: false,
            show_civil_site: false,
            show_electrical: false,
            show_thermal_envelope: false,
            active_load_case: "ULS 01".to_owned(),
            browser_tab: BrowserTab::Model,
            inspector_tab: InspectorTab::Properties,
            bottom_drawer_tab: None,
            ortho_enabled: true,
            snaps_enabled: true,
            snap_mask: SnapMask::all(),
            display_unit_system: DisplayUnitSystem::Mm,
            display_units: "mm".to_owned(),
            view_scale: "1:100".to_owned(),
            multiview_split: false,
            ortho_view_mode: OrthoViewMode::Plan,
            plan_scope_box: PlanScopeBoxPreset::None,
            plan_clip_annotations: false,
            schedule_view_mode: ScheduleViewMode::Elements,
            schedule_format_rules: default_schedule_format_rules(),
            schedule_format_rules_enabled: true,
            code_audit_mode: CodeAuditMode::PhysicsAndCode,
            ids_audit: None,
            opening_category_filter: OpeningScheduleCategory::All,
            civil_sheet_mode: CivilSheetMode::PlanProfile,
            family_studio: FamilyStudioState::seeded_bracket_window(),
            demo_curtain_wall: default_demo_curtain_wall(),
            demo_roof: default_demo_roof(),
            skylight_daylight_total_m2: 0.0,
            last_pad_balance_summary: None,
            last_dxf_tin_summary: None,
            command_palette_open: false,
            text_input_focused: false,
            project_title: "Untitled".to_owned(),
            active_project_path: None,
            project_dirty: false,
            pending_draft_recovery: None,
            status_message: status_message.into(),
            viewport_size: (DEFAULT_VIEWPORT_W, DEFAULT_VIEWPORT_H),
            viewport_scale_factor: 1.0,
            drop_zone_active: false,
            point_cloud_stream: None,
            point_cloud_tiles: Vec::new(),
            point_cloud_revision: 0,
            point_cloud_deviation: None,
            geometry_revision: 1,
            overlay_revision: 1,
            scene_revision: 1,
            camera_revision: 1,
            undo_depth: initial_undo_depth,
            redo_depth: initial_redo_depth,
            next_timestamp_ns: next_ts,
        };
        state.rebuild_cpu_scene()?;
        if !state.world_bounds.is_empty() {
            state.section_box = SectionBox::from_aabb(state.world_bounds)?;
            state.fit_view()?;
        }
        state.sync_to_engine();
        state.rendered_revision = state.engine.revision();
        Ok(state)
    }

    /// Switches the active [`WorkspaceRole`], updating default dock focus and status telemetry.
    pub fn set_workspace_role(&mut self, role: WorkspaceRole) {
        self.workspace_role = role;
        self.active_dock_tab = role.default_dock_tab();
        self.status_message = format!("Workspace role: {}", role.label());
        self.bump_scene_revision();
    }

    /// Switches the active 2D orthographic view mode in the split viewport pane.
    pub fn set_ortho_view_mode(&mut self, mode: OrthoViewMode) {
        self.ortho_view_mode = mode;
        self.status_message = format!("2D orthographic pane: {}", mode.title());
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
    }

    /// Sets the active 2D Plan Sheet [`PlanScopeBoxPreset`] crop region.
    pub fn set_plan_scope_box(&mut self, preset: PlanScopeBoxPreset) {
        self.plan_scope_box = preset;
        self.status_message = format!("2D Plan scope box: {}", preset.label());
        self.overlay_revision = self.overlay_revision.saturating_add(1);
    }

    /// Toggles annotation clipping against the active 2D Plan Sheet scope box.
    pub fn set_plan_clip_annotations(&mut self, clip: bool) {
        self.plan_clip_annotations = clip;
        self.status_message = if clip {
            "2D Plan scope box: clip annotations enabled".to_owned()
        } else {
            "2D Plan scope box: keep annotations outside crop".to_owned()
        };
        self.overlay_revision = self.overlay_revision.saturating_add(1);
    }

    /// Switches the active [`ScheduleViewMode`] (`Elements`, `Openings`, `Framing`).
    pub fn set_schedule_view_mode(&mut self, mode: ScheduleViewMode) {
        self.schedule_view_mode = mode;
        self.status_message = format!("Schedule view: {}", mode.label());
    }

    /// Sets the [`OpeningScheduleCategory`] filter for the Door & Window thumbnail schedule.
    pub fn set_opening_category_filter(&mut self, category: OpeningScheduleCategory) {
        self.opening_category_filter = category;
    }

    /// Switches the active [`CivilSheetMode`] (`C-101`, `C-201`, `C-202`).
    pub fn set_civil_sheet_mode(&mut self, mode: CivilSheetMode) {
        self.civil_sheet_mode = mode;
        self.status_message = format!("Civil sheet: {}", mode.label());
    }

    /// Seeds realistic multi-discipline worksets, an active borrow request, and a deterministic
    /// branch merge conflict via `aecr_sync::{WorksetRegistry, export_delta, apply_delta}`.
    fn init_demo_worksharing(&mut self) {
        let mut registry = WorksetRegistry::new();
        let ali = ActorId::new("ali@struct");
        let sara = ActorId::new("sara@mep");

        let _ = registry.acquire(NodeId(14), ali.clone(), 1_733_500_000_000_000_000);
        let _ = registry.acquire(NodeId(11), sara, 1_733_500_060_000_000_000);
        let _ = registry.request_borrow(
            self.cde.actor.clone(),
            NodeId(14),
            1_733_500_120_000,
            "Resize Column C-204 section 450×450 → 500×500 mm for EC2 axial check",
        );

        self.workset_registry = registry;
        self.workset_descriptors = vec![
            WorksetDescriptor {
                name: "Structural Frame".to_owned(),
                discipline: "Structural".to_owned(),
                node_id: NodeId(14),
                element_label: "Column C-204 (#14)".to_owned(),
            },
            WorksetDescriptor {
                name: "MEP Risers".to_owned(),
                discipline: "MEP".to_owned(),
                node_id: NodeId(11),
                element_label: "Core Riser Wall North (#11)".to_owned(),
            },
            WorksetDescriptor {
                name: "Architectural Core".to_owned(),
                discipline: "Architecture".to_owned(),
                node_id: NodeId(16),
                element_label: "Level 02 Slab (#16)".to_owned(),
            },
        ];

        // Deterministically synthesize a 2-branch conflict on Column C-204 (NodeId(14)) using
        // real `aecr_sync::{export_delta, apply_delta}` over cloned CommandBus branches.
        let mut conflicts = Vec::new();
        if let Some(base_node) = self.bus.graph().get(NodeId(14)).cloned() {
            let base_root = self.bus.graph().root_hash();
            let mut local_branch = self.bus.clone();
            let mut remote_branch = self.bus.clone();

            let (local_origin, local_size) = match &base_node.payload {
                NodePayload::BoxSolid { origin, size } => (*origin, *size),
                _ => ([17.775, -0.225, 3.82], [0.45, 0.45, 3.38]),
            };
            let remote_size = [0.50, 0.50, local_size[2]];

            let mut local_node = base_node.clone();
            local_node.payload = NodePayload::BoxSolid {
                origin: local_origin,
                size: [local_size[0], local_size[1], local_size[2] + 0.02],
            };
            let mut remote_node = base_node;
            remote_node.payload = NodePayload::BoxSolid {
                origin: [
                    local_origin[0] - 0.025,
                    local_origin[1] - 0.025,
                    local_origin[2],
                ],
                size: remote_size,
            };

            let _ = local_branch.apply(
                self.cde.actor.clone(),
                1_733_500_180_000_000_000,
                Command::UpsertNode { node: local_node },
            );
            let _ = remote_branch.apply(
                ali,
                1_733_500_240_000_000_000,
                Command::UpsertNode { node: remote_node },
            );

            if let Ok(envelope) = export_delta(&remote_branch, base_root)
                && let Ok(SyncApplyOutcome::Conflicts {
                    conflicts: detected,
                    ..
                }) = apply_delta(&mut local_branch, &envelope)
                && let Some(entry) = detected.into_iter().next()
            {
                let lw_mm = (local_size[0] * 1000.0).round() as i64;
                let ld_mm = (local_size[1] * 1000.0).round() as i64;
                let rw_mm = (remote_size[0] * 1000.0).round() as i64;
                let rd_mm = (remote_size[1] * 1000.0).round() as i64;
                conflicts.push(WorksharingConflict {
                    entry,
                    element_name: "Column C-204".to_owned(),
                    parameter_label: "Cross-Section & Head Elevation".to_owned(),
                    local_actor: self.cde.actor.as_str().to_owned(),
                    local_value: format!("{lw_mm} × {ld_mm} mm · C40/50"),
                    remote_actor: "ali@struct".to_owned(),
                    remote_value: format!("{rw_mm} × {rd_mm} mm · C40/50"),
                    remote_size_m: remote_size,
                    resolved: None,
                });
            }
        }
        self.merge_conflicts = conflicts;
    }

    /// Enqueues a borrow request on `node_id` (or acquires directly if unleased) in [`Self::workset_registry`].
    pub fn request_workset_borrow(
        &mut self,
        node_id: NodeId,
        reason: &str,
    ) -> Result<String, AppError> {
        let ts_ns = self.alloc_timestamp();
        let ts_ms = ts_ns / 1_000_000;
        let actor = self.cde.actor.clone();
        if self.workset_registry.owner_of(node_id).is_none() {
            self.workset_registry
                .acquire(node_id, actor.clone(), ts_ns)?;
            let msg = format!(
                "Acquired workset lease on #{} for '{}'",
                node_id.get(),
                actor.as_str()
            );
            self.status_message.clone_from(&msg);
            self.recompute_overlay_states();
            self.overlay_revision = self.overlay_revision.saturating_add(1);
            self.scene_revision = self.scene_revision.saturating_add(1);
            return Ok(msg);
        }
        self.workset_registry
            .request_borrow(actor.clone(), node_id, ts_ms, reason)?;
        let msg = format!(
            "Queued borrow request on #{} by '{}'",
            node_id.get(),
            actor.as_str()
        );
        self.status_message.clone_from(&msg);
        self.recompute_overlay_states();
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        Ok(msg)
    }

    /// Grants a pending borrow request from `requester` on `node_id`, transferring the lease in
    /// [`Self::workset_registry`].
    pub fn grant_workset_borrow(
        &mut self,
        requester: &ActorId,
        node_id: NodeId,
    ) -> Result<String, AppError> {
        let ts_ns = self.alloc_timestamp();
        let granter = self
            .workset_registry
            .owner_of(node_id)
            .cloned()
            .unwrap_or_else(|| self.cde.actor.clone());
        self.workset_registry
            .grant_request(&granter, requester, node_id, ts_ns)?;
        let msg = format!(
            "Granted borrow on #{} to '{}' (from '{}')",
            node_id.get(),
            requester.as_str(),
            granter.as_str()
        );
        self.status_message.clone_from(&msg);
        self.recompute_overlay_states();
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        Ok(msg)
    }

    /// Denies and removes a pending borrow request matching `request_id` from
    /// [`Self::workset_registry`] while preserving all active leases and remaining requests.
    ///
    /// Matches `request_id` against canonical `"<requester>:<node_id>"`, UI key
    /// `"bq-<node_id>-<requester>"`, bare `"<node_id>"`, or `"<requester>"`.
    pub fn deny_borrow_request(&mut self, request_id: &str) -> Result<String, AppError> {
        let trimmed = request_id.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "borrow request_id must not be empty".to_owned(),
            ));
        }

        let Some(pos) = self
            .workset_registry
            .pending_requests()
            .iter()
            .position(|req| {
                let canonical = format!("{}:{}", req.requester.as_str(), req.node_id.get());
                let ui_key = format!("bq-{}-{}", req.node_id.get(), req.requester.as_str());
                trimmed == canonical
                    || trimmed == ui_key
                    || trimmed == req.node_id.get().to_string()
                    || trimmed == req.requester.as_str()
            })
        else {
            return Err(AppError::InvalidInput(format!(
                "no pending borrow request matching '{trimmed}'"
            )));
        };

        let removed = self.workset_registry.pending_requests()[pos].clone();
        let mut rebuilt = WorksetRegistry::new();
        for (&node_id, lease) in self.workset_registry.leases() {
            let _ = rebuilt.acquire(node_id, lease.owner.clone(), lease.acquired_utc_ns);
        }
        for (idx, req) in self.workset_registry.pending_requests().iter().enumerate() {
            if idx != pos {
                let _ = rebuilt.request_borrow(
                    req.requester.clone(),
                    req.node_id,
                    req.requested_at_ms,
                    req.reason.clone(),
                );
            }
        }
        self.workset_registry = rebuilt;

        let msg = format!(
            "Denied borrow request on #{} from '{}'",
            removed.node_id.get(),
            removed.requester.as_str()
        );
        self.status_message.clone_from(&msg);
        self.recompute_overlay_states();
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        Ok(msg)
    }

    /// Administratively force-relinquishes any active lease on `node_id` in [`Self::workset_registry`].
    pub fn force_relinquish_workset(
        &mut self,
        node_id: NodeId,
        reason: &str,
    ) -> Result<String, AppError> {
        let admin = ActorId::new("bim-admin");
        let evicted = self
            .workset_registry
            .admin_force_relinquish(&admin, node_id, reason)?;
        let msg = match evicted {
            Some(lease) => format!(
                "Force-relinquished #{} from '{}'",
                node_id.get(),
                lease.owner.as_str()
            ),
            None => format!("Workset #{} is already available", node_id.get()),
        };
        self.status_message.clone_from(&msg);
        self.recompute_overlay_states();
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        Ok(msg)
    }

    /// Applies a live [`SyncEvent`] received from an `aecr-sync` WebSocket or in-process stream,
    /// updating peer presence frames, workset borrow leases, conflict alerts, and 3D overlay tints.
    pub fn apply_sync_event(&mut self, event: SyncEvent) {
        match event {
            SyncEvent::Presence(frame) => {
                if frame.actor_id != self.cde.actor {
                    let should_update = self
                        .peer_presences
                        .get(&frame.actor_id)
                        .is_none_or(|existing| frame.seq >= existing.seq);
                    if should_update {
                        self.peer_presences.insert(frame.actor_id.clone(), frame);
                        self.overlay_revision = self.overlay_revision.saturating_add(1);
                        self.scene_revision = self.scene_revision.saturating_add(1);
                    }
                }
            }
            SyncEvent::WorksetAcquired {
                actor,
                nodes,
                timestamp_utc_ns,
            } => {
                let count = nodes.len();
                for node_id in nodes {
                    let _ = self
                        .workset_registry
                        .acquire(node_id, actor.clone(), timestamp_utc_ns);
                }
                self.status_message = format!(
                    "Peer '{}' acquired {count} workset lease(s)",
                    actor.as_str()
                );
                self.recompute_overlay_states();
                self.overlay_revision = self.overlay_revision.saturating_add(1);
                self.scene_revision = self.scene_revision.saturating_add(1);
            }
            SyncEvent::WorksetReleased { actor, nodes } => {
                let count = nodes.len();
                for node_id in nodes {
                    let _ = self.workset_registry.release(node_id, &actor);
                }
                self.status_message = format!(
                    "Peer '{}' released {count} workset lease(s)",
                    actor.as_str()
                );
                self.recompute_overlay_states();
                self.overlay_revision = self.overlay_revision.saturating_add(1);
                self.scene_revision = self.scene_revision.saturating_add(1);
            }
            SyncEvent::BorrowRequested {
                requester,
                node_id,
                requested_at_ms,
                reason,
            } => {
                let _ = self.workset_registry.request_borrow(
                    requester.clone(),
                    node_id,
                    requested_at_ms,
                    reason,
                );
                self.status_message = format!(
                    "Borrow requested on #{} by '{}'",
                    node_id.get(),
                    requester.as_str()
                );
                self.recompute_overlay_states();
                self.overlay_revision = self.overlay_revision.saturating_add(1);
                self.scene_revision = self.scene_revision.saturating_add(1);
            }
            SyncEvent::BorrowGranted {
                granter,
                requester,
                node_id,
                timestamp_utc_ns,
            } => {
                if self
                    .workset_registry
                    .grant_request(&granter, &requester, node_id, timestamp_utc_ns)
                    .is_err()
                {
                    let _ = self.workset_registry.admin_force_relinquish(
                        &granter,
                        node_id,
                        "remote borrow grant sync",
                    );
                    let _ =
                        self.workset_registry
                            .acquire(node_id, requester.clone(), timestamp_utc_ns);
                }
                self.status_message = format!(
                    "Borrow granted on #{} to '{}'",
                    node_id.get(),
                    requester.as_str()
                );
                self.recompute_overlay_states();
                self.overlay_revision = self.overlay_revision.saturating_add(1);
                self.scene_revision = self.scene_revision.saturating_add(1);
            }
            SyncEvent::WorksetForceRelinquished {
                admin,
                node_id,
                reason,
                ..
            } => {
                let effective_reason = if reason.trim().is_empty() {
                    "remote force relinquish"
                } else {
                    reason.as_str()
                };
                let _ =
                    self.workset_registry
                        .admin_force_relinquish(&admin, node_id, effective_reason);
                self.status_message = format!(
                    "Admin '{}' force-relinquished #{}",
                    admin.as_str(),
                    node_id.get()
                );
                self.recompute_overlay_states();
                self.overlay_revision = self.overlay_revision.saturating_add(1);
                self.scene_revision = self.scene_revision.saturating_add(1);
            }
            SyncEvent::DeltaApplied {
                actor,
                revision,
                root_hash,
                outcome,
            } => {
                if let SyncApplyOutcome::Conflicts { conflicts, .. } = &outcome {
                    self.record_conflict_entries(conflicts, actor.as_str(), "remote");
                }
                let short_hash: String = root_hash.chars().take(10).collect();
                let msg = format!(
                    "Synced rev {} from '{}' ({short_hash})",
                    revision.get(),
                    actor.as_str()
                );
                self.cde.last_sync_summary.clone_from(&msg);
                self.status_message = msg;
                self.recompute_overlay_states();
                self.overlay_revision = self.overlay_revision.saturating_add(1);
                self.scene_revision = self.scene_revision.saturating_add(1);
            }
            SyncEvent::ResyncRequired {
                revision,
                root_hash,
            } => {
                let msg = format!("Resync required at rev {} ({root_hash})", revision.get());
                self.cde.last_sync_summary.clone_from(&msg);
                self.status_message = msg;
                self.recompute_overlay_states();
                self.overlay_revision = self.overlay_revision.saturating_add(1);
            }
            SyncEvent::Welcome {
                revision,
                root_hash,
                cde_state,
            } => {
                let short_hash: String = root_hash.chars().take(10).collect();
                let msg = format!(
                    "Connected to sync room ({cde_state}, rev {}, {short_hash})",
                    revision.get()
                );
                self.cde.last_sync_summary.clone_from(&msg);
                self.status_message = msg;
            }
            SyncEvent::Negotiated {
                accepted_ram_budget_bytes,
                max_chunk_bytes,
                window_bytes,
            } => {
                self.cde.last_sync_summary = format!(
                    "Sync negotiated (budget {} MiB, chunk {} KiB, window {} KiB)",
                    accepted_ram_budget_bytes / (1024 * 1024),
                    max_chunk_bytes / 1024,
                    window_bytes / 1024
                );
            }
            SyncEvent::ContainerPromoted {
                actor,
                from_state,
                to_state,
                revision,
                ..
            } => {
                let msg = format!(
                    "Peer '{}' promoted CDE {from_state} -> {to_state} ({revision})",
                    actor.as_str()
                );
                self.cde.last_sync_summary.clone_from(&msg);
                self.status_message = msg;
            }
        }
    }

    /// Creates a new named collaboration branch forked from the active branch's current Command Bus.
    pub fn create_named_branch(&mut self, name: &str) -> Result<String, AppError> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
            return Err(AppError::InvalidInput(
                "branch name must be non-empty without whitespace".to_owned(),
            ));
        }
        if self.branches.iter().any(|b| b == trimmed) {
            return Err(AppError::InvalidInput(format!(
                "branch '{trimmed}' already exists"
            )));
        }

        let current_tip = self.bus.clone();
        self.branch_buses
            .entry(self.active_branch.clone())
            .and_modify(|(_, tip)| *tip = current_tip.clone())
            .or_insert_with(|| (current_tip.clone(), current_tip.clone()));
        self.branch_buses
            .insert(trimmed.to_owned(), (current_tip.clone(), current_tip));
        self.branches.push(trimmed.to_owned());

        let msg = format!("Created branch '{trimmed}' from '{}'", self.active_branch);
        self.status_message.clone_from(&msg);
        Ok(msg)
    }

    /// Switches the active workbench [`CommandBus`] to an existing named branch.
    pub fn switch_branch(&mut self, name: &str) -> Result<String, AppError> {
        let trimmed = name.trim();
        if !self.branches.iter().any(|b| b == trimmed) {
            return Err(AppError::InvalidInput(format!(
                "unknown branch '{trimmed}'"
            )));
        }
        if trimmed == self.active_branch {
            let msg = format!("Already on branch '{trimmed}'");
            self.status_message.clone_from(&msg);
            return Ok(msg);
        }

        let current_tip = self.bus.clone();
        self.branch_buses
            .entry(self.active_branch.clone())
            .and_modify(|(_, tip)| *tip = current_tip.clone())
            .or_insert_with(|| (current_tip.clone(), current_tip));

        let target_tip = self
            .branch_buses
            .get(trimmed)
            .map(|(_, tip)| tip.clone())
            .ok_or_else(|| {
                AppError::InvalidInput(format!("missing state for branch '{trimmed}'"))
            })?;

        self.bus = target_tip;
        self.active_branch = trimmed.to_owned();
        self.rebuild_cpu_scene()?;
        self.recompute_overlay_states();
        self.geometry_revision = self.geometry_revision.saturating_add(1);
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);

        let msg = format!("Switched to branch '{trimmed}'");
        self.status_message.clone_from(&msg);
        Ok(msg)
    }

    /// Runs a 3-way Merkle merge of `branch_name` into the active branch via
    /// [`aecr_sync::merge_three_way`], surfacing node-overlap and
    /// [`ConflictKind::ReferentialIntegrity`] conflicts into [`Self::merge_conflicts`].
    pub fn merge_branch_three_way(&mut self, branch_name: &str) -> Result<String, AppError> {
        let trimmed = branch_name.trim();
        if !self.branches.iter().any(|b| b == trimmed) {
            return Err(AppError::InvalidInput(format!(
                "unknown branch '{trimmed}'"
            )));
        }
        if trimmed == self.active_branch {
            return Err(AppError::InvalidInput(format!(
                "cannot merge branch '{trimmed}' into itself"
            )));
        }

        let (remote_base, remote_tip) =
            self.branch_buses.get(trimmed).cloned().ok_or_else(|| {
                AppError::InvalidInput(format!("missing state for branch '{trimmed}'"))
            })?;

        let merge_result = match merge_three_way(&remote_base, &self.bus, &remote_tip) {
            Ok(res) => res,
            Err(_) => {
                let active_base = self
                    .branch_buses
                    .get(&self.active_branch)
                    .map(|(base, _)| base.clone())
                    .ok_or_else(|| {
                        AppError::InvalidInput(format!(
                            "no common ancestor found between '{}' and '{trimmed}'",
                            self.active_branch
                        ))
                    })?;
                merge_three_way(&active_base, &self.bus, &remote_tip)?
            }
        };

        let conflict_count = merge_result.conflicts.len();
        let ri_count = merge_result
            .conflicts
            .iter()
            .filter(|c| matches!(c.kind, ConflictKind::ReferentialIntegrity { .. }))
            .count();

        self.bus = merge_result.merged_bus;
        let updated_tip = self.bus.clone();
        self.branch_buses
            .entry(self.active_branch.clone())
            .and_modify(|(_, tip)| *tip = updated_tip.clone())
            .or_insert_with(|| (remote_base, updated_tip));

        if !merge_result.conflicts.is_empty() {
            self.record_conflict_entries(&merge_result.conflicts, trimmed, trimmed);
        }

        self.rebuild_cpu_scene()?;
        self.recompute_overlay_states();
        self.geometry_revision = self.geometry_revision.saturating_add(1);
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);

        let msg = if conflict_count == 0 {
            format!(
                "Merged branch '{trimmed}' into '{}' cleanly",
                self.active_branch
            )
        } else {
            format!(
                "Merged branch '{trimmed}' into '{}' with {conflict_count} conflict(s) ({ri_count} RI)",
                self.active_branch
            )
        };
        self.status_message.clone_from(&msg);
        Ok(msg)
    }

    /// Configures the BCF 3.0 REST server base URL and project identifier.
    pub fn configure_bcf_server(
        &mut self,
        url: &str,
        project_id: &str,
    ) -> Result<String, AppError> {
        let normalized = crate::sync_http::normalize_base_url(url)?;
        let trimmed_project = project_id.trim();
        if trimmed_project.is_empty() {
            return Err(AppError::InvalidInput(
                "BCF project_id must not be empty".to_owned(),
            ));
        }
        self.bcf_server_url = normalized.to_owned();
        self.bcf_project_id = trimmed_project.to_owned();
        let msg = format!("BCF 3.0 REST target: {normalized} (project '{trimmed_project}')");
        self.status_message.clone_from(&msg);
        Ok(msg)
    }

    fn record_conflict_entries(
        &mut self,
        entries: &[ConflictEntry],
        remote_actor: &str,
        remote_branch_label: &str,
    ) {
        for entry in entries {
            let already_tracked = self.merge_conflicts.iter().any(|existing| {
                existing.resolved.is_none()
                    && existing.entry.node_id == entry.node_id
                    && existing.entry.kind == entry.kind
            });
            if already_tracked {
                continue;
            }
            let element_name = self
                .bus
                .graph()
                .get(entry.node_id)
                .map(|n| n.name.clone())
                .unwrap_or_else(|| format!("Node #{}", entry.node_id.get()));
            let (parameter_label, local_value, remote_value) = match &entry.kind {
                ConflictKind::ReferentialIntegrity {
                    detail,
                    referenced_id,
                } => (
                    "Referential Integrity".to_owned(),
                    detail.clone(),
                    referenced_id.map_or_else(
                        || "Dangling reference".to_owned(),
                        |id| format!("Missing host #{}", id.get()),
                    ),
                ),
                ConflictKind::NodeOverlap => (
                    "Branch Node Overlap".to_owned(),
                    format!("Branch '{}'", self.active_branch),
                    format!("Branch '{remote_branch_label}'"),
                ),
            };
            self.merge_conflicts.push(WorksharingConflict {
                entry: entry.clone(),
                element_name,
                parameter_label,
                local_actor: self.cde.actor.as_str().to_owned(),
                local_value,
                remote_actor: remote_actor.to_owned(),
                remote_value,
                remote_size_m: [0.45, 0.45, 3.0],
                resolved: None,
            });
        }
    }

    /// Resolves an active merge conflict on `node_id` using `KeepLocal` or `AcceptRemote`.
    pub fn resolve_merge_conflict(
        &mut self,
        node_id: NodeId,
        resolution: ConflictResolution,
    ) -> Result<String, AppError> {
        let Some(pos) = self
            .merge_conflicts
            .iter()
            .position(|c| c.entry.node_id == node_id)
        else {
            return Err(AppError::InvalidInput(format!(
                "no merge conflict for node #{}",
                node_id.get()
            )));
        };

        let remote_size = self.merge_conflicts[pos].remote_size_m;
        let elem_name = self.merge_conflicts[pos].element_name.clone();

        if resolution == ConflictResolution::AcceptRemote
            && let Some(mut node) = self.bus.graph().get(node_id).cloned()
            && let NodePayload::BoxSolid { origin, size } = node.payload
        {
            let dx = 0.5 * (remote_size[0] - size[0]);
            let dy = 0.5 * (remote_size[1] - size[1]);
            node.payload = NodePayload::BoxSolid {
                origin: [origin[0] - dx, origin[1] - dy, origin[2]],
                size: remote_size,
            };
            let ts = self.alloc_timestamp();
            let actor = self.cde.actor.clone();
            let _ = self.bus.apply(actor, ts, Command::UpsertNode { node })?;
            self.record_bus_commit(1);
            self.rebuild_cpu_scene()?;
        }

        self.merge_conflicts[pos].resolved = Some(resolution);
        let msg = match resolution {
            ConflictResolution::KeepLocal => {
                format!("Resolved merge conflict on {elem_name}: kept local branch")
            }
            ConflictResolution::AcceptRemote => {
                format!("Resolved merge conflict on {elem_name}: accepted remote branch")
            }
        };
        self.status_message.clone_from(&msg);
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        self.sync_to_engine();
        Ok(msg)
    }

    /// Selects `node_id`, switches to the 3D viewport, and frames the orbit camera on it.
    pub fn focus_node_in_3d(&mut self, node_id: NodeId) {
        self.select_node(Some(node_id));
        if let Some(node) = self.bus.graph().get(node_id) {
            let center = match &node.payload {
                NodePayload::BoxSolid { origin, size } => [
                    origin[0] + 0.5 * size[0],
                    origin[1] + 0.5 * size[1],
                    origin[2] + 0.5 * size[2],
                ],
                NodePayload::CylinderSolid {
                    origin,
                    axis,
                    height,
                    ..
                } => [
                    origin[0] + 0.5 * axis[0] * height,
                    origin[1] + 0.5 * axis[1] * height,
                    origin[2] + 0.5 * axis[2] * height,
                ],
                _ => self.camera.target,
            };
            self.camera.target = center;
            self.camera.distance = 8.5;
            self.status_message = format!("Focused {} (#{}) in 3D", node.name, node_id.get());
        }
        self.studio_view = StudioView::Model3D;
        self.camera_revision = self.camera_revision.saturating_add(1);
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
    }

    /// Toggles the active studio color theme between [`ThemeMode::Dark`] and [`ThemeMode::Light`].
    pub fn toggle_theme(&mut self) {
        let next = self.theme.toggled();
        self.set_theme(next);
    }

    /// Sets the active studio color theme and triggers a viewport repaint.
    pub fn set_theme(&mut self, theme: ThemeMode) {
        if self.theme != theme {
            self.theme = theme;
            self.status_message = format!("Theme: {}", theme.label());
            self.bump_scene_revision();
        }
    }

    /// Switches the active full-canvas [`StudioView`] in the AECR Studio shell.
    pub fn set_studio_view(&mut self, view: StudioView) {
        if self.studio_view != view {
            self.studio_view = view;
            self.text_input_focused = false;
            if view == StudioView::AiDiff {
                self.render_mode = RenderMode::DiffOverlay;
            } else if view == StudioView::ClashCoord
                && let Some(rec) = self.active_clash().cloned()
            {
                let target_dist = self.camera.distance.clamp(2.8, 4.2);
                let next_proj = match self.camera.projection {
                    ProjectionMode::Orthographic { half_height } => ProjectionMode::Orthographic {
                        half_height: half_height.clamp(0.9, 2.2),
                    },
                    other => other,
                };
                if let Ok(focused) = OrbitCamera::new(
                    rec.clash_point,
                    self.camera.yaw_rad,
                    self.camera.pitch_rad,
                    target_dist,
                    next_proj,
                ) {
                    self.camera = focused;
                }
            } else if view == StudioView::TimeLiner {
                if !self.world_bounds.is_empty() && self.camera.distance < 12.0 {
                    let _ = self.fit_view();
                }
                self.recompute_timeliner();
            }
            self.status_message = format!("View: {}", view.label());
            self.bump_scene_revision();
            self.sync_active_view_to_engine();
        }
    }

    /// Toggles the `Cmd+K` command palette modal visibility.
    pub fn toggle_command_palette(&mut self) {
        self.set_command_palette_open(!self.command_palette_open);
    }

    /// Explicitly opens or closes the `Cmd+K` command palette modal.
    pub fn set_command_palette_open(&mut self, open: bool) {
        self.command_palette_open = open;
        if !open {
            self.text_input_focused = false;
        }
    }

    /// Records whether a text `<input>` or `<textarea>` currently holds keyboard focus.
    pub fn set_text_input_focused(&mut self, focused: bool) {
        self.text_input_focused = focused;
    }

    /// Clears all mutually exclusive 3D viewport overlays and returns `true` if any changed.
    fn clear_all_viewport_overlays(&mut self) -> bool {
        let changed = self.analysis_overlay
            || self.show_rebar_cages
            || self.show_mep_systems
            || self.show_civil_site
            || self.show_electrical
            || self.show_thermal_envelope;
        self.analysis_overlay = false;
        self.show_rebar_cages = false;
        self.show_mep_systems = false;
        self.show_civil_site = false;
        self.show_electrical = false;
        self.show_thermal_envelope = false;
        changed
    }

    fn apply_viewport_overlay(
        &mut self,
        target: ViewportOverlaySlot,
        enabled: bool,
        active_msg: String,
    ) {
        let was_active = match target {
            ViewportOverlaySlot::Analysis => self.analysis_overlay,
            ViewportOverlaySlot::Rebar => self.show_rebar_cages,
            ViewportOverlaySlot::Mep => self.show_mep_systems,
            ViewportOverlaySlot::Civil => self.show_civil_site,
            ViewportOverlaySlot::Electrical => self.show_electrical,
            ViewportOverlaySlot::Thermal => self.show_thermal_envelope,
        };
        if enabled {
            let was_discipline_cam = self.show_civil_site
                || self.show_mep_systems
                || self.show_electrical
                || self.show_thermal_envelope;
            let mut changed = self.clear_all_viewport_overlays();
            match target {
                ViewportOverlaySlot::Analysis => {
                    changed |= !was_active;
                    self.analysis_overlay = true;
                }
                ViewportOverlaySlot::Rebar => {
                    changed |= !was_active;
                    self.show_rebar_cages = true;
                }
                ViewportOverlaySlot::Mep => {
                    changed |= !was_active;
                    self.show_mep_systems = true;
                    if !self.selected.is_empty() {
                        self.selected.clear();
                        self.selected_ids.clear();
                        self.recompute_overlay_states();
                        self.bump_overlay_revision();
                    }
                    if let Ok(cam) =
                        OrbitCamera::new([9.0, 6.0, 6.0], -0.68, 0.58, 31.5, self.camera.projection)
                    {
                        self.camera = cam;
                    }
                }
                ViewportOverlaySlot::Civil => {
                    changed |= !was_active;
                    self.show_civil_site = true;
                    if !self.selected.is_empty() {
                        self.selected.clear();
                        self.selected_ids.clear();
                        self.recompute_overlay_states();
                        self.bump_overlay_revision();
                    }
                    if let Ok(cam) = OrbitCamera::new(
                        [10.2, 3.8, 2.2],
                        -0.64,
                        0.44,
                        46.0,
                        self.camera.projection,
                    ) {
                        self.camera = cam;
                    }
                }
                ViewportOverlaySlot::Electrical => {
                    changed |= !was_active;
                    self.show_electrical = true;
                    if !self.selected.is_empty() {
                        self.selected.clear();
                        self.selected_ids.clear();
                        self.recompute_overlay_states();
                        self.bump_overlay_revision();
                    }
                    if let Ok(cam) =
                        OrbitCamera::new([9.0, 6.0, 5.8], -0.68, 0.56, 33.5, self.camera.projection)
                    {
                        self.camera = cam;
                    }
                }
                ViewportOverlaySlot::Thermal => {
                    changed |= !was_active;
                    self.show_thermal_envelope = true;
                    if !self.selected.is_empty() {
                        self.selected.clear();
                        self.selected_ids.clear();
                        self.recompute_overlay_states();
                        self.bump_overlay_revision();
                    }
                    if let Ok(cam) =
                        OrbitCamera::new([9.0, 6.0, 5.5], -0.68, 0.40, 29.5, self.camera.projection)
                    {
                        self.camera = cam;
                    }
                }
            }
            if was_discipline_cam
                && !matches!(
                    target,
                    ViewportOverlaySlot::Civil
                        | ViewportOverlaySlot::Mep
                        | ViewportOverlaySlot::Electrical
                        | ViewportOverlaySlot::Thermal
                )
                && let Ok(cam) =
                    OrbitCamera::new([9.0, 6.0, 5.4], -0.68, 0.36, 28.0, self.camera.projection)
            {
                self.camera = cam;
            }
            if changed {
                self.status_message = active_msg;
                self.bump_scene_revision();
            }
        } else if was_active {
            let was_discipline_cam = self.show_civil_site
                || self.show_mep_systems
                || self.show_electrical
                || self.show_thermal_envelope;
            self.clear_all_viewport_overlays();
            if was_discipline_cam
                && let Ok(cam) =
                    OrbitCamera::new([9.0, 6.0, 5.4], -0.68, 0.36, 28.0, self.camera.projection)
            {
                self.camera = cam;
            }
            self.status_message = "Model view active".to_owned();
            self.bump_scene_revision();
        }
    }

    /// Toggles the `[Model | Analysis | Rebar | MEP | Elec | Civil]` FEA overlay mode in the center viewport.
    pub fn set_analysis_overlay(&mut self, enabled: bool) {
        let msg = format!("Analysis overlay active ({})", self.active_load_case);
        self.apply_viewport_overlay(ViewportOverlaySlot::Analysis, enabled, msg);
    }

    /// Enables or disables live 3D [`aecr::rebar_cage::RebarCage3D`] reinforcement cage rendering.
    pub fn set_show_rebar_cages(&mut self, enabled: bool) {
        self.apply_viewport_overlay(
            ViewportOverlaySlot::Rebar,
            enabled,
            "Rebar cage mode active (BS 8666:2020 · c_nom = 40 mm)".to_owned(),
        );
    }

    /// Toggles live 3D [`aecr::rebar_cage::RebarCage3D`] reinforcement cage mode on or off.
    pub fn toggle_show_rebar_cages(&mut self) {
        let next = !self.show_rebar_cages;
        self.set_show_rebar_cages(next);
    }

    /// Enables or disables live 3D MEP ductwork, chilled water piping, and fire riser rendering.
    pub fn set_show_mep_systems(&mut self, enabled: bool) {
        self.apply_viewport_overlay(
            ViewportOverlaySlot::Mep,
            enabled,
            "MEP systems 3D active (AHU-01 · CHW-S/R · FIRE-R · mepr 0.2)".to_owned(),
        );
    }

    /// Toggles live 3D MEP ductwork and piping overlay mode on or off.
    pub fn toggle_show_mep_systems(&mut self) {
        let next = !self.show_mep_systems;
        self.set_show_mep_systems(next);
    }

    /// Enables or disables live 3D civil TIN terrain, road corridor, and OSD detention rendering.
    pub fn set_show_civil_site(&mut self, enabled: bool) {
        self.apply_viewport_overlay(
            ViewportOverlaySlot::Civil,
            enabled,
            "Civil site 3D active (TIN 0.5m · Road Corridor · OSD Pond)".to_owned(),
        );
    }

    /// Toggles live 3D civil site terrain and stormwater OSD overlay mode on or off.
    pub fn toggle_show_civil_site(&mut self) {
        let next = !self.show_civil_site;
        self.set_show_civil_site(next);
    }

    /// Enables or disables live 3D electrical distribution switchgear, rising busbar, cable
    /// trays, and LED luminaire rendering.
    pub fn set_show_electrical(&mut self, enabled: bool) {
        self.apply_viewport_overlay(
            ViewportOverlaySlot::Electrical,
            enabled,
            "Electrical 3D active (TX-01 · MSB-01 · BB-01 · 8 LEDs · electr 0.2)".to_owned(),
        );
    }

    /// Toggles live 3D electrical distribution overlay mode on or off.
    pub fn toggle_show_electrical(&mut self) {
        let next = !self.show_electrical;
        self.set_show_electrical(next);
    }

    /// Enables or disables live 3D thermal envelope OTTV/RTTV facade heat-gain shading.
    pub fn set_show_thermal_envelope(&mut self, enabled: bool) {
        self.apply_viewport_overlay(
            ViewportOverlaySlot::Thermal,
            enabled,
            "Thermal envelope 3D active (OTTV · RTTV · mepr 0.2)".to_owned(),
        );
    }

    /// Toggles live 3D thermal envelope OTTV/RTTV overlay mode on or off.
    pub fn toggle_show_thermal_envelope(&mut self) {
        let next = !self.show_thermal_envelope;
        self.set_show_thermal_envelope(next);
    }

    /// Switches the active Left Browser tab (`Model | Views | Library | Coord`).
    pub fn set_browser_tab(&mut self, tab: BrowserTab) {
        if self.browser_tab != tab {
            self.browser_tab = tab;
            self.text_input_focused = false;
        }
    }

    /// Updates the live search query in the Left Browser `Library` tab.
    pub fn set_library_search_query(&mut self, query: impl Into<String>) {
        self.library_search_query = query.into();
    }

    /// Updates the active category filter in the Left Browser `Library` tab.
    pub fn set_library_category_filter(&mut self, category: Option<FamilyCategory>) {
        self.library_category_filter = category;
    }

    /// Selects a parametric family and type from the 54-family library and activates
    /// [`AuthoringTool::PlaceFamily`] in the 3D viewport.
    pub fn select_library_family(&mut self, family_id: &str, type_id: &str) {
        let (resolved_type_id, family_name, type_label) =
            match self.family_catalog.family(family_id) {
                Some(def) => {
                    let picked_type = if !type_id.is_empty() && def.types.contains_key(type_id) {
                        def.types.get(type_id)
                    } else {
                        def.types.values().next()
                    };
                    match picked_type {
                        Some(ft) => (ft.type_id.clone(), def.name.clone(), ft.name.clone()),
                        None => (type_id.to_owned(), def.name.clone(), type_id.to_owned()),
                    }
                }
                None => (type_id.to_owned(), family_id.to_owned(), type_id.to_owned()),
            };

        self.active_family_id = family_id.to_owned();
        self.active_family_type_id = resolved_type_id;
        self.family_param_overrides.clear();
        self.authoring.active_tool = AuthoringTool::PlaceFamily;
        self.authoring.pending_start = None;
        self.authoring.preview_cursor = None;
        self.studio_view = StudioView::Model3D;
        self.status_message = format!("Place {family_name} ({type_label}) — click in 3D viewport");
        self.bump_overlay_revision_pub();
    }

    /// Resolves effective parameters for [`Self::active_family_id`] and
    /// [`Self::active_family_type_id`] merged with [`Self::family_param_overrides`].
    #[must_use]
    pub fn effective_active_family_params(&self) -> BTreeMap<String, FamilyParamValue> {
        let mut params = BTreeMap::new();
        if let Some(def) = self.family_catalog.family(&self.active_family_id) {
            for spec in &def.parameter_specs {
                params.insert(spec.name.clone(), spec.default_value.clone());
            }
            let active_type = def
                .types
                .get(&self.active_family_type_id)
                .or_else(|| def.types.values().next());
            if let Some(ft) = active_type {
                for (k, v) in &ft.parameters {
                    params.insert(k.clone(), v.clone());
                }
            }
        }
        for (k, v) in &self.family_param_overrides {
            params.insert(k.clone(), v.clone());
        }
        params
    }

    /// Sets a parametric length override in meters for the active [`AuthoringTool::PlaceFamily`]
    /// family and updates the live 3D placement ghost.
    pub fn set_family_length_param(&mut self, param_key: &str, value_m: f64) {
        if !value_m.is_finite() {
            return;
        }
        let clamped_mm = (value_m * 1000.0).round().clamp(50.0, 50_000.0);
        let normalized_m = clamped_mm * 0.001;
        self.family_param_overrides.insert(
            param_key.to_owned(),
            FamilyParamValue::LengthM(normalized_m),
        );
        self.status_message = format!(
            "{}: {} = {:.0} mm",
            self.active_family_id, param_key, clamped_mm
        );
        self.bump_overlay_revision_pub();
    }

    /// Steps parametric length `param_key` by `delta_m` meters for the active library family.
    pub fn adjust_family_length_param(&mut self, param_key: &str, delta_m: f64) {
        if !delta_m.is_finite() {
            return;
        }
        let params = self.effective_active_family_params();
        let current_m = params
            .get(param_key)
            .and_then(FamilyParamValue::as_length_m)
            .unwrap_or(1.0);
        self.set_family_length_param(param_key, current_m + delta_m);
    }

    /// Clones the currently active family type via [`FamilyCatalog::clone_type`], optionally
    /// evaluates a parametric formula (for example `"height_m * 0.5"` or `"width_m * 1.25"`) via
    /// [`FamilyCatalog::evaluate_type_formulas`], and activates the newly created type.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] if `new_name` is empty, the active family/type does not
    /// exist, or `aecr-pig` rejects the cloned type or formula.
    pub fn clone_active_family_type(
        &mut self,
        new_name: &str,
        width_formula: Option<&str>,
    ) -> Result<(String, BTreeMap<String, f64>), AppError> {
        let trimmed_name = new_name.trim();
        if trimmed_name.is_empty() {
            return Err(AppError::InvalidInput(
                "new family type name cannot be empty".to_owned(),
            ));
        }

        let family_id = self.active_family_id.clone();
        let (source_type_id, new_type_id, target_param) = {
            let Some(def) = self.family_catalog.family(&family_id) else {
                return Err(AppError::InvalidInput(format!(
                    "active family '{family_id}' not found"
                )));
            };
            let resolved_source = if def.types.contains_key(&self.active_family_type_id) {
                self.active_family_type_id.clone()
            } else if let Some(first) = def.types.keys().next() {
                first.clone()
            } else {
                return Err(AppError::InvalidInput(format!(
                    "active family '{family_id}' has no types to clone"
                )));
            };

            let mut base_slug: String = trimmed_name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect();
            while base_slug.contains("--") {
                base_slug = base_slug.replace("--", "-");
            }
            let base_slug = base_slug.trim_matches('-').to_owned();
            let base_slug = if base_slug.is_empty() {
                format!("{resolved_source}-copy")
            } else {
                base_slug
            };
            let mut candidate = base_slug.clone();
            let mut suffix = 2_usize;
            while def.types.contains_key(&candidate) {
                candidate = format!("{base_slug}-{suffix}");
                suffix += 1;
            }

            let target_param = if def.param_spec("width_m").is_some() {
                "width_m"
            } else if def.param_spec("length_m").is_some() {
                "length_m"
            } else {
                "width_m"
            };

            (resolved_source, candidate, target_param)
        };

        let overrides = self.family_param_overrides.clone();
        self.family_catalog
            .clone_type(
                &family_id,
                &source_type_id,
                &new_type_id,
                trimmed_name,
                overrides,
            )
            .map_err(|err| AppError::InvalidInput(format!("clone family type error: {err}")))?;

        let mut formulas = BTreeMap::new();
        if let Some(expr) = width_formula.map(str::trim).filter(|s| !s.is_empty()) {
            formulas.insert(target_param.to_owned(), expr.to_owned());
        }
        let evaluated = self
            .family_catalog
            .evaluate_type_formulas(&family_id, &new_type_id, &formulas)
            .map_err(|err| AppError::InvalidInput(format!("family formula error: {err}")))?;

        self.active_family_type_id = new_type_id.clone();
        self.family_param_overrides.clear();
        self.status_message = format!("Cloned family type '{trimmed_name}' ({new_type_id})");
        self.bump_overlay_revision_pub();
        Ok((new_type_id, evaluated))
    }

    /// Steps [`Self::placement_offset_mm`] by `delta_mm` millimeters.
    pub fn adjust_placement_offset_mm(&mut self, delta_mm: i32) {
        let next = self
            .placement_offset_mm
            .saturating_add(delta_mm)
            .clamp(-10_000, 20_000);
        self.set_placement_offset_mm(next);
    }

    /// Resolves `(family_id, category_slug, [dx_m, dy_m, dz_m])` for the active family using
    /// [`Self::effective_active_family_params`] for live 3D placement ghost rendering.
    #[must_use]
    pub fn active_family_ghost_spec(&self) -> Option<(String, String, [f32; 3])> {
        let def = self.family_catalog.family(&self.active_family_id)?;
        let effective = self.effective_active_family_params();
        let get_len = |k: &str| effective.get(k).and_then(FamilyParamValue::as_length_m);

        let dims = match def.category {
            FamilyCategory::Column => {
                if let Some(dia) = get_len("diameter_m") {
                    [dia, dia, get_len("height_m").unwrap_or(3.0)]
                } else {
                    let w = get_len("width_m").unwrap_or(0.4);
                    [
                        w,
                        get_len("depth_m").unwrap_or(w),
                        get_len("height_m").unwrap_or(3.0),
                    ]
                }
            }
            FamilyCategory::Wall => [
                get_len("length_m").unwrap_or(4.0),
                get_len("thickness_m").unwrap_or(0.2),
                get_len("height_m").unwrap_or(3.0),
            ],
            FamilyCategory::CurtainWall => [
                get_len("width_m").unwrap_or(1.5),
                get_len("thickness_m").unwrap_or(0.12),
                get_len("height_m").unwrap_or(3.2),
            ],
            FamilyCategory::Beam => [
                get_len("span_m").unwrap_or(6.0),
                get_len("width_m").unwrap_or(0.3),
                get_len("depth_m").unwrap_or(0.6),
            ],
            FamilyCategory::Slab => [
                get_len("length_m").unwrap_or(6.0),
                get_len("width_m").unwrap_or(6.0),
                get_len("thickness_m").unwrap_or(0.2),
            ],
            _ => [
                get_len("width_m")
                    .or_else(|| get_len("length_m"))
                    .unwrap_or(1.0),
                get_len("depth_m")
                    .or_else(|| get_len("thickness_m"))
                    .or_else(|| get_len("length_m"))
                    .unwrap_or(0.1),
                get_len("height_m").unwrap_or(1.0),
            ],
        };
        if dims.iter().any(|&v| !v.is_finite() || v <= 1e-4) {
            return None;
        }
        Some((
            def.family_id.clone(),
            def.category.as_str().to_owned(),
            [dims[0] as f32, dims[1] as f32, dims[2] as f32],
        ))
    }

    /// Sets the target reference level name used for [`AuthoringTool::PlaceFamily`] placement.
    pub fn set_placement_level(&mut self, level_name: &str) {
        self.placement_level_name = level_name.to_owned();
        let elev = self.placement_level_z_m();
        if let Some([x, y, _]) = self.authoring.preview_cursor {
            self.authoring.preview_cursor = Some([x, y, elev]);
        }
        self.status_message = format!("Placement level: {level_name} ({elev:+.1} m)");
        self.bump_overlay_revision_pub();
        self.sync_active_view_to_engine();
    }

    /// Sets the placement rotation angle in degrees (`0`, `90`, `180`, `270`) for
    /// [`AuthoringTool::PlaceFamily`].
    pub fn set_placement_rotation_deg(&mut self, deg: u16) {
        self.placement_rotation_deg = deg % 360;
        self.status_message = format!("Placement rotation: {}°", self.placement_rotation_deg);
        self.bump_overlay_revision_pub();
    }

    /// Sets the vertical placement offset in millimeters for [`AuthoringTool::PlaceFamily`].
    pub fn set_placement_offset_mm(&mut self, offset_mm: i32) {
        self.placement_offset_mm = offset_mm;
        self.status_message = format!("Placement offset: {offset_mm} mm");
        self.bump_overlay_revision_pub();
    }

    /// Resolves the elevation `z` in meters for [`Self::placement_level_name`] from matching
    /// `Level` datums in the PIG graph, falling back to [`Self::active_level_z_m`].
    #[must_use]
    pub fn placement_level_z_m(&self) -> f64 {
        let target = self.placement_level_name.trim();
        for node in self.bus.graph().nodes().values() {
            if let NodePayload::Level {
                elevation_m,
                ref name,
            } = node.payload
                && name.eq_ignore_ascii_case(target)
                && elevation_m.is_finite()
            {
                return elevation_m;
            }
        }
        self.active_level_z_m()
    }

    /// Resolves the `NodeId` of the `Level` datum matching [`Self::placement_level_name`], if any.
    #[must_use]
    pub(crate) fn placement_level_node_id(&self) -> Option<NodeId> {
        let target = self.placement_level_name.trim();
        for (&id, node) in self.bus.graph().nodes() {
            if let NodePayload::Level { ref name, .. } = node.payload
                && name.eq_ignore_ascii_case(target)
            {
                return Some(id);
            }
        }
        None
    }

    /// Switches the active Right Inspector tab (`Properties | Results | Meta`).
    pub fn set_inspector_tab(&mut self, tab: InspectorTab) {
        if self.inspector_tab != tab {
            self.inspector_tab = tab;
            self.text_input_focused = false;
        }
    }

    /// Opens or closes the collapsible bottom drawer on `tab`.
    pub fn set_bottom_drawer_tab(&mut self, tab: Option<BottomDrawerTab>) {
        if self.bottom_drawer_tab != tab {
            let clash_changed = matches!(self.bottom_drawer_tab, Some(BottomDrawerTab::Clashes))
                || matches!(tab, Some(BottomDrawerTab::Clashes));
            self.bottom_drawer_tab = tab;
            if clash_changed {
                self.bump_scene_revision();
            }
        }
    }

    /// Toggles the collapsible bottom drawer for `tab` (closes if already active on `tab`).
    pub fn toggle_bottom_drawer(&mut self, tab: BottomDrawerTab) {
        let next = if self.bottom_drawer_tab == Some(tab) {
            None
        } else {
            Some(tab)
        };
        self.set_bottom_drawer_tab(next);
    }

    /// Enables or disables side-by-side multi-view split (`Level 02 Plan` + `3D Structure`).
    pub fn set_multiview_split(&mut self, enabled: bool) {
        if self.multiview_split != enabled {
            self.multiview_split = enabled;
            self.bump_scene_revision();
        }
    }

    /// Populates the federated 3-discipline demo (`Host Architecture`, `Linked Structure Rev 1`,
    /// `Linked MEP Rev 1`) and runs initial clash reconciliation so realistic hard and clearance
    /// clashes are ready on load.
    fn init_demo_federation(&mut self) -> Result<(), AppError> {
        let host_coords = SharedCoordinates::default();
        let snapshot = self.bus.snapshot();
        let host_arch = LinkedModel::from_pig_snapshot(
            "LINK-ARCH",
            "Host Architecture",
            DisciplineTag::Architecture,
            1,
            &snapshot,
            &host_coords,
        )?;

        let mut struct_elements = vec![
            linked_box_element(
                b"meridian-link-struct-girder-sb1",
                "Transfer Girder S-B1",
                [7.00, 2.80, 4.50],
                [11.00, 3.20, 5.00],
            ),
            linked_box_element(
                b"meridian-link-struct-pier-sc1",
                "East Bracing Strut S-C1",
                [14.00, 8.80, 4.00],
                [14.40, 9.20, 6.50],
            ),
            linked_box_element(
                b"meridian-link-struct-tie-sb2",
                "Atrium Bracing Tie S-B2",
                [7.20, 8.80, 8.20],
                [10.80, 9.10, 8.50],
            ),
        ];
        for idx in 0..58_usize {
            let x = (idx % 10) as f64 * 1.5;
            let y = (idx / 10) as f64 * 1.5;
            let seed = format!("meridian-link-struct-member-{idx}");
            struct_elements.push(linked_box_element(
                seed.as_bytes(),
                &format!("RC Frame Member S-{:03}", idx + 10),
                [x, y, 12.2],
                [x + 0.35, y + 0.35, 12.6],
            ));
        }
        let linked_struct = LinkedModel {
            id: "LINK-STRUCT".to_owned(),
            name: "Linked Structure Rev 1".to_owned(),
            discipline: DisciplineTag::Structure,
            revision: 1,
            shared_coords: host_coords,
            elements: struct_elements,
        };

        let mut mep_elements = vec![
            linked_box_element(
                b"meridian-link-mep-supply-md1",
                "AHU Main Supply Duct M-D1",
                [8.50, 2.50, 4.60],
                [9.30, 3.50, 4.90],
            ),
            linked_box_element(
                b"meridian-link-mep-riser-mp1",
                "Chilled Water Riser M-P1",
                [13.78, 8.92, 4.20],
                [13.92, 9.08, 6.20],
            ),
            linked_box_element(
                b"meridian-link-mep-exhaust-md2",
                "Core Exhaust Duct M-D2",
                [2.50, 11.50, 4.60],
                [3.30, 12.10, 4.95],
            ),
        ];
        for idx in 0..25_usize {
            let x = (idx % 5) as f64 * 2.5 + 1.0;
            let y = (idx / 5) as f64 * 2.0 + 1.0;
            let seed = format!("meridian-link-mep-branch-{idx}");
            mep_elements.push(linked_box_element(
                seed.as_bytes(),
                &format!("HVAC Branch Duct M-{:03}", idx + 10),
                [x, y, 15.2],
                [x + 0.40, y + 0.30, 15.5],
            ));
        }
        let linked_mep = LinkedModel {
            id: "LINK-MEP".to_owned(),
            name: "Linked MEP Rev 1".to_owned(),
            discipline: DisciplineTag::Mechanical,
            revision: 1,
            shared_coords: host_coords,
            elements: mep_elements,
        };

        self.linked_models = vec![host_arch, linked_struct, linked_mep];
        let _ = self.run_clash_detection();
        Ok(())
    }

    /// Refreshes the host architectural link from the active PIG graph and runs 3D clash
    /// detection and reconciliation across all [`Self::linked_models`].
    pub fn run_clash_detection(&mut self) -> ClashReconcileReport {
        let host_coords = SharedCoordinates::default();
        let rev_u32 = u32::try_from(self.bus.graph().revision().get()).unwrap_or(u32::MAX);
        let snapshot = self.bus.snapshot();
        if let Ok(host_arch) = LinkedModel::from_pig_snapshot(
            "LINK-ARCH",
            "Host Architecture",
            DisciplineTag::Architecture,
            rev_u32.max(1),
            &snapshot,
            &host_coords,
        ) {
            if let Some(existing) = self.linked_models.iter_mut().find(|m| m.id == "LINK-ARCH") {
                *existing = host_arch;
            } else {
                self.linked_models.insert(0, host_arch);
            }
        }

        let rules = default_clash_rules();
        let report = self.clash_session.detect_and_reconcile(
            &self.linked_models,
            &rules,
            &BTreeMap::new(),
            rev_u32.max(1),
        );
        self.sync_selected_clash_id();
        self.status_message = format!(
            "Clash check rev {}: {} active ({} new, {} persisting, {} resolved)",
            report.revision,
            self.active_clash_count(),
            report.new_clashes,
            report.persisting_clashes,
            report.resolved_clashes,
        );
        self.bump_overlay_revision();
        self.sync_domain_to_engine();
        report
    }

    /// Ensures [`Self::selected_clash_id`] points to a valid clash when any exist.
    fn sync_selected_clash_id(&mut self) {
        let still_exists = self
            .selected_clash_id
            .as_deref()
            .is_some_and(|id| self.clash_session.get(id).is_some());
        if !still_exists {
            self.selected_clash_id = self
                .clash_session
                .clashes()
                .iter()
                .find(|c| c.status == ClashStatus::Active)
                .or_else(|| self.clash_session.clashes().first())
                .map(|c| c.id.clone());
        }
    }

    /// Returns the currently selected [`ClashRecord`], falling back to the first active clash.
    #[must_use]
    pub fn active_clash(&self) -> Option<&ClashRecord> {
        self.selected_clash_id
            .as_deref()
            .and_then(|id| self.clash_session.get(id))
            .or_else(|| {
                self.clash_session
                    .clashes()
                    .iter()
                    .find(|c| c.status == ClashStatus::Active)
            })
            .or_else(|| self.clash_session.clashes().first())
    }

    /// Returns whether the 3D viewport should render linked coordination geometry and clash markers.
    #[must_use]
    pub fn shows_clash_markers(&self) -> bool {
        self.studio_view == StudioView::ClashCoord
            || self.bottom_drawer_tab == Some(BottomDrawerTab::Clashes)
    }

    /// Returns whether the 3D viewport should apply 4D TimeLiner construction-phase coloring.
    #[must_use]
    pub fn shows_timeliner_4d(&self) -> bool {
        self.studio_view == StudioView::TimeLiner
    }

    /// Seeds the Meridian Office multi-level 4D/5D structural & MEP construction schedule,
    /// binds live `PigGraph` and linked elements via [`AutoAttachRule`], and solves CPM + S-curve.
    fn init_demo_timeliner(&mut self) {
        let mut schedule = TimeLinerSchedule::new("Meridian Office 4D/5D Master Program");
        let tasks = [
            ScheduleTask {
                id: "T100".to_owned(),
                wbs: "1.1".to_owned(),
                name: "Substructure & L01 Slab".to_owned(),
                duration_days: 18.0,
                planned_start_day: 0.0,
                planned_end_day: 18.0,
                dependencies: Vec::new(),
                task_kind: TaskKind::Construct,
                planned_cost: 820_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
            ScheduleTask {
                id: "T200".to_owned(),
                wbs: "2.1".to_owned(),
                name: "L01 Columns & Core Walls".to_owned(),
                duration_days: 16.0,
                planned_start_day: 18.0,
                planned_end_day: 34.0,
                dependencies: vec![TaskDependency {
                    predecessor_id: "T100".to_owned(),
                    kind: DependencyKind::FS,
                    lag_days: 0.0,
                }],
                task_kind: TaskKind::Construct,
                planned_cost: 740_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
            ScheduleTask {
                id: "T300".to_owned(),
                wbs: "2.2".to_owned(),
                name: "L01-L02 Beams & Slab".to_owned(),
                duration_days: 14.0,
                planned_start_day: 34.0,
                planned_end_day: 48.0,
                dependencies: vec![TaskDependency {
                    predecessor_id: "T200".to_owned(),
                    kind: DependencyKind::FS,
                    lag_days: 0.0,
                }],
                task_kind: TaskKind::Construct,
                planned_cost: 680_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
            ScheduleTask {
                id: "T400".to_owned(),
                wbs: "3.1".to_owned(),
                name: "L02 Columns & Core".to_owned(),
                duration_days: 16.0,
                planned_start_day: 48.0,
                planned_end_day: 64.0,
                dependencies: vec![TaskDependency {
                    predecessor_id: "T300".to_owned(),
                    kind: DependencyKind::FS,
                    lag_days: 0.0,
                }],
                task_kind: TaskKind::Construct,
                planned_cost: 620_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
            ScheduleTask {
                id: "T500".to_owned(),
                wbs: "3.2".to_owned(),
                name: "L02-L03 Beams & Slab".to_owned(),
                duration_days: 16.0,
                planned_start_day: 64.0,
                planned_end_day: 80.0,
                dependencies: vec![TaskDependency {
                    predecessor_id: "T400".to_owned(),
                    kind: DependencyKind::FS,
                    lag_days: 0.0,
                }],
                task_kind: TaskKind::Construct,
                planned_cost: 690_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
            ScheduleTask {
                id: "T600".to_owned(),
                wbs: "4.1".to_owned(),
                name: "L03 Columns & Roof Slab".to_owned(),
                duration_days: 18.0,
                planned_start_day: 80.0,
                planned_end_day: 98.0,
                dependencies: vec![TaskDependency {
                    predecessor_id: "T500".to_owned(),
                    kind: DependencyKind::FS,
                    lag_days: 0.0,
                }],
                task_kind: TaskKind::Construct,
                planned_cost: 780_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
            ScheduleTask {
                id: "T700".to_owned(),
                wbs: "5.1".to_owned(),
                name: "MEP Rough-In & Risers".to_owned(),
                duration_days: 18.0,
                planned_start_day: 40.0,
                planned_end_day: 58.0,
                dependencies: vec![TaskDependency {
                    predecessor_id: "T300".to_owned(),
                    kind: DependencyKind::SS,
                    lag_days: 6.0,
                }],
                task_kind: TaskKind::Construct,
                planned_cost: 540_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
            ScheduleTask {
                id: "T800".to_owned(),
                wbs: "5.2".to_owned(),
                name: "MEP & Envelope Fit-Out".to_owned(),
                duration_days: 22.0,
                planned_start_day: 98.0,
                planned_end_day: 120.0,
                dependencies: vec![
                    TaskDependency {
                        predecessor_id: "T600".to_owned(),
                        kind: DependencyKind::FS,
                        lag_days: 0.0,
                    },
                    TaskDependency {
                        predecessor_id: "T700".to_owned(),
                        kind: DependencyKind::FS,
                        lag_days: 0.0,
                    },
                ],
                task_kind: TaskKind::Construct,
                planned_cost: 930_000.0,
                attached_guids: Vec::new(),
                rule_match: None,
            },
        ];

        for task in tasks {
            let _ = schedule.add_task(task);
        }

        let rules = [
            AutoAttachRule {
                task_id: Some("T100".to_owned()),
                level: Some("Level 01".to_owned()),
                name_contains: Some("Slab".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T200".to_owned()),
                level: Some("Level 01".to_owned()),
                name_contains: Some("Column".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T200".to_owned()),
                level: Some("Level 01".to_owned()),
                name_contains: Some("Core".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T300".to_owned()),
                level: Some("Level 02".to_owned()),
                name_contains: Some("Beam".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T300".to_owned()),
                level: Some("Level 02".to_owned()),
                name_contains: Some("Slab".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T400".to_owned()),
                level: Some("Level 02".to_owned()),
                name_contains: Some("Column".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T500".to_owned()),
                level: Some("Level 03".to_owned()),
                name_contains: Some("Beam".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T500".to_owned()),
                level: Some("Level 03".to_owned()),
                name_contains: Some("Slab".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T600".to_owned()),
                level: Some("Level 03".to_owned()),
                name_contains: Some("Column".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T600".to_owned()),
                level: Some("Roof".to_owned()),
                name_contains: Some("Beam".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T600".to_owned()),
                level: Some("Roof".to_owned()),
                name_contains: Some("Slab".to_owned()),
                ..AutoAttachRule::default()
            },
            AutoAttachRule {
                task_id: Some("T700".to_owned()),
                discipline: Some(DisciplineTag::Mechanical),
                ..AutoAttachRule::default()
            },
        ];

        let _ = schedule.auto_attach_rules(&self.linked_models, &rules);
        self.timeliner = schedule;
        self.timeliner_day = 54.0;
        self.timeliner_progress = vec![
            TaskProgressRecord {
                task_id: "T100".to_owned(),
                percent_complete: 100.0,
                actual_cost: 845_000.0,
            },
            TaskProgressRecord {
                task_id: "T200".to_owned(),
                percent_complete: 100.0,
                actual_cost: 765_000.0,
            },
            TaskProgressRecord {
                task_id: "T300".to_owned(),
                percent_complete: 100.0,
                actual_cost: 695_000.0,
            },
            TaskProgressRecord {
                task_id: "T400".to_owned(),
                percent_complete: 32.0,
                actual_cost: 210_000.0,
            },
            TaskProgressRecord {
                task_id: "T700".to_owned(),
                percent_complete: 72.0,
                actual_cost: 405_000.0,
            },
        ];
        self.recompute_timeliner();
    }

    /// Runs CPM topological scheduling, 5D S-curve sampling, 4D/5D EVM evaluation, and
    /// deterministic Monte Carlo schedule risk simulation on [`Self::timeliner`].
    pub fn recompute_timeliner(&mut self) {
        if self.timeliner.tasks.is_empty() {
            self.timeliner_cpm = None;
            self.timeliner_scurve.clear();
            self.timeliner_evm = None;
            self.timeliner_mc = None;
            self.timeliner_day = 0.0;
            return;
        }
        if let Ok(cpm) = self.timeliner.apply_cpm() {
            let max_day = cpm.project_duration_days.max(0.0);
            self.timeliner_day = self.timeliner_day.clamp(0.0, max_day);
            self.timeliner_cpm = Some(cpm);
        } else {
            self.timeliner_cpm = None;
        }
        self.timeliner_scurve = self.timeliner.compute_cost_s_curve(2.0);
        self.timeliner_evm = self
            .timeliner
            .compute_evm(self.timeliner_day, &self.timeliner_progress)
            .ok();
        let mc_cfg = MonteCarloConfig {
            seed: TIMELINER_MC_SEED,
            trials: TIMELINER_MC_DEFAULT_TRIALS,
            task_distributions: BTreeMap::new(),
            default_relative_spread: TIMELINER_MC_DEFAULT_SPREAD,
        };
        self.timeliner_mc = self.timeliner.simulate_monte_carlo(&mc_cfg).ok();
    }

    /// Switches the active right-card chart tab inside [`StudioView::TimeLiner`].
    pub fn set_timeliner_chart_tab(&mut self, tab: TimeLinerChartTab) {
        self.timeliner_chart_tab = tab;
        self.status_message = format!("4D TimeLiner chart: {}", tab.label());
    }

    /// Runs a fresh deterministic Monte Carlo schedule risk simulation with `trials` samples via
    /// [`TimeLinerSchedule::simulate_monte_carlo`].
    pub fn run_timeliner_monte_carlo(&mut self, trials: usize) {
        if self.timeliner.tasks.is_empty() {
            self.timeliner_mc = None;
            self.status_message = "Monte Carlo skipped: schedule has no tasks".to_owned();
            return;
        }
        let cfg = MonteCarloConfig {
            seed: TIMELINER_MC_SEED,
            trials: trials.max(1),
            task_distributions: BTreeMap::new(),
            default_relative_spread: TIMELINER_MC_DEFAULT_SPREAD,
        };
        match self.timeliner.simulate_monte_carlo(&cfg) {
            Ok(res) => {
                self.status_message = format!(
                    "Monte Carlo ({} trials): P50 {:.0}d · P80 {:.0}d · P95 {:.0}d",
                    res.trials, res.p50_days, res.p80_days, res.p95_days
                );
                self.timeliner_mc = Some(res);
                self.bump_overlay_revision();
            }
            Err(err) => {
                self.status_message = format!("Monte Carlo error: {err}");
            }
        }
    }

    /// Switches the active audit mode inside [`StudioView::CodeAudit`].
    pub fn set_code_audit_mode(&mut self, mode: CodeAuditMode) {
        self.code_audit_mode = mode;
        self.status_message = format!("Code Audit mode: {}", mode.label());
    }

    /// Validates the active PIG model's IFC4.3 export against raw buildingSMART IDS 1.0 XML bytes,
    /// resolving failing STEP entities back to PIG [`NodeId`]s for 3D selection and isolation.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::Ifc`] or [`AppError::Ids`] if IFC export, IDS XML parsing, or IDS
    /// validation fails.
    pub fn run_ids_audit_bytes(&mut self, source_name: &str, bytes: &[u8]) -> Result<(), AppError> {
        let validated = crate::io::validate_pig_against_ids_bytes(self, bytes)?;
        let report = validated.report;
        let entity_targets = validated.entity_targets;

        let mut specs = Vec::with_capacity(report.specifications.len());
        let mut failures = Vec::new();
        let mut all_failing_set = BTreeSet::new();
        let mut passing_specs = 0_usize;
        let mut failing_specs = 0_usize;

        for spec in &report.specifications {
            let passed = spec.status == IdsStatus::Pass;
            if passed {
                passing_specs += 1;
            } else {
                failing_specs += 1;
            }

            let mut spec_nodes = BTreeSet::new();
            for failure in &spec.failures {
                let resolved = failure.entity_id.and_then(|eid| entity_targets.get(&eid));
                let (element_guid, node_id, element_name) = match resolved {
                    Some((guid, nid, name)) => {
                        spec_nodes.insert(*nid);
                        all_failing_set.insert(*nid);
                        (Some(guid.clone()), Some(*nid), Some(name.clone()))
                    }
                    None => (None, None, None),
                };
                let facet_kind = match failure.kind {
                    FacetKind::Entity => "Entity",
                    FacetKind::Attribute => "Attribute",
                    FacetKind::Property => "Property",
                    FacetKind::PartOf => "PartOf",
                    FacetKind::SpecificationCardinality => "Cardinality",
                }
                .to_owned();
                failures.push(IdsFailureTarget {
                    spec_name: spec.name.clone(),
                    entity_id: failure.entity_id,
                    entity_type: failure.entity_type.clone(),
                    element_guid,
                    node_id,
                    element_name,
                    facet_kind,
                    reason: failure.reason.clone(),
                });
            }

            specs.push(IdsSpecResultVm {
                name: spec.name.clone(),
                identifier: spec.identifier.clone(),
                passed,
                applicable_count: spec.applicable_count,
                passed_count: spec.passed_count,
                failed_count: spec.failed_count,
                failing_node_ids: spec_nodes.into_iter().collect(),
            });
        }

        let total_specs = specs.len();
        let all_failing_node_ids: Vec<NodeId> = all_failing_set.into_iter().collect();
        let failing_elem_count = all_failing_node_ids.len();
        let all_passed = report.status == IdsStatus::Pass;

        self.ids_audit = Some(IdsAuditState {
            source_name: source_name.to_owned(),
            all_passed,
            total_specs,
            passing_specs,
            failing_specs,
            all_failing_node_ids,
            specs,
            failures,
        });
        self.code_audit_mode = CodeAuditMode::IdsAudit;
        self.status_message = format!(
            "IDS 1.0 audit '{source_name}': {passing_specs}/{total_specs} specs pass · {failing_elem_count} failing element(s)"
        );
        self.bump_overlay_revision();
        Ok(())
    }

    /// Selects and isolates `node_ids` via [`Self::isolate_nodes`] (`VisibilityMode::AllowList`),
    /// optionally switching the active view to [`StudioView::Model3D`].
    pub fn select_and_isolate_ids_nodes(&mut self, node_ids: &[NodeId], switch_to_3d: bool) {
        let valid: Vec<NodeId> = node_ids
            .iter()
            .copied()
            .filter(|id| self.bus.graph().get(*id).is_some())
            .collect();
        if valid.is_empty() {
            self.status_message =
                "No matching 3D elements to isolate for this IDS failure".to_owned();
            return;
        }
        self.selected = valid.iter().copied().collect();
        self.selected_ids = valid.clone();
        self.isolate_nodes(valid.iter().copied());
        if switch_to_3d {
            self.set_studio_view(StudioView::Model3D);
        }
        self.status_message = format!("IDS 1.0 isolated {} failing element(s) in 3D", valid.len());
    }

    /// Toggles inline conditional formatting badges inside [`StudioView::Schedule`].
    pub fn toggle_schedule_format_rules(&mut self) {
        self.schedule_format_rules_enabled = !self.schedule_format_rules_enabled;
        self.status_message = if self.schedule_format_rules_enabled {
            "Schedule conditional format rules: ON".to_owned()
        } else {
            "Schedule conditional format rules: OFF".to_owned()
        };
    }

    /// Evaluates active [`ScheduleFormatRuleVm`] rules against `row` for `field_key`
    /// (`"width_mm"`, `"depth_mm"`, or `"length_m"`), returning matching `(tag, tone_class)` pairs.
    #[must_use]
    pub fn evaluate_schedule_cell_badges(
        &self,
        row: &ScheduleRowSpec,
        field_key: &str,
    ) -> Vec<(String, &'static str)> {
        if !self.schedule_format_rules_enabled {
            return Vec::new();
        }
        let cell_val = match field_key {
            "width_mm" => row.width_mm.map(|v| ScheduleValue::Number(v as f64)),
            "depth_mm" => row.depth_mm.map(|v| ScheduleValue::Number(v as f64)),
            "length_m" => Some(ScheduleValue::Number(row.length_m)),
            _ => None,
        };
        let Some(value) = cell_val else {
            return Vec::new();
        };
        self.schedule_format_rules
            .iter()
            .filter(|vm| vm.rule.field_key == field_key)
            .filter(|vm| evaluate_conditional_rule(&vm.rule, &value))
            .map(|vm| (vm.tag.clone(), vm.tone_class))
            .collect()
    }

    /// Returns total project duration in days from the solved CPM schedule.
    #[must_use]
    pub fn timeliner_total_days(&self) -> f64 {
        self.timeliner_cpm
            .as_ref()
            .map_or(120.0, |c| c.project_duration_days)
            .max(1.0)
    }

    /// Evaluates the 4D element construction states and 5D cumulative cost at [`Self::timeliner_day`].
    #[must_use]
    pub fn evaluate_timeliner_frame(&self) -> TimeLinerFrame {
        self.timeliner.evaluate_at_day(self.timeliner_day)
    }

    /// Sets the active 4D TimeLiner simulation day, clamping to `0.0..=total_days`, and triggers
    /// a live 3D viewport overlay refresh.
    pub fn set_timeliner_day(&mut self, day: f64) {
        let max_day = self.timeliner_total_days();
        let clamped = if day.is_finite() {
            day.clamp(0.0, max_day)
        } else {
            0.0
        };
        if (self.timeliner_day - clamped).abs() > 1e-9 {
            self.timeliner_day = clamped;
            self.timeliner_evm = self
                .timeliner
                .compute_evm(clamped, &self.timeliner_progress)
                .ok();
            let frame = self.timeliner.evaluate_at_day(clamped);
            self.status_message = format!(
                "4D TimeLiner: Day {:.0} / {:.0} · MYR {:.2}M",
                clamped,
                max_day,
                frame.cumulative_cost / 1_000_000.0,
            );
            self.bump_overlay_revision();
        }
        self.sync_domain_to_engine();
    }

    /// Advances or rewinds [`Self::timeliner_day`] by `delta` days.
    pub fn step_timeliner_day(&mut self, delta: f64) {
        let next = self.timeliner_day + delta;
        self.set_timeliner_day(next);
    }

    /// Sets [`Self::timeliner_playing`] playback state and updates the status readout.
    pub fn set_timeliner_playing(&mut self, playing: bool) {
        if self.timeliner_playing != playing {
            self.timeliner_playing = playing;
            let state_lbl = if playing { "Playing" } else { "Paused" };
            self.status_message = format!(
                "4D TimeLiner: {state_lbl} at Day {:.0} / {:.0}",
                self.timeliner_day,
                self.timeliner_total_days(),
            );
            self.sync_domain_to_engine();
        }
    }

    /// Toggles 4D TimeLiner playback between Playing and Paused.
    pub fn toggle_timeliner_playing(&mut self) {
        let next = !self.timeliner_playing;
        self.set_timeliner_playing(next);
    }

    /// Refreshes [`Self::civil_summary`] from the live `aecr-civil` corridor, grading, and
    /// gravity stormwater pipe network solver.
    pub fn refresh_civil_site(&mut self) -> Result<&CivilSiteSummary, AppError> {
        let summary = meridian_civil_site()?.summary();
        self.civil_summary = Some(summary);
        self.sewerage_summary = compute_meridian_sewerage_summary(self.sewer_code_preset).ok();
        self.sync_domain_to_engine();
        self.civil_summary
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("civil site summary unavailable".to_owned()))
    }

    /// Switches the active [`SewerCodePreset`] and recomputes [`Self::sewerage_summary`] live.
    pub fn set_sewer_code_preset(&mut self, preset: SewerCodePreset) {
        self.sewer_code_preset = preset;
        match compute_meridian_sewerage_summary(preset) {
            Ok(summary) => {
                let status = if summary.passes_all_checks {
                    "PASS".to_owned()
                } else {
                    format!("{} WARN", summary.violation_count)
                };
                self.status_message = format!(
                    "Sewerage ({}): {:.2} L/s · TDH {:.1} m · {status}",
                    preset.label(),
                    summary.outfall_pwwf_ls,
                    summary.sps_tdh_m,
                );
                self.sewerage_summary = Some(summary);
            }
            Err(err) => {
                self.sewerage_summary = None;
                self.status_message = format!("Sewerage solver error: {err}");
            }
        }
        self.sync_domain_to_engine();
    }

    /// Switches the active architectural [`LightingPreset`] and triggers a 3D viewport repaint.
    pub fn set_lighting_preset(&mut self, preset: LightingPreset) {
        if self.lighting_preset != preset {
            self.lighting_preset = preset;
            self.status_message = format!("Lighting: {}", preset.label());
            self.bump_overlay_revision();
        }
    }

    /// Evaluates ASHRAE clear-sky astronomical solar position via `mepr::thermal::solar` and
    /// activates directional sun-path shading in the 3D viewport.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::Mepr`] if latitude, longitude, day of year, or local clock hour is
    /// outside valid astronomical bounds.
    pub fn set_sun_path(
        &mut self,
        lat_deg: f64,
        lon_deg: f64,
        day_of_year: u16,
        local_hour: f64,
    ) -> Result<String, AppError> {
        let std_meridian = self.sun_path.standard_meridian_deg;
        let solar_hour = mepr::thermal::solar::apparent_solar_hour(
            local_hour,
            lon_deg,
            std_meridian,
            day_of_year,
        )?;
        let pos = mepr::thermal::solar::solar_position(lat_deg, lon_deg, day_of_year, solar_hour)?;
        let alt = pos.altitude_deg.to_radians();
        let az = pos.azimuth_deg.to_radians();
        let sun_dir = [
            (alt.cos() * az.sin()) as f32,
            (alt.cos() * az.cos()) as f32,
            alt.sin() as f32,
        ];
        self.sun_path = SunPathState {
            enabled: true,
            latitude_deg: lat_deg,
            longitude_deg: lon_deg,
            standard_meridian_deg: std_meridian,
            day_of_year,
            local_hour,
            altitude_deg: pos.altitude_deg,
            azimuth_deg: pos.azimuth_deg,
            sun_dir,
        };
        let msg = format!(
            "Sun path: day {day_of_year} · {local_hour:.2}h (alt {:.1}°, az {:.1}°)",
            pos.altitude_deg, pos.azimuth_deg
        );
        self.status_message = msg.clone();
        self.bump_overlay_revision();
        Ok(msg)
    }

    /// Sets or clears a per-node physically based rendering (`PbrMaterialSpec`) override on
    /// `node_id` via `Command::SetMaterialOverride` with full undo/redo root-hash parity.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::Pig`] if `node_id` does not exist or `spec` fails validation.
    pub fn set_node_pbr_material(
        &mut self,
        node_id: NodeId,
        spec: Option<PbrMaterialSpec>,
    ) -> Result<String, AppError> {
        if let Some(ref mat) = spec {
            mat.validate()?;
        }
        let summary = match &spec {
            Some(mat) => format!(
                "PBR override on node #{}: roughness={:.2}, metallic={:.2}",
                node_id.get(),
                mat.roughness,
                mat.metallic
            ),
            None => format!("Cleared PBR override on node #{}", node_id.get()),
        };
        self.apply_command(
            "material-editor",
            Command::SetMaterialOverride { id: node_id, spec },
        )?;
        self.status_message = summary.clone();
        Ok(summary)
    }

    /// Renders a clean `RGBA8` snapshot frame of the active 3D viewport at `width` x `height`
    /// pixels for headless inspection or walkthrough video export.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] if `width` or `height` is zero, or
    /// [`AppError::Screenshot`] if the rasterizer cannot produce the frame.
    pub fn render_viewport_frame_rgba8(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, AppError> {
        if width == 0 || height == 0 {
            return Err(AppError::InvalidInput(format!(
                "viewport frame dimensions must be > 0, got {width}x{height}"
            )));
        }
        let snap = crate::viewport_bridge::ViewportSnapshot::from_state(self);
        crate::viewport_bridge::render_cpu_rgba8(&snap, width, height).ok_or_else(|| {
            AppError::Screenshot(format!(
                "failed to render viewport RGBA8 frame at {width}x{height}"
            ))
        })
    }

    /// Appends the current [`Self::camera`] pose as a new keyframe on [`Self::walkthrough_path`].
    ///
    /// # Errors
    ///
    /// Returns [`AppError::View`] if the resulting camera path fails validation.
    pub fn capture_walkthrough_keyframe(&mut self) -> Result<String, AppError> {
        let next_time = self
            .walkthrough_path
            .keyframes
            .last()
            .map_or(0.0, |kf| kf.time_sec + 1.0);
        let fov_y_rad = match self.camera.projection {
            ProjectionMode::Perspective { fov_y_rad } => fov_y_rad,
            ProjectionMode::Orthographic { .. } => FRAC_PI_4,
        };
        let keyframe = CameraKeyframe {
            time_sec: next_time,
            eye: self.camera.eye(),
            target: self.camera.target,
            fov_y_rad,
        };
        self.walkthrough_path.keyframes.push(keyframe);
        if self.walkthrough_path.keyframes.len() >= 2 {
            self.walkthrough_path.validate()?;
        }
        let msg = format!(
            "Captured walkthrough keyframe #{} at t={next_time:.1}s",
            self.walkthrough_path.keyframes.len()
        );
        self.status_message = msg.clone();
        self.bump_overlay_revision();
        Ok(msg)
    }

    /// Evaluates [`Self::script_graph`] deterministically via [`ScriptEngine::evaluate`], caches
    /// the output in [`Self::script_eval`], and updates the status readout.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] if the DAG contains a cycle, missing input, or formula
    /// evaluation error.
    pub fn evaluate_visual_script(&mut self) -> Result<ScriptEvalResult, AppError> {
        let result = ScriptEngine::evaluate(&self.script_graph)
            .map_err(|err| AppError::InvalidInput(format!("visual script error: {err}")))?;
        let elem_count = result.emitted_elements.len();
        let node_count = result.eval_order.len();
        self.script_eval = Some(result.clone());
        self.status_message =
            format!("Visual Script evaluated: {node_count} nodes · {elem_count} elements ready");
        self.bump_scene_revision();
        Ok(result)
    }

    /// Evaluates [`Self::script_graph`] and emits all generated elements atomically into
    /// [`Self::bus`] via [`ScriptEngine::apply_to_command_bus`] as a single undoable transaction.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] if DAG evaluation or `CommandBus` emission fails.
    pub fn apply_visual_script_to_model(&mut self) -> Result<Vec<NodeId>, AppError> {
        let result = self.evaluate_visual_script()?;
        let ts = self.next_timestamp();
        let created_ids = ScriptEngine::apply_to_command_bus(
            &result,
            &mut self.bus,
            ActorId::new("visual-script"),
            ts,
        )
        .map_err(|err| AppError::InvalidInput(format!("visual script apply error: {err}")))?;
        if !created_ids.is_empty() {
            self.record_bus_commit(1);
            self.after_graph_mutation(&created_ids)?;
        }
        self.status_message = format!(
            "Applied Visual Script: {} parametric element(s) committed to PIG graph",
            created_ids.len()
        );
        Ok(created_ids)
    }

    /// Updates a numeric [`ScriptNodeKind::ConstantNumber`] node in [`Self::script_graph`] and
    /// triggers immediate [`ScriptEngine::evaluate`] recomputation.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] if `val` is non-finite, `node_id` is not a numeric
    /// constant node, or DAG re-evaluation fails.
    pub fn update_script_node_number(
        &mut self,
        node_id: &str,
        val: f64,
    ) -> Result<ScriptEvalResult, AppError> {
        if !val.is_finite() {
            return Err(AppError::InvalidInput(format!(
                "script numeric value for '{node_id}' must be finite"
            )));
        }
        let Some(node) = self.script_graph.nodes.iter_mut().find(|n| n.id == node_id) else {
            return Err(AppError::InvalidInput(format!(
                "visual script node '{node_id}' not found"
            )));
        };
        match &mut node.kind {
            ScriptNodeKind::ConstantNumber(num) => *num = val,
            _ => {
                return Err(AppError::InvalidInput(format!(
                    "visual script node '{node_id}' is not a ConstantNumber node"
                )));
            }
        }
        match self.evaluate_visual_script() {
            Ok(res) => Ok(res),
            Err(err) => {
                self.script_eval = None;
                self.status_message = format!("Visual Script error: {err}");
                Err(err)
            }
        }
    }

    /// Updates a [`ScriptNodeKind::Formula`] expression in [`Self::script_graph`] and triggers
    /// immediate [`ScriptEngine::evaluate`] recomputation.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] if `node_id` is not a formula node or DAG evaluation fails.
    pub fn update_script_node_formula(
        &mut self,
        node_id: &str,
        expr: impl Into<String>,
    ) -> Result<ScriptEvalResult, AppError> {
        let next_expr = expr.into();
        let Some(node) = self.script_graph.nodes.iter_mut().find(|n| n.id == node_id) else {
            return Err(AppError::InvalidInput(format!(
                "visual script node '{node_id}' not found"
            )));
        };
        match &mut node.kind {
            ScriptNodeKind::Formula { expr: current } => *current = next_expr,
            _ => {
                return Err(AppError::InvalidInput(format!(
                    "visual script node '{node_id}' is not a Formula node"
                )));
            }
        }
        match self.evaluate_visual_script() {
            Ok(res) => Ok(res),
            Err(err) => {
                self.script_eval = None;
                self.status_message = format!("Visual Script formula error: {err}");
                Err(err)
            }
        }
    }

    /// Moves visual script node `node_id` to `(x, y)` in logical `840 x 560` canvas coordinates,
    /// clamping inside the stage bounds so Bezier wires and cards stay legible.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] if `x` or `y` is non-finite or `node_id` is not found.
    pub fn move_script_node(
        &mut self,
        node_id: &str,
        x: f64,
        y: f64,
    ) -> Result<[f64; 2], AppError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(AppError::InvalidInput(format!(
                "script node position for '{node_id}' must be finite"
            )));
        }
        let Some(node) = self.script_graph.nodes.iter_mut().find(|n| n.id == node_id) else {
            return Err(AppError::InvalidInput(format!(
                "visual script node '{node_id}' not found"
            )));
        };
        let clamped = [x.clamp(8.0, 660.0), y.clamp(8.0, 440.0)];
        node.position_xy = clamped;
        self.bump_overlay_revision();
        Ok(clamped)
    }

    /// Selects clash `clash_id`, highlights any matching host PIG element, and focuses the camera
    /// on the 3D intersection point.
    pub fn select_and_focus_clash(&mut self, clash_id: &str) -> Result<(), AppError> {
        let rec = self
            .clash_session
            .get(clash_id)
            .cloned()
            .ok_or_else(|| AppError::InvalidInput(format!("clash '{clash_id}' not found")))?;
        self.selected_clash_id = Some(rec.id.clone());

        let host_node_id = self.bus.graph().nodes().values().find_map(|node| {
            (node.guid == rec.guid_a || node.guid == rec.guid_b).then_some(node.id)
        });
        if let Some(nid) = host_node_id {
            self.selected.clear();
            self.selected_ids.clear();
            self.selected.insert(nid);
            self.selected_ids.push(nid);
            self.recompute_overlay_states();
        }

        let target_dist = self.camera.distance.clamp(2.8, 4.2);
        let next_proj = match self.camera.projection {
            ProjectionMode::Orthographic { half_height } => ProjectionMode::Orthographic {
                half_height: half_height.clamp(0.9, 2.2),
            },
            other => other,
        };
        if let Ok(focused) = OrbitCamera::new(
            rec.clash_point,
            self.camera.yaw_rad,
            self.camera.pitch_rad,
            target_dist,
            next_proj,
        ) {
            self.camera = focused;
        }
        self.status_message = format!(
            "Focused {} ({}) at ({:.2}, {:.2}, {:.2}) m",
            rec.id, rec.status, rec.clash_point[0], rec.clash_point[1], rec.clash_point[2]
        );
        self.bump_overlay_revision();
        Ok(())
    }

    /// Resolves the active plan level `(NodeId, name, elevation_m)` from `bus.graph()` and
    /// `selected`.
    #[must_use]
    pub fn active_plan_level(&self) -> (Option<NodeId>, String, f64) {
        resolve_active_plan_level(self.bus.graph(), &self.selected)
    }

    /// Records a persistent engineering decision (`status`, optional `comment`) on clash `id`.
    pub fn set_clash_decision(
        &mut self,
        id: &str,
        status: ClashStatus,
        comment: Option<String>,
    ) -> Result<(), AppError> {
        let assignee = self
            .clash_session
            .get(id)
            .and_then(|c| c.assignee.clone())
            .or_else(|| Some(self.cde.actor.as_str().to_owned()));
        self.clash_session
            .set_decision(id, status, assignee, comment)?;
        self.status_message = format!("Clash {id} marked {status}");
        self.bump_overlay_revision();
        Ok(())
    }

    /// Returns the number of clashes currently in [`ClashStatus::Active`] status.
    #[must_use]
    pub fn active_clash_count(&self) -> usize {
        self.clash_session
            .clashes()
            .iter()
            .filter(|c| c.status == ClashStatus::Active)
            .count()
    }

    /// Builds a configured 2D architectural plan [`DrawingSheet`] from `self.bus.graph()`.
    pub fn compile_plan_sheet(&self) -> Result<DrawingSheet, AppError> {
        crate::io::compile_plan_sheet(self)
    }

    /// Evaluates the 2D architectural plan sheet primitives from `self.bus.graph()` via `aecr-draw`.
    pub fn evaluate_plan_sheet(&self) -> Result<EvaluatedSheet, AppError> {
        crate::io::evaluate_plan_sheet(self)
    }

    /// Evaluates the live Civil Plan-and-Profile production sheet (`C-101`) from `aecr-civil`
    /// alignment and corridor profile data via [`aecr_draw::build_plan_profile_sheet`].
    pub fn evaluate_civil_plan_profile_sheet(&self) -> Result<EvaluatedSheet, AppError> {
        crate::civil_detail::build_meridian_plan_profile_sheet(self.bus.graph().revision().get())
    }

    /// Evaluates the currently active Civil production sheet ([`Self::civil_sheet_mode`]):
    /// `C-101` Plan & Profile, `C-201` Sanitary Sewerage L-Section, or `C-202` Manhole Schedule.
    pub fn evaluate_active_civil_sheet(&self) -> Result<EvaluatedSheet, AppError> {
        let rev = self.bus.graph().revision().get();
        match self.civil_sheet_mode {
            CivilSheetMode::PlanProfile => {
                crate::civil_detail::build_meridian_plan_profile_sheet(rev)
            }
            CivilSheetMode::SewerLongSection => {
                crate::civil_detail::build_meridian_sewer_long_section_sheet(
                    self.sewer_code_preset,
                    rev,
                )
            }
            CivilSheetMode::SewerSchedule => {
                crate::civil_detail::build_meridian_sewer_schedule_sheet(
                    self.sewer_code_preset,
                    rev,
                )
            }
        }
    }

    /// Generates a live 2D architectural plan SVG string from `self.bus.graph()` via `aecr-draw`.
    #[must_use]
    pub fn render_plan_svg(&self) -> String {
        match crate::io::compile_plan_sheet_bytes(self, crate::io::SheetExportFormat::Svg) {
            Ok(bytes) => String::from_utf8(bytes).unwrap_or_else(|_| fallback_empty_plan_svg()),
            Err(_) => fallback_empty_plan_svg(),
        }
    }

    /// Allocates the next unused monotonically increasing [`NodeId`] in the active graph.
    #[must_use]
    pub fn next_node_id(&self) -> NodeId {
        let graph_max = self
            .bus
            .graph()
            .nodes()
            .keys()
            .next_back()
            .map_or(0, |id| id.get());
        let family_max = self
            .family_catalog
            .instances()
            .keys()
            .next_back()
            .map_or(0, |id| id.get());
        NodeId(graph_max.max(family_max).saturating_add(1))
    }

    /// Creates a new `Level` datum node at `elevation_m` via [`CommandBus`].
    pub fn create_level(&mut self, name: &str, elevation_m: f64) -> Result<NodeId, AppError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "level name must not be empty".to_owned(),
            ));
        }
        if !elevation_m.is_finite() {
            return Err(AppError::InvalidInput(format!(
                "level elevation must be finite (got {elevation_m})"
            )));
        }
        let id = self.next_node_id();
        let guid_seed = format!("level:{}:{trimmed}:{elevation_m:.6}", id.get());
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(guid_seed.as_bytes()),
            name: trimmed.to_owned(),
            kind: NodeKind::Datum,
            inputs: Vec::new(),
            anchors: Vec::new(),
            payload: NodePayload::Level {
                elevation_m,
                name: trimmed.to_owned(),
            },
            content_hash: ContentHash::ZERO,
        };
        self.apply_command("author", Command::UpsertNode { node })?;
        self.select_node(Some(id));
        self.status_message = format!(
            "Created level '{trimmed}' at {elevation_m:.2} m (#{})",
            id.get()
        );
        Ok(id)
    }

    /// Creates a new `BoxSolid` node via [`CommandBus`].
    pub fn create_box_solid(
        &mut self,
        name: &str,
        origin: [f64; 3],
        size: [f64; 3],
    ) -> Result<NodeId, AppError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "box solid name must not be empty".to_owned(),
            ));
        }
        if !origin.iter().all(|v| v.is_finite()) || !size.iter().all(|v| v.is_finite() && *v > 0.0)
        {
            return Err(AppError::InvalidInput(
                "box origin must be finite and size dimensions must be finite and > 0".to_owned(),
            ));
        }
        let id = self.next_node_id();
        let guid_seed = format!("box:{}:{trimmed}", id.get());
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(guid_seed.as_bytes()),
            name: trimmed.to_owned(),
            kind: NodeKind::SolidFeature,
            inputs: Vec::new(),
            anchors: Vec::new(),
            payload: NodePayload::BoxSolid { origin, size },
            content_hash: ContentHash::ZERO,
        };
        self.apply_command("author", Command::UpsertNode { node })?;
        self.select_node(Some(id));
        self.status_message = format!("Created box '{trimmed}' (#{})", id.get());
        Ok(id)
    }

    /// Creates a new vertical `CylinderSolid` node via [`CommandBus`].
    pub fn create_cylinder_solid(
        &mut self,
        name: &str,
        origin: [f64; 3],
        radius: f64,
        height: f64,
    ) -> Result<NodeId, AppError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "cylinder solid name must not be empty".to_owned(),
            ));
        }
        if !origin.iter().all(|v| v.is_finite())
            || !radius.is_finite()
            || radius <= 0.0
            || !height.is_finite()
            || height <= 0.0
        {
            return Err(AppError::InvalidInput(
                "cylinder origin must be finite and radius/height must be finite and > 0"
                    .to_owned(),
            ));
        }
        let id = self.next_node_id();
        let guid_seed = format!("cyl:{}:{trimmed}", id.get());
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(guid_seed.as_bytes()),
            name: trimmed.to_owned(),
            kind: NodeKind::SolidFeature,
            inputs: Vec::new(),
            anchors: Vec::new(),
            payload: NodePayload::CylinderSolid {
                origin,
                axis: [0.0, 0.0, 1.0],
                radius,
                height,
            },
            content_hash: ContentHash::ZERO,
        };
        self.apply_command("author", Command::UpsertNode { node })?;
        self.select_node(Some(id));
        self.status_message = format!("Created cylinder '{trimmed}' (#{})", id.get());
        Ok(id)
    }

    /// Switches the global [`DisplayUnitSystem`] for status-bar and inspector readouts without
    /// mutating any canonical SI (`f64` meter) coordinates in the PIG graph.
    pub fn set_display_unit_system(&mut self, sys: DisplayUnitSystem) {
        self.display_unit_system = sys;
        self.display_units = sys.code().to_owned();
        self.status_message = format!("Display units: {}", sys.short_label());
        self.sync_active_view_to_engine();
    }

    /// Creates a parametric [`WallSpec`] node anchored to the lowest existing `Level` datum (or
    /// creates a default `Level 01` at `0.0 m` atomically in the same transaction when none exists).
    pub fn create_wall(
        &mut self,
        name: &str,
        start: [f64; 2],
        end: [f64; 2],
        height_m: f64,
        thickness_m: f64,
    ) -> Result<NodeId, AppError> {
        self.create_wall_with_location_line(
            name,
            start,
            end,
            height_m,
            thickness_m,
            WallLocationLine::Centerline,
        )
    }

    /// Creates a parametric [`WallSpec`] node whose centerline is offset according to
    /// `location_line` relative to the picked `[start, end]` reference line.
    pub fn create_wall_with_location_line(
        &mut self,
        name: &str,
        start: [f64; 2],
        end: [f64; 2],
        height_m: f64,
        thickness_m: f64,
        location_line: WallLocationLine,
    ) -> Result<NodeId, AppError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "wall name must not be empty".to_owned(),
            ));
        }
        if !start.iter().all(|v| v.is_finite())
            || !end.iter().all(|v| v.is_finite())
            || !height_m.is_finite()
            || height_m <= 0.0
            || !thickness_m.is_finite()
            || thickness_m <= 0.0
        {
            return Err(AppError::InvalidInput(
                "wall coordinates must be finite and height/thickness must be > 0".to_owned(),
            ));
        }

        let assembly = WallAssembly {
            name: format!("Wall {thickness_m:.2}m"),
            layers: vec![WallLayer::new(
                "Core",
                LayerFunction::Core,
                thickness_m,
                "Masonry",
            )],
        };
        let offset_m = wall_centerline_offset_m(&assembly, location_line);
        let dx = end[0] - start[0];
        let dy = end[1] - start[1];
        let len = dx.hypot(dy);
        let (cl_start, cl_end) = if len > 1e-6 && offset_m.abs() > 1e-9 {
            let nx = -dy / len;
            let ny = dx / len;
            (
                [start[0] + nx * offset_m, start[1] + ny * offset_m],
                [end[0] + nx * offset_m, end[1] + ny * offset_m],
            )
        } else {
            (start, end)
        };

        let mut commands = Vec::new();
        let mut next_id = self.next_node_id();
        let (level_id, base_elevation_m) = match self.lowest_level_datum() {
            Some(found) => found,
            None => {
                let lvl_id = next_id;
                next_id = NodeId(next_id.get().saturating_add(1));
                commands.push(Command::UpsertNode {
                    node: PigNode {
                        id: lvl_id,
                        guid: ElementGuid::from_seed(
                            format!("default-level-01:{}", lvl_id.get()).as_bytes(),
                        ),
                        name: "Level 01".to_owned(),
                        kind: NodeKind::Datum,
                        inputs: Vec::new(),
                        anchors: Vec::new(),
                        payload: NodePayload::Level {
                            elevation_m: 0.0,
                            name: "Level 01".to_owned(),
                        },
                        content_hash: ContentHash::ZERO,
                    },
                });
                (lvl_id, 0.0)
            }
        };

        let wall_id = next_id;
        let guid_seed = format!("wall:{}:{trimmed}", wall_id.get());
        let spec = WallSpec {
            id: trimmed.to_owned(),
            guid: ElementGuid::from_seed(guid_seed.as_bytes()),
            start: cl_start,
            end: cl_end,
            base_anchor: DatumAnchor::LevelDatum {
                level_id,
                elevation_offset_m: 0.0,
            },
            top_anchor: None,
            start_grid: None,
            end_grid: None,
            base_elevation_m,
            height_m,
            assembly,
            openings: Vec::new(),
            work_section: WorkSection::BrickworkAndBlockwork,
            rate_code: DEFAULT_WALL_RATE.to_owned(),
            phase: None,
        };
        let mut wall_node = spec.to_pig_node(wall_id, vec![level_id])?;
        if let NodePayload::CustomJson(serde_json::Value::Object(ref mut obj)) = wall_node.payload {
            obj.insert(
                "location_line".to_owned(),
                serde_json::Value::String(location_line.code().to_owned()),
            );
        }
        commands.push(Command::UpsertNode { node: wall_node });

        let ts = self.next_timestamp();
        let record = self.bus.apply_batch(ActorId::new("author"), ts, commands)?;
        self.record_bus_commit(1);
        self.after_graph_mutation(&record.affected_nodes)?;
        self.select_node(Some(wall_id));
        self.status_message = format!("Created wall '{trimmed}' (#{})", wall_id.get());
        Ok(wall_id)
    }

    /// Removes all currently selected PIG nodes atomically via `Command::RemoveNode`, clearing
    /// selection and updating verification checks, scene BVH, and 5D BOQ.
    pub fn delete_selected(&mut self) -> Result<usize, AppError> {
        if self.selected.is_empty() {
            return Err(AppError::NoSelection);
        }
        // Remove in reverse topological order (highest id / dependents first) when multiple nodes
        // are selected simultaneously.
        let mut to_remove: Vec<NodeId> = self.selected.iter().copied().collect();
        to_remove.reverse();
        let count = to_remove.len();
        let commands: Vec<Command> = to_remove
            .into_iter()
            .map(|id| Command::RemoveNode { id })
            .collect();

        let ts = self.next_timestamp();
        let record = self.bus.apply_batch(ActorId::new("author"), ts, commands)?;
        self.record_bus_commit(1);
        self.selected.clear();
        self.selected_ids.clear();
        self.after_graph_mutation(&record.affected_nodes)?;
        self.status_message = format!("Deleted {count} element(s)");
        Ok(count)
    }

    /// Translates all currently selected PIG elements vertically by `dz_m` meters in a single
    /// atomic undoable [`CommandBus`] transaction.
    pub fn shift_selected_level_z(&mut self, dz_m: f64) -> Result<usize, AppError> {
        if !dz_m.is_finite() {
            return Err(AppError::InvalidInput(
                "level shift dz_m must be finite".to_owned(),
            ));
        }
        let nodes = self.active_selection_vec();
        if nodes.is_empty() {
            return Err(AppError::NoSelection);
        }
        let count = nodes.len();
        let ts = self.next_timestamp();
        let record = move_nodes(
            &mut self.bus,
            &self.pin_registry,
            &nodes,
            [0.0, 0.0, dz_m],
            ActorId::new("author"),
            ts,
        )?;
        self.record_bus_commit(1);
        self.after_graph_mutation(&record.affected_nodes)?;
        self.status_message = format!("Shifted {count} element(s) vertically by {dz_m:+.2} m");
        Ok(count)
    }

    /// Copies all currently selected PIG element IDs into the internal clipboard.
    pub fn copy_selected_to_clipboard(&mut self) -> Result<usize, AppError> {
        let nodes = self.active_selection_vec();
        if nodes.is_empty() {
            return Err(AppError::NoSelection);
        }
        let count = nodes.len();
        self.clipboard = nodes;
        self.status_message = format!("Copied {count} element(s) to clipboard");
        Ok(count)
    }

    /// Pastes all live clipboard elements offset by `(dx_m, dy_m, dz_m)` in a single undoable
    /// [`CommandBus`] transaction and selects the newly created element IDs.
    pub fn paste_clipboard_offset(
        &mut self,
        dx_m: f64,
        dy_m: f64,
        dz_m: f64,
    ) -> Result<Vec<NodeId>, AppError> {
        if !dx_m.is_finite() || !dy_m.is_finite() || !dz_m.is_finite() {
            return Err(AppError::InvalidInput(
                "paste offset coordinates must be finite".to_owned(),
            ));
        }
        let live_ids: Vec<NodeId> = self
            .clipboard
            .iter()
            .copied()
            .filter(|id| self.bus.graph().get(*id).is_some())
            .collect();
        if live_ids.is_empty() {
            return Err(AppError::InvalidInput("clipboard is empty".to_owned()));
        }
        let ts = self.next_timestamp();
        let (record, created) = copy_nodes(
            &mut self.bus,
            &live_ids,
            [dx_m, dy_m, dz_m],
            ActorId::new("author"),
            ts,
        )?;
        self.record_bus_commit(1);
        self.selected.clear();
        self.selected_ids.clear();
        for &id in &created {
            self.selected.insert(id);
            self.selected_ids.push(id);
        }
        self.after_graph_mutation(&record.affected_nodes)?;
        self.status_message = format!(
            "Pasted {} element(s) at offset ({dx_m:.2}, {dy_m:.2}, {dz_m:.2}) m",
            created.len()
        );
        Ok(created)
    }

    /// Computes the exact world-space endpoint `[x, y, z]` (meters) from [`Self::typed_dim`]
    /// relative to the active pending start point (or active level origin when unset).
    #[must_use]
    pub fn compute_typed_dimension_endpoint(&self) -> Option<[f64; 3]> {
        let length_mm: f64 = self.typed_dim.length_mm.trim().parse().ok()?;
        if !length_mm.is_finite() || length_mm <= 0.0 {
            return None;
        }
        let angle_trimmed = self.typed_dim.angle_deg.trim();
        let angle_deg: f64 = if angle_trimmed.is_empty() {
            0.0
        } else {
            angle_trimmed.parse().ok()?
        };
        if !angle_deg.is_finite() {
            return None;
        }
        let start = self
            .authoring
            .pending_start
            .unwrap_or([0.0, 0.0, self.active_level_z_m()]);
        let length_m = length_mm * 0.001;
        let rad = angle_deg.to_radians();
        Some([
            start[0] + length_m * rad.cos(),
            start[1] + length_m * rad.sin(),
            start[2],
        ])
    }

    /// Commits the active parametric placement tool (`DrawWall`, `PlaceBeam`, or `PlaceColumn`)
    /// using the exact typed length (mm) and angle (deg) in [`Self::typed_dim`].
    pub fn apply_typed_dimension(&mut self) -> Result<[f64; 3], AppError> {
        let length_mm: f64 = self.typed_dim.length_mm.trim().parse().map_err(|_| {
            AppError::InvalidInput("typed length_mm must be a positive number".to_owned())
        })?;
        if !length_mm.is_finite() || length_mm <= 0.0 {
            return Err(AppError::InvalidInput(
                "typed length_mm must be finite and greater than zero".to_owned(),
            ));
        }
        let angle_trimmed = self.typed_dim.angle_deg.trim();
        let angle_deg: f64 = if angle_trimmed.is_empty() {
            0.0
        } else {
            angle_trimmed.parse().map_err(|_| {
                AppError::InvalidInput("typed angle_deg must be a valid number".to_owned())
            })?
        };
        if !angle_deg.is_finite() {
            return Err(AppError::InvalidInput(
                "typed angle_deg must be finite".to_owned(),
            ));
        }

        let start = self
            .authoring
            .pending_start
            .unwrap_or([0.0, 0.0, self.active_level_z_m()]);
        let length_m = length_mm * 0.001;
        let rad = angle_deg.to_radians();
        let end = [
            start[0] + length_m * rad.cos(),
            start[1] + length_m * rad.sin(),
            start[2],
        ];

        match self.authoring.active_tool {
            AuthoringTool::DrawWall => {
                let name = format!("Wall-{}", self.next_node_id().get());
                let wall_id =
                    self.create_wall(&name, [start[0], start[1]], [end[0], end[1]], 3.2, 0.2)?;
                self.authoring.pending_start = None;
                self.authoring.preview_cursor = Some(end);
                self.status_message = format!(
                    "Created wall '{name}' (#{}) length {length_mm:.0} mm @ {angle_deg:.1}°",
                    wall_id.get()
                );
            }
            AuthoringTool::PlaceBeam => {
                let ts = self.next_timestamp();
                let level_id = self.placement_level_node_id();
                let mut overrides = BTreeMap::new();
                if let Some(def) = self.family_catalog.family("beam-rc-rect")
                    && let Some(t) = def.types.get("300x600")
                {
                    if t.parameters.contains_key("span_m") {
                        overrides.insert("span_m".to_owned(), FamilyParamValue::LengthM(length_m));
                    } else if t.parameters.contains_key("length_m") {
                        overrides
                            .insert("length_m".to_owned(), FamilyParamValue::LengthM(length_m));
                    }
                }
                let spec = PlaceInstanceSpec {
                    node_id: Some(self.next_node_id()),
                    name: None,
                    family_id: "beam-rc-rect".to_owned(),
                    type_id: "300x600".to_owned(),
                    host_node_id: None,
                    level_id,
                    origin: start,
                    rotation_rad: rad,
                    flipped: false,
                    instance_overrides: overrides,
                    phase: None,
                    adaptive_points: Vec::new(),
                };
                let (record, instance) = self.family_catalog.place_instance(
                    &mut self.bus,
                    spec,
                    ActorId::new("author"),
                    ts,
                )?;
                let msg = format!(
                    "Placed beam (#{}) length {length_mm:.0} mm @ {angle_deg:.1}°",
                    instance.node_id.get()
                );
                self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
                self.select_single_node(instance.node_id);
                self.authoring.pending_start = None;
                self.authoring.preview_cursor = Some(end);
                self.status_message = msg;
            }
            AuthoringTool::PlaceColumn => {
                let msg = self.place_family_with_overrides(
                    "col-rc-rect",
                    "400x400",
                    end,
                    false,
                    BTreeMap::new(),
                )?;
                self.authoring.pending_start = None;
                self.authoring.preview_cursor = Some(end);
                self.status_message = format!("{msg} (offset {length_mm:.0} mm @ {angle_deg:.1}°)");
            }
            _ => {
                return Err(AppError::InvalidInput(
                    "typed dimension requires Draw Wall, Place Beam, or Place Column tool"
                        .to_owned(),
                ));
            }
        }

        self.typed_dim.active = false;
        self.text_input_focused = false;
        Ok(end)
    }

    /// Commits a live two-way schedule edit for element `id` through [`CommandBus`], updating the
    /// PIG graph, 3D scene, 2D plan projection, and Merkle root hash.
    pub fn update_schedule_element_field(
        &mut self,
        id: NodeId,
        field: ScheduleField,
        raw_value: &str,
    ) -> Result<(), AppError> {
        let mut node =
            self.bus.graph().get(id).cloned().ok_or_else(|| {
                AppError::InvalidInput(format!("element #{} not found", id.get()))
            })?;

        match field {
            ScheduleField::Name => {
                let trimmed = raw_value.trim();
                if trimmed.is_empty() {
                    return Err(AppError::InvalidInput(
                        "element label cannot be empty".to_owned(),
                    ));
                }
                if node.name == trimmed {
                    return Ok(());
                }
                node.name = trimmed.to_owned();
                self.apply_command("schedule", Command::UpsertNode { node })?;
                self.status_message =
                    format!("Schedule updated #{} label -> '{trimmed}'", id.get());
                Ok(())
            }
            ScheduleField::SectionWidthMm => {
                let mm: f64 = raw_value.trim().parse().map_err(|_| {
                    AppError::InvalidInput(
                        "section width (mm) must be a positive number".to_owned(),
                    )
                })?;
                if !mm.is_finite() || !(10.0..=20_000.0).contains(&mm) {
                    return Err(AppError::InvalidInput(
                        "section width (mm) must be within 10..20000 mm".to_owned(),
                    ));
                }
                let val_m = mm * 0.001;
                let payload = match node.payload {
                    NodePayload::BoxSolid { origin, mut size } => {
                        if size[2] > size[0].max(size[1]) {
                            size[0] = val_m;
                        } else if size[0] >= size[1] {
                            size[1] = val_m;
                        } else {
                            size[0] = val_m;
                        }
                        NodePayload::BoxSolid { origin, size }
                    }
                    NodePayload::CylinderSolid {
                        origin,
                        axis,
                        height,
                        ..
                    } => NodePayload::CylinderSolid {
                        origin,
                        axis,
                        radius: val_m * 0.5,
                        height,
                    },
                    NodePayload::CustomJson(mut val) => {
                        if let Some(obj) = val.as_object_mut() {
                            if let Some(dims) = obj
                                .get_mut("dimensions_m")
                                .and_then(serde_json::Value::as_array_mut)
                                && !dims.is_empty()
                            {
                                dims[0] = serde_json::json!(val_m);
                            }
                            if let Some(params) = obj
                                .get_mut("params")
                                .and_then(serde_json::Value::as_object_mut)
                            {
                                params.insert("width_m".to_owned(), serde_json::json!(val_m));
                            }
                        }
                        NodePayload::CustomJson(val)
                    }
                    _ => {
                        return Err(AppError::InvalidInput(format!(
                            "element #{} does not expose a section width",
                            id.get()
                        )));
                    }
                };
                self.apply_command("schedule", Command::SetPayload { id, payload })?;
                self.status_message = format!("Schedule updated #{} width -> {mm:.0} mm", id.get());
                Ok(())
            }
            ScheduleField::SectionDepthMm => {
                let mm: f64 = raw_value.trim().parse().map_err(|_| {
                    AppError::InvalidInput(
                        "section depth (mm) must be a positive number".to_owned(),
                    )
                })?;
                if !mm.is_finite() || !(10.0..=20_000.0).contains(&mm) {
                    return Err(AppError::InvalidInput(
                        "section depth (mm) must be within 10..20000 mm".to_owned(),
                    ));
                }
                let val_m = mm * 0.001;
                let payload = match node.payload {
                    NodePayload::BoxSolid { origin, mut size } => {
                        if size[2] > size[0].max(size[1]) {
                            size[1] = val_m;
                        } else {
                            size[2] = val_m;
                        }
                        NodePayload::BoxSolid { origin, size }
                    }
                    NodePayload::CylinderSolid {
                        origin,
                        axis,
                        radius,
                        ..
                    } => NodePayload::CylinderSolid {
                        origin,
                        axis,
                        radius,
                        height: val_m,
                    },
                    NodePayload::CustomJson(mut val) => {
                        if let Some(obj) = val.as_object_mut() {
                            if let Some(dims) = obj
                                .get_mut("dimensions_m")
                                .and_then(serde_json::Value::as_array_mut)
                                && dims.len() >= 3
                            {
                                dims[2] = serde_json::json!(val_m);
                            }
                            if let Some(params) = obj
                                .get_mut("params")
                                .and_then(serde_json::Value::as_object_mut)
                            {
                                params.insert("depth_m".to_owned(), serde_json::json!(val_m));
                            }
                        }
                        NodePayload::CustomJson(val)
                    }
                    _ => {
                        return Err(AppError::InvalidInput(format!(
                            "element #{} does not expose a section depth",
                            id.get()
                        )));
                    }
                };
                self.apply_command("schedule", Command::SetPayload { id, payload })?;
                self.status_message = format!("Schedule updated #{} depth -> {mm:.0} mm", id.get());
                Ok(())
            }
        }
    }

    fn active_selection_vec(&self) -> Vec<NodeId> {
        if !self.selected_ids.is_empty() {
            self.selected_ids.clone()
        } else {
            self.selected.iter().copied().collect()
        }
    }

    /// Runs live Tier 2 multi-physics verification (`femr`, `electr`, `mepr`) on the current graph
    /// snapshot and records discipline results into [`VerificationPipeline`].
    pub fn run_tier2_verification(&mut self) -> Result<Tier2Report, AppError> {
        let snapshot = self.bus.snapshot();
        let current_rev = self.bus.graph().revision();
        let report = register_and_run_tier2_cpu(
            &snapshot,
            current_rev,
            &mut self.verification,
            &Tier2Config::default(),
        )?;
        let active_count = report.disciplines().iter().filter(|d| d.active).count();
        let diag_count = report.all_diagnostics().len();
        let verdict = if report.is_passed() { "PASS" } else { "FAIL" };
        if let Some(mp) = crate::multiphysics_detail::summarize_from_tier2(&report) {
            self.multiphysics_report = Some(mp);
        }
        self.last_tier2_report = Some(report.clone());
        self.recompute_overlay_states();
        self.bump_overlay_revision();
        self.status_message = format!(
            "Tier 2 physics ({verdict}): {active_count} active discipline(s), {diag_count} diagnostic(s)"
        );
        self.sync_domain_to_engine();
        Ok(report)
    }

    /// Runs the multiphysics audit across seismic response-spectrum, pushover ductility,
    /// shallow/pile foundations, ISO 52016-1 annual energy, Perez daylight autonomy, and
    /// ISO 3382 room acoustics.
    ///
    /// Uses active multiphysics specs from [`Self::last_tier2_report`] when present, otherwise
    /// evaluates the built-in reference suite via
    /// [`crate::multiphysics_detail::run_multiphysics_suite`].
    pub fn run_multiphysics_audit(
        &mut self,
    ) -> Result<crate::multiphysics_detail::MultiphysicsAuditReport, AppError> {
        let report = if let Some(live) = self
            .last_tier2_report
            .as_ref()
            .and_then(crate::multiphysics_detail::summarize_from_tier2)
        {
            live
        } else {
            crate::multiphysics_detail::run_multiphysics_suite().map_err(AppError::InvalidInput)?
        };
        self.multiphysics_report = Some(report.clone());
        self.status_message = report.summary_line();
        Ok(report)
    }

    /// Acquires exclusive ISO 19650 workset borrow leases on all currently selected PIG nodes.
    pub fn borrow_selected(&mut self) -> Result<usize, AppError> {
        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let ts = self.next_timestamp();
        let count = self.cde.borrow_nodes(&nodes, ts)?;
        self.status_message = self.cde.last_sync_summary.clone();
        self.recompute_overlay_states();
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        Ok(count)
    }

    /// Releases ISO 19650 workset borrow leases on selected nodes (or all leases held by the
    /// active actor when nothing is selected).
    pub fn release_selected(&mut self) -> Result<usize, AppError> {
        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let count = self.cde.release_nodes(&nodes)?;
        self.status_message = self.cde.last_sync_summary.clone();
        self.recompute_overlay_states();
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        Ok(count)
    }

    /// Evaluates the ISO 19650 CDE promotion gate for transitioning to `target`.
    #[must_use]
    pub fn check_cde_promotion(&self, target: CdeState) -> PromotionDecision {
        self.cde
            .check_promotion(&self.verification, self.bus.graph().revision(), 0, target)
    }

    /// Promotes the active ISO 19650 container to `target`, applying an optional waiver for
    /// `WIP -> Shared` when explicitly provided.
    pub fn promote_cde(
        &mut self,
        target: CdeState,
        waiver: Option<String>,
    ) -> Result<CdeState, AppError> {
        let rev = self.bus.graph().revision();
        let root_hash = self.bus.graph().root_hash();
        let ts = self.next_timestamp();
        let next = self.cde.promote(
            &mut self.verification,
            rev,
            0,
            root_hash,
            target,
            waiver,
            ts,
        )?;
        self.status_message = self.cde.last_sync_summary.clone();
        Ok(next)
    }

    pub(crate) fn lowest_level_datum(&self) -> Option<(NodeId, f64)> {
        let mut best: Option<(NodeId, f64)> = None;
        for node in self.bus.graph().nodes().values() {
            if let NodePayload::Level { elevation_m, .. } = node.payload
                && best.is_none_or(|(best_id, best_elev)| {
                    elevation_m < best_elev
                        || ((elevation_m - best_elev).abs() <= 1e-12 && node.id < best_id)
                })
            {
                best = Some((node.id, elevation_m));
            }
        }
        best
    }

    pub(crate) fn alloc_timestamp(&mut self) -> u64 {
        self.next_timestamp()
    }

    /// Returns the number of committed transactions available on the undo stack.
    #[must_use]
    pub const fn undo_depth(&self) -> usize {
        self.undo_depth
    }

    /// Returns the number of undone transactions available on the redo stack.
    #[must_use]
    pub const fn redo_depth(&self) -> usize {
        self.redo_depth
    }

    pub(crate) fn record_bus_commit(&mut self, count: usize) {
        self.undo_depth = if self.bus.can_undo() {
            self.undo_depth.saturating_add(count).max(1)
        } else {
            0
        };
        self.redo_depth = 0;
    }

    pub(crate) fn finish_external_mutation(
        &mut self,
        affected_nodes: &[NodeId],
        message: String,
    ) -> Result<(), AppError> {
        self.record_bus_commit(1);
        self.after_graph_mutation(affected_nodes)?;
        self.status_message = message;
        Ok(())
    }

    fn expand_world_bounds_with_families(&mut self, snapshot: &aecr_pig::PigSnapshot) {
        for node in snapshot.nodes.values() {
            let NodePayload::CustomJson(val) = &node.payload else {
                continue;
            };
            let Some(origin_arr) = val.get("origin").and_then(serde_json::Value::as_array) else {
                continue;
            };
            let Some(dims_arr) = val
                .get("dimensions_m")
                .and_then(serde_json::Value::as_array)
            else {
                continue;
            };
            if origin_arr.len() < 3 || dims_arr.len() < 3 {
                continue;
            }
            let (Some(ox), Some(oy), Some(oz)) = (
                origin_arr[0].as_f64(),
                origin_arr[1].as_f64(),
                origin_arr[2].as_f64(),
            ) else {
                continue;
            };
            let (Some(dx), Some(dy), Some(dz)) = (
                dims_arr[0].as_f64(),
                dims_arr[1].as_f64(),
                dims_arr[2].as_f64(),
            ) else {
                continue;
            };
            if ![ox, oy, oz, dx, dy, dz].iter().all(|v| v.is_finite()) {
                continue;
            }
            let rot = val
                .get("rotation_rad")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);
            let pad_xy = if val
                .get("family_id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|fid| fid.contains("gable"))
            {
                0.65
            } else {
                0.0
            };
            let (s, c) = rot.sin_cos();
            for (rx, ry) in [
                (-pad_xy, -pad_xy),
                (dx + pad_xy, -pad_xy),
                (dx + pad_xy, dy + pad_xy),
                (-pad_xy, dy + pad_xy),
            ] {
                let wx = ox + rx * c - ry * s;
                let wy = oy + rx * s + ry * c;
                if self.world_bounds.is_empty() {
                    self.world_bounds.min = [wx, wy, oz];
                    self.world_bounds.max = [wx, wy, oz + dz];
                } else {
                    self.world_bounds.min[0] = self.world_bounds.min[0].min(wx);
                    self.world_bounds.min[1] = self.world_bounds.min[1].min(wy);
                    self.world_bounds.min[2] = self.world_bounds.min[2].min(oz);
                    self.world_bounds.max[0] = self.world_bounds.max[0].max(wx);
                    self.world_bounds.max[1] = self.world_bounds.max[1].max(wy);
                    self.world_bounds.max[2] = self.world_bounds.max[2].max(oz + dz + 0.25);
                }
            }
        }
    }

    /// Returns the dynamic `f64` origin shift subtracted prior to `f32` GPU/CPU tessellation
    /// so geodetic coordinates preserve sub-millimeter precision.
    #[must_use]
    pub fn effective_origin_shift_m(&self) -> [f64; 3] {
        let base = self.bus.graph().shared_coords().project_base_point_m;
        if vec3_mag(base) > 100.0 {
            return base;
        }
        if let Some(centroid) = graph_node_centroid_m(self.bus.graph())
            && vec3_mag(centroid) > 1_000.0
        {
            return centroid;
        }
        [0.0; 3]
    }

    /// Re-evaluates dirty B-Rep solids, rebuilds the CPU [`SceneBvh`], updates overlay badges, and
    /// recompiles the 5D BOQ.
    pub fn rebuild_cpu_scene(&mut self) -> Result<(), AppError> {
        let _ = self.cadr_cache.eval_dirty(self.bus.graph())?;
        let snapshot = self.bus.snapshot();
        let origin_shift_m = self.effective_origin_shift_m();
        let cpu_dev = CpuDevice::new();
        let (mesh, bvh) = SceneBuilder::new(&snapshot, &self.cadr_cache)
            .with_diff_session(&self.diff_session)
            .with_verification(&self.verification)
            .with_selected(&self.selected)
            .with_origin_shift(origin_shift_m)
            .build_with_bvh::<CpuRuntime>(&cpu_dev)?;

        self.world_bounds = mesh.world_bounds;
        self.expand_world_bounds_with_families(&snapshot);
        self.two_level_bvh = build_two_level_bvh_from_scene_mesh(&mesh);
        self.bvh = bvh;
        self.recompute_overlay_states();
        self.recompile_boq()?;
        self.bump_geometry_revision();
        Ok(())
    }

    /// Applies one [`Command`] through the single-authority [`BimSessionEngine`], updates
    /// verification staleness, and synchronizes derived CPU/BVH/BOQ caches.
    pub fn apply_command(&mut self, actor: &str, command: Command) -> Result<(), AppError> {
        self.ensure_engine_bus_synced();
        let outcome = self
            .engine
            .apply_atomic_batch(actor, "UI Edit", vec![command], None)?;
        let affected: Vec<NodeId> = outcome.affected_nodes.iter().copied().map(NodeId).collect();
        self.engine.write_world(|w| {
            w.verification.mark_stale_for_nodes(&affected);
            let rev = w.bus.graph().revision();
            record_tier1_pass(&mut w.verification, rev);
        });
        self.sync_from_engine()?;
        self.status_message = format!(
            "Committed rev {} ({} node(s) affected)",
            self.bus.graph().revision().get(),
            outcome.affected_nodes.len()
        );
        Ok(())
    }

    /// Replaces the [`NodePayload`] of `id` via `Command::SetPayload`.
    pub fn set_payload(&mut self, id: NodeId, payload: NodePayload) -> Result<(), AppError> {
        self.apply_command("inspector", Command::SetPayload { id, payload })
    }

    /// Undoes the latest committed transaction on the single-authority [`BimSessionEngine`].
    pub fn undo(&mut self) -> Result<(), AppError> {
        self.ensure_engine_bus_synced();
        let outcome = self.engine.undo()?;
        let affected: Vec<NodeId> = outcome.affected_nodes.iter().copied().map(NodeId).collect();
        self.engine.write_world(|w| {
            w.verification.mark_stale_for_nodes(&affected);
            let rev = w.bus.graph().revision();
            record_tier1_pass(&mut w.verification, rev);
        });
        self.sync_from_engine()?;
        self.status_message = format!("Undo -> rev {}", self.bus.graph().revision().get());
        Ok(())
    }

    /// Redoes the most recently undone transaction on the single-authority [`BimSessionEngine`].
    pub fn redo(&mut self) -> Result<(), AppError> {
        self.ensure_engine_bus_synced();
        let outcome = self.engine.redo()?;
        let affected: Vec<NodeId> = outcome.affected_nodes.iter().copied().map(NodeId).collect();
        self.engine.write_world(|w| {
            w.verification.mark_stale_for_nodes(&affected);
            let rev = w.bus.graph().revision();
            record_tier1_pass(&mut w.verification, rev);
        });
        self.sync_from_engine()?;
        self.status_message = format!("Redo -> rev {}", self.bus.graph().revision().get());
        Ok(())
    }

    /// Replaces the active selection with `id` (or clears selection when `None`).
    pub fn select_node(&mut self, id: Option<NodeId>) {
        self.selected.clear();
        self.selected_ids.clear();
        if let Some(node_id) = id {
            self.selected.insert(node_id);
            self.selected_ids.push(node_id);
            if let Some(node) = self.bus.graph().get(node_id) {
                self.status_message = format!("Selected {} (#{})", node.name, node_id.get());
            } else {
                self.status_message = format!("Selected node #{}", node_id.get());
            }
        } else {
            self.status_message = "Selection cleared".to_owned();
        }
        self.recompute_overlay_states();
        self.bump_overlay_revision();
        self.sync_selection_to_engine();
    }

    /// Selects a single PIG node, replacing any prior multi-selection.
    pub fn select_single_node(&mut self, id: NodeId) {
        self.select_node(Some(id));
    }

    /// Toggles membership of `id` in the active selection set (`Shift+Click` behavior).
    pub fn toggle_select_node(&mut self, id: NodeId) {
        if self.selected.remove(&id) {
            self.selected_ids.retain(|&existing| existing != id);
        } else {
            self.selected.insert(id);
            if !self.selected_ids.contains(&id) {
                self.selected_ids.push(id);
            }
        }
        if self.selected_ids.len() > 1 {
            self.status_message = format!("Selected {} elements", self.selected_ids.len());
        } else if let Some(primary) = self.selected_ids.last().copied() {
            if let Some(node) = self.bus.graph().get(primary) {
                self.status_message = format!("Selected {} (#{})", node.name, primary.get());
            } else {
                self.status_message = format!("Selected node #{}", primary.get());
            }
        } else {
            self.status_message = "Selection cleared".to_owned();
        }
        self.recompute_overlay_states();
        self.bump_overlay_revision();
        self.sync_selection_to_engine();
    }

    /// Returns the primary selected [`NodeId`], if any.
    #[inline]
    pub fn primary_selected(&self) -> Option<NodeId> {
        self.selected_ids
            .last()
            .copied()
            .or_else(|| self.selected.iter().next().copied())
    }

    /// Isolates `ids` via [`VisibilityMode::AllowList`] without rebuilding scene geometry.
    pub fn isolate_nodes(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        let allowed: HashSet<NodeId> = ids.into_iter().collect();
        let count = allowed.len();
        self.visibility = VisibilityMode::AllowList(allowed);
        if let Some(hovered) = self.hovered_id
            && self.visibility.is_hidden(hovered)
        {
            self.hovered_id = None;
        }
        self.status_message = format!("Isolated {count} element(s)");
        self.bump_overlay_revision();
    }

    /// Isolates the currently selected elements via [`VisibilityMode::AllowList`] without
    /// rebuilding scene geometry.
    pub fn isolate_selected(&mut self) {
        if self.selected.is_empty() {
            self.status_message = "Select elements to isolate".to_owned();
            return;
        }
        let ids: Vec<NodeId> = self.selected.iter().copied().collect();
        self.isolate_nodes(ids);
    }

    /// Hides the currently selected elements via [`VisibilityMode`] without rebuilding geometry.
    pub fn hide_selected(&mut self) {
        if self.selected.is_empty() {
            self.status_message = "Select elements to hide".to_owned();
            return;
        }
        let hidden_count = self.selected.len();
        match &mut self.visibility {
            VisibilityMode::All => {
                self.visibility = VisibilityMode::DenyList(self.selected.iter().copied().collect());
            }
            VisibilityMode::DenyList(denied) => {
                denied.extend(self.selected.iter().copied());
            }
            VisibilityMode::AllowList(allowed) => {
                for id in &self.selected {
                    allowed.remove(id);
                }
            }
        }
        if let Some(hovered) = self.hovered_id
            && self.visibility.is_hidden(hovered)
        {
            self.hovered_id = None;
        }
        self.selected.clear();
        self.selected_ids.clear();
        self.recompute_overlay_states();
        self.status_message = format!("Hid {hidden_count} element(s)");
        self.bump_overlay_revision();
        self.sync_selection_to_engine();
    }

    /// Restores visibility of all elements (`VisibilityMode::All`) without rebuilding geometry.
    pub fn show_all(&mut self) {
        if self.visibility == VisibilityMode::All {
            return;
        }
        self.visibility = VisibilityMode::All;
        self.status_message = "Showing all elements".to_owned();
        self.bump_overlay_revision();
    }

    fn pick_scene_screen(&self, x_px: f64, y_px: f64) -> Result<Option<PickHit>, AppError> {
        let (w, h) = self.viewport_size;
        let wf = f64::from(w.max(1));
        let hf = f64::from(h.max(1));
        let active_section = self.section_enabled.then_some(&self.section_box);
        let hit = if let Some(ref tl) = self.two_level_bvh {
            tl.pick_from_screen(
                &self.camera,
                x_px,
                y_px,
                wf,
                hf,
                active_section,
                Some(&self.visibility),
            )?
        } else {
            self.bvh.pick_from_screen_filtered(
                &self.camera,
                x_px,
                y_px,
                wf,
                hf,
                active_section,
                Some(&self.visibility),
            )?
        };
        Ok(hit)
    }

    /// Casts a world-space picking ray from viewport pixel `(x_px, y_px)` against [`TwoLevelBvh`]
    /// (with fallback to [`SceneBvh`]).
    pub fn pick_at(&mut self, x_px: f64, y_px: f64) -> Result<Option<NodeId>, AppError> {
        self.pick_at_with_modifiers(x_px, y_px, false)
    }

    /// Casts a world-space picking ray from viewport pixel `(x_px, y_px)` against [`TwoLevelBvh`]
    /// (with fallback to [`SceneBvh`]), toggling membership when `shift` is held.
    pub fn pick_at_with_modifiers(
        &mut self,
        x_px: f64,
        y_px: f64,
        shift: bool,
    ) -> Result<Option<NodeId>, AppError> {
        let hit = self.pick_scene_screen(x_px, y_px)?;
        let picked = hit.map(|h| h.node_id);
        if shift {
            if let Some(node_id) = picked {
                self.toggle_select_node(node_id);
            }
        } else {
            self.select_node(picked);
        }
        Ok(picked)
    }

    /// Updates [`Self::hovered_id`] by ray-picking against [`TwoLevelBvh`] (or [`SceneBvh`]) at
    /// pixel `(x_px, y_px)` without mutating selection or triggering full-tree overlay recomputation.
    pub fn hover_at(&mut self, x_px: f64, y_px: f64) -> Option<NodeId> {
        let picked = self
            .pick_scene_screen(x_px, y_px)
            .ok()
            .flatten()
            .map(|hit| hit.node_id);
        self.hovered_id = picked;
        picked
    }

    /// Returns a fine-grained [`CameraSignalState`] snapshot synchronized with `self`.
    #[must_use]
    pub fn camera_signal_state(&self) -> CameraSignalState {
        CameraSignalState::from_app_state(self)
    }

    /// Returns a fine-grained [`SelectionSignalState`] snapshot synchronized with `self`.
    #[must_use]
    pub fn selection_signal_state(&self) -> SelectionSignalState {
        SelectionSignalState::from_app_state(self)
    }

    /// Loads a 2D [`DxfUnderlay`] for tracing in `PlanViewportPane`.
    pub fn load_dxf_underlay(&mut self, underlay: DxfUnderlay) {
        let seg_count = underlay.segments.len();
        let name = underlay.name.clone();
        self.dxf_underlay = Some(underlay);
        self.status_message = format!("Loaded DXF underlay '{name}' ({seg_count} segments)");
        self.bump_overlay_revision();
    }

    /// Loads the built-in architectural demo 2D DXF underlay aligned to the active building grid.
    pub fn load_demo_dxf_underlay(&mut self) -> Result<String, AppError> {
        let underlay = DxfUnderlay::demo_architectural_underlay()?;
        let seg_count = underlay.segments.len();
        let name = underlay.name.clone();
        self.dxf_underlay = Some(underlay);
        let msg = format!("Loaded demo DXF underlay '{name}' ({seg_count} segments)");
        self.status_message = msg.clone();
        self.bump_overlay_revision();
        Ok(msg)
    }

    /// Toggles visibility of the loaded 2D DXF underlay (loading the demo underlay if none exists).
    pub fn toggle_dxf_underlay(&mut self) -> String {
        if let Some(ref mut underlay) = self.dxf_underlay {
            underlay.visible = !underlay.visible;
            let state_label = if underlay.visible { "shown" } else { "hidden" };
            let msg = format!("DXF underlay '{}': {state_label}", underlay.name);
            self.status_message = msg.clone();
            self.bump_overlay_revision();
            msg
        } else {
            match self.load_demo_dxf_underlay() {
                Ok(msg) => msg,
                Err(err) => {
                    let msg = format!("DXF underlay error: {err}");
                    self.status_message = msg.clone();
                    msg
                }
            }
        }
    }

    /// Orbits the camera by pointer drag `(dx_px, dy_px)`.
    pub fn orbit_by(&mut self, dx_px: f64, dy_px: f64) -> Result<(), AppError> {
        self.camera.orbit(
            -dx_px * ORBIT_SENSITIVITY_RAD_PER_PX,
            dy_px * ORBIT_SENSITIVITY_RAD_PER_PX,
        )?;
        self.bump_camera_revision();
        Ok(())
    }

    /// Pans the camera target in screen-aligned coordinates by `(dx_px, dy_px)`.
    pub fn pan_by(&mut self, dx_px: f64, dy_px: f64) -> Result<(), AppError> {
        let scale = self.camera.distance * PAN_FACTOR;
        self.camera.pan(-dx_px * scale, dy_px * scale)?;
        self.bump_camera_revision();
        Ok(())
    }

    /// Zooms the camera by continuous wheel notches `notches` (positive zooms out, negative zooms in)
    /// using smooth exponential scaling `1.12_f64.powf(notches.clamp(-3.0, 3.0))`.
    pub fn zoom_by(&mut self, notches: f64) -> Result<(), AppError> {
        if !notches.is_finite() || notches.abs() < 1e-9 {
            return Ok(());
        }
        let factor = 1.12_f64.powf(notches.clamp(-3.0, 3.0));
        self.camera.zoom(factor)?;
        self.bump_camera_revision();
        Ok(())
    }

    /// Fits the camera to the active scene `world_bounds`.
    pub fn fit_view(&mut self) -> Result<(), AppError> {
        if self.world_bounds.is_empty() {
            return Ok(());
        }
        let (w, h) = self.viewport_size;
        let aspect = f64::from(w.max(1)) / f64::from(h.max(1));
        self.camera.fit_bounds(self.world_bounds, aspect)?;
        self.bump_camera_revision();
        self.status_message = "Camera fitted to scene bounds".to_owned();
        Ok(())
    }

    /// Sets the active 3D viewport camera [`NavigationMode`].
    pub fn set_navigation_mode(&mut self, mode: NavigationMode) {
        self.navigation_mode = mode;
        if mode == NavigationMode::Walk {
            let _ = self.step_camera_walk_fly(0.0, 0.0, 0.0, 0.0, 0.0);
        }
        self.status_message = format!("Camera navigation: {}", mode.label());
        self.bump_camera_revision();
    }

    /// Steps the camera in [`NavigationMode::Walk`] or [`NavigationMode::Fly`] mode.
    ///
    /// - In `Walk` mode: translates horizontally along the projected camera `forward`/`right`
    ///   vectors while locking eye elevation to `active_level_z_m() + 1.65 m`.
    /// - In `Fly` mode: translates freely in 3D along the full camera basis (`forward`, `right`, `up`).
    pub fn step_camera_walk_fly(
        &mut self,
        forward: f64,
        right: f64,
        up: f64,
        yaw_delta: f64,
        pitch_delta: f64,
    ) -> Result<(), AppError> {
        let next_yaw = self.camera.yaw_rad + yaw_delta;
        let next_pitch = (self.camera.pitch_rad + pitch_delta).clamp(-1.48, 1.48);
        let dist = self.camera.distance.max(0.5);
        let basis_cam = OrbitCamera::new(
            [0.0, 0.0, 0.0],
            next_yaw,
            next_pitch,
            1.0,
            self.camera.projection,
        )?;
        let fwd = basis_cam.forward();
        let right_vec = normalize3_f64_or(cross3_f64(fwd, [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]);
        let up_vec = normalize3_f64_or(cross3_f64(right_vec, fwd), [0.0, 0.0, 1.0]);

        let mut eye = self.camera.eye();
        match self.navigation_mode {
            NavigationMode::Walk => {
                let fwd_xy = normalize3_f64_or([fwd[0], fwd[1], 0.0], [1.0, 0.0, 0.0]);
                let right_xy =
                    normalize3_f64_or([right_vec[0], right_vec[1], 0.0], [0.0, 1.0, 0.0]);
                eye[0] += fwd_xy[0] * forward + right_xy[0] * right;
                eye[1] += fwd_xy[1] * forward + right_xy[1] * right;
                eye[2] = self.active_level_z_m() + 1.65;
            }
            NavigationMode::Fly | NavigationMode::Orbit => {
                eye[0] += fwd[0] * forward + right_vec[0] * right + up_vec[0] * up;
                eye[1] += fwd[1] * forward + right_vec[1] * right + up_vec[1] * up;
                eye[2] += fwd[2] * forward + right_vec[2] * right + up_vec[2] * up;
            }
        }

        let target = [
            eye[0] + fwd[0] * dist,
            eye[1] + fwd[1] * dist,
            eye[2] + fwd[2] * dist,
        ];
        self.camera = OrbitCamera::new(target, next_yaw, next_pitch, dist, self.camera.projection)?;
        self.bump_camera_revision();
        Ok(())
    }

    /// Sets the active [`AppearanceProfile`] preset for per-element RGBA overrides.
    pub fn set_appearance_profile(&mut self, profile: AppearanceProfile) {
        self.appearance_profile = profile;
        self.status_message = format!("Appearance profile: {}", profile.label());
        self.bump_overlay_revision();
    }

    /// Replaces the custom [`AppearanceRule`] list for per-category RGBA overrides.
    pub fn set_appearance_rules(&mut self, rules: Vec<AppearanceRule>) {
        self.appearance_rules = rules;
        self.status_message = format!("Appearance rules updated ({})", self.appearance_rules.len());
        self.bump_overlay_revision();
    }

    /// Toggles the 3D point-to-point [`MeasureState`] tool on or off.
    pub fn toggle_measure_tool(&mut self) {
        self.set_measure_active(!self.measure.active);
    }

    /// Explicitly activates or deactivates the 3D point-to-point [`MeasureState`] tool.
    pub fn set_measure_active(&mut self, active: bool) {
        self.measure.active = active;
        if !active {
            self.measure.start_m = None;
            self.measure.end_m = None;
            self.status_message = "3D Measure tool closed".to_owned();
        } else {
            self.status_message = "Measure 3D: click start point".to_owned();
        }
        self.bump_overlay_revision();
    }

    /// Records a 3D world point in meters for the active [`MeasureState`] tool.
    pub fn record_measure_point(&mut self, pt_m: [f64; 3]) -> Option<MeasureResult> {
        if self.measure.start_m.is_none() || self.measure.end_m.is_some() {
            self.measure.start_m = Some(pt_m);
            self.measure.end_m = None;
            self.status_message = format!(
                "Measure start ({:.2}, {:.2}, {:.2}) m — click end point",
                pt_m[0], pt_m[1], pt_m[2]
            );
            self.bump_overlay_revision();
            return None;
        }
        self.measure.end_m = Some(pt_m);
        let res = self.measure.result();
        if let Some(readout) = self.measure.format_readout() {
            self.status_message = format!("Measure: {readout}");
        }
        self.bump_overlay_revision();
        res
    }

    /// Picks a 3D world point from viewport pixel `(x_px, y_px)` for the active [`MeasureState`] tool.
    pub fn pick_measure_at(&mut self, x_px: f64, y_px: f64) -> Result<Option<[f64; 3]>, AppError> {
        let (w, h) = self.viewport_size;
        let wf = f64::from(w.max(1));
        let hf = f64::from(h.max(1));
        let picked_pt = if let Some(hit) = self.pick_scene_screen(x_px, y_px)? {
            Some(hit.hit_point)
        } else {
            let ray = self.camera.screen_to_world_ray(x_px, y_px, wf, hf)?;
            crate::authoring::ray_intersect_z_plane(&ray, self.active_level_z_m())
        };
        if let Some(pt) = picked_pt {
            let _ = self.record_measure_point(pt);
        }
        Ok(picked_pt)
    }

    /// Sets the active viewport [`RenderMode`].
    pub fn set_render_mode(&mut self, mode: RenderMode) {
        self.render_mode = mode;
        self.bump_scene_revision();
        self.status_message = format!("Render mode: {mode:?}");
    }

    /// Toggles the camera between Perspective and Orthographic projections.
    pub fn toggle_projection(&mut self) -> Result<(), AppError> {
        let next = match self.camera.projection {
            ProjectionMode::Perspective { .. } => ProjectionMode::Orthographic {
                half_height: (self.camera.distance * 0.4).max(0.5),
            },
            ProjectionMode::Orthographic { .. } => ProjectionMode::Perspective {
                fov_y_rad: FRAC_PI_4,
            },
        };
        self.camera.set_projection(next)?;
        self.bump_scene_revision();
        self.status_message = match next {
            ProjectionMode::Perspective { .. } => "Projection: Perspective".to_owned(),
            ProjectionMode::Orthographic { .. } => "Projection: Orthographic".to_owned(),
        };
        Ok(())
    }

    /// Toggles the 6-face [`SectionBox`] clipping volume on or off.
    pub fn toggle_section_box(&mut self) {
        self.section_enabled = !self.section_enabled;
        self.bump_camera_revision();
        self.status_message = if self.section_enabled {
            "Section box enabled".to_owned()
        } else {
            "Section box disabled".to_owned()
        };
    }

    /// Updates the coordinate of section box face `face` (`0..6`) in meters.
    pub fn set_section_face_offset(&mut self, face: usize, offset_m: f64) -> Result<(), AppError> {
        self.section_box.set_face_offset(face, offset_m)?;
        self.bump_camera_revision();
        Ok(())
    }

    /// Enables or disables clipping plane `face` (`0..6`) on the section box.
    pub fn set_section_face_active(&mut self, face: usize, enabled: bool) -> Result<(), AppError> {
        self.section_box.set_face_active(face, enabled)?;
        self.bump_camera_revision();
        Ok(())
    }

    /// Nudges the `+X`, `+Y`, or `+Z` max face (`axis` in `0..3`) of the section box by `delta_m`,
    /// clamping smoothly within `[min + 0.50 m, world_max + 0.50 m]`.
    pub fn adjust_section_face_max(&mut self, axis: usize, delta_m: f64) -> Result<f64, AppError> {
        if axis >= 3 {
            return Err(AppError::InvalidInput(format!(
                "section axis {axis} out of range 0..3"
            )));
        }
        if !delta_m.is_finite() {
            return Err(AppError::InvalidInput(format!(
                "section offset delta must be finite, got {delta_m}"
            )));
        }
        let face = 2 * axis + 1;
        let min_limit = self.section_box.min[axis] + 0.50;
        let max_limit = if self.world_bounds.is_empty() {
            100.0
        } else {
            self.world_bounds.max[axis] + 0.50
        }
        .max(min_limit);
        let next = (self.section_box.max[axis] + delta_m).clamp(min_limit, max_limit);
        self.section_box.set_face_active(face, true)?;
        self.section_box.set_face_offset(face, next)?;
        let axis_lbl = match axis {
            0 => "X",
            1 => "Y",
            _ => "Z",
        };
        self.status_message = format!("Section {axis_lbl} Max: {next:.2} m");
        self.bump_camera_revision();
        Ok(next)
    }

    /// Resets the section box bounds back to the full scene `world_bounds`.
    pub fn reset_section_box(&mut self) -> Result<(), AppError> {
        if !self.world_bounds.is_empty() {
            self.section_box = SectionBox::from_aabb(self.world_bounds)?;
        }
        self.status_message = "Section box cutaway reset".to_owned();
        self.bump_camera_revision();
        Ok(())
    }

    /// Marks staged AI diff group `id` as accepted.
    pub fn accept_diff_group(&mut self, id: u64) -> Result<(), AppError> {
        self.diff_session.accept_group(id)?;
        self.rebuild_cpu_scene()?;
        self.sync_to_engine();
        self.status_message = format!("Accepted AI diff group #{id}");
        Ok(())
    }

    /// Marks staged AI diff group `id` as rejected.
    pub fn reject_diff_group(&mut self, id: u64) -> Result<(), AppError> {
        self.diff_session.reject_group(id)?;
        self.rebuild_cpu_scene()?;
        self.sync_to_engine();
        self.status_message = format!("Rejected AI diff group #{id}");
        Ok(())
    }

    /// Discards staged AI diff group `id` from [`Self::diff_session`] completely.
    pub fn discard_diff_group(&mut self, id: u64) -> Result<(), AppError> {
        let existing: Vec<_> = self.diff_session.groups().to_vec();
        if !existing.iter().any(|g| g.id == id) {
            return Err(AppError::InvalidInput(format!(
                "AI diff group #{id} not found"
            )));
        }
        let mut rebuilt = SpatialDiffSession::new();
        for g in existing {
            if g.id == id {
                continue;
            }
            let new_id = rebuilt
                .stage_commands(
                    g.label,
                    g.commands,
                    &self.bus,
                    Some(&self.rate_book),
                    Some(&self.region),
                )?
                .id;
            match g.status {
                DiffReviewStatus::Pending => {}
                DiffReviewStatus::Accepted => rebuilt.accept_group(new_id)?,
                DiffReviewStatus::Rejected => rebuilt.reject_group(new_id)?,
            }
        }
        self.diff_session = rebuilt;
        self.rebuild_cpu_scene()?;
        self.sync_to_engine();
        self.status_message = format!("Discarded AI diff group #{id}");
        Ok(())
    }

    /// Re-previews staged AI diff group `id` against the current live PIG graph and resets it to `Pending`.
    pub fn repreview_diff_group(&mut self, id: u64) -> Result<(), AppError> {
        let existing: Vec<_> = self.diff_session.groups().to_vec();
        if !existing.iter().any(|g| g.id == id) {
            return Err(AppError::InvalidInput(format!(
                "AI diff group #{id} not found"
            )));
        }
        let mut rebuilt = SpatialDiffSession::new();
        for g in existing {
            let was_target = g.id == id;
            let status = g.status;
            let new_id = rebuilt
                .stage_commands(
                    g.label,
                    g.commands,
                    &self.bus,
                    Some(&self.rate_book),
                    Some(&self.region),
                )?
                .id;
            if !was_target {
                match status {
                    DiffReviewStatus::Pending => {}
                    DiffReviewStatus::Accepted => rebuilt.accept_group(new_id)?,
                    DiffReviewStatus::Rejected => rebuilt.reject_group(new_id)?,
                }
            }
        }
        self.diff_session = rebuilt;
        self.rebuild_cpu_scene()?;
        self.sync_to_engine();
        self.status_message = format!(
            "Re-previewed AI diff group #{id} at rev {}",
            self.bus.graph().revision().get()
        );
        Ok(())
    }

    /// Commits all accepted AI diff groups atomically through [`BimSessionEngine`].
    pub fn commit_accepted_diffs(&mut self) -> Result<(), AppError> {
        self.ensure_engine_bus_synced();
        let diff_matches = self
            .engine
            .read_world(|w| w.diff_session.groups() == self.diff_session.groups());
        if !diff_matches {
            self.sync_to_engine();
        }
        let committed = self
            .engine
            .commit_accepted_spatial_diffs("ai-approved", "Commit accepted Spatial Diff groups")?;
        if let Some(outcome) = committed {
            let affected: Vec<NodeId> =
                outcome.affected_nodes.iter().copied().map(NodeId).collect();
            self.engine.write_world(|w| {
                w.verification.mark_stale_for_nodes(&affected);
                let rev = w.bus.graph().revision();
                record_tier1_pass(&mut w.verification, rev);
            });
            self.sync_from_engine()?;
            self.status_message = format!(
                "Committed AI diff at rev {} ({} node(s))",
                self.bus.graph().revision().get(),
                outcome.affected_nodes.len()
            );
        } else {
            self.status_message = "No accepted AI diff groups to commit".to_owned();
        }
        Ok(())
    }

    /// Context-sensitive Spacebar rotate/flip: rotates `90°` in `PlaceFamily`, flips
    /// [`WallLocationLine`] in `DrawWall`, or rotates selected elements `90°` in XY.
    pub fn space_rotate_or_flip(&mut self) -> Result<(), AppError> {
        match self.authoring.active_tool {
            AuthoringTool::PlaceFamily => {
                let next = (self.placement_rotation_deg + 90) % 360;
                self.set_placement_rotation_deg(next);
                Ok(())
            }
            AuthoringTool::DrawWall => {
                let next = self.authoring.wall_location_line.flip();
                self.authoring.wall_location_line = next;
                self.status_message = format!("Wall location line: {}", next.label());
                self.bump_overlay_revision();
                Ok(())
            }
            _ => {
                let nodes = self.active_selection_vec();
                if nodes.is_empty() {
                    self.status_message =
                        "Spacebar: select element or activate Wall / Family tool to rotate/flip"
                            .to_owned();
                    return Ok(());
                }

                // Compute centroid pivot of selected elements.
                let mut sum_x = 0.0_f64;
                let mut sum_y = 0.0_f64;
                let mut count = 0_usize;
                for &id in &nodes {
                    if let Some(node) = self.bus.graph().get(id) {
                        match &node.payload {
                            NodePayload::BoxSolid { origin, size } => {
                                sum_x += origin[0] + size[0] * 0.5;
                                sum_y += origin[1] + size[1] * 0.5;
                                count += 1;
                            }
                            NodePayload::CylinderSolid { origin, .. } => {
                                sum_x += origin[0];
                                sum_y += origin[1];
                                count += 1;
                            }
                            NodePayload::CustomJson(val) => {
                                if let Ok(wall) = WallSpec::deserialize(val) {
                                    sum_x += (wall.start[0] + wall.end[0]) * 0.5;
                                    sum_y += (wall.start[1] + wall.end[1]) * 0.5;
                                    count += 1;
                                } else if let Some(arr) =
                                    val.get("origin").and_then(serde_json::Value::as_array)
                                    && arr.len() >= 2
                                    && let (Some(ox), Some(oy)) = (arr[0].as_f64(), arr[1].as_f64())
                                {
                                    sum_x += ox;
                                    sum_y += oy;
                                    count += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                let pivot = if count > 0 {
                    [sum_x / count as f64, sum_y / count as f64]
                } else {
                    [0.0, 0.0]
                };

                // Separate family CustomJson nodes with `rotation_rad` from solids/walls handled by `rotate_nodes`.
                let mut solid_or_wall_nodes = Vec::new();
                let mut family_rot_updates: Vec<(NodeId, NodePayload)> = Vec::new();
                for &id in &nodes {
                    let Some(node) = self.bus.graph().get(id) else {
                        continue;
                    };
                    if let NodePayload::CustomJson(val) = &node.payload
                        && WallSpec::deserialize(val).is_err()
                        && val.get("family_id").is_some()
                    {
                        if self.pin_registry.is_pinned(id) {
                            return Err(AppError::InvalidInput(format!(
                                "element #{} is pinned",
                                id.get()
                            )));
                        }
                        let mut next_val = val.clone();
                        if let Some(obj) = next_val.as_object_mut() {
                            let prev_rad = obj
                                .get("rotation_rad")
                                .and_then(serde_json::Value::as_f64)
                                .unwrap_or(0.0);
                            obj.insert(
                                "rotation_rad".to_owned(),
                                serde_json::json!(prev_rad + FRAC_PI_2),
                            );
                        }
                        family_rot_updates.push((id, NodePayload::CustomJson(next_val)));
                    } else {
                        solid_or_wall_nodes.push(id);
                    }
                }

                let mut affected = Vec::new();
                if !solid_or_wall_nodes.is_empty() {
                    let ts = self.next_timestamp();
                    let record = rotate_nodes(
                        &mut self.bus,
                        &self.pin_registry,
                        &solid_or_wall_nodes,
                        pivot,
                        FRAC_PI_2,
                        ActorId::new("author"),
                        ts,
                    )?;
                    affected.extend(record.affected_nodes);
                    self.record_bus_commit(1);
                }
                if !family_rot_updates.is_empty() {
                    let ts = self.next_timestamp();
                    let commands: Vec<Command> = family_rot_updates
                        .into_iter()
                        .map(|(id, payload)| Command::SetPayload { id, payload })
                        .collect();
                    let record = self.bus.apply_batch(ActorId::new("author"), ts, commands)?;
                    affected.extend(record.affected_nodes);
                    self.record_bus_commit(1);
                }
                if !affected.is_empty() {
                    self.after_graph_mutation(&affected)?;
                }
                self.status_message = format!("Rotated {} selected element(s) 90°", nodes.len());
                Ok(())
            }
        }
    }

    /// Nudges all selected PIG elements in plan `(dx_sign, dy_sign)` by [`NudgeStepKind`].
    pub fn nudge_selected(
        &mut self,
        dx_sign: i8,
        dy_sign: i8,
        step_kind: NudgeStepKind,
    ) -> Result<(), AppError> {
        let nodes = self.active_selection_vec();
        if nodes.is_empty() {
            return Err(AppError::NoSelection);
        }
        if dx_sign == 0 && dy_sign == 0 {
            return Ok(());
        }
        let step_m = step_kind.step_m();
        let delta = [
            f64::from(dx_sign) * step_m,
            f64::from(dy_sign) * step_m,
            0.0,
        ];
        let ts = self.next_timestamp();
        let record = move_nodes(
            &mut self.bus,
            &self.pin_registry,
            &nodes,
            delta,
            ActorId::new("author"),
            ts,
        )?;
        let step_label = format_length_si(step_m, self.display_unit_system);
        let msg = format!("Nudged {} element(s) by {step_label}", nodes.len());
        self.finish_external_mutation(&record.affected_nodes, msg)
    }

    /// Activates the authoring tool matching the currently selected element's kind (`CS`).
    pub fn create_similar_from_selection(&mut self) -> Result<(), AppError> {
        let Some(primary_id) = self.primary_selected() else {
            return Err(AppError::NoSelection);
        };
        let Some(node) = self.bus.graph().get(primary_id).cloned() else {
            return Err(AppError::NoSelection);
        };

        let lower = node.name.to_ascii_lowercase();
        let mut custom_family: Option<(String, String)> = None;
        let mut restored_wall_line: Option<WallLocationLine> = None;

        let tool = match &node.payload {
            NodePayload::GridAxis { .. } => AuthoringTool::PlaceGrid,
            NodePayload::Level { .. } => AuthoringTool::PlaceLevel,
            NodePayload::CustomJson(val) => {
                if WallSpec::deserialize(val).is_ok() {
                    restored_wall_line = val
                        .get("location_line")
                        .and_then(serde_json::Value::as_str)
                        .and_then(WallLocationLine::from_code);
                    AuthoringTool::DrawWall
                } else if let Some(fid) = val.get("family_id").and_then(serde_json::Value::as_str) {
                    let tid = val
                        .get("type_id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    if fid.starts_with("door-") {
                        AuthoringTool::PlaceDoor
                    } else if fid.starts_with("window-") {
                        AuthoringTool::PlaceWindow
                    } else if fid == "col-rc-rect" {
                        AuthoringTool::PlaceColumn
                    } else if fid == "beam-rc-rect" {
                        AuthoringTool::PlaceBeam
                    } else if self.family_catalog.family(fid).is_some() {
                        custom_family = Some((fid.to_owned(), tid));
                        AuthoringTool::PlaceFamily
                    } else {
                        AuthoringTool::PlaceFamily
                    }
                } else {
                    match val.get("kind").and_then(serde_json::Value::as_str) {
                        Some("rebar_cage") => AuthoringTool::PlaceRebar,
                        Some("opening") => AuthoringTool::PlaceOpening,
                        Some("structural_support") => AuthoringTool::AssignSupports,
                        Some("structural_load") => AuthoringTool::AssignLoads,
                        _ if lower.contains("wall") => AuthoringTool::DrawWall,
                        _ => AuthoringTool::PlaceFamily,
                    }
                }
            }
            NodePayload::BoxSolid { .. } | NodePayload::CylinderSolid { .. } => {
                if lower.contains("wall") {
                    AuthoringTool::DrawWall
                } else if lower.contains("col") {
                    AuthoringTool::PlaceColumn
                } else if lower.contains("beam") {
                    AuthoringTool::PlaceBeam
                } else if lower.contains("slab")
                    || lower.contains("floor")
                    || lower.contains("roof")
                {
                    AuthoringTool::PlaceSlab
                } else if lower.contains("footing") || lower.contains("pad") {
                    AuthoringTool::PlaceFooting
                } else if lower.contains("brace") {
                    AuthoringTool::PlaceBrace
                } else if lower.contains("door") {
                    AuthoringTool::PlaceDoor
                } else if lower.contains("window") {
                    AuthoringTool::PlaceWindow
                } else if lower.contains("opening") {
                    AuthoringTool::PlaceOpening
                } else {
                    AuthoringTool::PlaceFamily
                }
            }
            _ => AuthoringTool::Select,
        };

        if let Some((fid, tid)) = custom_family {
            self.select_library_family(&fid, &tid);
        } else {
            self.set_authoring_tool(tool);
        }
        if let Some(line) = restored_wall_line {
            self.authoring.wall_location_line = line;
        }
        self.status_message = format!("Create Similar ({}): {}", node.name, tool.label());
        Ok(())
    }

    /// Dispatches a matched [`ShortcutAction`] against the workbench state.
    pub fn execute_shortcut(&mut self, action: ShortcutAction) -> Result<(), AppError> {
        if self.text_input_focused && !action.allows_when_text_focused() {
            return Ok(());
        }
        match action {
            ShortcutAction::Undo => {
                if self.bus.can_undo() {
                    self.undo()?;
                }
            }
            ShortcutAction::Redo => {
                if self.bus.can_redo() {
                    self.redo()?;
                }
            }
            ShortcutAction::FitView => self.fit_view()?,
            ShortcutAction::ToggleSectionBox => self.toggle_section_box(),
            ShortcutAction::ToggleProjection => self.toggle_projection()?,
            ShortcutAction::ToggleMeasure => self.toggle_measure_tool(),
            ShortcutAction::SetRenderMode(mode) => self.set_render_mode(mode),
            ShortcutAction::ToggleCommandPalette => self.toggle_command_palette(),
            ShortcutAction::ClearSelection => {
                if self.command_palette_open {
                    self.set_command_palette_open(false);
                } else if self.typed_dim.active {
                    self.typed_dim.active = false;
                    self.text_input_focused = false;
                    self.status_message = "Typed dimension input cancelled".to_owned();
                } else if self.measure.active {
                    self.set_measure_active(false);
                } else if self.authoring.active_tool != AuthoringTool::Select
                    || self.authoring.pending_start.is_some()
                {
                    self.cancel_authoring_tool();
                } else {
                    self.select_node(None);
                }
            }
            ShortcutAction::DeleteSelected => {
                if !self.selected.is_empty() {
                    let _ = self.delete_selected()?;
                }
            }
            ShortcutAction::CopySelected => {
                if !self.selected.is_empty() {
                    let _ = self.copy_selected_to_clipboard()?;
                }
            }
            ShortcutAction::CutSelected => {
                if !self.selected.is_empty() {
                    let count = self.copy_selected_to_clipboard()?;
                    let _ = self.delete_selected()?;
                    self.status_message = format!("Cut {count} element(s) to clipboard");
                }
            }
            ShortcutAction::PasteSelected => {
                if !self.clipboard.is_empty() {
                    let _ = self.paste_clipboard_offset(1.0, 0.0, 0.0)?;
                }
            }
            ShortcutAction::NudgeSelected {
                dx_sign,
                dy_sign,
                step_kind,
            } => {
                if !self.selected.is_empty() {
                    self.nudge_selected(dx_sign, dy_sign, step_kind)?;
                }
            }
            ShortcutAction::SpaceRotateOrFlip => self.space_rotate_or_flip()?,
            ShortcutAction::CreateSimilar => self.create_similar_from_selection()?,
            ShortcutAction::SetAuthoringTool(tool) => self.set_authoring_tool(tool),
            ShortcutAction::OpenProject => {
                let _ = self.open_project_with_dialog()?;
            }
            ShortcutAction::SaveProject => {
                let _ = self.save_active_project()?;
            }
            ShortcutAction::SaveProjectAs => {
                let _ = self.save_active_project_as()?;
            }
        }
        Ok(())
    }

    /// Marks the active project store as saved at `path` and clears dirty and recovery flags.
    pub fn mark_project_saved(&mut self, path: PathBuf) {
        self.project_title = project_title_from_path(&path, &self.project_title);
        self.active_project_path = Some(path);
        self.project_dirty = false;
        self.pending_draft_recovery = None;
    }

    /// Returns the suggested `.aecr` filename for Save / Save As dialogs.
    #[must_use]
    pub fn default_project_filename(&self) -> String {
        if let Some(ref path) = self.active_project_path
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && !name.is_empty()
        {
            return name.to_owned();
        }
        let stem: String = self
            .project_title
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let trimmed = stem.trim_matches('_');
        let base = if trimmed.is_empty() {
            "project"
        } else {
            trimmed
        };
        format!("{base}.aecr")
    }

    /// Opens an `.aecr` project store chosen via the native OS file picker.
    pub fn open_project_with_dialog(&mut self) -> Result<bool, AppError> {
        let Some(path) = crate::io::pick_open_aecr_path() else {
            self.status_message = "Open project cancelled".to_owned();
            return Ok(false);
        };
        let loaded = crate::io::open_project_store(&path)?;
        *self = loaded;
        Ok(true)
    }

    /// Saves the active project to [`Self::active_project_path`], prompting Save As if untitled.
    pub fn save_active_project(&mut self) -> Result<bool, AppError> {
        let Some(path) = self.active_project_path.clone() else {
            return self.save_active_project_as();
        };
        crate::io::save_project_store(self, &path)?;
        self.mark_project_saved(path.clone());
        self.status_message = format!("Saved {}", path.display());
        Ok(true)
    }

    /// Prompts for a target `.aecr` path and saves the active project store.
    pub fn save_active_project_as(&mut self) -> Result<bool, AppError> {
        let default_name = self.default_project_filename();
        let Some(path) = crate::io::pick_save_aecr_path(&default_name) else {
            self.status_message = "Save cancelled".to_owned();
            return Ok(false);
        };
        crate::io::save_project_store(self, &path)?;
        self.mark_project_saved(path.clone());
        self.status_message = format!("Saved {}", path.display());
        Ok(true)
    }

    /// Imports an IFC4 / IFC4.3 file selected via the native OS file picker.
    pub fn import_ifc_with_dialog(&mut self) -> Result<bool, AppError> {
        let Some(path) = crate::io::pick_import_ifc_path() else {
            self.status_message = "Import IFC cancelled".to_owned();
            return Ok(false);
        };
        let _report = crate::io::import_ifc_file(self, &path)?;
        Ok(true)
    }

    /// Applies any pending `DRAFT_WAL` crash-recovery payload into the active workbench state.
    pub fn recover_pending_draft(&mut self) -> Result<bool, AppError> {
        let Some(banner) = self.pending_draft_recovery.take() else {
            return Ok(false);
        };
        let applied = apply_draft_payload_json(self, &banner.payload_json)?;
        self.project_dirty = true;
        self.status_message = if applied > 0 {
            format!(
                "Recovered crash draft ({applied} command(s) from rev {}) — press Ctrl+S to commit",
                banner.base_revision
            )
        } else {
            format!(
                "Recovered crash draft from rev {} — press Ctrl+S to commit",
                banner.base_revision
            )
        };
        Ok(true)
    }

    /// Discards the pending `DRAFT_WAL` crash-recovery entry from both UI state and disk store.
    pub fn discard_pending_draft(&mut self) -> Result<bool, AppError> {
        let Some(banner) = self.pending_draft_recovery.take() else {
            return Ok(false);
        };
        crate::io::clear_project_draft_wal(&banner.store_path)?;
        self.status_message = "Discarded uncommitted crash-recovery draft".to_owned();
        Ok(true)
    }

    /// Updates the tracked viewport logical pixel dimensions.
    pub fn set_viewport_size(&mut self, width: u32, height: u32) {
        let next = (width.max(1), height.max(1));
        if self.viewport_size != next {
            self.viewport_size = next;
            self.bump_camera_revision();
        }
    }

    /// Updates the tracked HiDPI display scale factor from `WindowEvent::ScaleFactorChanged`.
    pub fn set_viewport_scale_factor(&mut self, scale: f64) {
        let next = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        if (self.viewport_scale_factor - next).abs() > 1e-6 {
            self.viewport_scale_factor = next;
            self.bump_camera_revision();
        }
    }

    /// Toggles the OS drag-and-drop visual overlay state.
    pub fn set_drop_zone_active(&mut self, active: bool) {
        self.drop_zone_active = active;
    }

    /// Imports a file dropped onto the OS window by dispatching on its lowercase file extension.
    ///
    /// Supported extensions: `.ifc`, `.ifcxml`, `.dxf`, `.stl`, `.obj`, `.glb`, `.gltf`, `.las`,
    /// `.laz`, `.e57`, `.ids`, and `.aecrt`.
    ///
    /// # Errors
    ///
    /// Returns [`AppError::InvalidInput`] for missing or unsupported extensions, or the underlying
    /// I/O, IFC, coordination, civil point-cloud, or PIG template error.
    pub fn import_dropped_file(&mut self, path: &Path) -> Result<String, AppError> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "dropped file '{}' has no extension",
                    path.display()
                ))
            })?;

        match ext.as_str() {
            "ifc" | "ifcxml" => {
                let _report = crate::io::import_ifc_file(self, path)?;
                Ok(self.status_message.clone())
            }
            "dxf" | "stl" | "obj" | "glb" | "gltf" => {
                let model = crate::io::load_dropped_federation_model(path)?;
                let elem_count = model.elements.len();
                let link_name = model.name.clone();
                self.linked_models.push(model);
                let msg = format!(
                    "Imported {ext} federation model '{link_name}' ({elem_count} element(s))"
                );
                self.status_message = msg.clone();
                self.bump_scene_revision();
                Ok(msg)
            }
            "las" | "laz" => {
                let handle = crate::io::load_point_cloud_las_stream(path)?;
                self.attach_point_cloud_stream(handle, "point cloud")
            }
            "e57" => {
                let handle = crate::io::load_point_cloud_e57_stream(path)?;
                self.attach_point_cloud_stream(handle, "E57 point cloud")
            }
            "ids" => {
                let bytes = std::fs::read(path)?;
                let source_name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("audit.ids");
                self.set_studio_view(StudioView::CodeAudit);
                self.run_ids_audit_bytes(source_name, &bytes)?;
                Ok(self.status_message.clone())
            }
            "aecrt" => {
                let template = crate::io::load_project_template(path)?;
                let (bus, catalog) = template.instantiate()?;
                let level_count = template.levels.len();
                self.bus = bus;
                self.family_catalog = catalog;
                self.project_title = template.name.clone();
                self.selected.clear();
                self.selected_ids.clear();
                self.rebuild_cpu_scene()?;
                if !self.world_bounds.is_empty() {
                    self.section_box = SectionBox::from_aabb(self.world_bounds)?;
                    self.fit_view()?;
                }
                self.sync_to_engine();
                self.rendered_revision = self.engine.revision();
                let msg = format!(
                    "Loaded template '{}' ({level_count} level(s))",
                    template.name
                );
                self.status_message = msg.clone();
                self.bump_scene_revision();
                Ok(msg)
            }
            other => Err(AppError::InvalidInput(format!(
                "unsupported dropped file extension '.{other}' (supported: .ifc, .dxf, .stl, .obj, .glb, .las, .laz, .e57, .ids, .aecrt)"
            ))),
        }
    }

    /// Returns the first 12 hexadecimal characters of the active graph root hash.
    pub fn short_root_hash(&self) -> String {
        let full = self.bus.graph().root_hash().to_hex();
        full.chars().take(12).collect()
    }

    /// Returns the resolved [`OverlayState`] for `id`.
    #[inline]
    pub fn overlay_state_for(&self, id: NodeId) -> OverlayState {
        self.overlay_states
            .get(&id)
            .copied()
            .unwrap_or(OverlayState::Unchanged)
    }

    /// Returns all committed PIG nodes grouped deterministically by [`NodeKind`].
    pub fn nodes_grouped_by_kind(&self) -> BTreeMap<NodeKind, Vec<PigNode>> {
        let mut grouped: BTreeMap<NodeKind, Vec<PigNode>> = BTreeMap::new();
        for node in self.bus.graph().nodes().values() {
            grouped.entry(node.kind).or_default().push(node.clone());
        }
        grouped
    }

    /// Returns `(fresh_pass, fresh_fail, stale_or_unchecked)` verification counts.
    pub fn verification_summary(&self) -> (usize, usize, usize) {
        let mut pass = 0_usize;
        let mut fail = 0_usize;
        let mut pending = 0_usize;
        for rec in self.verification.records().values() {
            match rec.state {
                VerificationState::FreshPass => pass += 1,
                VerificationState::FreshFail => fail += 1,
                VerificationState::Stale | VerificationState::Unchecked => pending += 1,
            }
        }
        (pass, fail, pending)
    }

    fn next_timestamp(&mut self) -> u64 {
        let ts = self.next_timestamp_ns;
        self.next_timestamp_ns = self.next_timestamp_ns.saturating_add(1);
        ts
    }

    fn bump_scene_revision(&mut self) {
        self.scene_revision = self.scene_revision.saturating_add(1);
    }

    pub(crate) fn bump_camera_revision(&mut self) {
        self.camera_revision = self.camera_revision.saturating_add(1);
        self.scene_revision = self.scene_revision.saturating_add(1);
        if self.point_cloud_stream.is_some() {
            let _ = self.refresh_point_cloud_frustum();
        }
        self.sync_active_view_to_engine();
    }

    /// Attaches a disk-backed [`PointCloudStreamHandle`], auto-applies any detected LAS GeoTIFF
    /// EPSG code, and streams the initial frustum-visible tiles immediately.
    pub fn attach_point_cloud_stream(
        &mut self,
        handle: PointCloudStreamHandle,
        kind_label: &str,
    ) -> Result<String, AppError> {
        let source_name = handle.source_name.clone();
        let total_points = handle.total_points;
        let indexed_tiles = handle.index.len();
        let detected_epsg = handle.detected_epsg;

        if let Some(epsg) = detected_epsg
            && CrsDefinition::from_epsg(epsg).is_ok()
        {
            let cur = *self.bus.graph().shared_coords();
            let _ = self.set_project_crs(epsg, cur.survey_point_m, cur.true_north_rad.to_degrees());
        }

        self.point_cloud_stream = Some(handle);
        self.point_cloud_deviation = None;
        self.point_cloud_tiles.clear();
        let prev_rev = self.point_cloud_revision;
        let streamed_tiles = self.refresh_point_cloud_frustum()?;
        if self.point_cloud_revision == prev_rev {
            self.point_cloud_revision = self.point_cloud_revision.saturating_add(1);
        }

        let epsg_note = detected_epsg
            .map(|code| format!(" · EPSG:{code}"))
            .unwrap_or_default();
        let msg = format!(
            "Imported {kind_label} '{source_name}' ({total_points} pts, {indexed_tiles} indexed tile(s), {streamed_tiles} active){epsg_note}"
        );
        self.status_message = msg.clone();
        self.bump_scene_revision();
        Ok(msg)
    }

    /// Streams frustum-visible point-cloud tiles from [`Self::point_cloud_stream`] into
    /// [`Self::point_cloud_tiles`] and increments [`Self::point_cloud_revision`] whenever the
    /// active tile set changes.
    pub fn refresh_point_cloud_frustum(&mut self) -> Result<usize, AppError> {
        let Some(stream) = self.point_cloud_stream.as_mut() else {
            return Ok(self.point_cloud_tiles.len());
        };
        let (w, h) = self.viewport_size;
        let aspect = f64::from(w.max(1)) / f64::from(h.max(1));
        let frustum = self.camera.frustum_planes_f64(aspect)?;
        let eye = self.camera.eye();
        let max_slots = crate::gpu_compositor::DEFAULT_POINT_CLOUD_MAX_SLOTS;
        let payloads = stream.cache.request_tiles_for_frustum(
            &stream.index,
            &frustum,
            eye,
            max_slots,
            stream.source.as_ref(),
        )?;
        let next_ids: Vec<u64> = payloads.iter().map(|p| p.tile_id).collect();
        let prev_ids: Vec<u64> = self.point_cloud_tiles.iter().map(|t| t.tile_id).collect();
        if next_ids != prev_ids || (self.point_cloud_revision == 0 && !payloads.is_empty()) {
            self.point_cloud_tiles = payloads
                .iter()
                .map(|p| Arc::new(PointCloudTilePayload::from_gpu_payload(p)))
                .collect();
            self.point_cloud_revision = self.point_cloud_revision.saturating_add(1);
            self.scene_revision = self.scene_revision.saturating_add(1);
        }
        Ok(self.point_cloud_tiles.len())
    }

    /// Validates `epsg` via [`CrsDefinition::from_epsg`] and commits
    /// [`Command::SetSharedCoordinates`] through the single-authority Command Bus with undo parity.
    pub fn set_project_crs(
        &mut self,
        epsg: u32,
        survey_point_m: [f64; 3],
        true_north_deg: f64,
    ) -> Result<String, AppError> {
        let crs = CrsDefinition::from_epsg(epsg)?;
        if !survey_point_m.iter().all(|v| v.is_finite()) || !true_north_deg.is_finite() {
            return Err(AppError::InvalidInput(
                "survey point coordinates and true north angle must be finite".to_owned(),
            ));
        }
        let current = *self.bus.graph().shared_coords();
        let coords = SharedCoordinates {
            crs_epsg: Some(crs.epsg),
            project_base_point_m: current.project_base_point_m,
            survey_point_m,
            true_north_rad: true_north_deg.to_radians(),
        };
        self.apply_command("crs-manager", Command::SetSharedCoordinates { coords })?;
        let msg = format!(
            "Project CRS set to EPSG:{} ({}) · True North {:.2}°",
            crs.epsg, crs.name, true_north_deg
        );
        self.status_message = msg.clone();
        Ok(msg)
    }

    /// Evaluates active [`Self::point_cloud_tiles`] against [`Self::bvh`] using
    /// [`SceneBvh::closest_point`], recolors every point with the `±5 mm / ±15 mm / >15 mm`
    /// green/amber/red tolerance ramp, increments [`Self::point_cloud_revision`], and stores a
    /// [`PointCloudDeviationVm`] summary.
    pub fn run_point_cloud_deviation_heatmap(&mut self) -> Result<String, AppError> {
        if self.point_cloud_tiles.is_empty() {
            return Err(AppError::InvalidInput(
                "no active point-cloud tiles loaded for deviation analysis".to_owned(),
            ));
        }
        let tolerance = DeviationTolerance::default();
        let mut recolored_tiles = Vec::with_capacity(self.point_cloud_tiles.len());
        let mut abs_dists = Vec::new();
        let mut ok_count = 0_usize;
        let mut warn_count = 0_usize;
        let mut fail_count = 0_usize;
        let mut sum_sq = 0.0_f64;
        let mut max_abs = 0.0_f64;

        for tile in &self.point_cloud_tiles {
            let mut verts = Vec::with_capacity(tile.vertices.len());
            for v in &tile.vertices {
                let world_pt = [
                    tile.tile_origin_m[0] + f64::from(v.pos_rel[0]),
                    tile.tile_origin_m[1] + f64::from(v.pos_rel[1]),
                    tile.tile_origin_m[2] + f64::from(v.pos_rel[2]),
                ];
                if let Some(hit) =
                    self.bvh
                        .closest_point(world_pt, f64::INFINITY, Some(&self.visibility))
                {
                    let abs_d = hit.unsigned_distance_m;
                    let band = tolerance.classify(abs_d);
                    match band {
                        aecr_civil::DeviationBand::Ok => ok_count += 1,
                        aecr_civil::DeviationBand::Warn => warn_count += 1,
                        aecr_civil::DeviationBand::Fail => fail_count += 1,
                    }
                    sum_sq += abs_d * abs_d;
                    if abs_d > max_abs {
                        max_abs = abs_d;
                    }
                    abs_dists.push(abs_d);
                    let [r, g, b, a] = band.rgba();
                    verts.push(PointGpuVertex::new(v.pos_rel, r, g, b, a));
                } else {
                    verts.push(*v);
                }
            }
            recolored_tiles.push(Arc::new(PointCloudTilePayload {
                tile_id: tile.tile_id,
                tile_origin_m: tile.tile_origin_m,
                vertices: verts,
            }));
        }

        let sample_count = abs_dists.len();
        if sample_count == 0 {
            return Err(AppError::InvalidInput(
                "no visible BIM reference surface geometry for cloud-to-model deviation".to_owned(),
            ));
        }

        abs_dists.sort_unstable_by(f64::total_cmp);
        let p95_idx = ((sample_count - 1).saturating_mul(95)) / 100;
        let p95_abs_mm = abs_dists.get(p95_idx).copied().unwrap_or(0.0) * 1000.0;
        let rms_mm = (sum_sq / (sample_count as f64)).sqrt() * 1000.0;
        let max_abs_mm = max_abs * 1000.0;

        self.point_cloud_tiles = recolored_tiles;
        self.point_cloud_revision = self.point_cloud_revision.saturating_add(1);
        self.point_cloud_deviation = Some(PointCloudDeviationVm {
            sample_count,
            ok_count,
            warn_count,
            fail_count,
            rms_mm,
            p95_abs_mm,
            max_abs_mm,
        });
        let msg = format!(
            "Cloud-to-Model deviation: {sample_count} pts (OK {ok_count} · Warn {warn_count} · Fail {fail_count} · RMS {rms_mm:.1} mm · P95 {p95_abs_mm:.1} mm)"
        );
        self.status_message = msg.clone();
        self.bump_scene_revision();
        Ok(msg)
    }

    /// Runs tile-local normal-guided RANSAC primitive extraction ([`extract_primitives_from_tiles`])
    /// on active point-cloud tiles, converts the extracted primitives via
    /// [`extraction_to_proposal_batch`], and stages the proposal into [`Self::diff_session`] for
    /// 3D Spatial Diff review.
    pub fn run_scan_to_bim_extract(&mut self) -> Result<String, AppError> {
        if self.point_cloud_tiles.is_empty() {
            return Err(AppError::InvalidInput(
                "no active point-cloud tiles loaded for Scan-to-BIM extraction".to_owned(),
            ));
        }

        let octree_tiles: Vec<OctreeTile> = self
            .point_cloud_tiles
            .iter()
            .map(|payload| {
                if let Some(stream) = self.point_cloud_stream.as_ref()
                    && let Ok(tile) = stream.source.load_tile(payload.tile_id)
                {
                    return tile;
                }
                octree_tile_from_gpu_payload(payload)
            })
            .collect();

        let extraction = extract_primitives_from_tiles(&octree_tiles, &RansacConfig::default())?;

        let mut max_node_id = self
            .bus
            .graph()
            .nodes()
            .keys()
            .map(|id| id.get())
            .max()
            .unwrap_or(0);
        for group in self.diff_session.groups() {
            for cmd in &group.commands {
                if let Command::UpsertNode { node } = cmd {
                    max_node_id = max_node_id.max(node.id.get());
                }
            }
        }
        let host_level_id = self
            .bus
            .graph()
            .nodes()
            .values()
            .filter_map(|node| match node.payload {
                NodePayload::Level { elevation_m, .. } => Some((node.id, elevation_m)),
                _ => None,
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
            .map(|(id, _)| id);

        let proposal = extraction_to_proposal_batch(
            &extraction,
            &ScanToBimConfig {
                start_node_id: max_node_id.saturating_add(1),
                host_level_id,
                ..ScanToBimConfig::default()
            },
        )?;

        if proposal.commands.is_empty() {
            let msg = format!(
                "Scan-to-BIM: 0 BIM primitives extracted from {} tile(s)",
                extraction.tiles_processed
            );
            self.status_message = msg.clone();
            return Ok(msg);
        }

        let label = format!(
            "Scan-to-BIM ({} wall(s), {} slab(s), {} col(s), {} pipe(s))",
            proposal.summary.walls,
            proposal.summary.slabs,
            proposal.summary.columns,
            proposal.summary.pipes,
        );
        let _ = self.diff_session.stage_commands(
            label.clone(),
            proposal.commands,
            &self.bus,
            Some(&self.rate_book),
            Some(&self.region),
        )?;
        self.rebuild_cpu_scene()?;
        self.sync_to_engine();
        let msg = format!("Staged {label} into Spatial Diff");
        self.status_message = msg.clone();
        Ok(msg)
    }

    /// Returns the workspace root directory for the AI Assistant (open project parent directory
    /// or current working directory).
    #[must_use]
    pub fn assistant_workspace_root(&self) -> PathBuf {
        self.active_project_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(std::env::temp_dir)
    }

    /// Builds a live [`aecr_axp::ActiveViewSnapshot`] from `AppState`'s camera, view, and units.
    #[must_use]
    pub fn build_active_view_snapshot(&self) -> ActiveViewSnapshot {
        let projection = match self.camera.projection {
            ProjectionMode::Perspective { .. } => "Perspective".to_owned(),
            ProjectionMode::Orthographic { .. } => "Orthographic".to_owned(),
        };
        let active_view = match self.studio_view {
            StudioView::Model3D if self.show_civil_site => "civil".to_owned(),
            StudioView::Model3D => "3d".to_owned(),
            StudioView::PlanSheet2D => "plan".to_owned(),
            StudioView::CivilSheet => "civil".to_owned(),
            _ => self.studio_view.slug().to_owned(),
        };
        ActiveViewSnapshot {
            active_view,
            camera_label: self.navigation_mode.label().to_owned(),
            eye_m: self.camera.eye(),
            target_m: self.camera.target,
            up: self.camera.up(),
            projection,
            active_level: self.placement_level_name.clone(),
            display_units: self.display_units.clone(),
        }
    }

    /// Synchronizes `AppState`'s authoritative BIM domain state into `self.engine`.
    pub fn sync_to_engine(&self) {
        let selected_ids: Vec<String> = self
            .active_selection_vec()
            .into_iter()
            .map(|id| id.get().to_string())
            .collect();
        let active_view = self.build_active_view_snapshot();
        let workspace_root = self.assistant_workspace_root();
        self.engine.write_world(|w| {
            w.project_title = self.project_title.clone();
            w.bus = self.bus.clone();
            w.diff_session = self.diff_session.clone();
            w.verification = self.verification.clone();
            w.clash_session = self.clash_session.clone();
            w.timeliner = self.timeliner.clone();
            w.timeliner_day = self.timeliner_day;
            w.timeliner_playing = self.timeliner_playing;
            w.rate_book = self.rate_book.clone();
            w.region = self.region.clone();
            w.boq = self.boq.clone();
            w.civil_summary = self.civil_summary.clone();
            w.sewerage_summary = self.sewerage_summary.clone();
            w.sewer_code_preset = self.sewer_code_preset;
            w.active_view = active_view;
            w.selected_ids = selected_ids;
            w.workspace_root = Some(workspace_root);
            w.placement_level_name = self.placement_level_name.clone();
        });
    }

    fn sync_active_view_to_engine(&self) {
        let active_view = self.build_active_view_snapshot();
        let level_name = self.placement_level_name.clone();
        self.engine.write_world(|w| {
            w.active_view = active_view;
            w.placement_level_name = level_name;
        });
    }

    fn sync_selection_to_engine(&self) {
        let selected_ids: Vec<String> = self
            .active_selection_vec()
            .into_iter()
            .map(|id| id.get().to_string())
            .collect();
        self.engine.write_world(|w| {
            w.selected_ids = selected_ids;
        });
    }

    fn sync_domain_to_engine(&self) {
        self.engine.write_world(|w| {
            w.verification = self.verification.clone();
            w.clash_session = self.clash_session.clone();
            w.timeliner = self.timeliner.clone();
            w.timeliner_day = self.timeliner_day;
            w.timeliner_playing = self.timeliner_playing;
            w.civil_summary = self.civil_summary.clone();
            w.sewerage_summary = self.sewerage_summary.clone();
            w.sewer_code_preset = self.sewer_code_preset;
        });
    }

    fn ensure_engine_bus_synced(&self) {
        let app_hash = self.bus.graph().root_hash();
        let app_hist_len = self.bus.history().len();
        let app_can_undo = self.bus.can_undo();
        let app_can_redo = self.bus.can_redo();
        let engine_matches = self.engine.read_world(|w| {
            w.bus.graph().root_hash() == app_hash
                && w.bus.history().len() == app_hist_len
                && w.bus.can_undo() == app_can_undo
                && w.bus.can_redo() == app_can_redo
        });
        if !engine_matches {
            self.sync_to_engine();
        }
    }

    /// Pulls authoritative domain changes and queued camera commands from `self.engine` into
    /// `AppState`, rebuilding CPU BVH/BOQ/scene caches and updating `self.rendered_revision`.
    pub fn sync_from_engine(&mut self) -> Result<(), AppError> {
        let engine_rev = self.engine.revision();
        let camera_cmds = self.engine.drain_camera_commands();

        struct EngineSnapshot {
            project_title: String,
            bus: CommandBus,
            diff_session: SpatialDiffSession,
            verification: VerificationPipeline,
            clash_session: ClashSession,
            timeliner: TimeLinerSchedule,
            timeliner_day: f64,
            timeliner_playing: bool,
            rate_book: RateBook,
            region: RegionCode,
            civil_summary: Option<CivilSiteSummary>,
            sewerage_summary: Option<CivilSewerageSummary>,
            sewer_code_preset: SewerCodePreset,
            selected_ids: Vec<String>,
            placement_level_name: String,
            bus_changed: bool,
            diff_changed: bool,
            verification_changed: bool,
            clash_changed: bool,
            timeliner_changed: bool,
            civil_changed: bool,
        }

        let prev_hist_len = self.bus.history().len();
        let prev_bus_rev = self.bus.graph().revision().get();

        let snap = self.engine.read_world(|w| {
            let bus_changed = w.bus.graph().root_hash() != self.bus.graph().root_hash()
                || w.bus.graph().revision() != self.bus.graph().revision()
                || w.bus.history().len() != prev_hist_len
                || w.bus.can_undo() != self.bus.can_undo()
                || w.bus.can_redo() != self.bus.can_redo();
            let diff_changed = w.diff_session.groups() != self.diff_session.groups();
            let verification_changed = w.verification != self.verification;
            let clash_changed = w.clash_session.clashes() != self.clash_session.clashes();
            let timeliner_changed = w.timeliner != self.timeliner
                || (w.timeliner_day - self.timeliner_day).abs() > 1e-9
                || w.timeliner_playing != self.timeliner_playing;
            let civil_changed = w.sewer_code_preset != self.sewer_code_preset
                || w.sewerage_summary != self.sewerage_summary
                || w.civil_summary != self.civil_summary;

            EngineSnapshot {
                project_title: w.project_title.clone(),
                bus: w.bus.clone(),
                diff_session: w.diff_session.clone(),
                verification: w.verification.clone(),
                clash_session: w.clash_session.clone(),
                timeliner: w.timeliner.clone(),
                timeliner_day: w.timeliner_day,
                timeliner_playing: w.timeliner_playing,
                rate_book: w.rate_book.clone(),
                region: w.region.clone(),
                civil_summary: w.civil_summary.clone(),
                sewerage_summary: w.sewerage_summary.clone(),
                sewer_code_preset: w.sewer_code_preset,
                selected_ids: w.selected_ids.clone(),
                placement_level_name: w.placement_level_name.clone(),
                bus_changed,
                diff_changed,
                verification_changed,
                clash_changed,
                timeliner_changed,
                civil_changed,
            }
        });

        let needs_scene_rebuild =
            self.rendered_revision != engine_rev || snap.bus_changed || snap.diff_changed;
        let mut needs_overlay_refresh =
            snap.verification_changed || snap.clash_changed || snap.timeliner_changed;

        self.project_title = snap.project_title;
        self.placement_level_name = snap.placement_level_name;
        self.rate_book = snap.rate_book;
        self.region = snap.region;

        if snap.bus_changed {
            self.bus = snap.bus;
            let new_hist_len = self.bus.history().len();
            let new_bus_rev = self.bus.graph().revision().get();

            if !self.bus.can_undo() {
                self.undo_depth = 0;
            } else if new_hist_len > prev_hist_len {
                let added = new_hist_len - prev_hist_len;
                self.undo_depth = self.undo_depth.saturating_add(added).max(1);
            } else if new_bus_rev < prev_bus_rev {
                let steps = usize::try_from(prev_bus_rev - new_bus_rev).unwrap_or(1);
                self.undo_depth = self.undo_depth.saturating_sub(steps).max(1);
            } else if new_bus_rev > prev_bus_rev {
                let steps = usize::try_from(new_bus_rev - prev_bus_rev).unwrap_or(1);
                self.undo_depth = self.undo_depth.saturating_add(steps).max(1);
            }

            if !self.bus.can_redo() || new_hist_len > prev_hist_len {
                self.redo_depth = 0;
            } else if new_bus_rev < prev_bus_rev {
                let steps = usize::try_from(prev_bus_rev - new_bus_rev).unwrap_or(1);
                self.redo_depth = self.redo_depth.saturating_add(steps).max(1);
            } else if new_bus_rev > prev_bus_rev {
                let steps = usize::try_from(new_bus_rev - prev_bus_rev).unwrap_or(1);
                self.redo_depth = self.redo_depth.saturating_sub(steps).max(1);
            }

            let rev = self.bus.graph().revision();
            let root_hash = self.bus.graph().root_hash();
            self.cde.sync_graph_head(rev, root_hash);
            self.project_dirty = true;
            self.next_timestamp_ns = self.next_timestamp_ns.max(
                self.bus
                    .history()
                    .last()
                    .map_or(1, |r| r.timestamp_utc_ns.saturating_add(1)),
            );
        }

        if snap.diff_changed {
            self.diff_session = snap.diff_session;
        }
        if snap.verification_changed {
            self.verification = snap.verification;
        } else if snap.bus_changed {
            let rev = self.bus.graph().revision();
            record_tier1_pass(&mut self.verification, rev);
            let verif_copy = self.verification.clone();
            self.engine.write_world(|w| w.verification = verif_copy);
        }
        if snap.clash_changed {
            self.clash_session = snap.clash_session;
            self.sync_selected_clash_id();
        }
        if snap.timeliner_changed {
            let schedule_changed = self.timeliner != snap.timeliner;
            self.timeliner = snap.timeliner;
            self.timeliner_day = snap.timeliner_day;
            self.timeliner_playing = snap.timeliner_playing;
            if schedule_changed {
                self.recompute_timeliner();
            }
        }
        if snap.civil_changed {
            self.civil_summary = snap.civil_summary;
            self.sewerage_summary = snap.sewerage_summary;
            self.sewer_code_preset = snap.sewer_code_preset;
        }

        let parsed_selection: Vec<NodeId> = snap
            .selected_ids
            .iter()
            .filter_map(|s| s.parse::<u64>().ok().map(NodeId))
            .filter(|id| self.bus.graph().get(*id).is_some())
            .collect();
        if parsed_selection != self.selected_ids
            && !(snap.selected_ids.is_empty() && self.selected_ids.is_empty())
        {
            self.selected_ids = parsed_selection.clone();
            self.selected = parsed_selection.into_iter().collect();
            needs_overlay_refresh = true;
        }

        if needs_scene_rebuild {
            self.rebuild_cpu_scene()?;
        } else if needs_overlay_refresh {
            self.recompute_overlay_states();
            self.bump_overlay_revision();
        }

        for cmd in camera_cmds {
            self.apply_engine_camera_command(cmd)?;
        }

        self.rendered_revision = engine_rev;
        Ok(())
    }

    fn apply_engine_camera_command(&mut self, command: CameraCommand) -> Result<(), AppError> {
        match command {
            CameraCommand::SetOrbit {
                eye_m,
                target_m,
                label,
                ..
            } => {
                let to_target = [
                    target_m[0] - eye_m[0],
                    target_m[1] - eye_m[1],
                    target_m[2] - eye_m[2],
                ];
                let dist = vec3_mag(to_target).max(0.05);
                let fwd = [
                    to_target[0] / dist,
                    to_target[1] / dist,
                    to_target[2] / dist,
                ];
                let pitch = (-fwd[2]).clamp(-1.0, 1.0).asin();
                let yaw = if fwd[0].hypot(fwd[1]) > 1e-6 {
                    (-fwd[0]).atan2(fwd[1])
                } else {
                    self.camera.yaw_rad
                };
                self.camera = OrbitCamera::new(target_m, yaw, pitch, dist, self.camera.projection)?;
                self.status_message = format!("Camera: {label}");
                self.bump_camera_revision();
            }
            CameraCommand::Preset { name } => {
                let target = if self.world_bounds.is_empty() {
                    self.camera.target
                } else {
                    [
                        0.5 * (self.world_bounds.min[0] + self.world_bounds.max[0]),
                        0.5 * (self.world_bounds.min[1] + self.world_bounds.max[1]),
                        0.5 * (self.world_bounds.min[2] + self.world_bounds.max[2]),
                    ]
                };
                let (yaw, pitch, proj, label) = match name.to_ascii_lowercase().as_str() {
                    "top" | "plan" => (
                        0.0,
                        FRAC_PI_2 - 1e-3,
                        ProjectionMode::Orthographic {
                            half_height: (self.camera.distance * 0.4).max(0.5),
                        },
                        "Top",
                    ),
                    "front" | "south" => (
                        0.0,
                        0.0,
                        ProjectionMode::Orthographic {
                            half_height: (self.camera.distance * 0.4).max(0.5),
                        },
                        "Front",
                    ),
                    "back" | "north" => (
                        PI,
                        0.0,
                        ProjectionMode::Orthographic {
                            half_height: (self.camera.distance * 0.4).max(0.5),
                        },
                        "Back",
                    ),
                    "right" | "east" => (
                        FRAC_PI_2,
                        0.0,
                        ProjectionMode::Orthographic {
                            half_height: (self.camera.distance * 0.4).max(0.5),
                        },
                        "Right",
                    ),
                    "left" | "west" => (
                        -FRAC_PI_2,
                        0.0,
                        ProjectionMode::Orthographic {
                            half_height: (self.camera.distance * 0.4).max(0.5),
                        },
                        "Left",
                    ),
                    _ => (
                        -0.68,
                        0.36,
                        ProjectionMode::Perspective {
                            fov_y_rad: FRAC_PI_4,
                        },
                        "Isometric",
                    ),
                };
                self.camera = OrbitCamera::new(target, yaw, pitch, self.camera.distance, proj)?;
                self.status_message = format!("Camera preset: {label}");
                self.bump_camera_revision();
            }
            CameraCommand::FitBuiltGeometry { .. } => {
                self.fit_view()?;
            }
            CameraCommand::FocusNodes { node_ids } => {
                let mut bounds = Aabb3::empty();
                for raw in node_ids {
                    let Some(node) = self.bus.graph().get(NodeId(raw)) else {
                        continue;
                    };
                    match node.payload {
                        NodePayload::BoxSolid { origin, size } => {
                            bounds.expand_point(origin);
                            bounds.expand_point([
                                origin[0] + size[0],
                                origin[1] + size[1],
                                origin[2] + size[2],
                            ]);
                        }
                        NodePayload::CylinderSolid {
                            origin,
                            radius,
                            height,
                            ..
                        } => {
                            let r = radius.abs();
                            bounds.expand_point([origin[0] - r, origin[1] - r, origin[2]]);
                            bounds.expand_point([origin[0] + r, origin[1] + r, origin[2] + height]);
                        }
                        _ => {}
                    }
                }
                if !bounds.is_empty() {
                    let (w, h) = self.viewport_size;
                    let aspect = f64::from(w.max(1)) / f64::from(h.max(1));
                    self.camera.fit_bounds(bounds, aspect)?;
                    self.status_message = "Camera focused on selection".to_owned();
                    self.bump_camera_revision();
                }
            }
        }
        Ok(())
    }

    pub(crate) fn bump_overlay_revision_pub(&mut self) {
        self.bump_overlay_revision();
    }

    fn bump_overlay_revision(&mut self) {
        self.overlay_revision = self.overlay_revision.saturating_add(1);
        self.bump_scene_revision();
    }

    fn bump_geometry_revision(&mut self) {
        self.geometry_revision = self.geometry_revision.saturating_add(1);
        self.bump_overlay_revision();
    }

    fn after_graph_mutation(&mut self, affected_nodes: &[NodeId]) -> Result<(), AppError> {
        self.verification.mark_stale_for_nodes(affected_nodes);
        let rev = self.bus.graph().revision();
        let root_hash = self.bus.graph().root_hash();
        self.cde.sync_graph_head(rev, root_hash);
        record_tier1_pass(&mut self.verification, rev);
        self.project_dirty = true;
        self.rebuild_cpu_scene()?;
        self.sync_to_engine();
        self.rendered_revision = self.engine.revision();
        Ok(())
    }

    fn recompile_boq(&mut self) -> Result<(), AppError> {
        let mut elements = Vec::new();
        for node in self.bus.graph().nodes().values() {
            let lower_name = node.name.to_ascii_lowercase();
            match &node.payload {
                NodePayload::BoxSolid { size, .. } => {
                    if lower_name.contains("wall") {
                        let length_m = size[0].max(size[1]);
                        let thickness_m = size[0].min(size[1]);
                        let height_m = size[2];
                        elements.push(ElementInput {
                            element_id: format!("wall-masonry-{}", node.id.get()),
                            node_id: Some(node.id),
                            global_id: Some(node.guid.clone()),
                            rate_code: DEFAULT_WALL_RATE.to_owned(),
                            description: "Core & Partition Walling".to_owned(),
                            kind: ElementKind::Wall(WallTakeoff {
                                work_section: WorkSection::BrickworkAndBlockwork,
                                length_m,
                                height_m,
                                thickness_m,
                                openings: Vec::new(),
                            }),
                        });
                        elements.push(ElementInput {
                            element_id: format!("wall-finish-{}", node.id.get()),
                            node_id: Some(node.id),
                            global_id: Some(node.guid.clone()),
                            rate_code: DEFAULT_FINISH_RATE.to_owned(),
                            description: "Architectural Internal Wall Plastering & Finishes"
                                .to_owned(),
                            kind: ElementKind::Wall(WallTakeoff {
                                work_section: WorkSection::PlasteringAndFinishes,
                                length_m,
                                height_m,
                                thickness_m,
                                openings: Vec::new(),
                            }),
                        });
                    } else if lower_name.contains("beam") || lower_name.contains("col") {
                        elements.push(ElementInput {
                            element_id: format!("frame-concrete-{}", node.id.get()),
                            node_id: Some(node.id),
                            global_id: Some(node.guid.clone()),
                            rate_code: DEFAULT_FRAME_CONCRETE_RATE.to_owned(),
                            description: "Structural Frame Concrete (RC Columns & Beams, C30/37)"
                                .to_owned(),
                            kind: ElementKind::Slab(SlabTakeoff {
                                work_section: WorkSection::ConcreteWork,
                                area_m2: size[0] * size[1],
                                thickness_m: size[2],
                                perimeter_m: 2.0 * (size[0] + size[1]),
                                measure_formwork: false,
                                voids: Vec::new(),
                            }),
                        });
                    } else {
                        elements.push(from_pig_box_node(
                            node,
                            DEFAULT_CONCRETE_RATE,
                            WorkSection::ConcreteWork,
                        )?);
                        if lower_name.contains("roof")
                            || lower_name.contains("level 02")
                            || lower_name.contains("level 03")
                        {
                            elements.push(ElementInput {
                                element_id: format!("slab-soffit-{}", node.id.get()),
                                node_id: Some(node.id),
                                global_id: Some(node.guid.clone()),
                                rate_code: DEFAULT_SOFFIT_FORMWORK_RATE.to_owned(),
                                description: "Suspended Floor & Roof Slab Soffit Formwork"
                                    .to_owned(),
                                kind: ElementKind::Slab(SlabTakeoff {
                                    work_section: WorkSection::Formwork,
                                    area_m2: size[0] * size[1],
                                    thickness_m: size[2],
                                    perimeter_m: 2.0 * (size[0] + size[1]),
                                    measure_formwork: true,
                                    voids: Vec::new(),
                                }),
                            });
                        }
                    }
                }
                NodePayload::CylinderSolid { radius, height, .. } => {
                    let area_m2 = PI * radius * radius;
                    let perimeter_m = 2.0 * PI * radius;
                    elements.push(ElementInput {
                        element_id: format!("col-concrete-{}", node.id.get()),
                        node_id: Some(node.id),
                        global_id: Some(node.guid.clone()),
                        rate_code: DEFAULT_FRAME_CONCRETE_RATE.to_owned(),
                        description: "Structural Frame Concrete (RC Columns & Beams, C30/37)"
                            .to_owned(),
                        kind: ElementKind::Slab(SlabTakeoff {
                            work_section: WorkSection::ConcreteWork,
                            area_m2,
                            thickness_m: *height,
                            perimeter_m,
                            measure_formwork: false,
                            voids: Vec::new(),
                        }),
                    });
                }
                _ => {}
            }
        }
        for wall in extract_walls_from_pig(self.bus.graph()) {
            elements.extend(wall.to_cost_inputs(None));
        }

        // Reconcile BOQ Reinforcement directly with the BS 8666:2020 Bar Bending Schedule.
        let bbs = crate::io::compile_bbs_from_graph(self.bus.graph())?;
        if bbs.total_tonnes > 0.0 {
            let bbs_guid = ElementGuid::from_seed(b"meridian-bbs-rebar");
            elements.extend(bbs_to_quantity_items(&bbs, DEFAULT_REBAR_RATE, bbs_guid));
        }

        let compiler = BoqCompiler::new(self.rate_book.clone(), self.region.clone());
        let mut doc = compiler.compile("Meridian Office", &elements)?;

        // Ensure the compiled BOQ Reinforcement line item matches BS 8666:2020 `bbs.total_tonnes`
        // to exact precision (zero BS 4449 table rounding drift).
        if bbs.total_tonnes > 0.0 {
            let mut reconciled = false;
            for line in &mut doc.lines {
                if line.rate_code == DEFAULT_REBAR_RATE {
                    line.net_qty = bbs.total_tonnes;
                    line.gross_qty = bbs.total_tonnes;
                    line.amount_minor = (line.net_qty * (line.rate_minor as f64)).round() as i64;
                    reconciled = true;
                }
            }
            if reconciled {
                doc.total_minor = doc.lines.iter().map(|l| l.amount_minor).sum();
            }
        }

        self.boq = Some(doc);
        Ok(())
    }

    pub(crate) fn recompute_overlay_states(&mut self) {
        let mut states: BTreeMap<NodeId, OverlayState> = BTreeMap::new();
        for &id in self.bus.graph().nodes().keys() {
            states.insert(id, OverlayState::Unchanged);
        }

        let active_actor = &self.cde.actor;
        for (&node_id, lease) in self
            .workset_registry
            .leases()
            .iter()
            .chain(self.cde.worksets.leases().iter())
        {
            let borrow_state = if lease.owner == *active_actor {
                OverlayState::BorrowedBySelf
            } else {
                OverlayState::BorrowedByPeer
            };
            apply_overlay(&mut states, node_id, borrow_state);
        }

        for group in self.diff_session.groups() {
            if group.status == DiffReviewStatus::Rejected {
                continue;
            }
            for &id in &group.modified_nodes {
                apply_overlay(&mut states, id, OverlayState::Modified);
            }
            for &id in &group.added_nodes {
                apply_overlay(&mut states, id, OverlayState::Added);
            }
            for &id in &group.removed_nodes {
                apply_overlay(&mut states, id, OverlayState::Deleted);
            }
        }

        for rec in self.verification.records().values() {
            if rec.state != VerificationState::FreshFail {
                continue;
            }
            for diag in &rec.diagnostics {
                if diag.severity == DiagnosticSeverity::Error
                    && let Some(node_id) = diag.node
                {
                    apply_overlay(&mut states, node_id, OverlayState::FailingCheck);
                }
            }
        }

        for &id in &self.selected {
            apply_overlay(&mut states, id, OverlayState::Selected);
        }

        self.overlay_states = states;
    }
}

fn apply_overlay(map: &mut BTreeMap<NodeId, OverlayState>, id: NodeId, next: OverlayState) {
    map.entry(id)
        .and_modify(|cur| *cur = cur.max_priority(next))
        .or_insert(next);
}

fn init_verification_pipeline(rev: RevisionId) -> VerificationPipeline {
    let mut verification = VerificationPipeline::new();
    verification.register_check(CheckKind::BrepRebuild, VerificationTier::Tier1Commit);
    verification.register_check(CheckKind::GeometricTakeoff, VerificationTier::Tier1Commit);
    verification.register_check(CheckKind::AlgebraicCodeCheck, VerificationTier::Tier1Commit);
    record_tier1_pass(&mut verification, rev);
    verification
}

fn record_tier1_pass(verification: &mut VerificationPipeline, rev: RevisionId) {
    let _ = verification.record_result(CheckKind::BrepRebuild, rev, rev, Vec::new());
    let _ = verification.record_result(CheckKind::GeometricTakeoff, rev, rev, Vec::new());
}

/// Resolves the active plan level `(NodeId, name, elevation_m)` from `graph` and `selected`.
#[must_use]
pub fn resolve_active_plan_level(
    graph: &PigGraph,
    selected: &BTreeSet<NodeId>,
) -> (Option<NodeId>, String, f64) {
    let mut levels: Vec<(NodeId, String, f64)> = graph
        .nodes()
        .values()
        .filter_map(|node| match &node.payload {
            NodePayload::Level { elevation_m, name } if elevation_m.is_finite() => {
                Some((node.id, name.clone(), *elevation_m))
            }
            _ => None,
        })
        .collect();
    levels.sort_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.cmp(&b.0)));

    if levels.is_empty() {
        return (None, "Level 01".to_owned(), 0.0);
    }

    for &sel_id in selected {
        if let Some(found) = levels.iter().find(|(id, _, _)| *id == sel_id) {
            return (Some(found.0), found.1.clone(), found.2);
        }
        if let Some(node) = graph.get(sel_id) {
            for &inp in &node.inputs {
                if let Some(found) = levels.iter().find(|(id, _, _)| *id == inp) {
                    return (Some(found.0), found.1.clone(), found.2);
                }
            }
            if let NodePayload::CustomJson(val) = &node.payload
                && let Some(lvl_num) = val.get("level_id").and_then(serde_json::Value::as_u64)
            {
                let lvl_id = NodeId(lvl_num);
                if let Some(found) = levels.iter().find(|(id, _, _)| *id == lvl_id) {
                    return (Some(found.0), found.1.clone(), found.2);
                }
            }
            if let Some(z0) = node_base_elevation_m(node)
                && let Some(found) = levels.iter().rev().find(|(_, _, elev)| *elev <= z0 + 0.75)
            {
                return (Some(found.0), found.1.clone(), found.2);
            }
        }
    }

    if let Some(l02) = levels
        .iter()
        .find(|(_, name, _)| name.eq_ignore_ascii_case("Level 02"))
    {
        return (Some(l02.0), l02.1.clone(), l02.2);
    }
    let first = &levels[0];
    (Some(first.0), first.1.clone(), first.2)
}

fn node_base_elevation_m(node: &PigNode) -> Option<f64> {
    match &node.payload {
        NodePayload::BoxSolid { origin, .. } | NodePayload::CylinderSolid { origin, .. } => {
            origin[2].is_finite().then_some(origin[2])
        }
        NodePayload::CustomJson(val) => val
            .get("base_elevation_m")
            .and_then(serde_json::Value::as_f64)
            .or_else(|| {
                val.get("origin")
                    .and_then(serde_json::Value::as_array)
                    .and_then(|arr| arr.get(2))
                    .and_then(serde_json::Value::as_f64)
            })
            .filter(|z| z.is_finite()),
        _ => None,
    }
}

fn default_clash_rules() -> Vec<ClashRule> {
    vec![
        ClashRule {
            name: "Struct vs MEP (Hard + 150mm Clearance)".to_owned(),
            discipline_a: DisciplineTag::Structure,
            discipline_b: DisciplineTag::Mechanical,
            clearance_m: 0.15,
            tolerance_m: 0.005,
            allow_self_clash: false,
            include_categories: Vec::new(),
            exclude_categories: Vec::new(),
        },
        ClashRule {
            name: "Arch vs MEP (Hard)".to_owned(),
            discipline_a: DisciplineTag::Architecture,
            discipline_b: DisciplineTag::Mechanical,
            clearance_m: 0.0,
            tolerance_m: 0.005,
            allow_self_clash: false,
            include_categories: Vec::new(),
            exclude_categories: Vec::new(),
        },
        ClashRule {
            name: "Arch vs Struct (Hard)".to_owned(),
            discipline_a: DisciplineTag::Architecture,
            discipline_b: DisciplineTag::Structure,
            clearance_m: 0.0,
            tolerance_m: 0.005,
            allow_self_clash: false,
            include_categories: Vec::new(),
            exclude_categories: Vec::new(),
        },
    ]
}

fn linked_box_element(
    seed: &[u8],
    name: &str,
    aabb_min: [f64; 3],
    aabb_max: [f64; 3],
) -> LinkedElement {
    let dx = (aabb_max[0] - aabb_min[0]).max(0.0);
    let dy = (aabb_max[1] - aabb_min[1]).max(0.0);
    let dz = (aabb_max[2] - aabb_min[2]).max(0.0);
    LinkedElement {
        guid: ElementGuid::from_seed(seed),
        name: name.to_owned(),
        kind: NodeKind::SolidFeature,
        category: None,
        level: None,
        aabb_min,
        aabb_max,
        volume_m3: dx * dy * dz,
        centroid: [
            0.5 * (aabb_min[0] + aabb_max[0]),
            0.5 * (aabb_min[1] + aabb_max[1]),
            0.5 * (aabb_min[2] + aabb_max[2]),
        ],
        narrow_geometry: None,
    }
}

fn fallback_empty_plan_svg() -> String {
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 297"><rect width="420" height="297" fill="#ffffff" stroke="#cbd5e1" stroke-width="1"/><text x="210" y="148" text-anchor="middle" font-family="Geist, sans-serif" font-size="10" fill="#64748b">No 2D plan geometry available</text></svg>"##.to_owned()
}

pub(crate) fn project_title_from_path(path: &std::path::Path, fallback: &str) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::trim)
        .filter(|stem| !stem.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

fn vec3_mag(v: [f64; 3]) -> f64 {
    if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
        return 0.0;
    }
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn mul_mat4_f64(a: [[f64; 4]; 4], b: [[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut out = [[0.0_f64; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            out[col][row] = a[0][row] * b[0][col]
                + a[1][row] * b[1][col]
                + a[2][row] * b[2][col]
                + a[3][row] * b[3][col];
        }
    }
    out
}

fn transform_point3_f64(m: [[f64; 4]; 4], p: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

fn resolve_placement_matrices(graph: &PigGraph) -> BTreeMap<NodeId, [[f64; 4]; 4]> {
    let mut resolved: BTreeMap<NodeId, [[f64; 4]; 4]> = BTreeMap::new();
    let mut visited: BTreeSet<NodeId> = BTreeSet::new();

    fn resolve_one(
        id: NodeId,
        graph: &PigGraph,
        resolved: &mut BTreeMap<NodeId, [[f64; 4]; 4]>,
        visited: &mut BTreeSet<NodeId>,
    ) -> Option<[[f64; 4]; 4]> {
        if let Some(m) = resolved.get(&id) {
            return Some(*m);
        }
        if !visited.insert(id) {
            return None;
        }
        let node = graph.get(id)?;
        let NodePayload::Placement { parent, matrix } = node.payload else {
            return None;
        };
        let world = match parent {
            Some(pid) => match resolve_one(pid, graph, resolved, visited) {
                Some(pm) => mul_mat4_f64(pm, matrix),
                None => matrix,
            },
            None => matrix,
        };
        resolved.insert(id, world);
        Some(world)
    }

    for &id in graph.nodes().keys() {
        let _ = resolve_one(id, graph, &mut resolved, &mut visited);
    }
    resolved
}

fn graph_node_centroid_m(graph: &PigGraph) -> Option<[f64; 3]> {
    let placements = resolve_placement_matrices(graph);
    let mut sum = [0.0_f64; 3];
    let mut count = 0_usize;

    for node in graph.nodes().values() {
        let placement_mat = node
            .inputs
            .iter()
            .find_map(|input_id| placements.get(input_id).copied());

        let center = match &node.payload {
            NodePayload::BoxSolid { origin, size } => {
                let local = [
                    origin[0] + size[0] * 0.5,
                    origin[1] + size[1] * 0.5,
                    origin[2] + size[2] * 0.5,
                ];
                Some(match placement_mat {
                    Some(m) => transform_point3_f64(m, local),
                    None => local,
                })
            }
            NodePayload::CylinderSolid {
                origin,
                axis,
                height,
                ..
            } => {
                let local = [
                    origin[0] + axis[0] * height * 0.5,
                    origin[1] + axis[1] * height * 0.5,
                    origin[2] + axis[2] * height * 0.5,
                ];
                Some(match placement_mat {
                    Some(m) => transform_point3_f64(m, local),
                    None => local,
                })
            }
            NodePayload::CustomJson(val) => val
                .get("origin")
                .and_then(serde_json::Value::as_array)
                .and_then(|arr| {
                    if arr.len() < 3 {
                        return None;
                    }
                    let ox = arr[0].as_f64()?;
                    let oy = arr[1].as_f64()?;
                    let oz = arr[2].as_f64()?;
                    let dims = val
                        .get("dimensions_m")
                        .and_then(serde_json::Value::as_array)
                        .filter(|d| d.len() >= 3)
                        .and_then(|d| Some([d[0].as_f64()?, d[1].as_f64()?, d[2].as_f64()?]))
                        .unwrap_or([0.0; 3]);
                    let pt = [ox + dims[0] * 0.5, oy + dims[1] * 0.5, oz + dims[2] * 0.5];
                    (pt[0].is_finite() && pt[1].is_finite() && pt[2].is_finite()).then_some(pt)
                }),
            _ => None,
        };

        if let Some(c) = center
            && c[0].is_finite()
            && c[1].is_finite()
            && c[2].is_finite()
        {
            sum[0] += c[0];
            sum[1] += c[1];
            sum[2] += c[2];
            count += 1;
        }
    }

    if count > 0 {
        let inv = 1.0 / (count as f64);
        return Some([sum[0] * inv, sum[1] * inv, sum[2] * inv]);
    }

    if !placements.is_empty() {
        let mut p_sum = [0.0_f64; 3];
        let mut p_count = 0_usize;
        for m in placements.values() {
            let p = [m[3][0], m[3][1], m[3][2]];
            if p[0].is_finite() && p[1].is_finite() && p[2].is_finite() {
                p_sum[0] += p[0];
                p_sum[1] += p[1];
                p_sum[2] += p[2];
                p_count += 1;
            }
        }
        if p_count > 0 {
            let inv = 1.0 / (p_count as f64);
            return Some([p_sum[0] * inv, p_sum[1] * inv, p_sum[2] * inv]);
        }
    }

    None
}

fn apply_draft_payload_json(state: &mut AppState, payload_json: &str) -> Result<usize, AppError> {
    let trimmed = payload_json.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }

    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(cmds_val) = value.get("commands")
            && let Ok(commands) = serde_json::from_value::<Vec<Command>>(cmds_val.clone())
        {
            if commands.is_empty() {
                return Ok(0);
            }
            let count = commands.len();
            let ts = state.alloc_timestamp();
            let record = state
                .bus
                .apply_batch(ActorId::new("draft-recovery"), ts, commands)?;
            state.record_bus_commit(1);
            state.after_graph_mutation(&record.affected_nodes)?;
            return Ok(count);
        }
        if let Some(cmd_list) = value
            .get("pending_commands")
            .and_then(serde_json::Value::as_array)
        {
            let mut applied = 0_usize;
            for item in cmd_list {
                if let Some(line) = item.as_str() {
                    let line_trimmed = line.trim();
                    if !line_trimmed.is_empty() {
                        let _ = crate::command_bar::execute_command_line(state, line_trimmed)?;
                        applied += 1;
                    }
                }
            }
            return Ok(applied);
        }
        if let Some(line) = value
            .get("pending_command")
            .and_then(serde_json::Value::as_str)
        {
            let line_trimmed = line.trim();
            if !line_trimmed.is_empty() {
                let _ = crate::command_bar::execute_command_line(state, line_trimmed)?;
                return Ok(1);
            }
        }
        return Ok(0);
    }

    let _ = crate::command_bar::execute_command_line(state, trimmed)?;
    Ok(1)
}

fn cross3_f64(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3_f64_or(v: [f64; 3], fallback: [f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-9 && len.is_finite() {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        fallback
    }
}

/// Seeds the default parametric **Canopy / Structural Bay Generator** visual programming DAG.
///
/// Nodes (`6`): `bay_span` (`ConstantNumber`) -> `clear_height` (`Formula`) & `point_grid`
/// (`PointGrid`) -> `column_array` (`ColumnArray`) + `beam_span` (`BeamSpan`) -> `collect_bay`
/// (`Collect`).
fn default_parametric_bay_script() -> ScriptGraph {
    let mut graph = ScriptGraph::new();
    graph
        .add_node(ScriptNode {
            id: "bay_span".to_owned(),
            label: "Bay Span Input".to_owned(),
            kind: ScriptNodeKind::ConstantNumber(6.0),
            position_xy: [20.0, 206.0],
        })
        .add_node(ScriptNode {
            id: "clear_height".to_owned(),
            label: "Clear Height Formula".to_owned(),
            kind: ScriptNodeKind::Formula {
                expr: "span * 0.6".to_owned(),
            },
            position_xy: [230.0, 326.0],
        })
        .add_node(ScriptNode {
            id: "point_grid".to_owned(),
            label: "Canopy Point Grid".to_owned(),
            kind: ScriptNodeKind::PointGrid {
                x_count: 3,
                y_count: 2,
                dx_m: 6.0,
                dy_m: 6.0,
                z_m: 0.0,
            },
            position_xy: [230.0, 62.0],
        })
        .add_node(ScriptNode {
            id: "column_array".to_owned(),
            label: "Canopy Column Array".to_owned(),
            kind: ScriptNodeKind::ColumnArray {
                width_m: 0.40,
                depth_m: 0.40,
                height_m: 3.6,
                category: "CanopyColumn".to_owned(),
            },
            position_xy: [444.0, 54.0],
        })
        .add_node(ScriptNode {
            id: "beam_span".to_owned(),
            label: "Canopy Beam Spans".to_owned(),
            kind: ScriptNodeKind::BeamSpan {
                width_m: 0.30,
                depth_m: 0.50,
                category: "CanopyBeam".to_owned(),
            },
            position_xy: [444.0, 316.0],
        })
        .add_node(ScriptNode {
            id: "collect_bay".to_owned(),
            label: "Collect Bay Elements".to_owned(),
            kind: ScriptNodeKind::Collect,
            position_xy: [654.0, 190.0],
        })
        .add_edge(ScriptEdge {
            from_node: "bay_span".to_owned(),
            from_port: DEFAULT_OUT_PORT.to_owned(),
            to_node: "point_grid".to_owned(),
            to_port: "dx_m".to_owned(),
        })
        .add_edge(ScriptEdge {
            from_node: "bay_span".to_owned(),
            from_port: DEFAULT_OUT_PORT.to_owned(),
            to_node: "clear_height".to_owned(),
            to_port: "span".to_owned(),
        })
        .add_edge(ScriptEdge {
            from_node: "point_grid".to_owned(),
            from_port: DEFAULT_OUT_PORT.to_owned(),
            to_node: "column_array".to_owned(),
            to_port: "points".to_owned(),
        })
        .add_edge(ScriptEdge {
            from_node: "clear_height".to_owned(),
            from_port: DEFAULT_OUT_PORT.to_owned(),
            to_node: "column_array".to_owned(),
            to_port: "height_m".to_owned(),
        })
        .add_edge(ScriptEdge {
            from_node: "point_grid".to_owned(),
            from_port: DEFAULT_OUT_PORT.to_owned(),
            to_node: "beam_span".to_owned(),
            to_port: "points".to_owned(),
        })
        .add_edge(ScriptEdge {
            from_node: "column_array".to_owned(),
            from_port: DEFAULT_OUT_PORT.to_owned(),
            to_node: "collect_bay".to_owned(),
            to_port: "in_a".to_owned(),
        })
        .add_edge(ScriptEdge {
            from_node: "beam_span".to_owned(),
            from_port: DEFAULT_OUT_PORT.to_owned(),
            to_node: "collect_bay".to_owned(),
            to_port: "in_b".to_owned(),
        });
    graph
}

fn build_two_level_bvh_from_scene_mesh(mesh: &SceneMesh<CpuRuntime>) -> Option<TwoLevelBvh> {
    if mesh.is_empty() {
        return None;
    }
    let pos: Vec<f32> = mesh.positions.try_to_vec().ok()?;
    let idx: Vec<i32> = mesh.indices.try_to_vec().ok()?;
    let v_inst: Vec<i32> = mesh.vertex_instance.try_to_vec().ok()?;
    let transforms: Vec<f32> = mesh.instance_transforms.try_to_vec().ok()?;

    let n = mesh.vertex_count();
    let k = mesh.instance_count();
    if pos.len() != n * 3
        || v_inst.len() != n
        || transforms.len() != k * 16
        || mesh.instance_nodes.len() != k
    {
        return None;
    }

    let mut world_pos = Vec::with_capacity(n);
    for (v, &inst_raw) in v_inst.iter().enumerate().take(n) {
        let inst = usize::try_from(inst_raw).ok()?;
        if inst >= k {
            return None;
        }
        let m_off = inst * 16;
        let p_off = v * 3;
        let lx = f64::from(pos[p_off]);
        let ly = f64::from(pos[p_off + 1]);
        let lz = f64::from(pos[p_off + 2]);
        let wx = f64::from(transforms[m_off]) * lx
            + f64::from(transforms[m_off + 4]) * ly
            + f64::from(transforms[m_off + 8]) * lz
            + f64::from(transforms[m_off + 12])
            + mesh.origin_shift_m[0];
        let wy = f64::from(transforms[m_off + 1]) * lx
            + f64::from(transforms[m_off + 5]) * ly
            + f64::from(transforms[m_off + 9]) * lz
            + f64::from(transforms[m_off + 13])
            + mesh.origin_shift_m[1];
        let wz = f64::from(transforms[m_off + 2]) * lx
            + f64::from(transforms[m_off + 6]) * ly
            + f64::from(transforms[m_off + 10]) * lz
            + f64::from(transforms[m_off + 14])
            + mesh.origin_shift_m[2];
        world_pos.push([wx, wy, wz]);
    }

    let mut inst_tris: Vec<Vec<[[f64; 3]; 3]>> = vec![Vec::new(); k];
    for chunk in idx.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(chunk[0]),
            usize::try_from(chunk[1]),
            usize::try_from(chunk[2]),
        ) else {
            continue;
        };
        if i0 >= n || i1 >= n || i2 >= n {
            continue;
        }
        let Ok(inst) = usize::try_from(v_inst[i0]) else {
            continue;
        };
        if inst < k {
            inst_tris[inst].push([world_pos[i0], world_pos[i1], world_pos[i2]]);
        }
    }

    let mut proto_map: HashMap<Vec<[i64; 9]>, (u32, Aabb3)> = HashMap::new();
    let mut protos: Vec<MeshProto> = Vec::new();
    let mut instances: Vec<TlasInstance> = Vec::with_capacity(k);

    for (inst, tris) in inst_tris.into_iter().enumerate() {
        if tris.is_empty() {
            continue;
        }
        let mut world_aabb = Aabb3::empty();
        for tri in &tris {
            for pt in tri {
                world_aabb.expand_point(*pt);
            }
        }
        if world_aabb.is_empty() {
            continue;
        }
        let origin = world_aabb.min;
        let mut key = Vec::with_capacity(tris.len());
        let mut local_tris = Vec::with_capacity(tris.len());
        for (tri_i, tri) in tris.iter().enumerate() {
            let lv0 = [
                tri[0][0] - origin[0],
                tri[0][1] - origin[1],
                tri[0][2] - origin[2],
            ];
            let lv1 = [
                tri[1][0] - origin[0],
                tri[1][1] - origin[1],
                tri[1][2] - origin[2],
            ];
            let lv2 = [
                tri[2][0] - origin[0],
                tri[2][1] - origin[1],
                tri[2][2] - origin[2],
            ];
            key.push([
                (lv0[0] * 10_000.0).round() as i64,
                (lv0[1] * 10_000.0).round() as i64,
                (lv0[2] * 10_000.0).round() as i64,
                (lv1[0] * 10_000.0).round() as i64,
                (lv1[1] * 10_000.0).round() as i64,
                (lv1[2] * 10_000.0).round() as i64,
                (lv2[0] * 10_000.0).round() as i64,
                (lv2[1] * 10_000.0).round() as i64,
                (lv2[2] * 10_000.0).round() as i64,
            ]);
            let tri_u32 = u32::try_from(tri_i).unwrap_or(u32::MAX);
            local_tris.push(LocalTriangle::new(lv0, lv1, lv2, tri_u32));
        }

        let (proto_idx, local_aabb) = if let Some(&existing) = proto_map.get(&key) {
            existing
        } else {
            let pid = u32::try_from(protos.len()).ok()?;
            let proto = MeshProto::new(MeshProtoId(pid), local_tris);
            let local_aabb = proto.local_aabb();
            protos.push(proto);
            proto_map.insert(key, (pid, local_aabb));
            (pid, local_aabb)
        };

        let inst_entry = TlasInstance::from_translation(
            mesh.instance_nodes[inst],
            proto_idx,
            origin,
            local_aabb,
        )
        .ok()?;
        instances.push(inst_entry);
    }

    if instances.is_empty() {
        None
    } else {
        Some(TwoLevelBvh::build(&protos, instances))
    }
}

fn octree_tile_from_gpu_payload(payload: &PointCloudTilePayload) -> OctreeTile {
    let n = payload.vertices.len();
    let mut local_xyz_f32 = Vec::with_capacity(n);
    let mut rgb = Vec::with_capacity(n);
    let mut aabb_min_m = [f64::INFINITY; 3];
    let mut aabb_max_m = [f64::NEG_INFINITY; 3];

    for v in &payload.vertices {
        local_xyz_f32.push(v.pos_rel);
        rgb.push([
            (v.rgba8 & 0xFF) as u8,
            ((v.rgba8 >> 8) & 0xFF) as u8,
            ((v.rgba8 >> 16) & 0xFF) as u8,
        ]);
        for axis in 0..3 {
            let w = payload.tile_origin_m[axis] + f64::from(v.pos_rel[axis]);
            if w < aabb_min_m[axis] {
                aabb_min_m[axis] = w;
            }
            if w > aabb_max_m[axis] {
                aabb_max_m[axis] = w;
            }
        }
    }

    if n == 0 {
        aabb_min_m = payload.tile_origin_m;
        aabb_max_m = payload.tile_origin_m;
    }

    let tile_scale_m = [
        (aabb_max_m[0] - aabb_min_m[0]) / 65_535.0,
        (aabb_max_m[1] - aabb_min_m[1]) / 65_535.0,
        (aabb_max_m[2] - aabb_min_m[2]) / 65_535.0,
    ];

    OctreeTile {
        tile_id: payload.tile_id,
        morton_prefix: payload.tile_id,
        depth: 0,
        tile_origin_m: payload.tile_origin_m,
        aabb_min_m,
        aabb_max_m,
        local_xyz_f32,
        local_xyz_u16: vec![[0, 0, 0]; n],
        tile_scale_m,
        intensity: vec![32_768; n],
        classification: vec![0; n],
        rgb,
    }
}

impl AppState {
    /// Evaluates Family Studio parameter formulas (with Tarjan SCC cycle validation) and solves
    /// the active 2D constraint sketch via `cadr::constraints`, updating DOF telemetry.
    pub fn solve_family_sketch(&mut self) -> Result<String, AppError> {
        let _ = self.family_studio.evaluate_formulas()?;
        let (solved, dof) = self.family_studio.sketch.solve_with_dof()?;
        self.family_studio.dof_report = dof;
        self.family_studio.solved_vertices = solved.vertices.clone();
        let msg = format!(
            "Family sketch solved: {} DOF · area {:.2} m² · residual {:.2e}",
            dof.degrees_of_freedom, solved.area_m2, dof.residual
        );
        self.status_message = msg.clone();
        self.bump_scene_revision();
        Ok(msg)
    }

    /// Solves the active Family Studio 2D constraint sketch and builds an Euler-manifold 3D B-Rep
    /// preview solid using `self.family_studio.form_op`, returning its exact volume in `m³`.
    pub fn build_family_form_preview(&mut self) -> Result<f64, AppError> {
        let _ = self.family_studio.evaluate_formulas()?;
        let (solved, dof) = self.family_studio.sketch.solve_with_dof()?;
        let built = solved.build_form_brep(&self.family_studio.form_op)?;
        self.family_studio.dof_report = dof;
        self.family_studio.solved_vertices = solved.vertices;
        self.family_studio.last_volume_m3 = Some(built.volume_m3);
        self.status_message = format!(
            "Built family form ({:.3} m³, Euler manifold: {})",
            built.volume_m3, built.is_euler_manifold
        );
        self.bump_scene_revision();
        Ok(built.volume_m3)
    }

    /// Solves the active Family Studio sketch, registers the custom parametric family in the
    /// catalog if needed, and places a live instance in the 3D PIG graph at `origin_m`.
    pub fn place_custom_sketch_family(&mut self, origin_m: [f64; 3]) -> Result<NodeId, AppError> {
        if !origin_m.iter().all(|v| v.is_finite()) {
            return Err(AppError::InvalidInput(
                "custom family placement origin must have finite coordinates".to_owned(),
            ));
        }
        let _ = self.family_studio.evaluate_formulas()?;
        let (solved, dof) = self.family_studio.sketch.solve_with_dof()?;
        let built = solved.build_form_brep(&self.family_studio.form_op)?;
        self.family_studio.dof_report = dof;
        self.family_studio.solved_vertices = solved.vertices.clone();
        self.family_studio.last_volume_m3 = Some(built.volume_m3);

        let family_id = family_slug_from_name(&self.family_studio.sketch.name);
        if self.family_catalog.family(&family_id).is_none() {
            let def =
                solved.to_family_definition(family_id.clone(), FamilyCategory::GenericModel)?;
            self.family_catalog.register_family(def)?;
        }

        let ts = self.alloc_timestamp();
        let node_id = self.next_node_id();
        let spec = PlaceInstanceSpec {
            node_id: Some(node_id),
            name: Some(self.family_studio.sketch.name.clone()),
            family_id: family_id.clone(),
            type_id: "default".to_owned(),
            host_node_id: None,
            level_id: self.placement_level_node_id(),
            origin: origin_m,
            rotation_rad: 0.0,
            flipped: false,
            phase: None,
            instance_overrides: BTreeMap::new(),
            adaptive_points: Vec::new(),
        };
        let (record, instance) =
            self.family_catalog
                .place_instance(&mut self.bus, spec, ActorId::new("author"), ts)?;
        let msg = format!(
            "Placed custom family '{}' (#{}) at ({:.2}, {:.2}, {:.2}) m ({:.3} m³)",
            family_id,
            instance.node_id.get(),
            origin_m[0],
            origin_m[1],
            origin_m[2],
            built.volume_m3
        );
        self.finish_external_mutation(&record.affected_nodes, msg)?;
        self.select_single_node(instance.node_id);
        Ok(instance.node_id)
    }

    /// Exports the active Family Studio definition, 2D constraint sketch, and 3D form operation
    /// as a validated `.aecrf` portable family package, returning the written byte count.
    pub fn export_family_aecrf(&self, path: &Path) -> Result<usize, AppError> {
        let solved = self.family_studio.sketch.solve()?;
        let family_id = family_slug_from_name(&self.family_studio.sketch.name);
        let definition = solved.to_family_definition(family_id, FamilyCategory::GenericModel)?;
        let pkg = AecrfPackage {
            schema_version: CURRENT_AECRF_SCHEMA_VERSION,
            definition,
            sketch: Some(self.family_studio.sketch.clone()),
            form_op: Some(self.family_studio.form_op.clone()),
            adaptive_point_labels: vec!["Origin".to_owned(), "SpanEnd".to_owned()],
        };
        let bytes = pkg.to_aecrf_bytes()?;
        pkg.save_aecrf(path)?;
        Ok(bytes.len())
    }

    /// Switches the active Family Studio 3D [`SketchFormOp`] generator.
    pub fn set_family_form_op(&mut self, op: SketchFormOp) {
        self.family_studio.form_op = op;
        self.family_studio.last_volume_m3 = None;
        self.bump_scene_revision();
    }

    /// Appends a geometric [`SketchConstraint`] to the active Family Studio sketch and re-solves.
    pub fn add_family_sketch_constraint(
        &mut self,
        constraint: SketchConstraint,
    ) -> Result<String, AppError> {
        self.family_studio.sketch.add_constraint(constraint);
        self.solve_family_sketch()
    }

    /// Executes an interactive [`CurtainWallEditAction`] on the active Meridian facade curtain
    /// wall specification and returns updated grid/panel takeoff telemetry.
    pub fn edit_curtain_wall_demo(
        &mut self,
        action: CurtainWallEditAction,
    ) -> Result<String, AppError> {
        let action_label = match action {
            CurtainWallEditAction::SplitVertical { col_idx, ratio } => {
                self.demo_curtain_wall.split_vertical_bay(col_idx, ratio)?;
                format!("Split curtain wall vertical bay {col_idx} @ {ratio:.2}")
            }
            CurtainWallEditAction::MergeBays {
                col,
                row,
                col_span,
                row_span,
            } => {
                self.demo_curtain_wall
                    .merge_adjacent_bays(col, row, col_span, row_span)?;
                format!("Merged curtain wall bays ({col},{row})+{col_span}x{row_span}")
            }
            CurtainWallEditAction::SwapMullion {
                grid_key,
                width_m,
                depth_m,
                material,
            } => {
                let profile = MullionProfile {
                    width_m,
                    depth_m,
                    material,
                };
                self.demo_curtain_wall
                    .swap_mullion_profile(grid_key.clone(), profile)?;
                format!(
                    "Swapped curtain wall mullion '{grid_key}' to {:.0}x{:.0} mm",
                    width_m * 1000.0,
                    depth_m * 1000.0
                )
            }
            CurtainWallEditAction::ReplaceDoor {
                col,
                row,
                width_m,
                height_m,
            } => {
                self.demo_curtain_wall.replace_panel_with_door(
                    col,
                    row,
                    CurtainPanelKind::DoorPanel { width_m, height_m },
                )?;
                format!(
                    "Replaced curtain wall panel ({col},{row}) with {width_m:.2}x{height_m:.2} m door"
                )
            }
        };
        let takeoff = curtain_wall_takeoff(&self.demo_curtain_wall)?;
        let msg = format!(
            "{action_label} · {} panels · {:.1} m² glazed · {:.1} m mullions",
            takeoff.panel_count, takeoff.glazed_area_m2, takeoff.total_mullion_length_m
        );
        self.status_message = msg.clone();
        self.bump_scene_revision();
        Ok(msg)
    }

    /// Validates and adds a [`SkylightSpec`] onto the Meridian roof assembly and records
    /// cumulative zenithal daylight area takeoff.
    pub fn add_roof_skylight(
        &mut self,
        center_xy_m: [f64; 2],
        width_m: f64,
        length_m: f64,
    ) -> Result<String, AppError> {
        let next_idx = self.demo_roof.skylights.len() + 1;
        let id = format!("SKY-{next_idx:02}");
        let skylight = SkylightSpec {
            id: id.clone(),
            guid: ElementGuid::from_seed(format!("meridian-skylight-{next_idx}").as_bytes()),
            center_xy_m,
            width_m,
            length_m,
            curb_height_m: 0.20,
            u_value_w_m2k: 1.40,
        };
        skylight.validate()?;

        let mut candidate = self.demo_roof.clone();
        candidate.skylights.push(skylight.clone());
        candidate.validate()?;
        self.demo_roof = candidate;

        let added_area_m2 = skylight.daylight_area_m2();
        self.skylight_daylight_total_m2 = self
            .demo_roof
            .skylights
            .iter()
            .map(SkylightSpec::daylight_area_m2)
            .sum();
        let msg = format!(
            "Added skylight {id} ({width_m:.2}x{length_m:.2} m, {added_area_m2:.2} m²) · total roof daylight {:.2} m² ({} skylights)",
            self.skylight_daylight_total_m2,
            self.demo_roof.skylights.len()
        );
        self.status_message = msg.clone();
        self.bump_scene_revision();
        Ok(msg)
    }

    /// Balances a rectangular civil grading pad (`pad_width_m` x `pad_length_m`) centered on the
    /// Meridian site TIN using [`aecr_civil::GradingPad::balance_cut_fill`].
    pub fn balance_civil_grading_pad(
        &mut self,
        pad_width_m: f64,
        pad_length_m: f64,
    ) -> Result<String, AppError> {
        if !pad_width_m.is_finite()
            || pad_width_m <= 0.0
            || !pad_length_m.is_finite()
            || pad_length_m <= 0.0
        {
            return Err(AppError::InvalidInput(format!(
                "grading pad dimensions must be finite and > 0 (got {pad_width_m} x {pad_length_m})"
            )));
        }
        let site = meridian_civil_site()?;
        let cx = 9.0;
        let cy = 5.9;
        let hw = 0.5 * pad_width_m;
        let hl = 0.5 * pad_length_m;
        let pad = GradingPad {
            footprint_xy: vec![
                [cx - hw, cy - hl],
                [cx + hw, cy - hl],
                [cx + hw, cy + hl],
                [cx - hw, cy + hl],
            ],
            target_elev_m: 0.0,
            cut_slope_h_to_v: 2.0,
            fill_slope_h_to_v: 2.0,
        };
        let balance = pad.balance_cut_fill(&site.existing_tin, 0.25, 32)?;
        let msg = format!(
            "Balanced {pad_width_m:.1}x{pad_length_m:.1} m pad @ {:.3} m · Cut {:.1} m³ · Fill {:.1} m³ · Net {:+.2} m³ ({} iters)",
            balance.balanced_elev_m,
            balance.cut_volume_m3,
            balance.fill_volume_m3,
            balance.net_volume_m3,
            balance.iterations
        );
        self.last_pad_balance_summary = Some(msg.clone());
        self.status_message = msg.clone();
        self.bump_scene_revision();
        Ok(msg)
    }

    /// Parses ASCII DXF 3D contours and triangulates a Delaunay [`aecr_civil::TinSurface`].
    pub fn import_dxf_contours_tin(&mut self, dxf_text: &str) -> Result<String, AppError> {
        let (tin, report) =
            import_dxf_contours_to_tin(dxf_text, &DxfContourImportConfig::default())?;
        let msg = format!(
            "Imported DXF TIN: {} contours · {} pts · {} tris · Z [{:.2}, {:.2}] m",
            report.contour_polylines,
            report.sample_points,
            tin.triangles.len(),
            report.min_elevation_m,
            report.max_elevation_m
        );
        self.last_dxf_tin_summary = Some(msg.clone());
        self.status_message = msg.clone();
        self.bump_scene_revision();
        Ok(msg)
    }
}

fn family_slug_from_name(name: &str) -> String {
    let mut slug = String::from("custom-");
    let mut last_dash = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_end_matches('-');
    if trimmed == "custom" || trimmed.is_empty() {
        "custom-sketch-family".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use aecr_pig::{
        ActorId, Command, ContentHash, DatumAnchor, ElementGuid, NodeId, NodeKind, NodePayload,
        PbrMaterialSpec, PigNode,
    };
    use aecr_sync::ConflictKind;
    use aecr_view::{
        FACE_MAX_Z, FACE_MIN_Z, OrbitCamera, OverlayState, ProjectionMode, RenderMode,
        VisibilityMode,
    };

    use super::{
        AppState, CodeAuditMode, PlanScopeBoxPreset, ScheduleField, ScheduleRowSpec, StudioView,
    };
    use crate::authoring::AuthoringTool;
    use crate::error::AppError;
    use crate::gpu_compositor::{PointCloudTilePayload, PointGpuVertex};
    use crate::shortcuts::ShortcutAction;

    #[test]
    fn demo_scene_builds_cpu_bvh_and_picks_solid() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert!(state.bvh.triangle_count() > 0);
        assert!(!state.world_bounds.is_empty());
        assert!(state.boq.is_some());

        // Center of viewport should hit the demo building geometry.
        let (w, h) = state.viewport_size;
        let picked = state.pick_at(f64::from(w) * 0.5, f64::from(h) * 0.5)?;
        assert!(picked.is_some());
        if let Some(id) = picked {
            assert_eq!(state.overlay_state_for(id), OverlayState::Selected);
        }
        Ok(())
    }

    #[test]
    fn command_bus_undo_redo_preserves_bit_exact_root_hash() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let initial_hash = state.bus.graph().root_hash();
        let initial_undo = state.undo_depth();
        assert_eq!(initial_undo, 1);
        assert_eq!(state.redo_depth(), 0);

        state.set_payload(
            NodeId(10),
            NodePayload::BoxSolid {
                origin: [0.0, 0.0, 0.0],
                size: [14.0, 9.0, 0.35],
            },
        )?;
        let edited_hash = state.bus.graph().root_hash();
        assert_ne!(initial_hash, edited_hash);
        assert_eq!(state.undo_depth(), initial_undo + 1);
        assert_eq!(state.redo_depth(), 0);

        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), initial_hash);
        assert_eq!(state.undo_depth(), initial_undo);
        assert_eq!(state.redo_depth(), 1);

        state.redo()?;
        assert_eq!(state.bus.graph().root_hash(), edited_hash);
        assert_eq!(state.undo_depth(), initial_undo + 1);
        assert_eq!(state.redo_depth(), 0);
        Ok(())
    }

    #[test]
    fn section_box_clamps_and_rejects_inverted_planes() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.toggle_section_box();
        assert!(state.section_enabled);

        state.set_section_face_offset(FACE_MIN_Z, 0.5)?;
        state.set_section_face_offset(FACE_MAX_Z, 2.5)?;
        assert!((state.section_box.min[2] - 0.5).abs() < 1e-9);
        assert!((state.section_box.max[2] - 2.5).abs() < 1e-9);

        let err = state.set_section_face_offset(FACE_MAX_Z, 0.2);
        assert!(err.is_err());
        Ok(())
    }

    #[test]
    fn spatial_diff_accept_reject_and_commit_updates_graph_and_boq() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let initial_count = state.bus.graph().nodes().len();
        assert_eq!(state.diff_session.groups().len(), 1);
        let group_id = state.diff_session.groups()[0].id;
        assert_eq!(state.overlay_state_for(NodeId(20)), OverlayState::Added);

        state.reject_diff_group(group_id)?;
        assert_eq!(state.bus.graph().nodes().len(), initial_count);

        // Fresh state to test accept + commit flow.
        let mut state2 = AppState::with_demo_scene()?;
        let initial_total = state2.boq.as_ref().map_or(0, |b| b.total_minor);
        assert_eq!(state2.diff_session.groups().len(), 1);
        let group_id2 = state2.diff_session.groups()[0].id;
        state2.accept_diff_group(group_id2)?;
        state2.commit_accepted_diffs()?;
        assert_eq!(state2.bus.graph().nodes().len(), initial_count + 1);
        let updated_total = state2.boq.as_ref().map_or(0, |b| b.total_minor);
        assert!(updated_total > initial_total);
        Ok(())
    }

    #[test]
    fn shortcuts_dispatch_projection_render_mode_and_selection() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.select_node(Some(NodeId(10)));
        assert_eq!(state.primary_selected(), Some(NodeId(10)));

        state.execute_shortcut(ShortcutAction::ClearSelection)?;
        assert_eq!(state.primary_selected(), None);

        state.execute_shortcut(ShortcutAction::SetRenderMode(RenderMode::Wireframe))?;
        assert_eq!(state.render_mode, RenderMode::Wireframe);

        state.execute_shortcut(ShortcutAction::ToggleProjection)?;
        assert!(matches!(
            state.camera.projection,
            ProjectionMode::Orthographic { .. }
        ));

        state.execute_shortcut(ShortcutAction::ToggleSectionBox)?;
        assert!(state.section_enabled);

        assert!(!state.command_palette_open);
        state.execute_shortcut(ShortcutAction::ToggleCommandPalette)?;
        assert!(state.command_palette_open);

        // Escape closes the open command palette without clearing active selection.
        state.select_node(Some(NodeId(10)));
        state.execute_shortcut(ShortcutAction::ClearSelection)?;
        assert!(!state.command_palette_open);
        assert_eq!(state.primary_selected(), Some(NodeId(10)));
        Ok(())
    }

    #[test]
    fn authoring_level_box_cylinder_wall_and_delete_preserve_undo_redo() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let base_hash = state.bus.graph().root_hash();
        let base_count = state.bus.graph().nodes().len();

        let lvl_id = state.create_level("Level 02", 3.6)?;
        let box_id = state.create_box_solid("Plinth", [1.0, 1.0, 0.0], [2.0, 2.0, 0.5])?;
        let cyl_id = state.create_cylinder_solid("Pier", [3.0, 3.0, 0.0], 0.3, 2.8)?;
        let wall_id = state.create_wall("Partition W1", [0.0, 4.0], [6.0, 4.0], 3.0, 0.2)?;
        assert_eq!(state.bus.graph().nodes().len(), base_count + 4);
        assert!(state.bus.graph().get(lvl_id).is_some());
        assert!(state.bus.graph().get(box_id).is_some());
        assert!(state.bus.graph().get(cyl_id).is_some());
        assert!(state.bus.graph().get(wall_id).is_some());

        // Delete the newly created wall via shortcut.
        state.select_node(Some(wall_id));
        let prev_rev = state.scene_revision;
        state.execute_shortcut(ShortcutAction::DeleteSelected)?;
        assert!(state.bus.graph().get(wall_id).is_none());
        assert!(state.selected.is_empty());
        assert!(state.scene_revision > prev_rev);

        // Undo delete restores wall; undo 4 creations returns bit-exact root hash.
        state.undo()?;
        assert!(state.bus.graph().get(wall_id).is_some());
        for _ in 0..4 {
            state.undo()?;
        }
        assert_eq!(state.bus.graph().root_hash(), base_hash);
        Ok(())
    }

    #[test]
    fn create_wall_on_empty_graph_creates_default_level_01() -> Result<(), AppError> {
        let mut state = AppState::from_bus(aecr_pig::CommandBus::new(), "empty")?;
        let wall_id = state.create_wall("First Wall", [0.0, 0.0], [5.0, 0.0], 3.0, 0.25)?;
        assert_eq!(state.bus.graph().nodes().len(), 2);
        assert!(state.bus.graph().get(wall_id).is_some());

        // Undo removes both wall and auto-created Level 01 atomically.
        state.undo()?;
        assert!(state.bus.graph().nodes().is_empty());
        Ok(())
    }

    #[test]
    fn workspace_role_switching_updates_default_dock_tab_and_slug() -> Result<(), AppError> {
        use super::{DockTab, WorkspaceRole};

        let mut state = AppState::with_demo_scene()?;
        assert_eq!(state.workspace_role, WorkspaceRole::Structure);

        state.set_workspace_role(WorkspaceRole::CostQs);
        assert_eq!(state.workspace_role, WorkspaceRole::CostQs);
        assert_eq!(state.active_dock_tab, DockTab::CostBoq);
        assert_eq!(WorkspaceRole::parse_slug("qs"), Some(WorkspaceRole::CostQs));
        assert_eq!(
            WorkspaceRole::parse_slug("codes"),
            Some(WorkspaceRole::CodeReviewer)
        );

        state.set_workspace_role(WorkspaceRole::Architecture);
        assert_eq!(state.active_dock_tab, DockTab::AiDiff);
        Ok(())
    }

    #[test]
    fn run_tier2_verification_records_report() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let report = state.run_tier2_verification()?;
        assert!(report.is_passed());
        assert!(state.last_tier2_report.is_some());
        Ok(())
    }

    #[test]
    fn demo_federation_populates_three_discipline_links_and_clashes() -> Result<(), AppError> {
        use aecr::coordination::{ClashKind, ClashStatus};

        let mut state = AppState::with_demo_scene()?;
        assert_eq!(state.linked_models.len(), 3);
        assert_eq!(state.active_clash_count(), 3);

        let hard_count = state
            .clash_session
            .clashes()
            .iter()
            .filter(|c| matches!(c.kind, ClashKind::Hard { .. }))
            .count();
        let clearance_count = state
            .clash_session
            .clashes()
            .iter()
            .filter(|c| matches!(c.kind, ClashKind::Clearance { .. }))
            .count();
        assert_eq!(hard_count, 2);
        assert_eq!(clearance_count, 1);

        let first_id = state.clash_session.clashes()[0].id.clone();
        state.set_clash_decision(
            &first_id,
            ClashStatus::Reviewed,
            Some("Route duct below girder".to_owned()),
        )?;
        assert_eq!(state.active_clash_count(), 2);
        assert_eq!(
            state.clash_session.get(&first_id).map(|c| c.status),
            Some(ClashStatus::Reviewed)
        );
        Ok(())
    }

    #[test]
    fn camera_overlay_and_geometry_revisions_track_independently() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;

        // 1. Orbit/pan/zoom/theme/render-mode/section-box bump ONLY scene_revision.
        let (geo0, ovl0, scn0) = (
            state.geometry_revision,
            state.overlay_revision,
            state.scene_revision,
        );
        state.orbit_by(24.0, -12.0)?;
        state.pan_by(10.0, 5.0)?;
        state.zoom_by(-1.0)?;
        state.set_render_mode(RenderMode::Clay);
        state.toggle_section_box();
        state.set_theme(super::ThemeMode::Light);
        assert_eq!(state.geometry_revision, geo0);
        assert_eq!(state.overlay_revision, ovl0);
        assert!(state.scene_revision > scn0);

        // 2. Selecting/deselecting bumps overlay_revision and scene_revision, NOT geometry_revision.
        let (geo1, ovl1, scn1) = (
            state.geometry_revision,
            state.overlay_revision,
            state.scene_revision,
        );
        state.select_node(Some(NodeId(2)));
        assert_eq!(state.geometry_revision, geo1);
        assert_eq!(state.overlay_revision, ovl1 + 1);
        assert_eq!(state.scene_revision, scn1 + 1);

        state.toggle_select_node(NodeId(2));
        assert_eq!(state.geometry_revision, geo1);
        assert_eq!(state.overlay_revision, ovl1 + 2);
        assert_eq!(state.scene_revision, scn1 + 2);

        // 3. Adding and deleting a wall bumps geometry_revision, overlay_revision, and scene_revision.
        let (geo2, ovl2, scn2) = (
            state.geometry_revision,
            state.overlay_revision,
            state.scene_revision,
        );
        let wall_id = state.create_wall("Test Partition", [1.0, 1.0], [5.0, 1.0], 3.0, 0.2)?;
        assert!(state.geometry_revision > geo2);
        assert!(state.overlay_revision > ovl2);
        assert!(state.scene_revision > scn2);

        state.select_node(Some(wall_id));
        let (geo3, ovl3, scn3) = (
            state.geometry_revision,
            state.overlay_revision,
            state.scene_revision,
        );
        let deleted = state.delete_selected()?;
        assert_eq!(deleted, 1);
        assert!(state.geometry_revision > geo3);
        assert!(state.overlay_revision > ovl3);
        assert!(state.scene_revision > scn3);
        Ok(())
    }

    #[test]
    fn viewport_overlay_modes_are_mutually_exclusive() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert!(!state.analysis_overlay);
        assert!(!state.show_rebar_cages);
        assert!(!state.show_mep_systems);
        assert!(!state.show_civil_site);
        assert!(!state.show_electrical);
        assert!(!state.show_thermal_envelope);

        state.set_analysis_overlay(true);
        assert!(
            state.analysis_overlay
                && !state.show_rebar_cages
                && !state.show_mep_systems
                && !state.show_civil_site
                && !state.show_electrical
                && !state.show_thermal_envelope
        );

        state.set_show_rebar_cages(true);
        assert!(
            !state.analysis_overlay
                && state.show_rebar_cages
                && !state.show_mep_systems
                && !state.show_civil_site
                && !state.show_electrical
                && !state.show_thermal_envelope
        );

        state.toggle_show_mep_systems();
        assert!(
            !state.analysis_overlay
                && !state.show_rebar_cages
                && state.show_mep_systems
                && !state.show_civil_site
                && !state.show_electrical
                && !state.show_thermal_envelope
        );

        state.toggle_show_electrical();
        assert!(
            !state.analysis_overlay
                && !state.show_rebar_cages
                && !state.show_mep_systems
                && !state.show_civil_site
                && state.show_electrical
                && !state.show_thermal_envelope
        );

        state.toggle_show_thermal_envelope();
        assert!(
            !state.analysis_overlay
                && !state.show_rebar_cages
                && !state.show_mep_systems
                && !state.show_civil_site
                && !state.show_electrical
                && state.show_thermal_envelope
        );

        state.toggle_show_civil_site();
        assert!(
            !state.analysis_overlay
                && !state.show_rebar_cages
                && !state.show_mep_systems
                && state.show_civil_site
                && !state.show_electrical
                && !state.show_thermal_envelope
        );

        state.toggle_show_civil_site();
        assert!(
            !state.analysis_overlay
                && !state.show_rebar_cages
                && !state.show_mep_systems
                && !state.show_civil_site
                && !state.show_electrical
                && !state.show_thermal_envelope
        );
        Ok(())
    }

    #[test]
    fn text_input_focus_blocks_delete_and_camera_shortcuts_but_allows_escape_and_palette()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let initial_nodes = state.bus.graph().nodes().len();
        let initial_mode = state.render_mode;
        let initial_cam_dist = state.camera.distance;
        assert!(!state.selected.is_empty());

        state.set_text_input_focused(true);
        state.execute_shortcut(ShortcutAction::DeleteSelected)?;
        state.execute_shortcut(ShortcutAction::SetRenderMode(RenderMode::Wireframe))?;
        state.execute_shortcut(ShortcutAction::FitView)?;

        assert_eq!(state.bus.graph().nodes().len(), initial_nodes);
        assert_eq!(state.render_mode, initial_mode);
        assert!((state.camera.distance - initial_cam_dist).abs() < 1e-12);

        state.execute_shortcut(ShortcutAction::ToggleCommandPalette)?;
        assert!(state.command_palette_open);

        state.execute_shortcut(ShortcutAction::ClearSelection)?;
        assert!(!state.command_palette_open);
        assert!(!state.text_input_focused);
        Ok(())
    }

    #[test]
    fn effective_origin_shift_prefers_project_base_point_then_geodetic_centroid()
    -> Result<(), AppError> {
        let demo = AppState::with_demo_scene()?;
        assert_eq!(demo.effective_origin_shift_m(), [0.0, 0.0, 0.0]);

        let mut blank = AppState::new_blank_project()?;
        assert_eq!(blank.effective_origin_shift_m(), [0.0, 0.0, 0.0]);

        let beam_id = blank.create_box_solid(
            "GDM2000 Beam",
            [400_000.0, 4_500_000.0, 3.6],
            [6.0, 0.30, 0.55],
        )?;
        assert!(blank.bus.graph().get(beam_id).is_some());
        let centroid_shift = blank.effective_origin_shift_m();
        assert!((centroid_shift[0] - 400_003.0).abs() < 1e-9);
        assert!((centroid_shift[1] - 4_500_000.15).abs() < 1e-9);
        assert!((centroid_shift[2] - 3.875).abs() < 1e-9);

        let coords = aecr_pig::SharedCoordinates {
            crs_epsg: Some(3375),
            project_base_point_m: [400_000.0, 4_500_000.0, 0.0],
            survey_point_m: [0.0; 3],
            true_north_rad: 0.0,
        };
        blank.apply_command("coords", aecr_pig::Command::SetSharedCoordinates { coords })?;
        assert_eq!(
            blank.effective_origin_shift_m(),
            [400_000.0, 4_500_000.0, 0.0]
        );
        Ok(())
    }

    #[test]
    fn active_plan_level_and_clash_focus_update_from_graph_and_selection() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;

        // Default Column C-204 resolves to Level 02 (+3.6 m).
        let (_, name, elev) = state.active_plan_level();
        assert_eq!(name, "Level 02");
        assert!((elev - 3.6).abs() < 1e-9);

        // Selecting a Level 03 column switches active plan level to Level 03 (+7.2 m).
        let c301_id = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Column C-301")
            .map(|n| n.id)
            .ok_or_else(|| AppError::InvalidInput("missing Column C-301".to_owned()))?;
        state.select_node(Some(c301_id));
        let (_, name3, elev3) = state.active_plan_level();
        assert_eq!(name3, "Level 03");
        assert!((elev3 - 7.2).abs() < 1e-9);

        // Focusing CLASH-0002 updates selected_clash_id and centers camera on clash_point.
        let target_clash = state
            .clash_session
            .get("CLASH-0002")
            .cloned()
            .ok_or_else(|| AppError::InvalidInput("missing CLASH-0002".to_owned()))?;
        state.select_and_focus_clash("CLASH-0002")?;
        assert_eq!(state.selected_clash_id.as_deref(), Some("CLASH-0002"));
        assert_eq!(state.camera.target, target_clash.clash_point);
        assert!(state.camera.distance <= 4.5);
        Ok(())
    }

    #[test]
    fn walk_mode_locks_eye_height_and_fly_mode_moves_in_z() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let level_z = state.active_level_z_m();

        state.set_navigation_mode(super::NavigationMode::Walk);
        let eye_before = state.camera.eye();
        assert!((eye_before[2] - (level_z + 1.65)).abs() < 1e-6);

        // Stepping forward, right, and attempting vertical movement in Walk mode stays locked at level + 1.65 m.
        state.step_camera_walk_fly(2.0, 1.0, 4.0, 0.1, 0.05)?;
        let eye_walk = state.camera.eye();
        assert!(
            (eye_walk[2] - (level_z + 1.65)).abs() < 1e-6,
            "Walk mode must lock eye Z to level + 1.65 m, got {}",
            eye_walk[2]
        );
        let horiz_delta = (eye_walk[0] - eye_before[0]).hypot(eye_walk[1] - eye_before[1]);
        assert!(horiz_delta > 1.5, "Walk step must translate horizontally");

        // Switching to Fly mode allows free Z translation along camera up/forward.
        state.set_navigation_mode(super::NavigationMode::Fly);
        let eye_fly_start = state.camera.eye();
        state.step_camera_walk_fly(0.0, 0.0, 2.5, 0.0, 0.0)?;
        let eye_fly_after = state.camera.eye();
        assert!(
            (eye_fly_after[2] - eye_fly_start[2]).abs() > 1.0,
            "Fly mode must allow vertical Z movement"
        );
        Ok(())
    }

    #[test]
    fn measure_state_computes_exact_deltas_distance_and_readout() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.toggle_measure_tool();
        assert!(state.measure.active);
        assert!(state.measure.result().is_none());

        assert!(state.record_measure_point([0.0, 0.0, 0.0]).is_none());
        let res = state
            .record_measure_point([6.0, 0.0, 0.0])
            .ok_or_else(|| AppError::InvalidInput("expected MeasureResult".to_owned()))?;
        assert!((res.dx_mm - 6000.0).abs() < 1e-9);
        assert!((res.dy_mm - 0.0).abs() < 1e-9);
        assert!((res.dz_mm - 0.0).abs() < 1e-9);
        assert!((res.dist_mm - 6000.0).abs() < 1e-9);
        assert_eq!(
            state.measure.format_readout().as_deref(),
            Some("L = 6,000 mm · ΔX 6,000 · ΔY 0 · ΔZ 0")
        );

        // Verify 3D diagonal (3, 4, 12) m => 13,000 mm exact.
        assert!(state.record_measure_point([1.0, 2.0, 3.0]).is_none());
        let diag = state
            .record_measure_point([4.0, 6.0, 15.0])
            .ok_or_else(|| AppError::InvalidInput("expected diagonal MeasureResult".to_owned()))?;
        assert!((diag.dx_mm - 3000.0).abs() < 1e-9);
        assert!((diag.dy_mm - 4000.0).abs() < 1e-9);
        assert!((diag.dz_mm - 12000.0).abs() < 1e-9);
        assert!((diag.dist_mm - 13000.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn multi_select_shift_toggle_and_batch_delete_undo() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let beam_ids: Vec<NodeId> = state
            .bus
            .graph()
            .nodes()
            .values()
            .filter(|n| matches!(n.payload, NodePayload::BoxSolid { .. }))
            .map(|n| n.id)
            .take(3)
            .collect();
        assert_eq!(beam_ids.len(), 3);
        let a = beam_ids[0];
        let b = beam_ids[1];
        let c = beam_ids[2];
        let hash_before = state.bus.graph().root_hash();

        state.select_single_node(a);
        assert_eq!(state.selected_ids, vec![a]);
        assert_eq!(state.primary_selected(), Some(a));

        state.toggle_select_node(b);
        state.toggle_select_node(c);
        assert_eq!(state.selected_ids, vec![a, b, c]);
        assert_eq!(state.selected.len(), 3);
        assert_eq!(state.primary_selected(), Some(c));

        // Shift+Click toggle off removes b cleanly
        state.toggle_select_node(b);
        assert_eq!(state.selected_ids, vec![a, c]);
        assert_eq!(state.selected.len(), 2);

        // Batch level shift + undo
        let shifted = state.shift_selected_level_z(3.6)?;
        assert_eq!(shifted, 2);
        assert_ne!(state.bus.graph().root_hash(), hash_before);
        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), hash_before);

        // Batch delete + undo restores exact graph and Merkle hash
        let deleted = state.delete_selected()?;
        assert_eq!(deleted, 2);
        assert!(state.selected_ids.is_empty());
        assert!(state.selected.is_empty());
        assert!(state.bus.graph().get(a).is_none());
        assert!(state.bus.graph().get(c).is_none());

        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), hash_before);
        assert!(state.bus.graph().get(a).is_some());
        assert!(state.bus.graph().get(c).is_some());
        Ok(())
    }

    #[test]
    fn copy_paste_clipboard_creates_offset_clones_and_undoes_cleanly() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let target_ids: Vec<NodeId> = state
            .bus
            .graph()
            .nodes()
            .values()
            .filter(|n| matches!(n.payload, NodePayload::BoxSolid { .. }))
            .map(|n| n.id)
            .take(2)
            .collect();
        assert_eq!(target_ids.len(), 2);
        let initial_count = state.bus.graph().nodes().len();
        let initial_hash = state.bus.graph().root_hash();

        let orig_origin = match state.bus.graph().get(target_ids[0]).map(|n| &n.payload) {
            Some(NodePayload::BoxSolid { origin, .. }) => *origin,
            _ => return Err(AppError::InvalidInput("expected BoxSolid".to_owned())),
        };

        state.select_single_node(target_ids[0]);
        state.toggle_select_node(target_ids[1]);
        let copied = state.copy_selected_to_clipboard()?;
        assert_eq!(copied, 2);
        assert_eq!(state.clipboard, target_ids);

        let pasted = state.paste_clipboard_offset(2.5, -1.25, 3.6)?;
        assert_eq!(pasted.len(), 2);
        assert_eq!(state.selected_ids, pasted);
        assert_eq!(state.bus.graph().nodes().len(), initial_count + 2);

        let cloned_origin = match state.bus.graph().get(pasted[0]).map(|n| &n.payload) {
            Some(NodePayload::BoxSolid { origin, .. }) => *origin,
            _ => {
                return Err(AppError::InvalidInput(
                    "expected cloned BoxSolid".to_owned(),
                ));
            }
        };
        assert!((cloned_origin[0] - (orig_origin[0] + 2.5)).abs() < 1e-9);
        assert!((cloned_origin[1] - (orig_origin[1] - 1.25)).abs() < 1e-9);
        assert!((cloned_origin[2] - (orig_origin[2] + 3.6)).abs() < 1e-9);

        state.undo()?;
        assert_eq!(state.bus.graph().nodes().len(), initial_count);
        assert_eq!(state.bus.graph().root_hash(), initial_hash);
        Ok(())
    }

    #[test]
    fn typed_dimension_buffer_computes_exact_end_point_at_length_and_angle() -> Result<(), AppError>
    {
        let mut state = AppState::with_demo_scene()?;
        state.set_authoring_tool(AuthoringTool::DrawWall);
        state.authoring.pending_start = Some([1.0, 2.0, 3.6]);
        state.typed_dim.length_mm = "5000".to_owned();
        state.typed_dim.angle_deg = "36.86989764584402".to_owned();
        state.typed_dim.active = true;

        let preview_end = state
            .compute_typed_dimension_endpoint()
            .ok_or_else(|| AppError::InvalidInput("expected valid typed endpoint".to_owned()))?;
        assert!((preview_end[0] - 5.0).abs() < 1e-6);
        assert!((preview_end[1] - 5.0).abs() < 1e-6);
        assert!((preview_end[2] - 3.6).abs() < 1e-9);

        let before_count = state.bus.graph().nodes().len();
        let committed_end = state.apply_typed_dimension()?;
        assert!((committed_end[0] - 5.0).abs() < 1e-6);
        assert!((committed_end[1] - 5.0).abs() < 1e-6);
        assert!((committed_end[2] - 3.6).abs() < 1e-9);
        assert!(!state.typed_dim.active);
        assert!(!state.text_input_focused);
        assert!(state.bus.graph().nodes().len() > before_count);

        // Also test PlaceBeam at 90 deg
        state.set_authoring_tool(AuthoringTool::PlaceBeam);
        state.authoring.pending_start = Some([0.0, 0.0, 3.6]);
        state.typed_dim.length_mm = "6000".to_owned();
        state.typed_dim.angle_deg = "90".to_owned();
        state.typed_dim.active = true;
        let beam_end = state.apply_typed_dimension()?;
        assert!(beam_end[0].abs() < 1e-9);
        assert!((beam_end[1] - 6.0).abs() < 1e-9);
        assert!((beam_end[2] - 3.6).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn schedule_inline_edit_updates_pig_graph_and_recomputes_merkle_hash() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let beam_id = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Beam B-201")
            .map(|n| n.id)
            .ok_or_else(|| AppError::InvalidInput("Beam B-201 not found".to_owned()))?;
        let hash_0 = state.bus.graph().root_hash();

        state.update_schedule_element_field(beam_id, ScheduleField::Name, "Beam B-201-REV")?;
        let hash_1 = state.bus.graph().root_hash();
        assert_ne!(hash_1, hash_0);
        let renamed = state
            .bus
            .graph()
            .get(beam_id)
            .ok_or_else(|| AppError::InvalidInput("beam missing after rename".to_owned()))?;
        assert_eq!(renamed.name, "Beam B-201-REV");

        state.update_schedule_element_field(beam_id, ScheduleField::SectionWidthMm, "450")?;
        let hash_2 = state.bus.graph().root_hash();
        assert_ne!(hash_2, hash_1);

        state.update_schedule_element_field(beam_id, ScheduleField::SectionDepthMm, "750")?;
        let hash_3 = state.bus.graph().root_hash();
        assert_ne!(hash_3, hash_2);

        let updated = state
            .bus
            .graph()
            .get(beam_id)
            .ok_or_else(|| AppError::InvalidInput("beam missing after resize".to_owned()))?;
        match updated.payload {
            NodePayload::BoxSolid { size, .. } => {
                assert!((size[1] - 0.45).abs() < 1e-9);
                assert!((size[2] - 0.75).abs() < 1e-9);
            }
            _ => return Err(AppError::InvalidInput("expected BoxSolid beam".to_owned())),
        }

        // Undo all 3 schedule edits cleanly back to original Merkle root hash
        state.undo()?;
        state.undo()?;
        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), hash_0);
        Ok(())
    }

    #[test]
    fn timeliner_cpm_and_scurve_initialize_and_attach_live_pig_elements() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert!(
            state.timeliner.tasks.len() >= 7,
            "expected multi-level structural schedule tasks"
        );
        let cpm = state
            .timeliner_cpm
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("timeliner_cpm not solved".to_owned()))?;
        assert!((cpm.project_duration_days - 120.0).abs() < 1e-6);
        assert!(
            !cpm.critical_path.is_empty(),
            "expected non-empty critical path"
        );

        let attached_total: usize = state
            .timeliner
            .tasks
            .iter()
            .map(|t| t.attached_guids.len())
            .sum();
        assert!(
            attached_total >= 40,
            "expected auto_attach_rules to bind live PIG elements, got {attached_total}"
        );

        let total_cost = state.timeliner.total_planned_cost();
        assert!(total_cost > 1_000_000.0);
        let last_pt = state
            .timeliner_scurve
            .last()
            .ok_or_else(|| AppError::InvalidInput("timeliner_scurve is empty".to_owned()))?;
        assert!((last_pt.cumulative_cost - total_cost).abs() < 1e-3);
        assert!((last_pt.percent_complete - 100.0).abs() < 1e-6);

        let rev_before = state.overlay_revision;
        state.step_timeliner_day(5.0);
        assert!((state.timeliner_day - 59.0).abs() < 1e-6);
        assert!(state.overlay_revision > rev_before);

        state.set_timeliner_day(999.0);
        assert!((state.timeliner_day - 120.0).abs() < 1e-6);
        state.set_timeliner_day(-10.0);
        assert!(state.timeliner_day.abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn civil_corridor_and_pipe_network_compute_live_metrics_via_aecr_civil() -> Result<(), AppError>
    {
        let mut state = AppState::with_demo_scene()?;
        let summary = state.refresh_civil_site()?.clone();

        assert!(
            summary.corridor_stations >= 20,
            "expected multi-station corridor sweep, got {}",
            summary.corridor_stations
        );
        assert!(
            summary.corridor_length_m > 40.0,
            "expected >40 m corridor length, got {}",
            summary.corridor_length_m
        );
        assert!(
            summary.corridor_pavement_m3 > 50.0,
            "expected positive pavement volume from CorridorEngine, got {}",
            summary.corridor_pavement_m3
        );
        assert!(
            summary.corridor_cut_m3.is_finite()
                && summary.corridor_fill_m3.is_finite()
                && (summary.corridor_cut_m3 + summary.corridor_fill_m3) > 0.0,
            "expected live corridor earthwork volumes"
        );
        assert!(
            summary.grading_daylight_vertices >= 12,
            "expected GradingEngine daylight polyline vertices, got {}",
            summary.grading_daylight_vertices
        );
        assert_eq!(summary.pipe_count, 3);
        assert!(summary.pipe_total_length_m > 25.0);
        assert!(
            summary.pipe_max_capacity_ls > 150.0,
            "expected realistic Manning full-pipe capacity in L/s, got {}",
            summary.pipe_max_capacity_ls
        );
        assert!(
            summary.pipe_min_velocity_ms >= 0.6 && summary.pipe_max_velocity_ms <= 3.0,
            "expected self-cleansing velocity in [0.6, 3.0] m/s, got {}..{}",
            summary.pipe_min_velocity_ms,
            summary.pipe_max_velocity_ms
        );
        assert!(
            summary.pipe_min_cover_m >= 0.9,
            "expected minimum pipe cover >= 0.90 m, got {}",
            summary.pipe_min_cover_m
        );
        assert!(
            summary.pipe_passes_all_checks && summary.pipe_violation_count == 0,
            "expected gravity stormwater PipeNetwork to pass all HGL/Manning checks, violations={}",
            summary.pipe_violation_count
        );

        let sheet = state.evaluate_plan_sheet()?;
        let has_rev_cloud = sheet.primitives.iter().any(|p| {
            matches!(
                p,
                aecr_draw::SheetPrimitive::RevisionCloud { metadata, .. }
                    if metadata.revision_id == "REV 01"
                        && metadata.description.contains("C-204")
            )
        });
        assert!(
            has_rev_cloud,
            "expected S-101 EvaluatedSheet to contain REV 01 C-204 RevisionCloud"
        );
        Ok(())
    }

    #[test]
    fn timeliner_play_pause_toggle_updates_state() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert!(!state.timeliner_playing);

        state.toggle_timeliner_playing();
        assert!(state.timeliner_playing);
        assert!(state.status_message.contains("Playing"));

        state.toggle_timeliner_playing();
        assert!(!state.timeliner_playing);
        assert!(state.status_message.contains("Paused"));

        state.set_timeliner_playing(true);
        assert!(state.timeliner_playing);
        state.set_timeliner_playing(false);
        assert!(!state.timeliner_playing);
        Ok(())
    }

    #[test]
    fn visual_script_evaluates_and_applies_atomically_to_pig_graph_with_undo()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let initial_node_count = state.bus.graph().nodes().len();

        let eval = state.evaluate_visual_script()?;
        assert_eq!(eval.eval_order.len(), 6);
        assert_eq!(
            eval.emitted_elements.len(),
            11,
            "expected 6 canopy columns + 5 canopy beams from seeded parametric bay DAG"
        );
        assert_eq!(state.script_eval.as_ref(), Some(&eval));

        let created_ids = state.apply_visual_script_to_model()?;
        assert_eq!(created_ids.len(), 11);
        assert_eq!(state.bus.graph().nodes().len(), initial_node_count + 11);
        for id in &created_ids {
            assert!(
                state.bus.graph().nodes().contains_key(id),
                "expected emitted NodeId {id:?} to exist in PigGraph"
            );
        }

        // Single undo reverses the entire atomic visual script batch.
        state.undo()?;
        assert_eq!(state.bus.graph().nodes().len(), initial_node_count);
        for id in &created_ids {
            assert!(!state.bus.graph().nodes().contains_key(id));
        }

        // Single redo restores all 11 parametric elements.
        state.redo()?;
        assert_eq!(state.bus.graph().nodes().len(), initial_node_count + 11);
        Ok(())
    }

    #[test]
    fn lighting_preset_switches_between_daylight_overcast_and_golden_hour() -> Result<(), AppError>
    {
        use super::LightingPreset;

        let mut state = AppState::with_demo_scene()?;
        assert_eq!(state.lighting_preset, LightingPreset::Daylight);
        assert_eq!(
            state.lighting_preset.to_config(),
            aecr_view::LightingConfig::daylight_architectural()
        );

        let rev0 = state.overlay_revision;
        state.set_lighting_preset(LightingPreset::Overcast);
        assert_eq!(state.lighting_preset, LightingPreset::Overcast);
        assert_eq!(
            state.lighting_preset.to_config(),
            aecr_view::LightingConfig::overcast_studio()
        );
        assert!(state.overlay_revision > rev0);
        assert!(state.status_message.contains("Overcast"));

        let rev1 = state.overlay_revision;
        state.set_lighting_preset(LightingPreset::GoldenHour);
        assert_eq!(state.lighting_preset, LightingPreset::GoldenHour);
        assert_eq!(
            state.lighting_preset.to_config(),
            aecr_view::LightingConfig::golden_hour()
        );
        assert!(state.overlay_revision > rev1);
        assert!(state.status_message.contains("Golden Hour"));

        // Golden Hour sun is warmer and lower than Daylight.
        let golden = LightingPreset::GoldenHour.to_config();
        let daylight = LightingPreset::Daylight.to_config();
        assert!(golden.sun_direction[2] < daylight.sun_direction[2]);
        assert!(
            golden.sun_color[0] / golden.sun_color[2]
                > daylight.sun_color[0] / daylight.sun_color[2]
        );

        state.set_lighting_preset(LightingPreset::Daylight);
        assert_eq!(state.lighting_preset, LightingPreset::Daylight);
        Ok(())
    }

    #[test]
    fn camera_and_selection_signal_states_sync_with_app_state() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let mut cam_sig = state.camera_signal_state();
        let mut sel_sig = state.selection_signal_state();

        assert_eq!(cam_sig.camera, state.camera);
        assert_eq!(cam_sig.navigation_mode, state.navigation_mode);
        assert_eq!(cam_sig.section_enabled, state.section_enabled);
        assert_eq!(cam_sig.camera_rev, state.camera_revision);
        assert_eq!(sel_sig.primary_selected, state.primary_selected());
        assert_eq!(sel_sig.active_tool, state.authoring.active_tool);
        assert_eq!(sel_sig.hovered_id, None);

        // Orbit/zoom/section changes update camera_revision and sync into CameraSignalState.
        let rev_before = cam_sig.camera_rev;
        state.orbit_by(24.0, -12.0)?;
        state.zoom_by(-1.0)?;
        state.toggle_section_box();
        assert!(cam_sig.sync_from_app_state(&state));
        assert!(cam_sig.camera_rev > rev_before);
        assert_eq!(cam_sig.camera, state.camera);
        assert!(cam_sig.section_enabled);

        // Applying a mutated CameraSignalState back into AppState preserves sync.
        cam_sig.navigation_mode = super::NavigationMode::Fly;
        cam_sig.apply_to_app_state(&mut state);
        assert_eq!(state.navigation_mode, super::NavigationMode::Fly);

        // Selection, tool, and hover sync bidirectionally with SelectionSignalState.
        state.set_authoring_tool(AuthoringTool::Move);
        state.select_node(Some(NodeId(15)));
        state.hovered_id = Some(NodeId(14));
        assert!(sel_sig.sync_from_app_state(&state));
        assert_eq!(sel_sig.primary_selected, Some(NodeId(15)));
        assert_eq!(sel_sig.hovered_id, Some(NodeId(14)));
        assert_eq!(sel_sig.active_tool, AuthoringTool::Move);

        sel_sig.selected_ids = vec![NodeId(14)];
        sel_sig.primary_selected = Some(NodeId(14));
        sel_sig.hovered_id = None;
        sel_sig.active_tool = AuthoringTool::Select;
        sel_sig.apply_to_app_state(&mut state);
        assert_eq!(state.primary_selected(), Some(NodeId(14)));
        assert_eq!(state.hovered_id, None);
        assert_eq!(state.authoring.active_tool, AuthoringTool::Select);
        Ok(())
    }

    #[test]
    fn civil_plan_profile_sheet_builds_live_primitives_from_aecr_draw() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let sheet = state.evaluate_civil_plan_profile_sheet()?;
        assert!((sheet.width_mm - 420.0).abs() < 1e-6);
        assert!((sheet.height_mm - 297.0).abs() < 1e-6);
        assert_eq!(sheet.title_block.drawing_no, "C-101");
        assert!(sheet.primitives.len() > 40);

        let has_plan_title = sheet.primitives.iter().any(|p| {
            matches!(
                p,
                aecr_draw::SheetPrimitive::Text { content, .. } if content.contains("PLAN VIEW")
            )
        });
        let has_profile_title = sheet.primitives.iter().any(|p| {
            matches!(
                p,
                aecr_draw::SheetPrimitive::Text { content, .. } if content.contains("PROFILE")
            )
        });
        assert!(has_plan_title, "expected PLAN VIEW header primitive");
        assert!(has_profile_title, "expected PROFILE header primitive");

        let svg = crate::io::compile_civil_plan_profile_bytes(
            &state,
            crate::io::CivilSheetExportFormat::Svg,
        )?;
        let pdf = crate::io::compile_civil_plan_profile_bytes(
            &state,
            crate::io::CivilSheetExportFormat::Pdf,
        )?;
        let dxf = crate::io::compile_civil_plan_profile_bytes(
            &state,
            crate::io::CivilSheetExportFormat::DxfR2018,
        )?;
        assert!(String::from_utf8_lossy(&svg).contains("<svg"));
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&dxf).contains("AC1032"));
        Ok(())
    }

    #[test]
    fn visual_script_parameter_edit_recomputes_dag_and_node_position() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let res1 = state.update_script_node_number("bay_span", 8.0)?;
        let h1 = res1
            .outputs
            .get("clear_height")
            .ok_or_else(|| AppError::InvalidInput("missing clear_height output".to_owned()))?;
        assert_eq!(*h1, aecr::script::ScriptValue::Number(4.8));

        let res2 = state.update_script_node_formula("clear_height", "span * 0.5 + 1.0")?;
        let h2 = res2
            .outputs
            .get("clear_height")
            .ok_or_else(|| AppError::InvalidInput("missing clear_height output".to_owned()))?;
        assert_eq!(*h2, aecr::script::ScriptValue::Number(5.0));

        let moved = state.move_script_node("bay_span", 112.0, 184.0)?;
        assert_eq!(moved, [112.0, 184.0]);
        let node = state
            .script_graph
            .nodes
            .iter()
            .find(|n| n.id == "bay_span")
            .ok_or_else(|| AppError::InvalidInput("missing bay_span node".to_owned()))?;
        assert_eq!(node.position_xy, [112.0, 184.0]);
        Ok(())
    }

    #[test]
    fn clone_active_family_type_evaluates_formulas_via_aecr_pig() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.select_library_family("door-single-flush", "900x2100");
        let (new_type_id, evaluated) =
            state.clone_active_family_type("Wide Access 1200", Some("height_m * 0.5 + 0.15"))?;
        assert_eq!(state.active_family_type_id, new_type_id);
        let width = evaluated
            .get("width_m")
            .copied()
            .ok_or_else(|| AppError::InvalidInput("missing evaluated width_m".to_owned()))?;
        assert!((width - 1.20).abs() < 1e-6, "expected 1.20 m, got {width}");

        let effective = state.effective_active_family_params();
        let eff_w = effective
            .get("width_m")
            .and_then(aecr_pig::FamilyParamValue::as_length_m)
            .ok_or_else(|| AppError::InvalidInput("missing effective width_m".to_owned()))?;
        assert!((eff_w - 1.20).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn worksharing_borrow_grant_relinquish_and_conflict_resolution_update_state()
    -> Result<(), AppError> {
        use super::{ConflictResolution, StudioView};
        use aecr_pig::ActorId;

        let mut state = AppState::with_demo_scene()?;

        // Seeded realistic multi-discipline worksets + 1 pending request + 1 active conflict.
        assert_eq!(state.workset_descriptors.len(), 3);
        assert_eq!(
            state
                .workset_registry
                .owner_of(NodeId(14))
                .map(ActorId::as_str),
            Some("ali@struct")
        );
        assert_eq!(
            state
                .workset_registry
                .owner_of(NodeId(11))
                .map(ActorId::as_str),
            Some("sara@mep")
        );
        assert_eq!(state.workset_registry.owner_of(NodeId(16)), None);
        assert_eq!(state.workset_registry.pending_requests().len(), 1);
        assert_eq!(state.merge_conflicts.len(), 1);
        assert!(state.merge_conflicts[0].resolved.is_none());

        // Grant pending borrow request on NodeId(14) transfers lease to local-engineer.
        let requester = state.cde.actor.clone();
        let _ = state.grant_workset_borrow(&requester, NodeId(14))?;
        assert_eq!(
            state.workset_registry.owner_of(NodeId(14)),
            Some(&requester)
        );
        assert!(state.workset_registry.pending_requests().is_empty());

        // Request borrow on MEP Risers (NodeId(11) leased by sara@mep) queues a new request.
        let _ = state.request_workset_borrow(NodeId(11), "Coordinate shaft opening")?;
        assert_eq!(state.workset_registry.pending_requests().len(), 1);

        // Force relinquish evicts sara@mep from NodeId(11).
        let _ = state.force_relinquish_workset(NodeId(11), "Admin override")?;
        assert_eq!(state.workset_registry.owner_of(NodeId(11)), None);

        // Resolving merge conflict with AcceptRemote updates Column C-204 to 500x500 mm.
        let _ = state.resolve_merge_conflict(NodeId(14), ConflictResolution::AcceptRemote)?;
        assert_eq!(
            state.merge_conflicts[0].resolved,
            Some(ConflictResolution::AcceptRemote)
        );
        let updated = state
            .bus
            .graph()
            .get(NodeId(14))
            .ok_or_else(|| AppError::InvalidInput("missing NodeId(14)".to_owned()))?;
        if let NodePayload::BoxSolid { size, .. } = updated.payload {
            assert!((size[0] - 0.50).abs() < 1e-6);
            assert!((size[1] - 0.50).abs() < 1e-6);
        } else {
            return Err(AppError::InvalidInput(
                "expected BoxSolid for NodeId(14)".to_owned(),
            ));
        }

        // Focus in 3D selects the node and switches to Model3D.
        state.studio_view = StudioView::SyncCde;
        state.focus_node_in_3d(NodeId(14));
        assert_eq!(state.studio_view, StudioView::Model3D);
        assert!(state.selected.contains(&NodeId(14)));
        Ok(())
    }

    #[test]
    fn single_authority_engine_syncs_bidirectionally_between_ui_and_axp() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert_eq!(state.rendered_revision, state.engine.revision());
        let initial_count = state.bus.graph().nodes().len();
        assert_eq!(
            state.engine.read_world(|w| w.bus.graph().nodes().len()),
            initial_count
        );

        // 1. UI wall creation synchronizes into BimSessionEngine.
        let wall_id = state.create_wall("Engine Sync Wall", [1.0, 2.0], [7.0, 2.0], 3.0, 0.2)?;
        assert_eq!(state.bus.graph().nodes().len(), initial_count + 1);
        assert!(
            state
                .engine
                .read_world(|w| w.bus.graph().get(wall_id).is_some())
        );

        // 2. Mutation committed directly on BimSessionEngine via AXP refreshes AppState caches.
        let axp_id = state.engine.read_world(|w| w.next_free_node_id());
        let outcome = state.engine.apply_atomic_batch(
            "aec-axp-test",
            "Add AXP Partition Wall",
            vec![aecr_pig::Command::UpsertNode {
                node: aecr_axp::make_node(
                    axp_id.0,
                    "AXP Partition Wall",
                    aecr_pig::NodeKind::SolidFeature,
                    vec![NodeId(1)],
                    aecr_pig::NodePayload::BoxSolid {
                        origin: [3.0, 4.0, 0.0],
                        size: [4.0, 0.25, 3.2],
                    },
                ),
            }],
            None,
        )?;
        assert!(outcome.post_revision > state.rendered_revision);
        state.sync_from_engine()?;

        assert_eq!(state.rendered_revision, state.engine.revision());
        assert_eq!(state.bus.graph().nodes().len(), initial_count + 2);
        assert!(state.bus.graph().get(axp_id).is_some());

        // 3. Blank project helper initializes synchronized engine and activity bus.
        let blank = AppState::new_blank()?;
        assert_eq!(blank.rendered_revision, blank.engine.revision());
        assert_eq!(blank.bus.graph().nodes().len(), 1);
        assert_eq!(blank.engine.read_world(|w| w.bus.graph().nodes().len()), 1);
        Ok(())
    }

    #[test]
    fn two_level_bvh_and_visibility_isolate_hide_show_all_skip_geometry_rebuild()
    -> Result<(), AppError> {
        use aecr_view::VisibilityMode;

        let mut state = AppState::with_demo_scene()?;
        let tl = state.two_level_bvh.as_ref().ok_or_else(|| {
            AppError::InvalidInput("expected TwoLevelBvh on demo scene".to_owned())
        })?;
        assert!(tl.instance_count() > 20);
        assert!(
            tl.blas_pool.len() < tl.instance_count(),
            "expected shared BLAS prototypes across Meridian Office solids ({} blas vs {} insts)",
            tl.blas_pool.len(),
            tl.instance_count()
        );

        let (w, h) = state.viewport_size;
        let cx = f64::from(w) * 0.5;
        let cy = f64::from(h) * 0.5;
        let first_hit = state
            .pick_at(cx, cy)?
            .ok_or_else(|| AppError::InvalidInput("expected center pick hit".to_owned()))?;

        // Isolate selected element without bumping geometry_revision.
        let geo_before = state.geometry_revision;
        let ovl_before = state.overlay_revision;
        state.isolate_selected();
        assert_eq!(state.geometry_revision, geo_before);
        assert!(state.overlay_revision > ovl_before);
        assert!(matches!(state.visibility, VisibilityMode::AllowList(_)));
        assert!(state.visibility.is_visible(first_hit));
        assert_eq!(state.pick_at(cx, cy)?, Some(first_hit));

        // Hiding the isolated element makes the exact same ray miss (or hit nothing).
        state.hide_selected();
        assert_eq!(state.geometry_revision, geo_before);
        assert!(!state.visibility.is_visible(first_hit));
        assert_ne!(state.pick_at(cx, cy)?, Some(first_hit));

        // Show All restores VisibilityMode::All and picking without geometry rebuild.
        state.show_all();
        assert_eq!(state.geometry_revision, geo_before);
        assert_eq!(state.visibility, VisibilityMode::All);
        assert_eq!(state.pick_at(cx, cy)?, Some(first_hit));
        Ok(())
    }

    #[test]
    fn spacebar_nudge_and_create_similar_shortcuts_mutate_cleanly() -> Result<(), AppError> {
        use crate::authoring::WallLocationLine;
        use crate::shortcuts::NudgeStepKind;

        let mut state = AppState::with_demo_scene()?;
        let col_id = NodeId(14);
        state.select_node(Some(col_id));

        let orig_origin = match state.bus.graph().get(col_id).map(|n| &n.payload) {
            Some(NodePayload::BoxSolid { origin, .. }) => *origin,
            _ => return Err(AppError::InvalidInput("expected BoxSolid".to_owned())),
        };

        // 1. Nudge by 1 mm, 10 mm, 100 mm.
        state.execute_shortcut(ShortcutAction::NudgeSelected {
            dx_sign: 1,
            dy_sign: 0,
            step_kind: NudgeStepKind::Fine1mm,
        })?;
        state.execute_shortcut(ShortcutAction::NudgeSelected {
            dx_sign: 0,
            dy_sign: 1,
            step_kind: NudgeStepKind::Default10mm,
        })?;
        state.execute_shortcut(ShortcutAction::NudgeSelected {
            dx_sign: 1,
            dy_sign: 0,
            step_kind: NudgeStepKind::Coarse100mm,
        })?;
        let nudged_origin = match state.bus.graph().get(col_id).map(|n| &n.payload) {
            Some(NodePayload::BoxSolid { origin, .. }) => *origin,
            _ => return Err(AppError::InvalidInput("expected BoxSolid".to_owned())),
        };
        assert!((nudged_origin[0] - (orig_origin[0] + 0.101)).abs() < 1e-9);
        assert!((nudged_origin[1] - (orig_origin[1] + 0.010)).abs() < 1e-9);

        // 2. Create Similar on selected column activates PlaceColumn.
        state.execute_shortcut(ShortcutAction::CreateSimilar)?;
        assert_eq!(state.authoring.active_tool, AuthoringTool::PlaceColumn);

        // 3. Spacebar in PlaceFamily rotates 90 degrees.
        state.select_library_family("furn-plaza-bench", "2200-backless");
        assert_eq!(state.placement_rotation_deg, 0);
        state.execute_shortcut(ShortcutAction::SpaceRotateOrFlip)?;
        assert_eq!(state.placement_rotation_deg, 90);

        // 4. Spacebar in DrawWall flips WallLocationLine.
        state.set_authoring_tool(AuthoringTool::DrawWall);
        assert_eq!(
            state.authoring.wall_location_line,
            WallLocationLine::Centerline
        );
        state.execute_shortcut(ShortcutAction::SpaceRotateOrFlip)?;
        assert_eq!(
            state.authoring.wall_location_line,
            WallLocationLine::FinishFaceExterior
        );
        state.execute_shortcut(ShortcutAction::SpaceRotateOrFlip)?;
        assert_eq!(
            state.authoring.wall_location_line,
            WallLocationLine::FinishFaceInterior
        );
        Ok(())
    }

    #[test]
    fn plan_scope_box_presets_validate_and_crop_plan_sheet() -> Result<(), AppError> {
        assert!(PlanScopeBoxPreset::None.to_scope_box().is_none());
        for preset in [
            PlanScopeBoxPreset::CoreZone,
            PlanScopeBoxPreset::EastWing,
            PlanScopeBoxPreset::WestWing,
        ] {
            let sb = preset.to_scope_box().ok_or_else(|| {
                AppError::InvalidInput(format!("missing scope box for {preset:?}"))
            })?;
            sb.validate()?;
            assert!(sb.draw_boundary);
        }

        let mut state = AppState::with_demo_scene()?;
        let full_sheet = state.evaluate_plan_sheet()?;
        state.set_plan_scope_box(PlanScopeBoxPreset::CoreZone);
        state.set_plan_clip_annotations(true);
        let cropped_sheet = state.evaluate_plan_sheet()?;
        assert!(!cropped_sheet.primitives.is_empty());
        assert!((cropped_sheet.width_mm - full_sheet.width_mm).abs() < 1.0e-6);
        Ok(())
    }

    #[test]
    fn ids_drop_and_isolate_failing_nodes_sets_allow_list_visibility() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let ids_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ids xmlns="http://standards.buildingsmart.org/IDS" xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <specifications>
    <specification name="ElementsRequireFireRating" ifcVersion="IFC4X3_ADD2">
      <applicability minOccurs="1" maxOccurs="unbounded">
        <entity><name><simpleValue>IFCBUILDINGELEMENTPROXY</simpleValue></name></entity>
      </applicability>
      <requirements>
        <property dataType="IFCLABEL" cardinality="required">
          <propertySet><simpleValue>Pset_BuildingElementProxyCommon</simpleValue></propertySet>
          <baseName><simpleValue>FireRating</simpleValue></baseName>
          <value><simpleValue>REI120</simpleValue></value>
        </property>
      </requirements>
    </specification>
  </specifications>
</ids>"#;
        let ids_path =
            std::env::temp_dir().join(format!("aec_studio_drop_audit_{}.ids", std::process::id()));
        std::fs::write(&ids_path, ids_xml.as_bytes())?;
        let msg = state.import_dropped_file(&ids_path)?;
        let _ = std::fs::remove_file(&ids_path);

        assert!(msg.contains("IDS 1.0 audit"));
        assert_eq!(state.studio_view, StudioView::CodeAudit);
        assert_eq!(state.code_audit_mode, CodeAuditMode::IdsAudit);
        let audit = state
            .ids_audit
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("missing ids_audit".to_owned()))?;
        assert_eq!(audit.total_specs, 1);
        assert_eq!(audit.failing_specs, 1);
        assert!(!audit.all_failing_node_ids.is_empty());

        let failing_ids = audit.all_failing_node_ids.clone();
        state.select_and_isolate_ids_nodes(&failing_ids, true);
        assert_eq!(state.studio_view, StudioView::Model3D);
        match &state.visibility {
            VisibilityMode::AllowList(allowed) => {
                assert_eq!(allowed.len(), failing_ids.len());
                for id in &failing_ids {
                    assert!(allowed.contains(id));
                }
            }
            other => {
                return Err(AppError::InvalidInput(format!(
                    "expected VisibilityMode::AllowList, got {other:?}"
                )));
            }
        }
        Ok(())
    }

    #[test]
    fn meridian_timeliner_evm_and_monte_carlo_produce_valid_metrics() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let evm = state
            .timeliner_evm
            .ok_or_else(|| AppError::InvalidInput("missing timeliner_evm".to_owned()))?;
        assert!(evm.spi.is_finite() && evm.spi > 0.5 && evm.spi < 1.5);
        assert!(evm.cpi.is_finite() && evm.cpi > 0.5 && evm.cpi < 1.5);
        assert!(evm.ev > 0.0);
        assert!(evm.eac >= evm.bac);

        let mc = state
            .timeliner_mc
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("missing timeliner_mc".to_owned()))?;
        assert_eq!(mc.trials, 2_000);
        assert!(mc.p50_days <= mc.p80_days);
        assert!(mc.p80_days <= mc.p95_days);
        assert!(!mc.tornado_sensitivity.is_empty());

        state.run_timeliner_monte_carlo(500);
        let mc2 = state
            .timeliner_mc
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("missing updated timeliner_mc".to_owned()))?;
        assert_eq!(mc2.trials, 500);
        assert!(mc2.p50_days <= mc2.p80_days && mc2.p80_days <= mc2.p95_days);
        Ok(())
    }

    #[test]
    fn schedule_conditional_format_rules_evaluate_badges_correctly() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let row = ScheduleRowSpec {
            id: NodeId(42),
            category: "Beam",
            level: "Level 02",
            name: "Beam B-201".to_owned(),
            width_mm: Some(450),
            depth_mm: Some(300),
            length_m: 6.5,
            short_hash: "deadbeef".to_owned(),
        };

        let len_badges = state.evaluate_schedule_cell_badges(&row, "length_m");
        assert_eq!(len_badges, vec![("LONG SPAN".to_owned(), "cf-tone-accent")]);

        let depth_badges = state.evaluate_schedule_cell_badges(&row, "depth_mm");
        assert_eq!(depth_badges, vec![("SLENDER".to_owned(), "cf-tone-warn")]);

        let width_badges = state.evaluate_schedule_cell_badges(&row, "width_mm");
        assert_eq!(width_badges, vec![("HEAVY".to_owned(), "cf-tone-info")]);

        let nominal = ScheduleRowSpec {
            width_mm: Some(300),
            depth_mm: Some(500),
            length_m: 4.5,
            ..row.clone()
        };
        assert!(
            state
                .evaluate_schedule_cell_badges(&nominal, "length_m")
                .is_empty()
        );
        assert!(
            state
                .evaluate_schedule_cell_badges(&nominal, "depth_mm")
                .is_empty()
        );
        assert!(
            state
                .evaluate_schedule_cell_badges(&nominal, "width_mm")
                .is_empty()
        );

        state.toggle_schedule_format_rules();
        assert!(!state.schedule_format_rules_enabled);
        assert!(
            state
                .evaluate_schedule_cell_badges(&row, "length_m")
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn point_cloud_stream_frustum_streaming_bumps_revision() -> Result<(), AppError> {
        let mut samples = Vec::new();
        for i in 0..32 {
            let t = f64::from(i) * 0.1;
            samples.push(aecr_civil::PointSample {
                xyz_m: [t, 0.5, 1.0],
                intensity: 40_000,
                classification: 6,
                rgb: [200, 140, 100],
            });
        }
        let handle = crate::io::build_point_cloud_stream_from_samples(
            "unit-scan.las",
            &samples,
            Some(32647),
        )?;
        assert_eq!(handle.total_points, 32);
        assert!(!handle.index.is_empty());

        let mut state = AppState::new_blank_project()?;
        state.camera = OrbitCamera::new(
            [1.5, 0.5, 1.0],
            0.0,
            0.4,
            10.0,
            ProjectionMode::Perspective {
                fov_y_rad: 45.0_f64.to_radians(),
            },
        )?;
        let msg = state.attach_point_cloud_stream(handle, "point cloud")?;
        assert!(msg.contains("EPSG:32647"));
        assert_eq!(state.bus.graph().shared_coords().crs_epsg, Some(32647));
        assert!(!state.point_cloud_tiles.is_empty());
        let rev_loaded = state.point_cloud_revision;
        assert!(rev_loaded >= 1);

        // Aim camera far away so the tile leaves the view frustum and revision bumps.
        state.camera = OrbitCamera::new(
            [500.0, 500.0, 1.0],
            0.0,
            0.4,
            10.0,
            ProjectionMode::Perspective {
                fov_y_rad: 45.0_f64.to_radians(),
            },
        )?;
        let active_far = state.refresh_point_cloud_frustum()?;
        assert_eq!(active_far, 0);
        assert!(state.point_cloud_revision > rev_loaded);
        Ok(())
    }

    #[test]
    fn set_project_crs_applies_shared_coordinates_with_undo_parity() -> Result<(), AppError> {
        let mut state = AppState::new_blank_project()?;
        assert_eq!(state.bus.graph().shared_coords().crs_epsg, None);

        let msg = state.set_project_crs(32647, [650_000.0, 1_520_000.0, 10.0], 12.5)?;
        assert!(msg.contains("EPSG:32647"));
        let coords = *state.bus.graph().shared_coords();
        assert_eq!(coords.crs_epsg, Some(32647));
        assert_eq!(coords.survey_point_m, [650_000.0, 1_520_000.0, 10.0]);
        assert!((coords.true_north_rad - 12.5_f64.to_radians()).abs() < 1e-12);

        state.undo()?;
        assert_eq!(state.bus.graph().shared_coords().crs_epsg, None);

        state.redo()?;
        assert_eq!(state.bus.graph().shared_coords().crs_epsg, Some(32647));

        assert!(state.set_project_crs(999_999, [0.0; 3], 0.0).is_err());
        Ok(())
    }

    #[test]
    fn point_cloud_deviation_heatmap_and_scan_to_bim_stage_into_spatial_diff()
    -> Result<(), AppError> {
        let mut state = AppState::new_blank_project()?;
        let _ = state.create_box_solid("RefWall", [0.0, 0.0, 0.0], [6.0, 0.2, 3.2])?;

        // Three points off the y = 0.2 face: 2 mm (Ok/green), 10 mm (Warn/amber), 40 mm (Fail/red).
        state.point_cloud_tiles = vec![Arc::new(PointCloudTilePayload {
            tile_id: 1,
            tile_origin_m: [3.0, 0.2, 1.6],
            vertices: vec![
                PointGpuVertex::new([0.0, 0.002, 0.0], 200, 200, 200, 255),
                PointGpuVertex::new([0.0, 0.010, 0.0], 200, 200, 200, 255),
                PointGpuVertex::new([0.0, 0.040, 0.0], 200, 200, 200, 255),
            ],
        })];
        let rev_before = state.point_cloud_revision;
        let dev_msg = state.run_point_cloud_deviation_heatmap()?;
        assert!(dev_msg.contains("OK 1"));
        assert!(dev_msg.contains("Warn 1"));
        assert!(dev_msg.contains("Fail 1"));
        assert!(state.point_cloud_revision > rev_before);

        let summary = state
            .point_cloud_deviation
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("missing point_cloud_deviation".to_owned()))?;
        assert_eq!(summary.sample_count, 3);
        assert_eq!(summary.ok_count, 1);
        assert_eq!(summary.warn_count, 1);
        assert_eq!(summary.fail_count, 1);
        assert_eq!(
            state.point_cloud_tiles[0].vertices[0].rgba8,
            crate::gpu_compositor::pack_rgba8(34, 197, 94, 255)
        );
        assert_eq!(
            state.point_cloud_tiles[0].vertices[1].rgba8,
            crate::gpu_compositor::pack_rgba8(245, 158, 11, 255)
        );
        assert_eq!(
            state.point_cloud_tiles[0].vertices[2].rgba8,
            crate::gpu_compositor::pack_rgba8(239, 68, 68, 255)
        );

        // Synthetic vertical wall scan (12 x 10 = 120 points on y = 3.0) for Scan-to-BIM.
        let mut wall_verts = Vec::new();
        for ix in 0..12 {
            for iz in 0..10 {
                let x = (ix as f32) * 0.4;
                let z = (iz as f32) * 0.32;
                wall_verts.push(PointGpuVertex::new([x, 0.0, z], 180, 180, 180, 255));
            }
        }
        state.point_cloud_tiles = vec![Arc::new(PointCloudTilePayload {
            tile_id: 2,
            tile_origin_m: [0.0, 3.0, 0.0],
            vertices: wall_verts,
        })];
        let groups_before = state.diff_session.groups().len();
        let scan_msg = state.run_scan_to_bim_extract()?;
        assert!(scan_msg.contains("Staged Scan-to-BIM"));
        assert_eq!(state.diff_session.groups().len(), groups_before + 1);
        let staged =
            state.diff_session.groups().last().ok_or_else(|| {
                AppError::InvalidInput("missing staged Scan-to-BIM group".to_owned())
            })?;
        assert!(!staged.commands.is_empty());
        Ok(())
    }

    #[test]
    fn presence_sync_event_updates_peer_presences_and_projects_cursor_pin() -> Result<(), AppError>
    {
        use crate::viewport_bridge::ViewportSnapshot;
        use aecr_sync::{PresenceFrame, SyncEvent};

        let mut state = AppState::with_demo_scene()?;
        let target = state.camera.target;
        let frame = PresenceFrame {
            actor_id: ActorId::new("maya@arch"),
            display_name: "Maya".to_owned(),
            color_rgba: [16, 185, 129, 255],
            camera_eye_mm: [0, 0, 5_000],
            cursor_world_mm: [
                (target[0] * 1000.0).round() as i64,
                (target[1] * 1000.0).round() as i64,
                (target[2] * 1000.0).round() as i64,
            ],
            selected_node_ids: vec![NodeId(14)],
            seq: 1,
        };

        state.apply_sync_event(SyncEvent::Presence(frame));
        assert_eq!(state.peer_presences.len(), 1);
        assert!(
            state
                .peer_presences
                .contains_key(&ActorId::new("maya@arch"))
        );

        let snap = ViewportSnapshot::from_state(&state);
        assert_eq!(snap.peer_cursors.len(), 1);
        let pin = &snap.peer_cursors[0];
        assert_eq!(pin.display_name, "Maya");
        assert!(pin.visible);
        assert!(pin.x_px.is_finite() && pin.y_px.is_finite());
        Ok(())
    }

    #[test]
    fn borrow_ownership_tinting_assigns_self_and_peer_overlay_states() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.select_node(None);

        // NodeId(11) is leased by sara@mep in demo worksharing -> BorrowedByPeer.
        assert_eq!(
            state.overlay_state_for(NodeId(11)),
            OverlayState::BorrowedByPeer
        );

        // Acquire NodeId(16) as active actor -> BorrowedBySelf.
        let _ = state.request_workset_borrow(NodeId(16), "Edit Level 02 Slab")?;
        assert_eq!(
            state.overlay_state_for(NodeId(16)),
            OverlayState::BorrowedBySelf
        );

        // Selection retains higher priority than BorrowedByPeer.
        state.select_node(Some(NodeId(11)));
        assert_eq!(state.overlay_state_for(NodeId(11)), OverlayState::Selected);
        Ok(())
    }

    #[test]
    fn three_way_branch_merge_detects_referential_integrity_conflict() -> Result<(), AppError> {
        let mut state = AppState::new_blank_project()?;
        let actor = state.cde.actor.clone();

        let wall_id = NodeId(500);
        let door_id = NodeId(501);
        let host_wall = PigNode {
            id: wall_id,
            guid: ElementGuid::from_seed(b"ri-test-host-wall"),
            name: "Host Wall W-101".to_owned(),
            kind: NodeKind::SolidFeature,
            inputs: Vec::new(),
            anchors: Vec::new(),
            payload: NodePayload::BoxSolid {
                origin: [0.0, 0.0, 0.0],
                size: [6.0, 0.2, 3.0],
            },
            content_hash: ContentHash::ZERO,
        };
        let hosted_door = PigNode {
            id: door_id,
            guid: ElementGuid::from_seed(b"ri-test-hosted-door"),
            name: "Door D-101".to_owned(),
            kind: NodeKind::SolidFeature,
            inputs: vec![wall_id],
            anchors: vec![DatumAnchor::CenterlineParam {
                host_id: wall_id,
                t: 0.5,
                lateral_offset_m: 0.0,
            }],
            payload: NodePayload::BoxSolid {
                origin: [2.5, 0.0, 0.0],
                size: [0.9, 0.2, 2.1],
            },
            content_hash: ContentHash::ZERO,
        };
        let ts0 = state.alloc_timestamp();
        let _ = state.bus.apply_batch(
            actor.clone(),
            ts0,
            vec![
                Command::UpsertNode { node: host_wall },
                Command::UpsertNode {
                    node: hosted_door.clone(),
                },
            ],
        )?;

        // Fork a feature branch from main.
        let _ = state.create_named_branch("arch-revision")?;

        // On main, delete the host wall.
        let ts1 = state.alloc_timestamp();
        let _ = state
            .bus
            .apply(actor.clone(), ts1, Command::RemoveNode { id: wall_id })?;

        // On arch-revision, modify the hosted door.
        let _ = state.switch_branch("arch-revision")?;
        let mut moved_door = hosted_door;
        moved_door.payload = NodePayload::BoxSolid {
            origin: [3.0, 0.0, 0.0],
            size: [1.0, 0.2, 2.1],
        };
        let ts2 = state.alloc_timestamp();
        let _ = state
            .bus
            .apply(actor, ts2, Command::UpsertNode { node: moved_door })?;

        // Switch back to main and 3-way merge arch-revision -> ReferentialIntegrity conflict.
        let _ = state.switch_branch("main")?;
        let msg = state.merge_branch_three_way("arch-revision")?;
        assert!(msg.contains("RI"));
        assert!(state.merge_conflicts.iter().any(|c| {
            c.entry.node_id == door_id
                && matches!(
                    c.entry.kind,
                    ConflictKind::ReferentialIntegrity {
                        referenced_id: Some(id),
                        ..
                    } if id == wall_id
                )
        }));
        Ok(())
    }

    #[test]
    fn deny_borrow_request_removes_pending_request_cleanly() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert_eq!(state.workset_registry.pending_requests().len(), 1);
        let req_id = format!("{}:14", state.cde.actor.as_str());

        let msg = state.deny_borrow_request(&req_id)?;
        assert!(msg.contains("Denied borrow request on #14"));
        assert!(state.workset_registry.pending_requests().is_empty());
        assert_eq!(
            state
                .workset_registry
                .owner_of(NodeId(14))
                .map(ActorId::as_str),
            Some("ali@struct")
        );
        assert!(state.deny_borrow_request(&req_id).is_err());
        Ok(())
    }

    #[test]
    fn family_studio_solve_preview_place_and_export_aecrf_roundtrips() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let solve_msg = state.solve_family_sketch()?;
        assert!(solve_msg.contains("0 DOF"));
        assert_eq!(state.family_studio.dof_report.degrees_of_freedom, 0);
        assert!(!state.family_studio.dof_report.under_constrained);

        let vol = state.build_family_form_preview()?;
        assert!((vol - 1.20 * 0.80 * 1.60).abs() < 1e-4);
        assert_eq!(state.family_studio.last_volume_m3, Some(vol));

        let placed_id = state.place_custom_sketch_family([4.0, 2.0, 0.0])?;
        assert!(state.bus.graph().get(placed_id).is_some());

        let tmp_path = std::env::temp_dir().join("aec_studio_family_studio_unit_test.aecrf");
        let written_bytes = state.export_family_aecrf(&tmp_path)?;
        assert!(written_bytes > 128);
        let loaded = aecr_pig::AecrfPackage::load_aecrf(&tmp_path)?;
        assert!(loaded.sketch.is_some());
        assert!(loaded.form_op.is_some());
        let _ = std::fs::remove_file(&tmp_path);

        // Verify Tarjan SCC cycle guard catches cyclic formulas.
        state
            .family_studio
            .formula_rows
            .push(super::FormulaMatrixRow {
                name: "cycle_a".to_owned(),
                formula: Some("cycle_b + 1.0".to_owned()),
                value: 0.0,
                unit: "m".to_owned(),
            });
        state
            .family_studio
            .formula_rows
            .push(super::FormulaMatrixRow {
                name: "cycle_b".to_owned(),
                formula: Some("cycle_a + 1.0".to_owned()),
                value: 0.0,
                unit: "m".to_owned(),
            });
        assert!(state.solve_family_sketch().is_err());
        assert!(state.family_studio.formula_error.is_some());
        Ok(())
    }

    #[test]
    fn civil_grading_pad_skylight_curtain_wall_and_dxf_tin_actions_work() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;

        // 1. Balance civil grading pad against Meridian site TIN (|net| < 1 m^3).
        let pad_msg = state.balance_civil_grading_pad(16.0, 12.0)?;
        assert!(pad_msg.contains("Balanced 16.0x12.0 m pad"));
        let site = crate::civil_detail::meridian_civil_site()?;
        let pad = aecr_civil::GradingPad {
            footprint_xy: vec![[1.0, -0.1], [17.0, -0.1], [17.0, 11.9], [1.0, 11.9]],
            target_elev_m: 0.0,
            cut_slope_h_to_v: 2.0,
            fill_slope_h_to_v: 2.0,
        };
        let bal = pad.balance_cut_fill(&site.existing_tin, 0.25, 32)?;
        assert!(bal.net_volume_m3.abs() < 1.0);

        // 2. Roof skylight validation and daylight takeoff.
        let sky_msg = state.add_roof_skylight([9.0, 6.0], 2.5, 1.8)?;
        assert!(sky_msg.contains("SKY-01"));
        assert!((state.skylight_daylight_total_m2 - 4.5).abs() < 1e-6);

        // 3. Curtain wall edits: SplitVertical, MergeBays, SwapMullion, ReplaceDoor.
        let cw_split =
            state.edit_curtain_wall_demo(super::CurtainWallEditAction::SplitVertical {
                col_idx: 0,
                ratio: 0.5,
            })?;
        assert!(cw_split.contains("Split curtain wall vertical bay 0"));
        let cw_merge = state.edit_curtain_wall_demo(super::CurtainWallEditAction::MergeBays {
            col: 2,
            row: 0,
            col_span: 2,
            row_span: 1,
        })?;
        assert!(cw_merge.contains("Merged curtain wall bays"));
        let cw_mullion =
            state.edit_curtain_wall_demo(super::CurtainWallEditAction::SwapMullion {
                grid_key: "V1".to_owned(),
                width_m: 0.08,
                depth_m: 0.18,
                material: "Steel RHS".to_owned(),
            })?;
        assert!(cw_mullion.contains("Swapped curtain wall mullion 'V1'"));
        let cw_door = state.edit_curtain_wall_demo(super::CurtainWallEditAction::ReplaceDoor {
            col: 1,
            row: 0,
            width_m: 1.0,
            height_m: 1.7,
        })?;
        assert!(cw_door.contains("Replaced curtain wall panel (1,0)"));

        // 4. ASCII DXF contour TIN import.
        let sample_dxf = "\
0\nSECTION\n2\nENTITIES\n\
0\nLWPOLYLINE\n8\nCONTOUR\n38\n10.0\n10\n0.0\n20\n0.0\n10\n10.0\n20\n0.0\n\
0\nLWPOLYLINE\n8\nCONTOUR\n38\n12.5\n10\n0.0\n20\n10.0\n10\n10.0\n20\n10.0\n\
0\nENDSEC\n0\nEOF\n";
        let dxf_msg = state.import_dxf_contours_tin(sample_dxf)?;
        assert!(dxf_msg.contains("Imported DXF TIN: 2 contours"));
        assert!(state.last_dxf_tin_summary.is_some());
        Ok(())
    }

    #[test]
    fn set_sun_path_matches_solar_angles_and_sweeps_east_to_west() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert!(!state.sun_path.enabled);

        let lat = 3.139;
        let lon = 101.687;
        let day = 172;
        let std_meridian = state.sun_path.standard_meridian_deg;

        let msg_morning = state.set_sun_path(lat, lon, day, 8.0)?;
        assert!(msg_morning.contains("Sun path: day 172"));
        assert!(state.sun_path.enabled);

        let expected_hr_8 = mepr::thermal::solar::apparent_solar_hour(8.0, lon, std_meridian, day)?;
        let expected_pos_8 = mepr::thermal::solar::solar_position(lat, lon, day, expected_hr_8)?;
        assert!((state.sun_path.altitude_deg - expected_pos_8.altitude_deg).abs() < 1e-9);
        assert!((state.sun_path.azimuth_deg - expected_pos_8.azimuth_deg).abs() < 1e-9);
        let morning_dir = state.sun_path.sun_dir;
        assert!(
            morning_dir[0] > 0.0,
            "morning sun should be in the East (+X)"
        );
        assert!(
            morning_dir[2] > 0.0,
            "morning sun should be above horizon (+Z)"
        );

        let _ = state.set_sun_path(lat, lon, day, 17.0)?;
        let expected_hr_17 =
            mepr::thermal::solar::apparent_solar_hour(17.0, lon, std_meridian, day)?;
        let expected_pos_17 = mepr::thermal::solar::solar_position(lat, lon, day, expected_hr_17)?;
        assert!((state.sun_path.altitude_deg - expected_pos_17.altitude_deg).abs() < 1e-9);
        assert!((state.sun_path.azimuth_deg - expected_pos_17.azimuth_deg).abs() < 1e-9);
        let afternoon_dir = state.sun_path.sun_dir;
        assert!(
            afternoon_dir[0] < 0.0,
            "afternoon sun should sweep to the West (-X)"
        );
        assert!((morning_dir[0] - afternoon_dir[0]).abs() > 0.5);

        let snap = crate::viewport_bridge::ViewportSnapshot::from_state(&state);
        assert_eq!(snap.sun_dir_override, Some(afternoon_dir));
        Ok(())
    }

    #[test]
    fn set_node_pbr_material_preserves_undo_redo_hash_and_distinct_overrides()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let solid_ids: Vec<NodeId> = state
            .bus
            .graph()
            .nodes()
            .values()
            .filter(|n| n.kind == NodeKind::SolidFeature)
            .map(|n| n.id)
            .take(2)
            .collect();
        assert!(solid_ids.len() >= 2);
        let node_a = solid_ids[0];
        let node_b = solid_ids[1];

        let baseline_hash = state.bus.graph().root_hash();
        let concrete = PbrMaterialSpec {
            base_color_rgba: [0.64, 0.63, 0.60, 1.0],
            roughness: 0.85,
            metallic: 0.0,
            normal_strength: 1.1,
            texture_atlas_tag: Some("concrete".to_owned()),
        };
        let steel = PbrMaterialSpec {
            base_color_rgba: [0.56, 0.59, 0.63, 1.0],
            roughness: 0.25,
            metallic: 0.92,
            normal_strength: 0.8,
            texture_atlas_tag: Some("steel".to_owned()),
        };

        let msg_a = state.set_node_pbr_material(node_a, Some(concrete.clone()))?;
        assert!(msg_a.contains("roughness=0.85"));
        let hash_after_a = state.bus.graph().root_hash();
        assert_ne!(hash_after_a, baseline_hash);

        let msg_b = state.set_node_pbr_material(node_b, Some(steel.clone()))?;
        assert!(msg_b.contains("metallic=0.92"));
        let hash_after_b = state.bus.graph().root_hash();
        assert_ne!(hash_after_b, hash_after_a);

        let overrides = &state.bus.graph().bim_context().material_overrides;
        assert_eq!(overrides.get(&node_a), Some(&concrete));
        assert_eq!(overrides.get(&node_b), Some(&steel));

        let snap = crate::viewport_bridge::ViewportSnapshot::from_state(&state);
        let unified = crate::viewport_bridge::build_unified_gpu_mesh(&snap).ok_or_else(|| {
            AppError::InvalidInput("build_unified_gpu_mesh returned None".to_owned())
        })?;
        assert_eq!(unified.instance_pbr.len(), unified.instance_nodes.len());
        let pbr_a = unified
            .instance_nodes
            .iter()
            .position(|&id| id == node_a)
            .and_then(|idx| unified.instance_pbr.get(idx).copied());
        let pbr_b = unified
            .instance_nodes
            .iter()
            .position(|&id| id == node_b)
            .and_then(|idx| unified.instance_pbr.get(idx).copied());
        assert_eq!(pbr_a, Some([0.85, 0.0, 1.1, 1.0]));
        assert_eq!(pbr_b, Some([0.25, 0.92, 0.8, 1.0]));

        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), hash_after_a);
        assert!(
            !state
                .bus
                .graph()
                .bim_context()
                .material_overrides
                .contains_key(&node_b)
        );

        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), baseline_hash);
        assert!(
            state
                .bus
                .graph()
                .bim_context()
                .material_overrides
                .is_empty()
        );

        state.redo()?;
        assert_eq!(state.bus.graph().root_hash(), hash_after_a);
        state.redo()?;
        assert_eq!(state.bus.graph().root_hash(), hash_after_b);
        Ok(())
    }
}
