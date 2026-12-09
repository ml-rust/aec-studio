//! End-to-end multiphysics audit bridge (`aecr-pig` + `mepr`) covering seismic response-spectrum,
//! plastic-hinge pushover with N2 performance point, shallow and pile group foundations,
//! ISO 52016-1 8760-hour annual energy, Perez-sky daylight autonomy (`sDA` / `ASE`), and
//! ISO 3382-1/2 room acoustics with IEC 60268-16 Speech Transmission Index (`STI`).

use aecr_pig::physics::schema::{
    AcousticSurfaceSpec, DesignSpectrumSpec, ModalCombinationRuleSpec, PushoverHingeSpec,
    PushoverLateralLoadSpec, StructuralMaterialSpec, StructuralSectionSpec,
};
use aecr_pig::physics::{PigPhysicsSpec, Tier2Config, Tier2Report, verify_snapshot_tier2_cpu};
use aecr_pig::{
    ActorId, Command, CommandBus, ContentHash, ElementGuid, NodeId, NodeKind, NodePayload, PigNode,
};
use mepr::acoustics::SurfaceAxis;
use mepr::thermal::{
    GlazingAssembly, GlazingElement, InternalLoad, MaterialLayer, OpaqueAssembly, OpaqueWall,
    SurfaceFilm, ThermalZone, ZoneEnvelope,
};

/// Consolidated multiphysics audit summary across seismic, pushover, geotechnical foundations,
/// ISO 52016-1 annual energy, Perez daylight autonomy, and ISO 3382 room acoustics.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiphysicsAuditReport {
    /// Peak combined seismic response-spectrum base shear magnitude in kN.
    pub seismic_base_shear_kn: f64,
    /// Minimum cumulative seismic effective modal mass participation ratio along excitation axis.
    pub seismic_effective_mass_ratio: f64,
    /// Peak resisting base shear reached during nonlinear pushover analysis in kN.
    pub pushover_peak_base_shear_kn: f64,
    /// Equivalent SDOF displacement ductility demand `mu` at the N2 performance point.
    pub pushover_ductility_demand: f64,
    /// Maximum governing utilization ratio across checked shallow and pile foundations.
    pub max_foundation_utilization: f64,
    /// Number of shallow footing and pile group foundations checked.
    pub foundations_checked: usize,
    /// Total annual sensible heating energy demand from ISO 52016-1 in `kWh`.
    pub annual_heating_kwh: f64,
    /// Total annual sensible cooling energy demand from ISO 52016-1 in `kWh`.
    pub annual_cooling_kwh: f64,
    /// Peak hourly sensible heating load from ISO 52016-1 in `kW`.
    pub peak_annual_heating_kw: f64,
    /// Peak hourly sensible cooling load from ISO 52016-1 in `kW`.
    pub peak_annual_cooling_kw: f64,
    /// Minimum Spatial Daylight Autonomy (`sDA`) across evaluated daylight zones in percent.
    pub daylight_sda_percent: f64,
    /// Maximum Annual Sunlight Exposure (`ASE`) across evaluated daylight zones in percent.
    pub daylight_ase_percent: f64,
    /// Number of ISO 3382 acoustic rooms evaluated.
    pub rooms_checked: usize,
    /// Maximum mid-frequency reverberation time (`RT60`, 500/1000 Hz Eyring mean) in seconds.
    pub mid_freq_rt60_s: f64,
    /// Minimum IEC 60268-16 Speech Transmission Index (`STI`) across evaluated rooms (`0.0..=1.0`).
    pub min_sti: f64,
    /// Total diagnostics emitted across all active Tier 2 disciplines.
    pub diagnostics_count: usize,
    /// `true` when no Tier 2 discipline reported an error diagnostic.
    pub passed: bool,
}

