//! Civil site TIN terrain, curved road corridor, site grading, gravity pipe network,
//! earthworks, and OSD stormwater detention via `aecr-civil`.

use std::f64::consts::FRAC_PI_2;
use std::sync::OnceLock;

use aecr_civil::{
    Alignment3D, AlignmentSample, Assembly, CatchmentSpec, CorridorEngine, CorridorResult,
    CorridorSpec, EarthworkSummary, FeatureLine3D, GradingEngine, GradingPad, GradingResult,
    GradingSide, GradingSpec, GradingTarget, GravityPipe, GreenAmptSoilSpec, HorizontalElement,
    IdfCurve, Manhole, ManholeInflow, OsdEvaluationResult, OsdPondSpec, PipeCheckRule, PipeNetwork,
    PipeNetworkReport, PumpingStationReport, PumpingStationSpec, SewerDesignCode, SewerNetwork,
    SewerNetworkReport, SewerPipe, SewerPipeMaterial, Subassembly, SuperelevationSchedule,
    TinSurface, TurnSign, VerticalElement, analyze_pumping_station, compute_cut_fill_tin,
    evaluate_detention_pond,
};
use aecr_draw::{
    DrawingScale, EvaluatedSheet, PaperOrientation, PaperSize, PlanProfileInput,
    PlanProfileSheetSpec, ProfileSample, TitleBlockSpec, build_plan_profile_sheet,
};

use crate::error::AppError;

/// Building pad finished floor elevation in meters (`+0.00 m`).
pub const PAD_ELEVATION_M: f64 = 0.0;
/// Road carriageway width in meters (`6.5 m`).
pub const ROAD_WIDTH_M: f64 = 6.5;

static CACHED_CIVIL_SITE: OnceLock<Result<CivilSiteReport, String>> = OnceLock::new();

/// Returns a cached computed [`CivilSiteReport`] for `Meridian Office`.
pub fn meridian_civil_site() -> Result<&'static CivilSiteReport, AppError> {
    CACHED_CIVIL_SITE
        .get_or_init(|| build_meridian_civil_site().map_err(|err| err.to_string()))
        .as_ref()
        .map_err(|msg| AppError::InvalidInput(msg.clone()))
}

/// Builds a live ISO A3 Landscape Civil Plan-and-Profile production sheet (`C-101`)
/// directly from a solved [`CivilSiteReport`] via [`aecr_draw::build_plan_profile_sheet`].
pub fn build_plan_profile_sheet_from_report(
    report: &CivilSiteReport,
    rev: u64,
) -> Result<EvaluatedSheet, AppError> {
    let mut samples = Vec::with_capacity(report.corridor_result.sections.len());
    let mut left_corridor_edge = Vec::with_capacity(report.corridor_result.sections.len());
    let mut right_corridor_edge = Vec::with_capacity(report.corridor_result.sections.len());

    for section in &report.corridor_result.sections {
        let east_m = section.centerline[0];
        let north_m = section.centerline[1];
        let proposed_elev_m = section.centerline[2];
        let existing_elev_m = report
            .existing_tin
            .sample_elevation(east_m, north_m)
            .unwrap_or(proposed_elev_m);
        samples.push(ProfileSample {
            chainage_m: section.chainage_m,
            east_m,
            north_m,
            existing_elev_m,
            proposed_elev_m,
        });
        if let Some(first) = section.points_3d.first() {
            left_corridor_edge.push([first[0], first[1]]);
        }
        if let Some(last) = section.points_3d.last() {
            right_corridor_edge.push([last[0], last[1]]);
        }
    }

    let input = PlanProfileInput {
        alignment_name: "MERIDIAN ACCESS ROAD CL-01".to_owned(),
        samples,
        left_corridor_edge,
        right_corridor_edge,
    };
    let spec = PlanProfileSheetSpec {
        paper: PaperSize::IsoA3,
        orientation: PaperOrientation::Landscape,
        horizontal_scale: DrawingScale::scale_1_200(),
        vertical_exaggeration: 10.0,
        station_tick_interval_m: 10.0,
        elevation_grid_interval_m: 0.25,
        title_block: TitleBlockSpec {
            project_title: "MERIDIAN OFFICE".to_owned(),
            drawing_title: "ACCESS ROAD PLAN & PROFILE".to_owned(),
            drawing_no: "C-101".to_owned(),
            revision: format!("R{rev}"),
            authority: "AECR".to_owned(),
            designer_name: "AEC STUDIO".to_owned(),
            designer_reg_no: "ISO-19650".to_owned(),
            date_iso: "2026-12-07".to_owned(),
            client_name: "MERIDIAN HOLDINGS".to_owned(),
            sheet_index: "1 OF 1".to_owned(),
        },
    };
    Ok(build_plan_profile_sheet(&spec, &input)?)
}

/// Builds the live Civil Plan-and-Profile production sheet (`C-101`) from the cached
/// `Meridian Office` civil corridor and alignment data.
pub fn build_meridian_plan_profile_sheet(rev: u64) -> Result<EvaluatedSheet, AppError> {
    let report = meridian_civil_site()?;
    build_plan_profile_sheet_from_report(report, rev)
}

/// Shaded surface category for a 3D civil mesh triangle or quad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CivilSurfaceKind {
    /// Hypsometric graded TIN terrain (color determined by world Z elevation).
    Terrain,
    /// Asphalt road carriageway surface.
    RoadAsphalt,
    /// Raised concrete road curb and gutter.
    RoadCurb,
    /// Dashed yellow centerline or solid white edge road marking.
    RoadMarkingYellow,
    /// Solid white road edge lane stripe.
    RoadMarkingWhite,
    /// Concrete OSD inlet/outlet headwall apron.
    OsdHeadwall,
    /// Reflective blue stormwater detention water surface.
    OsdWater,
}

/// Single 3D triangle for civil terrain, road corridor, or OSD detention pond rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CivilTriangle {
    /// World `[x, y, z]` vertices in meters.
    pub pts: [[f32; 3]; 3],
    /// Outward surface normal.
    pub normal: [f32; 3],
    /// Semantic surface shading kind.
    pub kind: CivilSurfaceKind,
}

/// Single 3D contour or TIN polyline segment `(a, b, is_major_1m)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CivilContourSegment {
    /// Segment start `[x, y, z]` in meters.
    pub a: [f32; 3],
    /// Segment end `[x, y, z]` in meters.
    pub b: [f32; 3],
    /// `true` for 1.0 m index contours, `false` for 0.5 m intermediate contours.
    pub is_major: bool,
}

