//! Multi-storey 3D electrical distribution equipment, cable trays, LED luminaires, Newton-Raphson
//! AC load flow, IEC 60909 short-circuit faults, and IEC 60617 Single-Line Diagram synthesis
//! backed by `electr 0.2`.

use std::sync::OnceLock;

use aecr_pig::physics::{
    FinalCircuitSpec, PanelSchedule, PhaseAssignment, balance_panel_phases, evaluate_panel_schedule,
};
use electr::core::{
    Branch, BranchId, BranchKind, Bus, BusId, BusKind, Complex64, Generator, GeneratorId, Load,
    LoadId, PowerNetwork,
};
use electr::fault::{FaultOptions, FaultResult, VoltageFactorMode, calculate_all_buses_3ph};
use electr::flow::{PowerFlowOptions, PowerFlowResult, solve_newton_raphson};
use electr::protect::{
    CableCatalog, CableSizingInput, ConductorMaterial, InstallationMethod, InsulationKind,
    size_cable,
};
use electr::{SldDiagramSpec, SldOptions, generate_sld_svg_with_flow};
use numr::dtype::DType;
use numr::runtime::Runtime;
use numr::runtime::cpu::{CpuDevice, CpuRuntime};

use crate::error::AppError;

/// Category of a 3D electrical distribution solid for color coding and shading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElectricalElementKind {
    /// Step-down dry-type/oil transformer (`TX-01 1000 kVA, 11 kV / 415 V`).
    Transformer,
    /// Main low-voltage switchboard (`MSB-01 1600 A, 50 kA`).
    Switchboard,
    /// Amber/gold switchgear mimic bars, breaker fascia, and busbar terminations.
    SwitchgearAccent,
    /// Copper-gold vertical rising busbar trunking (`BB-01 800 A`) and floor tap-offs.
    RisingBusbar,
    /// Wall-mounted floor sub-distribution board (`DB-L01`, `DB-L02`, `DB-L03`, `400 A MCCB`).
    DistributionBoard,
    /// Perforated amber/bronze ceiling cable tray (`300 × 60 mm`) and drops.
    CableTray,
    /// Crisp anodized aluminum frame bezel around `600 × 600 mm` LED panels.
    LedBezel,
    /// Warm-white glowing `600 × 600 mm` LED luminaire diffuser panel.
    LedPanel,
}

/// Rectangular 3D electrical equipment, busbar, cable tray, or luminaire solid in world meters.
#[derive(Debug, Clone, PartialEq)]
pub struct ElectricalBoxSegment {
    /// Human-readable engineering identifier.
    pub label: &'static str,
    /// Semantic electrical equipment category.
    pub kind: ElectricalElementKind,
    /// World `[x, y, z]` minimum corner in meters.
    pub origin: [f64; 3],
    /// World `[dx, dy, dz]` dimensions in meters.
    pub size: [f64; 3],
}

/// Per-bus solved Newton-Raphson voltage and IEC 60909 short-circuit fault telemetry.
#[derive(Debug, Clone, PartialEq)]
pub struct ElectricalBusTelemetry {
    /// Network bus identifier.
    pub bus_id: BusId,
    /// Human-readable bus label.
    pub name: &'static str,
    /// Nominal line-to-line base voltage in kV.
    pub base_kv: f64,
    /// Solved steady-state bus voltage magnitude in per-unit.
    pub v_mag_pu: f64,
    /// Solved line-to-line bus voltage in V.
    pub v_line_v: f64,
    /// Cumulative voltage drop from nominal `1.000 pu` in percent.
    pub v_drop_pct: f64,
    /// Diversified bus demand apparent power in kVA (`0` for transfer buses).
    pub load_kva: f64,
    /// Diversified bus demand active power in kW (`0` for transfer buses).
    pub load_kw: f64,
    /// IEC 60909 prospective 3-phase initial symmetrical fault current `I''_k3` in kA.
    pub ik3_ka: f64,
    /// IEC 60909 peak short-circuit current `i_p` in kA.
    pub ip_ka: f64,
    /// Installed switchgear breaking capacity in kA (`None` for HV utility slack).
    pub breaking_ka: Option<f64>,
}

/// Reconciled switchboard or feeder schedule row for the Right Inspector telemetry cards.
#[derive(Debug, Clone, PartialEq)]
pub struct ElectricalScheduleRow {
    /// Equipment or feeder tag (`TX-01`, `MSB-01`, `BB-01`, `DB-L01..L03`, `LTG-L02/L03`).
    pub tag: &'static str,
    /// Concise rating label (`"1000 kVA Dyn11"`, `"1600 A · 50 kA"`).
    pub rating_label: String,
    /// Secondary live calculation summary (`"407.7 V · 28.4 kA · PASS"`).
    pub metrics_label: String,
    /// Semantic element category used for legend swatch matching.
    pub kind: ElectricalElementKind,
    /// Whether this item satisfies IEC 60364 / IEC 60909 checks.
    pub passed: bool,
}