impl MultiphysicsAuditReport {
    /// Formats a concise one-line engineering summary for status bars and command output.
    #[must_use]
    pub fn summary_line(&self) -> String {
        let verdict = if self.passed { "PASS" } else { "FAIL" };
        format!(
            "Multiphysics ({verdict}): Vb={:.1} kN (meff={:.0}%) · Pushover={:.1} kN (μ={:.2}) · Fdn={:.2} ({}) · Heat={:.0} kWh / Cool={:.0} kWh · sDA={:.0}% / ASE={:.0}% · RT60={:.2} s / STI={:.2}",
            self.seismic_base_shear_kn,
            self.seismic_effective_mass_ratio * 100.0,
            self.pushover_peak_base_shear_kn,
            self.pushover_ductility_demand,
            self.max_foundation_utilization,
            self.foundations_checked,
            self.annual_heating_kwh,
            self.annual_cooling_kwh,
            self.daylight_sda_percent,
            self.daylight_ase_percent,
            self.mid_freq_rt60_s,
            self.min_sti,
        )
    }
}

/// Extracts a [`MultiphysicsAuditReport`] from a live [`Tier2Report`] when the evaluated snapshot
/// contains at least one active multiphysics specification (seismic response spectrum, pushover,
/// shallow/pile foundation, ISO 52016-1 annual thermal, Perez daylight zone, or ISO 3382 room
/// acoustics).
#[must_use]
pub fn summarize_from_tier2(report: &Tier2Report) -> Option<MultiphysicsAuditReport> {
    let structural = report.structural_summary;
    let thermal = report.mep_thermal_summary;
    let acoustics = report.mep_acoustics_summary;

    let has_structural_mp = structural.is_some_and(|s| {
        s.seismic_base_shear_kn.is_some()
            || s.pushover_peak_base_shear_kn.is_some()
            || s.foundations_checked > 0
    });
    let has_thermal_mp =
        thermal.is_some_and(|t| t.annual_heating_kwh.is_some() || t.daylight_sda_percent.is_some());
    let has_acoustics_mp = acoustics.is_some_and(|a| a.rooms_checked > 0);

    if !has_structural_mp && !has_thermal_mp && !has_acoustics_mp {
        return None;
    }

    Some(MultiphysicsAuditReport {
        seismic_base_shear_kn: structural
            .and_then(|s| s.seismic_base_shear_kn)
            .unwrap_or(0.0),
        seismic_effective_mass_ratio: structural
            .and_then(|s| s.seismic_effective_mass_ratio)
            .unwrap_or(0.0),
        pushover_peak_base_shear_kn: structural
            .and_then(|s| s.pushover_peak_base_shear_kn)
            .unwrap_or(0.0),
        pushover_ductility_demand: structural
            .and_then(|s| s.pushover_ductility_demand)
            .unwrap_or(0.0),
        max_foundation_utilization: structural
            .and_then(|s| s.max_foundation_utilization)
            .unwrap_or(0.0),
        foundations_checked: structural.map_or(0, |s| s.foundations_checked),
        annual_heating_kwh: thermal.and_then(|t| t.annual_heating_kwh).unwrap_or(0.0),
        annual_cooling_kwh: thermal.and_then(|t| t.annual_cooling_kwh).unwrap_or(0.0),
        peak_annual_heating_kw: thermal
            .and_then(|t| t.peak_annual_heating_kw)
            .unwrap_or(0.0),
        peak_annual_cooling_kw: thermal
            .and_then(|t| t.peak_annual_cooling_kw)
            .unwrap_or(0.0),
        daylight_sda_percent: thermal.and_then(|t| t.daylight_sda_percent).unwrap_or(0.0),
        daylight_ase_percent: thermal.and_then(|t| t.daylight_ase_percent).unwrap_or(0.0),
        rooms_checked: acoustics.map_or(0, |a| a.rooms_checked),
        mid_freq_rt60_s: acoustics.map_or(0.0, |a| a.max_mid_freq_rt60_s),
        min_sti: acoustics.map_or(0.0, |a| a.min_sti),
        diagnostics_count: report.all_diagnostics().len(),
        passed: report.is_passed(),
    })
}