/// Total tributary Population Equivalent (PE) served by the Meridian Office sanitary sewer.
pub const MERIDIAN_SEWER_TOTAL_PE: f64 = 180.0;

/// Selectable global sanitary sewerage design code preset backed by [`SewerDesignCode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SewerCodePreset {
    /// European / UK BS EN 752 & Sewers for Adoption (`6 * DWF`).
    #[default]
    En752,
    /// North American Ten States Standards (GLUMRB, Harmon peak factor).
    TenStatesUs,
    /// Malaysian Sewerage Industry Guidelines Volume 3 (`4.7 * (PE/1000)^-0.11`).
    MsigVol3,
}

impl SewerCodePreset {
    /// All supported global sewerage code presets in canonical UI order.
    pub const ALL: [Self; 3] = [Self::En752, Self::TenStatesUs, Self::MsigVol3];

    /// Converts this preset into its live [`SewerDesignCode`] rule set.
    #[must_use]
    pub fn to_code(self) -> SewerDesignCode {
        match self {
            Self::En752 => SewerDesignCode::en_752(),
            Self::TenStatesUs => SewerDesignCode::ten_states_us(),
            Self::MsigVol3 => SewerDesignCode::msig_vol3(),
        }
    }

    /// Human-readable display label for status messages and telemetry headers.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::En752 => "EN 752",
            Self::TenStatesUs => "Ten States",
            Self::MsigVol3 => "MSIG Vol. 3",
        }
    }

    /// Compact label for the 3-segment Civil Inspector code switcher.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::En752 => "EN 752",
            Self::TenStatesUs => "Ten States",
            Self::MsigVol3 => "MSIG",
        }
    }

    /// Stable lowercase identifier for AXP parameters and CLI slugs.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::En752 => "en_752",
            Self::TenStatesUs => "ten_states_us",
            Self::MsigVol3 => "msig_vol3",
        }
    }

    /// Parses a preset slug (`"en_752"`, `"ten_states_us"`, `"msig_vol3"`).
    #[must_use]
    pub fn parse_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "en_752" | "en752" | "en-752" => Some(Self::En752),
            "ten_states_us" | "ten_states" | "ten-states" | "glumrb" => Some(Self::TenStatesUs),
            "msig_vol3" | "msig" | "msig-vol3" => Some(Self::MsigVol3),
            _ => None,
        }
    }
}

/// Live sanitary sewerage network and terminal SPS summary for `AppState` and Civil Inspector.
#[derive(Debug, Clone, PartialEq)]
pub struct CivilSewerageSummary {
    /// Active sewerage design code preset.
    pub preset: SewerCodePreset,
    /// Full standard name reported by [`SewerNetworkReport::code_name`].
    pub code_name: String,
    /// Total tributary Population Equivalent (`PE`).
    pub total_pe: f64,
    /// Outfall Peak Wet Weather Flow (`L/s`).
    pub outfall_pwwf_ls: f64,
    /// Maximum normal depth ratio `d/D` across all gravity sewer pipes.
    pub max_depth_ratio: f64,
    /// Minimum design flow velocity across all gravity sewer pipes (`m/s`).
    pub min_velocity_ms: f64,
    /// Maximum design flow velocity across all gravity sewer pipes (`m/s`).
    pub max_velocity_ms: f64,
    /// Minimum boundary tractive shear stress across all gravity sewer pipes (`Pa`).
    pub min_tractive_shear_pa: f64,
    /// Number of manholes flagged as requiring a backdrop drop structure.
    pub backdrop_count: usize,
    /// Total gravity sewer and pumping station rule violations.
    pub violation_count: usize,
    /// `true` when both the gravity sewer network and terminal SPS pass all checks.
    pub passes_all_checks: bool,
    /// Terminal sewage pumping station Total Dynamic Head (`m`).
    pub sps_tdh_m: f64,
    /// Terminal sewage pumping station active wet-well working volume (`m³`).
    pub sps_wet_well_m3: f64,
    /// Per-pump mechanical shaft / brake power (`kW`).
    pub sps_per_pump_shaft_kw: f64,
    /// Per-pump electrical wire-to-water input power (`kW`).
    pub sps_per_pump_input_kw: f64,
    /// Pressure rising main velocity (`m/s`).
    pub sps_rising_main_velocity_ms: f64,
}

/// Builds and analyzes the 4-manhole, 3-pipe sanitary sewer network and terminal SPS rising main
/// serving `Meridian Office` (`180 PE`) under the selected [`SewerCodePreset`].
pub fn analyze_meridian_sewerage(
    preset: SewerCodePreset,
) -> Result<(SewerNetworkReport, PumpingStationReport), AppError> {
    let manholes = vec![
        Manhole {
            id: "SAN-MH1".to_owned(),
            x: 0.0,
            y: 2.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -1.65,
            diameter_m: 1.20,
        },
        Manhole {
            id: "SAN-MH2".to_owned(),
            x: 10.0,
            y: 2.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -1.95,
            diameter_m: 1.20,
        },
        Manhole {
            id: "SAN-MH3".to_owned(),
            x: 20.0,
            y: 2.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -2.23,
            diameter_m: 1.20,
        },
        Manhole {
            id: "SAN-SPS".to_owned(),
            x: 28.0,
            y: -2.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -2.45,
            diameter_m: 1.50,
        },
    ];
    let pipes = vec![
        SewerPipe {
            id: "SAN-P1".to_owned(),
            from_manhole: "SAN-MH1".to_owned(),
            to_manhole: "SAN-MH2".to_owned(),
            diameter_m: 0.225,
            material: SewerPipeMaterial::Upvc,
            upstream_invert_m: -1.65,
            downstream_invert_m: -1.95,
        },
        SewerPipe {
            id: "SAN-P2".to_owned(),
            from_manhole: "SAN-MH2".to_owned(),
            to_manhole: "SAN-MH3".to_owned(),
            diameter_m: 0.225,
            material: SewerPipeMaterial::Upvc,
            upstream_invert_m: -1.95,
            downstream_invert_m: -2.23,
        },
        SewerPipe {
            id: "SAN-P3".to_owned(),
            from_manhole: "SAN-MH3".to_owned(),
            to_manhole: "SAN-SPS".to_owned(),
            diameter_m: 0.225,
            material: SewerPipeMaterial::Upvc,
            upstream_invert_m: -2.23,
            downstream_invert_m: -2.45,
        },
    ];
    let inflows = vec![
        ManholeInflow {
            manhole_id: "SAN-MH1".to_owned(),
            population_equivalent: 120.0,
            point_flow_l_s: 0.0,
        },
        ManholeInflow {
            manhole_id: "SAN-MH2".to_owned(),
            population_equivalent: 40.0,
            point_flow_l_s: 0.0,
        },
        ManholeInflow {
            manhole_id: "SAN-MH3".to_owned(),
            population_equivalent: 20.0,
            point_flow_l_s: 0.0,
        },
    ];

    let network = SewerNetwork::new(manholes, pipes, inflows)?;
    let code = preset.to_code();
    let report = network.analyze(&code, Some(-2.45))?;

    let sps_spec = PumpingStationSpec {
        pump_flow_m3s: report.outfall_pwwf_m3s.max(0.001),
        max_starts_per_hour: 6.0,
        static_lift_m: 10.5,
        rising_main_length_m: 120.0,
        rising_main_diameter_m: 0.050,
        rising_main_material: SewerPipeMaterial::Hdpe,
        minor_loss_k_total: 4.5,
        pump_efficiency: 0.65,
        motor_efficiency: 0.88,
        duty_pumps: 1,
        standby_pumps: 1,
        min_velocity_ms: 0.80,
        max_velocity_ms: 2.50,
    };
    let sps_report = analyze_pumping_station(&sps_spec)?;
    Ok((report, sps_report))
}

