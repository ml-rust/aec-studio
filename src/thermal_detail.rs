//! Building thermal envelope OTTV/RTTV compliance and ASHRAE RTS cooling load analysis
//! for `Meridian Office` backed directly by `mepr::thermal`.

use std::sync::OnceLock;

use mepr::core::ClimateDesignPack;
use mepr::thermal::{
    ConductionTimeSeries, FloorElement, GlazingAssembly, GlazingElement, GlazingKind, InternalLoad,
    MaterialLayer, OpaqueAssembly, OpaqueWall, OrientationSolarFactors, OttvConfig, OttvReport,
    RadiantTimeFactors, RoofElement, RtsConfig, RttvReport, SurfaceFilm, ThermalMass, ThermalZone,
    ZoneEnvelope, ZoneLoadSummary, evaluate_ottv, evaluate_rttv, solve_rts,
};

use crate::error::AppError;
use crate::state::ThemeMode;

/// Cardinal building facade or roof envelope orientation in `Meridian Office`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalOrientation {
    /// North-facing exterior facade (`+Y`, `0°` azimuth).
    North,
    /// South-facing exterior facade (`-Y`, `180°` azimuth).
    South,
    /// East-facing exterior facade (`+X`, `90°` azimuth).
    East,
    /// West-facing exterior facade (`-X`, `270°` azimuth, peak solar exposure).
    West,
    /// Horizontal insulated roof slab (`+Z`, `0°` tilt).
    Roof,
}

/// Per-orientation thermal envelope performance summary and 3D bounding geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalSurfaceSpec {
    /// Stable UI identifier (`"north"`, `"south"`, `"east"`, `"west"`, `"roof"`).
    pub id: &'static str,
    /// Human-readable surface label (`"North Facade"`, `"West Facade (Peak)"`, etc.).
    pub label: &'static str,
    /// Short badge code (`"N"`, `"S"`, `"E"`, `"W"`, `"RF"`).
    pub short_tag: &'static str,
    /// Orientation azimuth/tilt caption (`"0° N"`, `"180° S"`, etc.).
    pub azimuth_label: &'static str,
    /// Semantic envelope orientation.
    pub orientation: ThermalOrientation,
    /// Gross surface area (`wall + window` or `roof + skylight`) in `m²`.
    pub gross_area_m2: f64,
    /// Window-to-wall ratio (`WWR`) for facades or skylight-to-roof ratio (`SRR`) for roof.
    pub opening_ratio: f64,
    /// Opaque assembly thermal transmittance `U` in `W/(m²·K)`.
    pub opaque_u_value: f64,
    /// Fenestration Solar Heat Gain Coefficient (`SHGC`).
    pub shgc: f64,
    /// Combined opaque + fenestration conduction heat gain in `W/m²`.
    pub conduction_w_m2: f64,
    /// Fenestration solar transmission heat gain in `W/m²`.
    pub solar_w_m2: f64,
    /// Total per-surface OTTV (walls) or RTTV (roof) heat gain in `W/m²`.
    pub heat_gain_w_m2: f64,
    /// `true` for the peak heat-gain envelope orientation (`West`).
    pub is_peak: bool,
    /// World `[x, y, z]` minimum corner of the envelope skin in meters.
    pub origin: [f64; 3],
    /// World `[dx, dy, dz]` extents of the envelope skin in meters.
    pub size: [f64; 3],
}

