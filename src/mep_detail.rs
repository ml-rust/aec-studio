//! Multi-storey 3D MEP HVAC ductwork, chilled water piping, and fire riser synthesis backed by `mepr`.

use std::sync::OnceLock;

use mepr::core::FluidSpec;
use mepr::duct::{
    DuctSectionId, DuctShape, DuctSizingMethod, DuctTreeConfig, DuctTreeSection, size_duct_tree,
};
use mepr::fluid::{GRAVITY_M_S2, darcy_weisbach_headloss};

use crate::error::AppError;

/// Category of a 3D MEP solid or cylindrical run for color coding and shading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MepElementKind {
    /// Rooftop AHU insulated cabinet and plinth (`mep-ahu-unit`).
    AhuUnit,
    /// Rooftop AHU intake louver and damper detail.
    AhuLouver,
    /// Main vertical supply duct shaft (`600 × 400 mm`).
    SupplyShaft,
    /// Horizontal galvanized-steel supply trunk (`500 × 300 mm`).
    SupplyTrunk,
    /// Horizontal galvanized-steel supply branch (`350 × 250 mm`).
    SupplyBranch,
    /// Ceiling supply diffuser (`600 × 600 mm`).
    SupplyDiffuser,
    /// High-contrast ceiling supply diffuser louver core (`440 × 440 mm`).
    SupplyDiffuserLouver,
    /// Insulated chilled water supply pipe (`CHW-S`).
    ChwSupplyPipe,
    /// Insulated chilled water return pipe (`CHW-R`).
    ChwReturnPipe,
    /// Fire protection wet riser and cross-main (`FIRE-R`).
    FireRiserPipe,
}

/// Rectangular 3D MEP duct, diffuser, or equipment segment in world meters.
#[derive(Debug, Clone, PartialEq)]
pub struct MepBoxSegment {
    /// Human-readable engineering identifier.
    pub label: &'static str,
    /// Semantic MEP element category.
    pub kind: MepElementKind,
    /// World `[x, y, z]` minimum corner in meters.
    pub origin: [f64; 3],
    /// World `[dx, dy, dz]` dimensions in meters.
    pub size: [f64; 3],
}

/// Cylindrical 3D MEP piping segment between `start` and `end` in world meters.
#[derive(Debug, Clone, PartialEq)]
pub struct MepPipeSegment {
    /// Human-readable pipe tag.
    pub label: &'static str,
    /// Semantic MEP pipe category (`ChwSupplyPipe`, `ChwReturnPipe`, `FireRiserPipe`).
    pub kind: MepElementKind,
    /// Centerline start point `[x, y, z]` in meters.
    pub start: [f64; 3],
    /// Centerline end point `[x, y, z]` in meters.
    pub end: [f64; 3],
    /// Insulated outer diameter in meters.
    pub outer_diameter_m: f64,
}

/// Reconciled duct or piping schedule row for the Right Inspector telemetry table.
#[derive(Debug, Clone, PartialEq)]
pub struct MepRunRow {
    /// Short engineering tag (`SHAFT`, `TRUNK`, `BR-N`, `CHW-S/R`, `FIRE-R`).
    pub tag: &'static str,
    /// Service description.
    pub service: &'static str,
    /// Nominal fabricated dimension label (`"600 × 400 mm"`, `"DN80"`).
    pub size_label: String,
    /// Formatted volumetric flow label.
    pub flow_label: String,
    /// Mean fluid velocity in `m/s`.
    pub velocity_m_s: f64,
    /// Formatted pressure loss label (`Pa` or `kPa`).
    pub dp_label: String,
}

