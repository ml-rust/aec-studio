//! Shared BS 8666:2020 3D reinforcing bar cage generation and schedule reconciliation.

use aecr::rebar_cage::{
    BarBendingSchedule, H10, H20, H25, RebarCage3D, RebarGrade, RebarSpec,
    STANDARD_BS8666_STOCK_LENGTH_M,
};
use aecr_pig::physics::{MemberForceRecord, Tier2Report};
use aecr_pig::{NodeId, NodePayload, PigNode};

use crate::error::AppError;

/// Nominal concrete cover `c_nom` in millimeters (`40 mm`) for RC beams and columns.
pub const NOMINAL_COVER_MM: u16 = 40;

const NOMINAL_COVER_M: f64 = 0.040;
const BEAM_LINK_MID_SPACING_M: f64 = 0.25;
const BEAM_LINK_END_SPACING_M: f64 = 0.20;
const BEAM_END_ZONE_MAX_M: f64 = 2.00;
const COL_LINK_MID_SPACING_M: f64 = 0.20;
const COL_LINK_END_SPACING_M: f64 = 0.10;
const COL_END_ZONE_MAX_M: f64 = 0.65;

/// BS 4449 / BS 8666:2020 nominal unit steel mass factor (`0.006165 kg / (m * mm^2)`).
pub const REBAR_MASS_FACTOR_KG_PER_M_MM2: f64 = 0.006_165;

/// Beam longitudinal top bar count (`3 B20`) scheduled in [`build_member_rebar_schedule`].
pub const BEAM_TOP_BAR_COUNT: u32 = 3;
/// Beam longitudinal top bar diameter in millimeters (`B20`).
pub const BEAM_TOP_BAR_DIA_MM: u16 = H20;
/// Beam longitudinal bottom bar count (`3 B25`) scheduled in [`build_member_rebar_schedule`].
pub const BEAM_BOTTOM_BAR_COUNT: u32 = 3;
/// Beam longitudinal bottom bar diameter in millimeters (`B25`).
pub const BEAM_BOTTOM_BAR_DIA_MM: u16 = H25;
/// Beam transverse closed link diameter in millimeters (`B10`).
pub const BEAM_LINK_DIA_MM: u16 = H10;
/// Beam end-zone transverse link spacing in millimeters (`200 mm`).
pub const BEAM_LINK_END_SPACING_MM: f64 = BEAM_LINK_END_SPACING_M * 1_000.0;

/// Resolved member design forces in engineering units (`kN·m` and `kN`) from a [`Tier2Report`].
#[derive(Debug, Clone)]
pub struct ResolvedMemberForces {
    /// Source solver record (including station curves and SI values).
    pub record: MemberForceRecord,
    /// Sagging bending moment `M_Ed,pos` in `kN·m`.
    pub m_ed_pos_knm: f64,
    /// Hogging bending moment `M_Ed,neg` in `kN·m`.
    pub m_ed_neg_knm: f64,
    /// Governing shear force `V_Ed` in `kN` (`max(V_Ed,z, V_Ed,y)`).
    pub v_ed_kn: f64,
}

/// Resolves the [`MemberForceRecord`] for `selected_node_id` and `active_load_case` from `report`.
///
/// Matches `rec.pig_id == node_id && rec.load_case == active_load_case` first; if `active_load_case`
/// does not literally match a solver load case name, falls back to the governing record for
/// `node_id` with maximum `m_ed_pos_nm.abs().max(m_ed_neg_nm.abs())`.
#[must_use]
pub fn resolve_member_forces(
    report: Option<&Tier2Report>,
    selected_node_id: Option<NodeId>,
    active_load_case: &str,
) -> Option<ResolvedMemberForces> {
    let report = report?;
    let node_id = selected_node_id?;
    let rec = report
        .member_forces
        .iter()
        .find(|r| r.pig_id == node_id && r.load_case == active_load_case)
        .or_else(|| {
            report
                .member_forces
                .iter()
                .filter(|r| r.pig_id == node_id)
                .max_by(|a, b| {
                    let a_gov = a.m_ed_pos_nm.abs().max(a.m_ed_neg_nm.abs());
                    let b_gov = b.m_ed_pos_nm.abs().max(b.m_ed_neg_nm.abs());
                    a_gov.total_cmp(&b_gov)
                })
        })?;
    Some(ResolvedMemberForces {
        record: rec.clone(),
        m_ed_pos_knm: rec.m_ed_pos_nm * 1.0e-3,
        m_ed_neg_knm: rec.m_ed_neg_nm * 1.0e-3,
        v_ed_kn: rec.v_ed_z_n.max(rec.v_ed_y_n) * 1.0e-3,
    })
}