/// Complete reconciled `Meridian Office` thermal envelope report computed via `mepr::thermal`.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalEnvelopeReport {
    /// Whole-building OTTV and optional RTTV report from [`evaluate_ottv`].
    pub ottv_report: OttvReport,
    /// Roof RTTV report from [`evaluate_rttv`].
    pub rttv_report: RttvReport,
    /// 24-hour ASHRAE Radiant Time Series cooling/heating load summary from [`solve_rts`].
    pub rts_summary: ZoneLoadSummary,
    /// Overall area-weighted facade OTTV in `W/m²`.
    pub overall_ottv_w_m2: f64,
    /// Regulatory OTTV ceiling (`50.0 W/m²` per MS 1525).
    pub max_ottv_w_m2: f64,
    /// Roof RTTV in `W/m²`.
    pub overall_rttv_w_m2: f64,
    /// Regulatory RTTV ceiling (`25.0 W/m²` per MS 1525).
    pub max_rttv_w_m2: f64,
    /// Peak 24-hour zone total cooling load in kilowatts (`kW`).
    pub peak_cooling_kw: f64,
    /// Design hour (`0..=23`) of peak total cooling load.
    pub peak_cooling_hour: u8,
    /// Low-E double-glazed fenestration SHGC (`0.28`).
    pub glazing_shgc: f64,
    /// Opaque exterior wall U-value in `W/(m²·K)` (`~0.85`).
    pub wall_u_value: f64,
    /// Opaque insulated roof U-value in `W/(m²·K)` (`~0.35`).
    pub roof_u_value: f64,
    /// Overall building window-to-wall ratio (`WWR`).
    pub overall_wwr: f64,
    /// `true` when both OTTV (`<= 50.0 W/m²`) and RTTV (`<= 25.0 W/m²`) pass.
    pub code_compliant: bool,
    /// Ordered 5-orientation surface breakdown (`North`, `South`, `East`, `West`, `Roof`).
    pub surfaces: Vec<ThermalSurfaceSpec>,
}

/// Lower bound of the continuous thermal OTTV legend scale in `W/m²`.
pub const THERMAL_SCALE_MIN_W_M2: f64 = 15.0;
/// Upper bound of the continuous thermal OTTV legend scale in `W/m²`.
pub const THERMAL_SCALE_MAX_W_M2: f64 = 60.0;

const GLAZING_SHGC: f64 = 0.28;
const GLAZING_U_VALUE: f64 = 1.80;
const GLAZING_VLT: f64 = 0.52;

const BUILDING_X_SPAN_M: f64 = 18.0;
const BUILDING_Y_SPAN_M: f64 = 12.0;
const BUILDING_HEIGHT_M: f64 = 10.8;

static CACHED_THERMAL_ENVELOPE: OnceLock<Result<ThermalEnvelopeReport, String>> = OnceLock::new();

/// Returns a cached reconciled [`ThermalEnvelopeReport`] for `Meridian Office`.
pub fn meridian_thermal_envelope() -> Result<&'static ThermalEnvelopeReport, AppError> {
    CACHED_THERMAL_ENVELOPE
        .get_or_init(|| build_meridian_thermal_envelope().map_err(|err| err.to_string()))
        .as_ref()
        .map_err(|msg| AppError::InvalidInput(msg.clone()))
}