/// Computes the compact [`CivilSewerageSummary`] for `Meridian Office` under `preset`.
pub fn compute_meridian_sewerage_summary(
    preset: SewerCodePreset,
) -> Result<CivilSewerageSummary, AppError> {
    let (report, sps) = analyze_meridian_sewerage(preset)?;
    let mut max_depth_ratio = 0.0_f64;
    let mut min_vel = f64::INFINITY;
    let mut max_vel = 0.0_f64;
    let mut min_shear = f64::INFINITY;

    for row in &report.pipe_schedule {
        max_depth_ratio = max_depth_ratio.max(row.depth_ratio_d_over_d);
        min_vel = min_vel.min(row.velocity_ms);
        max_vel = max_vel.max(row.velocity_ms);
        min_shear = min_shear.min(row.tractive_shear_pa);
    }
    if !min_vel.is_finite() {
        min_vel = 0.0;
    }
    if !min_shear.is_finite() {
        min_shear = 0.0;
    }

    let violation_count = report.violations.len() + sps.violations.len();
    Ok(CivilSewerageSummary {
        preset,
        code_name: report.code_name,
        total_pe: report.total_pe,
        outfall_pwwf_ls: report.outfall_pwwf_m3s * 1_000.0,
        max_depth_ratio,
        min_velocity_ms: min_vel,
        max_velocity_ms: max_vel,
        min_tractive_shear_pa: min_shear,
        backdrop_count: report.backdrop_manholes.len(),
        violation_count,
        passes_all_checks: report.passes_all_checks && sps.passes_all_checks,
        sps_tdh_m: sps.total_dynamic_head_m,
        sps_wet_well_m3: sps.wet_well_working_volume_m3,
        sps_per_pump_shaft_kw: sps.per_pump_brake_power_kw,
        sps_per_pump_input_kw: sps.per_pump_input_power_kw,
        sps_rising_main_velocity_ms: sps.rising_main_velocity_ms,
    })
}

/// Compact live solver KPI summary for `AppState` and Civil View HUD/Inspector readouts.
#[derive(Debug, Clone, PartialEq)]
pub struct CivilSiteSummary {
    /// Number of swept cross-section stations along the road corridor.
    pub corridor_stations: usize,
    /// Swept road corridor length in meters.
    pub corridor_length_m: f64,
    /// Corridor excavation (cut) volume via average end-area method (`m³`).
    pub corridor_cut_m3: f64,
    /// Corridor embankment (fill) volume via average end-area method (`m³`).
    pub corridor_fill_m3: f64,
    /// Corridor structural pavement and sidewalk layer volume (`m³`).
    pub corridor_pavement_m3: f64,
    /// Building pad grading excavation (cut) volume (`m³`).
    pub grading_cut_m3: f64,
    /// Building pad grading embankment (fill) volume (`m³`).
    pub grading_fill_m3: f64,
    /// Number of 3D daylight polyline vertices generated around the graded pad.
    pub grading_daylight_vertices: usize,
    /// Number of gravity stormwater pipes evaluated by `PipeNetwork::analyze`.
    pub pipe_count: usize,
    /// Total gravity stormwater pipe network length in meters.
    pub pipe_total_length_m: f64,
    /// Maximum full-pipe Manning gravity capacity across the network (`L/s`).
    pub pipe_max_capacity_ls: f64,
    /// Minimum design flow velocity across the network (`m/s`).
    pub pipe_min_velocity_ms: f64,
    /// Maximum design flow velocity across the network (`m/s`).
    pub pipe_max_velocity_ms: f64,
    /// Minimum soil cover depth above pipe crown across the network (`m`).
    pub pipe_min_cover_m: f64,
    /// Maximum Hydraulic Grade Line (HGL) elevation across the network (`m`).
    pub pipe_max_hgl_m: f64,
    /// `true` when all pipes pass Manning capacity, velocity, slope, cover, and HGL checks.
    pub pipe_passes_all_checks: bool,
    /// Total count of hydraulic or geometric rule violations.
    pub pipe_violation_count: usize,
}

/// Complete computed Civil Site, Corridor, Grading, Pipe Network, and OSD Drainage model.
#[derive(Debug, Clone)]
pub struct CivilSiteReport {
    /// Survey existing TIN before site grading.
    pub existing_tin: TinSurface,
    /// Proposed graded TIN with level `+0.00 m` building pad and recessed OSD pond.
    pub proposed_tin: TinSurface,
    /// Continuous 3D road centerline alignment (`Alignment3D`).
    pub road_alignment: Alignment3D,
    /// Live `CorridorEngine` road assembly sweep with stations, daylighting, and volumes.
    pub corridor_result: CorridorResult,
    /// Live `GradingEngine` building pad feature-line grading to existing TIN surface.
    pub pad_grading: GradingResult,
    /// Gravity stormwater pipe network draining the pad and road frontage to the OSD basin.
    pub pipe_network: PipeNetwork,
    /// Live `PipeNetwork::analyze` Manning hydraulics, cover depth, and HGL compliance report.
    pub pipe_report: PipeNetworkReport,
    /// Exact TIN-to-TIN earthworks cut, fill, and net balance.
    pub earthworks: EarthworkSummary,
    /// Coupled `hydr` 100-year ARI OSD detention pond simulation result.
    pub osd_eval: OsdEvaluationResult,
    /// Geometric OSD basin capacity up to rim in `m³`.
    pub osd_capacity_m3: f64,
    /// Peak undetained 100-year runoff in `L/s`.
    pub q_100_peak_runoff_ls: f64,
    /// Peak attenuated outflow leaving OSD orifice in `L/s`.
    pub q_100_detained_ls: f64,
    /// Minimum site terrain elevation in meters.
    pub min_elev_m: f64,
    /// Maximum site terrain elevation in meters.
    pub max_elev_m: f64,
    /// Road centerline length in meters.
    pub road_length_m: f64,
    /// Tessellated terrain, road corridor, curbs, lane markings, and OSD water triangles.
    pub triangles: Vec<CivilTriangle>,
    /// Extracted `0.5 m` terrain contour segments.
    pub contours: Vec<CivilContourSegment>,
}