/// Complete reconciled `Meridian Office` 415 V / 240 V electrical distribution report backed by `electr`.
#[derive(Debug, Clone, PartialEq)]
pub struct ElectricalSystemReport {
    /// Underlying `electr` power network model.
    pub network: PowerNetwork,
    /// Converged Newton-Raphson AC power flow solution.
    pub power_flow: PowerFlowResult,
    /// IEC 60909 three-phase short-circuit fault solutions across all network buses.
    pub fault_results: Vec<FaultResult>,
    /// Deterministic layered IEC 60617 SLD specification annotated with power flow results.
    pub sld_spec: SldDiagramSpec,
    /// Self-contained IEC 60617 vector SLD SVG exported from `electr`.
    pub sld_svg: String,
    /// Color-coded 3D electrical equipment, busbar, tray, and LED luminaire solids.
    pub boxes: Vec<ElectricalBoxSegment>,
    /// Total connected load apparent power in kVA.
    pub connected_load_kva: f64,
    /// Total connected load active power in kW.
    pub connected_load_kw: f64,
    /// Total diversified demand load apparent power in kVA.
    pub demand_load_kva: f64,
    /// Total diversified demand load active power in kW.
    pub demand_load_kw: f64,
    /// Nominal design load power factor (`0.90`).
    pub power_factor: f64,
    /// Name of the LV bus exhibiting the lowest per-unit voltage (`DB-L03`).
    pub worst_bus_name: &'static str,
    /// Minimum LV steady-state bus voltage in per-unit.
    pub worst_bus_v_pu: f64,
    /// Minimum LV steady-state line-to-line voltage in V.
    pub worst_bus_v_v: f64,
    /// Maximum steady-state voltage drop `ΔV%` across LV distribution.
    pub worst_v_drop_pct: f64,
    /// IEC 60909 `I''_k3` at `MSB-01` in kA.
    pub msb_ik3_ka: f64,
    /// IEC 60909 peak fault current `i_p` at `MSB-01` in kA.
    pub msb_ip_ka: f64,
    /// Installed `MSB-01` short-circuit breaking capacity in kA (`50.0 kA`).
    pub msb_breaking_ka: f64,
    /// IEC 60909 `I''_k3` at `DB-L03` in kA.
    pub db_l03_ik3_ka: f64,
    /// IEC 60909 peak fault current `i_p` at `DB-L03` in kA.
    pub db_l03_ip_ka: f64,
    /// Exact count of `600 × 600 mm` LED panel luminaires across `L02` & `L03` (`8`).
    pub led_panel_count: usize,
    /// IEC 60364 sized lighting tray circuit cable code.
    pub lighting_cable_code: String,
    /// IEC 60364 voltage drop across the lighting tray sub-circuit in percent.
    pub lighting_v_drop_pct: f64,
    /// Ordered per-bus solved telemetry (`11 kV Incomer` -> `MSB-01` -> `BB-01` -> `DB-L01..L03`).
    pub buses: Vec<ElectricalBusTelemetry>,
    /// Reconciled switchboard & feeder schedule rows for Right Inspector display.
    pub schedule_rows: Vec<ElectricalScheduleRow>,
    /// Evaluated IEC 60364 final-circuit panel schedule & L1/L2/L3 phase balance for `DB-L02`.
    pub db_l02_panel_schedule: PanelSchedule,
    /// `true` when worst-case LV voltage drop satisfies IEC 60364 (`<= 3.0%`).
    pub voltage_drop_compliant: bool,
    /// `true` when `MSB-01` & `DB-L03` fault levels sit within switchgear breaking ratings.
    pub fault_breaking_compliant: bool,
    /// `true` when Newton-Raphson converged and all IEC 60364 / 60909 checks pass.
    pub code_compliant: bool,
}

const DESIGN_POWER_FACTOR: f64 = 0.90;
const DIVERSITY_FACTOR: f64 = 0.85;
const LV_BASE_KV: f64 = 0.415;
const MSB_BREAKING_CAPACITY_KA: f64 = 50.0;
const DB_BREAKING_CAPACITY_KA: f64 = 36.0;
const SYSTEM_BASE_MVA: f64 = 1.0;

static CACHED_ELECTRICAL_SYSTEM: OnceLock<Result<ElectricalSystemReport, String>> = OnceLock::new();

/// Returns a cached reconciled [`ElectricalSystemReport`] for `Meridian Office`.
pub fn meridian_electrical_system() -> Result<&'static ElectricalSystemReport, AppError> {
    CACHED_ELECTRICAL_SYSTEM
        .get_or_init(|| build_meridian_electrical_system().map_err(|err| err.to_string()))
        .as_ref()
        .map_err(|msg| AppError::InvalidInput(msg.clone()))
}