/// Builds and evaluates the `Meridian Office` 5-surface thermal envelope via `mepr::thermal`
/// (`evaluate_ottv`, `evaluate_rttv`, and `solve_rts`).
pub fn build_meridian_thermal_envelope() -> Result<ThermalEnvelopeReport, AppError> {
    let wall_assembly = OpaqueAssembly::new(
        "Insulated RC Curtain Wall (U=0.85)",
        vec![
            MaterialLayer::new("Exterior Cement Render", 0.020, 0.80, 1800.0, 840.0)?,
            MaterialLayer::new("Mineral Wool Insulation", 0.033, 0.040, 50.0, 1030.0)?,
            MaterialLayer::new("Reinforced Concrete Core", 0.150, 1.40, 2300.0, 880.0)?,
            MaterialLayer::new("Interior Gypsum Lining", 0.0125, 0.25, 900.0, 1000.0)?,
        ],
        SurfaceFilm::iso_wall(),
    )?;
    let wall_u_value = wall_assembly.u_value()?;

    let roof_assembly = OpaqueAssembly::new(
        "Insulated RC Flat Roof (U=0.35)",
        vec![
            MaterialLayer::new("Reflective Roof Membrane", 0.010, 0.17, 1100.0, 1000.0)?,
            MaterialLayer::new("PIR Rigid Roof Insulation", 0.100, 0.040, 35.0, 1400.0)?,
            MaterialLayer::new("RC Roof Slab", 0.220, 1.40, 2400.0, 880.0)?,
        ],
        SurfaceFilm::iso_roof(),
    )?;
    let roof_u_value = roof_assembly.u_value()?;

    let glazing_assembly = GlazingAssembly::from_shgc(
        "Low-E Double Glazed",
        GLAZING_U_VALUE,
        GLAZING_SHGC,
        GLAZING_VLT,
    )?;

    // MS 1525 / ASHRAE 90.1 tropical envelope parameters with peak afternoon West solar exposure.
    let ottv_config = OttvConfig {
        label: Some("MS 1525:2019 / ASHRAE 90.1".to_owned()),
        alpha_conduction: 1.0,
        alpha_fenestration_conduction: 1.0,
        alpha_solar: 1.0,
        td_eq: 15.0,
        dt_fenestration: 6.0,
        sf_by_orientation: OrientationSolarFactors {
            north: 155.0,
            northeast: 190.0,
            east: 265.0,
            southeast: 235.0,
            south: 210.0,
            southwest: 260.0,
            west: 310.0,
            northwest: 225.0,
            roof_horizontal: Some(280.0),
        },
        max_ottv: 50.0,
        max_rttv: 25.0,
        roof_td_eq: Some(25.0),
        roof_dt_fenestration: Some(5.0),
        roof_alpha_solar: Some(1.0),
        roof_solar_factor: Some(280.0),
        use_wall_solar_absorptance: false,
    };

    struct FacadeSeed {
        id: &'static str,
        label: &'static str,
        short_tag: &'static str,
        azimuth_label: &'static str,
        orientation: ThermalOrientation,
        gross_area_m2: f64,
        wwr: f64,
        azimuth_deg: f64,
        esf: f64,
        is_peak: bool,
        origin: [f64; 3],
        size: [f64; 3],
    }

    let north_south_area = BUILDING_X_SPAN_M * BUILDING_HEIGHT_M;
    let east_west_area = BUILDING_Y_SPAN_M * BUILDING_HEIGHT_M;

    let facade_seeds = [
        FacadeSeed {
            id: "north",
            label: "North Facade",
            short_tag: "N",
            azimuth_label: "0° N",
            orientation: ThermalOrientation::North,
            gross_area_m2: north_south_area,
            wwr: 0.32,
            azimuth_deg: 0.0,
            esf: 0.80,
            is_peak: false,
            origin: [-0.32, 12.24, 0.0],
            size: [18.64, 0.08, BUILDING_HEIGHT_M],
        },
        FacadeSeed {
            id: "south",
            label: "South Facade",
            short_tag: "S",
            azimuth_label: "180° S",
            orientation: ThermalOrientation::South,
            gross_area_m2: north_south_area,
            wwr: 0.36,
            azimuth_deg: 180.0,
            esf: 0.90,
            is_peak: false,
            origin: [-0.32, -0.32, 0.0],
            size: [18.64, 0.08, BUILDING_HEIGHT_M],
        },
        FacadeSeed {
            id: "east",
            label: "East Facade",
            short_tag: "E",
            azimuth_label: "90° E",
            orientation: ThermalOrientation::East,
            gross_area_m2: east_west_area,
            wwr: 0.40,
            azimuth_deg: 90.0,
            esf: 0.95,
            is_peak: false,
            origin: [18.24, -0.32, 0.0],
            size: [0.08, 12.64, BUILDING_HEIGHT_M],
        },
        FacadeSeed {
            id: "west",
            label: "West Facade (Peak)",
            short_tag: "W",
            azimuth_label: "270° W",
            orientation: ThermalOrientation::West,
            gross_area_m2: east_west_area,
            wwr: 0.42,
            azimuth_deg: 270.0,
            esf: 1.00,
            is_peak: true,
            origin: [-0.32, -0.32, 0.0],
            size: [0.08, 12.64, BUILDING_HEIGHT_M],
        },
    ];

    let mut full_envelope = ZoneEnvelope::new();
    let mut surfaces = Vec::with_capacity(5);

    for seed in facade_seeds {
        let win_area = seed.gross_area_m2 * seed.wwr;
        let wall_area = seed.gross_area_m2 - win_area;
        let mut wall = OpaqueWall::vertical(
            seed.label,
            wall_assembly.clone(),
            wall_area,
            seed.azimuth_deg,
            0.55,
        )?;
        wall.thermal_mass = Some(ThermalMass::Mediumweight);
        let glazing = GlazingElement::new(
            format!("{} Glazing", seed.label),
            glazing_assembly.clone(),
            GlazingKind::Window,
            win_area,
            seed.azimuth_deg,
            90.0,
            seed.esf,
        )?;

        let mut single_face = ZoneEnvelope::new();
        single_face.walls.push(wall.clone());
        single_face.glazing.push(glazing.clone());
        let face_report = evaluate_ottv(&single_face, &ottv_config)?;

        surfaces.push(ThermalSurfaceSpec {
            id: seed.id,
            label: seed.label,
            short_tag: seed.short_tag,
            azimuth_label: seed.azimuth_label,
            orientation: seed.orientation,
            gross_area_m2: seed.gross_area_m2,
            opening_ratio: seed.wwr,
            opaque_u_value: wall_u_value,
            shgc: GLAZING_SHGC,
            conduction_w_m2: face_report.wall_conduction_w_m2
                + face_report.fenestration_conduction_w_m2,
            solar_w_m2: face_report.solar_w_m2,
            heat_gain_w_m2: face_report.total_ottv_w_m2,
            is_peak: seed.is_peak,
            origin: seed.origin,
            size: seed.size,
        });

        full_envelope.walls.push(wall);
        full_envelope.glazing.push(glazing);
    }

    let roof_gross_area = BUILDING_X_SPAN_M * BUILDING_Y_SPAN_M;
    let roof_srr = 0.10;
    let skylight_area = roof_gross_area * roof_srr;
    let opaque_roof_area = roof_gross_area - skylight_area;

    let mut roof_elem = RoofElement::flat("Roof Assembly", roof_assembly, opaque_roof_area, 0.35)?;
    roof_elem.thermal_mass = Some(ThermalMass::Heavyweight);
    let skylight_elem =
        GlazingElement::skylight("Roof Daylight Skylight", glazing_assembly, skylight_area)?;

    let mut roof_only_env = ZoneEnvelope::new();
    roof_only_env.roofs.push(roof_elem.clone());
    roof_only_env.glazing.push(skylight_elem.clone());
    let rttv_report = evaluate_rttv(&roof_only_env, &ottv_config)?;

    surfaces.push(ThermalSurfaceSpec {
        id: "roof",
        label: "Roof Assembly",
        short_tag: "RF",
        azimuth_label: "0° Horiz",
        orientation: ThermalOrientation::Roof,
        gross_area_m2: roof_gross_area,
        opening_ratio: roof_srr,
        opaque_u_value: roof_u_value,
        shgc: GLAZING_SHGC,
        conduction_w_m2: rttv_report.roof_conduction_w_m2 + rttv_report.skylight_conduction_w_m2,
        solar_w_m2: rttv_report.solar_w_m2,
        heat_gain_w_m2: rttv_report.total_rttv_w_m2,
        is_peak: false,
        origin: [-0.32, -0.32, 11.04],
        size: [18.64, 12.64, 0.08],
    });

    full_envelope.roofs.push(roof_elem);
    full_envelope.glazing.push(skylight_elem);
    full_envelope.floors.push(FloorElement::slab_on_grade(
        "Level 01 Ground Slab",
        roof_gross_area,
        2.0 * (BUILDING_X_SPAN_M + BUILDING_Y_SPAN_M),
        0.90,
        Some(26.0),
    )?);

    let ottv_report = evaluate_ottv(&full_envelope, &ottv_config)?;

    // Office daytime diversity schedule (08:00-18:00 occupied).
    let office_schedule: [f64; 24] = [
        0.05, 0.05, 0.05, 0.05, 0.05, 0.05, 0.15, 0.45, 0.85, 0.95, 0.95, 0.90, 0.85, 0.95, 0.95,
        0.95, 0.90, 0.75, 0.40, 0.15, 0.10, 0.05, 0.05, 0.05,
    ];
    let internal_load = InternalLoad {
        occupants: 48.0,
        sensible_per_person_w: 75.0,
        latent_per_person_w: 55.0,
        occupancy_schedule: office_schedule,
        lighting_w: 6_480.0,
        lighting_schedule: office_schedule,
        equipment_w: 7_776.0,
        equipment_latent_w: 0.0,
        equipment_schedule: office_schedule,
    };

    let climate = ClimateDesignPack::tropical_humid_sample();
    let conditioned_floor_area = 3.0 * roof_gross_area;
    let mut zone = ThermalZone::new(
        "Meridian Office (3-Storey)",
        full_envelope,
        conditioned_floor_area,
        climate.indoor_cooling_db_c,
        climate.indoor_cooling_rh,
        20.0,
        internal_load,
        0.48,
        0.06,
    )?;
    zone.ventilation_schedule = office_schedule;

    let mut rts_config = RtsConfig::from_climate_pack(&climate, 101.6869, 172, 8.5)?;
    rts_config.wall_cts = ConductionTimeSeries::Mediumweight;
    rts_config.roof_cts = ConductionTimeSeries::Heavyweight;
    rts_config.non_solar_rtf = RadiantTimeFactors::NonSolarMediumweight;
    rts_config.solar_rtf = RadiantTimeFactors::SolarMediumweight;

    let rts_summary = solve_rts(&zone, &rts_config)?;
    let peak_cooling_kw = rts_summary.peak_total_w * 1.0e-3;
    let overall_ottv_w_m2 = ottv_report.total_ottv_w_m2;
    let overall_rttv_w_m2 = rttv_report.total_rttv_w_m2;
    let overall_wwr = ottv_report.wwr;
    let code_compliant = ottv_report.passed;

    Ok(ThermalEnvelopeReport {
        ottv_report,
        rttv_report,
        peak_cooling_hour: rts_summary.peak_hour,
        rts_summary,
        overall_ottv_w_m2,
        max_ottv_w_m2: ottv_config.max_ottv,
        overall_rttv_w_m2,
        max_rttv_w_m2: ottv_config.max_rttv,
        peak_cooling_kw,
        glazing_shgc: GLAZING_SHGC,
        wall_u_value,
        roof_u_value,
        overall_wwr,
        code_compliant,
        surfaces,
    })
}