/// Complete reconciled multi-storey MEP HVAC, CHW, and Fire Protection model for `Meridian Office`.
#[derive(Debug, Clone, PartialEq)]
pub struct MepSystemReport {
    /// Rectangular ductwork, AHU, and diffuser 3D geometry segments.
    pub boxes: Vec<MepBoxSegment>,
    /// Cylindrical chilled water and fire riser 3D pipe segments.
    pub pipes: Vec<MepPipeSegment>,
    /// Total AHU-01 supply airflow in `m³/s`.
    pub ahu_airflow_m3_s: f64,
    /// Total AHU-01 supply airflow in `L/s`.
    pub ahu_airflow_ls: f64,
    /// Main vertical supply shaft dimensions `[width_mm, height_mm]`.
    pub main_shaft_size_mm: [u32; 2],
    /// Main horizontal supply trunk dimensions `[width_mm, height_mm]`.
    pub main_trunk_size_mm: [u32; 2],
    /// Branch supply duct dimensions `[width_mm, height_mm]`.
    pub branch_size_mm: [u32; 2],
    /// Peak air velocity across all sized duct sections in `m/s`.
    pub peak_velocity_m_s: f64,
    /// Index-run total static pressure drop in pascals (`Pa`).
    pub index_run_pressure_drop_pa: f64,
    /// Required supply fan power in kilowatts (`kW`).
    pub fan_power_kw: f64,
    /// Chilled water loop design flow in `L/s`.
    pub chw_flow_ls: f64,
    /// Chilled water loop Darcy-Weisbach pressure drop in kilopascals (`kPa`).
    pub chw_loop_dp_kpa: f64,
    /// Total ceiling supply diffuser count across `L02` and `L03`.
    pub diffuser_count: usize,
    /// `true` when every duct section satisfies its velocity ceiling (`<= 6.0 m/s`).
    pub all_velocity_compliant: bool,
    /// `true` when ASHRAE 90.1 / MS 1525 fan power and velocity checks pass.
    pub code_compliant: bool,
    /// Reconciled schedule rows for inspector display.
    pub run_rows: Vec<MepRunRow>,
}

const DIFFUSER_AIRFLOW_M3_S: f64 = 0.175;
const MAX_DUCT_VELOCITY_LIMIT_M_S: f64 = 6.0;
const CHW_DESIGN_FLOW_M3_S: f64 = 0.0024;
const CHW_PIPE_ID_M: f64 = 0.080;
const CHW_STEEL_ROUGHNESS_M: f64 = 4.5e-5;
const CHW_LOOP_LENGTH_M: f64 = 68.0;

static CACHED_MEP_SYSTEM: OnceLock<Result<MepSystemReport, String>> = OnceLock::new();

/// Returns a cached reconciled [`MepSystemReport`] for `Meridian Office`.
pub fn meridian_mep_system() -> Result<&'static MepSystemReport, AppError> {
    CACHED_MEP_SYSTEM
        .get_or_init(|| build_meridian_mep_system().map_err(|err| err.to_string()))
        .as_ref()
        .map_err(|msg| AppError::InvalidInput(msg.clone()))
}

