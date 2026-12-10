//! Bridge connecting [`AppState`] to the `dioxus-native` 3D viewport widget with zero-readback GPU compositing and a CPU fallback.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use aecr::coordination::{ClashStatus, DisciplineTag};
use aecr::timeliner::ElementTimelineState;
use aecr_ai::SpatialDiffSession;
use aecr_arch::WallSpec;
use aecr_pig::{
    ActorId, CadrGeometryCache, ElementGuid, NodalDisplacementRecord, NodeId, NodePayload,
    PigSnapshot, VerificationPipeline,
};
use aecr_sync::PresenceFrame;
use aecr_view::{
    FACE_MAX_X, FACE_MAX_Y, FACE_MAX_Z, INSTANCE_FLAG_HIDDEN, LightingConfig, OrbitCamera,
    OverlayState, RenderMode, SceneBuilder, SceneMesh, SectionBox, VisibilityMode,
    evaluate_architectural_shading, is_hidden_flag,
};
use anyrender::{AntiAliasing, Paint, PaintScene, RenderContext, ResourceId, Scene};
use blitz_dom::node::ComputedStyles;
use dioxus_native::Widget;
use kurbo::{Affine, Rect};
use numr::runtime::cpu::{CpuDevice, CpuRuntime};
use peniko::{Blob, Color, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageSampler};
use serde::Deserialize as _;
use wgpu_context::DeviceHandle;

use crate::authoring::AuthoringTool;
use crate::civil_detail::{CivilSurfaceKind, meridian_civil_site};
use crate::electrical_detail::{ElectricalElementKind, meridian_electrical_system};
use crate::gpu_compositor::{GpuCompositor, InstanceBatch, MeshSlice, PointCloudTilePayload};
use crate::mep_detail::{MepElementKind, meridian_mep_system};
use crate::rebar_detail::{
    MemberRebarSchedule, build_member_rebar_schedule, cage_point_to_world,
    should_render_cage_for_node,
};
use crate::state::{AppState, AppearanceProfile, AppearanceRule, LightingPreset, ThemeMode};
use crate::thermal_detail::{
    ThermalOrientation, meridian_thermal_envelope, thermal_heat_gain_color,
};

const DARK_CLEAR_RGBA_U8: [u8; 4] = [13, 17, 23, 255];
const LIGHT_CLEAR_RGBA_U8: [u8; 4] = [241, 245, 249, 255];

/// High-visibility diagnostic magenta RGBA (`[0.92, 0.14, 0.72, 1.0]`) rendered when an element's
/// family or material identifier is missing instead of silently drawing blank or transparent.
#[must_use]
pub const fn diagnostic_missing_material_rgba() -> [f32; 4] {
    [0.92, 0.14, 0.72, 1.0]
}

/// Active parametric family placement ghost descriptor for live 3D viewport preview.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyPlacementGhost {
    /// Active parametric family identifier.
    pub family_id: String,
    /// Parametric category slug.
    pub category: String,
    /// Preview world origin `[x, y, z]` in meters.
    pub origin: [f32; 3],
    /// Effective `[width_m, depth_m, height_m]` extents in meters.
    pub dimensions_m: [f32; 3],
    /// Z-axis placement rotation in radians around `origin.xy`.
    pub rotation_rad: f32,
}

/// Role of an element within the currently focused clash pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClashPairRole {
    /// First interfering element in the active clash pair (highlighted solid crimson red).
    ElementA,
    /// Second interfering element in the active clash pair (highlighted solid vivid cyan).
    ElementB,
}

/// Host-coordinate AABB summary geometry for a federated external linked element.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkedSummaryBox {
    /// Owning [`aecr::coordination::LinkedModel`] identifier.
    pub link_id: String,
    /// Persistent element IFC GlobalId.
    pub guid: ElementGuid,
    /// Owning engineering discipline tag.
    pub discipline: DisciplineTag,
    /// Minimum AABB corner `[x, y, z]` in host world meters.
    pub aabb_min: [f64; 3],
    /// Maximum AABB corner `[x, y, z]` in host world meters.
    pub aabb_max: [f64; 3],
    /// Whether this element participates in a tracked clash.
    pub participates_in_clash: bool,
    /// Role in the currently focused clash pair, if any.
    pub active_clash_role: Option<ClashPairRole>,
}

/// 3D clash intersection marker captured for live coordination rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct ClashMarker {
    /// Stable clash identifier (for example, `"CLASH-0001"`).
    pub id: String,
    /// World-space 3D interference midpoint `[x, y, z]` in meters.
    pub point: [f64; 3],
    /// Current coordination workflow status.
    pub status: ClashStatus,
    /// Whether this clash is currently selected/focused in the studio.
    pub selected: bool,
}

/// Screen-space projected cursor badge for a remote collaborator's live presence frame.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerCursorPin {
    /// Remote collaborator actor identifier.
    pub actor_id: ActorId,
    /// Human-readable collaborator display name shown in the viewport badge.
    pub display_name: String,
    /// Collaborator accent color `[r, g, b, a]`.
    pub color_rgba: [u8; 4],
    /// Projected horizontal position in logical viewport pixels.
    pub x_px: f64,
    /// Projected vertical position in logical viewport pixels.
    pub y_px: f64,
    /// Whether the projected point lies in front of the camera and inside viewport bounds.
    pub visible: bool,
}

/// Unified tessellated triangle mesh ready for GPU upload or verification.
///
/// Combines `SceneBuilder` B-Rep solids, `CustomJson` parametric families, active
/// reinforcement steel bars, active discipline geometry, and coordination clash markers,
/// with all coordinates pre-shifted by `origin_shift_m` in `f64`.
#[derive(Debug, Clone)]
pub struct UnifiedSceneMesh {
    /// Packed `xyz` vertex positions in meters relative to `origin_shift_m`.
    pub positions: Vec<f32>,
    /// Packed `xyz` unit normals.
    pub normals: Vec<f32>,
    /// Triangle vertex indices (`opaque_index_count` opaque followed by translucent indices).
    pub indices: Vec<i32>,
    /// Count of leading indices belonging to opaque geometry (`indices[..opaque_index_count]`).
    pub opaque_index_count: u32,
    /// Per-vertex instance index (`0..instance_nodes.len()`).
    pub vertex_instance: Vec<i32>,
    /// Packed column-major `4x4` per-instance model matrices.
    pub instance_transforms: Vec<f32>,
    /// Per-instance PIG [`NodeId`] (`NodeId(0)` for synthetic overlay instances).
    pub instance_nodes: Vec<NodeId>,
    /// Per-instance base RGBA color (`rgb` tint and `alpha` opacity).
    pub instance_colors: Vec<[f32; 4]>,
    /// Per-instance PBR material parameters `[roughness, metallic, normal_strength, 1.0]`.
    pub instance_pbr: Vec<[f32; 4]>,
    /// Contiguous `u32` triangle indices consumed by hardware instanced draws.
    pub instanced_indices: Vec<u32>,
    /// Prototype index slices inside [`Self::instanced_indices`].
    pub mesh_slices: Vec<MeshSlice>,
    /// Hardware instanced draw batches pairing [`MeshSlice`] entries with contiguous instances.
    pub instance_batches: Vec<InstanceBatch>,
    /// Geodetic `f64` world origin shift applied before narrowing coordinates to `f32`.
    pub origin_shift_m: [f64; 3],
}

impl UnifiedSceneMesh {
    /// Returns `true` when the unified mesh contains zero triangle indices.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Immutable frame snapshot synchronized from [`AppState`] into [`AecrViewportWidget`].
#[derive(Debug, Clone)]
pub struct ViewportSnapshot {
    /// Committed PIG snapshot at the active revision.
    pub snapshot: PigSnapshot,
    /// Evaluated B-Rep solid cache.
    pub cadr_cache: CadrGeometryCache,
    /// Active AI Spatial Diff Staging session.
    pub diff_session: SpatialDiffSession,
    /// Active 3-tier verification pipeline.
    pub verification: VerificationPipeline,
    /// Currently selected PIG node identifiers.
    pub selected: BTreeSet<NodeId>,
    /// Per-node resolved visual [`OverlayState`] matching `aecr-view` priority order.
    pub overlay_states: BTreeMap<NodeId, OverlayState>,
    /// Active O(1) isolate/hide visibility filter.
    pub visibility: VisibilityMode,
    /// Active Z-up orbit camera.
    pub camera: OrbitCamera,
    /// Active viewport shading/overlay mode.
    pub render_mode: RenderMode,
    /// Active architectural lighting preset (`Daylight`, `Overcast`, or `GoldenHour`).
    pub lighting_preset: LightingPreset,
    /// Optional astronomical Z-up ENU sun direction override replacing `LightingConfig::sun_direction`.
    pub sun_dir_override: Option<[f32; 3]>,
    /// Six-plane axis-aligned section box.
    pub section_box: SectionBox,
    /// Whether `section_box` clipping is enabled.
    pub section_enabled: bool,
    /// Whether FEA displacement/utilization color overlay is active.
    pub analysis_overlay: bool,
    /// Active structural load-case label used to select FEA nodal displacements.
    pub active_load_case: String,
    /// Solved structural nodal displacements from the latest [`aecr_pig::Tier2Report`].
    pub nodal_displacements: Vec<NodalDisplacementRecord>,
    /// Whether live 3D rebar cages and X-ray concrete shells are active.
    pub show_rebar_cages: bool,
    /// Whether live 3D MEP ductwork, chilled water piping, and fire risers are active.
    pub show_mep_systems: bool,
    /// Whether live 3D civil TIN terrain, road corridor, and OSD pond are active.
    pub show_civil_site: bool,
    /// Whether live 3D electrical switchgear, rising busbar, cable trays, and LED panels are active.
    pub show_electrical: bool,
    /// Whether live 3D thermal envelope OTTV/RTTV facade heat-gain shading is active.
    pub show_thermal_envelope: bool,
    /// Whether live 3D linked coordination geometry and clash intersection markers are active.
    pub show_clash_markers: bool,
    /// Whether 4D TimeLiner construction-phase RGBA overrides are active.
    pub show_timeliner_4d: bool,
    /// Active 4D TimeLiner simulation day (`0.0..=project_duration_days`).
    pub timeliner_day: f64,
    /// Per-element 4D construction timeline states evaluated at [`Self::timeliner_day`].
    pub timeliner_states: BTreeMap<ElementGuid, ElementTimelineState>,
    /// Currently selected / focused clash record identifier.
    pub selected_clash_id: Option<String>,
    /// Element A GUID of the currently focused clash, if any.
    pub active_clash_guid_a: Option<ElementGuid>,
    /// Element B GUID of the currently focused clash, if any.
    pub active_clash_guid_b: Option<ElementGuid>,
    /// World-space 3D bounding box `(min, max)` in meters around the active clash volume.
    pub active_clash_volume: Option<([f64; 3], [f64; 3])>,
    /// Active Appearance Profiler preset for per-element RGBA overrides.
    pub appearance_profile: AppearanceProfile,
    /// Custom per-category RGBA override rules evaluated by the Appearance Profiler.
    pub appearance_rules: Vec<AppearanceRule>,
    /// Active external linked-model summary geometry transformed into host coordinates.
    pub linked_summary: Vec<LinkedSummaryBox>,
    /// Active 3D clash intersection markers from `clash_session`.
    pub clash_markers: Vec<ClashMarker>,
    /// Projected screen-space collaborator cursor pins from active [`AppState::peer_presences`].
    pub peer_cursors: Vec<PeerCursorPin>,
    /// Active UI color theme driving viewport backdrop and grid palette.
    pub theme: ThemeMode,
    /// Active authoring tool (used for live 3D ghost solid preview).
    pub active_tool: AuthoringTool,
    /// First-click world anchor `[x, y, z]` in meters for active two-click authoring.
    pub pending_start: Option<[f64; 3]>,
    /// Live cursor world point `[x, y, z]` in meters for active authoring preview.
    pub preview_cursor: Option<[f64; 3]>,
    /// Most recent CAD snap point `[x, y, z]` in meters.
    pub last_snap_point: Option<[f64; 3]>,
    /// Active `PlaceFamily` 3D placement ghost preview at the cursor.
    pub family_ghost: Option<FamilyPlacementGhost>,
    /// Geodetic world-origin shift in meters subtracted before narrowing coordinates to `f32`.
    pub origin_shift_m: [f64; 3],
    /// Active RTE GPU point-cloud tile payloads streamed into [`GpuCompositor`].
    pub point_cloud_tiles: Vec<Arc<PointCloudTilePayload>>,
    /// Monotonic counter bumped whenever streamed point-cloud tiles or colors change.
    pub point_cloud_revision: u64,
    /// Monotonic counter bumped only when PIG geometry, nodes, or transforms change.
    pub geometry_revision: u64,
    /// Monotonic counter bumped when selection, verification, clash, or diff overlays change.
    pub overlay_revision: u64,
    /// Monotonic revision counter bumped on every visual change.
    pub scene_revision: u64,
}

impl ViewportSnapshot {
    /// Captures a [`ViewportSnapshot`] from `state`.
    #[must_use]
    pub fn from_state(state: &AppState) -> Self {
        let clash_items = build_clash_snapshot_items(state);
        let active_clash = state.active_clash();
        let show_timeliner_4d = state.shows_timeliner_4d();
        let timeliner_states = if show_timeliner_4d {
            state.evaluate_timeliner_frame().element_states
        } else {
            BTreeMap::new()
        };
        let (vp_w, vp_h) = state.viewport_size;
        let peer_cursors = project_peer_cursors(
            &state.camera,
            &state.peer_presences,
            f64::from(vp_w.max(1)),
            f64::from(vp_h.max(1)),
        );
        Self {
            snapshot: state.bus.snapshot(),
            cadr_cache: state.cadr_cache.clone(),
            diff_session: state.diff_session.clone(),
            verification: state.verification.clone(),
            selected: state.selected.clone(),
            overlay_states: state.overlay_states.clone(),
            visibility: state.visibility.clone(),
            camera: state.camera,
            render_mode: state.render_mode,
            lighting_preset: state.lighting_preset,
            sun_dir_override: state.sun_path.enabled.then_some(state.sun_path.sun_dir),
            section_box: state.section_box,
            section_enabled: state.section_enabled,
            analysis_overlay: state.analysis_overlay,
            active_load_case: state.active_load_case.clone(),
            nodal_displacements: state
                .last_tier2_report
                .as_ref()
                .map(|report| report.nodal_displacements.clone())
                .unwrap_or_default(),
            show_rebar_cages: state.show_rebar_cages,
            show_mep_systems: state.show_mep_systems,
            show_civil_site: state.show_civil_site,
            show_electrical: state.show_electrical,
            show_thermal_envelope: state.show_thermal_envelope,
            show_clash_markers: state.shows_clash_markers(),
            show_timeliner_4d,
            timeliner_day: state.timeliner_day,
            timeliner_states,
            selected_clash_id: active_clash.map(|c| c.id.clone()),
            active_clash_guid_a: active_clash.map(|c| c.guid_a.clone()),
            active_clash_guid_b: active_clash.map(|c| c.guid_b.clone()),
            active_clash_volume: clash_items.active_clash_volume,
            appearance_profile: state.appearance_profile,
            appearance_rules: state.appearance_rules.clone(),
            linked_summary: clash_items.linked_summary,
            clash_markers: clash_items.clash_markers,
            peer_cursors,
            theme: state.theme,
            active_tool: state.authoring.active_tool,
            pending_start: state.authoring.pending_start,
            preview_cursor: state.authoring.preview_cursor,
            last_snap_point: state.authoring.last_snap.map(|s| s.point),
            family_ghost: build_family_ghost_from_state(state),
            origin_shift_m: state.effective_origin_shift_m(),
            point_cloud_tiles: state.point_cloud_tiles.clone(),
            point_cloud_revision: state.point_cloud_revision,
            geometry_revision: state.geometry_revision,
            overlay_revision: state.overlay_revision,
            scene_revision: state.scene_revision,
        }
    }

    /// Builds a [`SceneMesh`] using this snapshot's geodetic [`Self::origin_shift_m`].
    pub(crate) fn build_scene_mesh(&self) -> Result<SceneMesh<CpuRuntime>, aecr_view::ViewError> {
        SceneBuilder::new(&self.snapshot, &self.cadr_cache)
            .with_diff_session(&self.diff_session)
            .with_verification(&self.verification)
            .with_selected(&self.selected)
            .with_origin_shift(self.origin_shift_m)
            .build::<CpuRuntime>(&CpuDevice::new())
    }
}

struct ClashSnapshotItems {
    linked_summary: Vec<LinkedSummaryBox>,
    clash_markers: Vec<ClashMarker>,
    active_clash_volume: Option<([f64; 3], [f64; 3])>,
}

fn build_clash_snapshot_items(state: &AppState) -> ClashSnapshotItems {
    let clashes = state.clash_session.clashes();
    let mut clashing_keys: BTreeSet<(&str, &ElementGuid)> = BTreeSet::new();
    for rec in clashes {
        if rec.status != ClashStatus::Resolved {
            clashing_keys.insert((rec.link_a.as_str(), &rec.guid_a));
            clashing_keys.insert((rec.link_b.as_str(), &rec.guid_b));
        }
    }

    let active_clash = state.active_clash();
    let active_id = active_clash.map(|c| c.id.as_str());
    let mut aabb_a: Option<([f64; 3], [f64; 3])> = None;
    let mut aabb_b: Option<([f64; 3], [f64; 3])> = None;

    let bounds_empty = state.world_bounds.is_empty();
    let wb_min = state.world_bounds.min;
    let wb_max = state.world_bounds.max;
    let mut linked_summary = Vec::new();
    for link in &state.linked_models {
        if link.id == "LINK-ARCH" {
            continue;
        }
        for elem in &link.elements {
            let participates = clashing_keys.contains(&(link.id.as_str(), &elem.guid));
            let active_role = active_clash.and_then(|rec| {
                if rec.link_a == link.id && rec.guid_a == elem.guid {
                    aabb_a = Some((elem.aabb_min, elem.aabb_max));
                    Some(ClashPairRole::ElementA)
                } else if rec.link_b == link.id && rec.guid_b == elem.guid {
                    aabb_b = Some((elem.aabb_min, elem.aabb_max));
                    Some(ClashPairRole::ElementB)
                } else {
                    None
                }
            });
            let overlaps_host = bounds_empty
                || (elem.aabb_max[0] >= wb_min[0] - 1.0
                    && elem.aabb_min[0] <= wb_max[0] + 1.0
                    && elem.aabb_max[1] >= wb_min[1] - 1.0
                    && elem.aabb_min[1] <= wb_max[1] + 1.0
                    && elem.aabb_max[2] >= wb_min[2] - 1.0
                    && elem.aabb_min[2] <= wb_max[2] + 0.5);
            if participates || active_role.is_some() || overlaps_host {
                linked_summary.push(LinkedSummaryBox {
                    link_id: link.id.clone(),
                    guid: elem.guid.clone(),
                    discipline: link.discipline.clone(),
                    aabb_min: elem.aabb_min,
                    aabb_max: elem.aabb_max,
                    participates_in_clash: participates,
                    active_clash_role: active_role,
                });
            }
        }
    }

    let active_clash_volume = active_clash.map(|rec| {
        let p = rec.clash_point;
        let min_half = 0.34_f64;
        if let (Some((amin, amax)), Some((bmin, bmax))) = (aabb_a, aabb_b) {
            let mut vmin = [0.0_f64; 3];
            let mut vmax = [0.0_f64; 3];
            for axis in 0..3 {
                let lo = amin[axis].max(bmin[axis]);
                let hi = amax[axis].min(bmax[axis]);
                if hi > lo + 0.05 {
                    let mid = 0.5 * (lo + hi);
                    let half = (0.5 * (hi - lo) + 0.12).max(min_half);
                    vmin[axis] = mid - half;
                    vmax[axis] = mid + half;
                } else {
                    vmin[axis] = p[axis] - min_half;
                    vmax[axis] = p[axis] + min_half;
                }
            }
            (vmin, vmax)
        } else {
            (
                [p[0] - min_half, p[1] - min_half, p[2] - min_half],
                [p[0] + min_half, p[1] + min_half, p[2] + min_half],
            )
        }
    });

    let clash_markers = clashes
        .iter()
        .map(|rec| ClashMarker {
            id: rec.id.clone(),
            point: rec.clash_point,
            status: rec.status,
            selected: active_id == Some(rec.id.as_str()),
        })
        .collect();

    ClashSnapshotItems {
        linked_summary,
        clash_markers,
        active_clash_volume,
    }
}

fn build_family_ghost_from_state(state: &AppState) -> Option<FamilyPlacementGhost> {
    if state.authoring.active_tool != AuthoringTool::PlaceFamily {
        return None;
    }
    let cursor = state.authoring.preview_cursor?;
    let (family_id, category, dimensions_m) = state.active_family_ghost_spec()?;
    let z_m = state.placement_level_z_m() + f64::from(state.placement_offset_mm) * 0.001;
    let shift = state.effective_origin_shift_m();
    Some(FamilyPlacementGhost {
        family_id,
        category,
        origin: [
            (cursor[0] - shift[0]) as f32,
            (cursor[1] - shift[1]) as f32,
            (z_m - shift[2]) as f32,
        ],
        dimensions_m,
        rotation_rad: f64::from(state.placement_rotation_deg % 360).to_radians() as f32,
    })
}

/// Sanitizes a display DPI scale factor, falling back to `1.0` for non-finite or non-positive values.
#[inline]
#[must_use]
pub fn sanitize_scale_factor(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// Converts physical framebuffer pixel dimensions `(phys_w, phys_h)` to logical CSS pixels at `scale`.
///
/// Non-zero physical dimensions clamp to at least `1` logical pixel so ray-picking and projection
/// denominators never divide by zero.
#[must_use]
pub fn physical_to_logical_size(phys_w: u32, phys_h: u32, scale: f64) -> (u32, u32) {
    let s = sanitize_scale_factor(scale);
    let lw = if phys_w == 0 {
        0
    } else {
        ((f64::from(phys_w) / s).round().max(1.0) as u32).max(1)
    };
    let lh = if phys_h == 0 {
        0
    } else {
        ((f64::from(phys_h) / s).round().max(1.0) as u32).max(1)
    };
    (lw, lh)
}

/// Converts logical CSS pointer coordinates `(x, y)` to physical framebuffer coordinates at `scale`.
#[inline]
#[must_use]
pub fn logical_to_physical_coords(x: f64, y: f64, scale: f64) -> (f64, f64) {
    let s = sanitize_scale_factor(scale);
    (x * s, y * s)
}

/// Thread-safe shared state between Dioxus reactive components and [`AecrViewportWidget`].
#[derive(Debug)]
pub struct ViewportBridgeState {
    /// Latest synchronized [`ViewportSnapshot`].
    pub latest: ViewportSnapshot,
    /// Last painted **logical** CSS pixel dimensions `(width, height)` aligned with pointer events.
    pub last_size: (u32, u32),
    /// Last painted physical framebuffer dimensions `(width, height)` reported by Blitz layout.
    pub last_physical_size: (u32, u32),
    /// Last observed HiDPI display scale factor (`1.0`, `1.25`, `1.5`, `2.0`, ...).
    pub scale_factor: f64,
    /// Whether [`AecrViewportWidget::paint`] has observed an actual layout size yet.
    pub has_painted: bool,
    /// Whether a redraw is pending for the next paint cycle.
    pub dirty: bool,
}

/// Shared handle to [`ViewportBridgeState`].
pub type SharedViewportBridge = Arc<Mutex<ViewportBridgeState>>;

/// Creates a [`SharedViewportBridge`] initialized from `state`.
#[must_use]
pub fn new_shared_bridge(state: &AppState) -> SharedViewportBridge {
    let scale = sanitize_scale_factor(state.viewport_scale_factor);
    let phys_w = ((f64::from(state.viewport_size.0) * scale).round().max(1.0) as u32).max(1);
    let phys_h = ((f64::from(state.viewport_size.1) * scale).round().max(1.0) as u32).max(1);
    Arc::new(Mutex::new(ViewportBridgeState {
        latest: ViewportSnapshot::from_state(state),
        last_size: state.viewport_size,
        last_physical_size: (phys_w, phys_h),
        scale_factor: scale,
        has_painted: false,
        dirty: true,
    }))
}

/// Reads the last observed HiDPI display scale factor from `bridge`.
#[must_use]
pub fn bridge_scale_factor(bridge: &SharedViewportBridge) -> f64 {
    bridge
        .lock()
        .ok()
        .map_or(1.0, |guard| sanitize_scale_factor(guard.scale_factor))
}

/// Updates `bridge` with the latest [`ViewportSnapshot`] from `state`.
pub fn sync_bridge(bridge: &SharedViewportBridge, state: &AppState) {
    let next_ghost = build_family_ghost_from_state(state);
    if let Ok(mut guard) = bridge.lock()
        && (guard.latest.scene_revision != state.scene_revision
            || guard.latest.geometry_revision != state.geometry_revision
            || guard.latest.overlay_revision != state.overlay_revision
            || guard.latest.visibility != state.visibility
            || guard.latest.theme != state.theme
            || guard.latest.show_rebar_cages != state.show_rebar_cages
            || guard.latest.show_mep_systems != state.show_mep_systems
            || guard.latest.show_civil_site != state.show_civil_site
            || guard.latest.show_electrical != state.show_electrical
            || guard.latest.show_thermal_envelope != state.show_thermal_envelope
            || guard.latest.show_clash_markers != state.shows_clash_markers()
            || guard.latest.show_timeliner_4d != state.shows_timeliner_4d()
            || (guard.latest.timeliner_day - state.timeliner_day).abs() > 1e-6
            || guard.latest.selected_clash_id != state.selected_clash_id
            || guard.latest.appearance_profile != state.appearance_profile
            || guard.latest.appearance_rules != state.appearance_rules
            || guard.latest.section_enabled != state.section_enabled
            || guard.latest.section_box != state.section_box
            || guard.latest.analysis_overlay != state.analysis_overlay
            || guard.latest.active_load_case != state.active_load_case
            || guard.latest.nodal_displacements.len()
                != state
                    .last_tier2_report
                    .as_ref()
                    .map_or(0, |report| report.nodal_displacements.len())
            || guard.latest.active_tool != state.authoring.active_tool
            || guard.latest.pending_start != state.authoring.pending_start
            || guard.latest.preview_cursor != state.authoring.preview_cursor
            || guard.latest.family_ghost != next_ghost
            || guard.latest.origin_shift_m != state.effective_origin_shift_m()
            || guard.latest.point_cloud_tiles.len() != state.point_cloud_tiles.len()
            || guard.latest.point_cloud_revision != state.point_cloud_revision)
    {
        guard.latest = ViewportSnapshot::from_state(state);
        guard.dirty = true;
    }
}

/// Reads the last painted viewport dimensions from `bridge`.
#[must_use]
pub fn bridge_size(bridge: &SharedViewportBridge) -> Option<(u32, u32)> {
    bridge.lock().ok().map(|guard| guard.last_size)
}

/// Reads the viewport dimensions from `bridge` only after [`AecrViewportWidget::paint`] has run.
#[must_use]
pub fn bridge_painted_size(bridge: &SharedViewportBridge) -> Option<(u32, u32)> {
    bridge
        .lock()
        .ok()
        .and_then(|guard| guard.has_painted.then_some(guard.last_size))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RebarXrayRole {
    Opaque,
    FrameMember,
    SuspendedSlab,
    CoreWall,
}

/// Tessellated CPU scene buffers cached across camera and overlay updates keyed on
/// `geometry_revision`.
struct CachedCpuScene {
    geometry_revision: u64,
    origin_shift_m: [f64; 3],
    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<i32>,
    vertex_instance: Vec<i32>,
    instance_transforms: Vec<f32>,
    instance_nodes: Vec<NodeId>,
    /// Optional per-instance base RGB override for multi-material parametric families.
    instance_color_overrides: Vec<Option<[f32; 3]>>,
    /// Per-instance concrete X-ray translucency role in Rebar Cage mode.
    instance_xray_roles: Vec<RebarXrayRole>,
    /// Cached 3D BS 8666 reinforcement cages for Level 01/02 RC frame members.
    rebar_cages: Vec<MemberRebarSchedule>,
    /// World-space sharp dihedral / boundary structural edges `(a, b, inst_idx)` for outlines.
    feature_edges: Vec<([f32; 3], [f32; 3], usize)>,
}

impl CachedCpuScene {
    fn build(snap: &ViewportSnapshot) -> Option<Self> {
        let mesh = snap.build_scene_mesh().ok()?;

        let mut positions: Vec<f32> = if mesh.is_empty() {
            Vec::new()
        } else {
            mesh.positions.try_to_vec().ok()?
        };
        let mut normals: Vec<f32> = if mesh.is_empty() {
            Vec::new()
        } else {
            mesh.normals.try_to_vec().ok()?
        };
        let mut indices: Vec<i32> = if mesh.is_empty() {
            Vec::new()
        } else {
            mesh.indices.try_to_vec().ok()?
        };
        let mut vertex_instance: Vec<i32> = if mesh.is_empty() {
            Vec::new()
        } else {
            mesh.vertex_instance.try_to_vec().ok()?
        };
        let mut instance_transforms: Vec<f32> = if mesh.is_empty() {
            Vec::new()
        } else {
            mesh.instance_transforms.try_to_vec().ok()?
        };
        let mut instance_nodes: Vec<NodeId> = if mesh.is_empty() {
            Vec::new()
        } else {
            mesh.instance_nodes
        };
        let mut instance_color_overrides: Vec<Option<[f32; 3]>> = vec![None; instance_nodes.len()];

        // Append tessellated 3D meshes for placed CustomJson parametric family instances
        // (Roofs, Stairs, Ramps, Balustrades, Trees, Foundations, Furniture, MEP, Openings).
        append_family_custom_json_meshes(
            &snap.snapshot,
            snap.origin_shift_m,
            &mut positions,
            &mut normals,
            &mut indices,
            &mut vertex_instance,
            &mut instance_transforms,
            &mut instance_nodes,
            &mut instance_color_overrides,
        );

        let instance_xray_roles = instance_nodes
            .iter()
            .map(|&nid| classify_rebar_xray_role(&snap.snapshot, nid))
            .collect();

        let mut rebar_cages = Vec::new();
        for node in snap.snapshot.nodes.values() {
            let is_sel = snap.selected.contains(&node.id);
            if should_render_cage_for_node(node, is_sel)
                && let Ok(Some(sched)) = build_member_rebar_schedule(node)
            {
                rebar_cages.push(sched);
            }
        }

        let feature_edges =
            extract_feature_edges(&positions, &indices, &vertex_instance, &instance_transforms);

        Some(Self {
            geometry_revision: snap.geometry_revision,
            origin_shift_m: snap.origin_shift_m,
            positions,
            normals,
            indices,
            vertex_instance,
            instance_transforms,
            instance_nodes,
            instance_color_overrides,
            instance_xray_roles,
            rebar_cages,
            feature_edges,
        })
    }

    fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    fn pack_unified_gpu_mesh(&self, snap: &ViewportSnapshot) -> UnifiedSceneMesh {
        let mut positions = self.positions.clone();
        let mut normals = self.normals.clone();
        let mut vertex_instance = self.vertex_instance.clone();
        let mut instance_transforms = self.instance_transforms.clone();
        let mut instance_nodes = self.instance_nodes.clone();

        const DEFAULT_INSTANCE_PBR: [f32; 4] = [0.45, 0.0, 1.0, 1.0];

        let default_xray_active =
            snap.show_rebar_cages || snap.show_mep_systems || snap.show_electrical;
        let mut instance_colors: Vec<[f32; 4]> = self
            .instance_nodes
            .iter()
            .enumerate()
            .map(|(idx, node_id)| {
                let base_rgb = self
                    .instance_color_overrides
                    .get(idx)
                    .copied()
                    .flatten()
                    .unwrap_or_else(|| {
                        architectural_material_color(&snap.snapshot, *node_id, idx, snap.theme)
                    });
                let xray_role = self
                    .instance_xray_roles
                    .get(idx)
                    .copied()
                    .unwrap_or(RebarXrayRole::Opaque);
                resolve_instance_rgba(snap, *node_id, base_rgb, xray_role, default_xray_active)
            })
            .collect();
        let mut instance_pbr: Vec<[f32; 4]> = self
            .instance_nodes
            .iter()
            .map(|node_id| {
                snap.snapshot
                    .bim_context
                    .material_overrides
                    .get(node_id)
                    .map_or(DEFAULT_INSTANCE_PBR, |spec| {
                        [
                            spec.roughness.clamp(0.04, 1.0),
                            spec.metallic.clamp(0.0, 1.0),
                            spec.normal_strength.clamp(0.0, 2.0),
                            1.0,
                        ]
                    })
            })
            .collect();

        let mut opaque_indices = Vec::with_capacity(self.indices.len());
        let mut alpha_indices = Vec::new();
        for tri in self.indices.as_chunks::<3>().0 {
            let Ok(i0) = usize::try_from(tri[0]) else {
                continue;
            };
            let inst_idx = vertex_instance
                .get(i0)
                .copied()
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0);
            let alpha = instance_colors.get(inst_idx).map_or(1.0, |c| c[3]);
            if alpha < 0.999 {
                alpha_indices.extend_from_slice(tri);
            } else {
                opaque_indices.extend_from_slice(tri);
            }
        }

        let shift = self.origin_shift_m;
        if snap.show_rebar_cages {
            append_rebar_bars_unified(
                self,
                snap,
                shift,
                &mut positions,
                &mut normals,
                &mut opaque_indices,
                &mut vertex_instance,
                &mut instance_transforms,
                &mut instance_nodes,
                &mut instance_colors,
            );
        }
        if snap.show_mep_systems {
            append_mep_systems_unified(
                snap.theme,
                shift,
                &mut positions,
                &mut normals,
                &mut opaque_indices,
                &mut vertex_instance,
                &mut instance_transforms,
                &mut instance_nodes,
                &mut instance_colors,
            );
        }
        if snap.show_electrical {
            append_electrical_system_unified(
                snap.theme,
                shift,
                &mut positions,
                &mut normals,
                &mut opaque_indices,
                &mut vertex_instance,
                &mut instance_transforms,
                &mut instance_nodes,
                &mut instance_colors,
            );
        }
        if snap.show_civil_site {
            append_civil_site_unified(
                snap.theme,
                shift,
                &mut positions,
                &mut normals,
                &mut opaque_indices,
                &mut alpha_indices,
                &mut vertex_instance,
                &mut instance_transforms,
                &mut instance_nodes,
                &mut instance_colors,
            );
        }
        if snap.show_thermal_envelope {
            append_thermal_envelope_unified(
                snap.theme,
                shift,
                &mut positions,
                &mut normals,
                &mut alpha_indices,
                &mut vertex_instance,
                &mut instance_transforms,
                &mut instance_nodes,
                &mut instance_colors,
            );
        }
        if snap.show_clash_markers {
            append_clash_coord_unified(
                snap,
                shift,
                &mut positions,
                &mut normals,
                &mut opaque_indices,
                &mut alpha_indices,
                &mut vertex_instance,
                &mut instance_transforms,
                &mut instance_nodes,
                &mut instance_colors,
            );
        }

        instance_pbr.resize(instance_nodes.len(), DEFAULT_INSTANCE_PBR);

        pack_instanced_unified_scene(
            positions,
            normals,
            opaque_indices,
            alpha_indices,
            vertex_instance,
            instance_transforms,
            instance_nodes,
            instance_colors,
            instance_pbr,
            self.origin_shift_m,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn pack_instanced_unified_scene(
    positions: Vec<f32>,
    normals: Vec<f32>,
    opaque_indices: Vec<i32>,
    alpha_indices: Vec<i32>,
    vertex_instance: Vec<i32>,
    instance_transforms: Vec<f32>,
    instance_nodes: Vec<NodeId>,
    instance_colors: Vec<[f32; 4]>,
    instance_pbr: Vec<[f32; 4]>,
    origin_shift_m: [f64; 3],
) -> UnifiedSceneMesh {
    let inst_count = instance_nodes.len();
    let mut inst_opaque_tris: Vec<Vec<[usize; 3]>> = vec![Vec::new(); inst_count];
    let mut inst_alpha_tris: Vec<Vec<[usize; 3]>> = vec![Vec::new(); inst_count];

    for tri in opaque_indices.as_chunks::<3>().0 {
        if let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) && let Some(&v_inst) = vertex_instance.get(i0)
            && let Ok(inst) = usize::try_from(v_inst)
            && inst < inst_count
        {
            inst_opaque_tris[inst].push([i0, i1, i2]);
        }
    }
    for tri in alpha_indices.as_chunks::<3>().0 {
        if let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) && let Some(&v_inst) = vertex_instance.get(i0)
            && let Ok(inst) = usize::try_from(v_inst)
            && inst < inst_count
        {
            inst_alpha_tris[inst].push([i0, i1, i2]);
        }
    }

    struct ProtoGroup {
        is_alpha: bool,
        verts: Vec<([f32; 3], [f32; 3])>,
        #[allow(clippy::type_complexity)]
        instances: Vec<(NodeId, [f32; 16], [f32; 4], [f32; 4])>,
    }

    #[derive(Hash, PartialEq, Eq)]
    struct ProtoKey {
        is_alpha: bool,
        verts: Vec<[i64; 6]>,
    }

    let mut group_map: HashMap<ProtoKey, usize> = HashMap::new();
    let mut groups: Vec<ProtoGroup> = Vec::new();

    for inst_idx in 0..inst_count {
        let node_id = instance_nodes[inst_idx];
        let color = instance_colors
            .get(inst_idx)
            .copied()
            .unwrap_or([0.7, 0.7, 0.7, 1.0]);
        let pbr = instance_pbr
            .get(inst_idx)
            .copied()
            .unwrap_or([0.45, 0.0, 1.0, 1.0]);
        let mat_off = inst_idx * 16;
        let mut raw_mat = [
            1.0_f32, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ];
        if let Some(src) = instance_transforms.get(mat_off..mat_off + 16) {
            raw_mat.copy_from_slice(src);
        }
        let is_identity = is_identity_mat4(&raw_mat);

        for (is_alpha, tris) in [
            (false, &inst_opaque_tris[inst_idx]),
            (true, &inst_alpha_tris[inst_idx]),
        ] {
            if tris.is_empty() {
                continue;
            }
            let mut min_pt = [f32::INFINITY; 3];
            let mut verts = Vec::with_capacity(tris.len() * 3);
            for &[i0, i1, i2] in tris {
                for vi in [i0, i1, i2] {
                    let p_off = vi * 3;
                    let p = [
                        positions.get(p_off).copied().unwrap_or(0.0),
                        positions.get(p_off + 1).copied().unwrap_or(0.0),
                        positions.get(p_off + 2).copied().unwrap_or(0.0),
                    ];
                    let n = [
                        normals.get(p_off).copied().unwrap_or(0.0),
                        normals.get(p_off + 1).copied().unwrap_or(0.0),
                        normals.get(p_off + 2).copied().unwrap_or(1.0),
                    ];
                    for axis in 0..3 {
                        min_pt[axis] = min_pt[axis].min(p[axis]);
                    }
                    verts.push((p, n));
                }
            }

            let mut inst_mat = raw_mat;
            if is_identity && min_pt.iter().all(|v| v.is_finite()) {
                for (p, _) in &mut verts {
                    p[0] -= min_pt[0];
                    p[1] -= min_pt[1];
                    p[2] -= min_pt[2];
                }
                inst_mat[12] = min_pt[0];
                inst_mat[13] = min_pt[1];
                inst_mat[14] = min_pt[2];
            }

            let key_verts: Vec<[i64; 6]> = verts
                .iter()
                .map(|&(p, n)| {
                    [
                        (f64::from(p[0]) * 10_000.0).round() as i64,
                        (f64::from(p[1]) * 10_000.0).round() as i64,
                        (f64::from(p[2]) * 10_000.0).round() as i64,
                        (f64::from(n[0]) * 10_000.0).round() as i64,
                        (f64::from(n[1]) * 10_000.0).round() as i64,
                        (f64::from(n[2]) * 10_000.0).round() as i64,
                    ]
                })
                .collect();
            let key = ProtoKey {
                is_alpha,
                verts: key_verts,
            };

            if let Some(&g_idx) = group_map.get(&key) {
                groups[g_idx]
                    .instances
                    .push((node_id, inst_mat, color, pbr));
            } else {
                let g_idx = groups.len();
                group_map.insert(key, g_idx);
                groups.push(ProtoGroup {
                    is_alpha,
                    verts,
                    instances: vec![(node_id, inst_mat, color, pbr)],
                });
            }
        }
    }

    // Order opaque prototype batches before translucent batches for depth-sorted compositing.
    groups.sort_by_key(|g| g.is_alpha);

    let mut out_positions = Vec::new();
    let mut out_normals = Vec::new();
    let mut out_vertex_instance = Vec::new();
    let mut out_instanced_indices = Vec::new();
    let mut out_opaque_indices = Vec::new();
    let mut out_alpha_indices = Vec::new();
    let mut out_transforms = Vec::new();
    let mut out_nodes = Vec::new();
    let mut out_colors = Vec::new();
    let mut out_pbr = Vec::new();
    let mut mesh_slices = Vec::with_capacity(groups.len());
    let mut instance_batches = Vec::with_capacity(groups.len());

    for group in groups {
        let first_instance = u32::try_from(out_nodes.len()).unwrap_or(u32::MAX);
        let instance_count = u32::try_from(group.instances.len()).unwrap_or(u32::MAX);
        let base_vertex = i32::try_from(out_positions.len() / 3).unwrap_or(i32::MAX);
        let first_index = u32::try_from(out_instanced_indices.len()).unwrap_or(u32::MAX);
        let index_count = u32::try_from(group.verts.len()).unwrap_or(u32::MAX);
        let mesh_slice_idx = u32::try_from(mesh_slices.len()).unwrap_or(u32::MAX);

        for (local_v, &(p, n)) in group.verts.iter().enumerate() {
            out_positions.extend_from_slice(&p);
            out_normals.extend_from_slice(&n);
            out_vertex_instance.push(i32::try_from(first_instance).unwrap_or(0));
            out_instanced_indices.push(u32::try_from(local_v).unwrap_or(u32::MAX));
            let global_v = base_vertex.saturating_add(i32::try_from(local_v).unwrap_or(0));
            if group.is_alpha {
                out_alpha_indices.push(global_v);
            } else {
                out_opaque_indices.push(global_v);
            }
        }

        mesh_slices.push(MeshSlice {
            first_index,
            index_count,
            base_vertex,
            is_alpha: group.is_alpha,
        });
        instance_batches.push(InstanceBatch {
            mesh_slice_idx,
            first_instance,
            instance_count,
        });

        for (node_id, mat, color, pbr) in group.instances {
            out_nodes.push(node_id);
            out_transforms.extend_from_slice(&mat);
            out_colors.push(color);
            out_pbr.push(pbr);
        }
    }

    let opaque_index_count = u32::try_from(out_opaque_indices.len()).unwrap_or(u32::MAX);
    out_opaque_indices.extend_from_slice(&out_alpha_indices);

    UnifiedSceneMesh {
        positions: out_positions,
        normals: out_normals,
        indices: out_opaque_indices,
        opaque_index_count,
        vertex_instance: out_vertex_instance,
        instance_transforms: out_transforms,
        instance_nodes: out_nodes,
        instance_colors: out_colors,
        instance_pbr: out_pbr,
        instanced_indices: out_instanced_indices,
        mesh_slices,
        instance_batches,
        origin_shift_m,
    }
}

#[inline]
fn is_identity_mat4(m: &[f32; 16]) -> bool {
    const IDENTITY: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ];
    m.iter()
        .zip(IDENTITY.iter())
        .all(|(&a, &b)| (a - b).abs() < 1e-6)
}

const CLASH_ELEMENT_A_RGB: [f32; 3] = [0.94, 0.16, 0.22];
const CLASH_ELEMENT_B_RGB: [f32; 3] = [0.04, 0.78, 0.94];
const CLASH_DIM_ALPHA: f32 = 0.18;
const TIMELINER_CONSTRUCTING_RGBA: [f32; 4] = [0.18, 0.78, 0.45, 0.95];
const TIMELINER_DEMOLISHING_RGBA: [f32; 4] = [0.95, 0.38, 0.20, 0.92];
const TIMELINER_GHOST_ALPHA: f32 = 0.10;

fn node_category_tag(node: &aecr_pig::PigNode) -> &'static str {
    if let NodePayload::CustomJson(val) = &node.payload
        && let Some(cat) = val.get("category").and_then(serde_json::Value::as_str)
    {
        return match cat {
            "roof" => "roof",
            "stair" | "ramp" => "stair",
            "furniture" => "furniture",
            "site_landscape" => "site",
            "foundation" => "foundation",
            "mep" | "duct" | "pipe" => "mep",
            "electrical" => "electrical",
            _ => "family",
        };
    }
    let lower = node.name.to_ascii_lowercase();
    if matches!(node.payload, NodePayload::CylinderSolid { .. }) || lower.contains("column") {
        "column"
    } else if lower.contains("beam") {
        "beam"
    } else if lower.contains("slab") || lower.contains("floor") {
        "slab"
    } else if lower.contains("wall") || lower.contains("core") {
        "wall"
    } else if lower.contains("footing") || lower.contains("foundation") || lower.contains("pile") {
        "foundation"
    } else if lower.contains("door") || lower.contains("window") {
        "opening"
    } else {
        "element"
    }
}

fn node_elevation_z_m(node: &aecr_pig::PigNode) -> f64 {
    match &node.payload {
        NodePayload::BoxSolid { origin, .. } | NodePayload::CylinderSolid { origin, .. } => {
            origin[2]
        }
        NodePayload::Level { elevation_m, .. } => *elevation_m,
        NodePayload::CustomJson(val) => val
            .get("origin")
            .and_then(serde_json::Value::as_array)
            .and_then(|a| a.get(2))
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

fn resolve_instance_rgba(
    snap: &ViewportSnapshot,
    node_id: NodeId,
    base_rgb: [f32; 3],
    xray_role: RebarXrayRole,
    default_xray_active: bool,
) -> [f32; 4] {
    let node_opt = snap.snapshot.nodes.get(&node_id);

    // 1. Custom per-category AppearanceRule overrides take highest priority.
    if !snap.appearance_rules.is_empty()
        && let Some(node) = node_opt
    {
        let cat = node_category_tag(node);
        let name_lower = node.name.to_ascii_lowercase();
        for rule in &snap.appearance_rules {
            let needle = rule.match_category.trim().to_ascii_lowercase();
            if !needle.is_empty()
                && (cat == needle || name_lower.contains(&needle) || needle == "*")
            {
                return [
                    rule.rgba[0].clamp(0.0, 1.0),
                    rule.rgba[1].clamp(0.0, 1.0),
                    rule.rgba[2].clamp(0.0, 1.0),
                    rule.rgba[3].clamp(0.0, 1.0),
                ];
            }
        }
    }

    // 2a. 4D TimeLiner construction-phase overrides when StudioView::TimeLiner is active.
    if snap.show_timeliner_4d {
        let completed_rgb = match snap.theme {
            ThemeMode::Dark => [0.66_f32, 0.71, 0.77],
            ThemeMode::Light => [0.54_f32, 0.59, 0.66],
        };
        let ghost_rgb = match snap.theme {
            ThemeMode::Dark => [0.55_f32, 0.65, 0.78],
            ThemeMode::Light => [0.38_f32, 0.46, 0.56],
        };
        if let Some(node) = node_opt
            && let Some(&timeline_state) = snap.timeliner_states.get(&node.guid)
        {
            return match timeline_state {
                ElementTimelineState::Built => {
                    [completed_rgb[0], completed_rgb[1], completed_rgb[2], 1.0]
                }
                ElementTimelineState::Constructing { .. } => TIMELINER_CONSTRUCTING_RGBA,
                ElementTimelineState::Hidden => [
                    ghost_rgb[0],
                    ghost_rgb[1],
                    ghost_rgb[2],
                    TIMELINER_GHOST_ALPHA,
                ],
                ElementTimelineState::Demolishing { .. } => TIMELINER_DEMOLISHING_RGBA,
                ElementTimelineState::Demolished => {
                    [ghost_rgb[0], ghost_rgb[1], ghost_rgb[2], 0.06]
                }
            };
        }
        return [completed_rgb[0], completed_rgb[1], completed_rgb[2], 1.0];
    }

    // 2. Clash inspection mode or ClashXRay profile: highlight active pair, dim shells to ~18%.
    if snap.show_clash_markers || snap.appearance_profile == AppearanceProfile::ClashXRay {
        if let Some(node) = node_opt {
            if snap.active_clash_guid_a.as_ref() == Some(&node.guid) {
                return [
                    CLASH_ELEMENT_A_RGB[0],
                    CLASH_ELEMENT_A_RGB[1],
                    CLASH_ELEMENT_A_RGB[2],
                    1.0,
                ];
            }
            if snap.active_clash_guid_b.as_ref() == Some(&node.guid) {
                return [
                    CLASH_ELEMENT_B_RGB[0],
                    CLASH_ELEMENT_B_RGB[1],
                    CLASH_ELEMENT_B_RGB[2],
                    1.0,
                ];
            }
        }
        return [base_rgb[0], base_rgb[1], base_rgb[2], CLASH_DIM_ALPHA];
    }

    // 3. AppearanceProfile presets.
    match snap.appearance_profile {
        AppearanceProfile::Default => {
            if node_opt.is_none() {
                return diagnostic_missing_material_rgba();
            }
            let xray_alpha = if default_xray_active {
                match xray_role {
                    role if !is_role_xray_for_mode(role, snap) => 1.0,
                    RebarXrayRole::SuspendedSlab => 0.12,
                    RebarXrayRole::FrameMember | RebarXrayRole::CoreWall => 0.22,
                    RebarXrayRole::Opaque => 1.0,
                }
            } else {
                1.0
            };
            if let Some(pbr) = snap.snapshot.bim_context.material_overrides.get(&node_id) {
                return [
                    pbr.base_color_rgba[0].clamp(0.0, 1.0),
                    pbr.base_color_rgba[1].clamp(0.0, 1.0),
                    pbr.base_color_rgba[2].clamp(0.0, 1.0),
                    pbr.base_color_rgba[3].clamp(0.0, 1.0).min(xray_alpha),
                ];
            }
            [base_rgb[0], base_rgb[1], base_rgb[2], xray_alpha]
        }
        AppearanceProfile::ByDiscipline => {
            let cat = node_opt.map_or("element", node_category_tag);
            let rgb = match cat {
                "column" | "beam" | "slab" | "foundation" => [0.24, 0.52, 0.86],
                "wall" | "roof" | "stair" | "opening" | "furniture" => [0.16, 0.68, 0.64],
                "mep" => [0.08, 0.76, 0.88],
                "electrical" => [0.94, 0.74, 0.16],
                "site" => [0.36, 0.68, 0.34],
                _ => [0.58, 0.64, 0.72],
            };
            [rgb[0], rgb[1], rgb[2], 1.0]
        }
        AppearanceProfile::ByLevel => {
            let z = node_opt.map_or(0.0, node_elevation_z_m);
            let rgb = if z < 1.8 {
                [0.16, 0.72, 0.50]
            } else if z < 5.4 {
                [0.22, 0.58, 0.92]
            } else if z < 9.0 {
                [0.56, 0.42, 0.90]
            } else {
                [0.94, 0.62, 0.16]
            };
            [rgb[0], rgb[1], rgb[2], 1.0]
        }
        AppearanceProfile::ByStructuralRole => {
            let cat = node_opt.map_or("element", node_category_tag);
            let rgb = match cat {
                "column" => [0.28, 0.38, 0.86],
                "beam" => [0.94, 0.62, 0.14],
                "slab" => [0.54, 0.64, 0.76],
                "wall" => [0.84, 0.28, 0.30],
                "foundation" => [0.64, 0.44, 0.28],
                "roof" => [0.76, 0.38, 0.24],
                _ => [0.60, 0.68, 0.76],
            };
            [rgb[0], rgb[1], rgb[2], 1.0]
        }
        AppearanceProfile::ClashXRay => [base_rgb[0], base_rgb[1], base_rgb[2], CLASH_DIM_ALPHA],
    }
}

fn clash_volume_wireframe_edges(
    vmin: [f64; 3],
    vmax: [f64; 3],
    origin_shift_m: [f64; 3],
) -> [([f32; 3], [f32; 3]); 12] {
    let lo = shift_point_f64(vmin, origin_shift_m);
    let hi = shift_point_f64(vmax, origin_shift_m);
    let c000 = [lo[0], lo[1], lo[2]];
    let c100 = [hi[0], lo[1], lo[2]];
    let c010 = [lo[0], hi[1], lo[2]];
    let c110 = [hi[0], hi[1], lo[2]];
    let c001 = [lo[0], lo[1], hi[2]];
    let c101 = [hi[0], lo[1], hi[2]];
    let c011 = [lo[0], hi[1], hi[2]];
    let c111 = [hi[0], hi[1], hi[2]];
    [
        (c000, c100),
        (c100, c110),
        (c110, c010),
        (c010, c000),
        (c001, c101),
        (c101, c111),
        (c111, c011),
        (c011, c001),
        (c000, c001),
        (c100, c101),
        (c110, c111),
        (c010, c011),
    ]
}

/// Builds a [`UnifiedSceneMesh`] combining PIG solids, `CustomJson` families, rebar bars, and
/// active discipline overlays, all shifted by `snap.origin_shift_m` in `f64`.
#[must_use]
pub(crate) fn build_unified_gpu_mesh(snap: &ViewportSnapshot) -> Option<UnifiedSceneMesh> {
    let cpu = CachedCpuScene::build(snap)?;
    Some(cpu.pack_unified_gpu_mesh(snap))
}

#[allow(clippy::too_many_arguments)]
fn push_overlay_instance(
    color: [f32; 4],
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_colors: &mut Vec<[f32; 4]>,
) -> i32 {
    let idx = instance_nodes.len() as i32;
    instance_nodes.push(NodeId(0));
    instance_colors.push(color);
    instance_transforms.extend_from_slice(&[
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);
    idx
}

#[inline]
fn shift_point_f64(pt: [f64; 3], origin_shift_m: [f64; 3]) -> [f32; 3] {
    [
        (pt[0] - origin_shift_m[0]) as f32,
        (pt[1] - origin_shift_m[1]) as f32,
        (pt[2] - origin_shift_m[2]) as f32,
    ]
}

#[allow(clippy::too_many_arguments)]
fn append_rebar_bars_unified(
    scene: &CachedCpuScene,
    snap: &ViewportSnapshot,
    origin_shift_m: [f64; 3],
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_colors: &mut Vec<[f32; 4]>,
) {
    let mut active_cages = scene.rebar_cages.clone();
    for &sel_id in &snap.selected {
        if !active_cages.iter().any(|c| c.node_id == sel_id)
            && let Some(node) = snap.snapshot.nodes.get(&sel_id)
            && let Ok(Some(extra)) = build_member_rebar_schedule(node)
        {
            active_cages.push(extra);
        }
    }
    if active_cages.is_empty() {
        return;
    }

    let link_color = match snap.theme {
        ThemeMode::Dark => [24.0 / 255.0, 198.0 / 255.0, 232.0 / 255.0, 1.0],
        ThemeMode::Light => [8.0 / 255.0, 145.0 / 255.0, 178.0 / 255.0, 1.0],
    };
    let main_color = match snap.theme {
        ThemeMode::Dark => [242.0 / 255.0, 152.0 / 255.0, 44.0 / 255.0, 1.0],
        ThemeMode::Light => [214.0 / 255.0, 102.0 / 255.0, 16.0 / 255.0, 1.0],
    };
    let link_inst = push_overlay_instance(
        link_color,
        instance_transforms,
        instance_nodes,
        instance_colors,
    );
    let main_inst = push_overlay_instance(
        main_color,
        instance_transforms,
        instance_nodes,
        instance_colors,
    );

    let mut buffers = MeshBuffers {
        positions,
        normals,
        indices,
        vertex_instance,
    };

    for sched in &active_cages {
        let shifted_origin = [
            sched.world_origin[0] - origin_shift_m[0],
            sched.world_origin[1] - origin_shift_m[1],
            sched.world_origin[2] - origin_shift_m[2],
        ];
        for bar in &sched.cage.bars {
            let is_link = bar.shape_code == "51" || bar.diameter_mm <= 12;
            let inst_idx = if is_link { link_inst } else { main_inst };
            let r = if is_link {
                0.011_f32
            } else {
                (bar.diameter_mm as f32 * 0.0007).max(0.014)
            };
            let pts = bar.points();
            for pair in pts.windows(2) {
                let pa = cage_point_to_world(shifted_origin, sched.swap_xy_axes, pair[0]);
                let pb = cage_point_to_world(shifted_origin, sched.swap_xy_axes, pair[1]);
                let dx = pb[0] - pa[0];
                let dy = pb[1] - pa[1];
                let dz = pb[2] - pa[2];
                if dx * dx + dy * dy + dz * dz > 1e-8 {
                    buffers.push_tapered_limb(pa, pb, r, r, 6, inst_idx);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_mep_systems_unified(
    theme: ThemeMode,
    origin_shift_m: [f64; 3],
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_colors: &mut Vec<[f32; 4]>,
) {
    let Ok(report) = meridian_mep_system() else {
        return;
    };
    let mut buffers = MeshBuffers {
        positions,
        normals,
        indices,
        vertex_instance,
    };
    for seg in &report.boxes {
        let c = mep_element_color(seg.kind, theme);
        let inst = push_overlay_instance(
            [c[0], c[1], c[2], 1.0],
            instance_transforms,
            instance_nodes,
            instance_colors,
        );
        buffers.push_box(
            shift_point_f64(seg.origin, origin_shift_m),
            seg.size.map(|v| v as f32),
            inst,
        );
    }
    for pipe in &report.pipes {
        let c = mep_element_color(pipe.kind, theme);
        let inst = push_overlay_instance(
            [c[0], c[1], c[2], 1.0],
            instance_transforms,
            instance_nodes,
            instance_colors,
        );
        let a = shift_point_f64(pipe.start, origin_shift_m);
        let b = shift_point_f64(pipe.end, origin_shift_m);
        let r = (pipe.outer_diameter_m * 0.5) as f32;
        buffers.push_tapered_limb(a, b, r, r, 10, inst);
        buffers.push_geodesic_ellipsoid(a, [r, r, r], 1, inst);
        buffers.push_geodesic_ellipsoid(b, [r, r, r], 1, inst);
    }
}

#[allow(clippy::too_many_arguments)]
fn append_electrical_system_unified(
    theme: ThemeMode,
    origin_shift_m: [f64; 3],
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_colors: &mut Vec<[f32; 4]>,
) {
    let Ok(report) = meridian_electrical_system() else {
        return;
    };
    let mut buffers = MeshBuffers {
        positions,
        normals,
        indices,
        vertex_instance,
    };
    for seg in &report.boxes {
        let c = electrical_element_color(seg.kind, theme);
        let inst = push_overlay_instance(
            [c[0], c[1], c[2], 1.0],
            instance_transforms,
            instance_nodes,
            instance_colors,
        );
        buffers.push_box(
            shift_point_f64(seg.origin, origin_shift_m),
            seg.size.map(|v| v as f32),
            inst,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn append_civil_site_unified(
    theme: ThemeMode,
    origin_shift_m: [f64; 3],
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    opaque_indices: &mut Vec<i32>,
    alpha_indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_colors: &mut Vec<[f32; 4]>,
) {
    let Ok(site) = meridian_civil_site() else {
        return;
    };
    let shift_f = [
        origin_shift_m[0] as f32,
        origin_shift_m[1] as f32,
        origin_shift_m[2] as f32,
    ];
    let road_col = match theme {
        ThemeMode::Dark => [0.165, 0.180, 0.205, 1.0],
        ThemeMode::Light => [0.210, 0.225, 0.255, 1.0],
    };
    let road_inst = push_overlay_instance(
        road_col,
        instance_transforms,
        instance_nodes,
        instance_colors,
    );
    let curb_inst = push_overlay_instance(
        [0.775, 0.795, 0.820, 1.0],
        instance_transforms,
        instance_nodes,
        instance_colors,
    );
    let yellow_inst = push_overlay_instance(
        [0.960, 0.775, 0.125, 1.0],
        instance_transforms,
        instance_nodes,
        instance_colors,
    );
    let white_inst = push_overlay_instance(
        [0.935, 0.955, 0.975, 1.0],
        instance_transforms,
        instance_nodes,
        instance_colors,
    );
    let headwall_inst = push_overlay_instance(
        [0.680, 0.715, 0.755, 1.0],
        instance_transforms,
        instance_nodes,
        instance_colors,
    );
    let water_inst = push_overlay_instance(
        [0.115, 0.495, 0.840, 0.72],
        instance_transforms,
        instance_nodes,
        instance_colors,
    );

    let mut terrain_band_insts = Vec::with_capacity(16);
    for band in 0..16_usize {
        let z = -3.0 + band as f32 * 0.45;
        let c = hypsometric_terrain_color(z, theme);
        terrain_band_insts.push(push_overlay_instance(
            [c[0], c[1], c[2], 1.0],
            instance_transforms,
            instance_nodes,
            instance_colors,
        ));
    }

    for tri in &site.triangles {
        let shifted_pts = [
            [
                tri.pts[0][0] - shift_f[0],
                tri.pts[0][1] - shift_f[1],
                tri.pts[0][2] - shift_f[2],
            ],
            [
                tri.pts[1][0] - shift_f[0],
                tri.pts[1][1] - shift_f[1],
                tri.pts[1][2] - shift_f[2],
            ],
            [
                tri.pts[2][0] - shift_f[0],
                tri.pts[2][1] - shift_f[1],
                tri.pts[2][2] - shift_f[2],
            ],
        ];
        if tri.kind == CivilSurfaceKind::OsdWater {
            let mut buffers = MeshBuffers {
                positions,
                normals,
                indices: alpha_indices,
                vertex_instance,
            };
            buffers.push_tri(shifted_pts, tri.normal, water_inst);
            continue;
        }
        let inst = match tri.kind {
            CivilSurfaceKind::Terrain => {
                let z_avg = (tri.pts[0][2] + tri.pts[1][2] + tri.pts[2][2]) / 3.0;
                let band = (((z_avg + 3.0) / 0.45).round() as isize).clamp(0, 15) as usize;
                terrain_band_insts[band]
            }
            CivilSurfaceKind::RoadAsphalt => road_inst,
            CivilSurfaceKind::RoadCurb => curb_inst,
            CivilSurfaceKind::RoadMarkingYellow => yellow_inst,
            CivilSurfaceKind::RoadMarkingWhite => white_inst,
            CivilSurfaceKind::OsdHeadwall => headwall_inst,
            CivilSurfaceKind::OsdWater => water_inst,
        };
        let mut buffers = MeshBuffers {
            positions,
            normals,
            indices: opaque_indices,
            vertex_instance,
        };
        buffers.push_tri(shifted_pts, tri.normal, inst);
    }
}

#[allow(clippy::too_many_arguments)]
fn append_thermal_envelope_unified(
    theme: ThemeMode,
    origin_shift_m: [f64; 3],
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    alpha_indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_colors: &mut Vec<[f32; 4]>,
) {
    let Ok(report) = meridian_thermal_envelope() else {
        return;
    };
    for surf in &report.surfaces {
        let base_col = thermal_heat_gain_color(surf.heat_gain_w_m2, theme);
        let inst = push_overlay_instance(
            [base_col[0], base_col[1], base_col[2], 0.56],
            instance_transforms,
            instance_nodes,
            instance_colors,
        );
        let o = shift_point_f64(surf.origin, origin_shift_m);
        let s = surf.size.map(|v| v as f32);
        let mut buffers = MeshBuffers {
            positions,
            normals,
            indices: alpha_indices,
            vertex_instance,
        };
        match surf.orientation {
            ThermalOrientation::Roof => {
                let z = o[2] + s[2] * 0.5;
                buffers.push_quad(
                    [
                        [o[0], o[1], z],
                        [o[0] + s[0], o[1], z],
                        [o[0] + s[0], o[1] + s[1], z],
                        [o[0], o[1] + s[1], z],
                    ],
                    [0.0, 0.0, 1.0],
                    inst,
                );
            }
            ThermalOrientation::North | ThermalOrientation::South => {
                let y = o[1] + s[1] * 0.5;
                let nrm = if surf.orientation == ThermalOrientation::North {
                    [0.0, 1.0, 0.0]
                } else {
                    [0.0, -1.0, 0.0]
                };
                buffers.push_quad(
                    [
                        [o[0], y, o[2]],
                        [o[0] + s[0], y, o[2]],
                        [o[0] + s[0], y, o[2] + s[2]],
                        [o[0], y, o[2] + s[2]],
                    ],
                    nrm,
                    inst,
                );
            }
            ThermalOrientation::East | ThermalOrientation::West => {
                let x = o[0] + s[0] * 0.5;
                let nrm = if surf.orientation == ThermalOrientation::East {
                    [1.0, 0.0, 0.0]
                } else {
                    [-1.0, 0.0, 0.0]
                };
                buffers.push_quad(
                    [
                        [x, o[1], o[2]],
                        [x, o[1] + s[1], o[2]],
                        [x, o[1] + s[1], o[2] + s[2]],
                        [x, o[1], o[2] + s[2]],
                    ],
                    nrm,
                    inst,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_clash_coord_unified(
    snap: &ViewportSnapshot,
    origin_shift_m: [f64; 3],
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    opaque_indices: &mut Vec<i32>,
    alpha_indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_colors: &mut Vec<[f32; 4]>,
) {
    for box_item in &snap.linked_summary {
        let (rgb, alpha) = match box_item.active_clash_role {
            Some(ClashPairRole::ElementA) => (CLASH_ELEMENT_A_RGB, 1.0),
            Some(ClashPairRole::ElementB) => (CLASH_ELEMENT_B_RGB, 1.0),
            None if box_item.participates_in_clash => {
                (linked_discipline_color(&box_item.discipline), 0.68)
            }
            None => (
                linked_discipline_color(&box_item.discipline),
                CLASH_DIM_ALPHA,
            ),
        };
        let inst = push_overlay_instance(
            [rgb[0], rgb[1], rgb[2], alpha],
            instance_transforms,
            instance_nodes,
            instance_colors,
        );
        let o = shift_point_f64(box_item.aabb_min, origin_shift_m);
        let size = [
            (box_item.aabb_max[0] - box_item.aabb_min[0]).max(0.02) as f32,
            (box_item.aabb_max[1] - box_item.aabb_min[1]).max(0.02) as f32,
            (box_item.aabb_max[2] - box_item.aabb_min[2]).max(0.02) as f32,
        ];
        let target_indices = if alpha < 0.999 {
            &mut *alpha_indices
        } else {
            &mut *opaque_indices
        };
        let mut buffers = MeshBuffers {
            positions,
            normals,
            indices: target_indices,
            vertex_instance,
        };
        buffers.push_box(o, size, inst);
    }

    if let Some((vmin, vmax)) = snap.active_clash_volume {
        let wire_inst = push_overlay_instance(
            [0.98, 0.24, 0.28, 1.0],
            instance_transforms,
            instance_nodes,
            instance_colors,
        );
        let mut buffers = MeshBuffers {
            positions,
            normals,
            indices: opaque_indices,
            vertex_instance,
        };
        let bar_t = 0.028_f32;
        for (a, b) in clash_volume_wireframe_edges(vmin, vmax, origin_shift_m) {
            let min_p = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
            let max_p = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
            let o = [
                min_p[0] - 0.5 * bar_t,
                min_p[1] - 0.5 * bar_t,
                min_p[2] - 0.5 * bar_t,
            ];
            let sz = [
                (max_p[0] - min_p[0]).max(0.0) + bar_t,
                (max_p[1] - min_p[1]).max(0.0) + bar_t,
                (max_p[2] - min_p[2]).max(0.0) + bar_t,
            ];
            buffers.push_box(o, sz, wire_inst);
        }
    }

    for marker in &snap.clash_markers {
        if marker.status == ClashStatus::Resolved && !marker.selected {
            continue;
        }
        let rgb = clash_status_color(marker.status);
        let inst = push_overlay_instance(
            [rgb[0], rgb[1], rgb[2], 1.0],
            instance_transforms,
            instance_nodes,
            instance_colors,
        );
        let center = shift_point_f64(marker.point, origin_shift_m);
        let r = if marker.selected { 0.36_f32 } else { 0.24_f32 };
        {
            let mut buffers = MeshBuffers {
                positions,
                normals,
                indices: opaque_indices,
                vertex_instance,
            };
            buffers.push_geodesic_ellipsoid(center, [r, r, r], 2, inst);
        }
        if marker.selected {
            let halo_inst = push_overlay_instance(
                [rgb[0], rgb[1], rgb[2], 0.36],
                instance_transforms,
                instance_nodes,
                instance_colors,
            );
            let hr = r * 1.45;
            let mut buffers = MeshBuffers {
                positions,
                normals,
                indices: alpha_indices,
                vertex_instance,
            };
            buffers.push_geodesic_ellipsoid(center, [hr, hr, hr], 1, halo_inst);
        }
    }
}

fn linked_discipline_color(discipline: &DisciplineTag) -> [f32; 3] {
    match discipline {
        DisciplineTag::Structure => [0.945, 0.640, 0.145],
        DisciplineTag::Mechanical => [0.095, 0.765, 0.855],
        DisciplineTag::Electrical => [0.955, 0.770, 0.175],
        DisciplineTag::Plumbing => [0.220, 0.640, 0.960],
        DisciplineTag::Fire => [0.940, 0.340, 0.240],
        DisciplineTag::Architecture => [0.450, 0.620, 0.850],
        DisciplineTag::Civil | DisciplineTag::Other(_) => [0.640, 0.710, 0.790],
    }
}

const fn clash_status_color(status: ClashStatus) -> [f32; 3] {
    match status {
        ClashStatus::Active => [0.960, 0.220, 0.220],
        ClashStatus::Reviewed => [0.960, 0.620, 0.043],
        ClashStatus::Approved => [0.231, 0.510, 0.965],
        ClashStatus::Resolved => [0.063, 0.725, 0.506],
    }
}

struct MeshBuffers<'a> {
    positions: &'a mut Vec<f32>,
    normals: &'a mut Vec<f32>,
    indices: &'a mut Vec<i32>,
    vertex_instance: &'a mut Vec<i32>,
}

impl MeshBuffers<'_> {
    fn push_quad(&mut self, pts: [[f32; 3]; 4], n: [f32; 3], inst_idx: i32) {
        let base = (self.positions.len() / 3) as i32;
        for p in pts {
            self.positions.extend_from_slice(&p);
            self.normals.extend_from_slice(&n);
            self.vertex_instance.push(inst_idx);
        }
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    fn push_tri(&mut self, pts: [[f32; 3]; 3], n: [f32; 3], inst_idx: i32) {
        let base = (self.positions.len() / 3) as i32;
        for p in pts {
            self.positions.extend_from_slice(&p);
            self.normals.extend_from_slice(&n);
            self.vertex_instance.push(inst_idx);
        }
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    fn push_box(&mut self, origin: [f32; 3], size: [f32; 3], inst_idx: i32) {
        let [x0, y0, z0] = origin;
        let [x1, y1, z1] = [x0 + size[0], y0 + size[1], z0 + size[2]];
        let p000 = [x0, y0, z0];
        let p100 = [x1, y0, z0];
        let p110 = [x1, y1, z0];
        let p010 = [x0, y1, z0];
        let p001 = [x0, y0, z1];
        let p101 = [x1, y0, z1];
        let p111 = [x1, y1, z1];
        let p011 = [x0, y1, z1];

        self.push_quad([p001, p101, p111, p011], [0.0, 0.0, 1.0], inst_idx);
        self.push_quad([p000, p010, p110, p100], [0.0, 0.0, -1.0], inst_idx);
        self.push_quad([p000, p100, p101, p001], [0.0, -1.0, 0.0], inst_idx);
        self.push_quad([p110, p010, p011, p111], [0.0, 1.0, 0.0], inst_idx);
        self.push_quad([p010, p000, p001, p011], [-1.0, 0.0, 0.0], inst_idx);
        self.push_quad([p100, p110, p111, p101], [1.0, 0.0, 0.0], inst_idx);
    }

    /// Extrudes a CCW convex 4-point `(y, z)` quad profile along `[x0, x1]`.
    fn push_extruded_quad_x(&mut self, x0: f32, x1: f32, profile: [[f32; 2]; 4], inst_idx: i32) {
        let [p0, p1, p2, p3] = profile;
        self.push_quad(
            [
                [x0, p0[0], p0[1]],
                [x0, p3[0], p3[1]],
                [x0, p2[0], p2[1]],
                [x0, p1[0], p1[1]],
            ],
            [-1.0, 0.0, 0.0],
            inst_idx,
        );
        self.push_quad(
            [
                [x1, p0[0], p0[1]],
                [x1, p1[0], p1[1]],
                [x1, p2[0], p2[1]],
                [x1, p3[0], p3[1]],
            ],
            [1.0, 0.0, 0.0],
            inst_idx,
        );
        for i in 0..4 {
            let a = profile[i];
            let b = profile[(i + 1) % 4];
            let dy = b[0] - a[0];
            let dz = b[1] - a[1];
            let n = normalize3_f32([0.0, dz, -dy]);
            self.push_quad(
                [
                    [x0, a[0], a[1]],
                    [x0, b[0], b[1]],
                    [x1, b[0], b[1]],
                    [x1, a[0], a[1]],
                ],
                n,
                inst_idx,
            );
        }
    }

    /// Extrudes a triangular prism along `[x0, x1]` from a 3-point `(y, z)` CCW triangle.
    fn push_extruded_tri_x(&mut self, x0: f32, x1: f32, tri: [[f32; 2]; 3], inst_idx: i32) {
        let [p0, p1, p2] = tri;
        self.push_tri(
            [[x0, p0[0], p0[1]], [x0, p2[0], p2[1]], [x0, p1[0], p1[1]]],
            [-1.0, 0.0, 0.0],
            inst_idx,
        );
        self.push_tri(
            [[x1, p0[0], p0[1]], [x1, p1[0], p1[1]], [x1, p2[0], p2[1]]],
            [1.0, 0.0, 0.0],
            inst_idx,
        );
        for i in 0..3 {
            let a = tri[i];
            let b = tri[(i + 1) % 3];
            let dy = b[0] - a[0];
            let dz = b[1] - a[1];
            let n = normalize3_f32([0.0, dz, -dy]);
            self.push_quad(
                [
                    [x0, a[0], a[1]],
                    [x0, b[0], b[1]],
                    [x1, b[0], b[1]],
                    [x1, a[0], a[1]],
                ],
                n,
                inst_idx,
            );
        }
    }

    fn push_gable_roof(
        &mut self,
        origin: [f32; 3],
        size: [f32; 3],
        roof_inst: i32,
        cladding_inst: i32,
        trim_inst: i32,
    ) {
        let [x0, y0, z0] = origin;
        let [x1, y1, z_ridge] = [x0 + size[0], y0 + size[1], z0 + size[2]];
        let ym = y0 + size[1] * 0.5;
        let eave_h = (size[2] * 0.14).clamp(0.24, 0.36);
        let eave_z = z0 + eave_h;

        let half_y = (size[1] * 0.5).max(0.1);
        let slope = (z_ridge - eave_z) / half_y;
        let oh = 0.60_f32;
        let deck_t = 0.14_f32;

        let x_ov0 = x0 - oh;
        let x_ov1 = x1 + oh;
        let y_ov0 = y0 - oh;
        let y_ov1 = y1 + oh;
        let z_eave_tip = eave_z - slope * oh;

        // Light architectural cladding: perimeter knee curb + solid left/right gable end walls.
        self.push_box([x0, y0, z0], [size[0], size[1], eave_h], cladding_inst);
        let wall_t = 0.22_f32.min(size[0] * 0.25);
        let gable_tri = [[y0, eave_z], [y1, eave_z], [ym, z_ridge]];
        self.push_extruded_tri_x(x0, x0 + wall_t, gable_tri, cladding_inst);
        self.push_extruded_tri_x(x1 - wall_t, x1, gable_tri, cladding_inst);

        // Terracotta / standing-seam sloped roof slabs with 0.5 m eaves & gable rake overhangs.
        let south_deck = [
            [y_ov0, z_eave_tip],
            [ym, z_ridge],
            [ym, z_ridge + deck_t],
            [y_ov0, z_eave_tip + deck_t],
        ];
        let north_deck = [
            [ym, z_ridge],
            [y_ov1, z_eave_tip],
            [y_ov1, z_eave_tip + deck_t],
            [ym, z_ridge + deck_t],
        ];
        self.push_extruded_quad_x(x_ov0, x_ov1, south_deck, roof_inst);
        self.push_extruded_quad_x(x_ov0, x_ov1, north_deck, roof_inst);

        // Dark fascia boards along both eaves and sloped gable rake bargeboards on both ends.
        let fascia_t = 0.06_f32;
        let fascia_h = deck_t + 0.05_f32;
        self.push_box(
            [x_ov0 - fascia_t, y_ov0 - fascia_t, z_eave_tip - 0.03],
            [x_ov1 - x_ov0 + fascia_t * 2.0, fascia_t, fascia_h],
            trim_inst,
        );
        self.push_box(
            [x_ov0 - fascia_t, y_ov1, z_eave_tip - 0.03],
            [x_ov1 - x_ov0 + fascia_t * 2.0, fascia_t, fascia_h],
            trim_inst,
        );

        let rake_south = [
            [y_ov0, z_eave_tip - 0.03],
            [ym, z_ridge - 0.03],
            [ym, z_ridge + deck_t + 0.02],
            [y_ov0, z_eave_tip + deck_t + 0.02],
        ];
        let rake_north = [
            [ym, z_ridge - 0.03],
            [y_ov1, z_eave_tip - 0.03],
            [y_ov1, z_eave_tip + deck_t + 0.02],
            [ym, z_ridge + deck_t + 0.02],
        ];
        self.push_extruded_quad_x(x_ov0 - fascia_t, x_ov0, rake_south, trim_inst);
        self.push_extruded_quad_x(x_ov0 - fascia_t, x_ov0, rake_north, trim_inst);
        self.push_extruded_quad_x(x_ov1, x_ov1 + fascia_t, rake_south, trim_inst);
        self.push_extruded_quad_x(x_ov1, x_ov1 + fascia_t, rake_north, trim_inst);

        // Crisp dark ridge cap beam along the apex.
        self.push_box(
            [x_ov0 - fascia_t, ym - 0.13, z_ridge + deck_t - 0.02],
            [x_ov1 - x_ov0 + fascia_t * 2.0, 0.26, 0.09],
            trim_inst,
        );
    }

    fn push_stepped_stair(
        &mut self,
        origin: [f32; 3],
        size: [f32; 3],
        concrete_inst: i32,
        rail_inst: i32,
    ) {
        let [x0, y0, z0] = origin;
        let w = size[0];
        let total_rise = if size[2] < 3.55 { 3.60_f32 } else { size[2] };
        let risers = if total_rise > 3.70 {
            19_usize
        } else {
            18_usize
        };
        let treads = risers - 1;
        let riser_h = total_rise / risers as f32;
        let tread_d = 0.26_f32;
        let run_y = treads as f32 * tread_d;
        let y_land0 = y0 + run_y;
        let z_last_tread = z0 + treads as f32 * riser_h;
        let z_top = z0 + total_rise;
        let landing_d = 1.20_f32;
        let slab_t = 0.22_f32;

        // Solid sloped RC waist slab supporting all treads from foot to top landing throat.
        let foot_y = (y0 + 0.36).min(y_land0 - 0.2);
        let soffit_top_z = z_last_tread - 0.24;
        self.push_extruded_quad_x(
            x0,
            x0 + w,
            [
                [y0, z0],
                [foot_y, z0],
                [y_land0, soffit_top_z],
                [y_land0, z_last_tread],
            ],
            concrete_inst,
        );

        // Solid RC treads + risers seated onto the waist slab.
        for s in 0..treads {
            let sf = s as f32;
            let yf = y0 + sf * tread_d;
            let z_bot = (z0 + sf * riser_h - 0.04).max(z0);
            let z_step_top = z0 + (sf + 1.0) * riser_h;
            self.push_box(
                [x0, yf, z_bot],
                [w, tread_d, z_step_top - z_bot],
                concrete_inst,
            );
        }

        // Top riser transition haunch + top landing slab flush with L02 slab.
        self.push_box(
            [x0, y_land0, soffit_top_z],
            [w, 0.24, z_top - soffit_top_z],
            concrete_inst,
        );
        self.push_box(
            [x0, y_land0, z_top - slab_t],
            [w, landing_d, slab_t],
            concrete_inst,
        );

        // Architectural steel guardrail: stanchion posts, vertical balusters, top & mid rails.
        let post_w = 0.052_f32;
        let bal_w = 0.036_f32;
        let rail_h = 0.98_f32;
        let top_rail_h = 0.064_f32;
        let mid_rail_h = 0.048_f32;
        let side_xs = [x0 + 0.024, x0 + w - post_w - 0.024];
        for sx in side_xs {
            let bal_x = sx + (post_w - bal_w) * 0.5;
            for s in (0..treads).step_by(2) {
                let sf = s as f32;
                let py = y0 + sf * tread_d + tread_d * 0.5;
                let pz = z0 + (sf + 1.0) * riser_h;
                let is_main = s % 6 == 0 || s + 2 >= treads;
                let bw = if is_main { post_w } else { bal_w };
                let bx = if is_main { sx } else { bal_x };
                self.push_box([bx, py - bw * 0.5, pz - 0.02], [bw, bw, rail_h], rail_inst);
            }
            for frac in [0.06_f32, 0.42, 0.76, landing_d - post_w - 0.04] {
                let is_end = frac < 0.1 || frac > landing_d - 0.15;
                let bw = if is_end { post_w } else { bal_w };
                let bx = if is_end { sx } else { bal_x };
                self.push_box(
                    [bx, y_land0 + frac, z_top - 0.02],
                    [bw, bw, rail_h],
                    rail_inst,
                );
            }

            // Sloped top handrail & mid-rail along flight.
            let y_r0 = y0 + 0.08;
            let y_r1 = y_land0 + 0.08;
            let z_r0 = z0 + riser_h + rail_h - top_rail_h;
            let z_r1 = z_top + rail_h - top_rail_h;
            self.push_extruded_quad_x(
                sx - 0.004,
                sx + post_w + 0.004,
                [
                    [y_r0, z_r0],
                    [y_r1, z_r1],
                    [y_r1, z_r1 + top_rail_h],
                    [y_r0, z_r0 + top_rail_h],
                ],
                rail_inst,
            );
            let z_m0 = z0 + riser_h + rail_h * 0.50;
            let z_m1 = z_top + rail_h * 0.50;
            self.push_extruded_quad_x(
                sx + 0.004,
                sx + post_w - 0.004,
                [
                    [y_r0, z_m0],
                    [y_r1, z_m1],
                    [y_r1, z_m1 + mid_rail_h],
                    [y_r0, z_m0 + mid_rail_h],
                ],
                rail_inst,
            );

            // Horizontal landing guardrail top & mid rail.
            self.push_box(
                [sx - 0.004, y_land0 + 0.06, z_top + rail_h - top_rail_h],
                [post_w + 0.008, landing_d - 0.06, top_rail_h],
                rail_inst,
            );
            self.push_box(
                [sx + 0.004, y_land0 + 0.06, z_top + rail_h * 0.50],
                [post_w - 0.008, landing_d - 0.06, mid_rail_h],
                rail_inst,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_frustum_prism(
        &mut self,
        cx: f32,
        cy: f32,
        z0: f32,
        z1: f32,
        r0: f32,
        r1: f32,
        sides: usize,
        inst_idx: i32,
    ) {
        let sides = sides.max(3);
        let dz = (z1 - z0).max(1e-4);
        let dr = r0 - r1;
        let slope_len = dz.hypot(dr).max(1e-6);
        let nr = dz / slope_len;
        let nz = dr / slope_len;

        for i in 0..sides {
            let a0 = std::f32::consts::TAU * (i as f32) / (sides as f32);
            let a1 = std::f32::consts::TAU * ((i + 1) as f32) / (sides as f32);
            let am = 0.5 * (a0 + a1);
            let (s0, c0) = a0.sin_cos();
            let (s1, c1) = a1.sin_cos();
            let (sm, cm) = am.sin_cos();

            let b0 = [cx + r0 * c0, cy + r0 * s0, z0];
            let b1 = [cx + r0 * c1, cy + r0 * s1, z0];
            let t1 = [cx + r1 * c1, cy + r1 * s1, z1];
            let t0 = [cx + r1 * c0, cy + r1 * s0, z1];

            let side_n = [cm * nr, sm * nr, nz];
            if r1 > 1e-4 && r0 > 1e-4 {
                self.push_quad([b0, b1, t1, t0], side_n, inst_idx);
            } else if r1 <= 1e-4 && r0 > 1e-4 {
                self.push_tri([b0, b1, [cx, cy, z1]], side_n, inst_idx);
            } else if r0 <= 1e-4 && r1 > 1e-4 {
                self.push_tri([[cx, cy, z0], t1, t0], side_n, inst_idx);
            }

            if r0 > 1e-4 {
                self.push_tri([[cx, cy, z0], b1, b0], [0.0, 0.0, -1.0], inst_idx);
            }
            if r1 > 1e-4 {
                self.push_tri([[cx, cy, z1], t0, t1], [0.0, 0.0, 1.0], inst_idx);
            }
        }
    }

    /// Appends a smooth subdivided geodesic ellipsoid centered at `center` with semi-axes `radii`.
    fn push_geodesic_ellipsoid(
        &mut self,
        center: [f32; 3],
        radii: [f32; 3],
        subdivisions: usize,
        inst_idx: i32,
    ) {
        let phi = (1.0 + 5.0_f32.sqrt()) * 0.5;
        let raw_verts = [
            [-1.0, phi, 0.0],
            [1.0, phi, 0.0],
            [-1.0, -phi, 0.0],
            [1.0, -phi, 0.0],
            [0.0, -1.0, phi],
            [0.0, 1.0, phi],
            [0.0, -1.0, -phi],
            [0.0, 1.0, -phi],
            [phi, 0.0, -1.0],
            [phi, 0.0, 1.0],
            [-phi, 0.0, -1.0],
            [-phi, 0.0, 1.0],
        ];
        let mut verts: Vec<[f32; 3]> = raw_verts.into_iter().map(normalize3_f32).collect();
        let mut faces: Vec<[usize; 3]> = vec![
            [0, 11, 5],
            [0, 5, 1],
            [0, 1, 7],
            [0, 7, 10],
            [0, 10, 11],
            [1, 5, 9],
            [5, 11, 4],
            [11, 10, 2],
            [10, 7, 6],
            [7, 1, 8],
            [3, 9, 4],
            [3, 4, 2],
            [3, 2, 6],
            [3, 6, 8],
            [3, 8, 9],
            [4, 9, 5],
            [2, 4, 11],
            [6, 2, 10],
            [8, 6, 7],
            [9, 8, 1],
        ];

        for _ in 0..subdivisions {
            let mut mid_cache: BTreeMap<(usize, usize), usize> = BTreeMap::new();
            let mut next_faces = Vec::with_capacity(faces.len() * 4);
            let mut midpoint = |a: usize, b: usize, verts: &mut Vec<[f32; 3]>| -> usize {
                let key = if a < b { (a, b) } else { (b, a) };
                if let Some(&idx) = mid_cache.get(&key) {
                    return idx;
                }
                let va = verts[a];
                let vb = verts[b];
                let vm = normalize3_f32([
                    0.5 * (va[0] + vb[0]),
                    0.5 * (va[1] + vb[1]),
                    0.5 * (va[2] + vb[2]),
                ]);
                let idx = verts.len();
                verts.push(vm);
                mid_cache.insert(key, idx);
                idx
            };
            for [i0, i1, i2] in faces {
                let m01 = midpoint(i0, i1, &mut verts);
                let m12 = midpoint(i1, i2, &mut verts);
                let m20 = midpoint(i2, i0, &mut verts);
                next_faces.push([i0, m01, m20]);
                next_faces.push([i1, m12, m01]);
                next_faces.push([i2, m20, m12]);
                next_faces.push([m01, m12, m20]);
            }
            faces = next_faces;
        }

        let base = (self.positions.len() / 3) as i32;
        let inv_r2 = [
            1.0 / (radii[0] * radii[0]).max(1e-6),
            1.0 / (radii[1] * radii[1]).max(1e-6),
            1.0 / (radii[2] * radii[2]).max(1e-6),
        ];
        for v in &verts {
            self.positions.extend_from_slice(&[
                center[0] + v[0] * radii[0],
                center[1] + v[1] * radii[1],
                center[2] + v[2] * radii[2],
            ]);
            let n = normalize3_f32([
                v[0] * radii[0] * inv_r2[0],
                v[1] * radii[1] * inv_r2[1],
                v[2] * radii[2] * inv_r2[2],
            ]);
            self.normals.extend_from_slice(&n);
            self.vertex_instance.push(inst_idx);
        }
        for [i0, i1, i2] in faces {
            let p0 = verts[i0];
            let p1 = verts[i1];
            let p2 = verts[i2];
            let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
            let mid = [
                p0[0] + p1[0] + p2[0],
                p0[1] + p1[1] + p2[1],
                p0[2] + p1[2] + p2[2],
            ];
            if dot3_f32(cross3_f32(e1, e2), mid) >= 0.0 {
                self.indices.extend_from_slice(&[
                    base + i0 as i32,
                    base + i1 as i32,
                    base + i2 as i32,
                ]);
            } else {
                self.indices.extend_from_slice(&[
                    base + i0 as i32,
                    base + i2 as i32,
                    base + i1 as i32,
                ]);
            }
        }
    }

    /// Appends a tapered cylindrical limb between `a` and `b` with radii `r0 -> r1`.
    fn push_tapered_limb(
        &mut self,
        a: [f32; 3],
        b: [f32; 3],
        r0: f32,
        r1: f32,
        sides: usize,
        inst_idx: i32,
    ) {
        let dir = normalize3_f32([b[0] - a[0], b[1] - a[1], b[2] - a[2]]);
        let ref_up = if dir[2].abs() < 0.92 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let u = normalize3_f32(cross3_f32(ref_up, dir));
        let v = normalize3_f32(cross3_f32(dir, u));
        let sides = sides.max(6);

        for i in 0..sides {
            let a0 = std::f32::consts::TAU * (i as f32) / (sides as f32);
            let a1 = std::f32::consts::TAU * ((i + 1) as f32) / (sides as f32);
            let am = 0.5 * (a0 + a1);
            let (s0, c0) = a0.sin_cos();
            let (s1, c1) = a1.sin_cos();
            let (sm, cm) = am.sin_cos();

            let offset = |rad: f32, c: f32, s: f32| -> [f32; 3] {
                [
                    rad * (u[0] * c + v[0] * s),
                    rad * (u[1] * c + v[1] * s),
                    rad * (u[2] * c + v[2] * s),
                ]
            };
            let d0 = offset(r0, c0, s0);
            let d1 = offset(r0, c1, s1);
            let e1 = offset(r1, c1, s1);
            let e0 = offset(r1, c0, s0);

            let p_a0 = [a[0] + d0[0], a[1] + d0[1], a[2] + d0[2]];
            let p_a1 = [a[0] + d1[0], a[1] + d1[1], a[2] + d1[2]];
            let p_b1 = [b[0] + e1[0], b[1] + e1[1], b[2] + e1[2]];
            let p_b0 = [b[0] + e0[0], b[1] + e0[1], b[2] + e0[2]];
            let n = normalize3_f32([
                u[0] * cm + v[0] * sm,
                u[1] * cm + v[1] * sm,
                u[2] * cm + v[2] * sm,
            ]);
            self.push_quad([p_a0, p_a1, p_b1, p_b0], n, inst_idx);
            self.push_tri([b, p_b0, p_b1], dir, inst_idx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_broadleaf_tree(
        &mut self,
        origin: [f32; 3],
        size: [f32; 3],
        planter_inst: i32,
        soil_inst: i32,
        trunk_inst: i32,
        canopy_deep_inst: i32,
        canopy_mid_inst: i32,
        canopy_sun_inst: i32,
    ) {
        let cx = origin[0] + size[0] * 0.5;
        let cy = origin[1] + size[1] * 0.5;
        let z0 = origin[2];
        let h = size[2];
        let span = size[0].min(size[1]);

        // Solid raised 0.45 m tall precast concrete planter curb + inset dark soil bed at z = 0.38 m.
        let p_w = (span * 0.38).clamp(1.48, 1.88);
        let p_half = p_w * 0.5;
        let curb_t = 0.16_f32;
        let curb_h = 0.45_f32;
        let soil_h = 0.38_f32;
        let px0 = cx - p_half;
        let py0 = cy - p_half;
        self.push_box([px0, py0, z0], [p_w, curb_t, curb_h], planter_inst);
        self.push_box(
            [px0, py0 + p_w - curb_t, z0],
            [p_w, curb_t, curb_h],
            planter_inst,
        );
        self.push_box(
            [px0, py0 + curb_t, z0],
            [curb_t, p_w - curb_t * 2.0, curb_h],
            planter_inst,
        );
        self.push_box(
            [px0 + p_w - curb_t, py0 + curb_t, z0],
            [curb_t, p_w - curb_t * 2.0, curb_h],
            planter_inst,
        );
        let soil_inset = 0.005_f32;
        self.push_box(
            [
                px0 + curb_t + soil_inset,
                py0 + curb_t + soil_inset,
                z0 + 0.01,
            ],
            [
                p_w - (curb_t + soil_inset) * 2.0,
                p_w - (curb_t + soil_inset) * 2.0,
                soil_h - 0.01,
            ],
            soil_inst,
        );

        // Tapered bark trunk with root flare emerging cleanly from the soil bed at z = 0.38 m.
        let r_bot = (span * 0.062).clamp(0.12, 0.28);
        let r_top = r_bot * 0.64;
        let z_soil = z0 + soil_h;
        let z_fork = z0 + h * 0.44;
        self.push_frustum_prism(
            cx,
            cy,
            z_soil,
            z_soil + 0.32,
            r_bot * 1.32,
            r_bot,
            14,
            trunk_inst,
        );
        self.push_frustum_prism(cx, cy, z_soil + 0.28, z_fork, r_bot, r_top, 14, trunk_inst);

        let branch_start = [cx, cy, z0 + h * 0.39];
        for (idx, ang) in [0.35_f32, 2.45, 4.55].into_iter().enumerate() {
            let (sa, ca) = ang.sin_cos();
            let reach = span * (0.18 + 0.02 * (idx as f32 % 2.0));
            let b_end = [cx + ca * reach, cy + sa * reach, z0 + h * 0.61];
            self.push_tapered_limb(
                branch_start,
                b_end,
                r_top * 0.82,
                r_top * 0.42,
                12,
                trunk_inst,
            );
        }

        // Organic 8-lobe smooth geodesic canopy in 3 natural foliage green tones.
        let r_c = span * 0.30;
        let lobes: [([f32; 3], [f32; 3], i32); 8] = [
            // Deep shaded lower/inner lobes
            (
                [cx - r_c * 0.42, cy - r_c * 0.28, z0 + h * 0.60],
                [r_c * 0.86, r_c * 0.82, h * 0.19],
                canopy_deep_inst,
            ),
            (
                [cx + r_c * 0.38, cy + r_c * 0.34, z0 + h * 0.62],
                [r_c * 0.84, r_c * 0.86, h * 0.19],
                canopy_deep_inst,
            ),
            // Mid-tier primary crown lobes
            (
                [cx, cy, z0 + h * 0.71],
                [r_c * 1.05, r_c * 1.02, h * 0.24],
                canopy_mid_inst,
            ),
            (
                [cx + r_c * 0.56, cy - r_c * 0.32, z0 + h * 0.69],
                [r_c * 0.78, r_c * 0.74, h * 0.18],
                canopy_mid_inst,
            ),
            (
                [cx - r_c * 0.52, cy + r_c * 0.38, z0 + h * 0.70],
                [r_c * 0.76, r_c * 0.78, h * 0.19],
                canopy_mid_inst,
            ),
            (
                [cx + r_c * 0.08, cy - r_c * 0.58, z0 + h * 0.68],
                [r_c * 0.74, r_c * 0.72, h * 0.18],
                canopy_mid_inst,
            ),
            // Sunlit upper crown highlights
            (
                [cx - r_c * 0.18, cy - r_c * 0.14, z0 + h * 0.83],
                [r_c * 0.82, r_c * 0.80, h * 0.17],
                canopy_sun_inst,
            ),
            (
                [cx + r_c * 0.28, cy + r_c * 0.16, z0 + h * 0.81],
                [r_c * 0.72, r_c * 0.74, h * 0.16],
                canopy_sun_inst,
            ),
        ];
        for (center, radii, inst_idx) in lobes {
            self.push_geodesic_ellipsoid(center, radii, 2, inst_idx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_precast_concrete_bench(
        &mut self,
        origin: [f32; 3],
        size: [f32; 3],
        paving_inst: i32,
        steel_inst: i32,
        concrete_inst: i32,
    ) {
        let [x0, y0, z0] = origin;
        let [w, d, h] = size;

        // Subtle architectural plaza paving pad under the bench.
        let pad_m = 0.24_f32;
        let pad_h = 0.025_f32;
        self.push_box(
            [x0 - pad_m, y0 - pad_m, z0 + 0.002],
            [w + pad_m * 2.0, d + pad_m * 2.0, pad_h],
            paving_inst,
        );

        let seat_h = 0.45_f32.min(h);
        let seat_t = 0.11_f32;
        let gap_h = 0.045_f32;
        let leg_w = (w * 0.12).clamp(0.18, 0.26);
        let leg_inset = (w * 0.10).clamp(0.16, 0.28);
        let leg_xs = [x0 + leg_inset, x0 + w - leg_inset - leg_w];

        // Subtle dark steel shadow-gap base shoes + precast pedestals + thick seat slab.
        for lx in leg_xs {
            self.push_box(
                [lx + 0.025, y0 + 0.04, z0 + pad_h],
                [leg_w - 0.05, d - 0.08, gap_h],
                steel_inst,
            );
            self.push_box(
                [lx, y0 + 0.02, z0 + pad_h + gap_h],
                [leg_w, d - 0.04, seat_h - seat_t - pad_h - gap_h],
                concrete_inst,
            );
        }
        self.push_box(
            [x0, y0, z0 + seat_h - seat_t],
            [w, d, seat_t],
            concrete_inst,
        );

        if h > 0.60 {
            self.push_box(
                [x0, y0 + d - 0.10, z0 + seat_h],
                [w, 0.10, h - seat_h],
                concrete_inst,
            );
        }
    }

    fn push_slatted_timber_bench(
        &mut self,
        origin: [f32; 3],
        size: [f32; 3],
        steel_inst: i32,
        timber_inst: i32,
    ) {
        let [x0, y0, z0] = origin;
        let [w, d, h] = size;
        let seat_h = 0.45_f32.min(h);
        let slat_t = 0.055_f32;
        let leg_w = 0.07_f32;
        let inset = 0.16_f32;

        for lx in [x0 + inset, x0 + w - inset - leg_w] {
            self.push_box(
                [lx, y0 + 0.04, z0],
                [leg_w, d - 0.08, seat_h - slat_t],
                steel_inst,
            );
        }
        self.push_box(
            [x0 + inset, y0 + d * 0.5 - 0.03, z0 + seat_h - slat_t - 0.05],
            [w - inset * 2.0, 0.06, 0.05],
            steel_inst,
        );

        let slats = 4_usize;
        let gap = 0.018_f32;
        let slat_d = (d - gap * ((slats - 1) as f32)) / slats as f32;
        for i in 0..slats {
            let sy = y0 + (i as f32) * (slat_d + gap);
            self.push_box(
                [x0, sy, z0 + seat_h - slat_t],
                [w, slat_d, slat_t],
                timber_inst,
            );
        }
    }

    fn push_palm_tree(
        &mut self,
        origin: [f32; 3],
        size: [f32; 3],
        trunk_inst: i32,
        canopy_inst: i32,
    ) {
        let cx = origin[0] + size[0] * 0.5;
        let cy = origin[1] + size[1] * 0.5;
        let z0 = origin[2];
        let h = size[2];
        let span = size[0].min(size[1]);

        let r_bot = (span * 0.075).clamp(0.12, 0.26);
        let r_top = r_bot * 0.68;
        let z_crown = z0 + h * 0.78;
        self.push_frustum_prism(cx, cy, z0, z_crown, r_bot, r_top, 8, trunk_inst);

        // Central crown tuft.
        self.push_frustum_prism(
            cx,
            cy,
            z_crown - h * 0.04,
            z0 + h,
            r_top * 1.4,
            0.0,
            8,
            canopy_inst,
        );

        // Eight arched radiating palm fronds.
        let frond_r = span * 0.49;
        let frond_half_w = (span * 0.075).clamp(0.12, 0.28);
        let frond_thick = (h * 0.02).clamp(0.06, 0.14);
        for i in 0..8_usize {
            let angle = std::f32::consts::TAU * (i as f32) / 8.0;
            let (sa, ca) = angle.sin_cos();
            let px = -sa * frond_half_w;
            let py = ca * frond_half_w;

            let p0 = [cx + ca * r_top, cy + sa * r_top, z_crown];
            let p1 = [
                cx + ca * (frond_r * 0.58),
                cy + sa * (frond_r * 0.58),
                z0 + h * 0.94,
            ];
            let p2 = [cx + ca * frond_r, cy + sa * frond_r, z0 + h * 0.74];

            // Inner ascending blade quad + bottom face.
            let a0 = [p0[0] - px, p0[1] - py, p0[2]];
            let a1 = [p0[0] + px, p0[1] + py, p0[2]];
            let b1 = [p1[0] + px, p1[1] + py, p1[2]];
            let b0 = [p1[0] - px, p1[1] - py, p1[2]];
            let up_n = normalize3_f32([-ca * 0.25, -sa * 0.25, 0.96]);
            self.push_quad([a0, a1, b1, b0], up_n, canopy_inst);
            self.push_quad(
                [
                    [a1[0], a1[1], a1[2] - frond_thick],
                    [a0[0], a0[1], a0[2] - frond_thick],
                    [b0[0], b0[1], b0[2] - frond_thick],
                    [b1[0], b1[1], b1[2] - frond_thick],
                ],
                [-up_n[0], -up_n[1], -up_n[2]],
                canopy_inst,
            );

            // Outer drooping frond tip triangle (top + underside).
            let tip_n = normalize3_f32([ca * 0.35, sa * 0.35, 0.93]);
            self.push_tri([b0, b1, p2], tip_n, canopy_inst);
            self.push_tri(
                [
                    [b1[0], b1[1], b1[2] - frond_thick],
                    [b0[0], b0[1], b0[2] - frond_thick],
                    [p2[0], p2[1], p2[2] - frond_thick * 0.5],
                ],
                [-tip_n[0], -tip_n[1], -tip_n[2]],
                canopy_inst,
            );
        }
    }

    fn push_sloped_ramp(&mut self, origin: [f32; 3], size: [f32; 3], inst_idx: i32) {
        let [x0, y0, z0] = origin;
        let [x1, y1, z1] = [x0 + size[0], y0 + size[1], z0 + size[2]];

        let p000 = [x0, y0, z0];
        let p100 = [x1, y0, z0];
        let p110 = [x1, y1, z0];
        let p010 = [x0, y1, z0];
        let p111 = [x1, y1, z1];
        let p011 = [x0, y1, z1];

        let dy = size[1];
        let dz = size[2];
        let inv = 1.0 / dy.hypot(dz).max(1e-6);
        let n_slope = [0.0, -dz * inv, dy * inv];

        // Bottom, back vertical, sloped top deck, and left/right triangular cheek walls.
        self.push_quad([p000, p010, p110, p100], [0.0, 0.0, -1.0], inst_idx);
        self.push_quad([p110, p010, p011, p111], [0.0, 1.0, 0.0], inst_idx);
        self.push_quad([p000, p100, p111, p011], n_slope, inst_idx);
        self.push_tri([p010, p000, p011], [-1.0, 0.0, 0.0], inst_idx);
        self.push_tri([p100, p110, p111], [1.0, 0.0, 0.0], inst_idx);
    }

    fn push_glass_balustrade(
        &mut self,
        origin: [f32; 3],
        size: [f32; 3],
        frame_inst: i32,
        glass_inst: i32,
    ) {
        let [x0, y0, z0] = origin;
        let [w, d, h] = size;
        let post_w = (w * 0.025).clamp(0.045, 0.08);
        let rail_h = (h * 0.045).clamp(0.04, 0.065);
        let shoe_h = (h * 0.07).clamp(0.06, 0.10);

        // Dark metal base shoe, top handrail, and 3 vertical stanchion posts.
        self.push_box([x0, y0, z0], [w, d, shoe_h], frame_inst);
        self.push_box([x0, y0, z0 + h - rail_h], [w, d, rail_h], frame_inst);
        let post_xs = [x0, x0 + (w - post_w) * 0.5, x0 + w - post_w];
        for px in post_xs {
            self.push_box([px, y0, z0], [post_w, d, h], frame_inst);
        }

        // Translucent cyan-tinted glazing panel recessed between base shoe and top handrail.
        let glass_d = (d * 0.35).clamp(0.015, d);
        let glass_y = y0 + (d - glass_d) * 0.5;
        let glass_w = (w - post_w * 2.0).max(w * 0.5);
        let glass_h = (h - shoe_h - rail_h).max(h * 0.5);
        self.push_box(
            [x0 + post_w, glass_y, z0 + shoe_h],
            [glass_w, glass_d, glass_h],
            glass_inst,
        );
    }

    fn push_stepped_footing(&mut self, origin: [f32; 3], size: [f32; 3], inst_idx: i32) {
        let [x0, y0, z0] = origin;
        let [w, d, h] = size;
        let base_h = h * 0.58;
        let plinth_h = h - base_h;
        let inset_x = w * 0.18;
        let inset_y = d * 0.18;

        // Wide lower concrete footing pad + centered upper stepped plinth.
        self.push_box([x0, y0, z0], [w, d, base_h], inst_idx);
        self.push_box(
            [x0 + inset_x, y0 + inset_y, z0 + base_h],
            [w - inset_x * 2.0, d - inset_y * 2.0, plinth_h],
            inst_idx,
        );
    }
}

/// Appends tessellated 3D meshes for placed `CustomJson` parametric family instances.
#[allow(clippy::too_many_arguments)]
fn append_family_custom_json_meshes(
    snapshot: &PigSnapshot,
    origin_shift_m: [f64; 3],
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
    instance_color_overrides: &mut Vec<Option<[f32; 3]>>,
) {
    let existing: std::collections::BTreeSet<NodeId> = instance_nodes.iter().copied().collect();
    let mut buffers = MeshBuffers {
        positions,
        normals,
        indices,
        vertex_instance,
    };

    let mut push_part = |node_id: NodeId,
                         color_override: Option<[f32; 3]>,
                         pivot_xy: [f32; 2],
                         rot_rad: f32|
     -> i32 {
        let inst_idx = instance_nodes.len() as i32;
        instance_nodes.push(node_id);
        instance_color_overrides.push(color_override);
        if rot_rad.abs() <= 1e-6 {
            instance_transforms.extend_from_slice(&[
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]);
        } else {
            let (s, c) = rot_rad.sin_cos();
            let [ox, oy] = pivot_xy;
            let tx = ox - (ox * c - oy * s);
            let ty = oy - (ox * s + oy * c);
            instance_transforms.extend_from_slice(&[
                c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, tx, ty, 0.0, 1.0,
            ]);
        }
        inst_idx
    };

    for (&node_id, node) in &snapshot.nodes {
        if existing.contains(&node_id) {
            continue;
        }
        let NodePayload::CustomJson(val) = &node.payload else {
            continue;
        };
        if let Ok(wall) = WallSpec::deserialize(val) {
            let dx = wall.end[0] - wall.start[0];
            let dy = wall.end[1] - wall.start[1];
            let len = dx.hypot(dy);
            let thick = wall.assembly.total_thickness_m().max(0.05);
            if len > 1e-4 && wall.height_m > 1e-4 {
                let origin = shift_point_f64(
                    [wall.start[0], wall.start[1], wall.base_elevation_m],
                    origin_shift_m,
                );
                let rot_rad = dy.atan2(dx) as f32;
                let inst_idx = push_part(node_id, None, [origin[0], origin[1]], rot_rad);
                buffers.push_box(
                    [origin[0], origin[1] - (thick as f32) * 0.5, origin[2]],
                    [len as f32, thick as f32, wall.height_m as f32],
                    inst_idx,
                );
            }
            continue;
        }
        let Some(origin_f64) = parse_json_vec3_f64(val.get("origin")) else {
            continue;
        };
        let origin = [
            (origin_f64[0] - origin_shift_m[0]) as f32,
            (origin_f64[1] - origin_shift_m[1]) as f32,
            (origin_f64[2] - origin_shift_m[2]) as f32,
        ];
        let Some(dims) = parse_json_vec3(val.get("dimensions_m")) else {
            continue;
        };
        if dims.iter().any(|&d| !d.is_finite() || d <= 1e-4) {
            continue;
        }
        let rot_rad = val
            .get("rotation_rad")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0) as f32;
        let pivot_xy = [origin[0], origin[1]];

        let family_id = val
            .get("family_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let category = val
            .get("category")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");

        if family_id == "site-broadleaf-tree" {
            let planter_inst = push_part(node_id, Some([0.740, 0.760, 0.785]), pivot_xy, rot_rad);
            let soil_inst = push_part(node_id, Some([0.195, 0.145, 0.105]), pivot_xy, rot_rad);
            let trunk_inst = push_part(node_id, Some([0.390, 0.250, 0.145]), pivot_xy, rot_rad);
            let canopy_deep = push_part(node_id, Some([0.195, 0.485, 0.250]), pivot_xy, rot_rad);
            let canopy_mid = push_part(node_id, Some([0.275, 0.605, 0.315]), pivot_xy, rot_rad);
            let canopy_sun = push_part(node_id, Some([0.380, 0.725, 0.365]), pivot_xy, rot_rad);
            buffers.push_broadleaf_tree(
                origin,
                dims,
                planter_inst,
                soil_inst,
                trunk_inst,
                canopy_deep,
                canopy_mid,
                canopy_sun,
            );
        } else if family_id == "site-palm-tree" {
            let trunk_inst = push_part(node_id, Some([0.460, 0.320, 0.200]), pivot_xy, rot_rad);
            let canopy_inst = push_part(node_id, Some([0.260, 0.580, 0.300]), pivot_xy, rot_rad);
            buffers.push_palm_tree(origin, dims, trunk_inst, canopy_inst);
        } else if matches!(family_id, "furn-plaza-bench" | "bench-concrete-plaza") {
            let paving_inst = push_part(node_id, Some([0.420, 0.455, 0.505]), pivot_xy, rot_rad);
            let steel_inst = push_part(node_id, Some([0.240, 0.260, 0.300]), pivot_xy, rot_rad);
            let concrete_inst = push_part(node_id, Some([0.740, 0.760, 0.780]), pivot_xy, rot_rad);
            buffers.push_precast_concrete_bench(
                origin,
                dims,
                paving_inst,
                steel_inst,
                concrete_inst,
            );
        } else if matches!(family_id, "furn-timber-bench" | "bench-timber-slatted") {
            let steel_inst = push_part(node_id, Some([0.240, 0.260, 0.300]), pivot_xy, rot_rad);
            let timber_inst = push_part(node_id, Some([0.740, 0.485, 0.240]), pivot_xy, rot_rad);
            buffers.push_slatted_timber_bench(origin, dims, steel_inst, timber_inst);
        } else if family_id == "ramp-accessible-1-12" || category == "ramp" {
            let inst_idx = push_part(node_id, None, pivot_xy, rot_rad);
            buffers.push_sloped_ramp(origin, dims, inst_idx);
        } else if family_id == "railing-glass-balustrade" || category == "railing" {
            let frame_inst = push_part(node_id, Some([0.200, 0.240, 0.300]), pivot_xy, rot_rad);
            let glass_inst = push_part(node_id, Some([0.460, 0.780, 0.880]), pivot_xy, rot_rad);
            buffers.push_glass_balustrade(origin, dims, frame_inst, glass_inst);
        } else if matches!(family_id, "struct-pad-footing" | "struct-pile-cap")
            || category == "foundation"
        {
            let inst_idx = push_part(node_id, None, pivot_xy, rot_rad);
            buffers.push_stepped_footing(origin, dims, inst_idx);
        } else if family_id.contains("gable") {
            let roof_inst = push_part(node_id, None, pivot_xy, rot_rad);
            let cladding_inst = push_part(node_id, Some([0.815, 0.835, 0.865]), pivot_xy, rot_rad);
            let trim_inst = push_part(node_id, Some([0.195, 0.225, 0.275]), pivot_xy, rot_rad);
            buffers.push_gable_roof(origin, dims, roof_inst, cladding_inst, trim_inst);
        } else if category == "stair" {
            let concrete_inst = push_part(node_id, None, pivot_xy, rot_rad);
            let rail_inst = push_part(node_id, Some([0.200, 0.240, 0.300]), pivot_xy, rot_rad);
            buffers.push_stepped_stair(origin, dims, concrete_inst, rail_inst);
        } else {
            let inst_idx = push_part(node_id, None, pivot_xy, rot_rad);
            buffers.push_box(origin, dims, inst_idx);
        }
    }
}

fn parse_json_vec3_f64(val: Option<&serde_json::Value>) -> Option<[f64; 3]> {
    let arr = val?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    let x = arr[0].as_f64()?;
    let y = arr[1].as_f64()?;
    let z = arr[2].as_f64()?;
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some([x, y, z])
}

fn parse_json_vec3(val: Option<&serde_json::Value>) -> Option<[f32; 3]> {
    let [x, y, z] = parse_json_vec3_f64(val)?;
    Some([x as f32, y as f32, z as f32])
}

/// Extracts sharp structural/architectural edges (dihedral angle > ~31 deg or boundary) in world
/// space while suppressing coplanar face-split diagonals.
fn extract_feature_edges(
    positions: &[f32],
    indices: &[i32],
    vertex_instance: &[i32],
    instance_transforms: &[f32],
) -> Vec<([f32; 3], [f32; 3], usize)> {
    type QuantPos = [i32; 3];
    type EdgeKey = (usize, QuantPos, QuantPos);
    type EdgeRecord = ([f32; 3], [f32; 3], Vec<[f32; 3]>);

    let transform_point = |vert_idx: usize| -> Option<(usize, [f32; 3])> {
        let p_off = vert_idx.checked_mul(3)?;
        let lp = [
            *positions.get(p_off)?,
            *positions.get(p_off + 1)?,
            *positions.get(p_off + 2)?,
        ];
        let inst_idx = usize::try_from(*vertex_instance.get(vert_idx)?).ok()?;
        let mat_off = inst_idx.checked_mul(16)?;
        let m = instance_transforms.get(mat_off..mat_off + 16)?;
        let wx = m[0] * lp[0] + m[4] * lp[1] + m[8] * lp[2] + m[12];
        let wy = m[1] * lp[0] + m[5] * lp[1] + m[9] * lp[2] + m[13];
        let wz = m[2] * lp[0] + m[6] * lp[1] + m[10] * lp[2] + m[14];
        let ww = m[3] * lp[0] + m[7] * lp[1] + m[11] * lp[2] + m[15];
        let inv_w = if ww.abs() > 1e-6 { 1.0 / ww } else { 1.0 };
        Some((inst_idx, [wx * inv_w, wy * inv_w, wz * inv_w]))
    };

    let quantize = |p: [f32; 3]| -> QuantPos {
        [
            (p[0] * 1000.0).round() as i32,
            (p[1] * 1000.0).round() as i32,
            (p[2] * 1000.0).round() as i32,
        ]
    };

    let mut edge_faces: BTreeMap<EdgeKey, EdgeRecord> = BTreeMap::new();

    for tri in indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let (Some((inst0, p0)), Some((_, p1)), Some((_, p2))) = (
            transform_point(i0),
            transform_point(i1),
            transform_point(i2),
        ) else {
            continue;
        };
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let face_nrm = normalize3_f32(cross3_f32(e1, e2));

        let q0 = quantize(p0);
        let q1 = quantize(p1);
        let q2 = quantize(p2);

        for (qa, qb, pa, pb) in [(q0, q1, p0, p1), (q1, q2, p1, p2), (q2, q0, p2, p0)] {
            if qa == qb {
                continue;
            }
            let (key, a, b) = if qa < qb {
                ((inst0, qa, qb), pa, pb)
            } else {
                ((inst0, qb, qa), pb, pa)
            };
            let entry = edge_faces.entry(key).or_insert_with(|| (a, b, Vec::new()));
            entry.2.push(face_nrm);
        }
    }

    let mut out = Vec::with_capacity(edge_faces.len() / 2);
    for ((inst_idx, _, _), (a, b, normals)) in edge_faces {
        let keep = if normals.len() < 2 {
            true
        } else {
            let n0 = normals[0];
            normals.iter().skip(1).any(|&n| dot3_f32(n0, n) < 0.85)
        };
        if keep {
            out.push((a, b, inst_idx));
        }
    }
    out
}

/// Custom `dioxus-native` [`Widget`] using [`GpuCompositor`] with a depth-buffered CPU rasterizer fallback.
pub struct AecrViewportWidget {
    bridge: SharedViewportBridge,
    gpu: Option<GpuCompositor>,
    pending_unregister: Vec<ResourceId>,
    cached_cpu_scene: Option<CachedCpuScene>,
    cpu_tessellation_count: u64,
    last_frame_revision: u64,
    last_frame_size: (u32, u32),
    last_frame_theme: ThemeMode,
    last_frame_visibility: VisibilityMode,
    cached_blob: Option<Blob<u8>>,
}

impl AecrViewportWidget {
    /// Creates an [`AecrViewportWidget`] bound to `bridge`.
    #[must_use]
    pub fn new(bridge: SharedViewportBridge) -> Self {
        Self {
            bridge,
            gpu: None,
            pending_unregister: Vec::new(),
            cached_cpu_scene: None,
            cpu_tessellation_count: 0,
            last_frame_revision: 0,
            last_frame_size: (0, 0),
            last_frame_theme: ThemeMode::Dark,
            last_frame_visibility: VisibilityMode::All,
            cached_blob: None,
        }
    }

    /// Returns the number of CPU scene tessellations executed by this widget.
    #[must_use]
    pub const fn cpu_tessellation_count(&self) -> u64 {
        self.cpu_tessellation_count
    }

    fn is_cache_valid(&self, snap: &ViewportSnapshot, width: u32, height: u32) -> bool {
        self.cached_blob.is_some()
            && self.last_frame_revision == snap.scene_revision
            && self.last_frame_size == (width, height)
            && self.last_frame_theme == snap.theme
            && self.last_frame_visibility == snap.visibility
    }

    fn store_cached_frame(
        &mut self,
        snap: &ViewportSnapshot,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Blob<u8> {
        let blob = Blob::from(rgba);
        self.cached_blob = Some(blob.clone());
        self.last_frame_revision = snap.scene_revision;
        self.last_frame_size = (width, height);
        self.last_frame_theme = snap.theme;
        self.last_frame_visibility = snap.visibility.clone();
        blob
    }

    fn ensure_cpu_scene(&mut self, snap: &ViewportSnapshot) -> Option<&CachedCpuScene> {
        let needs_rebuild = self.cached_cpu_scene.as_ref().is_none_or(|cached| {
            cached.geometry_revision != snap.geometry_revision
                || cached.origin_shift_m != snap.origin_shift_m
        });
        if needs_rebuild {
            let built = CachedCpuScene::build(snap)?;
            self.cached_cpu_scene = Some(built);
            self.cpu_tessellation_count = self.cpu_tessellation_count.saturating_add(1);
        }
        self.cached_cpu_scene.as_ref()
    }

    fn render_gpu_resource(
        &mut self,
        render_ctx: &mut dyn RenderContext,
        snap: &ViewportSnapshot,
        width: u32,
        height: u32,
    ) -> Option<ResourceId> {
        if self.gpu.is_none() {
            let ctx_any = render_ctx.renderer_specific_context()?;
            let device_handle = ctx_any.downcast::<DeviceHandle>().ok()?;
            self.gpu = Some(GpuCompositor::new(*device_handle));
        }

        let gpu = self.gpu.as_mut()?;
        let resource_id = gpu.render_frame(render_ctx, snap, width, height)?;
        self.last_frame_revision = snap.scene_revision;
        self.last_frame_size = (width, height);
        self.last_frame_theme = snap.theme;
        self.last_frame_visibility = snap.visibility.clone();
        Some(resource_id)
    }

    /// Renders `snap` via the CPU BIM rasterizer, caching tessellated geometry and output pixels.
    #[must_use]
    pub fn render_cpu_frame(
        &mut self,
        snap: &ViewportSnapshot,
        width: u32,
        height: u32,
    ) -> Option<Blob<u8>> {
        if width == 0 || height == 0 {
            return None;
        }
        if self.is_cache_valid(snap, width, height) {
            return self.cached_blob.clone();
        }
        let rgba = {
            let scene = self.ensure_cpu_scene(snap)?;
            rasterize_cpu_scene(scene, snap, width, height)?
        };
        Some(self.store_cached_frame(snap, width, height, rgba))
    }
}

impl Widget for AecrViewportWidget {
    fn destroy_surfaces(&mut self) {
        self.cached_blob = None;
        if let Some(gpu) = self.gpu.as_mut()
            && let Some(old_id) = gpu.release_targets()
        {
            self.pending_unregister.push(old_id);
        }
    }

    fn requires_redraw(&self) -> bool {
        self.bridge.lock().ok().is_some_and(|guard| {
            guard.dirty
                || guard.latest.scene_revision != self.last_frame_revision
                || guard.latest.theme != self.last_frame_theme
                || guard.latest.visibility != self.last_frame_visibility
        })
    }

    fn paint(
        &mut self,
        render_ctx: &mut dyn RenderContext,
        _styles: &ComputedStyles,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Scene {
        for old_id in self.pending_unregister.drain(..) {
            render_ctx.unregister_resource(old_id);
        }

        let mut out = Scene::new();
        if width == 0 || height == 0 {
            return out;
        }

        let effective_scale = sanitize_scale_factor(scale);
        let logical_size = physical_to_logical_size(width, height, effective_scale);

        let snap = match self.bridge.lock() {
            Ok(mut guard) => {
                guard.last_physical_size = (width, height);
                guard.scale_factor = effective_scale;
                guard.last_size = logical_size;
                guard.has_painted = true;
                guard.dirty = false;
                guard.latest.clone()
            }
            Err(_) => return out,
        };

        let bounds = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));

        if let Some(resource_id) = self.render_gpu_resource(render_ctx, &snap, width, height) {
            out.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                Paint::Resource(ImageBrush {
                    image: resource_id,
                    sampler: ImageSampler::default(),
                }),
                None,
                &bounds,
                AntiAliasing::Disabled,
            );
            crate::gpu_sentinel::mark_first_frame_rendered();
            return out;
        }

        if let Some(data) = self.render_cpu_frame(&snap, width, height) {
            let image = ImageData {
                data,
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width,
                height,
            };
            let brush = ImageBrush::new(image);
            out.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                Paint::Image(brush.as_ref()),
                None,
                &bounds,
                AntiAliasing::Disabled,
            );
        } else {
            let bg = match snap.theme {
                ThemeMode::Dark => DARK_CLEAR_RGBA_U8,
                ThemeMode::Light => LIGHT_CLEAR_RGBA_U8,
            };
            out.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                Paint::Solid(Color::from_rgba8(bg[0], bg[1], bg[2], bg[3])),
                None,
                &bounds,
                AntiAliasing::Disabled,
            );
        }
        crate::gpu_sentinel::mark_first_frame_rendered();
        out
    }
}

/// Renders `snap` to an `RGBA8` buffer using the depth-buffered CPU BIM rasterizer.
#[must_use]
pub fn render_cpu_rgba8(snap: &ViewportSnapshot, width: u32, height: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let scene = CachedCpuScene::build(snap)?;
    rasterize_cpu_scene(&scene, snap, width, height)
}

fn rasterize_cpu_scene(
    scene: &CachedCpuScene,
    snap: &ViewportSnapshot,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 {
        return None;
    }
    let w_usize = usize::try_from(width).ok()?;
    let h_usize = usize::try_from(height).ok()?;
    let pixel_count = w_usize.checked_mul(h_usize)?;
    let byte_count = pixel_count.checked_mul(4)?;

    let clear = match snap.theme {
        ThemeMode::Dark => DARK_CLEAR_RGBA_U8,
        ThemeMode::Light => LIGHT_CLEAR_RGBA_U8,
    };
    let mut color_buf = vec![0_u8; byte_count];
    for px in color_buf.as_chunks_mut::<4>().0 {
        *px = clear;
    }
    let mut depth_buf = vec![1.0_f32; pixel_count];

    let shift = scene.origin_shift_m;
    let aspect = f64::from(width) / f64::from(height);
    let vp = snap.camera.view_proj_f32(aspect, shift).ok()?;
    let grid_z = (0.0 - shift[2]) as f32;

    if scene.is_empty() {
        draw_floor_grid_at_z(
            &mut color_buf,
            &mut depth_buf,
            w_usize,
            h_usize,
            &vp,
            snap.theme,
            !snap.show_mep_systems && !snap.show_electrical,
            grid_z,
        );
        return Some(color_buf);
    }

    let instance_states = GpuCompositor::pack_instance_states(
        &scene.instance_nodes,
        &snap.overlay_states,
        &snap.visibility,
    );
    let default_xray_active =
        snap.show_rebar_cages || snap.show_mep_systems || snap.show_electrical;
    let instance_rgba: Vec<[f32; 4]> = scene
        .instance_nodes
        .iter()
        .enumerate()
        .map(|(idx, node_id)| {
            let base_rgb = scene
                .instance_color_overrides
                .get(idx)
                .copied()
                .flatten()
                .unwrap_or_else(|| {
                    architectural_material_color(&snap.snapshot, *node_id, idx, snap.theme)
                });
            let xray_role = scene
                .instance_xray_roles
                .get(idx)
                .copied()
                .unwrap_or(RebarXrayRole::Opaque);
            resolve_instance_rgba(snap, *node_id, base_rgb, xray_role, default_xray_active)
        })
        .collect();
    let instance_colors: Vec<[f32; 3]> = instance_rgba.iter().map(|c| [c[0], c[1], c[2]]).collect();

    let section_planes = snap.section_box.to_gpu_planes(shift);
    let eye_f64 = snap.camera.eye();
    let eye = [
        (eye_f64[0] - shift[0]) as f32,
        (eye_f64[1] - shift[1]) as f32,
        (eye_f64[2] - shift[2]) as f32,
    ];
    let mut lighting = snap.lighting_preset.to_config();
    if let Some(sun_dir) = snap.sun_dir_override {
        lighting.sun_direction = sun_dir;
    }
    let light_dir = normalize3_f32(lighting.sun_direction);
    let fill_dir = normalize3_f32([-lighting.sun_direction[0], -lighting.sun_direction[1], 0.42]);

    // Ground contact shadow beneath the building footprint (`0..18m x 0..12m`) before solids.
    if !snap.show_civil_site && shift == [0.0; 3] {
        draw_ground_contact_shadow(&mut color_buf, w_usize, h_usize, &vp, snap.theme);
    }

    let fea_field = if snap.analysis_overlay {
        FeaDisplacementField::from_records(
            &snap.nodal_displacements,
            &snap.active_load_case,
            &snap.snapshot,
            &scene.instance_nodes,
            shift,
        )
    } else {
        FeaDisplacementField::empty(0)
    };

    let ctx = RasterContext {
        width: w_usize,
        height: h_usize,
        vp,
        eye,
        light_dir,
        fill_dir,
        lighting,
        section_planes,
        section_enabled: snap.section_enabled,
        analysis_overlay: snap.analysis_overlay,
        render_mode: snap.render_mode,
        theme: snap.theme,
        instance_colors: &instance_colors,
        fea_field: &fea_field,
    };

    if snap.show_civil_site {
        draw_civil_site_3d(&ctx, &mut color_buf, &mut depth_buf);
    }

    let has_translucent_instances = instance_rgba.iter().any(|c| c[3] < 0.999);
    let xray_active = default_xray_active || snap.show_clash_markers || has_translucent_instances;

    for tri in scene.indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };

        let Some(v0) = load_vertex(
            i0,
            &scene.positions,
            &scene.normals,
            &scene.vertex_instance,
            &scene.instance_transforms,
            &instance_states,
            &fea_field,
            &ctx.vp,
            ctx.analysis_overlay,
        ) else {
            continue;
        };
        if v0.state == OverlayState::Added as u32 && ctx.render_mode != RenderMode::DiffOverlay {
            continue;
        }
        if instance_rgba.get(v0.inst_idx).is_some_and(|c| c[3] < 0.999) {
            continue;
        }
        let Some(v1) = load_vertex(
            i1,
            &scene.positions,
            &scene.normals,
            &scene.vertex_instance,
            &scene.instance_transforms,
            &instance_states,
            &fea_field,
            &ctx.vp,
            ctx.analysis_overlay,
        ) else {
            continue;
        };
        let Some(v2) = load_vertex(
            i2,
            &scene.positions,
            &scene.normals,
            &scene.vertex_instance,
            &scene.instance_transforms,
            &instance_states,
            &fea_field,
            &ctx.vp,
            ctx.analysis_overlay,
        ) else {
            continue;
        };

        let mut clipped_verts = [v0, v1, v2, v0];
        let count = clip_triangle_near(&mut clipped_verts);
        if count < 3 {
            continue;
        }
        rasterize_triangle(
            &ctx,
            clipped_verts[0],
            clipped_verts[1],
            clipped_verts[2],
            &mut color_buf,
            &mut depth_buf,
        );
        if count == 4 {
            rasterize_triangle(
                &ctx,
                clipped_verts[0],
                clipped_verts[2],
                clipped_verts[3],
                &mut color_buf,
                &mut depth_buf,
            );
        }
    }

    let edge_depth_buf = if xray_active {
        let opaque_depth = depth_buf.clone();
        if snap.show_rebar_cages {
            let mut active_cages: Vec<MemberRebarSchedule> = scene
                .rebar_cages
                .iter()
                .filter(|c| snap.visibility.is_visible(c.node_id))
                .cloned()
                .collect();
            for &sel_id in &snap.selected {
                if snap.visibility.is_visible(sel_id)
                    && !active_cages.iter().any(|c| c.node_id == sel_id)
                    && let Some(node) = snap.snapshot.nodes.get(&sel_id)
                    && let Ok(Some(extra)) = build_member_rebar_schedule(node)
                {
                    active_cages.push(extra);
                }
            }
            draw_rebar_cages_3d(
                &active_cages,
                shift,
                &mut color_buf,
                &mut depth_buf,
                w_usize,
                h_usize,
                &vp,
                &section_planes,
                snap.section_enabled,
                snap.theme,
            );
        }
        if snap.show_mep_systems {
            draw_mep_systems_3d(&ctx, &mut color_buf, &mut depth_buf);
        }
        if snap.show_electrical {
            draw_electrical_system_3d(&ctx, &mut color_buf, &mut depth_buf);
        }
        if snap.show_clash_markers {
            draw_clash_coordination_3d(&ctx, snap, &mut color_buf, &mut depth_buf);
        }
        let use_legacy_xray_shells = default_xray_active
            && !snap.show_clash_markers
            && !snap.show_timeliner_4d
            && snap.appearance_profile == AppearanceProfile::Default
            && snap.appearance_rules.is_empty();
        if use_legacy_xray_shells {
            rasterize_xray_concrete_shells(
                &ctx,
                scene,
                &instance_states,
                &opaque_depth,
                &mut color_buf,
                snap.show_mep_systems || snap.show_electrical,
            );
        } else if has_translucent_instances {
            rasterize_translucent_instances(
                &ctx,
                scene,
                &instance_states,
                &instance_rgba,
                &opaque_depth,
                &mut color_buf,
            );
        }
        Some(opaque_depth)
    } else {
        None
    };

    // Crisp 1px silhouette & structural edge outlines (Revit/Tekla shaded-with-edges style) plus
    // bright selection outlines (especially critical in FEA Analysis contour and Rebar modes).
    if matches!(snap.render_mode, RenderMode::PbrLite | RenderMode::Clay) || xray_active {
        let base_edge_rgba = match snap.theme {
            ThemeMode::Light => [51_u8, 65, 85, 196], // crisp dark-slate #334155
            ThemeMode::Dark => [18_u8, 26, 38, 210],  // crisp structural crease #121a26
        };
        let xray_frame_edge_rgba = match snap.theme {
            ThemeMode::Light => [51_u8, 84, 124, 152],
            ThemeMode::Dark => [148_u8, 196, 245, 138],
        };
        let xray_slab_edge_rgba = match snap.theme {
            ThemeMode::Light => [71_u8, 85, 105, 62],
            ThemeMode::Dark => [120_u8, 152, 192, 58],
        };
        let edge_depth = edge_depth_buf.as_deref().unwrap_or(&depth_buf);
        let mut selected_edges: Vec<([f32; 3], [f32; 3])> = Vec::new();
        for &(a, b, inst_idx) in &scene.feature_edges {
            let raw_inst_state = instance_states.get(inst_idx).copied().unwrap_or(0);
            if is_hidden_flag(raw_inst_state) {
                continue;
            }
            let inst_state = ((raw_inst_state as u32) & !INSTANCE_FLAG_HIDDEN) as i32;
            if inst_state == OverlayState::Added as i32
                && snap.render_mode != RenderMode::DiffOverlay
            {
                continue;
            }
            let (pa, pb) = if snap.analysis_overlay {
                let da = fea_field.deformed_offset_m(a, inst_idx);
                let db = fea_field.deformed_offset_m(b, inst_idx);
                (
                    [a[0] + da[0], a[1] + da[1], a[2] + da[2]],
                    [b[0] + db[0], b[1] + db[1], b[2] + db[2]],
                )
            } else {
                (a, b)
            };
            if (snap.analysis_overlay || snap.show_rebar_cages || snap.section_enabled)
                && inst_state == OverlayState::Selected as i32
            {
                selected_edges.push((pa, pb));
            } else {
                let edge_rgba = if snap.show_timeliner_4d {
                    let inst_alpha = instance_rgba.get(inst_idx).map_or(1.0, |c| c[3]);
                    if inst_alpha <= 0.20 {
                        match snap.theme {
                            ThemeMode::Light => [71_u8, 85, 105, 72],
                            ThemeMode::Dark => [148_u8, 184, 224, 78],
                        }
                    } else if inst_alpha < 0.999 {
                        match snap.theme {
                            ThemeMode::Light => [6_u8, 78, 44, 210],
                            ThemeMode::Dark => [8_u8, 68, 38, 220],
                        }
                    } else {
                        base_edge_rgba
                    }
                } else if xray_active {
                    match scene
                        .instance_xray_roles
                        .get(inst_idx)
                        .copied()
                        .unwrap_or(RebarXrayRole::Opaque)
                    {
                        RebarXrayRole::Opaque => base_edge_rgba,
                        RebarXrayRole::FrameMember | RebarXrayRole::CoreWall => {
                            xray_frame_edge_rgba
                        }
                        RebarXrayRole::SuspendedSlab => xray_slab_edge_rgba,
                    }
                } else {
                    base_edge_rgba
                };
                draw_edge_line_3d(
                    &mut color_buf,
                    edge_depth,
                    w_usize,
                    h_usize,
                    &vp,
                    pa,
                    pb,
                    edge_rgba,
                    &section_planes,
                    snap.section_enabled,
                );
            }
        }
        for &(pa, pb) in &selected_edges {
            draw_selected_outline_3d(
                &mut color_buf,
                edge_depth,
                w_usize,
                h_usize,
                &vp,
                pa,
                pb,
                &section_planes,
                snap.section_enabled,
                snap.theme,
                false,
            );
        }
        for &(pa, pb) in &selected_edges {
            draw_selected_outline_3d(
                &mut color_buf,
                edge_depth,
                w_usize,
                h_usize,
                &vp,
                pa,
                pb,
                &section_planes,
                snap.section_enabled,
                snap.theme,
                true,
            );
        }
    }

    if snap.section_enabled {
        draw_section_cut_caps_and_edges(
            scene,
            snap,
            &ctx,
            &instance_states,
            &mut color_buf,
            &mut depth_buf,
        );
    }

    if snap.show_thermal_envelope {
        draw_thermal_envelope_3d(&ctx, &mut color_buf, &mut depth_buf);
    }

    // Soft contact shadows beneath placed site trees and benches over ground or plaza apron (`z = 0.0015`).
    draw_family_contact_shadows(
        &snap.snapshot,
        &snap.visibility,
        shift,
        &mut color_buf,
        &depth_buf,
        w_usize,
        h_usize,
        &vp,
        snap.theme,
    );

    // Translucent cyan/blue 3D ghost solid preview for interactive beam/wall/family authoring.
    draw_authoring_ghost_solid(snap, &mut color_buf, &depth_buf, w_usize, h_usize, &vp);

    if !snap.show_civil_site {
        draw_floor_grid_at_z(
            &mut color_buf,
            &mut depth_buf,
            w_usize,
            h_usize,
            &vp,
            snap.theme,
            !snap.show_mep_systems && !snap.show_electrical,
            grid_z,
        );
    }

    if snap.analysis_overlay {
        draw_fea_support_symbols(
            &snap.snapshot,
            shift,
            &mut color_buf,
            &mut depth_buf,
            w_usize,
            h_usize,
            &vp,
            &section_planes,
            snap.section_enabled,
            snap.theme,
        );
    }

    if snap.section_enabled {
        draw_section_box_gizmo(snap, &vp, &mut color_buf, &depth_buf, w_usize, h_usize);
    }

    Some(color_buf)
}

/// Renders active external linked-model summary boxes and 3D clash intersection beacons.
fn draw_clash_coordination_3d(
    ctx: &RasterContext<'_>,
    snap: &ViewportSnapshot,
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
) {
    let shift = snap.origin_shift_m;

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut vertex_instance = Vec::new();
    let mut inst_colors: Vec<([f32; 3], bool)> = Vec::new();

    {
        let mut buffers = MeshBuffers {
            positions: &mut positions,
            normals: &mut normals,
            indices: &mut indices,
            vertex_instance: &mut vertex_instance,
        };
        for box_item in &snap.linked_summary {
            let inst_idx = inst_colors.len() as i32;
            let (col, is_opaque) = match box_item.active_clash_role {
                Some(ClashPairRole::ElementA) => (CLASH_ELEMENT_A_RGB, true),
                Some(ClashPairRole::ElementB) => (CLASH_ELEMENT_B_RGB, true),
                None if box_item.participates_in_clash => {
                    (linked_discipline_color(&box_item.discipline), true)
                }
                None => (linked_discipline_color(&box_item.discipline), false),
            };
            inst_colors.push((col, is_opaque));
            let o = shift_point_f64(box_item.aabb_min, shift);
            let size = [
                (box_item.aabb_max[0] - box_item.aabb_min[0]).max(0.02) as f32,
                (box_item.aabb_max[1] - box_item.aabb_min[1]).max(0.02) as f32,
                (box_item.aabb_max[2] - box_item.aabb_min[2]).max(0.02) as f32,
            ];
            buffers.push_box(o, size, inst_idx);
        }
    }

    let mut identity_transforms = Vec::with_capacity(inst_colors.len() * 16);
    for _ in 0..inst_colors.len() {
        identity_transforms.extend_from_slice(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
    }
    let edges = extract_feature_edges(&positions, &indices, &vertex_instance, &identity_transforms);

    for tri in indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let inst_idx = usize::try_from(vertex_instance[i0]).unwrap_or(0);
        let (base_col, opaque) = inst_colors
            .get(inst_idx)
            .copied()
            .unwrap_or(([0.65, 0.72, 0.80], true));
        let pts = [
            [
                positions[i0 * 3],
                positions[i0 * 3 + 1],
                positions[i0 * 3 + 2],
            ],
            [
                positions[i1 * 3],
                positions[i1 * 3 + 1],
                positions[i1 * 3 + 2],
            ],
            [
                positions[i2 * 3],
                positions[i2 * 3 + 1],
                positions[i2 * 3 + 2],
            ],
        ];
        let nrm = [normals[i0 * 3], normals[i0 * 3 + 1], normals[i0 * 3 + 2]];
        if opaque {
            rasterize_world_tri_shaded(
                ctx,
                pts,
                nrm,
                0.24,
                26.0,
                |_| base_col,
                color_buf,
                depth_buf,
            );
        } else {
            rasterize_world_tri_shaded_alpha(
                ctx,
                pts,
                nrm,
                0.15,
                20.0,
                CLASH_DIM_ALPHA,
                0.0,
                |_| base_col,
                color_buf,
                depth_buf,
            );
        }
    }

    let edge_rgba = match ctx.theme {
        ThemeMode::Dark => [15_u8, 23, 42, 200],
        ThemeMode::Light => [30_u8, 41, 59, 185],
    };
    for (a, b, inst_idx) in edges {
        if inst_colors.get(inst_idx).is_some_and(|(_, opq)| *opq) {
            draw_edge_line_3d(
                color_buf,
                depth_buf,
                ctx.width,
                ctx.height,
                &ctx.vp,
                a,
                b,
                edge_rgba,
                &ctx.section_planes,
                ctx.section_enabled,
            );
        }
    }

    // Render 3D clash intersection beacons and translucent focus halo.
    let mut b_pos = Vec::new();
    let mut b_nrm = Vec::new();
    let mut b_idx = Vec::new();
    let mut b_vi = Vec::new();
    let mut marker_colors: Vec<([f32; 3], bool)> = Vec::new();
    {
        let mut buffers = MeshBuffers {
            positions: &mut b_pos,
            normals: &mut b_nrm,
            indices: &mut b_idx,
            vertex_instance: &mut b_vi,
        };
        for marker in &snap.clash_markers {
            if marker.status == ClashStatus::Resolved && !marker.selected {
                continue;
            }
            let center = shift_point_f64(marker.point, shift);
            let col = clash_status_color(marker.status);
            let core_inst = marker_colors.len() as i32;
            marker_colors.push((col, false));
            let r = if marker.selected { 0.36_f32 } else { 0.24_f32 };
            buffers.push_geodesic_ellipsoid(center, [r, r, r], 2, core_inst);
            if marker.selected {
                let halo_inst = marker_colors.len() as i32;
                marker_colors.push((col, true));
                let hr = r * 1.45;
                buffers.push_geodesic_ellipsoid(center, [hr, hr, hr], 1, halo_inst);
            }
        }
    }

    for pass_halo in [false, true] {
        for tri in b_idx.as_chunks::<3>().0 {
            let (Ok(i0), Ok(i1), Ok(i2)) = (
                usize::try_from(tri[0]),
                usize::try_from(tri[1]),
                usize::try_from(tri[2]),
            ) else {
                continue;
            };
            let inst_idx = usize::try_from(b_vi[i0]).unwrap_or(0);
            let (col, is_halo) = marker_colors
                .get(inst_idx)
                .copied()
                .unwrap_or(([0.96, 0.22, 0.22], false));
            if is_halo != pass_halo {
                continue;
            }
            let pts = [
                [b_pos[i0 * 3], b_pos[i0 * 3 + 1], b_pos[i0 * 3 + 2]],
                [b_pos[i1 * 3], b_pos[i1 * 3 + 1], b_pos[i1 * 3 + 2]],
                [b_pos[i2 * 3], b_pos[i2 * 3 + 1], b_pos[i2 * 3 + 2]],
            ];
            let nrm = [b_nrm[i0 * 3], b_nrm[i0 * 3 + 1], b_nrm[i0 * 3 + 2]];
            if is_halo {
                rasterize_world_tri_shaded_alpha(
                    ctx,
                    pts,
                    nrm,
                    0.20,
                    24.0,
                    0.34,
                    0.35,
                    |_| col,
                    color_buf,
                    depth_buf,
                );
            } else {
                rasterize_world_tri_shaded(
                    ctx,
                    pts,
                    nrm,
                    0.35,
                    36.0,
                    |_| col,
                    color_buf,
                    depth_buf,
                );
            }
        }
    }

    // Draw a crisp 3D projected wireframe box around the active clash volume.
    if let Some((vmin, vmax)) = snap.active_clash_volume {
        let wire_rgba = match ctx.theme {
            ThemeMode::Dark => [248_u8, 113, 113, 245],
            ThemeMode::Light => [220_u8, 38, 38, 245],
        };
        let mut wire_depth = vec![f32::INFINITY; ctx.width.saturating_mul(ctx.height)];
        for (a, b) in clash_volume_wireframe_edges(vmin, vmax, shift) {
            draw_edge_line_3d(
                color_buf,
                &wire_depth,
                ctx.width,
                ctx.height,
                &ctx.vp,
                a,
                b,
                wire_rgba,
                &ctx.section_planes,
                ctx.section_enabled,
            );
            // Offset slightly in Z for a crisp 2px architectural wireframe read.
            let a2 = [a[0], a[1], a[2] + 0.012];
            let b2 = [b[0], b[1], b[2] + 0.012];
            draw_edge_line_3d(
                color_buf,
                &wire_depth,
                ctx.width,
                ctx.height,
                &ctx.vp,
                a2,
                b2,
                wire_rgba,
                &ctx.section_planes,
                ctx.section_enabled,
            );
        }
        wire_depth.clear();
    }
}

fn rasterize_translucent_instances(
    ctx: &RasterContext<'_>,
    scene: &CachedCpuScene,
    instance_states: &[i32],
    instance_rgba: &[[f32; 4]],
    opaque_depth: &[f32],
    color_buf: &mut [u8],
) {
    let mut layer_depth = opaque_depth.to_vec();
    for tri in scene.indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let Some(v0) = load_vertex(
            i0,
            &scene.positions,
            &scene.normals,
            &scene.vertex_instance,
            &scene.instance_transforms,
            instance_states,
            ctx.fea_field,
            &ctx.vp,
            false,
        ) else {
            continue;
        };
        if v0.state == OverlayState::Added as u32 && ctx.render_mode != RenderMode::DiffOverlay {
            continue;
        }
        let rgba = instance_rgba
            .get(v0.inst_idx)
            .copied()
            .unwrap_or([0.65, 0.72, 0.80, 1.0]);
        if rgba[3] >= 0.999 || rgba[3] <= 0.001 {
            continue;
        }
        let (Some(v1), Some(v2)) = (
            load_vertex(
                i1,
                &scene.positions,
                &scene.normals,
                &scene.vertex_instance,
                &scene.instance_transforms,
                instance_states,
                ctx.fea_field,
                &ctx.vp,
                false,
            ),
            load_vertex(
                i2,
                &scene.positions,
                &scene.normals,
                &scene.vertex_instance,
                &scene.instance_transforms,
                instance_states,
                ctx.fea_field,
                &ctx.vp,
                false,
            ),
        ) else {
            continue;
        };
        let pts = [v0.world_pos, v1.world_pos, v2.world_pos];
        let nrm = normalize3_f32([
            v0.world_nrm[0] + v1.world_nrm[0] + v2.world_nrm[0],
            v0.world_nrm[1] + v1.world_nrm[1] + v2.world_nrm[1],
            v0.world_nrm[2] + v1.world_nrm[2] + v2.world_nrm[2],
        ]);
        let rgb = [rgba[0], rgba[1], rgba[2]];
        rasterize_world_tri_shaded_alpha(
            ctx,
            pts,
            nrm,
            0.12,
            18.0,
            rgba[3],
            0.0,
            |_| rgb,
            color_buf,
            &mut layer_depth,
        );
    }
}

#[derive(Clone, Copy)]
struct RasterContext<'a> {
    width: usize,
    height: usize,
    vp: [[f32; 4]; 4],
    eye: [f32; 3],
    light_dir: [f32; 3],
    fill_dir: [f32; 3],
    lighting: LightingConfig,
    section_planes: [[f32; 4]; 6],
    section_enabled: bool,
    analysis_overlay: bool,
    render_mode: RenderMode,
    theme: ThemeMode,
    instance_colors: &'a [[f32; 3]],
    fea_field: &'a FeaDisplacementField,
}

#[derive(Clone, Copy)]
struct ClipVertex {
    clip: [f32; 4],
    world_pos: [f32; 3],
    world_nrm: [f32; 3],
    state: u32,
    inst_idx: usize,
}

#[allow(clippy::too_many_arguments)]
fn load_vertex(
    vert_idx: usize,
    positions: &[f32],
    normals: &[f32],
    vertex_instance: &[i32],
    instance_transforms: &[f32],
    instance_states: &[i32],
    fea_field: &FeaDisplacementField,
    vp: &[[f32; 4]; 4],
    analysis_overlay: bool,
) -> Option<ClipVertex> {
    let p_off = vert_idx.checked_mul(3)?;
    let local_pos = [
        *positions.get(p_off)?,
        *positions.get(p_off + 1)?,
        *positions.get(p_off + 2)?,
    ];
    let local_nrm = [
        *normals.get(p_off)?,
        *normals.get(p_off + 1)?,
        *normals.get(p_off + 2)?,
    ];

    let inst_i32 = *vertex_instance.get(vert_idx)?;
    let inst_idx = usize::try_from(inst_i32).ok()?;
    let mat_off = inst_idx.checked_mul(16)?;
    let m = instance_transforms.get(mat_off..mat_off + 16)?;

    // Column-major 4x4 model matrix transform.
    let wx = m[0] * local_pos[0] + m[4] * local_pos[1] + m[8] * local_pos[2] + m[12];
    let wy = m[1] * local_pos[0] + m[5] * local_pos[1] + m[9] * local_pos[2] + m[13];
    let wz = m[2] * local_pos[0] + m[6] * local_pos[1] + m[10] * local_pos[2] + m[14];
    let ww = m[3] * local_pos[0] + m[7] * local_pos[1] + m[11] * local_pos[2] + m[15];
    let inv_w = if ww.abs() > 1e-6 { 1.0 / ww } else { 1.0 };
    let mut world_pos = [wx * inv_w, wy * inv_w, wz * inv_w];
    if analysis_overlay {
        let deform = fea_field.deformed_offset_m(world_pos, inst_idx);
        world_pos[0] += deform[0];
        world_pos[1] += deform[1];
        world_pos[2] += deform[2];
    }

    // Cofactor normal transform matching aecr.wgsl.
    let c0 = [m[0], m[1], m[2]];
    let c1 = [m[4], m[5], m[6]];
    let c2 = [m[8], m[9], m[10]];
    let cof0 = cross3_f32(c1, c2);
    let cof1 = cross3_f32(c2, c0);
    let cof2 = cross3_f32(c0, c1);
    let det_sign = if dot3_f32(c0, cof0) >= 0.0 {
        1.0_f32
    } else {
        -1.0_f32
    };
    let n_raw = [
        (cof0[0] * local_nrm[0] + cof1[0] * local_nrm[1] + cof2[0] * local_nrm[2]) * det_sign,
        (cof0[1] * local_nrm[0] + cof1[1] * local_nrm[1] + cof2[1] * local_nrm[2]) * det_sign,
        (cof0[2] * local_nrm[0] + cof1[2] * local_nrm[1] + cof2[2] * local_nrm[2]) * det_sign,
    ];
    let world_nrm = normalize3_f32(n_raw);

    let clip = mul_mat4_vec4(vp, [world_pos[0], world_pos[1], world_pos[2], 1.0]);
    let packed_state = *instance_states.get(inst_idx)?;
    if is_hidden_flag(packed_state) {
        return None;
    }
    let state = (packed_state as u32) & !INSTANCE_FLAG_HIDDEN;

    Some(ClipVertex {
        clip,
        world_pos,
        world_nrm,
        state,
        inst_idx,
    })
}

/// Clips a triangle against the WebGPU near plane `z >= 0` (and `w >= 1e-5`).
/// Returns the number of output vertices (`0`, `3`, or `4`) written into `verts`.
fn clip_triangle_near(verts: &mut [ClipVertex; 4]) -> usize {
    let input = [verts[0], verts[1], verts[2]];
    let mut out = [verts[0]; 4];
    let mut count = 0_usize;

    for i in 0..3 {
        let cur = input[i];
        let next = input[(i + 1) % 3];
        let d_cur = cur.clip[2];
        let d_next = next.clip[2];
        let cur_in = d_cur >= 0.0 && cur.clip[3] > 1e-5;
        let next_in = d_next >= 0.0 && next.clip[3] > 1e-5;

        if cur_in && count < 4 {
            out[count] = cur;
            count += 1;
        }
        if cur_in != next_in && count < 4 {
            let denom = d_cur - d_next;
            let t = if denom.abs() > 1e-7 {
                (d_cur / denom).clamp(0.0, 1.0)
            } else {
                0.5
            };
            out[count] = lerp_clip_vertex(cur, next, t);
            count += 1;
        }
    }

    *verts = out;
    count
}

fn lerp_clip_vertex(a: ClipVertex, b: ClipVertex, t: f32) -> ClipVertex {
    let s = 1.0 - t;
    ClipVertex {
        clip: [
            a.clip[0] * s + b.clip[0] * t,
            a.clip[1] * s + b.clip[1] * t,
            a.clip[2] * s + b.clip[2] * t,
            a.clip[3] * s + b.clip[3] * t,
        ],
        world_pos: [
            a.world_pos[0] * s + b.world_pos[0] * t,
            a.world_pos[1] * s + b.world_pos[1] * t,
            a.world_pos[2] * s + b.world_pos[2] * t,
        ],
        world_nrm: normalize3_f32([
            a.world_nrm[0] * s + b.world_nrm[0] * t,
            a.world_nrm[1] * s + b.world_nrm[1] * t,
            a.world_nrm[2] * s + b.world_nrm[2] * t,
        ]),
        state: a.state,
        inst_idx: a.inst_idx,
    }
}

fn rasterize_triangle(
    ctx: &RasterContext<'_>,
    v0: ClipVertex,
    v1: ClipVertex,
    v2: ClipVertex,
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
) {
    if ctx.width == 0
        || ctx.height == 0
        || v0.clip[3] <= 1e-5
        || v1.clip[3] <= 1e-5
        || v2.clip[3] <= 1e-5
    {
        return;
    }

    let wf = ctx.width as f32;
    let hf = ctx.height as f32;

    let inv_w0 = 1.0 / v0.clip[3];
    let inv_w1 = 1.0 / v1.clip[3];
    let inv_w2 = 1.0 / v2.clip[3];

    let s0 = [
        (v0.clip[0] * inv_w0 * 0.5 + 0.5) * wf,
        (0.5 - v0.clip[1] * inv_w0 * 0.5) * hf,
        v0.clip[2] * inv_w0,
    ];
    let s1 = [
        (v1.clip[0] * inv_w1 * 0.5 + 0.5) * wf,
        (0.5 - v1.clip[1] * inv_w1 * 0.5) * hf,
        v1.clip[2] * inv_w1,
    ];
    let s2 = [
        (v2.clip[0] * inv_w2 * 0.5 + 0.5) * wf,
        (0.5 - v2.clip[1] * inv_w2 * 0.5) * hf,
        v2.clip[2] * inv_w2,
    ];

    let area2 = edge_fn(s0, s1, s2[0], s2[1]);
    if !area2.is_finite() || area2.abs() < 1e-3 {
        return;
    }
    let is_front = area2 > 0.0; // Screen Y points down, so CCW screen winding has positive edge_fn area.
    let inv_area2 = 1.0 / area2;

    let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
    let max_x =
        (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(ctx.width - 1);
    let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
    let max_y =
        (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize).min(ctx.height - 1);

    if min_x > max_x || min_y > max_y {
        return;
    }

    let len01 = (s1[0] - s0[0]).hypot(s1[1] - s0[1]).max(1e-4);
    let len12 = (s2[0] - s1[0]).hypot(s2[1] - s1[1]).max(1e-4);
    let len20 = (s0[0] - s2[0]).hypot(s0[1] - s2[1]).max(1e-4);

    let base_rgb = ctx
        .instance_colors
        .get(v0.inst_idx)
        .copied()
        .unwrap_or([0.604, 0.643, 0.698]);
    let state_rgb = overlay_state_color(v0.state, base_rgb);
    let mut slice_mask = 0_u8;
    if ctx.section_enabled {
        for (p_idx, plane) in ctx.section_planes.iter().enumerate() {
            let d0 = plane[0] * v0.world_pos[0]
                + plane[1] * v0.world_pos[1]
                + plane[2] * v0.world_pos[2]
                + plane[3];
            let d1 = plane[0] * v1.world_pos[0]
                + plane[1] * v1.world_pos[1]
                + plane[2] * v1.world_pos[2]
                + plane[3];
            let d2 = plane[0] * v2.world_pos[0]
                + plane[1] * v2.world_pos[1]
                + plane[2] * v2.world_pos[2]
                + plane[3];
            if d0.min(d1).min(d2) < -1.0e-4 && d0.max(d1).max(d2) > 1.0e-4 {
                slice_mask |= 1_u8 << p_idx;
            }
        }
    }

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        let row_off = py * ctx.width;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let e12 = edge_fn(s1, s2, fx, fy);
            let e20 = edge_fn(s2, s0, fx, fy);
            let e01 = edge_fn(s0, s1, fx, fy);

            let b0 = e12 * inv_area2;
            let b1 = e20 * inv_area2;
            let b2 = e01 * inv_area2;
            if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                continue;
            }

            let w_interp = b0 * inv_w0 + b1 * inv_w1 + b2 * inv_w2;
            if w_interp <= 1e-7 {
                continue;
            }
            let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
            if !(0.0..=1.0).contains(&z) {
                continue;
            }

            let idx = row_off + px;
            if z >= depth_buf[idx] {
                continue;
            }

            let pw0 = b0 * inv_w0 / w_interp;
            let pw1 = b1 * inv_w1 / w_interp;
            let pw2 = b2 * inv_w2 / w_interp;

            let world_pos = [
                v0.world_pos[0] * pw0 + v1.world_pos[0] * pw1 + v2.world_pos[0] * pw2,
                v0.world_pos[1] * pw0 + v1.world_pos[1] * pw1 + v2.world_pos[1] * pw2,
                v0.world_pos[2] * pw0 + v1.world_pos[2] * pw1 + v2.world_pos[2] * pw2,
            ];

            let mut near_cut_lip = false;
            if ctx.section_enabled {
                let mut clipped = false;
                for (p_idx, plane) in ctx.section_planes.iter().enumerate() {
                    let signed = plane[0] * world_pos[0]
                        + plane[1] * world_pos[1]
                        + plane[2] * world_pos[2]
                        + plane[3];
                    if signed < 0.0 {
                        clipped = true;
                        break;
                    }
                    if (slice_mask & (1_u8 << p_idx)) != 0 && signed < 0.042 {
                        near_cut_lip = true;
                    }
                }
                if clipped {
                    continue;
                }
            }

            depth_buf[idx] = z;

            let mut nrm = normalize3_f32([
                v0.world_nrm[0] * pw0 + v1.world_nrm[0] * pw1 + v2.world_nrm[0] * pw2,
                v0.world_nrm[1] * pw0 + v1.world_nrm[1] * pw1 + v2.world_nrm[1] * pw2,
                v0.world_nrm[2] * pw0 + v1.world_nrm[2] * pw1 + v2.world_nrm[2] * pw2,
            ]);
            if !is_front {
                nrm = [-nrm[0], -nrm[1], -nrm[2]];
            }

            let ndotl = dot3_f32(nrm, ctx.light_dir).max(0.0);
            let fill_ndotl = dot3_f32(nrm, ctx.fill_dir).max(0.0);
            let sky_factor = (0.5 + 0.5 * nrm[2]).clamp(0.0, 1.0);
            // Darker chamfered soffits (`nrm.z < -0.25`) for crisp architectural depth.
            let soffit_ao = if nrm[2] < -0.25 { 0.74_f32 } else { 1.0_f32 };
            let (sky_col, ground_col, key_weight, fill_weight) = match ctx.theme {
                ThemeMode::Light => (
                    [0.44_f32, 0.47, 0.52],
                    [0.24_f32, 0.23, 0.21],
                    0.56_f32,
                    0.20_f32,
                ),
                ThemeMode::Dark => (
                    [0.36_f32, 0.40, 0.48],
                    [0.14_f32, 0.16, 0.20],
                    0.62_f32,
                    0.24_f32,
                ),
            };
            let hemi_rgb = mix3(ground_col, sky_col, sky_factor);
            let light_rgb = [
                ((hemi_rgb[0] + key_weight * ndotl * 1.03 + fill_weight * fill_ndotl * 0.84)
                    * soffit_ao)
                    .min(1.16),
                ((hemi_rgb[1] + key_weight * ndotl * 1.00 + fill_weight * fill_ndotl * 0.92)
                    * soffit_ao)
                    .min(1.16),
                ((hemi_rgb[2] + key_weight * ndotl * 0.95 + fill_weight * fill_ndotl * 1.04)
                    * soffit_ao)
                    .min(1.16),
            ];
            let diffuse_term = (light_rgb[0] + light_rgb[1] + light_rgb[2]) / 3.0;

            let rgb = match ctx.render_mode {
                RenderMode::Wireframe => {
                    let d_edge = (e12.abs() / len12)
                        .min(e20.abs() / len20)
                        .min(e01.abs() / len01);
                    let edge_factor = (1.0 - (d_edge / 1.35_f32).clamp(0.0, 1.0)).powf(1.4);
                    let fill = match ctx.theme {
                        ThemeMode::Dark => [0.16, 0.21, 0.28],
                        ThemeMode::Light => [0.89, 0.92, 0.96],
                    };
                    let tinted = [
                        fill[0] * (0.8 + 0.2 * sky_factor),
                        fill[1] * (0.8 + 0.2 * sky_factor),
                        fill[2] * (0.8 + 0.2 * sky_factor),
                    ];
                    let line_col = if v0.state == OverlayState::Selected as u32
                        || v0.state == OverlayState::FailingCheck as u32
                    {
                        state_rgb
                    } else {
                        match ctx.theme {
                            ThemeMode::Dark => [0.48, 0.68, 0.94],
                            ThemeMode::Light => [0.15, 0.28, 0.48],
                        }
                    };
                    mix3(tinted, line_col, edge_factor)
                }
                RenderMode::DiffOverlay => scale3(state_rgb, diffuse_term),
                RenderMode::Clay => {
                    let clay = match ctx.theme {
                        ThemeMode::Dark => [0.80, 0.78, 0.74],
                        ThemeMode::Light => [0.84, 0.82, 0.78],
                    };
                    let col = if v0.state == OverlayState::Selected as u32 {
                        state_rgb
                    } else {
                        clay
                    };
                    evaluate_architectural_shading(nrm, world_pos, col, &ctx.lighting)
                }
                RenderMode::PbrLite => {
                    if ctx.analysis_overlay {
                        let contour_rgb = ctx.fea_field.color_at(world_pos, v0.inst_idx);
                        let contour_light =
                            (0.85 + 0.10 * ndotl + 0.07 * fill_ndotl + 0.04 * sky_factor)
                                .clamp(0.85, 1.03);
                        scale3(contour_rgb, contour_light)
                    } else {
                        let surface_rgb = if v0.state == OverlayState::Selected as u32
                            || v0.state == OverlayState::FailingCheck as u32
                        {
                            state_rgb
                        } else {
                            base_rgb
                        };
                        evaluate_architectural_shading(nrm, world_pos, surface_rgb, &ctx.lighting)
                    }
                }
            };

            let rgb = if near_cut_lip {
                match ctx.theme {
                    ThemeMode::Dark => [0.955, 0.340, 0.145],
                    ThemeMode::Light => [0.875, 0.215, 0.115],
                }
            } else {
                rgb
            };

            let out_off = idx * 4;
            color_buf[out_off] = to_u8_channel(rgb[0]);
            color_buf[out_off + 1] = to_u8_channel(rgb[1]);
            color_buf[out_off + 2] = to_u8_channel(rgb[2]);
            color_buf[out_off + 3] = 255;
        }
    }
}

fn is_missing_material_tag(raw: Option<&str>) -> bool {
    raw.is_some_and(|m| {
        let trimmed = m.trim();
        trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("missing")
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("undefined")
    })
}

fn architectural_material_color(
    snapshot: &PigSnapshot,
    node_id: NodeId,
    _inst_idx: usize,
    theme: ThemeMode,
) -> [f32; 3] {
    let diag = diagnostic_missing_material_rgba();
    let diag_rgb = [diag[0], diag[1], diag[2]];
    let Some(node) = snapshot.nodes.get(&node_id) else {
        return diag_rgb;
    };

    if let NodePayload::CustomJson(val) = &node.payload {
        if let Ok(wall) = WallSpec::deserialize(val) {
            if wall.assembly.layers.is_empty()
                || wall
                    .assembly
                    .layers
                    .iter()
                    .all(|l| l.material.trim().is_empty())
            {
                return diag_rgb;
            }
            return match theme {
                ThemeMode::Light => [0.761, 0.710, 0.624],
                ThemeMode::Dark => [0.725, 0.675, 0.595],
            };
        }

        let family_id = val
            .get("family_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let mat_opt = val
            .get("material")
            .or_else(|| val.get("parameters").and_then(|p| p.get("material")))
            .and_then(serde_json::Value::as_str);
        if is_missing_material_tag(mat_opt) {
            return diag_rgb;
        }
        let cat = val
            .get("category")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if cat.is_empty() {
            if family_id.is_empty() && mat_opt.is_none() {
                return diag_rgb;
            }
            if mat_opt.is_none() {
                return diag_rgb;
            }
        }
        return match (theme, cat) {
            (ThemeMode::Dark, "roof") => [0.680, 0.370, 0.285], // architectural standing-seam terracotta/copper
            (ThemeMode::Light, "roof") => [0.720, 0.395, 0.305],
            (ThemeMode::Dark, "stair" | "ramp") => [0.765, 0.715, 0.630], // warm architectural concrete stair
            (ThemeMode::Light, "stair" | "ramp") => [0.785, 0.735, 0.650],
            (ThemeMode::Dark, "furniture") => {
                let mat = mat_opt.unwrap_or("");
                if mat.to_ascii_lowercase().contains("concrete")
                    || mat.to_ascii_lowercase().contains("stone")
                {
                    [0.740, 0.760, 0.780]
                } else {
                    [0.740, 0.485, 0.240]
                }
            }
            (ThemeMode::Light, "furniture") => {
                let mat = mat_opt.unwrap_or("");
                if mat.to_ascii_lowercase().contains("concrete")
                    || mat.to_ascii_lowercase().contains("stone")
                {
                    [0.740, 0.760, 0.780]
                } else {
                    [0.720, 0.465, 0.225]
                }
            }
            (ThemeMode::Dark, "site_landscape") => [0.310, 0.580, 0.390], // landscape greenery
            (ThemeMode::Light, "site_landscape") => [0.280, 0.545, 0.360],
            (ThemeMode::Dark, "foundation") => [0.430, 0.485, 0.560],
            (ThemeMode::Light, "foundation") => [0.560, 0.610, 0.675],
            (ThemeMode::Dark, _) => [0.460, 0.610, 0.720],
            (ThemeMode::Light, _) => [0.510, 0.640, 0.745],
        };
    }

    let lower = node.name.to_ascii_lowercase();
    if lower.contains("apron") || lower.contains("plaza") {
        return match theme {
            ThemeMode::Light => [0.785, 0.775, 0.755], // subtle light warm architectural concrete paving
            ThemeMode::Dark => [0.575, 0.585, 0.600],
        };
    }
    match theme {
        ThemeMode::Light => {
            if matches!(node.payload, NodePayload::CylinderSolid { .. }) || lower.contains("column")
            {
                [0.640, 0.695, 0.765] // crisp light structural concrete/steel column
            } else if lower.contains("beam") {
                [0.575, 0.635, 0.715] // distinct deeper concrete beam
            } else if lower.contains("wall") {
                [0.761, 0.710, 0.624] // warm architectural shear core #c2b59f
            } else if lower.contains("slab") || lower.contains("roof") {
                [0.839, 0.859, 0.886] // warm light architectural concrete #d6dbe2
            } else {
                [0.796, 0.835, 0.882] // architectural concrete #cbd5e1
            }
        }
        ThemeMode::Dark => {
            if matches!(node.payload, NodePayload::CylinderSolid { .. }) || lower.contains("column")
            {
                [0.490, 0.565, 0.660] // crisp slate column
            } else if lower.contains("beam") {
                [0.410, 0.485, 0.580] // structural slate beam
            } else if lower.contains("wall") {
                [0.725, 0.675, 0.595] // subtle warm shear core concrete
            } else if lower.contains("slab") || lower.contains("roof") {
                [0.545, 0.608, 0.690] // crisp slate concrete #8b9bb0
            } else {
                [0.520, 0.580, 0.665]
            }
        }
    }
}

fn overlay_state_color(state: u32, base_rgb: [f32; 3]) -> [f32; 3] {
    match state {
        1 => [0.063, 0.725, 0.506], // OverlayState::Added (#10b981)
        2 => [0.961, 0.620, 0.043], // OverlayState::Modified (#f59e0b)
        3 => [0.937, 0.267, 0.267], // OverlayState::Deleted (#ef4444)
        4 => [0.231, 0.510, 0.965], // OverlayState::Selected (#3b82f6)
        5 => [0.925, 0.282, 0.600], // OverlayState::FailingCheck (#ec4899)
        6 => mix_rgb3(base_rgb, [0.12, 0.78, 0.68], 0.45), // OverlayState::BorrowedBySelf
        7 => mix_rgb3(base_rgb, [0.92, 0.45, 0.32], 0.55), // OverlayState::BorrowedByPeer
        _ => base_rgb,
    }
}

#[inline]
fn mix_rgb3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Neutral architectural slate-grey color rendered in FEA overlay mode when no solved
/// `Tier2Report::nodal_displacements` are available.
const NEUTRAL_UNANALYSED_FEA_COLOR: [f32; 3] = [0.45, 0.50, 0.58];

/// Minimum denominator (in mm) used to normalize displacement contours so zero-displacement
/// solutions never divide by zero.
const FEA_MAX_DISP_FLOOR_MM: f32 = 1.0e-3;

/// Target peak visual deflection (in meters) used to scale the deflected-shape overlay.
const FEA_TARGET_VISUAL_DEFLECTION_M: f32 = 0.08;

/// Solved structural node in render-space coordinates (`coords_m - origin_shift_m`).
#[derive(Debug, Clone, Copy)]
struct SolvedFeaNode {
    pos: [f32; 3],
    disp_m: [f32; 3],
    rot_rad: [f32; 3],
}

/// Ordered chain of solved structural nodes along a 1D beam or column axis.
#[derive(Debug, Clone)]
struct FeaMemberChain {
    origin: [f32; 3],
    axis: [f32; 3],
    /// `(projection_along_axis_m, node_index)` sorted ascending by projection.
    stations: Vec<(f32, usize)>,
}

/// Real `femr` nodal displacement field evaluated from [`NodalDisplacementRecord`] entries for
/// the active load case.
#[derive(Debug, Clone)]
struct FeaDisplacementField {
    nodes: Vec<SolvedFeaNode>,
    instance_chains: Vec<Option<FeaMemberChain>>,
    max_disp_mm: f32,
    visual_scale: f32,
}

impl FeaDisplacementField {
    fn empty(instance_count: usize) -> Self {
        Self {
            nodes: Vec::new(),
            instance_chains: vec![None; instance_count],
            max_disp_mm: FEA_MAX_DISP_FLOOR_MM,
            visual_scale: 0.0,
        }
    }

    fn from_records(
        records: &[NodalDisplacementRecord],
        active_load_case: &str,
        snapshot: &PigSnapshot,
        instance_nodes: &[NodeId],
        origin_shift_m: [f64; 3],
    ) -> Self {
        if records.is_empty() {
            return Self::empty(instance_nodes.len());
        }
        let selected_load_case = if records.iter().any(|rec| rec.load_case == active_load_case) {
            active_load_case
        } else {
            records[0].load_case.as_str()
        };

        let mut nodes = Vec::new();
        let mut node_index_by_pig: HashMap<NodeId, usize> = HashMap::new();
        let mut max_disp_mm = 0.0_f32;
        for rec in records {
            if rec.load_case != selected_load_case {
                continue;
            }
            let pos = [
                (rec.coords_m[0] - origin_shift_m[0]) as f32,
                (rec.coords_m[1] - origin_shift_m[1]) as f32,
                (rec.coords_m[2] - origin_shift_m[2]) as f32,
            ];
            let disp_m = [
                rec.translation_m[0] as f32,
                rec.translation_m[1] as f32,
                rec.translation_m[2] as f32,
            ];
            let rot_rad = [
                rec.rotation_rad[0] as f32,
                rec.rotation_rad[1] as f32,
                rec.rotation_rad[2] as f32,
            ];
            let mag_mm = (disp_m[0] * disp_m[0] + disp_m[1] * disp_m[1] + disp_m[2] * disp_m[2])
                .sqrt()
                * 1000.0;
            if mag_mm.is_finite() {
                max_disp_mm = max_disp_mm.max(mag_mm);
            }
            let idx = nodes.len();
            nodes.push(SolvedFeaNode {
                pos,
                disp_m,
                rot_rad,
            });
            node_index_by_pig.insert(rec.pig_id, idx);
        }
        if nodes.is_empty() {
            return Self::empty(instance_nodes.len());
        }

        let instance_chains: Vec<Option<FeaMemberChain>> = instance_nodes
            .iter()
            .map(|&nid| {
                build_member_chain_for_instance(
                    snapshot,
                    nid,
                    origin_shift_m,
                    &nodes,
                    &node_index_by_pig,
                )
            })
            .collect();

        // Include Hermite interior peaks along matched beams/columns so clamped/pinned spans
        // with zero end translation still normalize dynamically against real midspan sag.
        for chain in instance_chains.iter().flatten() {
            for seg in chain.stations.windows(2) {
                let n0 = &nodes[seg[0].1];
                let n1 = &nodes[seg[1].1];
                let d = [
                    n1.pos[0] - n0.pos[0],
                    n1.pos[1] - n0.pos[1],
                    n1.pos[2] - n0.pos[2],
                ];
                let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                if len <= 1.0e-6 {
                    continue;
                }
                let ex = [d[0] / len, d[1] / len, d[2] / len];
                for xi in [0.25_f32, 0.5_f32, 0.75_f32] {
                    let u = hermite_segment_displacement_at_xi(n0, n1, ex, len, xi);
                    let mag_mm = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt() * 1000.0;
                    if mag_mm.is_finite() {
                        max_disp_mm = max_disp_mm.max(mag_mm);
                    }
                }
            }
        }

        let visual_scale = if max_disp_mm > FEA_MAX_DISP_FLOOR_MM {
            (FEA_TARGET_VISUAL_DEFLECTION_M / (max_disp_mm * 0.001)).clamp(1.0, 50.0)
        } else {
            0.0
        };

        Self {
            nodes,
            instance_chains,
            max_disp_mm: max_disp_mm.max(FEA_MAX_DISP_FLOOR_MM),
            visual_scale,
        }
    }

    #[inline]
    fn has_data(&self) -> bool {
        !self.nodes.is_empty()
    }

    fn evaluate_displacement_m(&self, world_pos: [f32; 3], inst_idx: usize) -> [f32; 3] {
        if self.nodes.is_empty() {
            return [0.0; 3];
        }
        if let Some(Some(chain)) = self.instance_chains.get(inst_idx) {
            return self.evaluate_chain_m(chain, world_pos);
        }
        self.evaluate_idw_m(world_pos)
    }

    fn evaluate_chain_m(&self, chain: &FeaMemberChain, world_pos: [f32; 3]) -> [f32; 3] {
        let rel = [
            world_pos[0] - chain.origin[0],
            world_pos[1] - chain.origin[1],
            world_pos[2] - chain.origin[2],
        ];
        let s = dot3_f32(rel, chain.axis);
        let stations = &chain.stations;
        if stations.len() < 2 {
            return stations
                .first()
                .map_or([0.0; 3], |&(_, idx)| self.nodes[idx].disp_m);
        }
        let mut seg = 0_usize;
        while seg + 1 < stations.len() - 1 && s > stations[seg + 1].0 {
            seg += 1;
        }
        let n0 = &self.nodes[stations[seg].1];
        let n1 = &self.nodes[stations[seg + 1].1];
        hermite_segment_displacement(n0, n1, world_pos)
    }

    fn evaluate_idw_m(&self, world_pos: [f32; 3]) -> [f32; 3] {
        if self.nodes.is_empty() {
            return [0.0; 3];
        }
        const K: usize = 4;
        let mut best: [(f32, usize); K] = [(f32::INFINITY, usize::MAX); K];
        for (idx, node) in self.nodes.iter().enumerate() {
            let dx = world_pos[0] - node.pos[0];
            let dy = world_pos[1] - node.pos[1];
            let dz = world_pos[2] - node.pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= 1.0e-10 {
                return node.disp_m;
            }
            if d2 < best[K - 1].0 {
                best[K - 1] = (d2, idx);
                let mut j = K - 1;
                while j > 0 && best[j].0 < best[j - 1].0 {
                    best.swap(j, j - 1);
                    j -= 1;
                }
            }
        }
        let mut w_sum = 0.0_f32;
        let mut out = [0.0_f32; 3];
        for &(d2, idx) in &best {
            if idx == usize::MAX || !d2.is_finite() {
                break;
            }
            let w = 1.0 / d2;
            let u = self.nodes[idx].disp_m;
            out[0] += w * u[0];
            out[1] += w * u[1];
            out[2] += w * u[2];
            w_sum += w;
        }
        if w_sum > 0.0 {
            [out[0] / w_sum, out[1] / w_sum, out[2] / w_sum]
        } else {
            [0.0; 3]
        }
    }

    fn deformed_offset_m(&self, world_pos: [f32; 3], inst_idx: usize) -> [f32; 3] {
        if !self.has_data() || self.visual_scale <= 0.0 {
            return [0.0; 3];
        }
        let u = self.evaluate_displacement_m(world_pos, inst_idx);
        [
            u[0] * self.visual_scale,
            u[1] * self.visual_scale,
            u[2] * self.visual_scale,
        ]
    }

    fn displacement_mm(&self, world_pos: [f32; 3], inst_idx: usize) -> f32 {
        if !self.has_data() {
            return 0.0;
        }
        let u = self.evaluate_displacement_m(world_pos, inst_idx);
        (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt() * 1000.0
    }

    fn color_at(&self, world_pos: [f32; 3], inst_idx: usize) -> [f32; 3] {
        if !self.has_data() {
            return NEUTRAL_UNANALYSED_FEA_COLOR;
        }
        displacement_color(self.displacement_mm(world_pos, inst_idx), self.max_disp_mm)
    }
}

fn build_member_chain_for_instance(
    snapshot: &PigSnapshot,
    node_id: NodeId,
    origin_shift_m: [f64; 3],
    nodes: &[SolvedFeaNode],
    node_index_by_pig: &HashMap<NodeId, usize>,
) -> Option<FeaMemberChain> {
    let node = snapshot.nodes.get(&node_id)?;

    // 1. Explicit structural member specification linking two solved PIG structural nodes.
    if let NodePayload::CustomJson(val) = &node.payload
        && let (Some(start_raw), Some(end_raw)) = (
            val.get("start_node").and_then(serde_json::Value::as_u64),
            val.get("end_node").and_then(serde_json::Value::as_u64),
        )
        && let (Some(&idx0), Some(&idx1)) = (
            node_index_by_pig.get(&NodeId(start_raw)),
            node_index_by_pig.get(&NodeId(end_raw)),
        )
        && idx0 != idx1
    {
        return make_member_chain(nodes, vec![idx0, idx1]);
    }

    // 2. Geometric beam/column solid matched to solved structural nodes along its centerline.
    let lower = node.name.to_ascii_lowercase();
    let is_beam_or_col_name = lower.contains("beam")
        || lower.contains("girder")
        || lower.contains("col")
        || lower.contains("brace");
    let (p_start, p_end, perp_tol) = match &node.payload {
        NodePayload::CylinderSolid {
            origin,
            radius,
            height,
            ..
        } => {
            let cx = (origin[0] - origin_shift_m[0]) as f32;
            let cy = (origin[1] - origin_shift_m[1]) as f32;
            let z0 = (origin[2] - origin_shift_m[2]) as f32;
            let z1 = (origin[2] + height - origin_shift_m[2]) as f32;
            (
                [cx, cy, z0],
                [cx, cy, z1],
                (*radius as f32 + 0.65).max(0.75),
            )
        }
        NodePayload::BoxSolid { origin, size } if is_beam_or_col_name => {
            let cx = (origin[0] + 0.5 * size[0] - origin_shift_m[0]) as f32;
            let cy = (origin[1] + 0.5 * size[1] - origin_shift_m[1]) as f32;
            let cz = (origin[2] + 0.5 * size[2] - origin_shift_m[2]) as f32;
            if size[0] >= size[1] && size[0] >= size[2] {
                let x0 = (origin[0] - origin_shift_m[0]) as f32;
                let x1 = (origin[0] + size[0] - origin_shift_m[0]) as f32;
                let cross = size[1].max(size[2]) as f32;
                ([x0, cy, cz], [x1, cy, cz], (0.5 * cross + 0.65).max(0.75))
            } else if size[1] >= size[0] && size[1] >= size[2] {
                let y0 = (origin[1] - origin_shift_m[1]) as f32;
                let y1 = (origin[1] + size[1] - origin_shift_m[1]) as f32;
                let cross = size[0].max(size[2]) as f32;
                ([cx, y0, cz], [cx, y1, cz], (0.5 * cross + 0.65).max(0.75))
            } else {
                let z0 = (origin[2] - origin_shift_m[2]) as f32;
                let z1 = (origin[2] + size[2] - origin_shift_m[2]) as f32;
                let cross = size[0].max(size[1]) as f32;
                ([cx, cy, z0], [cx, cy, z1], (0.5 * cross + 0.65).max(0.75))
            }
        }
        _ => return None,
    };

    let d = [
        p_end[0] - p_start[0],
        p_end[1] - p_start[1],
        p_end[2] - p_start[2],
    ];
    let span_len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if span_len <= 1.0e-4 {
        return None;
    }
    let axis = [d[0] / span_len, d[1] / span_len, d[2] / span_len];
    let end_tol = 0.65_f32;
    let perp_tol_sq = perp_tol * perp_tol;

    let mut matched: Vec<(f32, usize)> = Vec::new();
    for (idx, solved) in nodes.iter().enumerate() {
        let rel = [
            solved.pos[0] - p_start[0],
            solved.pos[1] - p_start[1],
            solved.pos[2] - p_start[2],
        ];
        let proj = dot3_f32(rel, axis);
        if proj < -end_tol || proj > span_len + end_tol {
            continue;
        }
        let px = rel[0] - proj * axis[0];
        let py = rel[1] - proj * axis[1];
        let pz = rel[2] - proj * axis[2];
        let perp_sq = px * px + py * py + pz * pz;
        if perp_sq <= perp_tol_sq {
            matched.push((proj, idx));
        }
    }
    if matched.len() < 2 {
        return None;
    }
    matched.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut ordered_indices: Vec<usize> = Vec::with_capacity(matched.len());
    let mut prev_s = f32::NEG_INFINITY;
    for (s, idx) in matched {
        if s - prev_s > 1.0e-3 {
            ordered_indices.push(idx);
            prev_s = s;
        }
    }
    make_member_chain(nodes, ordered_indices)
}

fn make_member_chain(
    nodes: &[SolvedFeaNode],
    ordered_indices: Vec<usize>,
) -> Option<FeaMemberChain> {
    if ordered_indices.len() < 2 {
        return None;
    }
    let origin = nodes[*ordered_indices.first()?].pos;
    let end_pos = nodes[*ordered_indices.last()?].pos;
    let d = [
        end_pos[0] - origin[0],
        end_pos[1] - origin[1],
        end_pos[2] - origin[2],
    ];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len <= 1.0e-6 {
        return None;
    }
    let axis = [d[0] / len, d[1] / len, d[2] / len];
    let stations: Vec<(f32, usize)> = ordered_indices
        .into_iter()
        .map(|idx| {
            let p = nodes[idx].pos;
            let s = dot3_f32([p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]], axis);
            (s, idx)
        })
        .collect();
    Some(FeaMemberChain {
        origin,
        axis,
        stations,
    })
}

fn hermite_segment_displacement(
    n0: &SolvedFeaNode,
    n1: &SolvedFeaNode,
    world_pos: [f32; 3],
) -> [f32; 3] {
    let d = [
        n1.pos[0] - n0.pos[0],
        n1.pos[1] - n0.pos[1],
        n1.pos[2] - n0.pos[2],
    ];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len <= 1.0e-6 {
        return n0.disp_m;
    }
    let ex = [d[0] / len, d[1] / len, d[2] / len];
    let rel = [
        world_pos[0] - n0.pos[0],
        world_pos[1] - n0.pos[1],
        world_pos[2] - n0.pos[2],
    ];
    let xi = (dot3_f32(rel, ex) / len).clamp(0.0, 1.0);
    hermite_segment_displacement_at_xi(n0, n1, ex, len, xi)
}

fn hermite_segment_displacement_at_xi(
    n0: &SolvedFeaNode,
    n1: &SolvedFeaNode,
    ex: [f32; 3],
    len: f32,
    xi: f32,
) -> [f32; 3] {
    let xi2 = xi * xi;
    let xi3 = xi2 * xi;
    let h00 = 2.0 * xi3 - 3.0 * xi2 + 1.0;
    let h10 = xi3 - 2.0 * xi2 + xi;
    let h01 = -2.0 * xi3 + 3.0 * xi2;
    let h11 = xi3 - xi2;

    let u0_ax = dot3_f32(n0.disp_m, ex);
    let u1_ax = dot3_f32(n1.disp_m, ex);
    let u_ax = (1.0 - xi) * u0_ax + xi * u1_ax;

    let u0_perp = [
        n0.disp_m[0] - u0_ax * ex[0],
        n0.disp_m[1] - u0_ax * ex[1],
        n0.disp_m[2] - u0_ax * ex[2],
    ];
    let u1_perp = [
        n1.disp_m[0] - u1_ax * ex[0],
        n1.disp_m[1] - u1_ax * ex[1],
        n1.disp_m[2] - u1_ax * ex[2],
    ];
    let t0 = cross3_f32(n0.rot_rad, ex);
    let t1 = cross3_f32(n1.rot_rad, ex);

    [
        u_ax * ex[0] + h00 * u0_perp[0] + h10 * len * t0[0] + h01 * u1_perp[0] + h11 * len * t1[0],
        u_ax * ex[1] + h00 * u0_perp[1] + h10 * len * t0[1] + h01 * u1_perp[1] + h11 * len * t1[1],
        u_ax * ex[2] + h00 * u0_perp[2] + h10 * len * t0[2] + h01 * u1_perp[2] + h11 * len * t1[2],
    ]
}

/// Evaluates a smooth continuous FEA displacement contour color normalized dynamically against
/// `max_disp_mm` (clamped to [`FEA_MAX_DISP_FLOOR_MM`] to avoid divide-by-zero).
fn displacement_color(disp_mm: f32, max_disp_mm: f32) -> [f32; 3] {
    if !disp_mm.is_finite() || disp_mm <= 0.0 {
        return [0.145, 0.388, 0.922];
    }
    let denom = if max_disp_mm.is_finite() {
        max_disp_mm.max(FEA_MAX_DISP_FLOOR_MM)
    } else {
        FEA_MAX_DISP_FLOOR_MM
    };
    let t = (disp_mm / denom).clamp(0.0, 1.0);
    if t < 0.30 {
        let k = t / 0.30;
        mix3([0.145, 0.388, 0.922], [0.024, 0.714, 0.831], k)
    } else if t < 0.55 {
        let k = (t - 0.30) / 0.25;
        mix3([0.024, 0.714, 0.831], [0.063, 0.725, 0.506], k)
    } else if t < 0.80 {
        let k = (t - 0.55) / 0.25;
        mix3([0.063, 0.725, 0.506], [0.961, 0.620, 0.043], k)
    } else {
        let k = (t - 0.80) / 0.20;
        mix3([0.961, 0.620, 0.043], [0.937, 0.267, 0.267], k)
    }
}

/// Draws soft ground contact shadow discs beneath placed trees and plaza benches at `z = 0.0015`,
/// depth-tested so shadows appear on top of plaza paving (`z = 0.0`) while staying occluded by solids.
#[allow(clippy::too_many_arguments)]
fn draw_family_contact_shadows(
    snapshot: &PigSnapshot,
    visibility: &VisibilityMode,
    origin_shift_m: [f64; 3],
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    theme: ThemeMode,
) {
    let shadow_z = (0.0015 - origin_shift_m[2]) as f32;
    for node in snapshot.nodes.values() {
        if visibility.is_hidden(node.id) {
            continue;
        }
        let NodePayload::CustomJson(val) = &node.payload else {
            continue;
        };
        let Some(origin_f64) = parse_json_vec3_f64(val.get("origin")) else {
            continue;
        };
        let Some(dims) = parse_json_vec3(val.get("dimensions_m")) else {
            continue;
        };
        if origin_f64[2].abs() > 0.15 {
            continue;
        }
        let origin = [
            (origin_f64[0] - origin_shift_m[0]) as f32,
            (origin_f64[1] - origin_shift_m[1]) as f32,
            (origin_f64[2] - origin_shift_m[2]) as f32,
        ];
        let family_id = val
            .get("family_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if family_id == "site-broadleaf-tree" || family_id == "site-palm-tree" {
            let cx = origin[0] + dims[0] * 0.5;
            let cy = origin[1] + dims[1] * 0.5;
            let r = dims[0].min(dims[1]) * 0.45;
            draw_radial_shadow_disc(
                color_buf,
                depth_buf,
                width,
                height,
                vp,
                [cx, cy],
                shadow_z,
                r,
                theme,
            );
        } else if matches!(
            family_id,
            "furn-plaza-bench" | "bench-concrete-plaza" | "furn-timber-bench"
        ) {
            let cx = origin[0] + dims[0] * 0.5;
            let cy = origin[1] + dims[1] * 0.5;
            let r = (dims[0].max(dims[1]) * 0.62).clamp(0.8, 2.2);
            draw_radial_shadow_disc(
                color_buf,
                depth_buf,
                width,
                height,
                vp,
                [cx, cy],
                shadow_z,
                r,
                theme,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_radial_shadow_disc(
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    center_xy: [f32; 2],
    z: f32,
    radius: f32,
    theme: ThemeMode,
) {
    let x0 = center_xy[0] - radius;
    let y0 = center_xy[1] - radius;
    let x1 = center_xy[0] + radius;
    let y1 = center_xy[1] + radius;
    let corners = [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]];
    let wf = width as f32;
    let hf = height as f32;

    let mut proj = [[0.0_f32; 4]; 4];
    for (idx, p) in corners.iter().enumerate() {
        let c = mul_mat4_vec4(vp, [p[0], p[1], p[2], 1.0]);
        if c[3] <= 1e-4 {
            return;
        }
        let inv_w = 1.0 / c[3];
        proj[idx] = [
            (c[0] * inv_w * 0.5 + 0.5) * wf,
            (0.5 - c[1] * inv_w * 0.5) * hf,
            c[2] * inv_w,
            inv_w,
        ];
    }

    let (shadow_rgb, max_alpha) = match theme {
        ThemeMode::Light => ([15.0_f32, 23.0, 42.0], 0.22_f32),
        ThemeMode::Dark => ([2.0_f32, 5.0, 10.0], 0.52_f32),
    };

    for &(i0, i1, i2) in &[(0usize, 1usize, 2usize), (0, 2, 3)] {
        let s0 = [proj[i0][0], proj[i0][1], proj[i0][2]];
        let s1 = [proj[i1][0], proj[i1][1], proj[i1][2]];
        let s2 = [proj[i2][0], proj[i2][1], proj[i2][2]];
        let inv_w0 = proj[i0][3];
        let inv_w1 = proj[i1][3];
        let inv_w2 = proj[i2][3];
        let p0 = corners[i0];
        let p1 = corners[i1];
        let p2 = corners[i2];

        let area2 = edge_fn(s0, s1, s2[0], s2[1]);
        if !area2.is_finite() || area2.abs() < 1e-3 {
            continue;
        }
        let inv_area2 = 1.0 / area2;

        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
        let max_x =
            (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(width - 1);
        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
        let max_y =
            (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize).min(height - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            let row_off = py * width;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                    continue;
                }
                let w_interp = b0 * inv_w0 + b1 * inv_w1 + b2 * inv_w2;
                if w_interp <= 1e-7 {
                    continue;
                }
                let z_frag = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                let idx = row_off + px;
                if z_frag >= depth_buf[idx] + 0.0005 {
                    continue;
                }
                let pw0 = b0 * inv_w0 / w_interp;
                let pw1 = b1 * inv_w1 / w_interp;
                let pw2 = b2 * inv_w2 / w_interp;
                let wx = p0[0] * pw0 + p1[0] * pw1 + p2[0] * pw2;
                let wy = p0[1] * pw0 + p1[1] * pw1 + p2[1] * pw2;
                let dist = (wx - center_xy[0]).hypot(wy - center_xy[1]);
                let falloff = (1.0 - (dist / radius).clamp(0.0, 1.0)).powf(1.6);
                let alpha = max_alpha * falloff;
                if alpha <= 0.002 {
                    continue;
                }
                let inv_a = 1.0 - alpha;
                let out_off = idx * 4;
                color_buf[out_off] =
                    (shadow_rgb[0] * alpha + f32::from(color_buf[out_off]) * inv_a) as u8;
                color_buf[out_off + 1] =
                    (shadow_rgb[1] * alpha + f32::from(color_buf[out_off + 1]) * inv_a) as u8;
                color_buf[out_off + 2] =
                    (shadow_rgb[2] * alpha + f32::from(color_buf[out_off + 2]) * inv_a) as u8;
            }
        }
    }
}

/// Draws a soft ambient-occlusion ground contact shadow beneath the `0..18m x 0..12m` building
/// footprint on `z = -0.005` before solids are rasterized.
fn draw_ground_contact_shadow(
    color_buf: &mut [u8],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    theme: ThemeMode,
) {
    let footprint_min = [-0.45_f32, -0.45_f32];
    let footprint_max = [18.45_f32, 12.45_f32];
    let pad = 1.6_f32;
    let x0 = footprint_min[0] - pad;
    let y0 = footprint_min[1] - pad;
    let x1 = footprint_max[0] + pad;
    let y1 = footprint_max[1] + pad;
    let z = -0.005_f32;

    let corners = [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]];
    let wf = width as f32;
    let hf = height as f32;

    let mut proj = [[0.0_f32; 4]; 4];
    for (idx, p) in corners.iter().enumerate() {
        let c = mul_mat4_vec4(vp, [p[0], p[1], p[2], 1.0]);
        if c[3] <= 1e-4 {
            return;
        }
        let inv_w = 1.0 / c[3];
        proj[idx] = [
            (c[0] * inv_w * 0.5 + 0.5) * wf,
            (0.5 - c[1] * inv_w * 0.5) * hf,
            c[2] * inv_w,
            inv_w,
        ];
    }

    let (shadow_rgb, max_alpha) = match theme {
        ThemeMode::Light => ([15.0_f32, 23.0, 42.0], 0.16_f32),
        ThemeMode::Dark => ([3.0_f32, 6.0, 11.0], 0.44_f32),
    };

    for &(i0, i1, i2) in &[(0usize, 1usize, 2usize), (0, 2, 3)] {
        let s0 = [proj[i0][0], proj[i0][1], proj[i0][2]];
        let s1 = [proj[i1][0], proj[i1][1], proj[i1][2]];
        let s2 = [proj[i2][0], proj[i2][1], proj[i2][2]];
        let inv_w0 = proj[i0][3];
        let inv_w1 = proj[i1][3];
        let inv_w2 = proj[i2][3];
        let p0 = corners[i0];
        let p1 = corners[i1];
        let p2 = corners[i2];

        let area2 = edge_fn(s0, s1, s2[0], s2[1]);
        if !area2.is_finite() || area2.abs() < 1e-3 {
            continue;
        }
        let inv_area2 = 1.0 / area2;

        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
        let max_x =
            (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(width - 1);
        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
        let max_y =
            (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize).min(height - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            let row_off = py * width;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                    continue;
                }
                let w_interp = b0 * inv_w0 + b1 * inv_w1 + b2 * inv_w2;
                if w_interp <= 1e-7 {
                    continue;
                }
                let pw0 = b0 * inv_w0 / w_interp;
                let pw1 = b1 * inv_w1 / w_interp;
                let pw2 = b2 * inv_w2 / w_interp;
                let wx = p0[0] * pw0 + p1[0] * pw1 + p2[0] * pw2;
                let wy = p0[1] * pw0 + p1[1] * pw1 + p2[1] * pw2;

                let dx = (footprint_min[0] - wx).max(0.0).max(wx - footprint_max[0]);
                let dy = (footprint_min[1] - wy).max(0.0).max(wy - footprint_max[1]);
                let dist = dx.hypot(dy);
                let falloff = (1.0 - (dist / pad).clamp(0.0, 1.0)).powf(1.8);
                let alpha = max_alpha * falloff;
                if alpha <= 0.002 {
                    continue;
                }
                let inv_a = 1.0 - alpha;
                let out_off = (row_off + px) * 4;
                color_buf[out_off] =
                    (shadow_rgb[0] * alpha + f32::from(color_buf[out_off]) * inv_a) as u8;
                color_buf[out_off + 1] =
                    (shadow_rgb[1] * alpha + f32::from(color_buf[out_off + 1]) * inv_a) as u8;
                color_buf[out_off + 2] =
                    (shadow_rgb[2] * alpha + f32::from(color_buf[out_off + 2]) * inv_a) as u8;
            }
        }
    }
}

/// Draws a crisp thickened 3D selection outline layer (`Halo` or `Core`) for the active
/// selected structural member in FEA Analysis contour, Rebar Cage, and Section Cut modes.
#[allow(clippy::too_many_arguments)]
fn draw_selected_outline_3d(
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    mut a: [f32; 3],
    mut b: [f32; 3],
    section_planes: &[[f32; 4]; 6],
    section_enabled: bool,
    theme: ThemeMode,
    core_pass: bool,
) {
    if section_enabled {
        for plane in section_planes {
            let da = plane[0] * a[0] + plane[1] * a[1] + plane[2] * a[2] + plane[3];
            let db = plane[0] * b[0] + plane[1] * b[1] + plane[2] * b[2] + plane[3];
            if da < 0.0 && db < 0.0 {
                return;
            }
            if (da < 0.0) != (db < 0.0) {
                let denom = da - db;
                let t = if denom.abs() > 1e-6 {
                    (da / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                let mid = [
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ];
                if da < 0.0 {
                    a = mid;
                } else {
                    b = mid;
                }
            }
        }
    }

    let mut c0 = mul_mat4_vec4(vp, [a[0], a[1], a[2], 1.0]);
    let mut c1 = mul_mat4_vec4(vp, [b[0], b[1], b[2], 1.0]);
    let in0 = c0[2] >= 0.0 && c0[3] > 1e-4;
    let in1 = c1[2] >= 0.0 && c1[3] > 1e-4;
    if !in0 && !in1 {
        return;
    }
    if in0 != in1 {
        let denom = c0[2] - c1[2];
        let t = if denom.abs() > 1e-6 {
            (c0[2] / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let clipped = [
            c0[0] + (c1[0] - c0[0]) * t,
            c0[1] + (c1[1] - c0[1]) * t,
            c0[2] + (c1[2] - c0[2]) * t,
            c0[3] + (c1[3] - c0[3]) * t,
        ];
        if !in0 {
            c0 = clipped;
        } else {
            c1 = clipped;
        }
    }
    if c0[3] <= 1e-4 || c1[3] <= 1e-4 {
        return;
    }

    let wf = width as f32;
    let hf = height as f32;
    let x0 = (c0[0] / c0[3] * 0.5 + 0.5) * wf;
    let y0 = (0.5 - c0[1] / c0[3] * 0.5) * hf;
    let z0 = c0[2] / c0[3];

    let x1 = (c1[0] / c1[3] * 0.5 + 0.5) * wf;
    let y1 = (0.5 - c1[1] / c1[3] * 0.5) * hf;
    let z1 = c1[2] / c1[3];

    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil();
    if !steps.is_finite() || steps < 1.0 || steps > 16_384.0 {
        return;
    }
    let step_count = steps as usize;
    let inv_steps = 1.0 / steps;
    let depth_bias = 0.0012_f32;

    let (offsets, col): (&[(isize, isize)], [u8; 3]) = match (theme, core_pass) {
        (ThemeMode::Light, true) => (&[(0, 0), (1, 0), (0, 1)][..], [15_u8, 23, 42]), // #0F172A
        (ThemeMode::Light, false) => (
            &[(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)][..],
            [248_u8, 250, 252],
        ),
        (ThemeMode::Dark, true) => (&[(0, 0), (1, 0), (0, 1)][..], [248_u8, 250, 252]), // #F8FAFC
        (ThemeMode::Dark, false) => (
            &[(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)][..],
            [15_u8, 23, 42],
        ),
    };
    for s in 0..=step_count {
        if core_pass && (s / 6) % 2 == 1 {
            continue;
        }
        let t = s as f32 * inv_steps;
        let cx = (x0 + dx * t).round() as isize;
        let cy = (y0 + dy * t).round() as isize;
        let z = z0 + (z1 - z0) * t;
        if !(0.0..=1.0).contains(&z) {
            continue;
        }
        for &(ox, oy) in offsets {
            let px_i = cx + ox;
            let py_i = cy + oy;
            if px_i < 0 || py_i < 0 {
                continue;
            }
            let px = px_i as usize;
            let py = py_i as usize;
            if px >= width || py >= height {
                continue;
            }
            let idx = py * width + px;
            if z <= depth_buf[idx] + depth_bias {
                let out_off = idx * 4;
                color_buf[out_off] = col[0];
                color_buf[out_off + 1] = col[1];
                color_buf[out_off + 2] = col[2];
                color_buf[out_off + 3] = 255;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_edge_line_3d(
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    a: [f32; 3],
    b: [f32; 3],
    rgba: [u8; 4],
    section_planes: &[[f32; 4]; 6],
    section_enabled: bool,
) {
    draw_edge_line_3d_styled(
        color_buf,
        depth_buf,
        width,
        height,
        vp,
        a,
        b,
        rgba,
        section_planes,
        section_enabled,
        false,
    );
}

/// Draws a crisp depth-tested 1px or 2px structural/contour line in world space with a tiny depth
/// bias so front-facing boundaries stay sharp without z-fighting.
#[allow(clippy::too_many_arguments)]
fn draw_edge_line_3d_styled(
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    mut a: [f32; 3],
    mut b: [f32; 3],
    rgba: [u8; 4],
    section_planes: &[[f32; 4]; 6],
    section_enabled: bool,
    thick: bool,
) {
    if section_enabled {
        for plane in section_planes {
            let da = plane[0] * a[0] + plane[1] * a[1] + plane[2] * a[2] + plane[3];
            let db = plane[0] * b[0] + plane[1] * b[1] + plane[2] * b[2] + plane[3];
            if da < 0.0 && db < 0.0 {
                return;
            }
            if (da < 0.0) != (db < 0.0) {
                let denom = da - db;
                let t = if denom.abs() > 1e-6 {
                    (da / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                let mid = [
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ];
                if da < 0.0 {
                    a = mid;
                } else {
                    b = mid;
                }
            }
        }
    }

    let mut c0 = mul_mat4_vec4(vp, [a[0], a[1], a[2], 1.0]);
    let mut c1 = mul_mat4_vec4(vp, [b[0], b[1], b[2], 1.0]);
    let in0 = c0[2] >= 0.0 && c0[3] > 1e-4;
    let in1 = c1[2] >= 0.0 && c1[3] > 1e-4;
    if !in0 && !in1 {
        return;
    }
    if in0 != in1 {
        let denom = c0[2] - c1[2];
        let t = if denom.abs() > 1e-6 {
            (c0[2] / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let clipped = [
            c0[0] + (c1[0] - c0[0]) * t,
            c0[1] + (c1[1] - c0[1]) * t,
            c0[2] + (c1[2] - c0[2]) * t,
            c0[3] + (c1[3] - c0[3]) * t,
        ];
        if !in0 {
            c0 = clipped;
        } else {
            c1 = clipped;
        }
    }
    if c0[3] <= 1e-4 || c1[3] <= 1e-4 {
        return;
    }

    let wf = width as f32;
    let hf = height as f32;
    let x0 = (c0[0] / c0[3] * 0.5 + 0.5) * wf;
    let y0 = (0.5 - c0[1] / c0[3] * 0.5) * hf;
    let z0 = c0[2] / c0[3];

    let x1 = (c1[0] / c1[3] * 0.5 + 0.5) * wf;
    let y1 = (0.5 - c1[1] / c1[3] * 0.5) * hf;
    let z1 = c1[2] / c1[3];

    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil();
    if !steps.is_finite() || steps < 1.0 || steps > 16_384.0 {
        return;
    }
    let step_count = steps as usize;
    let inv_steps = 1.0 / steps;
    let alpha = f32::from(rgba[3]) / 255.0;
    let inv_alpha = 1.0 - alpha;
    let depth_bias = 0.0008_f32;

    for s in 0..=step_count {
        let t = s as f32 * inv_steps;
        let x = x0 + dx * t;
        let y = y0 + dy * t;
        if x < 0.0 || y < 0.0 || x >= wf || y >= hf {
            continue;
        }
        let z = z0 + (z1 - z0) * t;
        if !(0.0..=1.0).contains(&z) {
            continue;
        }
        let px = x as usize;
        let py = y as usize;
        if px >= width || py >= height {
            continue;
        }
        let idx = py * width + px;
        if z <= depth_buf[idx] + depth_bias {
            let out_off = idx * 4;
            color_buf[out_off] =
                (f32::from(rgba[0]) * alpha + f32::from(color_buf[out_off]) * inv_alpha) as u8;
            color_buf[out_off + 1] =
                (f32::from(rgba[1]) * alpha + f32::from(color_buf[out_off + 1]) * inv_alpha) as u8;
            color_buf[out_off + 2] =
                (f32::from(rgba[2]) * alpha + f32::from(color_buf[out_off + 2]) * inv_alpha) as u8;
            color_buf[out_off + 3] = 255;
            if thick {
                let neighbor = if dx.abs() >= dy.abs() && py + 1 < height {
                    Some((py + 1) * width + px)
                } else if dy.abs() > dx.abs() && px + 1 < width {
                    Some(py * width + px + 1)
                } else {
                    None
                };
                if let Some(n_idx) = neighbor
                    && z <= depth_buf[n_idx] + depth_bias
                {
                    let n_off = n_idx * 4;
                    color_buf[n_off] = (f32::from(rgba[0]) * alpha
                        + f32::from(color_buf[n_off]) * inv_alpha)
                        as u8;
                    color_buf[n_off + 1] = (f32::from(rgba[1]) * alpha
                        + f32::from(color_buf[n_off + 1]) * inv_alpha)
                        as u8;
                    color_buf[n_off + 2] = (f32::from(rgba[2]) * alpha
                        + f32::from(color_buf[n_off + 2]) * inv_alpha)
                        as u8;
                    color_buf[n_off + 3] = 255;
                }
            }
        }
    }
}

fn is_role_xray_for_mode(role: RebarXrayRole, snap: &ViewportSnapshot) -> bool {
    if snap.show_rebar_cages {
        matches!(
            role,
            RebarXrayRole::FrameMember | RebarXrayRole::SuspendedSlab
        )
    } else if snap.show_mep_systems || snap.show_electrical || snap.show_clash_markers {
        matches!(
            role,
            RebarXrayRole::FrameMember | RebarXrayRole::SuspendedSlab | RebarXrayRole::CoreWall
        )
    } else {
        false
    }
}

fn classify_rebar_xray_role(snapshot: &PigSnapshot, node_id: NodeId) -> RebarXrayRole {
    let Some(node) = snapshot.nodes.get(&node_id) else {
        return RebarXrayRole::Opaque;
    };
    let lower = node.name.to_ascii_lowercase();
    if matches!(node.payload, NodePayload::CylinderSolid { .. })
        || lower.contains("col")
        || lower.contains("beam")
    {
        RebarXrayRole::FrameMember
    } else if (lower.contains("slab") || lower.contains("roof")) && !lower.contains("level 01") {
        RebarXrayRole::SuspendedSlab
    } else if lower.contains("wall") {
        RebarXrayRole::CoreWall
    } else {
        RebarXrayRole::Opaque
    }
}

/// Renders 3D BS 8666:2020 steel reinforcing bars (warm copper/gold longitudinal bars and bright
/// cyan `Shape51` closed seismic stirrups) with true 3D depth occlusion and cylindrical shading.
#[allow(clippy::too_many_arguments)]
fn draw_rebar_cages_3d(
    cages: &[MemberRebarSchedule],
    origin_shift_m: [f64; 3],
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    section_planes: &[[f32; 4]; 6],
    section_enabled: bool,
    theme: ThemeMode,
) {
    for sched in cages {
        let shifted_origin = [
            sched.world_origin[0] - origin_shift_m[0],
            sched.world_origin[1] - origin_shift_m[1],
            sched.world_origin[2] - origin_shift_m[2],
        ];
        for bar in &sched.cage.bars {
            let is_link = bar.shape_code == "51" || bar.diameter_mm <= 12;
            let (base_rgb, spec_rgb, half_w_px, z_bias) = if is_link {
                match theme {
                    ThemeMode::Dark => (
                        [24.0_f32, 198.0, 232.0],
                        [186.0_f32, 246.0, 255.0],
                        1.15_f32,
                        0.0_f32,
                    ),
                    ThemeMode::Light => (
                        [8.0_f32, 145.0, 178.0],
                        [103.0_f32, 232.0, 249.0],
                        1.15_f32,
                        0.0_f32,
                    ),
                }
            } else {
                let rad = if bar.diameter_mm >= 25 {
                    2.05_f32
                } else {
                    1.75_f32
                };
                match theme {
                    ThemeMode::Dark => (
                        [242.0_f32, 152.0, 44.0],
                        [255.0_f32, 224.0, 150.0],
                        rad,
                        -0.00004_f32,
                    ),
                    ThemeMode::Light => (
                        [214.0_f32, 102.0, 16.0],
                        [252.0_f32, 192.0, 92.0],
                        rad,
                        -0.00004_f32,
                    ),
                }
            };

            let pts = bar.points();
            for pair in pts.windows(2) {
                let pa = cage_point_to_world(shifted_origin, sched.swap_xy_axes, pair[0]);
                let pb = cage_point_to_world(shifted_origin, sched.swap_xy_axes, pair[1]);
                draw_rebar_capsule_3d(
                    color_buf,
                    depth_buf,
                    width,
                    height,
                    vp,
                    pa,
                    pb,
                    base_rgb,
                    spec_rgb,
                    half_w_px,
                    z_bias,
                    section_planes,
                    section_enabled,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rebar_capsule_3d(
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    mut a: [f32; 3],
    mut b: [f32; 3],
    base_rgb: [f32; 3],
    spec_rgb: [f32; 3],
    half_w_px: f32,
    z_bias: f32,
    section_planes: &[[f32; 4]; 6],
    section_enabled: bool,
) {
    if section_enabled {
        for plane in section_planes {
            let da = plane[0] * a[0] + plane[1] * a[1] + plane[2] * a[2] + plane[3];
            let db = plane[0] * b[0] + plane[1] * b[1] + plane[2] * b[2] + plane[3];
            if da < 0.0 && db < 0.0 {
                return;
            }
            if (da < 0.0) != (db < 0.0) {
                let denom = da - db;
                let t = if denom.abs() > 1e-6 {
                    (da / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                let mid = [
                    a[0] + (b[0] - a[0]) * t,
                    a[1] + (b[1] - a[1]) * t,
                    a[2] + (b[2] - a[2]) * t,
                ];
                if da < 0.0 {
                    a = mid;
                } else {
                    b = mid;
                }
            }
        }
    }

    let mut c0 = mul_mat4_vec4(vp, [a[0], a[1], a[2], 1.0]);
    let mut c1 = mul_mat4_vec4(vp, [b[0], b[1], b[2], 1.0]);
    let in0 = c0[2] >= 0.0 && c0[3] > 1e-4;
    let in1 = c1[2] >= 0.0 && c1[3] > 1e-4;
    if !in0 && !in1 {
        return;
    }
    if in0 != in1 {
        let denom = c0[2] - c1[2];
        let t = if denom.abs() > 1e-6 {
            (c0[2] / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let clipped = [
            c0[0] + (c1[0] - c0[0]) * t,
            c0[1] + (c1[1] - c0[1]) * t,
            c0[2] + (c1[2] - c0[2]) * t,
            c0[3] + (c1[3] - c0[3]) * t,
        ];
        if !in0 {
            c0 = clipped;
        } else {
            c1 = clipped;
        }
    }
    if c0[3] <= 1e-4 || c1[3] <= 1e-4 {
        return;
    }

    let wf = width as f32;
    let hf = height as f32;
    let x0 = (c0[0] / c0[3] * 0.5 + 0.5) * wf;
    let y0 = (0.5 - c0[1] / c0[3] * 0.5) * hf;
    let z0 = c0[2] / c0[3];

    let x1 = (c1[0] / c1[3] * 0.5 + 0.5) * wf;
    let y1 = (0.5 - c1[1] / c1[3] * 0.5) * hf;
    let z1 = c1[2] / c1[3];

    let dx = x1 - x0;
    let dy = y1 - y0;
    let seg_len2 = dx * dx + dy * dy;
    let pad = half_w_px + 0.65;
    let min_x = (x0.min(x1) - pad).floor().max(0.0) as usize;
    let max_x = ((x0.max(x1) + pad).ceil().min(wf - 1.0).max(0.0) as usize).min(width - 1);
    let min_y = (y0.min(y1) - pad).floor().max(0.0) as usize;
    let max_y = ((y0.max(y1) + pad).ceil().min(hf - 1.0).max(0.0) as usize).min(height - 1);
    if min_x > max_x || min_y > max_y {
        return;
    }

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        let row_off = py * width;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let t = if seg_len2 > 1e-5 {
                (((fx - x0) * dx + (fy - y0) * dy) / seg_len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = x0 + dx * t;
            let cy = y0 + dy * t;
            let dist = (fx - cx).hypot(fy - cy);
            if dist > pad {
                continue;
            }
            let z = (z0 + (z1 - z0) * t + z_bias).clamp(0.0, 1.0);
            let idx = row_off + px;
            if z >= depth_buf[idx] {
                continue;
            }

            let cov = if dist <= half_w_px {
                1.0_f32
            } else {
                ((pad - dist) / 0.65).clamp(0.0, 1.0)
            };
            if cov <= 0.02 {
                continue;
            }
            if dist <= half_w_px {
                depth_buf[idx] = z;
            }

            let u = (dist / half_w_px.max(0.5)).clamp(0.0, 1.0);
            let cyl = (1.0 - u * u).sqrt();
            let shade = 0.56 + 0.44 * cyl;
            let spec = cyl.powf(3.0) * 0.45;
            let r = (base_rgb[0] * shade + (spec_rgb[0] - base_rgb[0]) * spec).min(255.0);
            let g = (base_rgb[1] * shade + (spec_rgb[1] - base_rgb[1]) * spec).min(255.0);
            let b_ch = (base_rgb[2] * shade + (spec_rgb[2] - base_rgb[2]) * spec).min(255.0);

            let out_off = idx * 4;
            if cov >= 0.99 {
                color_buf[out_off] = r as u8;
                color_buf[out_off + 1] = g as u8;
                color_buf[out_off + 2] = b_ch as u8;
                color_buf[out_off + 3] = 255;
            } else {
                let inv_c = 1.0 - cov;
                color_buf[out_off] = (r * cov + f32::from(color_buf[out_off]) * inv_c) as u8;
                color_buf[out_off + 1] =
                    (g * cov + f32::from(color_buf[out_off + 1]) * inv_c) as u8;
                color_buf[out_off + 2] =
                    (b_ch * cov + f32::from(color_buf[out_off + 2]) * inv_c) as u8;
                color_buf[out_off + 3] = 255;
            }
        }
    }
}

/// Alpha-blends cool translucent X-ray concrete shells around RC beams, columns, and floor
/// plates so the internal steel cages remain sharply legible.
fn rasterize_xray_concrete_shells(
    ctx: &RasterContext<'_>,
    scene: &CachedCpuScene,
    instance_states: &[i32],
    opaque_depth: &[f32],
    color_buf: &mut [u8],
    mep_mode: bool,
) {
    let mut frame_depth = opaque_depth.to_vec();
    let mut slab_depth = opaque_depth.to_vec();
    let wf = ctx.width as f32;
    let hf = ctx.height as f32;

    for tri in scene.indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let Some(v0) = load_vertex(
            i0,
            &scene.positions,
            &scene.normals,
            &scene.vertex_instance,
            &scene.instance_transforms,
            instance_states,
            ctx.fea_field,
            &ctx.vp,
            false,
        ) else {
            continue;
        };
        if v0.state == OverlayState::Added as u32 && ctx.render_mode != RenderMode::DiffOverlay {
            continue;
        }
        let role = scene
            .instance_xray_roles
            .get(v0.inst_idx)
            .copied()
            .unwrap_or(RebarXrayRole::Opaque);
        if role == RebarXrayRole::Opaque || (role == RebarXrayRole::CoreWall && !mep_mode) {
            continue;
        }
        let (Some(v1), Some(v2)) = (
            load_vertex(
                i1,
                &scene.positions,
                &scene.normals,
                &scene.vertex_instance,
                &scene.instance_transforms,
                instance_states,
                ctx.fea_field,
                &ctx.vp,
                false,
            ),
            load_vertex(
                i2,
                &scene.positions,
                &scene.normals,
                &scene.vertex_instance,
                &scene.instance_transforms,
                instance_states,
                ctx.fea_field,
                &ctx.vp,
                false,
            ),
        ) else {
            continue;
        };

        let mut clipped = [v0, v1, v2, v0];
        let count = clip_triangle_near(&mut clipped);
        if count < 3 {
            continue;
        }

        let (base_rgb, base_alpha, layer_depth) = match role {
            RebarXrayRole::FrameMember => {
                let col = if v0.state == OverlayState::Selected as u32 {
                    match ctx.theme {
                        ThemeMode::Dark => [96.0_f32, 165.0, 250.0],
                        ThemeMode::Light => [59.0_f32, 130.0, 246.0],
                    }
                } else {
                    match ctx.theme {
                        ThemeMode::Dark => [118.0_f32, 156.0, 198.0],
                        ThemeMode::Light => [92.0_f32, 128.0, 168.0],
                    }
                };
                let alpha = match (ctx.theme, v0.state == OverlayState::Selected as u32) {
                    (ThemeMode::Dark, true) => 0.24_f32,
                    (ThemeMode::Dark, false) => 0.19_f32,
                    (ThemeMode::Light, true) => 0.22_f32,
                    (ThemeMode::Light, false) => 0.17_f32,
                };
                (col, alpha, &mut frame_depth)
            }
            RebarXrayRole::CoreWall => {
                let col = match ctx.theme {
                    ThemeMode::Dark => [112.0_f32, 138.0, 174.0],
                    ThemeMode::Light => [120.0_f32, 142.0, 168.0],
                };
                (col, 0.065_f32, &mut slab_depth)
            }
            RebarXrayRole::SuspendedSlab => {
                let col = match ctx.theme {
                    ThemeMode::Dark => [112.0_f32, 138.0, 174.0],
                    ThemeMode::Light => [120.0_f32, 142.0, 168.0],
                };
                (col, 0.065_f32, &mut slab_depth)
            }
            RebarXrayRole::Opaque => continue,
        };

        let tris = if count == 4 {
            [
                (clipped[0], clipped[1], clipped[2]),
                (clipped[0], clipped[2], clipped[3]),
            ]
        } else {
            [
                (clipped[0], clipped[1], clipped[2]),
                (clipped[0], clipped[1], clipped[2]),
            ]
        };
        let tri_count = if count == 4 { 2 } else { 1 };
        for &(tv0, tv1, tv2) in &tris[..tri_count] {
            if tv0.clip[3] <= 1e-5 || tv1.clip[3] <= 1e-5 || tv2.clip[3] <= 1e-5 {
                continue;
            }
            let inv_w0 = 1.0 / tv0.clip[3];
            let inv_w1 = 1.0 / tv1.clip[3];
            let inv_w2 = 1.0 / tv2.clip[3];
            let s0 = [
                (tv0.clip[0] * inv_w0 * 0.5 + 0.5) * wf,
                (0.5 - tv0.clip[1] * inv_w0 * 0.5) * hf,
                tv0.clip[2] * inv_w0,
            ];
            let s1 = [
                (tv1.clip[0] * inv_w1 * 0.5 + 0.5) * wf,
                (0.5 - tv1.clip[1] * inv_w1 * 0.5) * hf,
                tv1.clip[2] * inv_w1,
            ];
            let s2 = [
                (tv2.clip[0] * inv_w2 * 0.5 + 0.5) * wf,
                (0.5 - tv2.clip[1] * inv_w2 * 0.5) * hf,
                tv2.clip[2] * inv_w2,
            ];
            let area2 = edge_fn(s0, s1, s2[0], s2[1]);
            if !area2.is_finite() || area2 <= 1e-3 {
                continue;
            }
            let inv_area2 = 1.0 / area2;
            let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
            let max_x = (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize)
                .min(ctx.width - 1);
            let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
            let max_y = (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize)
                .min(ctx.height - 1);
            if min_x > max_x || min_y > max_y {
                continue;
            }

            for py in min_y..=max_y {
                let fy = py as f32 + 0.5;
                let row_off = py * ctx.width;
                for px in min_x..=max_x {
                    let fx = px as f32 + 0.5;
                    let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                    let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                    let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                    if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                        continue;
                    }
                    let w_interp = b0 * inv_w0 + b1 * inv_w1 + b2 * inv_w2;
                    if w_interp <= 1e-7 {
                        continue;
                    }
                    let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                    if !(0.0..=1.0).contains(&z) {
                        continue;
                    }
                    let idx = row_off + px;
                    if z >= opaque_depth[idx] || z >= layer_depth[idx] {
                        continue;
                    }

                    let pw0 = b0 * inv_w0 / w_interp;
                    let pw1 = b1 * inv_w1 / w_interp;
                    let pw2 = b2 * inv_w2 / w_interp;
                    let world_pos = [
                        tv0.world_pos[0] * pw0 + tv1.world_pos[0] * pw1 + tv2.world_pos[0] * pw2,
                        tv0.world_pos[1] * pw0 + tv1.world_pos[1] * pw1 + tv2.world_pos[1] * pw2,
                        tv0.world_pos[2] * pw0 + tv1.world_pos[2] * pw1 + tv2.world_pos[2] * pw2,
                    ];
                    if ctx.section_enabled
                        && ctx.section_planes.iter().any(|p| {
                            p[0] * world_pos[0] + p[1] * world_pos[1] + p[2] * world_pos[2] + p[3]
                                < 0.0
                        })
                    {
                        continue;
                    }

                    layer_depth[idx] = z;

                    let nrm = normalize3_f32([
                        tv0.world_nrm[0] * pw0 + tv1.world_nrm[0] * pw1 + tv2.world_nrm[0] * pw2,
                        tv0.world_nrm[1] * pw0 + tv1.world_nrm[1] * pw1 + tv2.world_nrm[1] * pw2,
                        tv0.world_nrm[2] * pw0 + tv1.world_nrm[2] * pw1 + tv2.world_nrm[2] * pw2,
                    ]);
                    let ndotl = dot3_f32(nrm, ctx.light_dir).max(0.0);
                    let view_dir = normalize3_f32([
                        ctx.eye[0] - world_pos[0],
                        ctx.eye[1] - world_pos[1],
                        ctx.eye[2] - world_pos[2],
                    ]);
                    let fresnel = (1.0 - dot3_f32(nrm, view_dir).abs())
                        .clamp(0.0, 1.0)
                        .powi(2);
                    let shade = 0.72 + 0.28 * ndotl + 0.16 * fresnel;
                    let alpha = (base_alpha + 0.06 * fresnel).clamp(0.04, 0.36);
                    let inv_a = 1.0 - alpha;
                    let out_off = idx * 4;
                    color_buf[out_off] = ((base_rgb[0] * shade).min(255.0) * alpha
                        + f32::from(color_buf[out_off]) * inv_a)
                        as u8;
                    color_buf[out_off + 1] = ((base_rgb[1] * shade).min(255.0) * alpha
                        + f32::from(color_buf[out_off + 1]) * inv_a)
                        as u8;
                    color_buf[out_off + 2] = ((base_rgb[2] * shade).min(255.0) * alpha
                        + f32::from(color_buf[out_off + 2]) * inv_a)
                        as u8;
                    color_buf[out_off + 3] = 255;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_world_tri_shaded<F>(
    ctx: &RasterContext<'_>,
    pts: [[f32; 3]; 3],
    nrm_in: [f32; 3],
    spec_strength: f32,
    spec_power: f32,
    color_fn: F,
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
) where
    F: Fn([f32; 3]) -> [f32; 3],
{
    rasterize_world_tri_shaded_alpha(
        ctx,
        pts,
        nrm_in,
        spec_strength,
        spec_power,
        1.0,
        0.0,
        color_fn,
        color_buf,
        depth_buf,
    );
}

#[allow(clippy::too_many_arguments)]
fn rasterize_world_tri_shaded_alpha<F>(
    ctx: &RasterContext<'_>,
    pts: [[f32; 3]; 3],
    nrm_in: [f32; 3],
    spec_strength: f32,
    spec_power: f32,
    alpha: f32,
    emissive_mix: f32,
    color_fn: F,
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
) where
    F: Fn([f32; 3]) -> [f32; 3],
{
    let n_unit = normalize3_f32(nrm_in);
    let make_v = |p: [f32; 3]| ClipVertex {
        clip: mul_mat4_vec4(&ctx.vp, [p[0], p[1], p[2], 1.0]),
        world_pos: p,
        world_nrm: n_unit,
        state: 0,
        inst_idx: 0,
    };
    let mut clipped = [
        make_v(pts[0]),
        make_v(pts[1]),
        make_v(pts[2]),
        make_v(pts[0]),
    ];
    let count = clip_triangle_near(&mut clipped);
    if count < 3 {
        return;
    }

    let wf = ctx.width as f32;
    let hf = ctx.height as f32;
    let tris = if count == 4 {
        [
            (clipped[0], clipped[1], clipped[2]),
            (clipped[0], clipped[2], clipped[3]),
        ]
    } else {
        [
            (clipped[0], clipped[1], clipped[2]),
            (clipped[0], clipped[1], clipped[2]),
        ]
    };
    let tri_count = if count == 4 { 2 } else { 1 };

    for &(v0, v1, v2) in &tris[..tri_count] {
        if v0.clip[3] <= 1e-5 || v1.clip[3] <= 1e-5 || v2.clip[3] <= 1e-5 {
            continue;
        }
        let iw0 = 1.0 / v0.clip[3];
        let iw1 = 1.0 / v1.clip[3];
        let iw2 = 1.0 / v2.clip[3];
        let s0 = [
            (v0.clip[0] * iw0 * 0.5 + 0.5) * wf,
            (0.5 - v0.clip[1] * iw0 * 0.5) * hf,
            v0.clip[2] * iw0,
        ];
        let s1 = [
            (v1.clip[0] * iw1 * 0.5 + 0.5) * wf,
            (0.5 - v1.clip[1] * iw1 * 0.5) * hf,
            v1.clip[2] * iw1,
        ];
        let s2 = [
            (v2.clip[0] * iw2 * 0.5 + 0.5) * wf,
            (0.5 - v2.clip[1] * iw2 * 0.5) * hf,
            v2.clip[2] * iw2,
        ];
        let area2 = edge_fn(s0, s1, s2[0], s2[1]);
        if !area2.is_finite() || area2.abs() < 1e-3 {
            continue;
        }
        let is_front = area2 > 0.0;
        let inv_area2 = 1.0 / area2;

        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
        let max_x =
            (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(ctx.width - 1);
        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
        let max_y = (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize)
            .min(ctx.height - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let mut nrm = n_unit;
        if !is_front {
            nrm = [-nrm[0], -nrm[1], -nrm[2]];
        }
        let ndotl = dot3_f32(nrm, ctx.light_dir).max(0.0);
        let fill_ndotl = dot3_f32(nrm, ctx.fill_dir).max(0.0);
        let sky_factor = (0.5 + 0.5 * nrm[2]).clamp(0.0, 1.0);
        let (sky_col, ground_col, key_weight, fill_weight) = match ctx.theme {
            ThemeMode::Light => (
                [0.44_f32, 0.47, 0.52],
                [0.24_f32, 0.23, 0.21],
                0.56_f32,
                0.20_f32,
            ),
            ThemeMode::Dark => (
                [0.38_f32, 0.42, 0.50],
                [0.16_f32, 0.18, 0.22],
                0.62_f32,
                0.24_f32,
            ),
        };
        let hemi_rgb = mix3(ground_col, sky_col, sky_factor);
        let raw_light_rgb = [
            (hemi_rgb[0] + key_weight * ndotl * 1.03 + fill_weight * fill_ndotl * 0.84).min(1.16),
            (hemi_rgb[1] + key_weight * ndotl * 1.00 + fill_weight * fill_ndotl * 0.92).min(1.16),
            (hemi_rgb[2] + key_weight * ndotl * 0.95 + fill_weight * fill_ndotl * 1.04).min(1.16),
        ];
        let light_rgb = mix3(raw_light_rgb, [1.0, 1.0, 1.0], emissive_mix.clamp(0.0, 1.0));

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            let row_off = py * ctx.width;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                    continue;
                }
                let w_interp = b0 * iw0 + b1 * iw1 + b2 * iw2;
                if w_interp <= 1e-7 {
                    continue;
                }
                let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                if !(0.0..=1.0).contains(&z) {
                    continue;
                }
                let idx = row_off + px;
                if z >= depth_buf[idx] {
                    continue;
                }

                let pw0 = b0 * iw0 / w_interp;
                let pw1 = b1 * iw1 / w_interp;
                let pw2 = b2 * iw2 / w_interp;
                let world_pos = [
                    v0.world_pos[0] * pw0 + v1.world_pos[0] * pw1 + v2.world_pos[0] * pw2,
                    v0.world_pos[1] * pw0 + v1.world_pos[1] * pw1 + v2.world_pos[1] * pw2,
                    v0.world_pos[2] * pw0 + v1.world_pos[2] * pw1 + v2.world_pos[2] * pw2,
                ];
                if ctx.section_enabled
                    && ctx.section_planes.iter().any(|p| {
                        p[0] * world_pos[0] + p[1] * world_pos[1] + p[2] * world_pos[2] + p[3] < 0.0
                    })
                {
                    continue;
                }

                let base_rgb = color_fn(world_pos);
                let spec = if spec_strength > 0.0 {
                    let view_dir = normalize3_f32([
                        ctx.eye[0] - world_pos[0],
                        ctx.eye[1] - world_pos[1],
                        ctx.eye[2] - world_pos[2],
                    ]);
                    let half_vec = normalize3_f32([
                        ctx.light_dir[0] + view_dir[0],
                        ctx.light_dir[1] + view_dir[1],
                        ctx.light_dir[2] + view_dir[2],
                    ]);
                    dot3_f32(nrm, half_vec).max(0.0).powf(spec_power) * spec_strength
                } else {
                    0.0
                };

                let out_off = idx * 4;
                if alpha >= 0.999 {
                    depth_buf[idx] = z;
                    color_buf[out_off] = to_u8_channel(base_rgb[0] * light_rgb[0] + spec);
                    color_buf[out_off + 1] = to_u8_channel(base_rgb[1] * light_rgb[1] + spec);
                    color_buf[out_off + 2] = to_u8_channel(base_rgb[2] * light_rgb[2] + spec);
                    color_buf[out_off + 3] = 255;
                } else {
                    let sr = (base_rgb[0] * light_rgb[0] + spec).clamp(0.0, 1.0);
                    let sg = (base_rgb[1] * light_rgb[1] + spec).clamp(0.0, 1.0);
                    let sb = (base_rgb[2] * light_rgb[2] + spec).clamp(0.0, 1.0);
                    let inv = 1.0 - alpha;
                    color_buf[out_off] =
                        to_u8_channel(sr * alpha + f32::from(color_buf[out_off]) / 255.0 * inv);
                    color_buf[out_off + 1] =
                        to_u8_channel(sg * alpha + f32::from(color_buf[out_off + 1]) / 255.0 * inv);
                    color_buf[out_off + 2] =
                        to_u8_channel(sb * alpha + f32::from(color_buf[out_off + 2]) / 255.0 * inv);
                    color_buf[out_off + 3] = 255;
                }
            }
        }
    }
}

fn mep_element_color(kind: MepElementKind, theme: ThemeMode) -> [f32; 3] {
    match (kind, theme) {
        (MepElementKind::AhuUnit, ThemeMode::Dark) => [0.580, 0.650, 0.735],
        (MepElementKind::AhuUnit, ThemeMode::Light) => [0.640, 0.700, 0.775],
        (MepElementKind::AhuLouver, _) => [0.220, 0.270, 0.340],
        (MepElementKind::SupplyShaft | MepElementKind::SupplyTrunk, ThemeMode::Dark) => {
            [0.260, 0.775, 0.960]
        }
        (MepElementKind::SupplyShaft | MepElementKind::SupplyTrunk, ThemeMode::Light) => {
            [0.115, 0.590, 0.855]
        }
        (MepElementKind::SupplyBranch, ThemeMode::Dark) => [0.400, 0.840, 0.980],
        (MepElementKind::SupplyBranch, ThemeMode::Light) => [0.210, 0.675, 0.905],
        (MepElementKind::SupplyDiffuser, ThemeMode::Dark) => [0.940, 0.985, 1.000],
        (MepElementKind::SupplyDiffuser, ThemeMode::Light) => [0.960, 0.985, 1.000],
        (MepElementKind::SupplyDiffuserLouver, ThemeMode::Dark) => [0.050, 0.860, 0.820],
        (MepElementKind::SupplyDiffuserLouver, ThemeMode::Light) => [0.040, 0.660, 0.710],
        (MepElementKind::ChwSupplyPipe, _) => [0.145, 0.390, 0.925],
        (MepElementKind::ChwReturnPipe, _) => [0.050, 0.710, 0.675],
        (MepElementKind::FireRiserPipe, _) => [0.880, 0.165, 0.185],
    }
}

/// Renders color-coded 3D HVAC ductwork, rooftop AHU, ceiling diffusers, chilled water pipes,
/// and fire risers with metallic Phong shading and crisp duct outlines.
fn draw_mep_systems_3d(ctx: &RasterContext<'_>, color_buf: &mut [u8], depth_buf: &mut [f32]) {
    let Ok(report) = meridian_mep_system() else {
        return;
    };

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut vertex_instance = Vec::new();
    let mut inst_kinds: Vec<MepElementKind> = Vec::new();

    {
        let mut buffers = MeshBuffers {
            positions: &mut positions,
            normals: &mut normals,
            indices: &mut indices,
            vertex_instance: &mut vertex_instance,
        };
        for seg in &report.boxes {
            let inst_idx = inst_kinds.len() as i32;
            inst_kinds.push(seg.kind);
            buffers.push_box(
                seg.origin.map(|v| v as f32),
                seg.size.map(|v| v as f32),
                inst_idx,
            );
        }
    }

    let mut identity_transforms = Vec::with_capacity(inst_kinds.len() * 16);
    for _ in 0..inst_kinds.len() {
        identity_transforms.extend_from_slice(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
    }
    let duct_edges =
        extract_feature_edges(&positions, &indices, &vertex_instance, &identity_transforms);

    {
        let mut buffers = MeshBuffers {
            positions: &mut positions,
            normals: &mut normals,
            indices: &mut indices,
            vertex_instance: &mut vertex_instance,
        };
        for pipe in &report.pipes {
            let inst_idx = inst_kinds.len() as i32;
            inst_kinds.push(pipe.kind);
            let a = pipe.start.map(|v| v as f32);
            let b = pipe.end.map(|v| v as f32);
            let r = (pipe.outer_diameter_m * 0.5) as f32;
            buffers.push_tapered_limb(a, b, r, r, 12, inst_idx);
            buffers.push_geodesic_ellipsoid(a, [r, r, r], 1, inst_idx);
            buffers.push_geodesic_ellipsoid(b, [r, r, r], 1, inst_idx);
        }
    }

    for tri in indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let inst_idx = usize::try_from(vertex_instance[i0]).unwrap_or(0);
        let kind = inst_kinds
            .get(inst_idx)
            .copied()
            .unwrap_or(MepElementKind::SupplyTrunk);
        let base_col = mep_element_color(kind, ctx.theme);
        let pts = [
            [
                positions[i0 * 3],
                positions[i0 * 3 + 1],
                positions[i0 * 3 + 2],
            ],
            [
                positions[i1 * 3],
                positions[i1 * 3 + 1],
                positions[i1 * 3 + 2],
            ],
            [
                positions[i2 * 3],
                positions[i2 * 3 + 1],
                positions[i2 * 3 + 2],
            ],
        ];
        let nrm = [normals[i0 * 3], normals[i0 * 3 + 1], normals[i0 * 3 + 2]];
        rasterize_world_tri_shaded(
            ctx,
            pts,
            nrm,
            0.24,
            28.0,
            |_| base_col,
            color_buf,
            depth_buf,
        );
    }

    let edge_rgba = match ctx.theme {
        ThemeMode::Dark => [12_u8, 30, 48, 200],
        ThemeMode::Light => [15_u8, 38, 62, 185],
    };
    for (a, b, _) in duct_edges {
        draw_edge_line_3d(
            color_buf,
            depth_buf,
            ctx.width,
            ctx.height,
            &ctx.vp,
            a,
            b,
            edge_rgba,
            &ctx.section_planes,
            ctx.section_enabled,
        );
    }
}

fn electrical_element_color(kind: ElectricalElementKind, theme: ThemeMode) -> [f32; 3] {
    match (kind, theme) {
        (ElectricalElementKind::Transformer, ThemeMode::Dark) => [0.245, 0.305, 0.390],
        (ElectricalElementKind::Transformer, ThemeMode::Light) => [0.285, 0.345, 0.430],
        (ElectricalElementKind::Switchboard, ThemeMode::Dark) => [0.180, 0.235, 0.315],
        (ElectricalElementKind::Switchboard, ThemeMode::Light) => [0.220, 0.275, 0.355],
        (ElectricalElementKind::DistributionBoard, ThemeMode::Dark) => [0.215, 0.285, 0.380],
        (ElectricalElementKind::DistributionBoard, ThemeMode::Light) => [0.255, 0.325, 0.420],
        (ElectricalElementKind::SwitchgearAccent, ThemeMode::Dark) => [0.960, 0.665, 0.120],
        (ElectricalElementKind::SwitchgearAccent, ThemeMode::Light) => [0.900, 0.560, 0.055],
        (ElectricalElementKind::RisingBusbar, ThemeMode::Dark) => [0.895, 0.485, 0.145],
        (ElectricalElementKind::RisingBusbar, ThemeMode::Light) => [0.820, 0.415, 0.095],
        (ElectricalElementKind::CableTray, ThemeMode::Dark) => [0.765, 0.485, 0.145],
        (ElectricalElementKind::CableTray, ThemeMode::Light) => [0.680, 0.410, 0.100],
        (ElectricalElementKind::LedBezel, ThemeMode::Dark) => [0.360, 0.430, 0.520],
        (ElectricalElementKind::LedBezel, ThemeMode::Light) => [0.320, 0.380, 0.470],
        (ElectricalElementKind::LedPanel, ThemeMode::Dark) => [1.000, 0.960, 0.720],
        (ElectricalElementKind::LedPanel, ThemeMode::Light) => [1.000, 0.900, 0.520],
    }
}

/// Renders color-coded 3D electrical switchgear (`TX-01`, `MSB-01`), copper rising busbar
/// (`BB-01`), floor sub-boards (`DB-L01..L03`), `300 × 60 mm` cable trays, and glowing
/// warm-white `600 × 600 mm` LED luminaire panels.
fn draw_electrical_system_3d(ctx: &RasterContext<'_>, color_buf: &mut [u8], depth_buf: &mut [f32]) {
    let Ok(report) = meridian_electrical_system() else {
        return;
    };

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut vertex_instance = Vec::new();
    let mut inst_kinds: Vec<ElectricalElementKind> = Vec::new();

    {
        let mut buffers = MeshBuffers {
            positions: &mut positions,
            normals: &mut normals,
            indices: &mut indices,
            vertex_instance: &mut vertex_instance,
        };
        for seg in &report.boxes {
            let inst_idx = inst_kinds.len() as i32;
            inst_kinds.push(seg.kind);
            buffers.push_box(
                seg.origin.map(|v| v as f32),
                seg.size.map(|v| v as f32),
                inst_idx,
            );
        }
    }

    let mut identity_transforms = Vec::with_capacity(inst_kinds.len() * 16);
    for _ in 0..inst_kinds.len() {
        identity_transforms.extend_from_slice(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
    }
    let edges = extract_feature_edges(&positions, &indices, &vertex_instance, &identity_transforms);

    for tri in indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let inst_idx = usize::try_from(vertex_instance[i0]).unwrap_or(0);
        let kind = inst_kinds
            .get(inst_idx)
            .copied()
            .unwrap_or(ElectricalElementKind::Switchboard);
        let base_col = electrical_element_color(kind, ctx.theme);
        let pts = [
            [
                positions[i0 * 3],
                positions[i0 * 3 + 1],
                positions[i0 * 3 + 2],
            ],
            [
                positions[i1 * 3],
                positions[i1 * 3 + 1],
                positions[i1 * 3 + 2],
            ],
            [
                positions[i2 * 3],
                positions[i2 * 3 + 1],
                positions[i2 * 3 + 2],
            ],
        ];
        let nrm = [normals[i0 * 3], normals[i0 * 3 + 1], normals[i0 * 3 + 2]];
        if kind == ElectricalElementKind::LedPanel {
            rasterize_emissive_tri(ctx, pts, nrm, base_col, color_buf, depth_buf);
        } else {
            rasterize_world_tri_shaded(
                ctx,
                pts,
                nrm,
                0.26,
                30.0,
                |_| base_col,
                color_buf,
                depth_buf,
            );
        }
    }

    let edge_rgba = match ctx.theme {
        ThemeMode::Dark => [16_u8, 24, 36, 205],
        ThemeMode::Light => [30_u8, 41, 59, 190],
    };
    let led_edge_rgba = match ctx.theme {
        ThemeMode::Dark => [245_u8, 196, 68, 225],
        ThemeMode::Light => [217_u8, 119, 6, 225],
    };
    for (a, b, inst_idx) in edges {
        let kind = inst_kinds
            .get(inst_idx)
            .copied()
            .unwrap_or(ElectricalElementKind::Switchboard);
        let rgba = if kind == ElectricalElementKind::LedPanel {
            led_edge_rgba
        } else {
            edge_rgba
        };
        draw_edge_line_3d(
            color_buf,
            depth_buf,
            ctx.width,
            ctx.height,
            &ctx.vp,
            a,
            b,
            rgba,
            &ctx.section_planes,
            ctx.section_enabled,
        );
    }
}

/// Rasterizes a self-luminous warm-white LED diffuser triangle that stays bright from all angles.
fn rasterize_emissive_tri(
    ctx: &RasterContext<'_>,
    pts: [[f32; 3]; 3],
    nrm_in: [f32; 3],
    emissive_rgb: [f32; 3],
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
) {
    let n_unit = normalize3_f32(nrm_in);
    let make_v = |p: [f32; 3]| ClipVertex {
        clip: mul_mat4_vec4(&ctx.vp, [p[0], p[1], p[2], 1.0]),
        world_pos: p,
        world_nrm: n_unit,
        state: 0,
        inst_idx: 0,
    };
    let mut clipped = [
        make_v(pts[0]),
        make_v(pts[1]),
        make_v(pts[2]),
        make_v(pts[0]),
    ];
    let count = clip_triangle_near(&mut clipped);
    if count < 3 {
        return;
    }

    let wf = ctx.width as f32;
    let hf = ctx.height as f32;
    let tris = if count == 4 {
        [
            (clipped[0], clipped[1], clipped[2]),
            (clipped[0], clipped[2], clipped[3]),
        ]
    } else {
        [
            (clipped[0], clipped[1], clipped[2]),
            (clipped[0], clipped[1], clipped[2]),
        ]
    };
    let tri_count = if count == 4 { 2 } else { 1 };

    for &(v0, v1, v2) in &tris[..tri_count] {
        if v0.clip[3] <= 1e-5 || v1.clip[3] <= 1e-5 || v2.clip[3] <= 1e-5 {
            continue;
        }
        let iw0 = 1.0 / v0.clip[3];
        let iw1 = 1.0 / v1.clip[3];
        let iw2 = 1.0 / v2.clip[3];
        let s0 = [
            (v0.clip[0] * iw0 * 0.5 + 0.5) * wf,
            (0.5 - v0.clip[1] * iw0 * 0.5) * hf,
            v0.clip[2] * iw0,
        ];
        let s1 = [
            (v1.clip[0] * iw1 * 0.5 + 0.5) * wf,
            (0.5 - v1.clip[1] * iw1 * 0.5) * hf,
            v1.clip[2] * iw1,
        ];
        let s2 = [
            (v2.clip[0] * iw2 * 0.5 + 0.5) * wf,
            (0.5 - v2.clip[1] * iw2 * 0.5) * hf,
            v2.clip[2] * iw2,
        ];
        let area2 = edge_fn(s0, s1, s2[0], s2[1]);
        if !area2.is_finite() || area2.abs() < 1e-3 {
            continue;
        }
        let inv_area2 = 1.0 / area2;

        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
        let max_x =
            (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(ctx.width - 1);
        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
        let max_y = (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize)
            .min(ctx.height - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }

        let gain = 0.92 + 0.08 * n_unit[2].abs();
        let r = to_u8_channel(emissive_rgb[0] * gain);
        let g = to_u8_channel(emissive_rgb[1] * gain);
        let b = to_u8_channel(emissive_rgb[2] * gain);

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            let row_off = py * ctx.width;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                    continue;
                }
                let w_interp = b0 * iw0 + b1 * iw1 + b2 * iw2;
                if w_interp <= 1e-7 {
                    continue;
                }
                let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                if !(0.0..=1.0).contains(&z) {
                    continue;
                }
                let idx = row_off + px;
                if z >= depth_buf[idx] {
                    continue;
                }
                let pw0 = b0 * iw0 / w_interp;
                let pw1 = b1 * iw1 / w_interp;
                let pw2 = b2 * iw2 / w_interp;
                let world_pos = [
                    v0.world_pos[0] * pw0 + v1.world_pos[0] * pw1 + v2.world_pos[0] * pw2,
                    v0.world_pos[1] * pw0 + v1.world_pos[1] * pw1 + v2.world_pos[1] * pw2,
                    v0.world_pos[2] * pw0 + v1.world_pos[2] * pw1 + v2.world_pos[2] * pw2,
                ];
                if ctx.section_enabled
                    && ctx.section_planes.iter().any(|p| {
                        p[0] * world_pos[0] + p[1] * world_pos[1] + p[2] * world_pos[2] + p[3] < 0.0
                    })
                {
                    continue;
                }
                depth_buf[idx] = z;
                let out_off = idx * 4;
                color_buf[out_off] = r;
                color_buf[out_off + 1] = g;
                color_buf[out_off + 2] = b;
                color_buf[out_off + 3] = 255;
            }
        }
    }
}

fn hypsometric_terrain_color(z_m: f32, theme: ThemeMode) -> [f32; 3] {
    if z_m <= -0.14 {
        let t = ((z_m + 1.60) / 1.46).clamp(0.0, 1.0);
        mix3([0.230, 0.370, 0.275], [0.385, 0.515, 0.375], t)
    } else if z_m <= 0.12 {
        match theme {
            ThemeMode::Dark => [0.530, 0.605, 0.445],
            ThemeMode::Light => [0.565, 0.640, 0.480],
        }
    } else if z_m <= 1.60 {
        let t = ((z_m - 0.12) / 1.48).clamp(0.0, 1.0);
        mix3([0.390, 0.555, 0.335], [0.520, 0.635, 0.365], t)
    } else {
        let t = ((z_m - 1.60) / 1.60).clamp(0.0, 1.0);
        mix3([0.520, 0.635, 0.365], [0.665, 0.695, 0.415], t)
    }
}

/// Renders the hypsometric TIN terrain, `0.5 m` contours, curved asphalt road corridor, and
/// recessed OSD stormwater detention pond with blue water surface.
fn draw_civil_site_3d(ctx: &RasterContext<'_>, color_buf: &mut [u8], depth_buf: &mut [f32]) {
    let Ok(site) = meridian_civil_site() else {
        return;
    };

    for tri in &site.triangles {
        if tri.kind == CivilSurfaceKind::OsdWater {
            continue;
        }
        let (spec_strength, spec_power) = match tri.kind {
            CivilSurfaceKind::RoadAsphalt => (0.08_f32, 16.0_f32),
            _ => (0.04_f32, 12.0_f32),
        };
        let kind = tri.kind;
        rasterize_world_tri_shaded(
            ctx,
            tri.pts,
            tri.normal,
            spec_strength,
            spec_power,
            |wp| match kind {
                CivilSurfaceKind::Terrain => hypsometric_terrain_color(wp[2], ctx.theme),
                CivilSurfaceKind::RoadAsphalt => match ctx.theme {
                    ThemeMode::Dark => [0.165, 0.180, 0.205],
                    ThemeMode::Light => [0.210, 0.225, 0.255],
                },
                CivilSurfaceKind::RoadCurb => [0.775, 0.795, 0.820],
                CivilSurfaceKind::RoadMarkingYellow => [0.960, 0.775, 0.125],
                CivilSurfaceKind::RoadMarkingWhite => [0.935, 0.955, 0.975],
                CivilSurfaceKind::OsdHeadwall => [0.680, 0.715, 0.755],
                CivilSurfaceKind::OsdWater => [0.115, 0.495, 0.840],
            },
            color_buf,
            depth_buf,
        );
    }

    // Crisp 0.5 m intermediate (light-tan 1px) & 1.0 m major (warm amber/cream 2px) contour lines.
    let minor_contour_rgba = match ctx.theme {
        ThemeMode::Dark => [234_u8, 216, 172, 178],
        ThemeMode::Light => [240_u8, 224, 182, 175],
    };
    let major_contour_rgba = match ctx.theme {
        ThemeMode::Dark => [252_u8, 224, 148, 238],
        ThemeMode::Light => [250_u8, 218, 136, 238],
    };
    for seg in &site.contours {
        let rgba = if seg.is_major {
            major_contour_rgba
        } else {
            minor_contour_rgba
        };
        draw_edge_line_3d_styled(
            color_buf,
            depth_buf,
            ctx.width,
            ctx.height,
            &ctx.vp,
            seg.a,
            seg.b,
            rgba,
            &ctx.section_planes,
            ctx.section_enabled,
            seg.is_major,
        );
    }

    // Translucent stormwater detention water surface so submerged bank contours remain faintly legible.
    for tri in &site.triangles {
        if tri.kind != CivilSurfaceKind::OsdWater {
            continue;
        }
        rasterize_world_tri_shaded_alpha(
            ctx,
            tri.pts,
            tri.normal,
            0.36,
            36.0,
            0.72,
            0.0,
            |_| [0.115, 0.495, 0.840],
            color_buf,
            depth_buf,
        );
    }
}

/// Renders crisp 3D fixed-support pyramids and steel base plates at Level 01 column bases
/// (`z = 0.0`) when the FEA Analysis overlay is active.
#[allow(clippy::too_many_arguments)]
fn draw_fea_support_symbols(
    snapshot: &PigSnapshot,
    origin_shift_m: [f64; 3],
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    section_planes: &[[f32; 4]; 6],
    section_enabled: bool,
    theme: ThemeMode,
) {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut vertex_instance = Vec::new();
    let mut is_plate_inst = Vec::new();
    let mut buffers = MeshBuffers {
        positions: &mut positions,
        normals: &mut normals,
        indices: &mut indices,
        vertex_instance: &mut vertex_instance,
    };

    for node in snapshot.nodes.values() {
        let lower = node.name.to_ascii_lowercase();
        let center_xy = match &node.payload {
            NodePayload::BoxSolid { origin, size }
                if (lower.starts_with("column c-1")
                    || (lower.contains("col") && origin[2] <= 0.35)) =>
            {
                Some([
                    (origin[0] + size[0] * 0.5 - origin_shift_m[0]) as f32,
                    (origin[1] + size[1] * 0.5 - origin_shift_m[1]) as f32,
                ])
            }
            NodePayload::CylinderSolid { origin, .. }
                if (lower.starts_with("column c-1")
                    || (lower.contains("col") && origin[2] <= 0.35)) =>
            {
                Some([
                    (origin[0] - origin_shift_m[0]) as f32,
                    (origin[1] - origin_shift_m[1]) as f32,
                ])
            }
            _ => None,
        };
        let Some([cx, cy]) = center_xy else {
            continue;
        };

        let hw = 0.42_f32;
        let z_apex = (0.0 - origin_shift_m[2]) as f32;
        let z_base = (-0.50 - origin_shift_m[2]) as f32;
        let apex = [cx, cy, z_apex];
        let b0 = [cx - hw, cy - hw, z_base];
        let b1 = [cx + hw, cy - hw, z_base];
        let b2 = [cx + hw, cy + hw, z_base];
        let b3 = [cx - hw, cy + hw, z_base];

        let cone_inst = is_plate_inst.len() as i32;
        is_plate_inst.push(false);
        for (p0, p1) in [(b0, b1), (b1, b2), (b2, b3), (b3, b0)] {
            let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let e2 = [apex[0] - p0[0], apex[1] - p0[1], apex[2] - p0[2]];
            let n = normalize3_f32(cross3_f32(e1, e2));
            buffers.push_tri([p0, p1, apex], n, cone_inst);
        }
        buffers.push_quad([b0, b3, b2, b1], [0.0, 0.0, -1.0], cone_inst);

        let plate_inst = is_plate_inst.len() as i32;
        is_plate_inst.push(true);
        let phw = 0.48_f32;
        buffers.push_box(
            [cx - phw, cy - phw, z_base - 0.06],
            [phw * 2.0, phw * 2.0, 0.06],
            plate_inst,
        );
    }

    if indices.is_empty() {
        return;
    }

    let mut transforms = Vec::with_capacity(is_plate_inst.len() * 16);
    for _ in 0..is_plate_inst.len() {
        transforms.extend_from_slice(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
    }
    let edges = extract_feature_edges(&positions, &indices, &vertex_instance, &transforms);
    let wf = width as f32;
    let hf = height as f32;
    let light_dir = normalize3_f32([0.48, -0.58, 0.66]);

    let (cone_rgb, plate_rgb, edge_rgba) = match theme {
        ThemeMode::Dark => (
            [0.961_f32, 0.565, 0.095],
            [0.240_f32, 0.300, 0.390],
            [15_u8, 23, 42, 230],
        ),
        ThemeMode::Light => (
            [0.918_f32, 0.380, 0.055],
            [0.220_f32, 0.275, 0.360],
            [15_u8, 23, 42, 230],
        ),
    };

    for tri in indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let inst_idx = usize::try_from(vertex_instance[i0]).unwrap_or(0);
        let base_col = if is_plate_inst.get(inst_idx).copied().unwrap_or(false) {
            plate_rgb
        } else {
            cone_rgb
        };
        let p0 = [
            positions[i0 * 3],
            positions[i0 * 3 + 1],
            positions[i0 * 3 + 2],
        ];
        let p1 = [
            positions[i1 * 3],
            positions[i1 * 3 + 1],
            positions[i1 * 3 + 2],
        ];
        let p2 = [
            positions[i2 * 3],
            positions[i2 * 3 + 1],
            positions[i2 * 3 + 2],
        ];
        let nrm = [normals[i0 * 3], normals[i0 * 3 + 1], normals[i0 * 3 + 2]];

        let c0 = mul_mat4_vec4(vp, [p0[0], p0[1], p0[2], 1.0]);
        let c1 = mul_mat4_vec4(vp, [p1[0], p1[1], p1[2], 1.0]);
        let c2 = mul_mat4_vec4(vp, [p2[0], p2[1], p2[2], 1.0]);
        if c0[3] <= 1e-4 || c1[3] <= 1e-4 || c2[3] <= 1e-4 {
            continue;
        }
        let iw0 = 1.0 / c0[3];
        let iw1 = 1.0 / c1[3];
        let iw2 = 1.0 / c2[3];
        let s0 = [
            (c0[0] * iw0 * 0.5 + 0.5) * wf,
            (0.5 - c0[1] * iw0 * 0.5) * hf,
            c0[2] * iw0,
        ];
        let s1 = [
            (c1[0] * iw1 * 0.5 + 0.5) * wf,
            (0.5 - c1[1] * iw1 * 0.5) * hf,
            c1[2] * iw1,
        ];
        let s2 = [
            (c2[0] * iw2 * 0.5 + 0.5) * wf,
            (0.5 - c2[1] * iw2 * 0.5) * hf,
            c2[2] * iw2,
        ];
        let area2 = edge_fn(s0, s1, s2[0], s2[1]);
        if !area2.is_finite() || area2 <= 1e-3 {
            continue;
        }
        let inv_area2 = 1.0 / area2;
        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
        let max_x =
            (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(width - 1);
        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
        let max_y =
            (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize).min(height - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }
        let ndotl = dot3_f32(nrm, light_dir).max(0.0);
        let shade = 0.55 + 0.45 * ndotl;

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            let row_off = py * width;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                    continue;
                }
                let w_interp = b0 * iw0 + b1 * iw1 + b2 * iw2;
                if w_interp <= 1e-7 {
                    continue;
                }
                let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                if !(0.0..=1.0).contains(&z) {
                    continue;
                }
                let idx = row_off + px;
                if z >= depth_buf[idx] {
                    continue;
                }
                if section_enabled {
                    let pw0 = b0 * iw0 / w_interp;
                    let pw1 = b1 * iw1 / w_interp;
                    let pw2 = b2 * iw2 / w_interp;
                    let wp = [
                        p0[0] * pw0 + p1[0] * pw1 + p2[0] * pw2,
                        p0[1] * pw0 + p1[1] * pw1 + p2[1] * pw2,
                        p0[2] * pw0 + p1[2] * pw1 + p2[2] * pw2,
                    ];
                    if section_planes
                        .iter()
                        .any(|pl| pl[0] * wp[0] + pl[1] * wp[1] + pl[2] * wp[2] + pl[3] < 0.0)
                    {
                        continue;
                    }
                }
                depth_buf[idx] = z;
                let out_off = idx * 4;
                color_buf[out_off] = to_u8_channel(base_col[0] * shade);
                color_buf[out_off + 1] = to_u8_channel(base_col[1] * shade);
                color_buf[out_off + 2] = to_u8_channel(base_col[2] * shade);
                color_buf[out_off + 3] = 255;
            }
        }
    }

    for (a, b, _) in edges {
        draw_edge_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            a,
            b,
            edge_rgba,
            section_planes,
            section_enabled,
        );
    }
}

fn draw_authoring_ghost_solid(
    snap: &ViewportSnapshot,
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
) {
    if snap.active_tool == AuthoringTool::PlaceFamily {
        if let Some(ref fam_ghost) = snap.family_ghost {
            draw_family_ghost_solid(
                fam_ghost, snap.theme, color_buf, depth_buf, width, height, vp,
            );
        }
        return;
    }
    if !matches!(
        snap.active_tool,
        AuthoringTool::PlaceBeam | AuthoringTool::DrawWall
    ) {
        return;
    }
    let Some(start_f64) = snap.pending_start else {
        return;
    };
    let end_f64 = snap.preview_cursor.or(snap.last_snap_point).unwrap_or([
        start_f64[0] + 6.0,
        start_f64[1],
        start_f64[2],
    ]);
    let shift = snap.origin_shift_m;
    let s = [
        (start_f64[0] - shift[0]) as f32,
        (start_f64[1] - shift[1]) as f32,
        (start_f64[2] - shift[2]) as f32,
    ];
    let e = [
        (end_f64[0] - shift[0]) as f32,
        (end_f64[1] - shift[1]) as f32,
        (end_f64[2] - shift[2]) as f32,
    ];
    let dx = e[0] - s[0];
    let dy = e[1] - s[1];
    let len_xy = dx.hypot(dy);
    if !len_xy.is_finite() || len_xy < 0.05 {
        return;
    }

    let (half_w, z_bot_off, z_top_off) = match snap.active_tool {
        AuthoringTool::PlaceBeam => (0.15_f32, -0.55_f32, 0.0_f32),
        AuthoringTool::DrawWall => (0.125_f32, 0.0_f32, 3.38_f32),
        _ => return,
    };
    let px = -dy / len_xy * half_w;
    let py = dx / len_xy * half_w;

    let corners = [
        [s[0] - px, s[1] - py, s[2] + z_bot_off], // 0: start-right-bot
        [s[0] + px, s[1] + py, s[2] + z_bot_off], // 1: start-left-bot
        [e[0] + px, e[1] + py, e[2] + z_bot_off], // 2: end-left-bot
        [e[0] - px, e[1] - py, e[2] + z_bot_off], // 3: end-right-bot
        [s[0] - px, s[1] - py, s[2] + z_top_off], // 4: start-right-top
        [s[0] + px, s[1] + py, s[2] + z_top_off], // 5: start-left-top
        [e[0] + px, e[1] + py, e[2] + z_top_off], // 6: end-left-top
        [e[0] - px, e[1] - py, e[2] + z_top_off], // 7: end-right-top
    ];

    let quads: [([usize; 4], [f32; 3]); 6] = [
        ([4, 7, 6, 5], [0.0, 0.0, 1.0]),                 // top
        ([0, 1, 2, 3], [0.0, 0.0, -1.0]),                // bottom
        ([0, 3, 7, 4], normalize3_f32([dy, -dx, 0.0])),  // right side
        ([2, 1, 5, 6], normalize3_f32([-dy, dx, 0.0])),  // left side
        ([1, 0, 4, 5], normalize3_f32([-dx, -dy, 0.0])), // start cap
        ([3, 2, 6, 7], normalize3_f32([dx, dy, 0.0])),   // end cap
    ];

    let light_dir = normalize3_f32([0.48, -0.58, 0.66]);
    let wf = width as f32;
    let hf = height as f32;

    let mut proj = [[0.0_f32; 4]; 8];
    for (idx, p) in corners.iter().enumerate() {
        let c = mul_mat4_vec4(vp, [p[0], p[1], p[2], 1.0]);
        if c[3] <= 1e-4 {
            return;
        }
        let inv_w = 1.0 / c[3];
        proj[idx] = [
            (c[0] * inv_w * 0.5 + 0.5) * wf,
            (0.5 - c[1] * inv_w * 0.5) * hf,
            c[2] * inv_w,
            inv_w,
        ];
    }

    let ghost_base = match snap.theme {
        ThemeMode::Dark => [56.0_f32, 189.0, 248.0],
        ThemeMode::Light => [37.0_f32, 130.0, 246.0],
    };

    for (quad, nrm) in quads {
        let ndotl = dot3_f32(nrm, light_dir).max(0.0);
        let shade = 0.72 + 0.28 * ndotl;
        let col_rgb = [
            (ghost_base[0] * shade).min(255.0),
            (ghost_base[1] * shade).min(255.0),
            (ghost_base[2] * shade).min(255.0),
        ];

        for (i0, i1, i2) in [(quad[0], quad[1], quad[2]), (quad[0], quad[2], quad[3])] {
            let s0 = [proj[i0][0], proj[i0][1], proj[i0][2]];
            let s1 = [proj[i1][0], proj[i1][1], proj[i1][2]];
            let s2 = [proj[i2][0], proj[i2][1], proj[i2][2]];
            let area2 = edge_fn(s0, s1, s2[0], s2[1]);
            // Front-face culling prevents double-blending back faces of the translucent ghost solid.
            if !area2.is_finite() || area2 <= 1e-3 {
                continue;
            }
            let inv_area2 = 1.0 / area2;
            let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
            let max_x =
                (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(width - 1);
            let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
            let max_y = (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize)
                .min(height - 1);
            if min_x > max_x || min_y > max_y {
                continue;
            }

            for py_i in min_y..=max_y {
                let fy = py_i as f32 + 0.5;
                let row_off = py_i * width;
                for px_i in min_x..=max_x {
                    let fx = px_i as f32 + 0.5;
                    let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                    let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                    let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                    if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                        continue;
                    }
                    let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                    if !(0.0..=1.0).contains(&z) {
                        continue;
                    }
                    let idx = row_off + px_i;
                    // Active work-plane ghost stays visible through the thin host slab (`depth + 0.008`),
                    // while still softening slightly behind distant foreground columns/slabs.
                    let alpha = if z <= depth_buf[idx] + 0.008 {
                        0.46_f32
                    } else {
                        0.22_f32
                    };
                    let inv_a = 1.0 - alpha;
                    let out_off = idx * 4;
                    color_buf[out_off] =
                        (col_rgb[0] * alpha + f32::from(color_buf[out_off]) * inv_a) as u8;
                    color_buf[out_off + 1] =
                        (col_rgb[1] * alpha + f32::from(color_buf[out_off + 1]) * inv_a) as u8;
                    color_buf[out_off + 2] =
                        (col_rgb[2] * alpha + f32::from(color_buf[out_off + 2]) * inv_a) as u8;
                    color_buf[out_off + 3] = 255;
                }
            }
        }
    }

    let edge_rgba = match snap.theme {
        ThemeMode::Dark => [125_u8, 211, 252, 230],
        ThemeMode::Light => [29_u8, 78, 216, 225],
    };
    let box_edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    let no_planes = [[0.0_f32; 4]; 6];
    // Overlay edges with slight X-ray depth bias so the work-plane ghost outline remains crisp.
    let mut dummy_depth = vec![1.0_f32; width * height];
    for (idx, d) in dummy_depth.iter_mut().enumerate() {
        *d = (depth_buf[idx] + 0.008).min(1.0);
    }
    for (a, b) in box_edges {
        draw_edge_line_3d(
            color_buf,
            &dummy_depth,
            width,
            height,
            vp,
            corners[a],
            corners[b],
            edge_rgba,
            &no_planes,
            false,
        );
    }
}

/// Renders a translucent cyan 3D placement ghost of the active library family at the live cursor.
fn draw_family_ghost_solid(
    ghost: &FamilyPlacementGhost,
    theme: ThemeMode,
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
) {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut vertex_instance = Vec::new();
    let mut buffers = MeshBuffers {
        positions: &mut positions,
        normals: &mut normals,
        indices: &mut indices,
        vertex_instance: &mut vertex_instance,
    };

    let fid = ghost.family_id.as_str();
    let cat = ghost.category.as_str();
    let origin = ghost.origin;
    let dims = ghost.dimensions_m;
    if fid == "site-broadleaf-tree" {
        buffers.push_broadleaf_tree(origin, dims, 0, 0, 0, 0, 0, 0);
    } else if fid == "site-palm-tree" {
        buffers.push_palm_tree(origin, dims, 0, 0);
    } else if matches!(fid, "furn-plaza-bench" | "bench-concrete-plaza") {
        buffers.push_precast_concrete_bench(origin, dims, 0, 0, 0);
    } else if matches!(fid, "furn-timber-bench" | "bench-timber-slatted") {
        buffers.push_slatted_timber_bench(origin, dims, 0, 0);
    } else if fid == "ramp-accessible-1-12" || cat == "ramp" {
        buffers.push_sloped_ramp(origin, dims, 0);
    } else if fid == "railing-glass-balustrade" || cat == "railing" {
        buffers.push_glass_balustrade(origin, dims, 0, 0);
    } else if matches!(fid, "struct-pad-footing" | "struct-pile-cap") || cat == "foundation" {
        buffers.push_stepped_footing(origin, dims, 0);
    } else if fid.contains("gable") {
        buffers.push_gable_roof(origin, dims, 0, 0, 0);
    } else if cat == "stair" {
        buffers.push_stepped_stair(origin, dims, 0, 0);
    } else {
        buffers.push_box(origin, dims, 0);
    }

    if indices.is_empty() {
        return;
    }

    if ghost.rotation_rad.abs() > 1e-6 {
        let (s, c) = ghost.rotation_rad.sin_cos();
        let [ox, oy, _] = origin;
        for p in positions.as_chunks_mut::<3>().0 {
            let rx = p[0] - ox;
            let ry = p[1] - oy;
            p[0] = ox + rx * c - ry * s;
            p[1] = oy + rx * s + ry * c;
        }
        for n in normals.as_chunks_mut::<3>().0 {
            let nx = n[0];
            let ny = n[1];
            n[0] = nx * c - ny * s;
            n[1] = nx * s + ny * c;
        }
    }

    let identity = [
        1.0_f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let edges = extract_feature_edges(&positions, &indices, &vertex_instance, &identity);

    let wf = width as f32;
    let hf = height as f32;
    let light_dir = normalize3_f32([0.48, -0.58, 0.66]);
    let ghost_base = match theme {
        ThemeMode::Dark => [34.0_f32, 211.0, 238.0],
        ThemeMode::Light => [6.0_f32, 162.0, 212.0],
    };
    let mut ghost_front_depth = vec![1.0_f32; width * height];

    for tri in indices.as_chunks::<3>().0 {
        let (Ok(i0), Ok(i1), Ok(i2)) = (
            usize::try_from(tri[0]),
            usize::try_from(tri[1]),
            usize::try_from(tri[2]),
        ) else {
            continue;
        };
        let p0 = [
            positions[i0 * 3],
            positions[i0 * 3 + 1],
            positions[i0 * 3 + 2],
        ];
        let p1 = [
            positions[i1 * 3],
            positions[i1 * 3 + 1],
            positions[i1 * 3 + 2],
        ];
        let p2 = [
            positions[i2 * 3],
            positions[i2 * 3 + 1],
            positions[i2 * 3 + 2],
        ];
        let nrm = [normals[i0 * 3], normals[i0 * 3 + 1], normals[i0 * 3 + 2]];

        let c0 = mul_mat4_vec4(vp, [p0[0], p0[1], p0[2], 1.0]);
        let c1 = mul_mat4_vec4(vp, [p1[0], p1[1], p1[2], 1.0]);
        let c2 = mul_mat4_vec4(vp, [p2[0], p2[1], p2[2], 1.0]);
        if c0[3] <= 1e-4 || c1[3] <= 1e-4 || c2[3] <= 1e-4 {
            continue;
        }
        let iw0 = 1.0 / c0[3];
        let iw1 = 1.0 / c1[3];
        let iw2 = 1.0 / c2[3];
        let s0 = [
            (c0[0] * iw0 * 0.5 + 0.5) * wf,
            (0.5 - c0[1] * iw0 * 0.5) * hf,
            c0[2] * iw0,
        ];
        let s1 = [
            (c1[0] * iw1 * 0.5 + 0.5) * wf,
            (0.5 - c1[1] * iw1 * 0.5) * hf,
            c1[2] * iw1,
        ];
        let s2 = [
            (c2[0] * iw2 * 0.5 + 0.5) * wf,
            (0.5 - c2[1] * iw2 * 0.5) * hf,
            c2[2] * iw2,
        ];
        let area2 = edge_fn(s0, s1, s2[0], s2[1]);
        if !area2.is_finite() || area2 <= 1e-3 {
            continue;
        }
        let inv_area2 = 1.0 / area2;
        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
        let max_x =
            (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0) as usize).min(width - 1);
        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
        let max_y =
            (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0) as usize).min(height - 1);
        if min_x > max_x || min_y > max_y {
            continue;
        }
        let ndotl = dot3_f32(nrm, light_dir).max(0.0);
        let shade = 0.72 + 0.28 * ndotl;
        let col_rgb = [
            (ghost_base[0] * shade).min(255.0),
            (ghost_base[1] * shade).min(255.0),
            (ghost_base[2] * shade).min(255.0),
        ];

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            let row_off = py * width;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                if b0 < -1e-5 || b1 < -1e-5 || b2 < -1e-5 {
                    continue;
                }
                let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                if !(0.0..=1.0).contains(&z) {
                    continue;
                }
                let idx = row_off + px;
                if z >= ghost_front_depth[idx] {
                    continue;
                }
                ghost_front_depth[idx] = z;
                let alpha = if z <= depth_buf[idx] + 0.005 {
                    0.50_f32
                } else {
                    0.18_f32
                };
                let inv_a = 1.0 - alpha;
                let out_off = idx * 4;
                color_buf[out_off] =
                    (col_rgb[0] * alpha + f32::from(color_buf[out_off]) * inv_a) as u8;
                color_buf[out_off + 1] =
                    (col_rgb[1] * alpha + f32::from(color_buf[out_off + 1]) * inv_a) as u8;
                color_buf[out_off + 2] =
                    (col_rgb[2] * alpha + f32::from(color_buf[out_off + 2]) * inv_a) as u8;
                color_buf[out_off + 3] = 255;
            }
        }
    }

    let edge_rgba = match theme {
        ThemeMode::Dark => [165_u8, 243, 252, 240],
        ThemeMode::Light => [3_u8, 105, 161, 235],
    };
    let no_planes = [[0.0_f32; 4]; 6];
    let mut edge_depth = vec![1.0_f32; width * height];
    for (idx, d) in edge_depth.iter_mut().enumerate() {
        *d = (depth_buf[idx] + 0.005).min(1.0);
    }
    for (a, b, _) in edges {
        draw_edge_line_3d(
            color_buf,
            &edge_depth,
            width,
            height,
            vp,
            a,
            b,
            edge_rgba,
            &no_planes,
            false,
        );
    }
}

#[cfg(test)]
fn draw_floor_grid(
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    theme: ThemeMode,
    show_x_axis: bool,
) {
    draw_floor_grid_at_z(
        color_buf,
        depth_buf,
        width,
        height,
        vp,
        theme,
        show_x_axis,
        0.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_floor_grid_at_z(
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    theme: ThemeMode,
    show_x_axis: bool,
    grid_z: f32,
) {
    let (minor_col, major_col, x_axis_col, y_axis_col) = match theme {
        ThemeMode::Dark => (
            [30_u8, 41, 59, 92],   // subtle faded minor grid
            [51_u8, 65, 85, 148],  // subtle major grid (6 m bays)
            [239_u8, 68, 68, 220], // crisp red X axis intersecting at 1A (0,0,0)
            [34_u8, 197, 94, 220], // crisp green Y axis intersecting at 1A (0,0,0)
        ),
        ThemeMode::Light => (
            [186_u8, 198, 214, 96],  // subtle faded minor grid
            [148_u8, 163, 184, 156], // subtle major grid
            [220_u8, 38, 38, 215],   // crisp red X axis intersecting at 1A (0,0,0)
            [22_u8, 163, 74, 215],   // crisp green Y axis intersecting at 1A (0,0,0)
        ),
    };

    let min_coord = -12_i32;
    let max_coord = 28_i32;

    for i in min_coord..=max_coord {
        if i == 0 {
            continue;
        }
        let f = i as f32;
        let col = if i % 6 == 0 { major_col } else { minor_col };
        draw_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            [f, min_coord as f32, grid_z],
            [f, max_coord as f32, grid_z],
            col,
            false,
        );
        draw_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            [min_coord as f32, f, grid_z],
            [max_coord as f32, f, grid_z],
            col,
            false,
        );
    }

    // Draw X=0 (Green Y axis) and optionally Y=0 (Red X axis; replaced with neutral major grid in
    // MEP mode so it never visually competes with the crimson FIRE-R wet riser).
    if show_x_axis {
        draw_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            [min_coord as f32, 0.0, grid_z + 0.001],
            [max_coord as f32, 0.0, grid_z + 0.001],
            x_axis_col,
            true,
        );
    } else {
        draw_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            [min_coord as f32, 0.0, grid_z],
            [max_coord as f32, 0.0, grid_z],
            major_col,
            false,
        );
    }
    draw_line_3d(
        color_buf,
        depth_buf,
        width,
        height,
        vp,
        [0.0, min_coord as f32, grid_z + 0.001],
        [0.0, max_coord as f32, grid_z + 0.001],
        y_axis_col,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_line_3d(
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    a: [f32; 3],
    b: [f32; 3],
    rgba: [u8; 4],
    thick: bool,
) {
    let mut c0 = mul_mat4_vec4(vp, [a[0], a[1], a[2], 1.0]);
    let mut c1 = mul_mat4_vec4(vp, [b[0], b[1], b[2], 1.0]);

    // Near-plane clip (`z >= 0` and `w > 1e-4`).
    let in0 = c0[2] >= 0.0 && c0[3] > 1e-4;
    let in1 = c1[2] >= 0.0 && c1[3] > 1e-4;
    if !in0 && !in1 {
        return;
    }
    if in0 != in1 {
        let denom = c0[2] - c1[2];
        let t = if denom.abs() > 1e-6 {
            (c0[2] / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let clipped = [
            c0[0] + (c1[0] - c0[0]) * t,
            c0[1] + (c1[1] - c0[1]) * t,
            c0[2] + (c1[2] - c0[2]) * t,
            c0[3] + (c1[3] - c0[3]) * t,
        ];
        if !in0 {
            c0 = clipped;
        } else {
            c1 = clipped;
        }
    }
    if c0[3] <= 1e-4 || c1[3] <= 1e-4 {
        return;
    }

    let wf = width as f32;
    let hf = height as f32;
    let x0 = (c0[0] / c0[3] * 0.5 + 0.5) * wf;
    let y0 = (0.5 - c0[1] / c0[3] * 0.5) * hf;
    let z0 = c0[2] / c0[3];

    let x1 = (c1[0] / c1[3] * 0.5 + 0.5) * wf;
    let y1 = (0.5 - c1[1] / c1[3] * 0.5) * hf;
    let z1 = c1[2] / c1[3];

    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil();
    if !steps.is_finite() || steps < 1.0 || steps > 16_384.0 {
        return;
    }
    let step_count = steps as usize;
    let inv_steps = 1.0 / steps;
    let alpha = f32::from(rgba[3]) / 255.0;
    let inv_alpha = 1.0 - alpha;

    for s in 0..=step_count {
        let t = s as f32 * inv_steps;
        let x = x0 + dx * t;
        let y = y0 + dy * t;
        if x < 0.0 || y < 0.0 || x >= wf || y >= hf {
            continue;
        }
        let z = z0 + (z1 - z0) * t;
        if !(0.0..=1.0).contains(&z) {
            continue;
        }
        let px = x as usize;
        let py = y as usize;
        if px >= width || py >= height {
            continue;
        }
        let idx = py * width + px;
        if z + 1.5e-4 < depth_buf[idx] {
            let out_off = idx * 4;
            color_buf[out_off] =
                (f32::from(rgba[0]) * alpha + f32::from(color_buf[out_off]) * inv_alpha) as u8;
            color_buf[out_off + 1] =
                (f32::from(rgba[1]) * alpha + f32::from(color_buf[out_off + 1]) * inv_alpha) as u8;
            color_buf[out_off + 2] =
                (f32::from(rgba[2]) * alpha + f32::from(color_buf[out_off + 2]) * inv_alpha) as u8;
            color_buf[out_off + 3] = 255;
            if thick && py + 1 < height {
                let idx2 = (py + 1) * width + px;
                if z + 1.5e-4 < depth_buf[idx2] {
                    let out_off2 = idx2 * 4;
                    color_buf[out_off2] = (f32::from(rgba[0]) * alpha
                        + f32::from(color_buf[out_off2]) * inv_alpha)
                        as u8;
                    color_buf[out_off2 + 1] = (f32::from(rgba[1]) * alpha
                        + f32::from(color_buf[out_off2 + 1]) * inv_alpha)
                        as u8;
                    color_buf[out_off2 + 2] = (f32::from(rgba[2]) * alpha
                        + f32::from(color_buf[out_off2 + 2]) * inv_alpha)
                        as u8;
                    color_buf[out_off2 + 3] = 255;
                }
            }
        }
    }
}

/// Projected 2D grip descriptor for an active `+X`, `+Y`, or `+Z` section-box face handle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedSectionHandle {
    /// Axis index (`0` = `+X`, `1` = `+Y`, `2` = `+Z`).
    pub axis: usize,
    /// `aecr-view` face index (`FACE_MAX_X`, `FACE_MAX_Y`, or `FACE_MAX_Z`).
    pub face: usize,
    /// Short axis tag (`"+X"`, `"+Y"`, `"+Z"`).
    pub label: &'static str,
    /// World-space 3D shaft origin `[x, y, z]` anchored on the cut face in meters.
    pub face_anchor: [f64; 3],
    /// World-space 3D handle anchor `[x, y, z]` offset `1.4 m` outside `face_anchor` in meters.
    pub world_pos: [f64; 3],
    /// Projected 2D viewport X coordinate in pixels.
    pub screen_x: f64,
    /// Projected 2D viewport Y coordinate in pixels.
    pub screen_y: f64,
    /// Unit screen-space drag vector X along `+axis`.
    pub axis_ux: f64,
    /// Unit screen-space drag vector Y along `+axis`.
    pub axis_uy: f64,
    /// Projected screen pixels per world meter along `+axis`.
    pub px_per_meter: f64,
}

fn project_world_f64(vp: &[[f64; 4]; 4], vp_w: f64, vp_h: f64, p: [f64; 3]) -> Option<(f64, f64)> {
    let cx = vp[0][0] * p[0] + vp[1][0] * p[1] + vp[2][0] * p[2] + vp[3][0];
    let cy = vp[0][1] * p[0] + vp[1][1] * p[1] + vp[2][1] * p[2] + vp[3][1];
    let cw = vp[0][3] * p[0] + vp[1][3] * p[1] + vp[2][3] * p[2] + vp[3][3];
    if !cw.is_finite() || cw <= 1e-5 {
        return None;
    }
    let sx = (cx / cw * 0.5 + 0.5) * vp_w;
    let sy = (0.5 - cy / cw * 0.5) * vp_h;
    (sx.is_finite() && sy.is_finite()).then_some((sx, sy))
}

/// Projects active collaborator [`PresenceFrame`] 3D world cursors (in millimeters) through
/// `camera` into screen-space [`PeerCursorPin`] overlays.
#[must_use]
pub fn project_peer_cursors(
    camera: &OrbitCamera,
    presences: &BTreeMap<ActorId, PresenceFrame>,
    vp_w: f64,
    vp_h: f64,
) -> Vec<PeerCursorPin> {
    if presences.is_empty() || vp_w <= 0.0 || vp_h <= 0.0 {
        return Vec::new();
    }
    let aspect = vp_w / vp_h.max(1.0);
    let Ok(vp) = camera.view_proj_f64(aspect) else {
        return Vec::new();
    };
    let mut pins = Vec::with_capacity(presences.len());
    for frame in presences.values() {
        let world_m = [
            frame.cursor_world_mm[0] as f64 * 0.001,
            frame.cursor_world_mm[1] as f64 * 0.001,
            frame.cursor_world_mm[2] as f64 * 0.001,
        ];
        let (x_px, y_px, visible) = match project_world_f64(&vp, vp_w, vp_h, world_m) {
            Some((sx, sy)) => {
                let in_bounds = sx >= 0.0 && sx <= vp_w && sy >= 0.0 && sy <= vp_h;
                (sx, sy, in_bounds)
            }
            None => (0.0, 0.0, false),
        };
        pins.push(PeerCursorPin {
            actor_id: frame.actor_id.clone(),
            display_name: frame.display_name.clone(),
            color_rgba: frame.color_rgba,
            x_px,
            y_px,
            visible,
        });
    }
    pins
}

/// Outward normal offset (meters) placing section drag grips cleanly outside cut faces.
const SECTION_HANDLE_OUTWARD_OFFSET_M: f64 = 1.4;

/// Projects the three interactive `+X`, `+Y`, `+Z` section-box face handles into viewport pixels.
#[must_use]
pub fn project_section_handles(
    camera: &OrbitCamera,
    section_box: &SectionBox,
    vp_w: f64,
    vp_h: f64,
) -> Vec<ProjectedSectionHandle> {
    let aspect = vp_w / vp_h.max(1.0);
    let Ok(vp) = camera.view_proj_f64(aspect) else {
        return Vec::new();
    };
    let fwd = camera.forward();
    let to_eye = [-fwd[0], -fwd[1], -fwd[2]];
    let mid = [
        0.5 * (section_box.min[0] + section_box.max[0]),
        0.5 * (section_box.min[1] + section_box.max[1]),
        0.5 * (section_box.min[2] + section_box.max[2]),
    ];
    let defs = [
        (0_usize, FACE_MAX_X, "+X"),
        (1_usize, FACE_MAX_Y, "+Y"),
        (2_usize, FACE_MAX_Z, "+Z"),
    ];
    let mut out = Vec::with_capacity(3);
    for (axis, face, label) in defs {
        if !section_box.active[face] {
            continue;
        }
        let mut face_anchor = mid;
        face_anchor[axis] = section_box.max[axis];
        if axis == 2 {
            // Anchor +Z on an outer perimeter top corner so the vertical handle rises cleanly
            // into open sky outside the cut frame instead of floating over interior beams.
            face_anchor[0] = section_box.min[0];
            face_anchor[1] = section_box.max[1];
        } else if to_eye[axis] < 0.0 {
            // When a vertical cut face (+X/+Y) faces away from the camera, anchor on its visible
            // top/bottom rim so the outward arrow clears the cut beam and never floats mid-room.
            face_anchor[2] = if to_eye[2] >= 0.0 {
                section_box.max[2]
            } else {
                section_box.min[2]
            };
        }
        let mut world_pos = face_anchor;
        world_pos[axis] += SECTION_HANDLE_OUTWARD_OFFSET_M;
        let mut tip = world_pos;
        tip[axis] += 1.0;

        let Some((sx, sy)) = project_world_f64(&vp, vp_w, vp_h, world_pos) else {
            continue;
        };
        let Some((tx, ty)) = project_world_f64(&vp, vp_w, vp_h, tip) else {
            continue;
        };
        let dx = tx - sx;
        let dy = ty - sy;
        let px_per_meter = dx.hypot(dy);
        if !px_per_meter.is_finite() || px_per_meter < 1e-3 {
            continue;
        }
        out.push(ProjectedSectionHandle {
            axis,
            face,
            label,
            face_anchor,
            world_pos,
            screen_x: sx,
            screen_y: sy,
            axis_ux: dx / px_per_meter,
            axis_uy: dy / px_per_meter,
            px_per_meter,
        });
    }
    out
}

/// Returns the closest `+X`, `+Y`, or `+Z` section handle within `max_dist_px` of `(x_px, y_px)`.
#[must_use]
pub fn hit_test_section_handle(
    camera: &OrbitCamera,
    section_box: &SectionBox,
    vp_w: f64,
    vp_h: f64,
    x_px: f64,
    y_px: f64,
    max_dist_px: f64,
) -> Option<ProjectedSectionHandle> {
    let mut best: Option<(f64, ProjectedSectionHandle)> = None;
    for handle in project_section_handles(camera, section_box, vp_w, vp_h) {
        let dist = (handle.screen_x - x_px).hypot(handle.screen_y - y_px);
        if dist <= max_dist_px && best.is_none_or(|(d, _)| dist < d) {
            best = Some((dist, handle));
        }
    }
    best.map(|(_, h)| h)
}

fn load_world_vertex_pos(
    vert_idx: usize,
    positions: &[f32],
    vertex_instance: &[i32],
    instance_transforms: &[f32],
    fea_field: &FeaDisplacementField,
    analysis_overlay: bool,
) -> Option<([f32; 3], usize)> {
    let p_off = vert_idx.checked_mul(3)?;
    let local_pos = [
        *positions.get(p_off)?,
        *positions.get(p_off + 1)?,
        *positions.get(p_off + 2)?,
    ];
    let inst_idx = usize::try_from(*vertex_instance.get(vert_idx)?).ok()?;
    let mat_off = inst_idx.checked_mul(16)?;
    let m = instance_transforms.get(mat_off..mat_off + 16)?;
    let wx = m[0] * local_pos[0] + m[4] * local_pos[1] + m[8] * local_pos[2] + m[12];
    let wy = m[1] * local_pos[0] + m[5] * local_pos[1] + m[9] * local_pos[2] + m[13];
    let wz = m[2] * local_pos[0] + m[6] * local_pos[1] + m[10] * local_pos[2] + m[14];
    let ww = m[3] * local_pos[0] + m[7] * local_pos[1] + m[11] * local_pos[2] + m[15];
    let inv_w = if ww.abs() > 1e-6 { 1.0 / ww } else { 1.0 };
    let mut world_pos = [wx * inv_w, wy * inv_w, wz * inv_w];
    if analysis_overlay {
        let deform = fea_field.deformed_offset_m(world_pos, inst_idx);
        world_pos[0] += deform[0];
        world_pos[1] += deform[1];
        world_pos[2] += deform[2];
    }
    Some((world_pos, inst_idx))
}

fn clip_segment_other_planes(
    mut a: [f32; 3],
    mut b: [f32; 3],
    planes: &[[f32; 4]; 6],
    skip_face: usize,
) -> Option<([f32; 3], [f32; 3])> {
    for (p_idx, plane) in planes.iter().enumerate() {
        if p_idx == skip_face {
            continue;
        }
        let da = plane[0] * a[0] + plane[1] * a[1] + plane[2] * a[2] + plane[3] + 1.0e-4;
        let db = plane[0] * b[0] + plane[1] * b[1] + plane[2] * b[2] + plane[3] + 1.0e-4;
        if da < 0.0 && db < 0.0 {
            return None;
        }
        if (da < 0.0) != (db < 0.0) {
            let denom = da - db;
            let t = if denom.abs() > 1e-6 {
                (da / denom).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let mid = [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ];
            if da < 0.0 {
                a = mid;
            } else {
                b = mid;
            }
        }
    }
    Some((a, b))
}

fn point_in_segments_even_odd(u: f32, v: f32, segs: &[([f32; 2], [f32; 2])]) -> bool {
    let mut inside = false;
    for &(a, b) in segs {
        let cond = (a[1] > v) != (b[1] > v);
        if cond {
            let x_int = a[0] + (v - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if u < x_int {
                inside = !inside;
            }
        }
    }
    inside
}

/// Renders solid architectural red/amber poché cut caps (with 45° diagonal hatch) and bright
/// perimeter cut-edge outlines across all solids sliced by active section planes.
fn draw_section_cut_caps_and_edges(
    scene: &CachedCpuScene,
    snap: &ViewportSnapshot,
    ctx: &RasterContext<'_>,
    instance_states: &[i32],
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
) {
    let cut_outline_rgba = match ctx.theme {
        ThemeMode::Dark => [249_u8, 115, 22, 255],
        ThemeMode::Light => [220_u8, 38, 38, 255],
    };
    let (poche_base, poche_hatch) = match ctx.theme {
        ThemeMode::Dark => ([0.820_f32, 0.240, 0.160], [0.960_f32, 0.480, 0.180]),
        ThemeMode::Light => ([0.860_f32, 0.220, 0.145], [0.640_f32, 0.125, 0.095]),
    };

    let no_planes = [[0.0_f32; 4]; 6];
    let wf = ctx.width as f32;
    let hf = ctx.height as f32;

    let shift = scene.origin_shift_m;
    for face_idx in 0..6 {
        if !snap.section_box.active[face_idx] {
            continue;
        }
        let axis = face_idx / 2;
        let is_max = !face_idx.is_multiple_of(2);
        let cut_val = if is_max {
            snap.section_box.max[axis] - shift[axis]
        } else {
            snap.section_box.min[axis] - shift[axis]
        } as f32;
        let (u_axis, v_axis) = match axis {
            0 => (1_usize, 2_usize),
            1 => (0_usize, 2_usize),
            _ => (0_usize, 1_usize),
        };
        let mut cut_nrm = [0.0_f32; 3];
        cut_nrm[axis] = if is_max { 1.0 } else { -1.0 };

        let mut face_center = [
            (0.5 * (snap.section_box.min[0] + snap.section_box.max[0]) - shift[0]) as f32,
            (0.5 * (snap.section_box.min[1] + snap.section_box.max[1]) - shift[1]) as f32,
            (0.5 * (snap.section_box.min[2] + snap.section_box.max[2]) - shift[2]) as f32,
        ];
        face_center[axis] = cut_val;
        let cap_faces_camera = dot3_f32(
            [
                ctx.eye[0] - face_center[0],
                ctx.eye[1] - face_center[1],
                ctx.eye[2] - face_center[2],
            ],
            cut_nrm,
        ) > 0.0;

        type CutSegment = ([f32; 3], [f32; 3]);
        let mut per_inst_segs: BTreeMap<usize, Vec<CutSegment>> = BTreeMap::new();

        for tri in scene.indices.as_chunks::<3>().0 {
            let (Ok(i0), Ok(i1), Ok(i2)) = (
                usize::try_from(tri[0]),
                usize::try_from(tri[1]),
                usize::try_from(tri[2]),
            ) else {
                continue;
            };
            let Some((p0, inst_idx)) = load_world_vertex_pos(
                i0,
                &scene.positions,
                &scene.vertex_instance,
                &scene.instance_transforms,
                ctx.fea_field,
                ctx.analysis_overlay,
            ) else {
                continue;
            };
            let raw_inst_state = instance_states.get(inst_idx).copied().unwrap_or(0);
            if is_hidden_flag(raw_inst_state) {
                continue;
            }
            let inst_state = ((raw_inst_state as u32) & !INSTANCE_FLAG_HIDDEN) as i32;
            if inst_state == OverlayState::Added as i32
                && ctx.render_mode != RenderMode::DiffOverlay
            {
                continue;
            }
            let Some((p1, _)) = load_world_vertex_pos(
                i1,
                &scene.positions,
                &scene.vertex_instance,
                &scene.instance_transforms,
                ctx.fea_field,
                ctx.analysis_overlay,
            ) else {
                continue;
            };
            let Some((p2, _)) = load_world_vertex_pos(
                i2,
                &scene.positions,
                &scene.vertex_instance,
                &scene.instance_transforms,
                ctx.fea_field,
                ctx.analysis_overlay,
            ) else {
                continue;
            };

            let d_raw = [
                if is_max {
                    cut_val - p0[axis]
                } else {
                    p0[axis] - cut_val
                },
                if is_max {
                    cut_val - p1[axis]
                } else {
                    p1[axis] - cut_val
                },
                if is_max {
                    cut_val - p2[axis]
                } else {
                    p2[axis] - cut_val
                },
            ];
            let min_d = d_raw[0].min(d_raw[1]).min(d_raw[2]);
            let max_d = d_raw[0].max(d_raw[1]).max(d_raw[2]);
            if min_d >= -1.0e-4 || max_d <= 1.0e-4 {
                continue;
            }

            let pts = [p0, p1, p2];
            let d = [d_raw[0] + 1.0e-5, d_raw[1] + 1.0e-5, d_raw[2] + 1.0e-5];
            let mut crossings = [[0.0_f32; 3]; 2];
            let mut count = 0_usize;
            for (ea, eb) in [(0_usize, 1_usize), (1, 2), (2, 0)] {
                if (d[ea] < 0.0) != (d[eb] < 0.0) && count < 2 {
                    let denom = d[ea] - d[eb];
                    let t = if denom.abs() > 1.0e-7 {
                        (d[ea] / denom).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    let mut hit = [
                        pts[ea][0] + (pts[eb][0] - pts[ea][0]) * t,
                        pts[ea][1] + (pts[eb][1] - pts[ea][1]) * t,
                        pts[ea][2] + (pts[eb][2] - pts[ea][2]) * t,
                    ];
                    hit[axis] = cut_val;
                    crossings[count] = hit;
                    count += 1;
                }
            }
            if count == 2 {
                let seg_len = (crossings[1][0] - crossings[0][0])
                    .hypot(crossings[1][1] - crossings[0][1])
                    .hypot(crossings[1][2] - crossings[0][2]);
                if seg_len > 1.0e-5 {
                    per_inst_segs
                        .entry(inst_idx)
                        .or_default()
                        .push((crossings[0], crossings[1]));
                }
            }
        }

        for segs in per_inst_segs.values() {
            if segs.len() < 3 {
                continue;
            }

            if cap_faces_camera {
                let mut u_min = f32::INFINITY;
                let mut u_max = f32::NEG_INFINITY;
                let mut v_min = f32::INFINITY;
                let mut v_max = f32::NEG_INFINITY;
                let mut segs_2d = Vec::with_capacity(segs.len());
                for &(pa, pb) in segs {
                    let ua = pa[u_axis];
                    let va = pa[v_axis];
                    let ub = pb[u_axis];
                    let vb = pb[v_axis];
                    u_min = u_min.min(ua).min(ub);
                    u_max = u_max.max(ua).max(ub);
                    v_min = v_min.min(va).min(vb);
                    v_max = v_max.max(va).max(vb);
                    segs_2d.push(([ua, va], [ub, vb]));
                }
                if snap.section_box.active[2 * u_axis] {
                    u_min = u_min.max((snap.section_box.min[u_axis] - shift[u_axis]) as f32);
                }
                if snap.section_box.active[2 * u_axis + 1] {
                    u_max = u_max.min((snap.section_box.max[u_axis] - shift[u_axis]) as f32);
                }
                if snap.section_box.active[2 * v_axis] {
                    v_min = v_min.max((snap.section_box.min[v_axis] - shift[v_axis]) as f32);
                }
                if snap.section_box.active[2 * v_axis + 1] {
                    v_max = v_max.min((snap.section_box.max[v_axis] - shift[v_axis]) as f32);
                }

                if u_max > u_min + 1.0e-4 && v_max > v_min + 1.0e-4 {
                    let make_pt = |u: f32, v: f32| -> [f32; 3] {
                        let mut p = [0.0_f32; 3];
                        p[axis] = cut_val;
                        p[u_axis] = u;
                        p[v_axis] = v;
                        p
                    };
                    let quad = [
                        make_pt(u_min, v_min),
                        make_pt(u_max, v_min),
                        make_pt(u_max, v_max),
                        make_pt(u_min, v_max),
                    ];
                    let tris = [(quad[0], quad[1], quad[2]), (quad[0], quad[2], quad[3])];
                    for (tp0, tp1, tp2) in tris {
                        let c0 = mul_mat4_vec4(&ctx.vp, [tp0[0], tp0[1], tp0[2], 1.0]);
                        let c1 = mul_mat4_vec4(&ctx.vp, [tp1[0], tp1[1], tp1[2], 1.0]);
                        let c2 = mul_mat4_vec4(&ctx.vp, [tp2[0], tp2[1], tp2[2], 1.0]);
                        if c0[3] <= 1.0e-4 || c1[3] <= 1.0e-4 || c2[3] <= 1.0e-4 {
                            continue;
                        }
                        let iw0 = 1.0 / c0[3];
                        let iw1 = 1.0 / c1[3];
                        let iw2 = 1.0 / c2[3];
                        let s0 = [
                            (c0[0] * iw0 * 0.5 + 0.5) * wf,
                            (0.5 - c0[1] * iw0 * 0.5) * hf,
                            c0[2] * iw0,
                        ];
                        let s1 = [
                            (c1[0] * iw1 * 0.5 + 0.5) * wf,
                            (0.5 - c1[1] * iw1 * 0.5) * hf,
                            c1[2] * iw1,
                        ];
                        let s2 = [
                            (c2[0] * iw2 * 0.5 + 0.5) * wf,
                            (0.5 - c2[1] * iw2 * 0.5) * hf,
                            c2[2] * iw2,
                        ];
                        let area2 = edge_fn(s0, s1, s2[0], s2[1]);
                        if !area2.is_finite() || area2.abs() < 1.0e-3 {
                            continue;
                        }
                        let inv_area2 = 1.0 / area2;
                        let min_x = s0[0].min(s1[0]).min(s2[0]).floor().max(0.0) as usize;
                        let max_x = (s0[0].max(s1[0]).max(s2[0]).ceil().min(wf - 1.0).max(0.0)
                            as usize)
                            .min(ctx.width - 1);
                        let min_y = s0[1].min(s1[1]).min(s2[1]).floor().max(0.0) as usize;
                        let max_y = (s0[1].max(s1[1]).max(s2[1]).ceil().min(hf - 1.0).max(0.0)
                            as usize)
                            .min(ctx.height - 1);
                        if min_x > max_x || min_y > max_y {
                            continue;
                        }
                        for py in min_y..=max_y {
                            let fy = py as f32 + 0.5;
                            let row_off = py * ctx.width;
                            for px in min_x..=max_x {
                                let fx = px as f32 + 0.5;
                                let b0 = edge_fn(s1, s2, fx, fy) * inv_area2;
                                let b1 = edge_fn(s2, s0, fx, fy) * inv_area2;
                                let b2 = edge_fn(s0, s1, fx, fy) * inv_area2;
                                if b0 < -1.0e-5 || b1 < -1.0e-5 || b2 < -1.0e-5 {
                                    continue;
                                }
                                let w_interp = b0 * iw0 + b1 * iw1 + b2 * iw2;
                                if w_interp <= 1.0e-7 {
                                    continue;
                                }
                                let z = b0 * s0[2] + b1 * s1[2] + b2 * s2[2];
                                if !(0.0..=1.0).contains(&z) {
                                    continue;
                                }
                                let idx = row_off + px;
                                if z >= depth_buf[idx] {
                                    continue;
                                }
                                let pw0 = b0 * iw0 / w_interp;
                                let pw1 = b1 * iw1 / w_interp;
                                let pw2 = b2 * iw2 / w_interp;
                                let wp = [
                                    tp0[0] * pw0 + tp1[0] * pw1 + tp2[0] * pw2,
                                    tp0[1] * pw0 + tp1[1] * pw1 + tp2[1] * pw2,
                                    tp0[2] * pw0 + tp1[2] * pw1 + tp2[2] * pw2,
                                ];
                                let clipped_other =
                                    ctx.section_planes.iter().enumerate().any(|(pi, pl)| {
                                        pi != face_idx
                                            && pl[0] * wp[0] + pl[1] * wp[1] + pl[2] * wp[2] + pl[3]
                                                < -1.0e-4
                                    });
                                if clipped_other {
                                    continue;
                                }
                                let u = wp[u_axis];
                                let v = wp[v_axis];
                                if !point_in_segments_even_odd(u, v, &segs_2d) {
                                    continue;
                                }
                                depth_buf[idx] = z;
                                let hatch_line = ((u + v) * 8.5).rem_euclid(1.0) < 0.24;
                                let col = if hatch_line { poche_hatch } else { poche_base };
                                let out_off = idx * 4;
                                color_buf[out_off] = to_u8_channel(col[0]);
                                color_buf[out_off + 1] = to_u8_channel(col[1]);
                                color_buf[out_off + 2] = to_u8_channel(col[2]);
                                color_buf[out_off + 3] = 255;
                            }
                        }
                    }
                }
            }

            for &(pa, pb) in segs {
                if let Some((ca, cb)) =
                    clip_segment_other_planes(pa, pb, &ctx.section_planes, face_idx)
                {
                    draw_edge_line_3d_styled(
                        color_buf,
                        depth_buf,
                        ctx.width,
                        ctx.height,
                        &ctx.vp,
                        ca,
                        cb,
                        cut_outline_rgba,
                        &no_planes,
                        false,
                        true,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_gizmo_line_3d(
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    a: [f32; 3],
    b: [f32; 3],
    front_rgba: [u8; 4],
    back_rgba: [u8; 4],
    thick: bool,
) {
    let mut c0 = mul_mat4_vec4(vp, [a[0], a[1], a[2], 1.0]);
    let mut c1 = mul_mat4_vec4(vp, [b[0], b[1], b[2], 1.0]);
    let in0 = c0[2] >= 0.0 && c0[3] > 1e-4;
    let in1 = c1[2] >= 0.0 && c1[3] > 1e-4;
    if !in0 && !in1 {
        return;
    }
    if in0 != in1 {
        let denom = c0[2] - c1[2];
        let t = if denom.abs() > 1e-6 {
            (c0[2] / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let clipped = [
            c0[0] + (c1[0] - c0[0]) * t,
            c0[1] + (c1[1] - c0[1]) * t,
            c0[2] + (c1[2] - c0[2]) * t,
            c0[3] + (c1[3] - c0[3]) * t,
        ];
        if !in0 {
            c0 = clipped;
        } else {
            c1 = clipped;
        }
    }
    if c0[3] <= 1e-4 || c1[3] <= 1e-4 {
        return;
    }

    let wf = width as f32;
    let hf = height as f32;
    let x0 = (c0[0] / c0[3] * 0.5 + 0.5) * wf;
    let y0 = (0.5 - c0[1] / c0[3] * 0.5) * hf;
    let z0 = c0[2] / c0[3];
    let x1 = (c1[0] / c1[3] * 0.5 + 0.5) * wf;
    let y1 = (0.5 - c1[1] / c1[3] * 0.5) * hf;
    let z1 = c1[2] / c1[3];

    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil();
    if !steps.is_finite() || steps < 1.0 || steps > 16_384.0 {
        return;
    }
    let step_count = steps as usize;
    let inv_steps = 1.0 / steps;
    let depth_bias = 0.0025_f32;

    for s in 0..=step_count {
        let t = s as f32 * inv_steps;
        let x = x0 + dx * t;
        let y = y0 + dy * t;
        if x < 0.0 || y < 0.0 || x >= wf || y >= hf {
            continue;
        }
        let z = z0 + (z1 - z0) * t;
        if !(0.0..=1.0).contains(&z) {
            continue;
        }
        let px = x as usize;
        let py = y as usize;
        if px >= width || py >= height {
            continue;
        }
        let idx = py * width + px;
        let is_front = z <= depth_buf[idx] + depth_bias;
        let rgba = if is_front { front_rgba } else { back_rgba };
        let alpha = f32::from(rgba[3]) / 255.0;
        let inv_alpha = 1.0 - alpha;
        let out_off = idx * 4;
        color_buf[out_off] =
            (f32::from(rgba[0]) * alpha + f32::from(color_buf[out_off]) * inv_alpha) as u8;
        color_buf[out_off + 1] =
            (f32::from(rgba[1]) * alpha + f32::from(color_buf[out_off + 1]) * inv_alpha) as u8;
        color_buf[out_off + 2] =
            (f32::from(rgba[2]) * alpha + f32::from(color_buf[out_off + 2]) * inv_alpha) as u8;
        color_buf[out_off + 3] = 255;

        if thick && is_front {
            let neighbor = if dx.abs() >= dy.abs() && py + 1 < height {
                Some((py + 1) * width + px)
            } else if dy.abs() > dx.abs() && px + 1 < width {
                Some(py * width + px + 1)
            } else {
                None
            };
            if let Some(n_idx) = neighbor {
                let n_off = n_idx * 4;
                color_buf[n_off] =
                    (f32::from(rgba[0]) * alpha + f32::from(color_buf[n_off]) * inv_alpha) as u8;
                color_buf[n_off + 1] = (f32::from(rgba[1]) * alpha
                    + f32::from(color_buf[n_off + 1]) * inv_alpha)
                    as u8;
                color_buf[n_off + 2] = (f32::from(rgba[2]) * alpha
                    + f32::from(color_buf[n_off + 2]) * inv_alpha)
                    as u8;
                color_buf[n_off + 3] = 255;
            }
        }
    }
}

fn draw_diamond_grip_2d(
    color_buf: &mut [u8],
    width: usize,
    height: usize,
    cx: f32,
    cy: f32,
    fill_rgba: [u8; 4],
    border_rgba: [u8; 4],
) {
    let radius = 7.5_f32;
    let min_x = (cx - radius - 1.0).floor().max(0.0) as usize;
    let max_x = ((cx + radius + 1.0).ceil().min(width as f32 - 1.0).max(0.0) as usize)
        .min(width.saturating_sub(1));
    let min_y = (cy - radius - 1.0).floor().max(0.0) as usize;
    let max_y = ((cy + radius + 1.0).ceil().min(height as f32 - 1.0).max(0.0) as usize)
        .min(height.saturating_sub(1));
    if min_x > max_x || min_y > max_y {
        return;
    }

    for py in min_y..=max_y {
        let dy = (py as f32 + 0.5 - cy).abs();
        for px in min_x..=max_x {
            let dx = (px as f32 + 0.5 - cx).abs();
            let manhattan = dx + dy;
            if manhattan > radius {
                continue;
            }
            let col = if manhattan > radius - 1.8 {
                border_rgba
            } else if manhattan < 2.2 {
                [255, 255, 255, 255]
            } else {
                fill_rgba
            };
            let out_off = (py * width + px) * 4;
            color_buf[out_off] = col[0];
            color_buf[out_off + 1] = col[1];
            color_buf[out_off + 2] = col[2];
            color_buf[out_off + 3] = 255;
        }
    }
}

/// Renders the cyan/amber 3D section-box bounding frame, corner brackets, and interactive
/// `+X`, `+Y`, `+Z` face drag handles around the active cut volume.
fn draw_section_box_gizmo(
    snap: &ViewportSnapshot,
    vp: &[[f32; 4]; 4],
    color_buf: &mut [u8],
    depth_buf: &[f32],
    width: usize,
    height: usize,
) {
    let shift = snap.origin_shift_m;
    let mn = [
        (snap.section_box.min[0] - shift[0]) as f32,
        (snap.section_box.min[1] - shift[1]) as f32,
        (snap.section_box.min[2] - shift[2]) as f32,
    ];
    let mx = [
        (snap.section_box.max[0] - shift[0]) as f32,
        (snap.section_box.max[1] - shift[1]) as f32,
        (snap.section_box.max[2] - shift[2]) as f32,
    ];
    let corners = [
        [mn[0], mn[1], mn[2]],
        [mx[0], mn[1], mn[2]],
        [mx[0], mx[1], mn[2]],
        [mn[0], mx[1], mn[2]],
        [mn[0], mn[1], mx[2]],
        [mx[0], mn[1], mx[2]],
        [mx[0], mx[1], mx[2]],
        [mn[0], mx[1], mx[2]],
    ];
    let box_edges = [
        (0_usize, 1_usize),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];

    let (cyan_front, cyan_back, amber_front, amber_back, grip_border) = match snap.theme {
        ThemeMode::Dark => (
            [34_u8, 211, 238, 240],
            [34_u8, 211, 238, 72],
            [251_u8, 191, 36, 248],
            [251_u8, 191, 36, 110],
            [15_u8, 23, 42, 255],
        ),
        ThemeMode::Light => (
            [2_u8, 132, 199, 240],
            [2_u8, 132, 199, 78],
            [217_u8, 119, 6, 248],
            [217_u8, 119, 6, 120],
            [248_u8, 250, 252, 255],
        ),
    };

    for (a, b) in box_edges {
        draw_gizmo_line_3d(
            color_buf, depth_buf, width, height, vp, corners[a], corners[b], cyan_front, cyan_back,
            true,
        );
    }

    // Crisp amber corner L-brackets at each corner of the active section box.
    let tick = 0.65_f32
        .min((mx[0] - mn[0]) * 0.25)
        .min((mx[1] - mn[1]) * 0.25)
        .min((mx[2] - mn[2]) * 0.25)
        .max(0.15);
    for (c_idx, &c) in corners.iter().enumerate() {
        let sx = if c_idx % 4 == 0 || c_idx % 4 == 3 {
            1.0
        } else {
            -1.0
        };
        let sy = if c_idx % 4 < 2 { 1.0 } else { -1.0 };
        let sz = if c_idx < 4 { 1.0 } else { -1.0 };
        for end in [
            [c[0] + sx * tick, c[1], c[2]],
            [c[0], c[1] + sy * tick, c[2]],
            [c[0], c[1], c[2] + sz * tick],
        ] {
            draw_gizmo_line_3d(
                color_buf,
                depth_buf,
                width,
                height,
                vp,
                c,
                end,
                amber_front,
                amber_back,
                true,
            );
        }
    }

    // Interactive +X, +Y, +Z face drag handles (1.4 m outward cyan/amber shaft + arrowhead + grip).
    for handle in
        project_section_handles(&snap.camera, &snap.section_box, width as f64, height as f64)
    {
        let anchor = [
            (handle.face_anchor[0] - shift[0]) as f32,
            (handle.face_anchor[1] - shift[1]) as f32,
            (handle.face_anchor[2] - shift[2]) as f32,
        ];
        let mut tip_f64 = handle.world_pos;
        tip_f64[handle.axis] += 0.90;
        let tip = [
            (tip_f64[0] - shift[0]) as f32,
            (tip_f64[1] - shift[1]) as f32,
            (tip_f64[2] - shift[2]) as f32,
        ];
        draw_gizmo_line_3d(
            color_buf, depth_buf, width, height, vp, anchor, tip, cyan_front, cyan_front, true,
        );
        draw_gizmo_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            anchor,
            tip,
            amber_front,
            amber_front,
            false,
        );

        // Bold filled screen-space directional arrowhead at the projected shaft tip.
        let aspect_f64 = (width as f64) / (height.max(1) as f64);
        let tip_2d = snap
            .camera
            .view_proj_f64(aspect_f64)
            .ok()
            .and_then(|vp64| project_world_f64(&vp64, width as f64, height as f64, tip_f64));
        if let Some((tx64, ty64)) = tip_2d {
            let tx = tx64 as f32;
            let ty = ty64 as f32;
            let ux = handle.axis_ux as f32;
            let uy = handle.axis_uy as f32;
            let len = ux.hypot(uy);
            if len > 1.0e-3 {
                let dx = ux / len;
                let dy = uy / len;
                let px = -dy;
                let py = dx;
                let head_len = 11.5_f32;
                let half_w = 5.5_f32;
                let base_x = tx - dx * head_len;
                let base_y = ty - dy * head_len;
                let tri = [
                    [tx + dx * 2.0, ty + dy * 2.0],
                    [base_x + px * half_w, base_y + py * half_w],
                    [base_x - px * half_w, base_y - py * half_w],
                ];
                let min_x = tri[0][0].min(tri[1][0]).min(tri[2][0]).floor().max(0.0) as usize;
                let max_x = tri[0][0]
                    .max(tri[1][0])
                    .max(tri[2][0])
                    .ceil()
                    .min((width.saturating_sub(1)) as f32) as usize;
                let min_y = tri[0][1].min(tri[1][1]).min(tri[2][1]).floor().max(0.0) as usize;
                let max_y = tri[0][1]
                    .max(tri[1][1])
                    .max(tri[2][1])
                    .ceil()
                    .min((height.saturating_sub(1)) as f32) as usize;
                let edge_fn = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
                    (c[0] - a[0]) * (b[1] - a[1]) - (c[1] - a[1]) * (b[0] - a[0])
                };
                let area = edge_fn(tri[0], tri[1], tri[2]);
                if area.abs() > 1.0e-3 {
                    let sign = area.signum();
                    for py_i in min_y..=max_y {
                        for px_i in min_x..=max_x {
                            let pt = [px_i as f32 + 0.5, py_i as f32 + 0.5];
                            let w0 = edge_fn(tri[1], tri[2], pt) * sign;
                            let w1 = edge_fn(tri[2], tri[0], pt) * sign;
                            let w2 = edge_fn(tri[0], tri[1], pt) * sign;
                            if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                                let idx = (py_i * width + px_i) * 4;
                                if idx + 3 < color_buf.len() {
                                    color_buf[idx] = amber_front[0];
                                    color_buf[idx + 1] = amber_front[1];
                                    color_buf[idx + 2] = amber_front[2];
                                    color_buf[idx + 3] = 255;
                                }
                            }
                        }
                    }
                }
            }
        }

        draw_diamond_grip_2d(
            color_buf,
            width,
            height,
            handle.screen_x as f32,
            handle.screen_y as f32,
            amber_front,
            grip_border,
        );
    }
}

/// Renders the 5 color-coded building thermal envelope surfaces (`North`, `South`, `East`,
/// `West`, `Roof`) with glazing/spandrel architectural articulation over the structural frame.
fn draw_thermal_envelope_3d(ctx: &RasterContext<'_>, color_buf: &mut [u8], depth_buf: &mut [f32]) {
    let Ok(report) = meridian_thermal_envelope() else {
        return;
    };

    let mut ordered: Vec<_> = report.surfaces.iter().collect();
    ordered.sort_by(|a, b| {
        let dist_sq = |o: [f64; 3], s: [f64; 3]| {
            let cx = (o[0] + s[0] * 0.5) as f32;
            let cy = (o[1] + s[1] * 0.5) as f32;
            let cz = (o[2] + s[2] * 0.5) as f32;
            let dx = cx - ctx.eye[0];
            let dy = cy - ctx.eye[1];
            let dz = cz - ctx.eye[2];
            dx * dx + dy * dy + dz * dz
        };
        dist_sq(b.origin, b.size).total_cmp(&dist_sq(a.origin, a.size))
    });

    let mullion_rgba = match ctx.theme {
        ThemeMode::Dark => [15_u8, 23, 42, 165],
        ThemeMode::Light => [30_u8, 41, 59, 155],
    };
    let peak_rgba = match ctx.theme {
        ThemeMode::Dark => [254_u8, 215, 170, 235],
        ThemeMode::Light => [185_u8, 28, 28, 235],
    };

    for surf in ordered {
        let base_col = thermal_heat_gain_color(surf.heat_gain_w_m2, ctx.theme);
        let glass_col = mix3(base_col, [1.0, 1.0, 0.98], 0.08);
        let spandrel_col = scale3(base_col, 0.92);
        let o = surf.origin.map(|v| v as f32);
        let s = surf.size.map(|v| v as f32);

        match surf.orientation {
            ThermalOrientation::Roof => {
                let z = o[2] + s[2] * 0.5;
                let x0 = o[0];
                let x1 = o[0] + s[0];
                let y0 = o[1];
                let y1 = o[1] + s[1];
                let sk_x0 = 3.6_f32;
                let sk_x1 = 14.4_f32;
                let sk_y0 = 5.0_f32;
                let sk_y1 = 7.0_f32;
                let nrm = [0.0_f32, 0.0, 1.0];

                let roof_bands = [
                    ([x0, y0], [x1, sk_y0], spandrel_col, 0.60_f32),
                    ([x0, sk_y1], [x1, y1], spandrel_col, 0.60_f32),
                    ([x0, sk_y0], [sk_x0, sk_y1], spandrel_col, 0.60_f32),
                    ([sk_x1, sk_y0], [x1, sk_y1], spandrel_col, 0.60_f32),
                    ([sk_x0, sk_y0], [sk_x1, sk_y1], glass_col, 0.44_f32),
                ];
                for (a_xy, b_xy, col, alpha) in roof_bands {
                    let p0 = [a_xy[0], a_xy[1], z];
                    let p1 = [b_xy[0], a_xy[1], z];
                    let p2 = [b_xy[0], b_xy[1], z];
                    let p3 = [a_xy[0], b_xy[1], z];
                    for tri in [[p0, p1, p2], [p0, p2, p3]] {
                        rasterize_world_tri_shaded_alpha(
                            ctx,
                            tri,
                            nrm,
                            0.10,
                            18.0,
                            alpha,
                            0.62,
                            |_| col,
                            color_buf,
                            depth_buf,
                        );
                    }
                }
                for (pa, pb) in [
                    ([sk_x0, sk_y0, z], [sk_x1, sk_y0, z]),
                    ([sk_x1, sk_y0, z], [sk_x1, sk_y1, z]),
                    ([sk_x1, sk_y1, z], [sk_x0, sk_y1, z]),
                    ([sk_x0, sk_y1, z], [sk_x0, sk_y0, z]),
                ] {
                    draw_edge_line_3d(
                        color_buf,
                        depth_buf,
                        ctx.width,
                        ctx.height,
                        &ctx.vp,
                        pa,
                        pb,
                        mullion_rgba,
                        &ctx.section_planes,
                        ctx.section_enabled,
                    );
                }
            }
            ThermalOrientation::North | ThermalOrientation::South => {
                let y = o[1] + s[1] * 0.5;
                let x0 = o[0];
                let x1 = o[0] + s[0];
                let nrm = if surf.orientation == ThermalOrientation::North {
                    [0.0_f32, 1.0, 0.0]
                } else {
                    [0.0_f32, -1.0, 0.0]
                };
                let wwr = surf.opening_ratio as f32;
                let storey_h = 3.6_f32;
                for storey in 0..3 {
                    let zb = o[2] + storey as f32 * storey_h;
                    let sill = zb + storey_h * (1.0 - wwr) * 0.72;
                    let head = sill + storey_h * wwr;
                    let zt = zb + storey_h;
                    for (z_lo, z_hi, col, alpha) in [
                        (zb, sill, spandrel_col, 0.66_f32),
                        (sill, head, glass_col, 0.52_f32),
                        (head, zt, spandrel_col, 0.66_f32),
                    ] {
                        let p0 = [x0, y, z_lo];
                        let p1 = [x1, y, z_lo];
                        let p2 = [x1, y, z_hi];
                        let p3 = [x0, y, z_hi];
                        for tri in [[p0, p1, p2], [p0, p2, p3]] {
                            rasterize_world_tri_shaded_alpha(
                                ctx,
                                tri,
                                nrm,
                                0.12,
                                20.0,
                                alpha,
                                0.62,
                                |_| col,
                                color_buf,
                                depth_buf,
                            );
                        }
                    }
                    draw_edge_line_3d(
                        color_buf,
                        depth_buf,
                        ctx.width,
                        ctx.height,
                        &ctx.vp,
                        [x0, y, zt],
                        [x1, y, zt],
                        mullion_rgba,
                        &ctx.section_planes,
                        ctx.section_enabled,
                    );
                }
                for step in 0..=6 {
                    let xm = x0 + (x1 - x0) * (step as f32 / 6.0);
                    draw_edge_line_3d(
                        color_buf,
                        depth_buf,
                        ctx.width,
                        ctx.height,
                        &ctx.vp,
                        [xm, y, o[2]],
                        [xm, y, o[2] + s[2]],
                        mullion_rgba,
                        &ctx.section_planes,
                        ctx.section_enabled,
                    );
                }
            }
            ThermalOrientation::East | ThermalOrientation::West => {
                let x = o[0] + s[0] * 0.5;
                let y0 = o[1];
                let y1 = o[1] + s[1];
                let nrm = if surf.orientation == ThermalOrientation::East {
                    [1.0_f32, 0.0, 0.0]
                } else {
                    [-1.0_f32, 0.0, 0.0]
                };
                let wwr = surf.opening_ratio as f32;
                let storey_h = 3.6_f32;
                for storey in 0..3 {
                    let zb = o[2] + storey as f32 * storey_h;
                    let sill = zb + storey_h * (1.0 - wwr) * 0.72;
                    let head = sill + storey_h * wwr;
                    let zt = zb + storey_h;
                    for (z_lo, z_hi, col, alpha) in [
                        (zb, sill, spandrel_col, 0.68_f32),
                        (sill, head, glass_col, 0.54_f32),
                        (head, zt, spandrel_col, 0.68_f32),
                    ] {
                        let p0 = [x, y0, z_lo];
                        let p1 = [x, y1, z_lo];
                        let p2 = [x, y1, z_hi];
                        let p3 = [x, y0, z_hi];
                        for tri in [[p0, p1, p2], [p0, p2, p3]] {
                            rasterize_world_tri_shaded_alpha(
                                ctx,
                                tri,
                                nrm,
                                0.12,
                                22.0,
                                alpha,
                                0.62,
                                |_| col,
                                color_buf,
                                depth_buf,
                            );
                        }
                    }
                    draw_edge_line_3d(
                        color_buf,
                        depth_buf,
                        ctx.width,
                        ctx.height,
                        &ctx.vp,
                        [x, y0, zt],
                        [x, y1, zt],
                        mullion_rgba,
                        &ctx.section_planes,
                        ctx.section_enabled,
                    );
                }
                for step in 0..=4 {
                    let ym = y0 + (y1 - y0) * (step as f32 / 4.0);
                    draw_edge_line_3d(
                        color_buf,
                        depth_buf,
                        ctx.width,
                        ctx.height,
                        &ctx.vp,
                        [x, ym, o[2]],
                        [x, ym, o[2] + s[2]],
                        mullion_rgba,
                        &ctx.section_planes,
                        ctx.section_enabled,
                    );
                }
                if surf.is_peak {
                    let z0 = o[2];
                    let z1 = o[2] + s[2];
                    for (pa, pb) in [
                        ([x, y0, z0], [x, y1, z0]),
                        ([x, y1, z0], [x, y1, z1]),
                        ([x, y1, z1], [x, y0, z1]),
                        ([x, y0, z1], [x, y0, z0]),
                    ] {
                        draw_edge_line_3d_styled(
                            color_buf,
                            depth_buf,
                            ctx.width,
                            ctx.height,
                            &ctx.vp,
                            pa,
                            pb,
                            peak_rgba,
                            &ctx.section_planes,
                            ctx.section_enabled,
                            true,
                        );
                    }
                }
            }
        }
    }
}

#[inline]
fn edge_fn(a: [f32; 3], b: [f32; 3], px: f32, py: f32) -> f32 {
    (px - a[0]) * (b[1] - a[1]) - (py - a[1]) * (b[0] - a[0])
}

#[inline]
fn mul_mat4_vec4(m: &[[f32; 4]; 4], v: [f32; 4]) -> [f32; 4] {
    [
        m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2] + m[3][0] * v[3],
        m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2] + m[3][1] * v[3],
        m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2] + m[3][2] * v[3],
        m[0][3] * v[0] + m[1][3] * v[1] + m[2][3] * v[2] + m[3][3] * v[3],
    ]
}

#[inline]
fn dot3_f32(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3_f32(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize3_f32(v: [f32; 3]) -> [f32; 3] {
    let len = dot3_f32(v, v).sqrt();
    if len > 1e-6 && len.is_finite() {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

#[inline]
fn scale3(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let s = 1.0 - t;
    [
        a[0] * s + b[0] * t,
        a[1] * s + b[1] * t,
        a[2] * s + b[2] * t,
    ]
}

#[inline]
fn to_u8_channel(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{AecrViewportWidget, ViewportSnapshot, new_shared_bridge, render_cpu_rgba8};
    use crate::error::AppError;
    use crate::state::{AppState, AppearanceProfile, AppearanceRule, ThemeMode};

    #[test]
    fn cpu_rasterizer_renders_shaded_non_uniform_bim_frame_in_dark_and_light()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let snap_dark = ViewportSnapshot::from_state(&state);
        let dark_bytes = render_cpu_rgba8(&snap_dark, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("cpu render returned None".to_owned()))?;
        assert_eq!(dark_bytes.len(), 320 * 200 * 4);

        let dark_colors: HashSet<[u8; 4]> = dark_bytes.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            dark_colors.len() > 25,
            "expected rich shaded BIM pixels, got only {} distinct colors",
            dark_colors.len()
        );

        state.set_theme(ThemeMode::Light);
        let snap_light = ViewportSnapshot::from_state(&state);
        let light_bytes = render_cpu_rgba8(&snap_light, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("light cpu render returned None".to_owned()))?;
        assert_ne!(dark_bytes, light_bytes);

        let bridge = new_shared_bridge(&state);
        let mut widget = AecrViewportWidget::new(bridge);
        let blob1 = widget.render_cpu_frame(&snap_light, 160, 100);
        let blob2 = widget.render_cpu_frame(&snap_light, 160, 100);
        assert!(blob1.is_some());
        assert!(blob2.is_some());
        assert_eq!(widget.cpu_tessellation_count(), 1);
        Ok(())
    }

    #[test]
    fn headless_cpu_widget_caches_tessellation_across_orbit_and_selection() -> Result<(), AppError>
    {
        use aecr_pig::NodeId;

        use crate::screenshots::{ScreenshotSpec, render_shot_rgba8};
        use crate::state::StudioView;

        let mut state = AppState::with_demo_scene()?;
        let bridge = new_shared_bridge(&state);
        let mut widget = AecrViewportWidget::new(bridge.clone());

        // Initial CPU render tessellates once.
        let snap0 = ViewportSnapshot::from_state(&state);
        let blob0 = widget.render_cpu_frame(&snap0, 160, 100);
        assert!(blob0.is_some());
        assert_eq!(widget.cpu_tessellation_count(), 1);

        // Orbit + selection must NOT re-tessellate geometry.
        state.orbit_by(30.0, -10.0)?;
        state.select_node(Some(NodeId(2)));
        super::sync_bridge(&bridge, &state);
        let snap = ViewportSnapshot::from_state(&state);
        let orbited_blob = widget.render_cpu_frame(&snap, 160, 100);
        assert!(orbited_blob.is_some());
        assert_eq!(widget.cpu_tessellation_count(), 1);

        // Adding a wall bumps geometry_revision and triggers exactly one re-tessellation.
        let _ = state.create_wall("Cache Test Wall", [0.0, 2.0], [4.0, 2.0], 3.0, 0.2)?;
        super::sync_bridge(&bridge, &state);
        let snap_after_wall = ViewportSnapshot::from_state(&state);
        let wall_blob = widget.render_cpu_frame(&snap_after_wall, 160, 100);
        assert!(wall_blob.is_some());
        assert_eq!(widget.cpu_tessellation_count(), 2);

        // End-to-end headless paint via VelloCpuImageRenderer (renderer_specific_context == None).
        let rgba = render_shot_rgba8(&ScreenshotSpec::new(
            "headless-viewport-paint",
            StudioView::Model3D,
            ThemeMode::Dark,
            320,
            200,
        ))?;
        assert_eq!(rgba.len(), 320 * 200 * 4);
        Ok(())
    }

    #[test]
    fn custom_json_family_tessellation_generates_rich_3d_geometry() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;

        let baseline_snap = ViewportSnapshot::from_state(&state);
        let baseline_scene = super::CachedCpuScene::build(&baseline_snap)
            .ok_or_else(|| AppError::InvalidInput("baseline scene build failed".to_owned()))?;
        let base_tris = baseline_scene.indices.len() / 3;
        let base_insts = baseline_scene.instance_nodes.len();

        let families = [
            ("site-broadleaf-tree", "medium-6m", [2.0, -5.8, 0.0]),
            ("site-palm-tree", "6m-trunk", [7.0, -5.8, 0.0]),
            ("ramp-accessible-1-12", "1500-single", [15.0, -4.0, 0.0]),
            (
                "railing-glass-balustrade",
                "1100-balcony",
                [3.0, -1.0, 3.82],
            ),
            ("struct-pad-footing", "2000x2000", [6.0, 6.0, -0.55]),
        ];
        for (fam_id, type_id, pt) in families {
            state.select_library_family(fam_id, type_id);
            let _ = state.handle_viewport_world_click(pt)?;
        }

        let snap = ViewportSnapshot::from_state(&state);
        let scene = super::CachedCpuScene::build(&snap)
            .ok_or_else(|| AppError::InvalidInput("family scene build failed".to_owned()))?;
        let new_tris = scene.indices.len() / 3;
        // 5 families: broadleaf(6 parts) + palm(2 parts) + ramp(1) + balustrade(2 parts) + footing(1) = 12 parts.
        assert_eq!(scene.instance_nodes.len(), base_insts + 12);
        assert_eq!(
            scene.instance_color_overrides.len(),
            scene.instance_nodes.len()
        );
        assert!(
            new_tris > base_tris + 150,
            "expected rich faceted 3D family meshes, added only {} tris",
            new_tris - base_tris
        );

        let rgba = render_cpu_rgba8(&snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("family cpu render returned None".to_owned()))?;
        assert_eq!(rgba.len(), 320 * 200 * 4);
        Ok(())
    }

    #[test]
    fn concrete_bench_stair_and_gable_roof_tessellate_with_distinct_materials()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;

        state.select_library_family("furn-plaza-bench", "2200-backless");
        let _ = state.handle_viewport_world_click([8.2, -3.2, 0.0])?;
        let concrete_id = state
            .primary_selected()
            .ok_or_else(|| AppError::InvalidInput("missing concrete bench id".to_owned()))?;

        state.select_library_family("furn-timber-bench", "1800-park");
        let _ = state.handle_viewport_world_click([3.0, -3.2, 0.0])?;
        let timber_id = state
            .primary_selected()
            .ok_or_else(|| AppError::InvalidInput("missing timber bench id".to_owned()))?;

        state.select_library_family("stair-straight-rc", "1200-commercial");
        let _ = state.handle_viewport_world_click([14.2, -5.87, 0.0])?;
        let stair_id = state
            .primary_selected()
            .ok_or_else(|| AppError::InvalidInput("missing stair id".to_owned()))?;

        state.select_library_family("roof-gable-pitched", "25deg-metal");
        let _ = state.handle_viewport_world_click([3.0, 2.0, 11.02])?;
        let roof_id = state
            .primary_selected()
            .ok_or_else(|| AppError::InvalidInput("missing roof id".to_owned()))?;

        let snap = ViewportSnapshot::from_state(&state);
        let scene = super::CachedCpuScene::build(&snap)
            .ok_or_else(|| AppError::InvalidInput("scene build failed".to_owned()))?;

        let colors_for = |target| -> Vec<Option<[f32; 3]>> {
            scene
                .instance_nodes
                .iter()
                .zip(scene.instance_color_overrides.iter())
                .filter(|&(nid, _)| *nid == target)
                .map(|(_, c)| *c)
                .collect()
        };

        let conc_cols = colors_for(concrete_id);
        assert_eq!(conc_cols.len(), 3);
        assert!(conc_cols.contains(&Some([0.740, 0.760, 0.780])));
        assert!(!conc_cols.contains(&Some([0.740, 0.485, 0.240])));

        let timb_cols = colors_for(timber_id);
        assert_eq!(timb_cols.len(), 2);
        assert!(timb_cols.contains(&Some([0.740, 0.485, 0.240])));

        assert_eq!(colors_for(stair_id).len(), 2);
        assert_eq!(colors_for(roof_id).len(), 3);
        Ok(())
    }

    #[test]
    fn rebar_cage_mode_generates_steel_bars_for_beam_and_column() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let base_snap = ViewportSnapshot::from_state(&state);
        let base_rgba = render_cpu_rgba8(&base_snap, 320, 200).ok_or_else(|| {
            AppError::InvalidInput("baseline cpu render returned None".to_owned())
        })?;

        let b201 = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Beam B-201")
            .cloned()
            .ok_or_else(|| AppError::InvalidInput("missing Beam B-201".to_owned()))?;
        let c101 = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Column C-101")
            .cloned()
            .ok_or_else(|| AppError::InvalidInput("missing Column C-101".to_owned()))?;

        let beam_sched = super::build_member_rebar_schedule(&b201)?.ok_or_else(|| {
            AppError::InvalidInput("missing Beam B-201 rebar schedule".to_owned())
        })?;
        beam_sched.cage.validate_invariants()?;
        assert_eq!(beam_sched.cover_mm, 40);
        assert_eq!(beam_sched.grade_label, "B500B");
        assert!(beam_sched.total_mass_kg > 150.0);
        assert!(beam_sched.marks.len() >= 5);
        assert!(
            beam_sched
                .marks
                .iter()
                .all(|m| m.cutting_length_mm <= 12_000)
        );
        assert!(
            beam_sched
                .marks
                .iter()
                .any(|m| m.bar_mark == "01" && m.role == "Top")
        );
        assert!(beam_sched.marks.iter().any(|m| m.role == "Bottom"));
        assert!(
            beam_sched
                .marks
                .iter()
                .any(|m| m.role == "Links" && m.shape_code == "51")
        );
        assert!(
            beam_sched
                .cage
                .bars
                .iter()
                .any(|b| b.shape_code == "51" && b.points().len() > 8),
            "expected closed Shape51 stirrup polylines with 135-deg seismic hooks"
        );

        let col_sched = super::build_member_rebar_schedule(&c101)?.ok_or_else(|| {
            AppError::InvalidInput("missing Column C-101 rebar schedule".to_owned())
        })?;
        col_sched.cage.validate_invariants()?;
        assert_eq!(col_sched.cover_mm, 40);
        assert!(col_sched.bar_count > 16);

        state.select_node(Some(b201.id));
        state.toggle_show_rebar_cages();
        assert!(state.show_rebar_cages);

        let rebar_snap = ViewportSnapshot::from_state(&state);
        assert!(rebar_snap.show_rebar_cages);
        let scene = super::CachedCpuScene::build(&rebar_snap)
            .ok_or_else(|| AppError::InvalidInput("rebar scene build failed".to_owned()))?;
        assert!(scene.rebar_cages.iter().any(|c| c.node_id == b201.id));
        assert!(scene.rebar_cages.iter().any(|c| c.node_id == c101.id));

        let rebar_rgba = render_cpu_rgba8(&rebar_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("rebar cpu render returned None".to_owned()))?;
        assert_ne!(base_rgba, rebar_rgba);
        Ok(())
    }

    #[test]
    fn place_family_ghost_and_fea_support_symbols_affect_rendered_pixels() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let _ = state.fit_view();
        let baseline_snap = ViewportSnapshot::from_state(&state);
        let baseline_rgba = render_cpu_rgba8(&baseline_snap, 320, 200).ok_or_else(|| {
            AppError::InvalidInput("baseline cpu render returned None".to_owned())
        })?;

        // 1. PlaceFamily ghost at plaza coordinates renders translucent cyan preview.
        state.select_library_family("furn-plaza-bench", "2200-backless");
        state.authoring.preview_cursor = Some([4.5, -2.8, 0.0]);
        let ghost_snap = ViewportSnapshot::from_state(&state);
        assert!(ghost_snap.family_ghost.is_some());
        let ghost_rgba = render_cpu_rgba8(&ghost_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("ghost cpu render returned None".to_owned()))?;
        assert_ne!(baseline_rgba, ghost_rgba);

        // 2. Analysis overlay mode renders FEA deflection contours and L01 support symbols.
        state.cancel_authoring_tool();
        state.set_analysis_overlay(true);
        let fea_snap = ViewportSnapshot::from_state(&state);
        let fea_rgba = render_cpu_rgba8(&fea_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("fea cpu render returned None".to_owned()))?;
        assert_ne!(baseline_rgba, fea_rgba);

        // 3. MEP Systems overlay is mutually exclusive and renders ducts/pipes with X-ray frame.
        state.set_show_mep_systems(true);
        assert!(state.show_mep_systems);
        assert!(!state.analysis_overlay);
        assert!(!state.show_rebar_cages);
        assert!(!state.show_civil_site);
        let mep_snap = ViewportSnapshot::from_state(&state);
        assert!(mep_snap.show_mep_systems);
        let mep_rgba = render_cpu_rgba8(&mep_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("mep cpu render returned None".to_owned()))?;
        assert_ne!(baseline_rgba, mep_rgba);
        assert_ne!(fea_rgba, mep_rgba);

        // 4. Civil Site overlay is mutually exclusive and renders TIN terrain, road, and OSD pond.
        state.set_show_civil_site(true);
        assert!(state.show_civil_site);
        assert!(!state.show_mep_systems);
        assert!(!state.show_electrical);
        assert!(!state.analysis_overlay);
        assert!(!state.show_rebar_cages);
        let civil_snap = ViewportSnapshot::from_state(&state);
        assert!(civil_snap.show_civil_site);
        let civil_rgba = render_cpu_rgba8(&civil_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("civil cpu render returned None".to_owned()))?;
        assert_ne!(baseline_rgba, civil_rgba);
        assert_ne!(mep_rgba, civil_rgba);

        // 5. Electrical 3D overlay is mutually exclusive and renders switchgear, busbar, trays, and LEDs.
        state.set_show_electrical(true);
        assert!(state.show_electrical);
        assert!(!state.show_civil_site);
        assert!(!state.show_mep_systems);
        assert!(!state.analysis_overlay);
        assert!(!state.show_rebar_cages);
        let elec_snap = ViewportSnapshot::from_state(&state);
        assert!(elec_snap.show_electrical);
        let elec_rgba = render_cpu_rgba8(&elec_snap, 320, 200).ok_or_else(|| {
            AppError::InvalidInput("electrical cpu render returned None".to_owned())
        })?;
        assert_ne!(baseline_rgba, elec_rgba);
        assert_ne!(mep_rgba, elec_rgba);
        assert_ne!(civil_rgba, elec_rgba);
        Ok(())
    }

    #[test]
    fn mep_omits_red_x_axis_and_rebar_uses_dashed_selection_outline() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let aspect = 320.0_f64 / 200.0_f64;
        let vp_f64 = state.camera.view_proj_f64(aspect)?;
        let vp: [[f32; 4]; 4] = [
            vp_f64[0].map(|v| v as f32),
            vp_f64[1].map(|v| v as f32),
            vp_f64[2].map(|v| v as f32),
            vp_f64[3].map(|v| v as f32),
        ];

        let mut with_x = vec![13_u8; 320 * 200 * 4];
        let mut depth_a = vec![1.0_f32; 320 * 200];
        super::draw_floor_grid(
            &mut with_x,
            &mut depth_a,
            320,
            200,
            &vp,
            ThemeMode::Dark,
            true,
        );
        let red_with_x = with_x
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 180 && px[1] < 80 && px[2] < 80)
            .count();
        assert!(
            red_with_x > 0,
            "expected red X-axis pixels when show_x_axis = true"
        );

        let mut without_x = vec![13_u8; 320 * 200 * 4];
        let mut depth_b = vec![1.0_f32; 320 * 200];
        super::draw_floor_grid(
            &mut without_x,
            &mut depth_b,
            320,
            200,
            &vp,
            ThemeMode::Dark,
            false,
        );
        let red_without_x = without_x
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 180 && px[1] < 80 && px[2] < 80)
            .count();
        assert_eq!(
            red_without_x, 0,
            "expected zero red X-axis pixels in MEP mode"
        );

        let b201_id = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Beam B-201")
            .map(|n| n.id)
            .ok_or_else(|| AppError::InvalidInput("missing Beam B-201".to_owned()))?;
        state.set_show_rebar_cages(true);
        state.select_node(None);
        let unsel_rgba = render_cpu_rgba8(&ViewportSnapshot::from_state(&state), 320, 200)
            .ok_or_else(|| AppError::InvalidInput("unselected rebar render failed".to_owned()))?;
        state.select_node(Some(b201_id));
        let sel_rgba = render_cpu_rgba8(&ViewportSnapshot::from_state(&state), 320, 200)
            .ok_or_else(|| AppError::InvalidInput("selected rebar render failed".to_owned()))?;

        let bright_white = |buf: &[u8]| -> usize {
            buf.as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] == 248 && px[1] == 250 && px[2] == 252)
                .count()
        };
        assert!(
            bright_white(&sel_rgba) > bright_white(&unsel_rgba) + 20,
            "expected dashed #f8fafc selection core outline pixels on selected Beam B-201 in rebar mode"
        );
        Ok(())
    }

    #[test]
    fn section_box_gizmo_projection_and_cut_capping_modify_pixels() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let uncut_snap = ViewportSnapshot::from_state(&state);
        let uncut_rgba = render_cpu_rgba8(&uncut_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("uncut cpu render returned None".to_owned()))?;

        state.toggle_section_box();
        state.set_section_face_offset(super::FACE_MAX_Z, 6.90)?;
        state.set_section_face_offset(super::FACE_MAX_X, 12.60)?;

        let handles =
            super::project_section_handles(&state.camera, &state.section_box, 904.0, 728.0);
        assert_eq!(handles.len(), 3);
        for h in &handles {
            assert!(
                (h.world_pos[h.axis] - h.face_anchor[h.axis] - 1.4).abs() < 1e-6,
                "section handle {} must be offset 1.4 m outside cut face",
                h.label
            );
        }
        let z_handle = handles
            .iter()
            .find(|h| h.axis == 2)
            .ok_or_else(|| AppError::InvalidInput("missing +Z section handle".to_owned()))?;
        let hit = super::hit_test_section_handle(
            &state.camera,
            &state.section_box,
            904.0,
            728.0,
            z_handle.screen_x + 2.0,
            z_handle.screen_y - 2.0,
            18.0,
        )
        .ok_or_else(|| AppError::InvalidInput("expected +Z section handle hit".to_owned()))?;
        assert_eq!(hit.axis, 2);

        state.select_node(None);
        let cut_snap = ViewportSnapshot::from_state(&state);
        let cut_rgba = render_cpu_rgba8(&cut_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("cut cpu render returned None".to_owned()))?;
        assert_ne!(uncut_rgba, cut_rgba);

        let c203_id = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.name == "Column C-203")
            .map(|n| n.id)
            .ok_or_else(|| AppError::InvalidInput("missing Column C-203".to_owned()))?;
        state.select_node(Some(c203_id));
        let sel_cut_rgba = render_cpu_rgba8(&ViewportSnapshot::from_state(&state), 320, 200)
            .ok_or_else(|| {
                AppError::InvalidInput("selected cut cpu render returned None".to_owned())
            })?;
        let bright_white = |buf: &[u8]| -> usize {
            buf.as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] == 248 && px[1] == 250 && px[2] == 252)
                .count()
        };
        assert!(
            bright_white(&sel_cut_rgba) > bright_white(&cut_rgba) + 10,
            "expected dashed #f8fafc selection outline pixels on Column C-203 in section cut mode"
        );

        let cyan_pixels = cut_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[2] > 200 && px[1] > 180 && px[0] < 90)
            .count();
        let poche_pixels = cut_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 175 && px[1] < 130 && px[2] < 80)
            .count();
        assert!(
            cyan_pixels > 40,
            "expected cyan section-box gizmo pixels, got {cyan_pixels}"
        );
        assert!(
            poche_pixels > 20,
            "expected architectural red/amber poché cut pixels, got {poche_pixels}"
        );
        Ok(())
    }

    #[test]
    fn thermal_envelope_3d_renders_heat_gain_surfaces() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let base_rgba = render_cpu_rgba8(&ViewportSnapshot::from_state(&state), 320, 200)
            .ok_or_else(|| {
                AppError::InvalidInput("baseline cpu render returned None".to_owned())
            })?;

        state.set_show_thermal_envelope(true);
        assert!(state.show_thermal_envelope);
        assert!(state.selected.is_empty());

        let therm_snap = ViewportSnapshot::from_state(&state);
        assert!(therm_snap.show_thermal_envelope);
        let therm_rgba = render_cpu_rgba8(&therm_snap, 320, 200)
            .ok_or_else(|| AppError::InvalidInput("thermal cpu render returned None".to_owned()))?;
        assert_ne!(base_rgba, therm_rgba);
        Ok(())
    }

    #[test]
    fn geodetic_beam_origin_shift_preserves_sub_tenth_mm_f32_precision() -> Result<(), AppError> {
        let mut state = AppState::new_blank_project()?;
        let beam_origin = [400_000.0_f64, 4_500_000.0, 3.6];
        let beam_size = [6.0_f64, 0.30, 0.55];
        let _beam_id = state.create_box_solid("GDM2000 Beam", beam_origin, beam_size)?;
        state.fit_view()?;

        let snap = ViewportSnapshot::from_state(&state);
        assert!(
            (snap.origin_shift_m[0] - 400_003.0).abs() < 1e-6,
            "unexpected X origin shift: {:?}",
            snap.origin_shift_m
        );
        assert!(
            (snap.origin_shift_m[1] - 4_500_000.15).abs() < 1e-6,
            "unexpected Y origin shift: {:?}",
            snap.origin_shift_m
        );

        // Unshifted f32 quantization on Y = 4_500_000.30 exceeds 10 cm (0.10 m).
        let unshifted_y_err = (f64::from((beam_origin[1] + beam_size[1]) as f32)
            - (beam_origin[1] + beam_size[1]))
            .abs();
        assert!(
            unshifted_y_err > 0.10,
            "expected > 10 cm unshifted f32 jitter at 4.5M m, got {unshifted_y_err}"
        );

        let scene = super::CachedCpuScene::build(&snap).ok_or_else(|| {
            AppError::InvalidInput("CachedCpuScene::build failed on GDM2000 beam".to_owned())
        })?;
        assert!(!scene.positions.is_empty());

        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut min_z = f64::INFINITY;
        let mut max_z = f64::NEG_INFINITY;
        for v in scene.positions.as_chunks::<3>().0 {
            let wx = f64::from(v[0]) + snap.origin_shift_m[0];
            let wy = f64::from(v[1]) + snap.origin_shift_m[1];
            let wz = f64::from(v[2]) + snap.origin_shift_m[2];
            min_x = min_x.min(wx);
            max_x = max_x.max(wx);
            min_y = min_y.min(wy);
            max_y = max_y.max(wy);
            min_z = min_z.min(wz);
            max_z = max_z.max(wz);
        }

        assert!((min_x - beam_origin[0]).abs() < 1e-4);
        assert!((max_x - (beam_origin[0] + beam_size[0])).abs() < 1e-4);
        assert!((min_y - beam_origin[1]).abs() < 1e-4);
        assert!((max_y - (beam_origin[1] + beam_size[1])).abs() < 1e-4);
        assert!((min_z - beam_origin[2]).abs() < 1e-4);
        assert!((max_z - (beam_origin[2] + beam_size[2])).abs() < 1e-4);

        let aspect = 320.0 / 200.0;
        let vp_shifted = snap.camera.view_proj_f32(aspect, snap.origin_shift_m)?;
        let vp_exact = snap.camera.view_proj_f64(aspect)?;
        let c_shifted = super::mul_mat4_vec4(&vp_shifted, [3.0_f32, 0.15, 0.275, 1.0]);
        let world_corner = [
            beam_origin[0] + beam_size[0],
            beam_origin[1] + beam_size[1],
            beam_origin[2] + beam_size[2],
        ];
        let c_exact = [
            vp_exact[0][0] * world_corner[0]
                + vp_exact[1][0] * world_corner[1]
                + vp_exact[2][0] * world_corner[2]
                + vp_exact[3][0],
            vp_exact[0][1] * world_corner[0]
                + vp_exact[1][1] * world_corner[1]
                + vp_exact[2][1] * world_corner[2]
                + vp_exact[3][1],
            vp_exact[0][2] * world_corner[0]
                + vp_exact[1][2] * world_corner[1]
                + vp_exact[2][2] * world_corner[2]
                + vp_exact[3][2],
            vp_exact[0][3] * world_corner[0]
                + vp_exact[1][3] * world_corner[1]
                + vp_exact[2][3] * world_corner[2]
                + vp_exact[3][3],
        ];
        let ndc_s = [
            f64::from(c_shifted[0] / c_shifted[3]),
            f64::from(c_shifted[1] / c_shifted[3]),
        ];
        let ndc_e = [c_exact[0] / c_exact[3], c_exact[1] / c_exact[3]];
        assert!((ndc_s[0] - ndc_e[0]).abs() < 1e-4);
        assert!((ndc_s[1] - ndc_e[1]).abs() < 1e-4);

        let rgba = render_cpu_rgba8(&snap, 320, 200).ok_or_else(|| {
            AppError::InvalidInput("geodetic cpu render returned None".to_owned())
        })?;
        let non_bg = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != super::DARK_CLEAR_RGBA_U8)
            .count();
        assert!(non_bg > 50, "expected rendered GDM2000 beam pixels");
        Ok(())
    }

    #[test]
    fn appearance_profile_and_rules_propagate_rgba_into_unified_scene_mesh() -> Result<(), AppError>
    {
        let mut state = AppState::with_demo_scene()?;

        // 1. Default profile produces opaque architectural colors.
        let default_snap = ViewportSnapshot::from_state(&state);
        let default_mesh = super::build_unified_gpu_mesh(&default_snap).ok_or_else(|| {
            AppError::InvalidInput("default build_unified_gpu_mesh returned None".to_owned())
        })?;
        assert!(!default_mesh.instance_colors.is_empty());
        assert!(
            default_mesh
                .instance_colors
                .iter()
                .all(|c| (c[3] - 1.0).abs() < 1e-6)
        );

        // 2. ClashXRay profile dims non-clashing shells to ~18% opacity and moves them into alpha pass.
        state.set_appearance_profile(AppearanceProfile::ClashXRay);
        let xray_snap = ViewportSnapshot::from_state(&state);
        let xray_mesh = super::build_unified_gpu_mesh(&xray_snap).ok_or_else(|| {
            AppError::InvalidInput("xray build_unified_gpu_mesh returned None".to_owned())
        })?;
        assert!(
            xray_mesh
                .instance_colors
                .iter()
                .any(|c| (c[3] - 0.18).abs() < 1e-5),
            "expected ~18% alpha instances in ClashXRay profile"
        );
        assert!(
            usize::try_from(xray_mesh.opaque_index_count).unwrap_or(0) < xray_mesh.indices.len(),
            "expected translucent indices after opaque_index_count"
        );

        // 3. Custom AppearanceRule overrides matching category RGBA verbatim.
        state.set_appearance_profile(AppearanceProfile::Default);
        let custom_rgba = [0.95_f32, 0.25, 0.75, 0.42];
        state.set_appearance_rules(vec![AppearanceRule {
            match_category: "column".to_owned(),
            rgba: custom_rgba,
        }]);
        let rule_snap = ViewportSnapshot::from_state(&state);
        let rule_mesh = super::build_unified_gpu_mesh(&rule_snap).ok_or_else(|| {
            AppError::InvalidInput("rule build_unified_gpu_mesh returned None".to_owned())
        })?;
        let matched_count = rule_mesh
            .instance_colors
            .iter()
            .filter(|c| {
                (c[0] - custom_rgba[0]).abs() < 1e-5
                    && (c[1] - custom_rgba[1]).abs() < 1e-5
                    && (c[2] - custom_rgba[2]).abs() < 1e-5
                    && (c[3] - custom_rgba[3]).abs() < 1e-5
            })
            .count();
        assert!(
            matched_count > 0,
            "expected column instances to receive custom AppearanceRule RGBA"
        );
        Ok(())
    }

    #[test]
    fn timeliner_day_scrub_updates_4d_element_statuses_and_gpu_rgba() -> Result<(), AppError> {
        use crate::state::StudioView;
        use aecr::timeliner::ElementTimelineState;

        let mut state = AppState::with_demo_scene()?;
        state.set_studio_view(StudioView::TimeLiner);
        state.set_timeliner_day(54.0);

        let snap_mid = ViewportSnapshot::from_state(&state);
        assert!(snap_mid.show_timeliner_4d);
        let has_built = snap_mid
            .timeliner_states
            .values()
            .any(|s| matches!(s, ElementTimelineState::Built));
        let has_constructing = snap_mid
            .timeliner_states
            .values()
            .any(|s| matches!(s, ElementTimelineState::Constructing { .. }));
        let has_hidden = snap_mid
            .timeliner_states
            .values()
            .any(|s| matches!(s, ElementTimelineState::Hidden));
        assert!(has_built, "expected Built elements at Day 54");
        assert!(has_constructing, "expected Constructing elements at Day 54");
        assert!(
            has_hidden,
            "expected Hidden (Not Started) elements at Day 54"
        );

        let mesh_mid = super::build_unified_gpu_mesh(&snap_mid).ok_or_else(|| {
            AppError::InvalidInput("timeliner mid build_unified_gpu_mesh returned None".to_owned())
        })?;
        let has_emerald = mesh_mid.instance_colors.iter().any(|c| {
            (c[0] - 0.18).abs() < 1e-4
                && (c[1] - 0.78).abs() < 1e-4
                && (c[2] - 0.45).abs() < 1e-4
                && (c[3] - 0.95).abs() < 1e-4
        });
        let has_ghost = mesh_mid
            .instance_colors
            .iter()
            .any(|c| (c[3] - 0.10).abs() < 1e-4);
        let has_solid = mesh_mid
            .instance_colors
            .iter()
            .any(|c| (c[3] - 1.0).abs() < 1e-4);
        assert!(
            has_emerald,
            "expected emerald constructing RGBA in GPU mesh"
        );
        assert!(has_ghost, "expected 0.10 ghost opacity RGBA in GPU mesh");
        assert!(has_solid, "expected solid completed RGBA in GPU mesh");

        // Scrub to Day 120: all structural elements Built, zero ghost/constructing remain.
        state.set_timeliner_day(120.0);
        let snap_end = ViewportSnapshot::from_state(&state);
        let mesh_end = super::build_unified_gpu_mesh(&snap_end).ok_or_else(|| {
            AppError::InvalidInput("timeliner end build_unified_gpu_mesh returned None".to_owned())
        })?;
        assert!(
            mesh_end
                .instance_colors
                .iter()
                .all(|c| (c[3] - 1.0).abs() < 1e-4),
            "expected all instances opaque at project completion Day 120"
        );
        Ok(())
    }

    #[test]
    fn cpu_rasterizer_culls_hidden_visibility_mode_triangles() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let full_rgba = render_cpu_rgba8(&ViewportSnapshot::from_state(&state), 160, 100)
            .ok_or_else(|| AppError::InvalidInput("full cpu render failed".to_owned()))?;

        // Isolate a single node and verify visible pixel count drops sharply compared to full scene.
        state.select_node(Some(aecr_pig::NodeId(14)));
        state.isolate_selected();
        let isolated_rgba = render_cpu_rgba8(&ViewportSnapshot::from_state(&state), 160, 100)
            .ok_or_else(|| AppError::InvalidInput("isolated cpu render failed".to_owned()))?;
        assert_ne!(full_rgba, isolated_rgba);

        let full_non_bg = full_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != super::DARK_CLEAR_RGBA_U8)
            .count();
        let iso_non_bg = isolated_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != super::DARK_CLEAR_RGBA_U8)
            .count();
        assert!(
            iso_non_bg > 10 && iso_non_bg < full_non_bg,
            "expected isolated render pixels ({iso_non_bg}) strictly below full scene ({full_non_bg})"
        );

        // Hiding the only isolated node leaves empty background pixels.
        state.hide_selected();
        let hidden_rgba = render_cpu_rgba8(&ViewportSnapshot::from_state(&state), 160, 100)
            .ok_or_else(|| AppError::InvalidInput("hidden cpu render failed".to_owned()))?;
        let hidden_non_bg = hidden_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != super::DARK_CLEAR_RGBA_U8)
            .count();
        assert!(
            hidden_non_bg < iso_non_bg,
            "expected hidden scene pixels ({hidden_non_bg}) < isolated ({iso_non_bg})"
        );
        Ok(())
    }

    #[test]
    fn missing_material_or_family_uses_diagnostic_magenta_fallback() -> Result<(), AppError> {
        use aecr_pig::{
            ActorId, Command, ContentHash, ElementGuid, NodeId, NodeKind, NodePayload, PigNode,
        };

        let expected = super::diagnostic_missing_material_rgba();
        assert_eq!(expected, [0.92, 0.14, 0.72, 1.0]);

        let mut state = AppState::new_blank_project()?;
        let missing_id = NodeId(999);
        let node = PigNode {
            id: missing_id,
            guid: ElementGuid::from_seed(b"missing-mat-node"),
            name: "Orphan Family".to_owned(),
            kind: NodeKind::SolidFeature,
            inputs: Vec::new(),
            anchors: Vec::new(),
            payload: NodePayload::CustomJson(serde_json::json!({
                "origin": [1.0, 1.0, 0.0],
                "dimensions_m": [1.0, 1.0, 1.0],
                "parameters": { "material": "" }
            })),
            content_hash: ContentHash::ZERO,
        };
        let _ = state
            .bus
            .apply(ActorId::new("test"), 1, Command::UpsertNode { node })?;

        let snap = ViewportSnapshot::from_state(&state);
        let scene = super::CachedCpuScene::build(&snap)
            .ok_or_else(|| AppError::InvalidInput("scene build failed".to_owned()))?;
        let unified = scene.pack_unified_gpu_mesh(&snap);
        let idx = unified
            .instance_nodes
            .iter()
            .position(|&nid| nid == missing_id)
            .ok_or_else(|| AppError::InvalidInput("missing node not tessellated".to_owned()))?;
        assert_eq!(unified.instance_colors[idx], expected);

        // Missing NodeId in snapshot also falls back to diagnostic magenta.
        let ghost_color = super::architectural_material_color(
            &snap.snapshot,
            NodeId(123_456),
            0,
            ThemeMode::Dark,
        );
        assert_eq!(ghost_color, [expected[0], expected[1], expected[2]]);
        Ok(())
    }

    #[test]
    fn hidpi_scale_factor_conversions_align_logical_and_physical_coords() {
        use super::{logical_to_physical_coords, physical_to_logical_size};

        for (scale, phys, expected_logical, logical_pt, expected_phys_pt) in [
            (
                1.0_f64,
                (1440_u32, 900_u32),
                (1440_u32, 900_u32),
                (320.0_f64, 240.0_f64),
                (320.0_f64, 240.0_f64),
            ),
            (
                1.25_f64,
                (1800, 1125),
                (1440, 900),
                (320.0, 240.0),
                (400.0, 300.0),
            ),
            (
                1.5_f64,
                (2160, 1350),
                (1440, 900),
                (320.0, 240.0),
                (480.0, 360.0),
            ),
            (
                2.0_f64,
                (2880, 1800),
                (1440, 900),
                (320.0, 240.0),
                (640.0, 480.0),
            ),
        ] {
            let logical = physical_to_logical_size(phys.0, phys.1, scale);
            assert_eq!(logical, expected_logical, "scale {scale}");

            let (px, py) = logical_to_physical_coords(logical_pt.0, logical_pt.1, scale);
            assert!((px - expected_phys_pt.0).abs() < 1e-6, "scale {scale} x");
            assert!((py - expected_phys_pt.1).abs() < 1e-6, "scale {scale} y");

            // Normalized NDC coordinate is invariant between logical/logical and physical/physical.
            let ndc_logical_x = logical_pt.0 / f64::from(logical.0);
            let ndc_physical_x = px / f64::from(phys.0);
            assert!(
                (ndc_logical_x - ndc_physical_x).abs() < 1e-6,
                "NDC mismatch at scale {scale}: {ndc_logical_x} vs {ndc_physical_x}"
            );
        }

        // Non-positive or non-finite scale safely falls back to 1.0.
        assert_eq!(physical_to_logical_size(904, 728, 0.0), (904, 728));
        assert_eq!(physical_to_logical_size(904, 728, -2.0), (904, 728));
        assert_eq!(physical_to_logical_size(904, 728, f64::NAN), (904, 728));
    }

    #[test]
    fn fea_displacement_field_handles_empty_hermite_and_dynamic_color_scale() -> Result<(), AppError>
    {
        use super::{FeaDisplacementField, NEUTRAL_UNANALYSED_FEA_COLOR, displacement_color};
        use aecr_pig::{
            ActorId, Command, ContentHash, ElementGuid, NodalDisplacementRecord, NodeId, NodeKind,
            NodePayload, PigNode,
        };

        let mut state = AppState::new_blank_project()?;
        let beam_id = NodeId(501);
        let slab_id = NodeId(502);
        let _ = state.bus.apply(
            ActorId::new("test"),
            1,
            Command::UpsertNode {
                node: PigNode {
                    id: beam_id,
                    guid: ElementGuid::from_seed(b"fea-test-beam"),
                    name: "Beam B-101".to_owned(),
                    kind: NodeKind::SolidFeature,
                    inputs: Vec::new(),
                    anchors: Vec::new(),
                    payload: NodePayload::BoxSolid {
                        origin: [0.0, 0.0, 3.0],
                        size: [8.0, 0.4, 0.6],
                    },
                    content_hash: ContentHash::ZERO,
                },
            },
        )?;
        let _ = state.bus.apply(
            ActorId::new("test"),
            2,
            Command::UpsertNode {
                node: PigNode {
                    id: slab_id,
                    guid: ElementGuid::from_seed(b"fea-test-slab"),
                    name: "Suspended Slab L02".to_owned(),
                    kind: NodeKind::SolidFeature,
                    inputs: Vec::new(),
                    anchors: Vec::new(),
                    payload: NodePayload::BoxSolid {
                        origin: [0.0, 0.0, 3.3],
                        size: [8.0, 6.0, 0.2],
                    },
                    content_hash: ContentHash::ZERO,
                },
            },
        )?;
        let snapshot = state.bus.snapshot();
        let instances = [beam_id, slab_id];

        // 1. Unanalysed state: zero displacement, zero deformation, neutral color.
        let empty_field =
            FeaDisplacementField::from_records(&[], "ULS 01", &snapshot, &instances, [0.0; 3]);
        assert!(!empty_field.has_data());
        assert_eq!(
            empty_field.evaluate_displacement_m([4.0, 0.2, 3.3], 0),
            [0.0; 3]
        );
        assert_eq!(empty_field.deformed_offset_m([4.0, 0.2, 3.3], 0), [0.0; 3]);
        assert_eq!(empty_field.displacement_mm([4.0, 0.2, 3.3], 0), 0.0);
        assert_eq!(
            empty_field.color_at([4.0, 0.2, 3.3], 0),
            NEUTRAL_UNANALYSED_FEA_COLOR
        );

        // 2. Solved beam with nodal translations and opposite end rotations (sagging).
        // Beam spans X in [0, 8] at Y = 0.2, Z = 3.3.
        let theta = 0.002_f64; // 2 mrad end rotation -> midspan Hermite sag = -0.25 * L * theta = -4.0 mm
        let records = vec![
            NodalDisplacementRecord {
                pig_id: NodeId(1001),
                load_case: "ULS 01".to_owned(),
                coords_m: [0.0, 0.2, 3.3],
                translation_m: [0.0, 0.0, -0.001],
                rotation_rad: [0.0, theta, 0.0],
            },
            NodalDisplacementRecord {
                pig_id: NodeId(1002),
                load_case: "ULS 01".to_owned(),
                coords_m: [8.0, 0.2, 3.3],
                translation_m: [0.0, 0.0, -0.001],
                rotation_rad: [0.0, -theta, 0.0],
            },
            NodalDisplacementRecord {
                pig_id: NodeId(1003),
                load_case: "SLS 01".to_owned(),
                coords_m: [0.0, 0.2, 3.3],
                translation_m: [0.0, 0.0, -0.020],
                rotation_rad: [0.0, 0.0, 0.0],
            },
        ];
        let field =
            FeaDisplacementField::from_records(&records, "ULS 01", &snapshot, &instances, [0.0; 3]);
        assert!(field.has_data());

        // Exact nodal displacement recovery at solved node coordinates (both beam and IDW slab).
        let end_u = field.evaluate_displacement_m([0.0, 0.2, 3.3], 0);
        assert!((end_u[2] - (-0.001_f32)).abs() < 1.0e-6);
        let idw_end_u = field.evaluate_displacement_m([8.0, 0.2, 3.3], 1);
        assert!((idw_end_u[2] - (-0.001_f32)).abs() < 1.0e-6);

        // Non-zero Hermite midspan sag from end rotations: -1.0 mm nodal - 0.25 * 8 m * 0.002 = -5.0 mm.
        let mid_u = field.evaluate_displacement_m([4.0, 0.2, 3.3], 0);
        assert!(
            (mid_u[2] - (-0.005_f32)).abs() < 1.0e-5,
            "expected -5.0 mm Hermite midspan sag, got {} m",
            mid_u[2]
        );
        assert!((field.max_disp_mm - 5.0_f32).abs() < 1.0e-3);
        assert!(field.deformed_offset_m([4.0, 0.2, 3.3], 0)[2] < mid_u[2]);

        // Load-case fallback selects the first solved load case when active label differs.
        let fallback = FeaDisplacementField::from_records(
            &records,
            "MISSING_LC",
            &snapshot,
            &instances,
            [0.0; 3],
        );
        assert!((fallback.max_disp_mm - 5.0_f32).abs() < 1.0e-3);

        // 3. Dynamic color scale normalization against max_disp_mm (not hardcoded 5.0 mm).
        let peak_20 = displacement_color(20.0, 20.0);
        let peak_2 = displacement_color(2.0, 2.0);
        let mid_20 = displacement_color(10.0, 20.0);
        let mid_2 = displacement_color(1.0, 2.0);
        let zero_col = displacement_color(0.0, 20.0);
        for c in 0..3 {
            assert!((peak_20[c] - peak_2[c]).abs() < 1.0e-6);
            assert!((mid_20[c] - mid_2[c]).abs() < 1.0e-6);
        }
        assert_ne!(zero_col, peak_20);
        assert_ne!(mid_20, peak_20);
        // Zero max_disp_mm safely clamps to floor without NaN.
        let safe = displacement_color(0.0, 0.0);
        assert!(safe.iter().all(|v| v.is_finite()));
        Ok(())
    }
}