/// Single summarized bar mark row reconciled 1:1 from [`RebarCage3D`] and BS 8666:2020.
#[derive(Debug, Clone, PartialEq)]
pub struct RebarMarkSummary {
    /// Two-digit bar mark (`"01"`, `"02"`, `"03"`).
    pub bar_mark: String,
    /// Structural role description (`"Top"`, `"Bottom"`, `"Face"`, `"Links"`).
    pub role: &'static str,
    /// Combined BS 8666 grade and nominal diameter (`"B20"`, `"B25"`, `"B10"`).
    pub type_size: String,
    /// Two-digit BS 8666 shape code (`"00"`, `"21"`, `"51"`).
    pub shape_code: String,
    /// Number of individual bars or closed links with this mark.
    pub count: u32,
    /// Rounded BS 8666 cutting length per bar in millimeters (`mm`).
    pub cutting_length_mm: u32,
    /// Nominal total steel mass across all bars of this mark in kilograms (`kg`).
    pub total_mass_kg: f64,
    /// Spacing summary for transverse links (for example, `"@200/250"`).
    pub spacing_note: Option<&'static str>,
}

/// Complete 3D reinforcement cage and BS 8666:2020 schedule summary for one RC member.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberRebarSchedule {
    /// Source PIG node identifier.
    pub node_id: NodeId,
    /// Structural member reference (`"B-201"`, `"C-101"`).
    pub member_ref: String,
    /// Member origin `[x, y, z]` in world meters.
    pub world_origin: [f64; 3],
    /// Whether the beam spans predominantly along the world Y axis (requires XY local swap).
    pub swap_xy_axes: bool,
    /// Nominal concrete cover `c_nom` in millimeters.
    pub cover_mm: u16,
    /// Reinforcing steel grade label (`"B500B"`).
    pub grade_label: &'static str,
    /// Validated 3D reinforcing bar cage.
    pub cage: RebarCage3D,
    /// Compiled BS 8666:2020 bar bending schedule for this member.
    pub bbs: BarBendingSchedule,
    /// Total steel mass across all bars in kilograms (`kg`).
    pub total_mass_kg: f64,
    /// Total count of individual 3D bars and links in the cage.
    pub bar_count: usize,
    /// Reinforcement density (`kg/m^3`).
    pub rebar_ratio_kg_per_m3: f64,
    /// Reconciled per-mark rows (`01`, `02`, `03`).
    pub marks: Vec<RebarMarkSummary>,
}

/// Returns `true` when `node` belongs to the Level 01/02 primary RC frame rendered with live
/// 3D reinforcement cages in Rebar mode (`Beam B-201..B-207`, `Column C-101..C-112`,
/// `Column C-201..C-212`, or user-added RC beams/columns).
#[must_use]
pub fn should_render_cage_for_node(node: &PigNode, is_selected: bool) -> bool {
    let lower = node.name.to_ascii_lowercase();
    if is_selected && (lower.contains("beam") || lower.contains("col")) {
        return true;
    }
    if lower.starts_with("beam b-2")
        || lower.starts_with("column c-1")
        || lower.starts_with("column c-2")
    {
        return true;
    }
    // User-placed beams or columns outside the baseline Meridian L03/Roof frame.
    (lower.contains("beam") || lower.contains("col"))
        && !lower.contains("b-3")
        && !lower.contains("b-4")
        && !lower.contains("c-3")
}