impl CivilSiteReport {
    /// Extracts the compact live KPI [`CivilSiteSummary`] from the solved `aecr-civil` results.
    #[must_use]
    pub fn summary(&self) -> CivilSiteSummary {
        let mut max_cap_m3s = 0.0_f64;
        let mut min_vel = f64::INFINITY;
        let mut max_vel = 0.0_f64;
        let mut min_cover = f64::INFINITY;
        let mut max_hgl = f64::NEG_INFINITY;

        for pipe in &self.pipe_report.pipe_results {
            max_cap_m3s = max_cap_m3s.max(pipe.full_capacity_m3s);
            min_vel = min_vel.min(pipe.velocity_ms);
            max_vel = max_vel.max(pipe.velocity_ms);
            min_cover = min_cover.min(pipe.min_cover_m);
            max_hgl = max_hgl.max(pipe.upstream_hgl_m).max(pipe.downstream_hgl_m);
        }
        if !min_vel.is_finite() {
            min_vel = 0.0;
        }
        if !min_cover.is_finite() {
            min_cover = 0.0;
        }
        if !max_hgl.is_finite() {
            max_hgl = 0.0;
        }

        CivilSiteSummary {
            corridor_stations: self.corridor_result.sections.len(),
            corridor_length_m: self.corridor_result.total_length_m,
            corridor_cut_m3: self.corridor_result.cut_volume_m3,
            corridor_fill_m3: self.corridor_result.fill_volume_m3,
            corridor_pavement_m3: self.corridor_result.pavement_volume_m3,
            grading_cut_m3: self.pad_grading.earthwork.cut_m3,
            grading_fill_m3: self.pad_grading.earthwork.fill_m3,
            grading_daylight_vertices: self.pad_grading.daylight_polyline.len(),
            pipe_count: self.pipe_report.pipe_results.len(),
            pipe_total_length_m: self.pipe_report.total_length_m,
            pipe_max_capacity_ls: max_cap_m3s * 1_000.0,
            pipe_min_velocity_ms: min_vel,
            pipe_max_velocity_ms: max_vel,
            pipe_min_cover_m: min_cover,
            pipe_max_hgl_m: max_hgl,
            pipe_passes_all_checks: self.pipe_report.passes_all_checks,
            pipe_violation_count: self.pipe_report.violations.len(),
        }
    }
}

/// Builds the engineered Civil Site TIN, curved asphalt road corridor, and MSMA/HDS-5 OSD
/// detention basin around `Meridian Office` using `aecr::civil`.
pub fn build_meridian_civil_site() -> Result<CivilSiteReport, AppError> {
    let existing_points = build_survey_points();
    let existing_tin = TinSurface::from_points_delaunay(&existing_points)?;

    // 1. Grade level +0.00 m building pad around Meridian Office (X = -1.8..19.8, Y = -2.0..13.8).
    let building_pad = GradingPad {
        footprint_xy: vec![[-1.8, -2.0], [19.8, -2.0], [19.8, 13.8], [-1.8, 13.8]],
        target_elev_m: PAD_ELEVATION_M,
        cut_slope_h_to_v: 2.0,
        fill_slope_h_to_v: 2.0,
    };
    let pad_tin = building_pad.to_graded_tin(&existing_tin)?;

    // 2. Carve recessed On-Site Detention (OSD) basin at East side (X = 23..31, Y = -2.5..+7.5),
    // leaving a clear >= 2.0 m safety berm north of the curved South access road curb.
    let osd_invert_z = -1.55_f64;
    let osd_pad = GradingPad {
        footprint_xy: vec![[24.8, -0.7], [29.2, -0.7], [29.2, 5.7], [24.8, 5.7]],
        target_elev_m: osd_invert_z,
        cut_slope_h_to_v: 1.25,
        fill_slope_h_to_v: 1.50,
    };
    let osd_tin = osd_pad.to_graded_tin(&existing_tin)?;
    let proposed_tin = merge_graded_pad_and_osd_tins(&pad_tin, &osd_tin, osd_invert_z)?;

    // 3. Exact polyhedral TIN-to-TIN earthworks integration.
    let earthworks = compute_cut_fill_tin(&existing_tin, &proposed_tin)?;

    // 4. Horizontal & vertical road corridor alignment + live CorridorEngine assembly sweep.
    let road_alignment = build_access_road_alignment()?;
    let corridor_result = sweep_access_road_corridor(&road_alignment, &existing_tin)?;

    // 4b. Live GradingEngine feature-line grading around the Meridian building pad.
    let pad_feature_line = FeatureLine3D::new(
        vec![
            [-1.8, -2.0, PAD_ELEVATION_M],
            [19.8, -2.0, PAD_ELEVATION_M],
            [19.8, 13.8, PAD_ELEVATION_M],
            [-1.8, 13.8, PAD_ELEVATION_M],
        ],
        true,
    )?;
    let pad_grading_spec = GradingSpec {
        target: GradingTarget::ToSurface,
        cut_slope_h_to_v: 2.0,
        fill_slope_h_to_v: 2.0,
        daylight_interval_m: 3.0,
        side: GradingSide::Outward,
    };
    let pad_grading =
        GradingEngine::grade_to_surface(&pad_feature_line, &pad_grading_spec, &existing_tin)?;

    // 4c. Live gravity stormwater PipeNetwork Manning capacity, velocity, cover & HGL analysis.
    let (pipe_network, pipe_report) = build_and_analyze_stormwater_pipes()?;

    // 5. Coupled 100-year ARI stormwater detention routing via hydr.
    let soil = GreenAmptSoilSpec {
        suction_m: 0.11,
        conductivity_m_per_s: 3.0e-6,
        moisture_deficit: 0.25,
    };
    let pre = CatchmentSpec {
        area_m2: 2_400.0,
        flow_length_m: 48.0,
        slope: 0.020,
        impervious_fraction: 0.12,
        manning_n: 0.15,
        soil,
    };
    let post = CatchmentSpec {
        area_m2: 2_400.0,
        flow_length_m: 48.0,
        slope: 0.025,
        impervious_fraction: 0.68,
        manning_n: 0.015,
        soil,
    };
    let pond_spec = OsdPondSpec {
        stage_area: vec![(0.0, 28.16), (0.80, 50.84), (1.55, 80.0)],
        orifice_diameter_m: 0.10,
        emergency_weir_width_m: 1.50,
        emergency_weir_crest_m: 1.30,
    };
    let idf_100 = IdfCurve::new(5.32, 0.064, -0.089, 0.0044, 100.0);
    let osd_eval = evaluate_detention_pond(&pre, &post, &pond_spec, &idf_100, 30.0, 120.0)?;
    let osd_capacity_m3 = trapezoidal_stage_volume(&pond_spec.stage_area);
    let water_z = osd_invert_z + osd_eval.max_pond_depth_m.clamp(0.75, 1.28);

    // 6. Tessellate TIN triangles, road corridor mesh, OSD water plane, and 0.5 m contours.
    let (mut triangles, min_elev_m, max_elev_m) = tessellate_tin_triangles(&proposed_tin);
    append_road_corridor_mesh(&road_alignment, &mut triangles)?;
    append_osd_pond_water_and_headwall(water_z, &mut triangles);
    let contours = extract_tin_contours(&proposed_tin, 0.5);

    Ok(CivilSiteReport {
        existing_tin,
        proposed_tin,
        road_length_m: road_alignment.total_length_m(),
        road_alignment,
        corridor_result,
        pad_grading,
        pipe_network,
        pipe_report,
        earthworks,
        osd_eval,
        osd_capacity_m3,
        q_100_peak_runoff_ls: osd_eval.q_post_undetained_peak_m3s * 1_000.0,
        q_100_detained_ls: osd_eval.q_post_detained_peak_m3s * 1_000.0,
        min_elev_m,
        max_elev_m,
        triangles,
        contours,
    })
}