fn spec_node(
    id: u64,
    name: &str,
    kind: NodeKind,
    inputs: Vec<NodeId>,
    spec: &PigPhysicsSpec,
) -> Result<PigNode, String> {
    let payload = spec
        .to_payload()
        .map_err(|err| format!("failed to serialize physics spec '{name}': {err}"))?;
    Ok(PigNode {
        id: NodeId(id),
        guid: ElementGuid::from_seed(format!("studio-mp-{id}-{name}").as_bytes()),
        name: name.to_owned(),
        kind,
        inputs,
        anchors: Vec::new(),
        payload,
        content_hash: ContentHash::ZERO,
    })
}

fn structural_node(
    id: u64,
    name: &str,
    coords_m: [f64; 3],
    fixed: bool,
    lumped_mass_kg: [f64; 6],
) -> PigNode {
    let payload = NodePayload::CustomJson(serde_json::json!({
        "pig_domain": "structural_node",
        "coords_m": coords_m,
        "restraint": {
            "ux": fixed,
            "uy": fixed,
            "uz": fixed,
            "rx": fixed,
            "ry": fixed,
            "rz": fixed,
        },
        "lumped_mass_kg": lumped_mass_kg,
    }));
    PigNode {
        id: NodeId(id),
        guid: ElementGuid::from_seed(format!("studio-mp-{id}-{name}").as_bytes()),
        name: name.to_owned(),
        kind: NodeKind::Datum,
        inputs: Vec::new(),
        anchors: Vec::new(),
        payload,
        content_hash: ContentHash::ZERO,
    }
}

fn build_reference_thermal_zone() -> Result<ThermalZone, String> {
    let wall_asm = OpaqueAssembly::new(
        "InsulatedWall",
        vec![
            MaterialLayer::new("Siding", 0.012, 0.14, 530.0, 900.0)
                .map_err(|e| format!("wall layer error: {e}"))?,
            MaterialLayer::new("Fiberglass", 0.066, 0.04, 12.0, 840.0)
                .map_err(|e| format!("wall layer error: {e}"))?,
            MaterialLayer::new("Plasterboard", 0.012, 0.16, 950.0, 840.0)
                .map_err(|e| format!("wall layer error: {e}"))?,
        ],
        SurfaceFilm::ashrae_wall_summer(),
    )
    .map_err(|e| format!("opaque assembly error: {e}"))?;

    let glazing_asm = GlazingAssembly::from_shgc("DoubleClear", 3.0, 0.789, 0.70)
        .map_err(|e| format!("glazing assembly error: {e}"))?;

    let mut envelope = ZoneEnvelope::new();
    envelope.walls.push(
        OpaqueWall::vertical("SouthWall", wall_asm.clone(), 10.6, 180.0, 0.6)
            .map_err(|e| format!("south wall error: {e}"))?,
    );
    envelope.walls.push(
        OpaqueWall::vertical("NorthWall", wall_asm.clone(), 21.6, 0.0, 0.6)
            .map_err(|e| format!("north wall error: {e}"))?,
    );
    envelope.walls.push(
        OpaqueWall::vertical("EastWall", wall_asm.clone(), 16.2, 90.0, 0.6)
            .map_err(|e| format!("east wall error: {e}"))?,
    );
    envelope.walls.push(
        OpaqueWall::vertical("WestWall", wall_asm, 16.2, 270.0, 0.6)
            .map_err(|e| format!("west wall error: {e}"))?,
    );
    envelope.glazing.push(
        GlazingElement::window("SouthWindow", glazing_asm, 11.0, 180.0)
            .map_err(|e| format!("south window error: {e}"))?,
    );

    let internal = InternalLoad {
        occupants: 0.0,
        lighting_w: 0.0,
        equipment_w: 200.0,
        ..InternalLoad::default()
    };

    ThermalZone::new(
        "ReferenceOfficeZone",
        envelope,
        48.0,
        24.0,
        0.50,
        20.0,
        internal,
        0.018,
        0.0,
    )
    .map_err(|e| format!("thermal zone error: {e}"))
}