/// Generates a validated [`RebarCage3D`] and reconciled BS 8666:2020 schedule for an RC beam or
/// column [`PigNode`], returning `None` for non-frame elements (slabs, shear walls, datums, etc.).
pub fn build_member_rebar_schedule(
    node: &PigNode,
) -> Result<Option<MemberRebarSchedule>, AppError> {
    let lower = node.name.to_ascii_lowercase();
    let is_beam = lower.contains("beam");
    let is_col = lower.contains("col");
    if !is_beam && !is_col {
        return Ok(None);
    }

    if is_beam {
        let NodePayload::BoxSolid { origin, size } = node.payload else {
            return Ok(None);
        };
        let span_y = size[1] > size[0];
        let length_m = size[0].max(size[1]);
        let width_m = size[0].min(size[1]);
        let depth_m = size[2];
        if width_m < 0.16 || depth_m < 0.22 || length_m < 0.60 {
            return Ok(None);
        }

        let member_ref = extract_member_ref(&node.name, "B", node.id.get());
        let mut spec = RebarSpec::beam(
            member_ref.clone(),
            width_m,
            depth_m,
            length_m,
            NOMINAL_COVER_M,
            BEAM_TOP_BAR_COUNT,
            BEAM_TOP_BAR_DIA_MM,
            BEAM_BOTTOM_BAR_COUNT,
            BEAM_BOTTOM_BAR_DIA_MM,
            BEAM_LINK_DIA_MM,
            BEAM_LINK_MID_SPACING_M,
        )
        .with_grade(RebarGrade::B500B)
        .with_stock_length_m(STANDARD_BS8666_STOCK_LENGTH_M);

        if length_m >= 1.20 {
            let end_zone = (length_m * 0.22).min(BEAM_END_ZONE_MAX_M);
            let zone_opt = (2.0 * end_zone < length_m * 0.90).then_some(end_zone);
            spec = spec.with_end_zone_links(BEAM_LINK_END_SPACING_M, zone_opt);
        }

        let cage = RebarCage3D::generate_beam(&spec)?;
        let bbs = cage.compile_bbs("Meridian Office")?;
        let marks = build_mark_summaries(&cage, &bbs, true);
        let total_mass_kg = round_mass_1dp(marks.iter().map(|m| m.total_mass_kg).sum());
        let vol_m3 = cage.concrete_volume_m3();
        let rebar_ratio_kg_per_m3 = if vol_m3 > 0.0 && vol_m3.is_finite() {
            total_mass_kg / vol_m3
        } else {
            0.0
        };

        return Ok(Some(MemberRebarSchedule {
            node_id: node.id,
            member_ref,
            world_origin: origin,
            swap_xy_axes: span_y,
            cover_mm: NOMINAL_COVER_MM,
            grade_label: "B500B",
            total_mass_kg,
            bar_count: cage.bar_count(),
            rebar_ratio_kg_per_m3,
            cage,
            bbs,
            marks,
        }));
    }

    let (world_origin, width_m, depth_m, height_m) = match node.payload {
        NodePayload::BoxSolid { origin, size } => (origin, size[0], size[1], size[2]),
        NodePayload::CylinderSolid {
            origin,
            radius,
            height,
            ..
        } => {
            let dia = 2.0 * radius;
            (
                [origin[0] - radius, origin[1] - radius, origin[2]],
                dia,
                dia,
                height,
            )
        }
        _ => return Ok(None),
    };
    if width_m < 0.20 || depth_m < 0.20 || height_m < 0.50 {
        return Ok(None);
    }

    let member_ref = extract_member_ref(&node.name, "C", node.id.get());
    let mut spec = RebarSpec::column(
        member_ref.clone(),
        width_m,
        depth_m,
        height_m,
        NOMINAL_COVER_M,
        3,
        3,
        H20,
        H10,
        COL_LINK_MID_SPACING_M,
    )
    .with_side_bars(2, H20)
    .with_grade(RebarGrade::B500B);

    if height_m >= 1.20 {
        let end_zone = (height_m * 0.18).min(COL_END_ZONE_MAX_M);
        let zone_opt = (2.0 * end_zone < height_m * 0.90).then_some(end_zone);
        spec = spec.with_end_zone_links(COL_LINK_END_SPACING_M, zone_opt);
    }

    let cage = RebarCage3D::generate_column(&spec)?;
    let bbs = cage.compile_bbs("Meridian Office")?;
    let marks = build_mark_summaries(&cage, &bbs, false);
    let total_mass_kg = round_mass_1dp(marks.iter().map(|m| m.total_mass_kg).sum());
    let vol_m3 = cage.concrete_volume_m3();
    let rebar_ratio_kg_per_m3 = if vol_m3 > 0.0 && vol_m3.is_finite() {
        total_mass_kg / vol_m3
    } else {
        0.0
    };

    Ok(Some(MemberRebarSchedule {
        node_id: node.id,
        member_ref,
        world_origin,
        swap_xy_axes: false,
        cover_mm: NOMINAL_COVER_MM,
        grade_label: "B500B",
        total_mass_kg,
        bar_count: cage.bar_count(),
        rebar_ratio_kg_per_m3,
        cage,
        bbs,
        marks,
    }))
}