/// Evaluates natural site elevation (`-0.42 m` south frontage rising to `+3.20 m` north ridge).
fn natural_elevation_m(x: f64, y: f64) -> f64 {
    let slope_north = if y > 2.0 {
        ((y - 2.0) / 22.0).powf(1.32) * 3.05
    } else if y > -4.0 {
        (y - 2.0) * 0.032
    } else {
        -0.192 + (y + 4.0) * 0.015
    };
    let ridge_wave = 0.14 * ((x - 4.0) * 0.13).sin() * ((y + 4.0) * 0.11).cos()
        + 0.07 * ((x + 6.0) * 0.17).cos();
    let base = (slope_north + ridge_wave).clamp(-0.48, 3.20);
    // Keep road corridor subgrade slightly recessed beneath pavement crown (-0.08 m).
    if y <= -5.2 { base.min(-0.24) } else { base }
}

fn build_survey_points() -> Vec<[f64; 3]> {
    let xs = [
        -14.0, -11.0, -8.0, -5.0, -2.5, 0.5, 3.5, 6.5, 9.5, 12.5, 15.5, 18.5, 21.2, 24.0, 27.0,
        30.5, 34.0,
    ];
    let ys = [
        -16.0, -13.0, -10.0, -7.0, -4.5, -2.0, 1.0, 4.0, 7.0, 10.0, 13.5, 17.0, 20.5, 24.0,
    ];
    let mut pts = Vec::with_capacity(xs.len() * ys.len());
    for &y in &ys {
        for &x in &xs {
            pts.push([x, y, natural_elevation_m(x, y)]);
        }
    }
    pts
}

fn push_unique_tin_point(pts: &mut Vec<[f64; 3]>, cand: [f64; 3]) {
    let dup = pts
        .iter()
        .any(|p| (p[0] - cand[0]).abs() < 1.0e-4 && (p[1] - cand[1]).abs() < 1.0e-4);
    if !dup {
        pts.push(cand);
    }
}

/// Combines the constrained `building_pad` TIN (`x < 21.5`) and `osd_pad` TIN (`x >= 21.5`)
/// with interior pad/invert points so Delaunay triangulation preserves flat pad & basin grades.
fn merge_graded_pad_and_osd_tins(
    pad_tin: &TinSurface,
    osd_tin: &TinSurface,
    osd_invert_z: f64,
) -> Result<TinSurface, AppError> {
    let mut pts = Vec::with_capacity(pad_tin.vertices.len() + osd_tin.vertices.len() + 96);
    for &v in &pad_tin.vertices {
        if v[0] < 21.5 {
            push_unique_tin_point(&mut pts, v);
        }
    }
    for &v in &osd_tin.vertices {
        if v[0] >= 21.5 {
            push_unique_tin_point(&mut pts, v);
        }
    }

    // Seed dense flat building-pad perimeter & interior points at z = +0.00 m.
    let pad_xs = [-1.8, 0.0, 3.0, 6.0, 9.0, 12.0, 15.0, 18.0, 19.8];
    let pad_ys = [-2.0, 0.0, 3.0, 6.0, 9.0, 12.0, 13.8];
    for &y in &pad_ys {
        for &x in &pad_xs {
            push_unique_tin_point(&mut pts, [x, y, PAD_ELEVATION_M]);
        }
    }

    // Seed dense flat OSD pond invert floor points at z = -1.55 m.
    let osd_xs = [24.8, 27.0, 29.2];
    let osd_ys = [-0.7, 1.0, 2.6, 4.2, 5.7];
    for &y in &osd_ys {
        for &x in &osd_xs {
            push_unique_tin_point(&mut pts, [x, y, osd_invert_z]);
        }
    }

    Ok(TinSurface::from_points_delaunay(&pts)?)
}