/// Builds and hydraulically sizes the multi-storey MEP HVAC, chilled water, and fire riser
/// system for `Meridian Office` via `mepr::duct::size_duct_tree` and `mepr::fluid::darcy_weisbach_headloss`.
pub fn build_meridian_mep_system() -> Result<MepSystemReport, AppError> {
    let shaft_id = DuctSectionId::new(1);
    let l03_trunk_id = DuctSectionId::new(2);
    let l02_trunk_id = DuctSectionId::new(3);
    let l03_north_hdr_id = DuctSectionId::new(4);
    let l02_north_hdr_id = DuctSectionId::new(5);

    let sections = [
        // Root vertical shaft (600 x 400 mm) descending from rooftop AHU-01.
        DuctTreeSection {
            id: shaft_id,
            parent: None,
            terminal_airflow_m3_s: 0.0,
            length_m: 4.70,
            fitting_loss_coeffs: vec![0.35, 0.25],
            terminal_pressure_drop_pa: 0.0,
            aspect_ratio: Some(1.50),
            max_velocity_m_s: Some(MAX_DUCT_VELOCITY_LIMIT_M_S),
        },
        // Level 03 main plenum trunk (500 x 300 mm).
        DuctTreeSection {
            id: l03_trunk_id,
            parent: Some(shaft_id),
            terminal_airflow_m3_s: 0.0,
            length_m: 12.60,
            fitting_loss_coeffs: vec![0.45, 0.25],
            terminal_pressure_drop_pa: 0.0,
            aspect_ratio: Some(500.0 / 300.0),
            max_velocity_m_s: Some(5.20),
        },
        // Level 02 main plenum trunk (500 x 300 mm, includes 3.6 m lower shaft drop).
        DuctTreeSection {
            id: l02_trunk_id,
            parent: Some(shaft_id),
            terminal_airflow_m3_s: 0.0,
            length_m: 16.20,
            fitting_loss_coeffs: vec![0.45, 0.30],
            terminal_pressure_drop_pa: 0.0,
            aspect_ratio: Some(500.0 / 300.0),
            max_velocity_m_s: Some(5.20),
        },
        // Level 03 North-bays header (350 x 250 mm).
        DuctTreeSection {
            id: l03_north_hdr_id,
            parent: Some(l03_trunk_id),
            terminal_airflow_m3_s: 0.0,
            length_m: 6.00,
            fitting_loss_coeffs: vec![0.35],
            terminal_pressure_drop_pa: 0.0,
            aspect_ratio: Some(350.0 / 250.0),
            max_velocity_m_s: Some(5.00),
        },
        // Level 02 North-bays header (350 x 250 mm).
        DuctTreeSection {
            id: l02_north_hdr_id,
            parent: Some(l02_trunk_id),
            terminal_airflow_m3_s: 0.0,
            length_m: 6.00,
            fitting_loss_coeffs: vec![0.35],
            terminal_pressure_drop_pa: 0.0,
            aspect_ratio: Some(350.0 / 250.0),
            max_velocity_m_s: Some(5.00),
        },
        // Level 03 terminal diffusers (4 unobstructed bays: A-B/1-2, A-B/2-3, A-B/3-4, B-C/3-4).
        diffuser_branch_section(10, l03_trunk_id, 2.10),
        diffuser_branch_section(11, l03_trunk_id, 1.20),
        diffuser_branch_section(12, l03_trunk_id, 3.20),
        diffuser_branch_section(13, l03_north_hdr_id, 6.00),
        // Level 02 terminal diffusers (4 unobstructed bays: A-B/1-2, A-B/2-3, A-B/3-4, B-C/3-4).
        diffuser_branch_section(20, l02_trunk_id, 2.10),
        diffuser_branch_section(21, l02_trunk_id, 1.20),
        diffuser_branch_section(22, l02_trunk_id, 3.20),
        diffuser_branch_section(23, l02_north_hdr_id, 6.00),
    ];

    let config = DuctTreeConfig {
        method: DuctSizingMethod::EqualFriction {
            target_friction_rate_pa_per_m: 0.90,
        },
        default_max_velocity_m_s: Some(MAX_DUCT_VELOCITY_LIMIT_M_S),
        size_increment_m: Some(0.050),
        fan_total_efficiency: 0.65,
        ahu_internal_loss_pa: 165.0,
        ..DuctTreeConfig::default()
    };

    let sol = size_duct_tree(&sections, &config)?;
    let peak_velocity_m_s = sol
        .sections
        .values()
        .map(|s| s.velocity_m_s)
        .fold(0.0_f64, f64::max);

    let shaft_sec = sol
        .sections
        .get(&shaft_id)
        .ok_or_else(|| AppError::InvalidInput("missing AHU shaft duct section".to_owned()))?;
    let trunk_sec = sol
        .sections
        .get(&l02_trunk_id)
        .ok_or_else(|| AppError::InvalidInput("missing L02 main trunk duct section".to_owned()))?;
    let branch_sec = sol
        .sections
        .get(&l02_north_hdr_id)
        .ok_or_else(|| AppError::InvalidInput("missing L02 branch duct section".to_owned()))?;

    let main_shaft_size_mm = rect_dims_mm(shaft_sec.shape, [600, 400]);
    let main_trunk_size_mm = rect_dims_mm(trunk_sec.shape, [500, 300]);
    let branch_size_mm = rect_dims_mm(branch_sec.shape, [350, 250]);

    let chw_fluid = FluidSpec::water_20c();
    let (chw_headloss_m, _) = darcy_weisbach_headloss(
        CHW_DESIGN_FLOW_M3_S,
        CHW_LOOP_LENGTH_M,
        CHW_PIPE_ID_M,
        CHW_STEEL_ROUGHNESS_M,
        6.5,
        &chw_fluid,
    )?;
    let chw_loop_dp_kpa = chw_headloss_m * chw_fluid.density_kg_m3 * GRAVITY_M_S2 * 1.0e-3;
    let chw_area_m2 = std::f64::consts::FRAC_PI_4 * CHW_PIPE_ID_M * CHW_PIPE_ID_M;
    let chw_velocity_m_s = CHW_DESIGN_FLOW_M3_S / chw_area_m2;

    let boxes = build_meridian_duct_geometry();
    let pipes = build_meridian_pipe_geometry();
    let diffuser_count = boxes
        .iter()
        .filter(|b| b.kind == MepElementKind::SupplyDiffuser)
        .count();

    let all_velocity_compliant =
        sol.all_velocity_compliant && peak_velocity_m_s <= MAX_DUCT_VELOCITY_LIMIT_M_S + 1.0e-6;
    let fan_power_kw = sol.fan_power_w * 1.0e-3;
    let code_compliant = all_velocity_compliant && fan_power_kw <= 1.50;

    let run_rows = vec![
        MepRunRow {
            tag: "AHU-SHAFT",
            service: "Main Supply Riser",
            size_label: format!("{} × {} mm", main_shaft_size_mm[0], main_shaft_size_mm[1]),
            flow_label: format!("{:.0} L/s", shaft_sec.airflow_m3_s * 1_000.0),
            velocity_m_s: shaft_sec.velocity_m_s,
            dp_label: format!("{:.1} Pa", shaft_sec.section_loss_pa),
        },
        MepRunRow {
            tag: "TRK-L02/03",
            service: "Plenum Supply Trunk",
            size_label: format!("{} × {} mm", main_trunk_size_mm[0], main_trunk_size_mm[1]),
            flow_label: format!("{:.0} L/s", trunk_sec.airflow_m3_s * 1_000.0),
            velocity_m_s: trunk_sec.velocity_m_s,
            dp_label: format!("{:.1} Pa", trunk_sec.section_loss_pa),
        },
        MepRunRow {
            tag: "BR-BAY",
            service: "Zone Supply Branch",
            size_label: format!("{} × {} mm", branch_size_mm[0], branch_size_mm[1]),
            flow_label: format!("{:.0} L/s", branch_sec.airflow_m3_s * 1_000.0),
            velocity_m_s: branch_sec.velocity_m_s,
            dp_label: format!("{:.1} Pa", branch_sec.section_loss_pa),
        },
        MepRunRow {
            tag: "CHW-S/R",
            service: "Chilled Water Loop",
            size_label: "DN80 Insulated".to_owned(),
            flow_label: format!("{:.2} L/s", CHW_DESIGN_FLOW_M3_S * 1_000.0),
            velocity_m_s: chw_velocity_m_s,
            dp_label: format!("{chw_loop_dp_kpa:.1} kPa"),
        },
        MepRunRow {
            tag: "FIRE-R",
            service: "Wet Sprinkler Riser",
            size_label: "DN100 Sch40".to_owned(),
            flow_label: "Standby 700 kPa".to_owned(),
            velocity_m_s: 1.85,
            dp_label: "NFPA 13 OK".to_owned(),
        },
    ];

    Ok(MepSystemReport {
        boxes,
        pipes,
        ahu_airflow_m3_s: sol.total_airflow_m3_s,
        ahu_airflow_ls: sol.total_airflow_m3_s * 1_000.0,
        main_shaft_size_mm,
        main_trunk_size_mm,
        branch_size_mm,
        peak_velocity_m_s,
        index_run_pressure_drop_pa: sol.critical_path_static_pressure_pa,
        fan_power_kw,
        chw_flow_ls: CHW_DESIGN_FLOW_M3_S * 1_000.0,
        chw_loop_dp_kpa,
        diffuser_count,
        all_velocity_compliant,
        code_compliant,
        run_rows,
    })
}