/// Evaluates the `femr` Eurocode RC beam resistance engine (`eurocode-generic` pack, C30/37,
/// B500B) for one detailed section; inputs are in `mm`, the engine works in SI (`m`, `Pa`).
///
/// `bottom` / `top` are `(bar_count, bar_dia_mm)`. Returns `None` for non-finite or non-positive
/// geometry and for any engine `femr::design::DesignError` (invalid pack or input, for example
/// a width not exceeding `2 * (cover + link)`), so callers fall back to zero capacity.
fn ec2_engine_capacity(
    width_mm: f64,
    depth_mm: f64,
    cover_mm: f64,
    bottom: (u32, u16),
    top: (u32, u16),
    link_dia_mm: u16,
    link_spacing_mm: f64,
) -> Option<femr::design::RcBeamCapacity> {
    let finite_positive = |v: f64| v.is_finite() && v > 0.0;
    if !finite_positive(width_mm)
        || !finite_positive(depth_mm)
        || !cover_mm.is_finite()
        || cover_mm < 0.0
        || !finite_positive(link_spacing_mm)
    {
        return None;
    }
    let pack = femr::design::DesignCodePack::builtin("eurocode-generic").ok()?;
    let input = femr::design::RcBeamCapacityInput {
        section: femr::design::RcBeamSection {
            width_m: width_mm * 1.0e-3,
            depth_m: depth_mm * 1.0e-3,
            cover_m: cover_mm * 1.0e-3,
            link_dia_mm: f64::from(link_dia_mm),
            link_spacing_m: link_spacing_mm * 1.0e-3,
            link_legs: 2,
        },
        bottom: femr::design::RcBarLayer {
            count: bottom.0,
            dia_mm: f64::from(bottom.1),
        },
        top: femr::design::RcBarLayer {
            count: top.0,
            dia_mm: f64::from(top.1),
        },
        fck_pa: 30.0e6,
        fyk_pa: 500.0e6,
    };
    femr::design::rc_beam_capacity(&input, &pack).ok()
}

/// Computes Eurocode 2 design flexural resistance `M_Rd` (`kN·m`) and support end-zone shear
/// link resistance `V_Rd,s` (`kN`, `cot(theta) = 1.0`, two-leg links) through
/// `femr::design::rc_beam_capacity` (Concrete C30/37, B500B, `eurocode-generic` pack).
///
/// Returns `(m_rd_knm, v_rds_kn)` for a rectangular beam section of width `width_mm`, depth
/// `depth_mm`, nominal concrete cover `cover_mm`, `bottom_bar_count` bottom bars of diameter
/// `bottom_bar_dia_mm`, and two-leg closed links of diameter `link_dia_mm` spaced at
/// `link_spacing_end_mm` in the support end-zone. No top bars are passed, so the sagging
/// resistance carries no compression steel. Invalid input or an engine error yields `(0.0, 0.0)`.
#[must_use]
pub fn ec2_beam_capacity_knm_kn(
    width_mm: f64,
    depth_mm: f64,
    cover_mm: f64,
    bottom_bar_count: u32,
    bottom_bar_dia_mm: u16,
    link_dia_mm: u16,
    link_spacing_end_mm: f64,
) -> (f64, f64) {
    if bottom_bar_count == 0 {
        return (0.0, 0.0);
    }
    let Some(cap) = ec2_engine_capacity(
        width_mm,
        depth_mm,
        cover_mm,
        (bottom_bar_count, bottom_bar_dia_mm),
        (0, bottom_bar_dia_mm),
        link_dia_mm,
        link_spacing_end_mm,
    ) else {
        return (0.0, 0.0);
    };
    let m_rd_knm = cap.sagging.m_rd_nm * 1.0e-3;
    if !m_rd_knm.is_finite() || m_rd_knm <= 0.0 {
        return (0.0, 0.0);
    }
    (m_rd_knm, cap.v_rd_s_n * 1.0e-3)
}