fn build_access_road_alignment() -> Result<Alignment3D, AppError> {
    let az0 = FRAC_PI_2 - 0.12;
    let e1 = HorizontalElement::Tangent {
        start: [-14.0, -10.2],
        azimuth_rad: az0,
        length_m: 10.0,
    };
    let (p1, az1) = e1.end_pose()?;
    let e2 = HorizontalElement::CircularArc {
        start: p1,
        azimuth_rad: az1,
        radius_m: 70.0,
        length_m: 70.0 * 0.24,
        turn: TurnSign::Right,
    };
    let (p2, az2) = e2.end_pose()?;
    let e3 = HorizontalElement::CircularArc {
        start: p2,
        azimuth_rad: az2,
        radius_m: 70.0,
        length_m: 70.0 * 0.20,
        turn: TurnSign::Left,
    };
    let (p3, az3) = e3.end_pose()?;
    let e4 = HorizontalElement::Tangent {
        start: p3,
        azimuth_rad: az3,
        length_m: 9.2,
    };

    let alignment = Alignment3D::new(
        vec![e1, e2, e3, e4],
        vec![VerticalElement::Grade {
            start_ch_m: 0.0,
            start_elev_m: -0.08,
            grade: 0.0,
        }],
    )?;
    Ok(alignment)
}

fn sweep_access_road_corridor(
    alignment: &Alignment3D,
    existing_tin: &TinSurface,
) -> Result<CorridorResult, AppError> {
    let half_road = ROAD_WIDTH_M * 0.5;
    let side_chain = vec![
        Subassembly::Lane {
            width_m: half_road,
            default_slope: -0.02,
            pavement_depth_m: 0.25,
            superelevate: false,
        },
        Subassembly::CurbAndGutter {
            gutter_width_m: 0.30,
            gutter_slope: -0.04,
            curb_height_m: 0.15,
            curb_width_m: 0.20,
        },
        Subassembly::DaylightSlope {
            cut_slope_h_to_v: 2.0,
            fill_slope_h_to_v: 2.0,
            max_width_m: 6.0,
        },
    ];
    let assembly = Assembly {
        name: "MeridianAccessRoad6.5m".to_owned(),
        left: side_chain.clone(),
        right: side_chain,
    };
    let spec = CorridorSpec {
        assembly,
        station_interval_m: 2.0,
        start_chainage_m: None,
        end_chainage_m: None,
        superelevation: SuperelevationSchedule::default(),
    };
    Ok(CorridorEngine::sweep_alignment3d(
        alignment,
        &spec,
        Some(existing_tin),
    )?)
}

fn build_and_analyze_stormwater_pipes() -> Result<(PipeNetwork, PipeNetworkReport), AppError> {
    let manholes = vec![
        Manhole {
            id: "SW-MH1".to_owned(),
            x: 0.0,
            y: -5.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -1.35,
            diameter_m: 1.20,
        },
        Manhole {
            id: "SW-MH2".to_owned(),
            x: 12.0,
            y: -5.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -1.50,
            diameter_m: 1.20,
        },
        Manhole {
            id: "SW-MH3".to_owned(),
            x: 22.0,
            y: -3.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -1.65,
            diameter_m: 1.20,
        },
        Manhole {
            id: "SW-OUT".to_owned(),
            x: 24.8,
            y: 1.0,
            rim_elevation_m: 0.00,
            invert_elevation_m: -1.75,
            diameter_m: 1.20,
        },
    ];
    let pipes = vec![
        GravityPipe {
            id: "SW-P1".to_owned(),
            from_manhole: "SW-MH1".to_owned(),
            to_manhole: "SW-MH2".to_owned(),
            diameter_m: 0.375,
            manning_n: 0.013,
            upstream_invert_m: -1.35,
            downstream_invert_m: -1.50,
            design_flow_m3s: 0.045,
        },
        GravityPipe {
            id: "SW-P2".to_owned(),
            from_manhole: "SW-MH2".to_owned(),
            to_manhole: "SW-MH3".to_owned(),
            diameter_m: 0.375,
            manning_n: 0.013,
            upstream_invert_m: -1.50,
            downstream_invert_m: -1.65,
            design_flow_m3s: 0.085,
        },
        GravityPipe {
            id: "SW-P3".to_owned(),
            from_manhole: "SW-MH3".to_owned(),
            to_manhole: "SW-OUT".to_owned(),
            diameter_m: 0.375,
            manning_n: 0.013,
            upstream_invert_m: -1.65,
            downstream_invert_m: -1.75,
            design_flow_m3s: 0.115,
        },
    ];
    let network = PipeNetwork::new(manholes, pipes)?;
    let report = network.analyze(&PipeCheckRule::default(), Some(-1.45))?;
    Ok((network, report))
}

fn trapezoidal_stage_volume(stage_area: &[(f64, f64)]) -> f64 {
    stage_area
        .windows(2)
        .map(|w| 0.5 * (w[0].1 + w[1].1) * (w[1].0 - w[0].0))
        .sum()
}

fn tessellate_tin_triangles(tin: &TinSurface) -> (Vec<CivilTriangle>, f64, f64) {
    let mut min_z = f64::INFINITY;
    let mut max_z = f64::NEG_INFINITY;
    for v in &tin.vertices {
        min_z = min_z.min(v[2]);
        max_z = max_z.max(v[2]);
    }
    let mut out = Vec::with_capacity(tin.triangles.len() + 360);
    for &[i0, i1, i2] in &tin.triangles {
        let (Some(&v0), Some(&v1), Some(&v2)) = (
            tin.vertices.get(i0),
            tin.vertices.get(i1),
            tin.vertices.get(i2),
        ) else {
            continue;
        };
        let p0 = [v0[0] as f32, v0[1] as f32, v0[2] as f32];
        let p1 = [v1[0] as f32, v1[1] as f32, v1[2] as f32];
        let p2 = [v2[0] as f32, v2[1] as f32, v2[2] as f32];
        let mut n = tri_normal(p0, p1, p2);
        if n[2] < 0.0 {
            n = [-n[0], -n[1], -n[2]];
        }
        out.push(CivilTriangle {
            pts: [p0, p1, p2],
            normal: n,
            kind: CivilSurfaceKind::Terrain,
        });
    }
    (out, min_z, max_z)
}