/// Maps a facade or roof heat gain in `W/m²` (`15..=60`) onto the continuous thermal color ramp.
#[must_use]
pub fn thermal_heat_gain_color(heat_gain_w_m2: f64, theme: ThemeMode) -> [f32; 3] {
    let t = ((heat_gain_w_m2 - THERMAL_SCALE_MIN_W_M2)
        / (THERMAL_SCALE_MAX_W_M2 - THERMAL_SCALE_MIN_W_M2))
        .clamp(0.0, 1.0) as f32;

    // 5-stop continuous ramp matching legend:
    // 15 (cool emerald-teal) -> 24 (cool blue) -> 34 (leaf green) -> 44 (amber) -> 60 (orange-red).
    let (stops, cols): ([f32; 5], [[f32; 3]; 5]) = match theme {
        ThemeMode::Dark => (
            [0.00, 0.20, 0.42, 0.65, 1.00],
            [
                [0.060, 0.720, 0.500], // 15 W/m² cool emerald-teal
                [0.060, 0.600, 0.940], // 24 W/m² cool teal/blue
                [0.340, 0.840, 0.220], // 34 W/m² crisp leaf green
                [0.980, 0.640, 0.060], // 44 W/m² warm amber
                [0.960, 0.240, 0.140], // 60 W/m² orange-red
            ],
        ),
        ThemeMode::Light => (
            [0.00, 0.20, 0.42, 0.65, 1.00],
            [
                [0.040, 0.600, 0.420],
                [0.035, 0.500, 0.840],
                [0.240, 0.720, 0.140],
                [0.900, 0.520, 0.030],
                [0.880, 0.180, 0.100],
            ],
        ),
    };

    for idx in 0..4 {
        if t <= stops[idx + 1] {
            let local_t = ((t - stops[idx]) / (stops[idx + 1] - stops[idx])).clamp(0.0, 1.0);
            return [
                cols[idx][0] + (cols[idx + 1][0] - cols[idx][0]) * local_t,
                cols[idx][1] + (cols[idx + 1][1] - cols[idx][1]) * local_t,
                cols[idx][2] + (cols[idx + 1][2] - cols[idx][2]) * local_t,
            ];
        }
    }
    cols[4]
}