/// Computes Eurocode 2 hogging design flexural resistance `M_Rd,neg` (`kN·m`) from the top
/// tension reinforcement (`top_bar_count` bars of `top_bar_dia_mm`) through
/// `femr::design::rc_beam_capacity`. No bottom bars are passed (no compression steel), and the
/// shear link spacing is the scheduled end-zone spacing, which does not affect flexure. Invalid
/// input or an engine error yields `0.0`.
#[must_use]
pub fn ec2_beam_hogging_capacity_knm(
    width_mm: f64,
    depth_mm: f64,
    cover_mm: f64,
    top_bar_count: u32,
    top_bar_dia_mm: u16,
    link_dia_mm: u16,
) -> f64 {
    if top_bar_count == 0 {
        return 0.0;
    }
    ec2_engine_capacity(
        width_mm,
        depth_mm,
        cover_mm,
        (0, top_bar_dia_mm),
        (top_bar_count, top_bar_dia_mm),
        link_dia_mm,
        BEAM_LINK_END_SPACING_MM,
    )
    .map_or(0.0, |cap| {
        let m = cap.hogging.m_rd_nm * 1.0e-3;
        if m.is_finite() { m.max(0.0) } else { 0.0 }
    })
}

fn extract_beam_section_mm(payload: Option<&NodePayload>) -> (f64, f64) {
    match payload {
        Some(NodePayload::BoxSolid { size, .. }) => {
            let w_mm = size[0].abs().min(size[1].abs()) * 1_000.0;
            let h_mm = size[2].abs() * 1_000.0;
            if w_mm > 50.0 && h_mm > 50.0 {
                (w_mm, h_mm)
            } else {
                (300.0, 550.0)
            }
        }
        _ => (300.0, 550.0),
    }
}

/// Computes Eurocode 2 `(M_Rd,pos, M_Rd,neg, V_Rd,s)` capacities (`kN·m`, `kN·m`, `kN`) for the
/// scheduled beam reinforcement (`3 B20` top, `3 B25` bottom, `B10 @ 200 mm` end-zone links,
/// `c_nom = 40 mm`) using `payload`'s cross-section (`300 × 550 mm` fallback when `None`).
#[must_use]
pub fn beam_ec2_capacities_for_payload(payload: Option<&NodePayload>) -> (f64, f64, f64) {
    let (width_mm, depth_mm) = extract_beam_section_mm(payload);
    let cover_mm = f64::from(NOMINAL_COVER_MM);
    let (m_rd_pos, v_rds) = ec2_beam_capacity_knm_kn(
        width_mm,
        depth_mm,
        cover_mm,
        BEAM_BOTTOM_BAR_COUNT,
        BEAM_BOTTOM_BAR_DIA_MM,
        BEAM_LINK_DIA_MM,
        BEAM_LINK_END_SPACING_MM,
    );
    let m_rd_neg = ec2_beam_hogging_capacity_knm(
        width_mm,
        depth_mm,
        cover_mm,
        BEAM_TOP_BAR_COUNT,
        BEAM_TOP_BAR_DIA_MM,
        BEAM_LINK_DIA_MM,
    );
    (m_rd_pos, m_rd_neg, v_rds)
}

/// Computes Eurocode 2 `(M_Rd, V_Rd,s)` capacities (`kN·m`, `kN`) for the scheduled beam
/// reinforcement (`3 B25` bottom bars, `B10 @ 200 mm` end-zone links, `c_nom = 40 mm`) using
/// `payload`'s cross-section dimensions (`300 × 550 mm` fallback when `payload` is `None`).
#[must_use]
pub fn beam_ec2_capacity_for_payload(payload: Option<&NodePayload>) -> (f64, f64) {
    let (m_rd_pos, _, v_rds) = beam_ec2_capacities_for_payload(payload);
    (m_rd_pos, v_rds)
}