fn append_road_corridor_mesh(
    alignment: &Alignment3D,
    out: &mut Vec<CivilTriangle>,
) -> Result<(), AppError> {
    let total = alignment.total_length_m();
    let segments = 50_usize;
    let half_w = ROAD_WIDTH_M * 0.5;
    let curb_w = 0.24_f64;
    let curb_h = 0.14_f64;
    let mark_w = 0.08_f64;

    let mut stations = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let s = (i as f64 / segments as f64) * total;
        let sample = alignment.sample_at(s)?;
        // Right normal vector in XY plane perpendicular to forward azimuth (sin az, cos az).
        let rx = sample.azimuth_rad.cos();
        let ry = -sample.azimuth_rad.sin();
        stations.push((s, sample, [rx, ry]));
    }

    for pair in stations.windows(2) {
        let (s0, st0, r0) = pair[0];
        let (_, st1, r1) = pair[1];
        let pt_at = |st: AlignmentSample, r: [f64; 2], off: f64, dz: f64| -> [f32; 3] {
            [
                (st.east_m + r[0] * off) as f32,
                (st.north_m + r[1] * off) as f32,
                (st.elev_m + dz) as f32,
            ]
        };

        // 2% roadway crown: centerline +0.04 m higher than gutter edges.
        let z_crown = 0.04_f64;
        let z_edge = 0.0_f64;
        push_quad_tris(
            out,
            [
                pt_at(st0, r0, -half_w, z_edge),
                pt_at(st1, r1, -half_w, z_edge),
                pt_at(st1, r1, 0.0, z_crown),
                pt_at(st0, r0, 0.0, z_crown),
            ],
            CivilSurfaceKind::RoadAsphalt,
        );
        push_quad_tris(
            out,
            [
                pt_at(st0, r0, 0.0, z_crown),
                pt_at(st1, r1, 0.0, z_crown),
                pt_at(st1, r1, half_w, z_edge),
                pt_at(st0, r0, half_w, z_edge),
            ],
            CivilSurfaceKind::RoadAsphalt,
        );

        // Raised concrete curbs on North (-half_w) and South (+half_w) road edges.
        for side in [-1.0_f64, 1.0_f64] {
            let inner = side * half_w;
            let outer = side * (half_w + curb_w);
            let (a_off, b_off) = if inner < outer {
                (inner, outer)
            } else {
                (outer, inner)
            };
            // Curb top.
            push_quad_tris(
                out,
                [
                    pt_at(st0, r0, a_off, curb_h),
                    pt_at(st1, r1, a_off, curb_h),
                    pt_at(st1, r1, b_off, curb_h),
                    pt_at(st0, r0, b_off, curb_h),
                ],
                CivilSurfaceKind::RoadCurb,
            );
            // Inner kerb face visible from carriageway.
            push_quad_tris(
                out,
                [
                    pt_at(st0, r0, inner, -0.02),
                    pt_at(st1, r1, inner, -0.02),
                    pt_at(st1, r1, inner, curb_h),
                    pt_at(st0, r0, inner, curb_h),
                ],
                CivilSurfaceKind::RoadCurb,
            );
            // Outer kerb drop skirt to subgrade (-0.18 m).
            push_quad_tris(
                out,
                [
                    pt_at(st0, r0, outer, -0.22),
                    pt_at(st1, r1, outer, -0.22),
                    pt_at(st1, r1, outer, curb_h),
                    pt_at(st0, r0, outer, curb_h),
                ],
                CivilSurfaceKind::RoadCurb,
            );
        }

        // Solid white shoulder stripes 0.25 m inside curbs.
        for s_off in [-(half_w - 0.28), half_w - 0.28] {
            push_quad_tris(
                out,
                [
                    pt_at(st0, r0, s_off - 0.05, z_edge + 0.012),
                    pt_at(st1, r1, s_off - 0.05, z_edge + 0.012),
                    pt_at(st1, r1, s_off + 0.05, z_edge + 0.012),
                    pt_at(st0, r0, s_off + 0.05, z_edge + 0.012),
                ],
                CivilSurfaceKind::RoadMarkingWhite,
            );
        }

        // Dashed yellow centerline (alternating ~2 m dashes).
        let dash_phase = s0.rem_euclid(4.0);
        if dash_phase < 2.2 {
            push_quad_tris(
                out,
                [
                    pt_at(st0, r0, -mark_w, z_crown + 0.012),
                    pt_at(st1, r1, -mark_w, z_crown + 0.012),
                    pt_at(st1, r1, mark_w, z_crown + 0.012),
                    pt_at(st0, r0, mark_w, z_crown + 0.012),
                ],
                CivilSurfaceKind::RoadMarkingYellow,
            );
        }
    }

    Ok(())
}

fn append_osd_pond_water_and_headwall(water_z: f64, out: &mut Vec<CivilTriangle>) {
    // Interpolate basin interior extent at water_z between invert (-1.55) and rim (~+0.25).
    let depth = (water_z - (-1.55)).clamp(0.3, 1.55);
    let batter = depth * 1.25;
    let x0 = (24.8 - batter) as f32;
    let x1 = (29.2 + batter) as f32;
    let y0 = (-0.7 - batter) as f32;
    let y1 = (5.7 + batter) as f32;
    let wz = water_z as f32;

    push_quad_tris(
        out,
        [[x0, y0, wz], [x1, y0, wz], [x1, y1, wz], [x0, y1, wz]],
        CivilSurfaceKind::OsdWater,
    );

    // Concrete outlet headwall & emergency spillway weir apron on the South OSD embankment.
    let wx0 = 26.25_f32;
    let wx1 = 27.75_f32;
    let wy0 = -2.75_f32;
    let wy1 = -2.25_f32;
    let wz_top = -0.05_f32;
    let wz_bot = -1.55_f32;
    push_quad_tris(
        out,
        [
            [wx0, wy0, wz_top],
            [wx1, wy0, wz_top],
            [wx1, wy1, wz_top],
            [wx0, wy1, wz_top],
        ],
        CivilSurfaceKind::OsdHeadwall,
    );
    push_quad_tris(
        out,
        [
            [wx0, wy1, wz_bot],
            [wx1, wy1, wz_bot],
            [wx1, wy1, wz_top],
            [wx0, wy1, wz_top],
        ],
        CivilSurfaceKind::OsdHeadwall,
    );
}

fn extract_tin_contours(tin: &TinSurface, interval_m: f64) -> Vec<CivilContourSegment> {
    let mut out = Vec::with_capacity(tin.triangles.len() * 2);
    let lift_z = 0.04_f32;
    for &[i0, i1, i2] in &tin.triangles {
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            tin.vertices.get(i0),
            tin.vertices.get(i1),
            tin.vertices.get(i2),
        ) else {
            continue;
        };
        let z_min = p0[2].min(p1[2]).min(p2[2]);
        let z_max = p0[2].max(p1[2]).max(p2[2]);
        if (z_max - z_min) <= 1.0e-5 {
            continue;
        }
        let k_start = (z_min / interval_m).ceil() as i32;
        let k_end = (z_max / interval_m).floor() as i32;
        for k in k_start..=k_end {
            let level = f64::from(k) * interval_m;
            let mut hits: [[f32; 3]; 2] = [[0.0; 3]; 2];
            let mut count = 0_usize;
            for (a, b) in [(p0, p1), (p1, p2), (p2, p0)] {
                let da = a[2] - level;
                let db = b[2] - level;
                if (da >= 0.0 && db < 0.0) || (da < 0.0 && db >= 0.0) {
                    let denom = da - db;
                    if denom.abs() > 1.0e-12 && count < 2 {
                        let t = (da / denom).clamp(0.0, 1.0);
                        hits[count] = [
                            (a[0] + t * (b[0] - a[0])) as f32,
                            (a[1] + t * (b[1] - a[1])) as f32,
                            (level as f32) + lift_z,
                        ];
                        count += 1;
                    }
                }
            }
            if count == 2 {
                let dx = hits[1][0] - hits[0][0];
                let dy = hits[1][1] - hits[0][1];
                let dz = hits[1][2] - hits[0][2];
                if dx * dx + dy * dy + dz * dz > 1.0e-8 {
                    out.push(CivilContourSegment {
                        a: hits[0],
                        b: hits[1],
                        is_major: k % 2 == 0,
                    });
                }
            }
        }
    }
    out
}