/// Builds and solves the `Meridian Office` 3-storey 415 V / 240 V 3-phase distribution network via
/// `electr` (`solve_newton_raphson`, `calculate_all_buses_3ph`, `size_cable`, and `SldDiagramSpec`).
pub fn build_meridian_electrical_system() -> Result<ElectricalSystemReport, AppError> {
    let mut net = PowerNetwork::new("Meridian Office 415V Distribution", SYSTEM_BASE_MVA, 50.0);

    let bus_hv = BusId(1);
    let bus_msb = BusId(2);
    let bus_bb = BusId(3);
    let bus_l01 = BusId(4);
    let bus_l02 = BusId(5);
    let bus_l03 = BusId(6);

    net.add_bus(Bus::new(bus_hv, "11 kV Incomer", BusKind::Slack, 11.0))?;
    net.add_bus(Bus::new(
        bus_msb,
        "MSB-01 (1600 A)",
        BusKind::Pq,
        LV_BASE_KV,
    ))?;
    net.add_bus(Bus::new(bus_bb, "BB-01 (800 A)", BusKind::Pq, LV_BASE_KV))?;
    net.add_bus(Bus::new(bus_l01, "DB-L01", BusKind::Pq, LV_BASE_KV))?;
    net.add_bus(Bus::new(bus_l02, "DB-L02", BusKind::Pq, LV_BASE_KV))?;
    net.add_bus(Bus::new(bus_l03, "DB-L03", BusKind::Pq, LV_BASE_KV))?;

    // 11 kV Utility Incomer (250 MVA short-circuit capacity -> j0.004 pu on 1.0 MVA base).
    net.add_generator(Generator {
        id: GeneratorId(1),
        bus: bus_hv,
        p_mw: 0.0,
        q_mvar: 0.0,
        q_min_mvar: -2.0,
        q_max_mvar: 2.0,
        v_set_pu: 1.0,
        xd_subtransient_pu: 1.0,
        x2_pu: 1.0,
        x0_pu: 1.0,
        s_rated_mva: 250.0,
    })?;

    // TX-01: 1000 kVA, 11 kV / 415 V, Uk = 5.0%, Dyn11 (1.0% copper loss, 4.899% reactance).
    let tx_r_pu = 0.010_f64;
    let tx_x_pu = (0.050_f64 * 0.050_f64 - tx_r_pu * tx_r_pu).sqrt();
    net.add_branch(Branch {
        id: BranchId(1),
        from: bus_hv,
        to: bus_msb,
        kind: BranchKind::Transformer {
            r_pu: tx_r_pu,
            x_pu: tx_x_pu,
            r0_pu: tx_r_pu,
            x0_pu: tx_x_pu,
            tap_ratio: 1.0,
            phase_shift_rad: 0.0,
            rating_mva: 1.0,
            vector_group: "Dyn11".to_owned(),
        },
        in_service: true,
    })?;

    let z_base_lv = net.z_base_ohm(LV_BASE_KV);

    // BB-01: 800 A copper rising busbar trunking (9.5 m run from MSB-01 through L01-L03).
    let bb_r_pu = 0.00075_f64 / z_base_lv;
    let bb_x_pu = 0.00048_f64 / z_base_lv;
    let bb_rating_mva = 3.0_f64.sqrt() * LV_BASE_KV * 0.800;
    net.add_branch(Branch {
        id: BranchId(2),
        from: bus_msb,
        to: bus_bb,
        kind: BranchKind::Line {
            r_pu: bb_r_pu,
            x_pu: bb_x_pu,
            b_charging_pu: 0.0,
            r0_pu: 3.0 * bb_r_pu,
            x0_pu: 3.0 * bb_x_pu,
            rating_mva: bb_rating_mva,
        },
        in_service: true,
    })?;

    // Size 400 A Cu/XLPE sub-main feeders via IEC 60364 CableCatalog.
    let catalog = CableCatalog::iec_standard();
    let submain_cable = size_cable(
        &CableSizingInput {
            i_b_a: 380.0,
            length_m: 18.0,
            v_ll_v: 415.0,
            is_three_phase: true,
            cos_phi: DESIGN_POWER_FACTOR,
            k_temp: 1.0,
            k_group: 1.0,
            max_v_drop_pct: 1.5,
            i_sc_a: None,
            t_clear_s: None,
            material: Some(ConductorMaterial::Copper),
            insulation: Some(InsulationKind::Xlpe90C),
            installation: InstallationMethod::CableTray,
            max_parallel: 2,
        },
        catalog.as_slice(),
    )?;

    let feeder_rating_mva = 3.0_f64.sqrt() * LV_BASE_KV * 0.400;
    for (branch_id, to_bus, len_m) in [
        (3_u32, bus_l01, 6.0_f64),
        (4, bus_l02, 12.0),
        (5, bus_l03, 18.0),
    ] {
        let r_ohm = submain_cable.spec.r_ohm_per_km * (len_m * 1.0e-3);
        let x_ohm = submain_cable.spec.x_ohm_per_km * (len_m * 1.0e-3);
        let r_pu = r_ohm / z_base_lv;
        let x_pu = x_ohm / z_base_lv;
        net.add_branch(Branch {
            id: BranchId(branch_id),
            from: bus_bb,
            to: to_bus,
            kind: BranchKind::Line {
                r_pu,
                x_pu,
                b_charging_pu: 0.0,
                r0_pu: 3.0 * r_pu,
                x0_pu: 3.0 * x_pu,
                rating_mva: feeder_rating_mva,
            },
            in_service: true,
        })?;
    }

    // Connected floor loads at PF = 0.90 (lagging), diversified at 0.85 -> 544.0 kVA / 489.6 kW.
    let tan_phi =
        (1.0_f64 - DESIGN_POWER_FACTOR * DESIGN_POWER_FACTOR).sqrt() / DESIGN_POWER_FACTOR;
    let board_loads_kva = [
        (bus_l01, 180.0_f64),
        (bus_l02, 220.0_f64),
        (bus_l03, 240.0_f64),
    ];
    let mut connected_load_kva = 0.0_f64;
    let mut connected_load_kw = 0.0_f64;
    for (idx, (bus_id, s_kva)) in board_loads_kva.iter().enumerate() {
        let p_kw = s_kva * DESIGN_POWER_FACTOR;
        let p_mw = p_kw * 1.0e-3;
        let q_mvar = p_mw * tan_phi;
        connected_load_kva += s_kva;
        connected_load_kw += p_kw;
        net.add_load(Load {
            id: LoadId((idx + 1) as u32),
            bus: *bus_id,
            p_mw,
            q_mvar,
            diversity_factor: DIVERSITY_FACTOR,
        })?;
    }
    let demand_load_kva = connected_load_kva * DIVERSITY_FACTOR;
    let demand_load_kw = connected_load_kw * DIVERSITY_FACTOR;

    // Run real Newton-Raphson AC power flow and IEC 60909 3-phase short-circuit on CPU runtime.
    let cpu_device = CpuDevice::new();
    let client = CpuRuntime::default_client(&cpu_device);
    let power_flow = solve_newton_raphson::<CpuRuntime>(
        &client,
        &net,
        DType::F64,
        &PowerFlowOptions::default(),
    )?;
    let fault_results = calculate_all_buses_3ph::<CpuRuntime>(
        &client,
        &net,
        &FaultOptions {
            voltage_factor: VoltageFactorMode::Max,
            fault_impedance_ohm: Complex64::ZERO,
            dtype: DType::F64,
        },
    )?;

    // Size L02/L03 lighting luminaire final sub-circuit on 300 x 60 mm cable tray via IEC 60364.
    let lighting_cable = size_cable(
        &CableSizingInput {
            i_b_a: 12.0,
            length_m: 22.0,
            v_ll_v: 240.0,
            is_three_phase: false,
            cos_phi: DESIGN_POWER_FACTOR,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            i_sc_a: None,
            t_clear_s: None,
            material: Some(ConductorMaterial::Copper),
            insulation: Some(InsulationKind::Xlpe90C),
            installation: InstallationMethod::CableTray,
            max_parallel: 1,
        },
        catalog.as_slice(),
    )?;

    let sld_opts = SldOptions {
        width_px: 1280.0,
        height_px: 760.0,
        title: "Meridian Office — 415 V Distribution SLD".to_owned(),
    };
    let sld_spec = SldDiagramSpec::from_network_with_flow(&net, &power_flow, &sld_opts)?;
    let sld_svg = generate_sld_svg_with_flow(&net, &power_flow, &sld_opts)?;

    let bus_meta: [(BusId, &'static str, f64, Option<f64>); 6] = [
        (bus_hv, "11 kV Incomer", 0.0, None),
        (bus_msb, "MSB-01", 0.0, Some(MSB_BREAKING_CAPACITY_KA)),
        (bus_bb, "BB-01", 0.0, Some(MSB_BREAKING_CAPACITY_KA)),
        (
            bus_l01,
            "DB-L01",
            180.0 * DIVERSITY_FACTOR,
            Some(DB_BREAKING_CAPACITY_KA),
        ),
        (
            bus_l02,
            "DB-L02",
            220.0 * DIVERSITY_FACTOR,
            Some(DB_BREAKING_CAPACITY_KA),
        ),
        (
            bus_l03,
            "DB-L03",
            240.0 * DIVERSITY_FACTOR,
            Some(DB_BREAKING_CAPACITY_KA),
        ),
    ];

    let mut buses = Vec::with_capacity(bus_meta.len());
    for (bus_id, label, load_kva, breaking_ka) in bus_meta {
        let bus_def = net.bus(bus_id)?;
        let pf_bus = power_flow
            .buses
            .iter()
            .find(|b| b.bus_id == bus_id)
            .ok_or_else(|| AppError::InvalidInput(format!("missing flow result for {bus_id}")))?;
        let fault_bus = fault_results
            .iter()
            .find(|f| f.bus_id == bus_id)
            .ok_or_else(|| AppError::InvalidInput(format!("missing fault result for {bus_id}")))?;
        let v_line_v = pf_bus.v_mag_pu * bus_def.base_kv * 1_000.0;
        let v_drop_pct = ((1.0 - pf_bus.v_mag_pu) * 100.0).max(0.0);
        buses.push(ElectricalBusTelemetry {
            bus_id,
            name: label,
            base_kv: bus_def.base_kv,
            v_mag_pu: pf_bus.v_mag_pu,
            v_line_v,
            v_drop_pct,
            load_kva,
            load_kw: load_kva * DESIGN_POWER_FACTOR,
            ik3_ka: fault_bus.i_k_double_prime_ka,
            ip_ka: fault_bus.i_p_ka,
            breaking_ka,
        });
    }

    let worst_lv = buses
        .iter()
        .filter(|b| b.bus_id != bus_hv)
        .min_by(|a, b| a.v_mag_pu.total_cmp(&b.v_mag_pu))
        .ok_or_else(|| AppError::InvalidInput("missing LV bus telemetry".to_owned()))?;
    let msb_tel = buses
        .iter()
        .find(|b| b.bus_id == bus_msb)
        .ok_or_else(|| AppError::InvalidInput("missing MSB-01 telemetry".to_owned()))?;
    let bb_tel = buses
        .iter()
        .find(|b| b.bus_id == bus_bb)
        .ok_or_else(|| AppError::InvalidInput("missing BB-01 telemetry".to_owned()))?;
    let db_l01_tel = buses
        .iter()
        .find(|b| b.bus_id == bus_l01)
        .ok_or_else(|| AppError::InvalidInput("missing DB-L01 telemetry".to_owned()))?;
    let db_l02_tel = buses
        .iter()
        .find(|b| b.bus_id == bus_l02)
        .ok_or_else(|| AppError::InvalidInput("missing DB-L02 telemetry".to_owned()))?;
    let db_l03_tel = buses
        .iter()
        .find(|b| b.bus_id == bus_l03)
        .ok_or_else(|| AppError::InvalidInput("missing DB-L03 telemetry".to_owned()))?;

    let tx_loading_pct = power_flow
        .branches
        .iter()
        .find(|b| b.branch_id == BranchId(1))
        .map_or(0.0, |b| b.loading_pct);

    let boxes = build_meridian_electrical_geometry();
    let led_panel_count = boxes
        .iter()
        .filter(|b| b.kind == ElectricalElementKind::LedPanel)
        .count();

    let voltage_drop_compliant = worst_lv.v_drop_pct <= 3.0 + 1.0e-6;
    let fault_breaking_compliant =
        msb_tel.ik3_ka <= MSB_BREAKING_CAPACITY_KA && db_l03_tel.ik3_ka <= DB_BREAKING_CAPACITY_KA;
    let code_compliant = power_flow.converged && voltage_drop_compliant && fault_breaking_compliant;

    let db_l02_panel_schedule = build_db_l02_panel_schedule(db_l02_tel.v_drop_pct)?;

    let schedule_rows = vec![
        ElectricalScheduleRow {
            tag: "TX-01",
            rating_label: "1000 kVA · Dyn11".to_owned(),
            metrics_label: format!("11kV/415V · Uk 5.0% · Load {tx_loading_pct:.0}%"),
            kind: ElectricalElementKind::Transformer,
            passed: tx_loading_pct <= 100.0,
        },
        ElectricalScheduleRow {
            tag: "MSB-01",
            rating_label: "1600 A · 50 kA".to_owned(),
            metrics_label: format!(
                "{:.3} pu ({:.0} V) · I''_k3 {:.1} kA",
                msb_tel.v_mag_pu, msb_tel.v_line_v, msb_tel.ik3_ka
            ),
            kind: ElectricalElementKind::Switchboard,
            passed: msb_tel.ik3_ka <= MSB_BREAKING_CAPACITY_KA,
        },
        ElectricalScheduleRow {
            tag: "BB-01",
            rating_label: "800 A Cu Riser".to_owned(),
            metrics_label: format!(
                "{:.3} pu · ΔV {:.2}% · I''_k3 {:.1} kA",
                bb_tel.v_mag_pu, bb_tel.v_drop_pct, bb_tel.ik3_ka
            ),
            kind: ElectricalElementKind::RisingBusbar,
            passed: bb_tel.v_drop_pct <= 3.0,
        },
        ElectricalScheduleRow {
            tag: "DB-L01",
            rating_label: format!("400 A · {}", submain_cable.spec.code),
            metrics_label: format!(
                "{:.0} kVA · {:.3} pu · I''_k3 {:.1} kA",
                db_l01_tel.load_kva, db_l01_tel.v_mag_pu, db_l01_tel.ik3_ka
            ),
            kind: ElectricalElementKind::DistributionBoard,
            passed: db_l01_tel.v_drop_pct <= 3.0,
        },
        ElectricalScheduleRow {
            tag: "DB-L02",
            rating_label: format!("400 A · {}", submain_cable.spec.code),
            metrics_label: format!(
                "{:.0} kVA · {:.3} pu · I''_k3 {:.1} kA",
                db_l02_tel.load_kva, db_l02_tel.v_mag_pu, db_l02_tel.ik3_ka
            ),
            kind: ElectricalElementKind::DistributionBoard,
            passed: db_l02_tel.v_drop_pct <= 3.0,
        },
        ElectricalScheduleRow {
            tag: "DB-L03",
            rating_label: format!("400 A · {}", submain_cable.spec.code),
            metrics_label: format!(
                "{:.0} kVA · {:.3} pu · I''_k3 {:.1} kA",
                db_l03_tel.load_kva, db_l03_tel.v_mag_pu, db_l03_tel.ik3_ka
            ),
            kind: ElectricalElementKind::DistributionBoard,
            passed: db_l03_tel.v_drop_pct <= 3.0,
        },
        ElectricalScheduleRow {
            tag: "LTG-L02/L03",
            rating_label: format!("{led_panel_count}×LED · 300×60"),
            metrics_label: format!(
                "{} · ΔV {:.2}% · 600×600",
                lighting_cable.spec.code, lighting_cable.v_drop_pct
            ),
            kind: ElectricalElementKind::LedPanel,
            passed: lighting_cable.passed,
        },
    ];

    Ok(ElectricalSystemReport {
        network: net,
        power_flow,
        fault_results,
        sld_spec,
        sld_svg,
        boxes,
        connected_load_kva,
        connected_load_kw,
        demand_load_kva,
        demand_load_kw,
        power_factor: DESIGN_POWER_FACTOR,
        worst_bus_name: worst_lv.name,
        worst_bus_v_pu: worst_lv.v_mag_pu,
        worst_bus_v_v: worst_lv.v_line_v,
        worst_v_drop_pct: worst_lv.v_drop_pct,
        msb_ik3_ka: msb_tel.ik3_ka,
        msb_ip_ka: msb_tel.ip_ka,
        msb_breaking_ka: MSB_BREAKING_CAPACITY_KA,
        db_l03_ik3_ka: db_l03_tel.ik3_ka,
        db_l03_ip_ka: db_l03_tel.ip_ka,
        led_panel_count,
        lighting_cable_code: lighting_cable.spec.code,
        lighting_v_drop_pct: lighting_cable.v_drop_pct,
        buses,
        schedule_rows,
        db_l02_panel_schedule,
        voltage_drop_compliant,
        fault_breaking_compliant,
        code_compliant,
    })
}

/// Builds and evaluates the 7-way `DB-L02` final-circuit panel schedule with greedy LPT
/// three-phase balancing (`balance_panel_phases`) and cumulative IEC 60364 voltage-drop checks.
fn build_db_l02_panel_schedule(feeder_v_drop_pct: f64) -> Result<PanelSchedule, AppError> {
    let mut circuits = vec![
        FinalCircuitSpec {
            circuit_id: "C1".to_owned(),
            description: "L02 South Bay LED Lighting".to_owned(),
            phase: PhaseAssignment::L1,
            load_va: 2_400.0,
            power_factor: DESIGN_POWER_FACTOR,
            demand_factor: 1.0,
            length_m: 22.0,
            cable_spec: None,
            cable_code: Some("CU-XLPE-2.5".to_owned()),
            n_parallel: 1,
            installation: InstallationMethod::CableTray,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            breaker_rating_a: Some(16.0),
            i_sc_a: None,
            t_clear_s: None,
        },
        FinalCircuitSpec {
            circuit_id: "C2".to_owned(),
            description: "L02 North Bay LED Lighting".to_owned(),
            phase: PhaseAssignment::L1,
            load_va: 2_200.0,
            power_factor: DESIGN_POWER_FACTOR,
            demand_factor: 1.0,
            length_m: 20.0,
            cable_spec: None,
            cable_code: Some("CU-XLPE-2.5".to_owned()),
            n_parallel: 1,
            installation: InstallationMethod::CableTray,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            breaker_rating_a: Some(16.0),
            i_sc_a: None,
            t_clear_s: None,
        },
        FinalCircuitSpec {
            circuit_id: "C3".to_owned(),
            description: "L02 East Workstation Sockets".to_owned(),
            phase: PhaseAssignment::L1,
            load_va: 3_800.0,
            power_factor: DESIGN_POWER_FACTOR,
            demand_factor: DIVERSITY_FACTOR,
            length_m: 24.0,
            cable_spec: None,
            cable_code: Some("CU-XLPE-4".to_owned()),
            n_parallel: 1,
            installation: InstallationMethod::CableTray,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            breaker_rating_a: Some(20.0),
            i_sc_a: None,
            t_clear_s: None,
        },
        FinalCircuitSpec {
            circuit_id: "C4".to_owned(),
            description: "L02 West Workstation Sockets".to_owned(),
            phase: PhaseAssignment::L1,
            load_va: 3_600.0,
            power_factor: DESIGN_POWER_FACTOR,
            demand_factor: DIVERSITY_FACTOR,
            length_m: 22.0,
            cable_spec: None,
            cable_code: Some("CU-XLPE-4".to_owned()),
            n_parallel: 1,
            installation: InstallationMethod::CableTray,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            breaker_rating_a: Some(20.0),
            i_sc_a: None,
            t_clear_s: None,
        },
        FinalCircuitSpec {
            circuit_id: "C5".to_owned(),
            description: "L02 Pantry & Small Power".to_owned(),
            phase: PhaseAssignment::L1,
            load_va: 3_400.0,
            power_factor: DESIGN_POWER_FACTOR,
            demand_factor: DIVERSITY_FACTOR,
            length_m: 18.0,
            cable_spec: None,
            cable_code: Some("CU-XLPE-4".to_owned()),
            n_parallel: 1,
            installation: InstallationMethod::CableTray,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            breaker_rating_a: Some(20.0),
            i_sc_a: None,
            t_clear_s: None,
        },
        FinalCircuitSpec {
            circuit_id: "C6".to_owned(),
            description: "L02 FCU / HVAC Fan Coils (3P)".to_owned(),
            phase: PhaseAssignment::ThreePhase,
            load_va: 18_000.0,
            power_factor: DESIGN_POWER_FACTOR,
            demand_factor: DIVERSITY_FACTOR,
            length_m: 20.0,
            cable_spec: None,
            cable_code: Some("CU-XLPE-10".to_owned()),
            n_parallel: 1,
            installation: InstallationMethod::CableTray,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            breaker_rating_a: Some(32.0),
            i_sc_a: None,
            t_clear_s: None,
        },
        FinalCircuitSpec {
            circuit_id: "C7".to_owned(),
            description: "L02 Core & Corridor Power".to_owned(),
            phase: PhaseAssignment::L1,
            load_va: 2_100.0,
            power_factor: DESIGN_POWER_FACTOR,
            demand_factor: 1.0,
            length_m: 16.0,
            cable_spec: None,
            cable_code: Some("CU-XLPE-2.5".to_owned()),
            n_parallel: 1,
            installation: InstallationMethod::CableTray,
            k_temp: 1.0,
            k_group: 0.85,
            max_v_drop_pct: 3.0,
            breaker_rating_a: Some(16.0),
            i_sc_a: None,
            t_clear_s: None,
        },
    ];

    let _ = balance_panel_phases(&mut circuits);
    Ok(evaluate_panel_schedule(
        "DB-L02",
        LV_BASE_KV * 1_000.0,
        feeder_v_drop_pct,
        5.0,
        &circuits,
    )?)
}

/// Generates clash-free 3D electrical equipment (`TX-01`, `MSB-01`, `BB-01`, `DB-L01..L03`),
/// perforated `300 × 60 mm` ceiling cable trays, and `8` suspended `600 × 600 mm` LED panel
/// luminaires inside `Meridian Office`.
fn build_meridian_electrical_geometry() -> Vec<ElectricalBoxSegment> {
    let mut boxes = Vec::with_capacity(96);

    // 1. Ground Electrical Room (L01 Core Bay, X = 0.8..5.5 m, Y = 6.3..11.2 m, Z_floor = 0.25 m).
    // TX-01 (1000 kVA, 11 kV / 415 V) seated cleanly on Level 01 slab top (Z = 0.25 m).
    boxes.push(ElectricalBoxSegment {
        label: "TX-01 Plinth",
        kind: ElectricalElementKind::SwitchgearAccent,
        origin: [1.05, 8.35, 0.25],
        size: [1.75, 1.50, 0.12],
    });
    boxes.push(ElectricalBoxSegment {
        label: "TX-01 (1000 kVA, 11 kV / 415 V)",
        kind: ElectricalElementKind::Transformer,
        origin: [1.15, 8.45, 0.37],
        size: [1.55, 1.30, 1.75],
    });
    // Transformer HV/LV radiator cooling fins & amber bushing header.
    for fin_idx in 0..4 {
        let fx = 1.25 + f64::from(fin_idx) * 0.36;
        boxes.push(ElectricalBoxSegment {
            label: "TX-01 Cooling Fin",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin: [fx, 8.37, 0.62],
            size: [0.12, 0.08, 1.28],
        });
    }
    boxes.push(ElectricalBoxSegment {
        label: "TX-01 HV Bushing Turret",
        kind: ElectricalElementKind::SwitchgearAccent,
        origin: [1.45, 8.82, 2.12],
        size: [0.95, 0.56, 0.22],
    });

    // Copper busduct throat connecting TX-01 LV terminals directly into MSB-01 incomer.
    boxes.push(ElectricalBoxSegment {
        label: "TX-01 -> MSB-01 Busduct",
        kind: ElectricalElementKind::RisingBusbar,
        origin: [2.70, 8.75, 1.62],
        size: [0.55, 0.36, 0.28],
    });

    // MSB-01 (1600 A, 50 kA) 3-bay industrial switchboard beside TX-01.
    boxes.push(ElectricalBoxSegment {
        label: "MSB-01 Plinth",
        kind: ElectricalElementKind::SwitchgearAccent,
        origin: [3.20, 8.40, 0.25],
        size: [2.15, 1.00, 0.12],
    });
    boxes.push(ElectricalBoxSegment {
        label: "MSB-01 (1600 A, 50 kA)",
        kind: ElectricalElementKind::Switchboard,
        origin: [3.25, 8.45, 0.37],
        size: [2.05, 0.90, 1.95],
    });
    // Amber/gold switchgear mimic busbars and breaker escutcheon accents on MSB-01 front face.
    boxes.push(ElectricalBoxSegment {
        label: "MSB-01 Main Busbar Mimic",
        kind: ElectricalElementKind::SwitchgearAccent,
        origin: [3.35, 8.41, 1.88],
        size: [1.85, 0.04, 0.14],
    });
    for bay in 0..3 {
        let bx = 3.42 + f64::from(bay) * 0.65;
        boxes.push(ElectricalBoxSegment {
            label: "MSB-01 Breaker Escutcheon",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin: [bx, 8.41, 1.18],
            size: [0.42, 0.04, 0.36],
        });
    }

    // 2. Vertical Copper-Gold Rising Busbar Trunking BB-01 (800 A) from MSB-01 through L01..L03.
    boxes.push(ElectricalBoxSegment {
        label: "BB-01 MSB Take-off",
        kind: ElectricalElementKind::RisingBusbar,
        origin: [4.76, 7.50, 2.08],
        size: [0.28, 0.95, 0.24],
    });
    boxes.push(ElectricalBoxSegment {
        label: "BB-01 Rising Busbar (800 A)",
        kind: ElectricalElementKind::RisingBusbar,
        origin: [4.75, 7.45, 2.08],
        size: [0.30, 0.30, 7.55],
    });

    // 3. Wall-mounted Sub-Distribution Boards DB-L01, DB-L02, DB-L03 (400 A MCCB) + BB-01 taps.
    for (db_label, z_bot) in [
        ("DB-L01", 1.25_f64),
        ("DB-L02", 4.82_f64),
        ("DB-L03", 8.42_f64),
    ] {
        boxes.push(ElectricalBoxSegment {
            label: db_label,
            kind: ElectricalElementKind::DistributionBoard,
            origin: [4.45, 6.45, z_bot],
            size: [0.90, 0.30, 1.00],
        });
        boxes.push(ElectricalBoxSegment {
            label: "DB Incomer Accent",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin: [4.55, 6.42, z_bot + 0.68],
            size: [0.70, 0.03, 0.16],
        });
        // Horizontal copper-gold busbar tap-off from BB-01 (Y=7.45) to DB back (Y=6.75).
        boxes.push(ElectricalBoxSegment {
            label: "BB-01 Tap-off Box",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin: [4.68, 7.36, z_bot + 0.42],
            size: [0.44, 0.46, 0.34],
        });
        boxes.push(ElectricalBoxSegment {
            label: "BB-01 -> DB Tap Link",
            kind: ElectricalElementKind::RisingBusbar,
            origin: [4.80, 6.75, z_bot + 0.50],
            size: [0.20, 0.62, 0.18],
        });
    }

    // 4. L02 & L03 Perforated Cable Trays (300 x 60 mm) & 8 x LED Panels (600 x 600 mm).
    // L02: beams soffit = 6.65 m -> tray at Z = 6.42..6.48 m, LED panels at Z = 6.12..6.20 m.
    // L03: beams soffit = 10.25 m -> tray at Z = 10.02..10.08 m, LED panels at Z = 9.72..9.80 m.
    for (db_top_z, z_tray, z_panel) in [
        (5.82_f64, 6.42_f64, 6.12_f64),
        (9.42_f64, 10.02_f64, 9.72_f64),
    ] {
        // Vertical riser tray from DB top up to plenum cable tray level (strictly North of Grid B).
        boxes.push(ElectricalBoxSegment {
            label: "DB Riser Cable Tray",
            kind: ElectricalElementKind::CableTray,
            origin: [4.75, 6.52, db_top_z],
            size: [0.30, 0.08, (z_tray + 0.06) - db_top_z],
        });
        // North-South feeder tray crossing Grid B cleanly below 550 mm beam (z_tray < 6.65 / 10.25).
        push_cable_tray_segment(&mut boxes, [4.75, 2.45, z_tray], [0.30, 4.11, 0.06], false);

        // Main mid-bay East-West cable tray spine along Y = 4.20..4.50 m (X = 2.85..15.45 m).
        push_cable_tray_segment(&mut boxes, [2.85, 4.20, z_tray], [12.60, 0.30, 0.06], true);

        // South bay luminaire row cable tray along Y = 2.45..2.75 m (X = 2.80..15.60 m).
        push_cable_tray_segment(&mut boxes, [2.80, 2.45, z_tray], [12.80, 0.30, 0.06], true);

        // North-East bay take-off cable tray along X = 8.85..9.15 m (Y = 4.50..9.15 m).
        push_cable_tray_segment(&mut boxes, [8.85, 4.50, z_tray], [0.30, 4.65, 0.06], false);

        // North-East bay luminaire row cable tray along Y = 8.85..9.15 m (X = 9.15..15.45 m).
        push_cable_tray_segment(&mut boxes, [9.15, 8.85, z_tray], [6.30, 0.30, 0.06], true);

        // Four 600 x 600 mm LED panels per floor (8 total across L02 & L03) suspended cleanly in open bays.
        for (cx, cy) in [(3.0_f64, 2.6_f64), (9.0, 2.6), (15.0, 2.6), (15.0, 9.0)] {
            // Drop suspension conduit rod connecting overhead tray directly to LED luminaire.
            boxes.push(ElectricalBoxSegment {
                label: "Luminaire Drop Conduit",
                kind: ElectricalElementKind::CableTray,
                origin: [cx - 0.04, cy - 0.04, z_panel + 0.08],
                size: [0.08, 0.08, z_tray - (z_panel + 0.08)],
            });
            // Brushed aluminum 600 x 600 mm luminaire bezel frame.
            boxes.push(ElectricalBoxSegment {
                label: "LED Panel Bezel (600x600)",
                kind: ElectricalElementKind::LedBezel,
                origin: [cx - 0.34, cy - 0.34, z_panel],
                size: [0.68, 0.68, 0.08],
            });
            // Luminous warm-yellow 600 x 600 mm LED diffuser core.
            boxes.push(ElectricalBoxSegment {
                label: "LED Panel (600x600)",
                kind: ElectricalElementKind::LedPanel,
                origin: [cx - 0.27, cy - 0.27, z_panel - 0.015],
                size: [0.54, 0.54, 0.11],
            });
        }
    }

    boxes
}

/// Appends a perforated `300 × 60 mm` cable tray run with upturned side rails for crisp 3D depth.
fn push_cable_tray_segment(
    boxes: &mut Vec<ElectricalBoxSegment>,
    origin: [f64; 3],
    size: [f64; 3],
    along_x: bool,
) {
    // Tray bottom deck (22 mm thick)
    boxes.push(ElectricalBoxSegment {
        label: "Cable Tray (300x60)",
        kind: ElectricalElementKind::CableTray,
        origin,
        size: [size[0], size[1], 0.022],
    });
    // Side flanges rising to full 60 mm height
    let rail_t = 0.028_f64;
    if along_x {
        boxes.push(ElectricalBoxSegment {
            label: "Cable Tray Side Rail",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin,
            size: [size[0], rail_t, size[2]],
        });
        boxes.push(ElectricalBoxSegment {
            label: "Cable Tray Side Rail",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin: [origin[0], origin[1] + size[1] - rail_t, origin[2]],
            size: [size[0], rail_t, size[2]],
        });
    } else {
        boxes.push(ElectricalBoxSegment {
            label: "Cable Tray Side Rail",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin,
            size: [rail_t, size[1], size[2]],
        });
        boxes.push(ElectricalBoxSegment {
            label: "Cable Tray Side Rail",
            kind: ElectricalElementKind::SwitchgearAccent,
            origin: [origin[0] + size[0] - rail_t, origin[1], origin[2]],
            size: [rail_t, size[1], size[2]],
        });
    }
}

#[cfg(test)]
mod tests {
    use aecr_pig::NodePayload;

    use super::{ElectricalElementKind, build_meridian_electrical_system};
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
    fn meridian_electrical_load_flow_and_iec60909_faults_converge_and_pass() -> Result<(), AppError>
    {
        let report = build_meridian_electrical_system()?;
        assert!(report.power_flow.converged);
        assert!(report.code_compliant);
        assert!(report.voltage_drop_compliant);
        assert!(report.fault_breaking_compliant);

        assert!((report.connected_load_kva - 640.0).abs() < 1.0e-6);
        assert!((report.demand_load_kva - 544.0).abs() < 1.0e-6);
        assert!((report.power_factor - 0.90).abs() < 1.0e-6);
        assert_eq!(report.worst_bus_name, "DB-L03");
        assert!(
            report.worst_v_drop_pct > 0.5 && report.worst_v_drop_pct <= 3.0,
            "unexpected worst bus voltage drop: {}%",
            report.worst_v_drop_pct
        );
        assert!(
            report.msb_ik3_ka > 15.0 && report.msb_ik3_ka <= 50.0,
            "unexpected MSB-01 I''_k3: {} kA",
            report.msb_ik3_ka
        );
        assert!(
            report.db_l03_ik3_ka > 10.0 && report.db_l03_ik3_ka < report.msb_ik3_ka,
            "DB-L03 I''_k3 ({}) must be bounded below MSB-01 ({})",
            report.db_l03_ik3_ka,
            report.msb_ik3_ka
        );
        assert_eq!(report.led_panel_count, 8);
        assert_eq!(report.schedule_rows.len(), 7);
        assert!(report.sld_svg.contains("<svg"));
        assert!(report.sld_svg.contains("MSB-01"));
        assert!(report.sld_svg.contains("DB-L03"));
        Ok(())
    }

    #[test]
    fn db_l02_panel_schedule_balances_phases_and_passes_iec_checks() -> Result<(), AppError> {
        let report = build_meridian_electrical_system()?;
        let panel = &report.db_l02_panel_schedule;
        assert_eq!(panel.panel_name, "DB-L02");
        assert_eq!(panel.rows.len(), 7);
        assert!(panel.passed);
        assert!(panel.diagnostics.is_empty());
        assert!(panel.phase_balance.imbalance_pct < 5.0);
        assert!(panel.max_observed_cumulative_v_drop_pct <= panel.max_cumulative_v_drop_pct);
        assert!(panel.to_csv().contains("DB-L02,C1,"));
        Ok(())
    }

    #[test]
    fn electrical_trays_and_panels_have_zero_structural_clash() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        let report = build_meridian_electrical_system()?;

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
                ElectricalElementKind::Transformer
                    | ElectricalElementKind::Switchboard
                    | ElectricalElementKind::DistributionBoard
                    | ElectricalElementKind::CableTray
                    | ElectricalElementKind::LedBezel
                    | ElectricalElementKind::LedPanel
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
                        "Electrical {} ({b_min:?}..{b_max:?}) clashed with {sname} ({s_min:?}..{s_max:?})",
                        b.label
                    );
                }
            }
        }
        Ok(())
    }
}