/// Transforms a member-local `[x, y, z]` coordinate from [`RebarCage3D`] into world meters.
#[inline]
#[must_use]
pub fn cage_point_to_world(
    world_origin: [f64; 3],
    swap_xy_axes: bool,
    local_pt: [f64; 3],
) -> [f32; 3] {
    let (lx, ly) = if swap_xy_axes {
        (local_pt[1], local_pt[0])
    } else {
        (local_pt[0], local_pt[1])
    };
    [
        (world_origin[0] + lx) as f32,
        (world_origin[1] + ly) as f32,
        (world_origin[2] + local_pt[2]) as f32,
    ]
}

#[inline]
fn round_mass_1dp(mass_kg: f64) -> f64 {
    (mass_kg * 10.0).round() / 10.0
}

fn bar_diameter_mm(cage: &RebarCage3D, bar_mark: &str, type_size: &str) -> u16 {
    if let Some(bar) = cage.bars.iter().find(|b| b.bar_mark == bar_mark) {
        return bar.diameter_mm;
    }
    let digits: String = type_size
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .collect();
    digits.parse::<u16>().unwrap_or(0)
}

fn build_mark_summaries(
    cage: &RebarCage3D,
    bbs: &BarBendingSchedule,
    is_beam: bool,
) -> Vec<RebarMarkSummary> {
    bbs.lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let d_mm = bar_diameter_mm(cage, &line.bar_mark, &line.type_size);
            let raw_mass_kg = f64::from(line.total_bars)
                * (f64::from(line.cutting_length_mm) / 1_000.0)
                * REBAR_MASS_FACTOR_KG_PER_M_MM2
                * f64::from(d_mm).powi(2);
            let row_mass_kg = round_mass_1dp(raw_mass_kg);
            let (role, spacing_note) = match (is_beam, line.bar_mark.as_str()) {
                (true, "01") => ("Top", None),
                (true, "02") => ("Bottom", None),
                (true, _) => ("Links", Some("@200/250")),
                (false, "01") => ("Main", None),
                (false, _) => ("Links", Some("@100/200")),
            };
            RebarMarkSummary {
                bar_mark: format!("{:02}", idx + 1),
                role,
                type_size: line.type_size.clone(),
                shape_code: line.shape_code.clone(),
                count: line.total_bars,
                cutting_length_mm: line.cutting_length_mm,
                total_mass_kg: row_mass_kg,
                spacing_note,
            }
        })
        .collect()
}