fn push_quad_tris(out: &mut Vec<CivilTriangle>, quad: [[f32; 3]; 4], kind: CivilSurfaceKind) {
    let n0 = tri_normal(quad[0], quad[1], quad[2]);
    let n1 = tri_normal(quad[0], quad[2], quad[3]);
    out.push(CivilTriangle {
        pts: [quad[0], quad[1], quad[2]],
        normal: n0,
        kind,
    });
    out.push(CivilTriangle {
        pts: [quad[0], quad[2], quad[3]],
        normal: n1,
        kind,
    });
}

fn tri_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let nx = u[1] * v[2] - u[2] * v[1];
    let ny = u[2] * v[0] - u[0] * v[2];
    let nz = u[0] * v[1] - u[1] * v[0];
    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if len > 1.0e-8 {
        [nx / len, ny / len, nz / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CivilSurfaceKind, MERIDIAN_SEWER_TOTAL_PE, PAD_ELEVATION_M, ROAD_WIDTH_M, SewerCodePreset,
        build_meridian_civil_site, compute_meridian_sewerage_summary,
    };
    use crate::error::AppError;

    #[test]
    fn meridian_civil_site_builds_tin_earthworks_road_and_osd_drainage() -> Result<(), AppError> {
        let report = build_meridian_civil_site()?;

        // TIN covers [-14, 34] x [-16, 24] with substantial triangulation & 0.5 m contours.
        assert!(report.proposed_tin.triangles.len() >= 180);
        assert!(!report.contours.is_empty());
        assert!(report.contours.iter().any(|c| c.is_major));
        assert!(report.contours.iter().any(|c| !c.is_major));
        assert!(report.max_elev_m >= 2.8 && report.max_elev_m <= 3.3);
        assert!(report.min_elev_m <= -1.45);

        // Building pad across Meridian Office footprint is graded flat at +0.00 m.
        for [px, py] in [[0.0, 0.0], [9.0, 6.0], [18.0, 12.0]] {
            let pad_z = report
                .proposed_tin
                .sample_elevation(px, py)
                .ok_or_else(|| AppError::InvalidInput("missing pad elevation".to_owned()))?;
            assert!(
                (pad_z - PAD_ELEVATION_M).abs() < 1.0e-6,
                "pad elevation at ({px}, {py}) was {pad_z}"
            );
        }

        // Recessed OSD pond floor at (27.0, 1.0) is graded to -1.55 m.
        let osd_z = report
            .proposed_tin
            .sample_elevation(27.0, 1.0)
            .ok_or_else(|| AppError::InvalidInput("missing OSD invert elevation".to_owned()))?;
        assert!((osd_z - (-1.55)).abs() < 1.0e-6);

        // Exact earthworks integration has positive cut and fill volumes.
        assert!(report.earthworks.cut_m3 > 50.0);
        assert!(report.earthworks.fill_m3 > 1.0);
        assert!(report.earthworks.overlap_area_m2 > 1800.0);

        // Curved access road alignment stays completely clear of building & plaza (y <= -5.25).
        assert!(report.road_length_m > 48.0);
        for s_idx in 0..=40 {
            let s = (s_idx as f64 / 40.0) * report.road_length_m;
            let sample = report.road_alignment.sample_at(s)?;
            assert!(
                sample.north_m + ROAD_WIDTH_M * 0.5 < -4.5,
                "road north curb {} intruded near building/plaza",
                sample.north_m + ROAD_WIDTH_M * 0.5
            );
        }

        // Stormwater OSD pond passes 100-year ARI pre-development attenuation check.
        assert!(report.osd_eval.compliant);
        assert!(report.q_100_peak_runoff_ls > report.q_100_detained_ls);
        assert!(report.osd_capacity_m3 > 70.0);
        assert!(
            report
                .triangles
                .iter()
                .any(|t| t.kind == CivilSurfaceKind::RoadAsphalt)
        );
        assert!(
            report
                .triangles
                .iter()
                .any(|t| t.kind == CivilSurfaceKind::OsdWater)
        );
        Ok(())
    }

    #[test]
    fn meridian_sewerage_solves_live_across_all_global_presets() -> Result<(), AppError> {
        let en = compute_meridian_sewerage_summary(SewerCodePreset::En752)?;
        let us = compute_meridian_sewerage_summary(SewerCodePreset::TenStatesUs)?;
        let my = compute_meridian_sewerage_summary(SewerCodePreset::MsigVol3)?;

        for summary in [&en, &us, &my] {
            assert!((summary.total_pe - MERIDIAN_SEWER_TOTAL_PE).abs() < 1e-6);
            assert!(summary.outfall_pwwf_ls > 1.5 && summary.outfall_pwwf_ls < 6.0);
            assert!(summary.max_depth_ratio > 0.0 && summary.max_depth_ratio < 0.75);
            assert!(summary.min_velocity_ms > 0.5);
            assert!(summary.max_velocity_ms >= summary.min_velocity_ms);
            assert!(summary.min_tractive_shear_pa > 1.0);
            assert!(summary.sps_tdh_m > 10.5);
            assert!(summary.sps_wet_well_m3 > 0.1);
            assert!(summary.sps_per_pump_input_kw > summary.sps_per_pump_shaft_kw);
        }
        // Ten States (378.54 L/PE/d * Harmon) produces higher outfall PWWF than EN 752 & MSIG.
        assert!(us.outfall_pwwf_ls > en.outfall_pwwf_ls);
        assert!(en.passes_all_checks);
        assert!(us.passes_all_checks);
        Ok(())
    }
}