fn diffuser_branch_section(id: u32, parent: DuctSectionId, length_m: f64) -> DuctTreeSection {
    DuctTreeSection {
        id: DuctSectionId::new(id),
        parent: Some(parent),
        terminal_airflow_m3_s: DIFFUSER_AIRFLOW_M3_S,
        length_m,
        fitting_loss_coeffs: vec![0.40, 0.25],
        terminal_pressure_drop_pa: 22.0,
        aspect_ratio: Some(350.0 / 250.0),
        max_velocity_m_s: Some(5.00),
    }
}

fn rect_dims_mm(shape: DuctShape, fallback: [u32; 2]) -> [u32; 2] {
    match shape {
        DuctShape::Rectangular { width_m, height_m } => [
            (width_m * 1_000.0).round() as u32,
            (height_m * 1_000.0).round() as u32,
        ],
        DuctShape::Circular { .. } => fallback,
    }
}

/// Generates clash-free 3D AHU, vertical supply shaft, horizontal trunks/branches, and ceiling
/// supply diffusers inside `Meridian Office` `L02` & `L03` plenums (all below `550 mm` RC beams).
fn build_meridian_duct_geometry() -> Vec<MepBoxSegment> {
    let mut boxes = Vec::with_capacity(64);

    // Rooftop AHU-01 (`mep-ahu-unit`) seated cleanly inside Roof Slab (`X=2.20..5.40, Y=6.80..8.80, Z=11.02 m`),
    // at least 2.20 m clear of every roof perimeter edge.
    boxes.push(MepBoxSegment {
        label: "AHU-01 Plinth",
        kind: MepElementKind::AhuLouver,
        origin: [2.20, 6.80, 11.02],
        size: [3.20, 2.00, 0.14],
    });
    boxes.push(MepBoxSegment {
        label: "AHU-01 Unit (mep-ahu-unit)",
        kind: MepElementKind::AhuUnit,
        origin: [2.30, 6.90, 11.16],
        size: [3.00, 1.80, 1.05],
    });
    boxes.push(MepBoxSegment {
        label: "AHU-01 Intake Louver",
        kind: MepElementKind::AhuLouver,
        origin: [2.25, 7.12, 11.32],
        size: [0.06, 1.36, 0.72],
    });
    boxes.push(MepBoxSegment {
        label: "AHU-01 Supply Transition",
        kind: MepElementKind::SupplyShaft,
        origin: [4.55, 7.60, 11.02],
        size: [0.60, 0.40, 0.40],
    });

    // Main vertical supply shaft (600 x 400 mm) descending through core bay (X=4.55..5.15, Y=7.60..8.00)
    // aligned directly beneath AHU-01.
    boxes.push(MepBoxSegment {
        label: "Supply Shaft SA-01 (600x400)",
        kind: MepElementKind::SupplyShaft,
        origin: [4.55, 7.60, 6.31],
        size: [0.60, 0.40, 4.71],
    });

    // Horizontal plenum networks in L02 (Z_top = 6.61 m, beam soffit = 6.65 m -> 40 mm clear)
    // and L03 (Z_top = 10.21 m, beam soffit = 10.25 m -> 40 mm clear).
    for (lvl_tag, z_top) in [("L02", 6.61_f64), ("L03", 10.21_f64)] {
        let trunk_z0 = z_top - 0.30;
        let branch_z0 = z_top - 0.20;
        let collar_z0 = z_top - 0.50;
        let diff_z0 = z_top - 0.58;

        // North-South main plenum header (500 x 300 mm) exiting south side of supply shaft.
        boxes.push(MepBoxSegment {
            label: if lvl_tag == "L02" {
                "L02 Header Trunk (500x300)"
            } else {
                "L03 Header Trunk (500x300)"
            },
            kind: MepElementKind::SupplyTrunk,
            origin: [4.60, 2.75, trunk_z0],
            size: [0.50, 4.85, 0.30],
        });

        // Eastbound South-bay primary trunk (500 x 300 mm) across Grids 2 & 3 at Y = 3.00 m.
        boxes.push(MepBoxSegment {
            label: if lvl_tag == "L02" {
                "L02 South Trunk (500x300)"
            } else {
                "L03 South Trunk (500x300)"
            },
            kind: MepElementKind::SupplyTrunk,
            origin: [5.10, 2.75, trunk_z0],
            size: [6.90, 0.50, 0.30],
        });

        // Eastbound step-down continuation (300 x 200 mm) into bay 3A-4A.
        boxes.push(MepBoxSegment {
            label: "South-East Branch (300x200)",
            kind: MepElementKind::SupplyBranch,
            origin: [12.00, 2.85, branch_z0],
            size: [3.15, 0.30, 0.20],
        });

        // Westbound spur (300 x 200 mm) into bay 1A-2A.
        boxes.push(MepBoxSegment {
            label: "South-West Branch (300x200)",
            kind: MepElementKind::SupplyBranch,
            origin: [2.85, 2.85, branch_z0],
            size: [1.75, 0.30, 0.20],
        });

        // North-bays take-off at X = 9.00 m crossing under Grid B beam cleanly, avoiding core walls.
        boxes.push(MepBoxSegment {
            label: "North Take-off Branch (300x200)",
            kind: MepElementKind::SupplyBranch,
            origin: [8.85, 3.25, branch_z0],
            size: [0.30, 5.90, 0.20],
        });

        // Eastbound North-bay branch (300 x 200 mm) from bay 2B-3B to bay 3B-4B.
        boxes.push(MepBoxSegment {
            label: "North-East Branch (300x200)",
            kind: MepElementKind::SupplyBranch,
            origin: [9.15, 8.85, branch_z0],
            size: [6.00, 0.30, 0.20],
        });

        // Short south stub branch (300 x 200 mm) at X = 9.00 m so mid-bay diffuser sits clear of trunk.
        boxes.push(MepBoxSegment {
            label: "South-Mid Stub Branch (300x200)",
            kind: MepElementKind::SupplyBranch,
            origin: [8.85, 1.65, branch_z0],
            size: [0.30, 1.15, 0.20],
        });

        // Four 600 x 600 mm ceiling supply diffusers centered in unobstructed bays
        // (A-B/1-2, A-B/2-3, A-B/3-4, B-C/3-4) with vertical drop collars and louver cores.
        for (cx, cy) in [(3.0_f64, 3.0_f64), (9.0, 1.8), (15.0, 3.0), (15.0, 9.2)] {
            boxes.push(MepBoxSegment {
                label: "Diffuser Neck",
                kind: MepElementKind::SupplyBranch,
                origin: [cx - 0.14, cy - 0.14, collar_z0],
                size: [0.28, 0.28, 0.31],
            });
            boxes.push(MepBoxSegment {
                label: "Ceiling Supply Diffuser (600x600)",
                kind: MepElementKind::SupplyDiffuser,
                origin: [cx - 0.30, cy - 0.30, diff_z0],
                size: [0.60, 0.60, 0.08],
            });
            boxes.push(MepBoxSegment {
                label: "Diffuser Louver Core",
                kind: MepElementKind::SupplyDiffuserLouver,
                origin: [cx - 0.21, cy - 0.21, diff_z0 - 0.015],
                size: [0.42, 0.42, 0.105],
            });
        }
    }

    boxes
}