#[cfg(test)]
mod tests {
    use super::{
        THERMAL_SCALE_MAX_W_M2, THERMAL_SCALE_MIN_W_M2, ThermalOrientation,
        build_meridian_thermal_envelope, meridian_thermal_envelope, thermal_heat_gain_color,
    };
    use crate::error::AppError;
    use crate::state::ThemeMode;

    #[test]
    fn meridian_thermal_envelope_satisfies_ottv_rttv_and_rts_bounds() -> Result<(), AppError> {
        let report = build_meridian_thermal_envelope()?;
        assert_eq!(report.surfaces.len(), 5);
        assert!(report.code_compliant);
        assert!(report.ottv_report.passed_ottv);
        assert!(report.rttv_report.passed);
        assert!(report.overall_ottv_w_m2 > 25.0 && report.overall_ottv_w_m2 <= 50.0);
        assert!(report.overall_rttv_w_m2 > 10.0 && report.overall_rttv_w_m2 <= 25.0);
        assert!((report.wall_u_value - 0.85).abs() < 0.02);
        assert!((report.roof_u_value - 0.35).abs() < 0.02);
        assert!((report.glazing_shgc - 0.28).abs() < 1.0e-9);
        assert!(report.overall_wwr >= 0.32 && report.overall_wwr <= 0.42);
        assert!(report.peak_cooling_kw > 20.0 && report.peak_cooling_kw < 250.0);

        let by_dir = |o: ThermalOrientation| {
            report
                .surfaces
                .iter()
                .find(|s| s.orientation == o)
                .ok_or_else(|| AppError::InvalidInput(format!("missing orientation {o:?}")))
        };

        let north = by_dir(ThermalOrientation::North)?;
        let south = by_dir(ThermalOrientation::South)?;
        let east = by_dir(ThermalOrientation::East)?;
        let west = by_dir(ThermalOrientation::West)?;
        let roof = by_dir(ThermalOrientation::Roof)?;

        assert!((north.heat_gain_w_m2 - 24.0).abs() < 2.0);
        assert!((south.heat_gain_w_m2 - 34.0).abs() < 2.0);
        assert!((east.heat_gain_w_m2 - 44.0).abs() < 2.0);
        assert!((west.heat_gain_w_m2 - 54.0).abs() < 2.0);
        assert!((roof.heat_gain_w_m2 - 18.0).abs() < 2.0);
        assert!(west.is_peak);
        assert!(west.heat_gain_w_m2 > east.heat_gain_w_m2);
        assert!(east.heat_gain_w_m2 > south.heat_gain_w_m2);
        assert!(south.heat_gain_w_m2 > north.heat_gain_w_m2);

        let cached = meridian_thermal_envelope()?;
        assert!((cached.overall_ottv_w_m2 - report.overall_ottv_w_m2).abs() < 1.0e-9);
        Ok(())
    }

    #[test]
    fn thermal_color_ramp_separates_cool_north_from_peak_west() {
        let cool = thermal_heat_gain_color(THERMAL_SCALE_MIN_W_M2, ThemeMode::Dark);
        let north = thermal_heat_gain_color(24.9, ThemeMode::Dark);
        let west = thermal_heat_gain_color(53.8, ThemeMode::Dark);
        let hot = thermal_heat_gain_color(THERMAL_SCALE_MAX_W_M2, ThemeMode::Light);

        assert!(north[2] > north[0], "North should read cool blue/teal");
        assert!(west[0] > west[2], "West peak should read warm orange-red");
        assert!(cool[1] > 0.5);
        assert!(hot[0] > hot[2]);
    }
}