fn extract_member_ref(name: &str, prefix: &str, node_id: u64) -> String {
    if let Some(tok) = name.split_whitespace().last()
        && tok.starts_with(prefix)
        && tok.len() <= 10
    {
        return tok.to_owned();
    }
    format!("{prefix}-{node_id:03}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;

    #[test]
    fn ec2_beam_capacity_matches_scheduled_3b25_and_b10_at_200_links() -> Result<(), AppError> {
        let (m_rd_knm, v_rds_kn) = ec2_beam_capacity_knm_kn(
            300.0,
            550.0,
            f64::from(NOMINAL_COVER_MM),
            BEAM_BOTTOM_BAR_COUNT,
            BEAM_BOTTOM_BAR_DIA_MM,
            BEAM_LINK_DIA_MM,
            BEAM_LINK_END_SPACING_MM,
        );
        assert!(
            (m_rd_knm - 271.941).abs() < 0.05,
            "expected M_Rd ≈ 271.9 kN·m, got {m_rd_knm}"
        );
        assert!(
            (v_rds_kn - 149.823).abs() < 0.1,
            "expected V_Rd,s ≈ 149.8 kN, got {v_rds_kn}"
        );

        let test_m_ed_pos_knm = 74.7_f64;
        let test_m_ed_neg_knm = -64.2_f64;
        let test_v_ed_kn = 92.6_f64;
        let m_dc = test_m_ed_pos_knm / m_rd_knm;
        let v_dc = test_v_ed_kn / v_rds_kn;
        assert_eq!(format!("{m_rd_knm:.1}"), "271.9");
        assert_eq!(format!("{v_rds_kn:.1}"), "149.8");
        assert_eq!(format!("{m_dc:.2}"), "0.27");
        assert_eq!(format!("{v_dc:.2}"), "0.62");

        let state = AppState::with_demo_scene()?;
        let b201 = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Beam B-201")
            .ok_or_else(|| AppError::InvalidInput("missing Beam B-201".to_owned()))?;
        let (b201_m_rd, b201_m_rd_neg, b201_v_rds) =
            beam_ec2_capacities_for_payload(Some(&b201.payload));
        assert!((b201_m_rd - m_rd_knm).abs() < 1.0e-9);
        assert!((b201_v_rds - v_rds_kn).abs() < 1.0e-9);
        assert!(
            (b201_m_rd_neg - 184.327).abs() < 0.05,
            "expected hogging M_Rd,neg ≈ 184.3 kN·m, got {b201_m_rd_neg}"
        );
        let m_neg_dc = test_m_ed_neg_knm.abs() / b201_m_rd_neg;
        assert_eq!(format!("{b201_m_rd_neg:.1}"), "184.3");
        assert_eq!(format!("{m_neg_dc:.2}"), "0.35");
        Ok(())
    }

    #[test]
    fn bs8666_row_masses_reconcile_exactly_with_total_mass() -> Result<(), AppError> {
        let state = AppState::with_demo_scene()?;
        for target_name in ["Beam B-201", "Column C-101"] {
            let node = state
                .bus
                .graph()
                .nodes()
                .values()
                .find(|n| n.name == target_name)
                .ok_or_else(|| AppError::InvalidInput(format!("missing {target_name}")))?;
            let sched = build_member_rebar_schedule(node)?.ok_or_else(|| {
                AppError::InvalidInput(format!("missing rebar schedule for {target_name}"))
            })?;

            let mut row_sum_kg = 0.0_f64;
            for (idx, mark) in sched.marks.iter().enumerate() {
                assert_eq!(
                    mark.bar_mark,
                    format!("{:02}", idx + 1),
                    "{target_name} should use unique sequential BS 8666 bar marks"
                );
                assert!(
                    mark.cutting_length_mm <= 12_000,
                    "{target_name} mark {} cut length {} mm exceeded 12,000 mm stock length",
                    mark.bar_mark,
                    mark.cutting_length_mm
                );
                let d_mm: u16 = mark
                    .type_size
                    .chars()
                    .skip_while(|c| !c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .map_err(|_| {
                        AppError::InvalidInput(format!("invalid type_size {}", mark.type_size))
                    })?;
                let expected_raw = f64::from(mark.count)
                    * (f64::from(mark.cutting_length_mm) / 1_000.0)
                    * REBAR_MASS_FACTOR_KG_PER_M_MM2
                    * f64::from(d_mm).powi(2);
                let expected_row = round_mass_1dp(expected_raw);
                assert!(
                    (mark.total_mass_kg - expected_row).abs() < 1.0e-9,
                    "{target_name} mark {} mass {} != expected {}",
                    mark.bar_mark,
                    mark.total_mass_kg,
                    expected_row
                );
                row_sum_kg += mark.total_mass_kg;
            }
            if target_name == "Beam B-201" {
                assert!(
                    sched.marks.iter().filter(|m| m.role == "Top").count() >= 2,
                    "expected 18 m Beam B-201 top bars to split into lap-spliced stock cuts"
                );
                assert!(
                    sched.marks.iter().filter(|m| m.role == "Bottom").count() >= 2,
                    "expected 18 m Beam B-201 bottom bars to split into lap-spliced stock cuts"
                );
            }

            let rounded_row_sum = round_mass_1dp(row_sum_kg);
            assert!(
                (sched.total_mass_kg - rounded_row_sum).abs() < 1.0e-9,
                "{target_name} total_mass_kg {} != row sum {}",
                sched.total_mass_kg,
                rounded_row_sum
            );
            assert_eq!(
                format!("{:.1}", sched.total_mass_kg),
                format!("{rounded_row_sum:.1}")
            );
        }
        Ok(())
    }
}