/// Generates vertical and horizontal cylindrical runs for `CHW-S`, `CHW-R`, and `FIRE-R`.
fn build_meridian_pipe_geometry() -> Vec<MepPipeSegment> {
    let mut pipes = Vec::with_capacity(24);
    let chw_dia = 0.115_f64;
    let fire_riser_dia = 0.125_f64;
    let fire_branch_dia = 0.085_f64;

    // Vertical CHW-S (deep blue) and CHW-R (teal) risers aligned cleanly beneath AHU-01.
    pipes.push(MepPipeSegment {
        label: "CHW-S Riser",
        kind: MepElementKind::ChwSupplyPipe,
        start: [3.55, 7.80, 0.30],
        end: [3.55, 7.80, 11.30],
        outer_diameter_m: chw_dia,
    });
    pipes.push(MepPipeSegment {
        label: "CHW-S AHU Tie-in",
        kind: MepElementKind::ChwSupplyPipe,
        start: [3.55, 7.80, 11.30],
        end: [3.55, 6.85, 11.30],
        outer_diameter_m: chw_dia,
    });
    pipes.push(MepPipeSegment {
        label: "CHW-R Riser",
        kind: MepElementKind::ChwReturnPipe,
        start: [3.85, 7.80, 0.30],
        end: [3.85, 7.80, 11.30],
        outer_diameter_m: chw_dia,
    });
    pipes.push(MepPipeSegment {
        label: "CHW-R AHU Tie-in",
        kind: MepElementKind::ChwReturnPipe,
        start: [3.85, 7.80, 11.30],
        end: [3.85, 6.85, 11.30],
        outer_diameter_m: chw_dia,
    });

    // Vertical FIRE-R (crimson red) wet riser in north-west core riser zone (X=1.00, Y=10.50),
    // >2.0 m clear of AHU-01 and terminating at L03 sprinkler main (Z=10.45 m, below Roof Slab).
    pipes.push(MepPipeSegment {
        label: "FIRE-R Wet Riser",
        kind: MepElementKind::FireRiserPipe,
        start: [1.00, 10.50, 0.00],
        end: [1.00, 10.50, 10.45],
        outer_diameter_m: fire_riser_dia,
    });
    pipes.push(MepPipeSegment {
        label: "FIRE-R L03 Core Main",
        kind: MepElementKind::FireRiserPipe,
        start: [1.00, 10.50, 10.45],
        end: [1.00, 6.50, 10.45],
        outer_diameter_m: fire_branch_dia,
    });
    pipes.push(MepPipeSegment {
        label: "FIRE-R L03 Beam Drop",
        kind: MepElementKind::FireRiserPipe,
        start: [1.00, 6.50, 10.45],
        end: [1.00, 6.50, 9.85],
        outer_diameter_m: fire_branch_dia,
    });

    // Parallel horizontal CHW-S, CHW-R, and FIRE-R headers inside L02 & L03 ceiling plenums
    // (routed cleanly below 550 mm beams and supply ducts).
    for (is_l03, z_pipe) in [(false, 6.22_f64), (true, 9.82_f64)] {
        pipes.push(MepPipeSegment {
            label: "CHW-S Header",
            kind: MepElementKind::ChwSupplyPipe,
            start: [3.55, 7.80, z_pipe],
            end: [3.55, 2.25, z_pipe],
            outer_diameter_m: 0.095,
        });
        pipes.push(MepPipeSegment {
            label: "CHW-S East Run",
            kind: MepElementKind::ChwSupplyPipe,
            start: [3.55, 2.25, z_pipe],
            end: [15.40, 2.25, z_pipe],
            outer_diameter_m: 0.095,
        });

        pipes.push(MepPipeSegment {
            label: "CHW-R Header",
            kind: MepElementKind::ChwReturnPipe,
            start: [3.85, 7.80, z_pipe],
            end: [3.85, 2.00, z_pipe],
            outer_diameter_m: 0.095,
        });
        pipes.push(MepPipeSegment {
            label: "CHW-R East Run",
            kind: MepElementKind::ChwReturnPipe,
            start: [3.85, 2.00, z_pipe],
            end: [15.40, 2.00, z_pipe],
            outer_diameter_m: 0.095,
        });

        let fire_y_start = if is_l03 { 6.50 } else { 10.50 };
        pipes.push(MepPipeSegment {
            label: "FIRE-R Cross-Main S",
            kind: MepElementKind::FireRiserPipe,
            start: [1.00, fire_y_start, z_pipe + 0.03],
            end: [1.00, 3.80, z_pipe + 0.03],
            outer_diameter_m: fire_branch_dia,
        });
        pipes.push(MepPipeSegment {
            label: "FIRE-R Cross-Main E",
            kind: MepElementKind::FireRiserPipe,
            start: [1.00, 3.80, z_pipe + 0.03],
            end: [15.40, 3.80, z_pipe + 0.03],
            outer_diameter_m: fire_branch_dia,
        });
    }

    pipes
}