/// Executes the full Tier 2 multiphysics verification suite end-to-end via
/// [`verify_snapshot_tier2_cpu`] on a reference `PigGraph` snapshot containing all seven
/// multiphysics specifications:
/// - `StructuralResponseSpectrum` (Eurocode 8 CQC modal response spectrum)
/// - `StructuralPushover` (plastic-hinge pushover with N2 performance point)
/// - `StructuralShallowFoundation` (isolated square footing bearing/sliding/punching)
/// - `StructuralPileFoundation` (rigid-cap 4-pile group)
/// - `MepAnnualThermalConfig` (ISO 52016-1 8760-hour hourly energy simulation)
/// - `MepDaylightZone` (Perez-sky `sDA` / `ASE` daylight autonomy)
/// - `MepAcousticRoom` (ISO 3382 reverberation time and IEC 60268-16 `STI`)
pub fn run_multiphysics_suite() -> Result<MultiphysicsAuditReport, String> {
    let col_sec = StructuralSectionSpec::ISection {
        depth_m: 0.30,
        flange_width_m: 0.30,
        flange_thick_m: 0.019,
        web_thick_m: 0.011,
    };
    let beam_sec = StructuralSectionSpec::ISection {
        depth_m: 0.36,
        flange_width_m: 0.17,
        flange_thick_m: 0.013,
        web_thick_m: 0.008,
    };

    let zone = build_reference_thermal_zone()?;

    let treated_surfaces = vec![
        AcousticSurfaceSpec {
            name: "AcousticCeiling".to_owned(),
            area_m2: 80.0,
            absorption_alpha: [0.55, 0.70, 0.85, 0.90, 0.90, 0.85],
            axis: SurfaceAxis::Z,
        },
        AcousticSurfaceSpec {
            name: "CarpetFloor".to_owned(),
            area_m2: 80.0,
            absorption_alpha: [0.10, 0.15, 0.25, 0.35, 0.45, 0.50],
            axis: SurfaceAxis::Z,
        },
        AcousticSurfaceSpec {
            name: "EastWestWalls".to_owned(),
            area_m2: 48.0,
            absorption_alpha: [0.15, 0.20, 0.25, 0.30, 0.30, 0.25],
            axis: SurfaceAxis::X,
        },
        AcousticSurfaceSpec {
            name: "NorthSouthWalls".to_owned(),
            area_m2: 60.0,
            absorption_alpha: [0.15, 0.20, 0.25, 0.30, 0.30, 0.25],
            axis: SurfaceAxis::Y,
        },
    ];

    let nodes = vec![
        structural_node(1, "BaseLeft", [0.0, 0.0, 0.0], true, [0.0; 6]),
        structural_node(2, "BaseRight", [6.0, 0.0, 0.0], true, [0.0; 6]),
        structural_node(
            3,
            "RoofLeft",
            [0.0, 0.0, 4.0],
            false,
            [25_000.0, 25_000.0, 25_000.0, 0.0, 0.0, 0.0],
        ),
        structural_node(
            4,
            "RoofRight",
            [6.0, 0.0, 4.0],
            false,
            [25_000.0, 25_000.0, 25_000.0, 0.0, 0.0, 0.0],
        ),
        spec_node(
            5,
            "ColLeft",
            NodeKind::Assembly,
            vec![NodeId(1), NodeId(3)],
            &PigPhysicsSpec::StructuralColumn {
                start_node: NodeId(1),
                end_node: NodeId(3),
                material: StructuralMaterialSpec::SteelS355,
                section: col_sec.clone(),
                member_design: None,
                ref_vector: None,
                timoshenko: false,
                story_drift_limit_ratio: None,
            },
        )?,
        spec_node(
            6,
            "ColRight",
            NodeKind::Assembly,
            vec![NodeId(2), NodeId(4)],
            &PigPhysicsSpec::StructuralColumn {
                start_node: NodeId(2),
                end_node: NodeId(4),
                material: StructuralMaterialSpec::SteelS355,
                section: col_sec,
                member_design: None,
                ref_vector: None,
                timoshenko: false,
                story_drift_limit_ratio: None,
            },
        )?,
        spec_node(
            7,
            "RoofBeam",
            NodeKind::Assembly,
            vec![NodeId(3), NodeId(4)],
            &PigPhysicsSpec::StructuralBeam {
                start_node: NodeId(3),
                end_node: NodeId(4),
                material: StructuralMaterialSpec::SteelS355,
                section: beam_sec,
                member_design: None,
                ref_vector: None,
                timoshenko: false,
            },
        )?,
        spec_node(
            10,
            "EC8Spectrum",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::StructuralResponseSpectrum {
                spectrum: DesignSpectrumSpec::Eurocode8 {
                    ag_m_s2: 2.5,
                    soil_s: 1.2,
                    tb_s: 0.15,
                    tc_s: 0.50,
                    td_s: 2.00,
                    behavior_q: 1.0,
                    importance_gamma_i: 1.0,
                },
                direction: [1.0, 0.0, 0.0],
                combination: ModalCombinationRuleSpec::Cqc {
                    damping_ratio: 0.05,
                },
                max_base_shear_kn: Some(500.0),
                min_effective_mass_ratio: Some(0.50),
            },
        )?,
        spec_node(
            11,
            "PushoverX",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::StructuralPushover {
                control_node_key: "RoofLeft".to_owned(),
                control_dof: 0,
                target_displacement_m: 0.12,
                initial_steps: 12,
                lateral_loads: vec![
                    PushoverLateralLoadSpec {
                        node_key: "RoofLeft".to_owned(),
                        fx_n: 50_000.0,
                        fy_n: 0.0,
                        fz_n: 0.0,
                    },
                    PushoverLateralLoadSpec {
                        node_key: "RoofRight".to_owned(),
                        fx_n: 50_000.0,
                        fy_n: 0.0,
                        fz_n: 0.0,
                    },
                ],
                hinges: vec![
                    PushoverHingeSpec {
                        member_key: "ColLeft".to_owned(),
                        yield_moment_n_m: 150_000.0,
                        post_yield_hardening_alpha: 0.05,
                        ultimate_rotation_rad: 0.04,
                    },
                    PushoverHingeSpec {
                        member_key: "ColRight".to_owned(),
                        yield_moment_n_m: 150_000.0,
                        post_yield_hardening_alpha: 0.05,
                        ultimate_rotation_rad: 0.04,
                    },
                ],
                max_ductility_demand: Some(10.0),
            },
        )?,
        spec_node(
            12,
            "PadFooting1",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::StructuralShallowFoundation {
                width_bx_m: 2.5,
                length_ly_m: 2.5,
                thickness_h_m: 0.65,
                embedment_d_m: 1.5,
                column_cx_m: 0.45,
                column_cy_m: 0.45,
                effective_depth_d_m: 0.56,
                cohesion_kpa: 10.0,
                friction_angle_deg: 32.0,
                unit_weight_kn_m3: 19.0,
                base_friction_coeff: 0.45,
                bearing_safety_factor: 3.0,
                axial_n_kn: 800.0,
                shear_vx_kn: 40.0,
                shear_vy_kn: 20.0,
                moment_mx_knm: 30.0,
                moment_my_knm: 40.0,
                fck_mpa: 30.0,
                code_pack_id: Some("eurocode-generic".to_owned()),
            },
        )?,
        spec_node(
            13,
            "PileCap1",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::StructuralPileFoundation {
                piles: vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]],
                axial_capacity_kn: 1200.0,
                tension_capacity_kn: 300.0,
                lateral_capacity_kn: 150.0,
                pile_axial_stiffness_kn_m: 100_000.0,
                group_efficiency: 0.90,
                axial_n_kn: 2400.0,
                shear_vx_kn: 120.0,
                shear_vy_kn: 60.0,
                moment_mx_knm: 150.0,
                moment_my_knm: 200.0,
            },
        )?,
        spec_node(
            20,
            "ThermalZone1",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::MepThermalZone {
                zone: Box::new(zone),
                climate_node: None,
                max_cooling_load_w: None,
                max_heating_load_w: None,
                check_ottv: false,
            },
        )?,
        spec_node(
            21,
            "AnnualEnergyCfg",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::MepAnnualThermalConfig {
                heating_setpoint_c: 20.0,
                cooling_setpoint_c: 27.0,
                warmup_days: 7,
                ground_temp_c: 10.0,
                epw_content: None,
                tmy3_content: None,
                max_annual_heating_kwh: Some(25_000.0),
                max_annual_cooling_kwh: Some(25_000.0),
            },
        )?,
        spec_node(
            22,
            "DaylightZone1",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::MepDaylightZone {
                room_dims_m: [8.0, 6.0, 2.7],
                sensors: vec![
                    [2.0, 1.5, 0.8],
                    [4.0, 1.5, 0.8],
                    [6.0, 1.5, 0.8],
                    [2.0, 4.5, 0.8],
                    [4.0, 4.5, 0.8],
                    [6.0, 4.5, 0.8],
                ],
                occupied_start_hour: 8,
                occupied_end_hour: 18,
                min_sda_percent: Some(50.0),
                max_ase_percent: Some(100.0),
            },
        )?,
        spec_node(
            30,
            "ClassroomTreated",
            NodeKind::Parameter,
            Vec::new(),
            &PigPhysicsSpec::MepAcousticRoom {
                volume_m3: 240.0,
                surfaces: treated_surfaces,
                air_absorption_m: [0.0, 0.0, 0.0, 0.001, 0.002, 0.006],
                background_noise_db: [35.0, 33.0, 30.0, 28.0, 26.0, 25.0],
                source_power_db: [68.0, 72.0, 75.0, 72.0, 68.0, 62.0],
                listener_distance_m: 4.0,
                max_rt60_s: Some(0.60),
                min_sti: Some(0.60),
            },
        )?,
    ];

    let mut bus = CommandBus::new();
    let cmds: Vec<Command> = nodes
        .into_iter()
        .map(|node| Command::UpsertNode { node })
        .collect();
    bus.apply_batch(ActorId::new("multiphysics-suite"), 1_000, cmds)
        .map_err(|err| format!("failed to build multiphysics snapshot: {err}"))?;
    let snapshot = bus.snapshot();

    let config = Tier2Config {
        structural_modal_modes: 6,
        ..Tier2Config::default()
    };
    let tier2 = verify_snapshot_tier2_cpu(&snapshot, &config)
        .map_err(|err| format!("Tier 2 multiphysics verification failed: {err}"))?;

    let structural = tier2
        .structural_summary
        .ok_or_else(|| "missing structural summary in multiphysics suite".to_owned())?;
    let thermal = tier2
        .mep_thermal_summary
        .ok_or_else(|| "missing MEP thermal summary in multiphysics suite".to_owned())?;
    let acoustics = tier2
        .mep_acoustics_summary
        .ok_or_else(|| "missing MEP acoustics summary in multiphysics suite".to_owned())?;

    Ok(MultiphysicsAuditReport {
        seismic_base_shear_kn: structural
            .seismic_base_shear_kn
            .ok_or_else(|| "missing seismic base shear".to_owned())?,
        seismic_effective_mass_ratio: structural
            .seismic_effective_mass_ratio
            .ok_or_else(|| "missing seismic effective mass ratio".to_owned())?,
        pushover_peak_base_shear_kn: structural
            .pushover_peak_base_shear_kn
            .ok_or_else(|| "missing pushover peak base shear".to_owned())?,
        pushover_ductility_demand: structural
            .pushover_ductility_demand
            .ok_or_else(|| "missing pushover ductility demand".to_owned())?,
        max_foundation_utilization: structural
            .max_foundation_utilization
            .ok_or_else(|| "missing max foundation utilization".to_owned())?,
        foundations_checked: structural.foundations_checked,
        annual_heating_kwh: thermal
            .annual_heating_kwh
            .ok_or_else(|| "missing ISO 52016-1 annual heating kWh".to_owned())?,
        annual_cooling_kwh: thermal
            .annual_cooling_kwh
            .ok_or_else(|| "missing ISO 52016-1 annual cooling kWh".to_owned())?,
        peak_annual_heating_kw: thermal
            .peak_annual_heating_kw
            .ok_or_else(|| "missing ISO 52016-1 peak heating kW".to_owned())?,
        peak_annual_cooling_kw: thermal
            .peak_annual_cooling_kw
            .ok_or_else(|| "missing ISO 52016-1 peak cooling kW".to_owned())?,
        daylight_sda_percent: thermal
            .daylight_sda_percent
            .ok_or_else(|| "missing Perez daylight sDA percent".to_owned())?,
        daylight_ase_percent: thermal
            .daylight_ase_percent
            .ok_or_else(|| "missing Perez daylight ASE percent".to_owned())?,
        rooms_checked: acoustics.rooms_checked,
        mid_freq_rt60_s: acoustics.max_mid_freq_rt60_s,
        min_sti: acoustics.min_sti,
        diagnostics_count: tier2.all_diagnostics().len(),
        passed: tier2.is_passed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn multiphysics_suite_returns_finite_physically_valid_metrics() -> TestResult {
        let report = run_multiphysics_suite().map_err(std::io::Error::other)?;
        assert!(
            report.seismic_base_shear_kn.is_finite() && report.seismic_base_shear_kn > 10.0,
            "unexpected seismic base shear: {}",
            report.seismic_base_shear_kn
        );
        assert!(
            report.seismic_effective_mass_ratio.is_finite()
                && report.seismic_effective_mass_ratio >= 0.50
                && report.seismic_effective_mass_ratio <= 1.0001
        );
        assert!(
            report.pushover_peak_base_shear_kn.is_finite()
                && report.pushover_peak_base_shear_kn > 50.0
        );
        assert!(
            report.pushover_ductility_demand.is_finite() && report.pushover_ductility_demand > 0.0
        );
        assert_eq!(report.foundations_checked, 2);
        assert!(
            report.max_foundation_utilization.is_finite()
                && report.max_foundation_utilization > 0.0
                && report.max_foundation_utilization <= 1.0
        );
        assert!(
            report.annual_heating_kwh.is_finite()
                && report.annual_heating_kwh > 500.0
                && report.annual_heating_kwh < 25_000.0
        );
        assert!(
            report.annual_cooling_kwh.is_finite()
                && report.annual_cooling_kwh > 500.0
                && report.annual_cooling_kwh < 25_000.0
        );
        assert!(report.peak_annual_heating_kw.is_finite() && report.peak_annual_heating_kw > 0.5);
        assert!(report.peak_annual_cooling_kw.is_finite() && report.peak_annual_cooling_kw > 0.5);
        assert!(
            report.daylight_sda_percent.is_finite()
                && (50.0..=100.0).contains(&report.daylight_sda_percent)
        );
        assert!(
            report.daylight_ase_percent.is_finite()
                && (0.0..=100.0).contains(&report.daylight_ase_percent)
        );
        assert_eq!(report.rooms_checked, 1);
        assert!(
            report.mid_freq_rt60_s.is_finite()
                && report.mid_freq_rt60_s > 0.1
                && report.mid_freq_rt60_s <= 0.60
        );
        assert!(report.min_sti.is_finite() && (0.60..=1.0).contains(&report.min_sti));
        assert!(report.passed);
        assert_eq!(report.diagnostics_count, 0);
        Ok(())
    }

    #[test]
    fn app_state_run_multiphysics_audit_preserves_demo_node_count() -> TestResult {
        let mut state = AppState::with_demo_scene()?;
        assert!(state.multiphysics_report.is_none());
        let initial_nodes = state.bus.graph().nodes().len();

        let report = state.run_multiphysics_audit()?;
        assert!(state.multiphysics_report.is_some());
        assert_eq!(state.bus.graph().nodes().len(), initial_nodes);
        assert!(report.seismic_base_shear_kn > 0.0);
        assert!(report.annual_heating_kwh > 0.0);
        assert!(report.rooms_checked >= 1);
        Ok(())
    }
}