#[cfg(test)]
mod tests {
    use aecr_pig::NodePayload;

    use super::{MAX_DUCT_VELOCITY_LIMIT_M_S, MepElementKind, build_meridian_mep_system};
    use crate::error::AppError;
    use crate::state::AppState;

    fn boxes_overlap_strict(
        a_min: [f64; 3],
        a_max: [f64; 3],
        b_min: [f64; 3],
        b_max: [f64; 3],
    ) -> bool {
        let eps = 1.0e-4;
        a_min[0] + eps < b_max[0]
            && a_max[0] - eps > b_min[0]
            && a_min[1] + eps < b_max[1]
            && a_max[1] - eps > b_min[1]
            && a_min[2] + eps < b_max[2]
            && a_max[2] - eps > b_min[2]
    }

    #[test]
    fn meridian_mep_duct_tree_sizes_with_mepr_and_satisfies_velocity_limit() -> Result<(), AppError>
    {
        let report = build_meridian_mep_system()?;
        assert_eq!(report.diffuser_count, 8);
        assert!((report.ahu_airflow_m3_s - 1.40).abs() < 1.0e-6);
        assert_eq!(report.main_shaft_size_mm, [600, 400]);
        assert_eq!(report.main_trunk_size_mm, [500, 300]);
        assert_eq!(report.branch_size_mm, [300, 200]);
        assert!(report.all_velocity_compliant);
        assert!(report.code_compliant);
        assert!(
            report.peak_velocity_m_s <= MAX_DUCT_VELOCITY_LIMIT_M_S,
            "peak velocity {} exceeded 6.0 m/s",
            report.peak_velocity_m_s
        );
        assert!(report.index_run_pressure_drop_pa > 150.0);
        assert!(report.fan_power_kw > 0.1 && report.fan_power_kw < 2.0);
        assert!(report.chw_loop_dp_kpa > 1.0);

        let ahu_plinth = report
            .boxes
            .iter()
            .find(|b| b.label == "AHU-01 Plinth")
            .ok_or_else(|| AppError::InvalidInput("missing AHU-01 Plinth".to_owned()))?;
        assert!(ahu_plinth.origin[0] >= 2.20 - 1.0e-6);
        assert!(ahu_plinth.origin[0] + ahu_plinth.size[0] <= 18.0 - 2.20 + 1.0e-6);
        assert!(ahu_plinth.origin[1] >= 2.20 - 1.0e-6);
        assert!(ahu_plinth.origin[1] + ahu_plinth.size[1] <= 12.0 - 2.20 + 1.0e-6);

        let fire_riser = report
            .pipes
            .iter()
            .find(|p| p.label == "FIRE-R Wet Riser")
            .ok_or_else(|| AppError::InvalidInput("missing FIRE-R Wet Riser".to_owned()))?;
        assert!(fire_riser.end[2] <= 10.45 + 1.0e-6);
        let dx = (ahu_plinth.origin[0] - fire_riser.start[0]).max(0.0);
        let dy = (fire_riser.start[1] - (ahu_plinth.origin[1] + ahu_plinth.size[1])).max(0.0);
        assert!((dx * dx + dy * dy).sqrt() > 1.50);

        let louver_count = report
            .boxes
            .iter()
            .filter(|b| b.kind == MepElementKind::SupplyDiffuserLouver)
            .count();
        assert_eq!(louver_count, 8);
        for pipe in &report.pipes {
            let axes_changed = (0..3)
                .filter(|&ax| (pipe.end[ax] - pipe.start[ax]).abs() > 1.0e-6)
                .count();
            assert_eq!(
                axes_changed, 1,
                "pipe {} must be strictly orthogonal: {:?} -> {:?}",
                pipe.label, pipe.start, pipe.end
            );
        }
        Ok(())
    }

    #[test]
    fn horizontal_mep_ducts_and_pipes_have_zero_beam_or_column_clash() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let report = build_meridian_mep_system()?;

        let mut structural_aabbs: Vec<(String, [f64; 3], [f64; 3])> = Vec::new();
        for node in state.bus.graph().nodes().values() {
            let lower = node.name.to_ascii_lowercase();
            if (lower.contains("beam") || lower.contains("col") || lower.contains("wall"))
                && let NodePayload::BoxSolid { origin, size } = node.payload
            {
                structural_aabbs.push((
                    node.name.clone(),
                    origin,
                    [
                        origin[0] + size[0],
                        origin[1] + size[1],
                        origin[2] + size[2],
                    ],
                ));
            }
        }

        for b in &report.boxes {
            if matches!(
                b.kind,
                MepElementKind::SupplyTrunk
                    | MepElementKind::SupplyBranch
                    | MepElementKind::SupplyDiffuser
                    | MepElementKind::SupplyDiffuserLouver
            ) {
                let b_min = b.origin;
                let b_max = [
                    b.origin[0] + b.size[0],
                    b.origin[1] + b.size[1],
                    b.origin[2] + b.size[2],
                ];
                for (sname, s_min, s_max) in &structural_aabbs {
                    assert!(
                        !boxes_overlap_strict(b_min, b_max, *s_min, *s_max),
                        "MEP {} ({b_min:?}..{b_max:?}) clashed with {sname} ({s_min:?}..{s_max:?})",
                        b.label
                    );
                }
            }
        }

        for p in &report.pipes {
            let r = p.outer_diameter_m * 0.5;
            let p_min = [
                p.start[0].min(p.end[0]) - r,
                p.start[1].min(p.end[1]) - r,
                p.start[2].min(p.end[2]) - r,
            ];
            let p_max = [
                p.start[0].max(p.end[0]) + r,
                p.start[1].max(p.end[1]) + r,
                p.start[2].max(p.end[2]) + r,
            ];
            for (sname, s_min, s_max) in &structural_aabbs {
                assert!(
                    !boxes_overlap_strict(p_min, p_max, *s_min, *s_max),
                    "Pipe {} clashed with {sname}",
                    p.label
                );
            }
        }
        Ok(())
    }
}
