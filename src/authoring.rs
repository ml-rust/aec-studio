//! Interactive click-to-draw viewport authoring session and tool state machine.

use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;
use std::sync::Arc;

use aecr_arch::{LayerFunction, WallAssembly};
use aecr_pig::{
    ActorId, AlignAxis, Command, ContentHash, ElementGuid, FamilyParamValue, MeasureResult, NodeId,
    NodeKind, NodePayload, PigGraph, PigNode, PlaceInstanceSpec, SnapCandidate, SnapEngine,
    SnapKind, SnapQuery, align_nodes, copy_nodes, linear_array, measure_between, mirror_nodes,
    move_nodes, offset_wall, rotate_nodes, split_wall_at, trim_extend_wall_to_line,
};
use aecr_view::Ray3;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::AppError;
use crate::gpu_compositor::PointCloudTilePayload;
use crate::state::AppState;

/// Default snap capture radius in meters for interactive viewport clicks.
pub const DEFAULT_AUTHORING_SNAP_TOLERANCE_M: f64 = 0.5;
const DEFAULT_WALL_HEIGHT_M: f64 = 3.2;
const DEFAULT_WALL_THICKNESS_M: f64 = 0.2;
const MIN_WALL_LENGTH_M: f64 = 1e-4;

/// Active interactive viewport authoring tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AuthoringTool {
    /// Default pointer selection mode.
    #[default]
    Select,
    /// Two-click parametric wall centerline authoring.
    DrawWall,
    /// Single-click rectangular RC column placement (`col-rc-rect:400x400`).
    PlaceColumn,
    /// Single-click rectangular RC beam placement (`beam-rc-rect:300x600`).
    PlaceBeam,
    /// Single-click hosted door placement (`door-single-flush:900x2100`).
    PlaceDoor,
    /// Single-click hosted window placement (`window-casement:1200x1500`).
    PlaceWindow,
    /// Single-click placement of the active parametric family from the 54-family library.
    PlaceFamily,
    /// Two-click 3D distance and azimuth measurement.
    Measure,
    /// Two-click translation of currently selected nodes.
    Move,
    /// Diagonal structural bracing member placement.
    PlaceBrace,
    /// Structural or architectural floor slab boundary placement.
    PlaceSlab,
    /// Isolated or strip foundation footing placement.
    PlaceFooting,
    /// Reinforcement bar cage / mesh placement.
    PlaceRebar,
    /// Shaft, wall, or slab opening placement.
    PlaceOpening,
    /// Two-click copy of selected elements by displacement vector.
    Copy,
    /// Two-click rotation of selected elements about a picked pivot.
    Rotate,
    /// Mirror selected elements across a picked axis line.
    Mirror,
    /// Linear or radial parametric array of selected elements.
    Array,
    /// Align element face or centerline to a picked reference datum.
    Align,
    /// Parallel offset copy of a selected parametric wall.
    Offset,
    /// Trim or extend framing/wall members to a boundary edge.
    Trim,
    /// Split a continuous wall, beam, or duct segment at a picked point.
    Split,
    /// Lock or toggle selected elements in the pin registry.
    Pin,
    /// Explicitly unlock selected elements in the pin registry.
    Unpin,
    /// Structural grid datum axis authoring.
    PlaceGrid,
    /// Horizontal elevation level datum authoring.
    PlaceLevel,
    /// Assign analytical boundary condition supports (pinned/fixed/roller).
    AssignSupports,
    /// Assign structural gravity or lateral load definitions.
    AssignLoads,
}

impl AuthoringTool {
    /// All supported authoring tools in toolbar order.
    pub const ALL: [Self; 28] = [
        Self::Select,
        Self::DrawWall,
        Self::PlaceColumn,
        Self::PlaceBeam,
        Self::PlaceBrace,
        Self::PlaceSlab,
        Self::PlaceFooting,
        Self::PlaceRebar,
        Self::PlaceOpening,
        Self::PlaceDoor,
        Self::PlaceWindow,
        Self::PlaceFamily,
        Self::Measure,
        Self::Move,
        Self::Copy,
        Self::Rotate,
        Self::Mirror,
        Self::Array,
        Self::Align,
        Self::Offset,
        Self::Trim,
        Self::Split,
        Self::Pin,
        Self::Unpin,
        Self::PlaceGrid,
        Self::PlaceLevel,
        Self::AssignSupports,
        Self::AssignLoads,
    ];

    /// Human-readable display label for status messages and toolbar buttons.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::DrawWall => "Draw Wall",
            Self::PlaceColumn => "Place Column",
            Self::PlaceBeam => "Place Beam",
            Self::PlaceBrace => "Place Brace",
            Self::PlaceSlab => "Place Slab",
            Self::PlaceFooting => "Place Footing",
            Self::PlaceRebar => "Place Rebar",
            Self::PlaceOpening => "Place Opening",
            Self::PlaceDoor => "Place Door",
            Self::PlaceWindow => "Place Window",
            Self::PlaceFamily => "Place Family",
            Self::Measure => "Measure",
            Self::Move => "Move",
            Self::Copy => "Copy",
            Self::Rotate => "Rotate",
            Self::Mirror => "Mirror",
            Self::Array => "Array",
            Self::Align => "Align",
            Self::Offset => "Offset",
            Self::Trim => "Trim",
            Self::Split => "Split",
            Self::Pin => "Pin",
            Self::Unpin => "Unpin",
            Self::PlaceGrid => "Place Grid",
            Self::PlaceLevel => "Place Level",
            Self::AssignSupports => "Assign Supports",
            Self::AssignLoads => "Assign Loads",
        }
    }

    /// Stable lowercase command-bar slug.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::DrawWall => "wall",
            Self::PlaceColumn => "column",
            Self::PlaceBeam => "beam",
            Self::PlaceBrace => "brace",
            Self::PlaceSlab => "slab",
            Self::PlaceFooting => "footing",
            Self::PlaceRebar => "rebar",
            Self::PlaceOpening => "opening",
            Self::PlaceDoor => "door",
            Self::PlaceWindow => "window",
            Self::PlaceFamily => "family",
            Self::Measure => "measure",
            Self::Move => "move",
            Self::Copy => "copy",
            Self::Rotate => "rotate",
            Self::Mirror => "mirror",
            Self::Array => "array",
            Self::Align => "align",
            Self::Offset => "offset",
            Self::Trim => "trim",
            Self::Split => "split",
            Self::Pin => "pin",
            Self::Unpin => "unpin",
            Self::PlaceGrid => "grid",
            Self::PlaceLevel => "level",
            Self::AssignSupports => "supports",
            Self::AssignLoads => "loads",
        }
    }

    /// Parses a command-bar tool slug (e.g. `select`, `wall`, `column`, `beam`, `brace`, `slab`, `move`, `copy`, `grid`).
    #[must_use]
    pub fn parse_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "select" => Some(Self::Select),
            "wall" | "draw-wall" | "drawwall" => Some(Self::DrawWall),
            "column" | "col" | "place-column" => Some(Self::PlaceColumn),
            "beam" | "place-beam" => Some(Self::PlaceBeam),
            "brace" | "place-brace" => Some(Self::PlaceBrace),
            "slab" | "place-slab" => Some(Self::PlaceSlab),
            "footing" | "place-footing" => Some(Self::PlaceFooting),
            "rebar" | "place-rebar" => Some(Self::PlaceRebar),
            "opening" | "place-opening" => Some(Self::PlaceOpening),
            "door" | "place-door" => Some(Self::PlaceDoor),
            "window" | "place-window" => Some(Self::PlaceWindow),
            "family" | "place-family" => Some(Self::PlaceFamily),
            "measure" => Some(Self::Measure),
            "move" => Some(Self::Move),
            "copy" => Some(Self::Copy),
            "rotate" => Some(Self::Rotate),
            "mirror" => Some(Self::Mirror),
            "array" | "array-linear" | "arraylinear" => Some(Self::Array),
            "align" => Some(Self::Align),
            "offset" | "offset-wall" => Some(Self::Offset),
            "trim" | "extend" | "trim-extend" => Some(Self::Trim),
            "split" | "split-wall" | "splitwall" => Some(Self::Split),
            "pin" => Some(Self::Pin),
            "unpin" => Some(Self::Unpin),
            "grid" | "place-grid" => Some(Self::PlaceGrid),
            "level" | "place-level" => Some(Self::PlaceLevel),
            "supports" | "assign-supports" => Some(Self::AssignSupports),
            "loads" | "assign-loads" => Some(Self::AssignLoads),
            _ => None,
        }
    }
}

/// Reference datum along a wall assembly's thickness used during authoring and inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum WallLocationLine {
    /// Centerline of the full wall assembly.
    #[default]
    Centerline,
    /// Exterior face of the structural core layers.
    CoreFaceExterior,
    /// Interior face of the structural core layers.
    CoreFaceInterior,
    /// Outermost exterior finish face.
    FinishFaceExterior,
    /// Innermost interior finish face.
    FinishFaceInterior,
}

impl WallLocationLine {
    /// All supported wall location-line options in inspector selector order.
    pub const ALL: [Self; 5] = [
        Self::Centerline,
        Self::CoreFaceExterior,
        Self::CoreFaceInterior,
        Self::FinishFaceExterior,
        Self::FinishFaceInterior,
    ];

    /// Stable lowercase identifier serialized onto `WallSpec` `CustomJson` payloads.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Centerline => "centerline",
            Self::CoreFaceExterior => "core-face-exterior",
            Self::CoreFaceInterior => "core-face-interior",
            Self::FinishFaceExterior => "finish-face-exterior",
            Self::FinishFaceInterior => "finish-face-interior",
        }
    }

    /// Full human-readable label for status messages and tooltips.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Centerline => "Centerline",
            Self::CoreFaceExterior => "Core Face: Exterior",
            Self::CoreFaceInterior => "Core Face: Interior",
            Self::FinishFaceExterior => "Finish Face: Exterior",
            Self::FinishFaceInterior => "Finish Face: Interior",
        }
    }

    /// Compact pill label displayed inside the `288px` Right Inspector.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Centerline => "Center",
            Self::CoreFaceExterior => "Core Ext",
            Self::CoreFaceInterior => "Core Int",
            Self::FinishFaceExterior => "Fin Ext",
            Self::FinishFaceInterior => "Fin Int",
        }
    }

    /// Flips exterior/interior wall orientation on Spacebar press during `DrawWall`.
    #[must_use]
    pub const fn flip(self) -> Self {
        match self {
            Self::Centerline => Self::FinishFaceExterior,
            Self::CoreFaceExterior => Self::CoreFaceInterior,
            Self::CoreFaceInterior => Self::CoreFaceExterior,
            Self::FinishFaceExterior => Self::FinishFaceInterior,
            Self::FinishFaceInterior => Self::FinishFaceExterior,
        }
    }

    /// Parses a serialized `WallLocationLine` code string case-insensitively.
    #[must_use]
    pub fn from_code(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "centerline" | "center" => Some(Self::Centerline),
            "core-face-exterior" | "core_face_exterior" | "core-ext" => {
                Some(Self::CoreFaceExterior)
            }
            "core-face-interior" | "core_face_interior" | "core-int" => {
                Some(Self::CoreFaceInterior)
            }
            "finish-face-exterior" | "finish_face_exterior" | "finish-ext" => {
                Some(Self::FinishFaceExterior)
            }
            "finish-face-interior" | "finish_face_interior" | "finish-int" => {
                Some(Self::FinishFaceInterior)
            }
            _ => None,
        }
    }
}

/// Computes the signed centerline offset (in meters) from `line` to the wall assembly centerline.
///
/// Positive offsets shift from exterior toward interior along the wall left-hand normal;
/// [`WallLocationLine::Centerline`] returns `0.0`.
#[must_use]
pub fn wall_centerline_offset_m(assembly: &WallAssembly, line: WallLocationLine) -> f64 {
    let total = assembly.total_thickness_m();
    if assembly.layers.is_empty() || !total.is_finite() || total <= 0.0 {
        return 0.0;
    }
    let half = 0.5 * total;
    match line {
        WallLocationLine::Centerline => 0.0,
        WallLocationLine::FinishFaceExterior => half,
        WallLocationLine::FinishFaceInterior => -half,
        WallLocationLine::CoreFaceExterior => {
            let Some(first_core) = assembly
                .layers
                .iter()
                .position(|l| l.function == LayerFunction::Core)
            else {
                return 0.0;
            };
            let ext_thickness: f64 = assembly.layers[..first_core]
                .iter()
                .map(|l| l.thickness_m)
                .sum();
            half - ext_thickness
        }
        WallLocationLine::CoreFaceInterior => {
            let Some(last_core) = assembly
                .layers
                .iter()
                .rposition(|l| l.function == LayerFunction::Core)
            else {
                return 0.0;
            };
            let upto_core_end: f64 = assembly.layers[..=last_core]
                .iter()
                .map(|l| l.thickness_m)
                .sum();
            half - upto_core_end
        }
    }
}

/// Transient dashed CAD alignment ray displayed in the viewport overlay during live drafting.
#[derive(Debug, Clone, PartialEq)]
pub struct AlignmentGuide {
    /// World-space start point `[x, y, z]` in meters.
    pub start_m: [f64; 3],
    /// World-space end point `[x, y, z]` in meters.
    pub end_m: [f64; 3],
    /// Short inference caption (e.g. `"Ortho X (0°)"`, `"Align Y"`).
    pub label: String,
}

/// Stateful interactive authoring session tracked on [`AppState`].
#[derive(Debug, Clone, PartialEq)]
pub struct AuthoringSession {
    /// Currently active viewport authoring tool.
    pub active_tool: AuthoringTool,
    /// First-click anchor point `[x, y, z]` in meters for two-click tools.
    pub pending_start: Option<[f64; 3]>,
    /// Live cursor/endpoint preview `[x, y, z]` in meters during two-click authoring.
    pub preview_cursor: Option<[f64; 3]>,
    /// Most recent CAD object snap candidate resolved during a click.
    pub last_snap: Option<SnapCandidate>,
    /// Most recent two-click distance measurement result.
    pub last_measure: Option<MeasureResult>,
    /// Maximum Euclidean capture distance in meters for object snapping.
    pub snap_tolerance_m: f64,
    /// Active wall reference alignment line used when drawing walls.
    pub wall_location_line: WallLocationLine,
    /// Active orthogonal and endpoint alignment guide rays for viewport overlay rendering.
    pub alignment_guides: Vec<AlignmentGuide>,
}

impl Default for AuthoringSession {
    fn default() -> Self {
        Self {
            active_tool: AuthoringTool::Select,
            pending_start: None,
            preview_cursor: None,
            last_snap: None,
            last_measure: None,
            snap_tolerance_m: DEFAULT_AUTHORING_SNAP_TOLERANCE_M,
            wall_location_line: WallLocationLine::Centerline,
            alignment_guides: Vec::new(),
        }
    }
}

impl AuthoringSession {
    /// Computes orthogonal (`0°` / `90°`) and existing-endpoint alignment guides for `cursor`
    /// within `tolerance_m`, updating and returning [`Self::alignment_guides`].
    pub fn compute_alignment_guides(
        &mut self,
        graph: &PigGraph,
        cursor: [f64; 3],
        tolerance_m: f64,
    ) -> &[AlignmentGuide] {
        self.alignment_guides.clear();
        if !cursor.iter().all(|v| v.is_finite()) || !tolerance_m.is_finite() || tolerance_m <= 0.0 {
            return &self.alignment_guides;
        }

        if let Some(p0) = self.pending_start {
            if (cursor[1] - p0[1]).abs() <= tolerance_m && (cursor[0] - p0[0]).abs() > 1e-4 {
                self.alignment_guides.push(AlignmentGuide {
                    start_m: p0,
                    end_m: [cursor[0], p0[1], p0[2]],
                    label: "Ortho X (0°)".to_owned(),
                });
            }
            if (cursor[0] - p0[0]).abs() <= tolerance_m && (cursor[1] - p0[1]).abs() > 1e-4 {
                self.alignment_guides.push(AlignmentGuide {
                    start_m: p0,
                    end_m: [p0[0], cursor[1], p0[2]],
                    label: "Ortho Y (90°)".to_owned(),
                });
            }
        }

        let mut refs: Vec<[f64; 3]> = Vec::new();
        for node in graph.nodes().values() {
            match &node.payload {
                NodePayload::BoxSolid { origin, size } => {
                    refs.push([origin[0], origin[1], origin[2]]);
                    refs.push([origin[0] + size[0], origin[1] + size[1], origin[2]]);
                    refs.push([
                        origin[0] + size[0] * 0.5,
                        origin[1] + size[1] * 0.5,
                        origin[2],
                    ]);
                }
                NodePayload::CylinderSolid { origin, .. } => refs.push(*origin),
                NodePayload::GridAxis { start, end, .. } => {
                    refs.push([start[0], start[1], cursor[2]]);
                    refs.push([end[0], end[1], cursor[2]]);
                }
                NodePayload::CustomJson(val) => {
                    if let (Some(s), Some(e)) = (
                        val.get("start").and_then(serde_json::Value::as_array),
                        val.get("end").and_then(serde_json::Value::as_array),
                    ) && s.len() >= 2
                        && e.len() >= 2
                        && let (Some(sx), Some(sy), Some(ex), Some(ey)) =
                            (s[0].as_f64(), s[1].as_f64(), e[0].as_f64(), e[1].as_f64())
                    {
                        refs.push([sx, sy, cursor[2]]);
                        refs.push([ex, ey, cursor[2]]);
                    } else if let Some(arr) =
                        val.get("origin").and_then(serde_json::Value::as_array)
                        && arr.len() >= 3
                        && let (Some(ox), Some(oy), Some(oz)) =
                            (arr[0].as_f64(), arr[1].as_f64(), arr[2].as_f64())
                    {
                        refs.push([ox, oy, oz]);
                    }
                }
                _ => {}
            }
        }

        let mut best_x: Option<(f64, f64, [f64; 3])> = None;
        let mut best_y: Option<(f64, f64, [f64; 3])> = None;
        for pt in refs {
            if !pt.iter().all(|v| v.is_finite()) {
                continue;
            }
            let dx = (cursor[0] - pt[0]).abs();
            let dy = (cursor[1] - pt[1]).abs();
            if dx <= tolerance_m && dy > 1e-3 {
                let replace = match best_x {
                    None => true,
                    Some((bdx, bdy, _)) => dx < bdx || ((dx - bdx).abs() < 1e-9 && dy < bdy),
                };
                if replace {
                    best_x = Some((dx, dy, pt));
                }
            }
            if dy <= tolerance_m && dx > 1e-3 {
                let replace = match best_y {
                    None => true,
                    Some((bdy, bdx, _)) => dy < bdy || ((dy - bdy).abs() < 1e-9 && dx < bdx),
                };
                if replace {
                    best_y = Some((dy, dx, pt));
                }
            }
        }

        if let Some((_, _, pt)) = best_x {
            self.alignment_guides.push(AlignmentGuide {
                start_m: [pt[0], pt[1], cursor[2]],
                end_m: [pt[0], cursor[1], cursor[2]],
                label: "Align X".to_owned(),
            });
        }
        if let Some((_, _, pt)) = best_y {
            self.alignment_guides.push(AlignmentGuide {
                start_m: [pt[0], pt[1], cursor[2]],
                end_m: [cursor[0], pt[1], cursor[2]],
                label: "Align Y".to_owned(),
            });
        }

        &self.alignment_guides
    }
}

/// Intersects a world-space [`Ray3`] with the horizontal work plane `z = plane_z_m`.
///
/// Returns `None` when the ray is parallel to the plane (`|dz| < 1e-9`), intersects behind the
/// ray origin (`t < 0`), or any coordinate is non-finite.
#[must_use]
pub fn ray_intersect_z_plane(ray: &Ray3, plane_z_m: f64) -> Option<[f64; 3]> {
    if !plane_z_m.is_finite()
        || !ray.origin.iter().all(|v| v.is_finite())
        || !ray.direction.iter().all(|v| v.is_finite())
    {
        return None;
    }
    let dz = ray.direction[2];
    if dz.abs() < 1e-9 {
        return None;
    }
    let t = (plane_z_m - ray.origin[2]) / dz;
    if !t.is_finite() || t < 0.0 {
        return None;
    }
    let hit = [
        ray.origin[0] + t * ray.direction[0],
        ray.origin[1] + t * ray.direction[1],
        plane_z_m,
    ];
    hit.iter().all(|v| v.is_finite()).then_some(hit)
}

/// Exact `f64` ray-cylinder nearest-point snap over active RTE [`PointCloudTilePayload`] tiles.
///
/// Reconstructs each candidate point relative to `ray.origin` in double precision
/// (`(tile.tile_origin_m - ray.origin) + f64::from(pos_rel)`) so geodetic coordinates (such as
/// UTM `500_000 m / 4_500_000 m`) maintain sub-millimeter accuracy.
///
/// Returns `Some((world_xyz_m, perpendicular_distance_m))` for the closest point inside the
/// forward ray cylinder of radius `cylinder_radius_m`, or `None` when no point qualifies.
#[must_use]
pub fn snap_ray_to_point_cloud(
    ray: &Ray3,
    tiles: &[Arc<PointCloudTilePayload>],
    cylinder_radius_m: f64,
) -> Option<([f64; 3], f64)> {
    if tiles.is_empty()
        || !cylinder_radius_m.is_finite()
        || cylinder_radius_m <= 0.0
        || !ray.origin.iter().all(|v| v.is_finite())
        || !ray.direction.iter().all(|v| v.is_finite())
    {
        return None;
    }

    let dir_len = (ray.direction[0] * ray.direction[0]
        + ray.direction[1] * ray.direction[1]
        + ray.direction[2] * ray.direction[2])
        .sqrt();
    if !dir_len.is_finite() || dir_len <= 1e-12 {
        return None;
    }
    let dir = [
        ray.direction[0] / dir_len,
        ray.direction[1] / dir_len,
        ray.direction[2] / dir_len,
    ];
    let radius_sq = cylinder_radius_m * cylinder_radius_m;

    let mut best_perp_sq = f64::INFINITY;
    let mut best_t = f64::INFINITY;
    let mut best_world: Option<[f64; 3]> = None;

    for tile in tiles {
        let origin_rel = [
            tile.tile_origin_m[0] - ray.origin[0],
            tile.tile_origin_m[1] - ray.origin[1],
            tile.tile_origin_m[2] - ray.origin[2],
        ];
        for v in &tile.vertices {
            let lx = f64::from(v.pos_rel[0]);
            let ly = f64::from(v.pos_rel[1]);
            let lz = f64::from(v.pos_rel[2]);
            let vx = origin_rel[0] + lx;
            let vy = origin_rel[1] + ly;
            let vz = origin_rel[2] + lz;
            let t = vx * dir[0] + vy * dir[1] + vz * dir[2];
            if !t.is_finite() || t < 0.0 {
                continue;
            }
            let px = vx - t * dir[0];
            let py = vy - t * dir[1];
            let pz = vz - t * dir[2];
            let perp_sq = px * px + py * py + pz * pz;
            if perp_sq <= radius_sq
                && (perp_sq + 1e-12 < best_perp_sq
                    || ((perp_sq - best_perp_sq).abs() <= 1e-12 && t < best_t))
            {
                best_perp_sq = perp_sq;
                best_t = t;
                best_world = Some([
                    tile.tile_origin_m[0] + lx,
                    tile.tile_origin_m[1] + ly,
                    tile.tile_origin_m[2] + lz,
                ]);
            }
        }
    }

    best_world.map(|pt| (pt, best_perp_sq.sqrt()))
}

impl AppState {
    /// Returns the active horizontal work-plane elevation `z` in meters.
    ///
    /// Uses the currently selected `Level` datum elevation when a level is selected, otherwise
    /// falls back to the lowest `Level` datum in the graph, or `0.0` when no level exists.
    #[must_use]
    pub fn active_level_z_m(&self) -> f64 {
        for &id in &self.selected {
            if let Some(node) = self.bus.graph().get(id)
                && let NodePayload::Level { elevation_m, .. } = node.payload
                && elevation_m.is_finite()
            {
                return elevation_m;
            }
        }
        self.lowest_level_datum().map_or(0.0, |(_, z)| z)
    }

    /// Dispatches a viewport pointer click at pixel `(x_px, y_px)` under the active [`AuthoringTool`].
    ///
    /// In [`AuthoringTool::Select`] mode, performs BVH ray-picking selection via [`Self::pick_at`].
    /// In all other authoring modes, casts `camera.screen_to_world_ray`, checks 3D point-cloud
    /// ray-cylinder snapping when enabled, otherwise intersects the active horizontal work plane
    /// (`z = self.active_level_z_m()`), and forwards the hit point to
    /// [`Self::handle_viewport_world_click`].
    pub fn handle_viewport_pixel_click(
        &mut self,
        x_px: f64,
        y_px: f64,
    ) -> Result<String, AppError> {
        if self.authoring.active_tool == AuthoringTool::Select {
            let _ = self.pick_at(x_px, y_px)?;
            return Ok(self.status_message.clone());
        }

        let (w, h) = self.viewport_size;
        let ray = self.camera.screen_to_world_ray(
            x_px,
            y_px,
            f64::from(w.max(1)),
            f64::from(h.max(1)),
        )?;

        if self.snaps_enabled
            && self.snap_mask.point_cloud
            && !self.point_cloud_tiles.is_empty()
            && self.authoring.snap_tolerance_m.is_finite()
            && self.authoring.snap_tolerance_m > 0.0
            && let Some((pc_point, pc_dist)) = snap_ray_to_point_cloud(
                &ray,
                &self.point_cloud_tiles,
                self.authoring.snap_tolerance_m,
            )
        {
            let snap = SnapCandidate {
                kind: SnapKind::PointCloud,
                point: pc_point,
                distance_m: pc_dist,
                source_node: None,
                secondary_node: None,
            };
            return self.dispatch_world_click_with_snap(pc_point, Some(snap));
        }

        let plane_z = if self.authoring.active_tool == AuthoringTool::PlaceFamily {
            self.placement_level_z_m()
        } else {
            self.active_level_z_m()
        };
        let hit = ray_intersect_z_plane(&ray, plane_z).ok_or_else(|| {
            AppError::InvalidInput(format!(
                "viewport ray does not intersect work plane z = {plane_z:.2} m"
            ))
        })?;
        self.handle_viewport_world_click(hit)
    }

    /// Updates [`AuthoringSession::preview_cursor`] by checking 3D point-cloud snapping or
    /// intersecting the pointer ray with the active family placement level plane
    /// (`z = self.placement_level_z_m()`).
    pub fn update_family_preview_cursor(&mut self, x_px: f64, y_px: f64) -> Option<[f64; 3]> {
        if self.authoring.active_tool != AuthoringTool::PlaceFamily {
            return None;
        }
        let (w, h) = self.viewport_size;
        let ray = self
            .camera
            .screen_to_world_ray(x_px, y_px, f64::from(w.max(1)), f64::from(h.max(1)))
            .ok()?;
        let tol = if self.snaps_enabled {
            self.authoring.snap_tolerance_m
        } else {
            0.15
        };
        if self.snaps_enabled
            && self.snap_mask.point_cloud
            && !self.point_cloud_tiles.is_empty()
            && let Some((pc_point, pc_dist)) =
                snap_ray_to_point_cloud(&ray, &self.point_cloud_tiles, tol)
        {
            self.authoring.last_snap = Some(SnapCandidate {
                kind: SnapKind::PointCloud,
                point: pc_point,
                distance_m: pc_dist,
                source_node: None,
                secondary_node: None,
            });
            self.authoring.preview_cursor = Some(pc_point);
            let _ = self
                .authoring
                .compute_alignment_guides(self.bus.graph(), pc_point, tol);
            return Some(pc_point);
        }
        let hit = ray_intersect_z_plane(&ray, self.placement_level_z_m())?;
        self.authoring.preview_cursor = Some(hit);
        let _ = self
            .authoring
            .compute_alignment_guides(self.bus.graph(), hit, tol);
        Some(hit)
    }

    /// Updates [`AuthoringSession::preview_cursor`] and [`AuthoringSession::alignment_guides`]
    /// for active non-`Select` authoring tools during pointer hover.
    pub fn update_authoring_preview_cursor(&mut self, x_px: f64, y_px: f64) -> Option<[f64; 3]> {
        let tool = self.authoring.active_tool;
        if tool == AuthoringTool::Select {
            return None;
        }
        if tool == AuthoringTool::PlaceFamily {
            return self.update_family_preview_cursor(x_px, y_px);
        }
        let (w, h) = self.viewport_size;
        let ray = self
            .camera
            .screen_to_world_ray(x_px, y_px, f64::from(w.max(1)), f64::from(h.max(1)))
            .ok()?;
        let tol = if self.snaps_enabled {
            self.authoring.snap_tolerance_m
        } else {
            0.15
        };
        if self.snaps_enabled
            && self.snap_mask.point_cloud
            && !self.point_cloud_tiles.is_empty()
            && let Some((pc_point, pc_dist)) =
                snap_ray_to_point_cloud(&ray, &self.point_cloud_tiles, tol)
        {
            self.authoring.last_snap = Some(SnapCandidate {
                kind: SnapKind::PointCloud,
                point: pc_point,
                distance_m: pc_dist,
                source_node: None,
                secondary_node: None,
            });
            self.authoring.preview_cursor = Some(pc_point);
            let _ = self
                .authoring
                .compute_alignment_guides(self.bus.graph(), pc_point, tol);
            return Some(pc_point);
        }
        let hit = ray_intersect_z_plane(&ray, self.active_level_z_m())?;
        self.authoring.preview_cursor = Some(hit);
        let _ = self
            .authoring
            .compute_alignment_guides(self.bus.graph(), hit, tol);
        Some(hit)
    }

    /// Activates `tool`, clears any pending two-click anchor, and updates the status message.
    pub fn set_authoring_tool(&mut self, tool: AuthoringTool) {
        self.authoring.active_tool = tool;
        self.authoring.pending_start = None;
        self.authoring.preview_cursor = None;
        self.authoring.alignment_guides.clear();
        if !matches!(
            tool,
            AuthoringTool::Select
                | AuthoringTool::Move
                | AuthoringTool::Copy
                | AuthoringTool::Rotate
                | AuthoringTool::Mirror
                | AuthoringTool::Array
                | AuthoringTool::Align
                | AuthoringTool::Offset
                | AuthoringTool::Trim
                | AuthoringTool::Split
                | AuthoringTool::Pin
                | AuthoringTool::Unpin
        ) {
            self.selected.clear();
            self.selected_ids.clear();
            self.recompute_overlay_states();
        }
        self.typed_dim.active = false;
        self.status_message = format!("Authoring tool: {}", tool.label());
        self.bump_overlay_revision_pub();
    }

    /// Cancels the active authoring operation (`Escape`), clearing `pending_start` and returning to [`AuthoringTool::Select`].
    pub fn cancel_authoring_tool(&mut self) {
        self.authoring.pending_start = None;
        self.authoring.preview_cursor = None;
        self.authoring.alignment_guides.clear();
        self.authoring.active_tool = AuthoringTool::Select;
        self.typed_dim.active = false;
        self.text_input_focused = false;
        self.status_message = "Authoring tool cancelled (Select)".to_owned();
        self.bump_overlay_revision_pub();
    }

    /// Processes a world-space viewport click at `raw_point` under the active [`AuthoringTool`].
    ///
    /// Snaps `raw_point` against `self.bus.graph()` using `self.authoring.snap_tolerance_m`,
    /// records `last_snap`, and dispatches single-click or two-click authoring actions.
    pub fn handle_viewport_world_click(&mut self, raw_point: [f64; 3]) -> Result<String, AppError> {
        if !raw_point.iter().all(|v| v.is_finite()) {
            return Err(AppError::InvalidInput(
                "viewport click coordinates must be finite".to_owned(),
            ));
        }

        let tolerance_m = if self.authoring.snap_tolerance_m.is_finite()
            && self.authoring.snap_tolerance_m > 0.0
        {
            self.authoring.snap_tolerance_m
        } else {
            0.0
        };

        let snap = if tolerance_m > 0.0 {
            let query = SnapQuery {
                cursor: raw_point,
                tolerance_m,
                mask: self.snap_mask,
            };
            SnapEngine::find_nearest(self.bus.graph(), &query)
        } else {
            None
        };
        let snapped = snap.map_or(raw_point, |hit| hit.point);
        self.dispatch_world_click_with_snap(snapped, snap)
    }

    fn dispatch_world_click_with_snap(
        &mut self,
        snapped: [f64; 3],
        snap: Option<SnapCandidate>,
    ) -> Result<String, AppError> {
        self.authoring.last_snap = snap;

        match self.authoring.active_tool {
            AuthoringTool::Select => {
                let msg = format!(
                    "Select click at ({:.2}, {:.2}, {:.2}) m",
                    snapped[0], snapped[1], snapped[2]
                );
                self.status_message = msg.clone();
                Ok(msg)
            }
            AuthoringTool::DrawWall => self.handle_draw_wall_click(snapped),
            AuthoringTool::PlaceColumn => {
                self.place_authoring_family("col-rc-rect", "400x400", snapped, false)
            }
            AuthoringTool::PlaceBeam => {
                self.place_authoring_family("beam-rc-rect", "300x600", snapped, false)
            }
            AuthoringTool::PlaceDoor => {
                self.place_authoring_family("door-single-flush", "900x2100", snapped, true)
            }
            AuthoringTool::PlaceWindow => {
                self.place_authoring_family("window-casement", "1200x1500", snapped, true)
            }
            AuthoringTool::PlaceFamily => {
                let family_id = self.active_family_id.clone();
                let (type_id, hosted) = match self.family_catalog.family(&family_id) {
                    Some(def) => {
                        let resolved_type = if !self.active_family_type_id.is_empty()
                            && def.types.contains_key(&self.active_family_type_id)
                        {
                            self.active_family_type_id.clone()
                        } else {
                            def.types.keys().next().cloned().unwrap_or_default()
                        };
                        (resolved_type, def.hosted)
                    }
                    None => (self.active_family_type_id.clone(), false),
                };
                let overrides = self.family_param_overrides.clone();
                self.place_family_with_overrides(&family_id, &type_id, snapped, hosted, overrides)
            }
            AuthoringTool::Measure => self.handle_measure_click(snapped),
            AuthoringTool::Move => self.handle_move_click(snapped),
            AuthoringTool::Copy => self.handle_copy_click(snapped),
            AuthoringTool::Rotate => self.handle_rotate_click(snapped),
            AuthoringTool::Mirror => self.handle_mirror_click(snapped),
            AuthoringTool::Array => self.handle_array_click(snapped),
            AuthoringTool::Align => self.handle_align_click(snapped),
            AuthoringTool::Offset => self.handle_offset_click(snapped),
            AuthoringTool::Trim => self.handle_trim_click(snapped),
            AuthoringTool::Split => self.handle_split_click(snapped),
            AuthoringTool::Pin => self.handle_pin_click(false),
            AuthoringTool::Unpin => self.handle_pin_click(true),
            AuthoringTool::PlaceBrace => {
                self.place_authoring_family("struct-steel-brace", "shs-150x10", snapped, false)
            }
            AuthoringTool::PlaceFooting => {
                self.place_authoring_family("struct-pad-footing", "2000x2000", snapped, false)
            }
            AuthoringTool::PlaceSlab => self.handle_place_slab_click(snapped),
            AuthoringTool::PlaceRebar => self.handle_place_rebar_click(snapped),
            AuthoringTool::PlaceOpening => self.handle_place_opening_click(snapped),
            AuthoringTool::PlaceGrid => self.handle_place_grid_click(snapped),
            AuthoringTool::PlaceLevel => self.handle_place_level_click(snapped),
            AuthoringTool::AssignSupports => self.handle_assign_supports_click(snapped),
            AuthoringTool::AssignLoads => self.handle_assign_loads_click(snapped),
        }
    }

    fn handle_draw_wall_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let Some(start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Draw Wall: start set at ({:.2}, {:.2}) m — click end point",
                snapped[0], snapped[1]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let dx = snapped[0] - start[0];
        let dy = snapped[1] - start[1];
        if dx.hypot(dy) < MIN_WALL_LENGTH_M {
            return Err(AppError::InvalidInput(
                "wall start and end points must differ by at least 0.1 mm".to_owned(),
            ));
        }

        let name = format!("Wall-{}", self.next_node_id().get());
        let location_line = self.authoring.wall_location_line;
        let wall_id = self.create_wall_with_location_line(
            &name,
            [start[0], start[1]],
            [snapped[0], snapped[1]],
            DEFAULT_WALL_HEIGHT_M,
            DEFAULT_WALL_THICKNESS_M,
            location_line,
        )?;
        self.authoring.pending_start = None;
        self.authoring.alignment_guides.clear();
        let msg = format!(
            "Created wall '{name}' (#{}) from ({:.2}, {:.2}) to ({:.2}, {:.2}) m",
            wall_id.get(),
            start[0],
            start[1],
            snapped[0],
            snapped[1]
        );
        self.status_message = msg.clone();
        Ok(msg)
    }

    /// Places a parametric family instance at `origin` with explicit parameter `overrides`.
    pub fn place_family_with_overrides(
        &mut self,
        family_id: &str,
        type_id: &str,
        origin: [f64; 3],
        hosted: bool,
        overrides: BTreeMap<String, FamilyParamValue>,
    ) -> Result<String, AppError> {
        let host_node_id = if hosted {
            self.find_wall_host_node(origin)
        } else {
            None
        };
        let ts = self.alloc_timestamp();
        let level_id = self.placement_level_node_id();
        let placed_origin = if self.placement_offset_mm == 0 {
            origin
        } else {
            [
                origin[0],
                origin[1],
                origin[2] + f64::from(self.placement_offset_mm) * 0.001,
            ]
        };
        let rotation_rad = f64::from(self.placement_rotation_deg % 360).to_radians();
        let spec = PlaceInstanceSpec {
            node_id: Some(self.next_node_id()),
            name: None,
            family_id: family_id.to_owned(),
            type_id: type_id.to_owned(),
            host_node_id,
            level_id,
            origin: placed_origin,
            rotation_rad,
            flipped: false,
            instance_overrides: overrides,
            phase: None,
            adaptive_points: Vec::new(),
        };
        let (record, instance) =
            self.family_catalog
                .place_instance(&mut self.bus, spec, ActorId::new("author"), ts)?;
        let msg = format!(
            "Placed {family_id}:{type_id} (#{}) at ({:.2}, {:.2}, {:.2}) m",
            instance.node_id.get(),
            placed_origin[0],
            placed_origin[1],
            placed_origin[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(instance.node_id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn place_authoring_family(
        &mut self,
        family_id: &str,
        type_id: &str,
        origin: [f64; 3],
        hosted: bool,
    ) -> Result<String, AppError> {
        self.place_family_with_overrides(family_id, type_id, origin, hosted, BTreeMap::new())
    }

    fn handle_measure_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let Some(start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Measure: start set at ({:.2}, {:.2}, {:.2}) m — click end point",
                snapped[0], snapped[1], snapped[2]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let result = measure_between(start, snapped)?;
        self.authoring.last_measure = Some(result);
        self.authoring.pending_start = None;
        let msg = format!(
            "Distance: {:.3} m (horizontal {:.3} m, angle {:.2} deg)",
            result.distance_m, result.horizontal_m, result.angle_xy_deg
        );
        self.status_message = msg.clone();
        self.bump_overlay_revision_pub();
        Ok(msg)
    }

    fn handle_move_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        if self.selected.is_empty() {
            return Err(AppError::NoSelection);
        }

        let Some(start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Move: base point set at ({:.2}, {:.2}, {:.2}) m — click target point",
                snapped[0], snapped[1], snapped[2]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let delta = [
            snapped[0] - start[0],
            snapped[1] - start[1],
            snapped[2] - start[2],
        ];
        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let ts = self.alloc_timestamp();
        let record = move_nodes(
            &mut self.bus,
            &self.pin_registry,
            &nodes,
            delta,
            ActorId::new("author"),
            ts,
        )?;
        self.authoring.pending_start = None;
        let msg = format!(
            "Moved {} node(s) by ({:.2}, {:.2}, {:.2}) m",
            nodes.len(),
            delta[0],
            delta[1],
            delta[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        Ok(msg)
    }

    fn handle_copy_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        if self.selected.is_empty() {
            return Err(AppError::NoSelection);
        }

        let Some(start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Copy: base point set at ({:.2}, {:.2}, {:.2}) m — click target point",
                snapped[0], snapped[1], snapped[2]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let delta = [
            snapped[0] - start[0],
            snapped[1] - start[1],
            snapped[2] - start[2],
        ];
        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let ts = self.alloc_timestamp();
        let (record, created) =
            copy_nodes(&mut self.bus, &nodes, delta, ActorId::new("author"), ts)?;
        self.authoring.pending_start = None;
        let msg = format!(
            "Copied {} node(s) by ({:.2}, {:.2}, {:.2}) m",
            created.len(),
            delta[0],
            delta[1],
            delta[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        if let Some(&first_created) = created.first() {
            self.select_node(Some(first_created));
        }
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_rotate_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        if self.selected.is_empty() {
            return Err(AppError::NoSelection);
        }

        let Some(pivot) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Rotate: pivot set at ({:.2}, {:.2}) m — click direction point",
                snapped[0], snapped[1]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let dx = snapped[0] - pivot[0];
        let dy = snapped[1] - pivot[1];
        let angle_rad = if dx.hypot(dy) < 1e-6 {
            FRAC_PI_2
        } else {
            dy.atan2(dx)
        };
        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let ts = self.alloc_timestamp();
        let record = rotate_nodes(
            &mut self.bus,
            &self.pin_registry,
            &nodes,
            [pivot[0], pivot[1]],
            angle_rad,
            ActorId::new("author"),
            ts,
        )?;
        self.authoring.pending_start = None;
        let msg = format!(
            "Rotated {} node(s) by {:.1} deg around ({:.2}, {:.2}) m",
            nodes.len(),
            angle_rad.to_degrees(),
            pivot[0],
            pivot[1]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_mirror_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        if self.selected.is_empty() {
            return Err(AppError::NoSelection);
        }

        let Some(axis_start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Mirror: axis start set at ({:.2}, {:.2}) m — click axis end point",
                snapped[0], snapped[1]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let ts = self.alloc_timestamp();
        let (record, created) = mirror_nodes(
            &mut self.bus,
            &self.pin_registry,
            &nodes,
            [axis_start[0], axis_start[1]],
            [snapped[0], snapped[1]],
            true,
            ActorId::new("author"),
            ts,
        )?;
        self.authoring.pending_start = None;
        let msg = format!("Mirrored {} node(s) across picked axis", created.len());
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        if let Some(&first_created) = created.first() {
            self.select_node(Some(first_created));
        }
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_array_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        if self.selected.is_empty() {
            return Err(AppError::NoSelection);
        }

        let Some(start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Array: base point set at ({:.2}, {:.2}, {:.2}) m — click step offset",
                snapped[0], snapped[1], snapped[2]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let step = [
            snapped[0] - start[0],
            snapped[1] - start[1],
            snapped[2] - start[2],
        ];
        if step[0].hypot(step[1]).hypot(step[2]) < 1e-6 {
            return Err(AppError::InvalidInput(
                "linear array step must be non-zero".to_owned(),
            ));
        }
        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let ts = self.alloc_timestamp();
        let (record, created) =
            linear_array(&mut self.bus, &nodes, step, 3, ActorId::new("author"), ts)?;
        self.authoring.pending_start = None;
        let msg = format!(
            "Created linear array of {} node(s) (step {:.2}, {:.2}, {:.2} m)",
            created.len(),
            step[0],
            step[1],
            step[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        if let Some(&first_created) = created.first() {
            self.select_node(Some(first_created));
        }
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_align_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        if self.selected.is_empty() {
            return Err(AppError::NoSelection);
        }

        let (target_node, source_nodes): (NodeId, Vec<NodeId>) = if self.selected_ids.len() >= 2 {
            (self.selected_ids[0], self.selected_ids[1..].to_vec())
        } else {
            let src_id = self
                .selected_ids
                .first()
                .copied()
                .or_else(|| self.selected.iter().next().copied())
                .ok_or(AppError::NoSelection)?;
            let target = self
                .find_nearest_geometric_node_excluding(snapped, src_id)
                .ok_or_else(|| {
                    AppError::InvalidInput(
                        "Align: no reference element found to align against".to_owned(),
                    )
                })?;
            (target, vec![src_id])
        };

        let axis = match self.bus.graph().get(target_node).map(|n| &n.payload) {
            Some(
                NodePayload::BoxSolid { origin, .. } | NodePayload::CylinderSolid { origin, .. },
            ) => {
                if (snapped[0] - origin[0]).abs() >= (snapped[1] - origin[1]).abs() {
                    AlignAxis::MinX
                } else {
                    AlignAxis::MinY
                }
            }
            _ => AlignAxis::MinX,
        };

        let ts = self.alloc_timestamp();
        let (record, constraints) = align_nodes(
            &mut self.bus,
            &self.pin_registry,
            target_node,
            &source_nodes,
            axis,
            false,
            ActorId::new("author"),
            ts,
        )?;
        let msg = format!(
            "Aligned {} node(s) to #{} along {axis:?}",
            constraints.len(),
            target_node.get()
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_offset_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let (wall_id, start, end) = self.find_custom_wall_node(snapped).ok_or_else(|| {
            AppError::InvalidInput("Offset: select or draw a parametric wall first".to_owned())
        })?;

        let dx = end[0] - start[0];
        let dy = end[1] - start[1];
        let len = dx.hypot(dy);
        if len < MIN_WALL_LENGTH_M {
            return Err(AppError::InvalidInput(
                "Offset: selected wall has zero length".to_owned(),
            ));
        }
        let nx = -dy / len;
        let ny = dx / len;
        let signed_dist = (snapped[0] - start[0]) * nx + (snapped[1] - start[1]) * ny;
        let distance_m = if signed_dist.abs() < 1e-4 {
            1.0
        } else {
            signed_dist
        };

        let ts = self.alloc_timestamp();
        let (record, new_wall_id) = offset_wall(
            &mut self.bus,
            &self.pin_registry,
            wall_id,
            distance_m,
            ActorId::new("author"),
            ts,
        )?;
        let msg = format!(
            "Offset wall #{} by {:.2} m -> #{}",
            wall_id.get(),
            distance_m,
            new_wall_id.get()
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(new_wall_id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_trim_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let (wall_id, _, _) = self.find_custom_wall_node(snapped).ok_or_else(|| {
            AppError::InvalidInput("Trim: select or draw a parametric wall first".to_owned())
        })?;

        let Some(target_start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Trim/Extend: boundary start set at ({:.2}, {:.2}) m — click boundary end",
                snapped[0], snapped[1]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let ts = self.alloc_timestamp();
        let record = trim_extend_wall_to_line(
            &mut self.bus,
            &self.pin_registry,
            wall_id,
            [target_start[0], target_start[1]],
            [snapped[0], snapped[1]],
            ActorId::new("author"),
            ts,
        )?;
        self.authoring.pending_start = None;
        let msg = format!(
            "Trimmed/extended wall #{} to picked boundary",
            wall_id.get()
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_split_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let (wall_id, start, end) = self.find_custom_wall_node(snapped).ok_or_else(|| {
            AppError::InvalidInput("Split: select or draw a parametric wall first".to_owned())
        })?;

        let dx = end[0] - start[0];
        let dy = end[1] - start[1];
        let len_sq = dx * dx + dy * dy;
        let raw_t = if len_sq > 1e-12 {
            ((snapped[0] - start[0]) * dx + (snapped[1] - start[1]) * dy) / len_sq
        } else {
            0.5
        };
        let split_t = if raw_t > 0.05 && raw_t < 0.95 {
            raw_t
        } else {
            0.5
        };

        let ts = self.alloc_timestamp();
        let (record, [seg_a, seg_b]) = split_wall_at(
            &mut self.bus,
            &self.pin_registry,
            wall_id,
            split_t,
            ActorId::new("author"),
            ts,
        )?;
        let msg = format!(
            "Split wall #{} at t={:.2} into #{} and #{}",
            wall_id.get(),
            split_t,
            seg_a.get(),
            seg_b.get()
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(seg_a));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_pin_click(&mut self, force_unpin: bool) -> Result<String, AppError> {
        if self.selected.is_empty() {
            let label = if force_unpin { "Unpin" } else { "Pin" };
            let msg = format!("{label}: select element(s) first");
            self.status_message = msg.clone();
            return Ok(msg);
        }
        let nodes: Vec<NodeId> = self.selected.iter().copied().collect();
        let mut pinned_count = 0usize;
        let mut unpinned_count = 0usize;
        for id in nodes {
            if force_unpin {
                if self.pin_registry.unpin(id) {
                    unpinned_count += 1;
                }
            } else if self.pin_registry.is_pinned(id) {
                self.pin_registry.unpin(id);
                unpinned_count += 1;
            } else {
                self.pin_registry.pin(id);
                pinned_count += 1;
            }
        }
        let msg = if force_unpin {
            format!("Unpinned {unpinned_count} node(s)")
        } else {
            format!("Pin updated: {pinned_count} pinned, {unpinned_count} unpinned")
        };
        self.status_message = msg.clone();
        self.bump_overlay_revision_pub();
        Ok(msg)
    }

    fn handle_place_slab_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let Some(corner_a) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Place Slab: first corner set at ({:.2}, {:.2}) m — click opposite corner",
                snapped[0], snapped[1]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        let min_x = corner_a[0].min(snapped[0]);
        let min_y = corner_a[1].min(snapped[1]);
        let sx = (snapped[0] - corner_a[0]).abs().max(0.5);
        let sy = (snapped[1] - corner_a[1]).abs().max(0.5);
        let thickness = 0.22;
        let name = format!("Slab-{}", self.next_node_id().get());
        let slab_id =
            self.create_box_solid(&name, [min_x, min_y, corner_a[2]], [sx, sy, thickness])?;
        self.authoring.pending_start = None;
        let msg = format!(
            "Created slab '{name}' (#{}) {:.2}m × {:.2}m × {:.0}mm",
            slab_id.get(),
            sx,
            sy,
            thickness * 1000.0
        );
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_place_rebar_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let id = self.next_node_id();
        let name = format!("RebarCage-{}", id.get());
        let host_id = self.primary_selected().map(NodeId::get);
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(format!("author-rebar-{}", id.get()).as_bytes()),
            name: name.clone(),
            kind: NodeKind::SolidFeature,
            inputs: self.primary_selected().into_iter().collect(),
            anchors: Vec::new(),
            payload: NodePayload::CustomJson(json!({
                "kind": "rebar_cage",
                "origin": snapped,
                "host_node_id": host_id,
                "main_bar": "4T20",
                "links": "R10-150",
                "cover_mm": 35.0
            })),
            content_hash: ContentHash::ZERO,
        };
        let ts = self.alloc_timestamp();
        let record = self
            .bus
            .apply(ActorId::new("author"), ts, Command::UpsertNode { node })?;
        let msg = format!(
            "Placed rebar cage '{name}' (#{}) at ({:.2}, {:.2}, {:.2}) m",
            id.get(),
            snapped[0],
            snapped[1],
            snapped[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_place_opening_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let id = self.next_node_id();
        let name = format!("Opening-{}", id.get());
        let host_id = self.find_wall_host_node(snapped);
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(format!("author-opening-{}", id.get()).as_bytes()),
            name: name.clone(),
            kind: NodeKind::SolidFeature,
            inputs: host_id.into_iter().collect(),
            anchors: Vec::new(),
            payload: NodePayload::CustomJson(json!({
                "kind": "opening",
                "origin": snapped,
                "host_node_id": host_id.map(NodeId::get),
                "width_m": 1.2,
                "depth_m": 1.2,
                "height_m": 0.25
            })),
            content_hash: ContentHash::ZERO,
        };
        let ts = self.alloc_timestamp();
        let record = self
            .bus
            .apply(ActorId::new("author"), ts, Command::UpsertNode { node })?;
        let msg = format!(
            "Placed opening '{name}' (#{}) at ({:.2}, {:.2}, {:.2}) m",
            id.get(),
            snapped[0],
            snapped[1],
            snapped[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_place_grid_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let Some(start) = self.authoring.pending_start else {
            self.authoring.pending_start = Some(snapped);
            let msg = format!(
                "Place Grid: start set at ({:.2}, {:.2}) m — click end point",
                snapped[0], snapped[1]
            );
            self.status_message = msg.clone();
            self.bump_overlay_revision_pub();
            return Ok(msg);
        };

        if (snapped[0] - start[0]).hypot(snapped[1] - start[1]) < MIN_WALL_LENGTH_M {
            return Err(AppError::InvalidInput(
                "grid axis start and end points must be distinct".to_owned(),
            ));
        }

        let id = self.next_node_id();
        let existing_grids = self
            .bus
            .graph()
            .nodes()
            .values()
            .filter(|n| matches!(n.payload, NodePayload::GridAxis { .. }))
            .count();
        let label = format!("G{}", existing_grids + 1);
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(format!("author-grid-{}", id.get()).as_bytes()),
            name: format!("Grid {label}"),
            kind: NodeKind::Datum,
            inputs: Vec::new(),
            anchors: Vec::new(),
            payload: NodePayload::GridAxis {
                start: [start[0], start[1]],
                end: [snapped[0], snapped[1]],
                label: label.clone(),
            },
            content_hash: ContentHash::ZERO,
        };
        let ts = self.alloc_timestamp();
        let record = self
            .bus
            .apply(ActorId::new("author"), ts, Command::UpsertNode { node })?;
        self.authoring.pending_start = None;
        let msg = format!(
            "Created Grid '{label}' (#{}) from ({:.2}, {:.2}) to ({:.2}, {:.2}) m",
            id.get(),
            start[0],
            start[1],
            snapped[0],
            snapped[1]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_place_level_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let existing_levels = self
            .bus
            .graph()
            .nodes()
            .values()
            .filter(|n| matches!(n.payload, NodePayload::Level { .. }))
            .count();
        let name = format!("Level {:02}", existing_levels + 1);
        let elev = snapped[2];
        let level_id = self.create_level(&name, elev)?;
        let msg = format!(
            "Created level '{name}' (#{}) at z = {elev:.2} m",
            level_id.get()
        );
        self.select_node(Some(level_id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_assign_supports_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let id = self.next_node_id();
        let host = self.primary_selected();
        let name = format!("Support-{}", id.get());
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(format!("author-support-{}", id.get()).as_bytes()),
            name: name.clone(),
            kind: NodeKind::SolidFeature,
            inputs: host.into_iter().collect(),
            anchors: Vec::new(),
            payload: NodePayload::CustomJson(json!({
                "kind": "structural_support",
                "support_type": "Pinned",
                "restraints": [true, true, true, false, false, false],
                "host_node_id": host.map(NodeId::get),
                "origin": snapped
            })),
            content_hash: ContentHash::ZERO,
        };
        let ts = self.alloc_timestamp();
        let record = self
            .bus
            .apply(ActorId::new("author"), ts, Command::UpsertNode { node })?;
        let msg = format!(
            "Assigned Pinned support '{name}' (#{}) at ({:.2}, {:.2}, {:.2}) m",
            id.get(),
            snapped[0],
            snapped[1],
            snapped[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn handle_assign_loads_click(&mut self, snapped: [f64; 3]) -> Result<String, AppError> {
        let id = self.next_node_id();
        let host = self.primary_selected();
        let name = format!("Load-{}", id.get());
        let load_case = self.active_load_case.clone();
        let node = PigNode {
            id,
            guid: ElementGuid::from_seed(format!("author-load-{}", id.get()).as_bytes()),
            name: name.clone(),
            kind: NodeKind::SolidFeature,
            inputs: host.into_iter().collect(),
            anchors: Vec::new(),
            payload: NodePayload::CustomJson(json!({
                "kind": "structural_load",
                "load_case": load_case,
                "load_type": "GravityPoint",
                "force_kn": [0.0, 0.0, -50.0],
                "host_node_id": host.map(NodeId::get),
                "origin": snapped
            })),
            content_hash: ContentHash::ZERO,
        };
        let ts = self.alloc_timestamp();
        let record = self
            .bus
            .apply(ActorId::new("author"), ts, Command::UpsertNode { node })?;
        let msg = format!(
            "Assigned gravity load '{name}' (#{}) at ({:.2}, {:.2}, {:.2}) m",
            id.get(),
            snapped[0],
            snapped[1],
            snapped[2]
        );
        self.finish_external_mutation(&record.affected_nodes, msg.clone())?;
        self.select_node(Some(id));
        self.status_message = msg.clone();
        Ok(msg)
    }

    fn find_custom_wall_node(&self, target: [f64; 3]) -> Option<(NodeId, [f64; 2], [f64; 2])> {
        let extract_endpoints = |node: &PigNode| -> Option<([f64; 2], [f64; 2])> {
            let NodePayload::CustomJson(val) = &node.payload else {
                return None;
            };
            let s = val.get("start")?.as_array()?;
            let e = val.get("end")?.as_array()?;
            if s.len() < 2 || e.len() < 2 {
                return None;
            }
            let start = [s[0].as_f64()?, s[1].as_f64()?];
            let end = [e[0].as_f64()?, e[1].as_f64()?];
            if start.iter().all(|v| v.is_finite()) && end.iter().all(|v| v.is_finite()) {
                Some((start, end))
            } else {
                None
            }
        };

        for &id in &self.selected {
            if let Some(node) = self.bus.graph().get(id)
                && let Some((s, e)) = extract_endpoints(node)
            {
                return Some((id, s, e));
            }
        }

        let mut best: Option<(f64, NodeId, [f64; 2], [f64; 2])> = None;
        for (&id, node) in self.bus.graph().nodes() {
            let Some((s, e)) = extract_endpoints(node) else {
                continue;
            };
            let mx = 0.5 * (s[0] + e[0]);
            let my = 0.5 * (s[1] + e[1]);
            let d2 = (mx - target[0]).powi(2) + (my - target[1]).powi(2);
            match best {
                None => best = Some((d2, id, s, e)),
                Some((bd, bid, _, _)) if d2 < bd || ((d2 - bd).abs() < 1e-12 && id < bid) => {
                    best = Some((d2, id, s, e));
                }
                _ => {}
            }
        }
        best.map(|(_, id, s, e)| (id, s, e))
    }

    fn find_nearest_geometric_node_excluding(
        &self,
        target: [f64; 3],
        excluded: NodeId,
    ) -> Option<NodeId> {
        let mut best: Option<(f64, NodeId)> = None;
        for (&id, node) in self.bus.graph().nodes() {
            if id == excluded {
                continue;
            }
            let center = match &node.payload {
                NodePayload::BoxSolid { origin, size } => [
                    origin[0] + size[0] * 0.5,
                    origin[1] + size[1] * 0.5,
                    origin[2] + size[2] * 0.5,
                ],
                NodePayload::CylinderSolid { origin, height, .. } => {
                    [origin[0], origin[1], origin[2] + height * 0.5]
                }
                _ => continue,
            };
            let d2 = (center[0] - target[0]).powi(2)
                + (center[1] - target[1]).powi(2)
                + (center[2] - target[2]).powi(2);
            match best {
                None => best = Some((d2, id)),
                Some((bd, bid)) if d2 < bd || ((d2 - bd).abs() < 1e-12 && id < bid) => {
                    best = Some((d2, id));
                }
                _ => {}
            }
        }
        best.map(|(_, id)| id)
    }

    fn find_wall_host_node(&self, target: [f64; 3]) -> Option<NodeId> {
        let is_wall = |node: &aecr_pig::PigNode| -> bool {
            node.name.to_ascii_lowercase().contains("wall")
                || matches!(
                    &node.payload,
                    NodePayload::CustomJson(val)
                        if val
                            .get("kind")
                            .or_else(|| val.get("category"))
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|tag| tag.to_ascii_lowercase().contains("wall"))
                )
        };

        if let Some(selected_wall) = self
            .selected
            .iter()
            .copied()
            .find(|&id| self.bus.graph().get(id).is_some_and(is_wall))
        {
            return Some(selected_wall);
        }

        // Auto-pick nearest wall in the graph (deterministic tie-break by NodeId).
        let mut best_wall: Option<(f64, NodeId)> = None;
        for (&id, node) in self.bus.graph().nodes() {
            if !is_wall(node) {
                continue;
            }
            let dist_sq = match &node.payload {
                NodePayload::BoxSolid { origin, size } => {
                    let cx = origin[0] + size[0] * 0.5;
                    let cy = origin[1] + size[1] * 0.5;
                    let cz = origin[2] + size[2] * 0.5;
                    let dx = cx - target[0];
                    let dy = cy - target[1];
                    let dz = cz - target[2];
                    dx * dx + dy * dy + dz * dz
                }
                _ => f64::MAX,
            };
            match best_wall {
                None => best_wall = Some((dist_sq, id)),
                Some((best_d, best_id))
                    if dist_sq < best_d || ((dist_sq - best_d).abs() < 1e-12 && id < best_id) =>
                {
                    best_wall = Some((dist_sq, id));
                }
                _ => {}
            }
        }
        best_wall
            .map(|(_, id)| id)
            .or_else(|| self.primary_selected())
    }
}

#[cfg(test)]
mod tests {
    use aecr_pig::{NodeId, NodePayload};

    use super::AuthoringTool;
    use crate::error::AppError;
    use crate::state::AppState;

    #[test]
    fn draw_wall_two_clicks_commits_undoable_wall_and_clears_pending() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        let before_count = state.bus.graph().nodes().len();

        state.set_authoring_tool(AuthoringTool::DrawWall);
        assert_eq!(state.authoring.active_tool, AuthoringTool::DrawWall);
        assert_eq!(state.authoring.pending_start, None);

        let first = state.handle_viewport_world_click([1.0, 2.0, 0.0])?;
        assert!(first.contains("start set"));
        assert_eq!(state.authoring.pending_start, Some([1.0, 2.0, 0.0]));

        let second = state.handle_viewport_world_click([5.0, 2.0, 0.0])?;
        assert!(second.contains("Created wall"));
        assert_eq!(state.authoring.pending_start, None);
        assert_eq!(state.bus.graph().nodes().len(), before_count + 1);

        state.undo()?;
        assert_eq!(state.bus.graph().nodes().len(), before_count);
        Ok(())
    }

    #[test]
    fn place_column_single_click_places_rc_column_at_snapped_point() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let before_count = state.bus.graph().nodes().len();

        state.set_authoring_tool(AuthoringTool::PlaceColumn);
        let msg = state.handle_viewport_world_click([4.02, 0.01, 0.0])?;
        assert!(msg.contains("col-rc-rect:400x400"));
        assert_eq!(state.bus.graph().nodes().len(), before_count + 1);
        assert!(state.authoring.last_snap.is_some());
        Ok(())
    }

    #[test]
    fn measure_two_clicks_records_last_measure_and_clears_pending() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        state.set_authoring_tool(AuthoringTool::Measure);

        let _ = state.handle_viewport_world_click([0.0, 0.0, 0.0])?;
        assert_eq!(state.authoring.pending_start, Some([0.0, 0.0, 0.0]));

        let msg = state.handle_viewport_world_click([3.0, 4.0, 0.0])?;
        assert!(msg.contains("5.000 m"));
        assert_eq!(state.authoring.pending_start, None);
        let Some(measure) = state.authoring.last_measure else {
            return Err(AppError::InvalidInput("expected last_measure".to_owned()));
        };
        assert!((measure.distance_m - 5.0).abs() < 1e-9);
        assert!((measure.horizontal_m - 5.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn move_two_clicks_translates_selected_and_respects_pin_registry() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        let col_id = NodeId(14);
        state.select_node(Some(col_id));

        let orig_origin = match state.bus.graph().get(col_id).map(|n| &n.payload) {
            Some(
                NodePayload::BoxSolid { origin, .. } | NodePayload::CylinderSolid { origin, .. },
            ) => *origin,
            _ => {
                return Err(AppError::InvalidInput(
                    "expected solid payload for NodeId(14)".to_owned(),
                ));
            }
        };

        state.set_authoring_tool(AuthoringTool::Move);
        let _ = state.handle_viewport_world_click([1.0, 1.0, 0.0])?;
        let msg = state.handle_viewport_world_click([2.5, 3.0, 0.0])?;
        assert!(msg.contains("Moved 1 node(s)"));
        assert_eq!(state.authoring.pending_start, None);

        let moved_origin = match state.bus.graph().get(col_id).map(|n| &n.payload) {
            Some(
                NodePayload::BoxSolid { origin, .. } | NodePayload::CylinderSolid { origin, .. },
            ) => *origin,
            _ => {
                return Err(AppError::InvalidInput(
                    "expected solid payload after move".to_owned(),
                ));
            }
        };
        assert!((moved_origin[0] - (orig_origin[0] + 1.5)).abs() < 1e-9);
        assert!((moved_origin[1] - (orig_origin[1] + 2.0)).abs() < 1e-9);

        // Pin node and check Move rejects translation.
        state.pin_registry.pin(col_id);
        let _ = state.handle_viewport_world_click([0.0, 0.0, 0.0])?;
        let err = state.handle_viewport_world_click([1.0, 0.0, 0.0]);
        assert!(err.is_err());
        Ok(())
    }

    #[test]
    fn cancel_clears_pending_and_resets_to_select() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        state.set_authoring_tool(AuthoringTool::DrawWall);
        let _ = state.handle_viewport_world_click([0.0, 0.0, 0.0])?;
        assert!(state.authoring.pending_start.is_some());

        state.cancel_authoring_tool();
        assert_eq!(state.authoring.active_tool, AuthoringTool::Select);
        assert_eq!(state.authoring.pending_start, None);
        Ok(())
    }

    #[test]
    fn ray_intersect_z_plane_handles_hits_elevated_planes_and_misses() -> Result<(), AppError> {
        use aecr_view::Ray3;

        use super::ray_intersect_z_plane;

        // Downward diagonal ray from (2, 3, 4) toward (6, 3, 0).
        let ray = Ray3::new([2.0, 3.0, 4.0], [1.0, 0.0, -1.0])?;
        let hit_ground = ray_intersect_z_plane(&ray, 0.0);
        let Some(p0) = hit_ground else {
            return Err(AppError::InvalidInput("expected hit on z=0".to_owned()));
        };
        assert!((p0[0] - 6.0).abs() < 1e-9);
        assert!((p0[1] - 3.0).abs() < 1e-9);
        assert!((p0[2] - 0.0).abs() < 1e-9);

        // Elevated work plane z = 2.5 m -> hit at (3.5, 3.0, 2.5).
        let Some(p_elev) = ray_intersect_z_plane(&ray, 2.5) else {
            return Err(AppError::InvalidInput("expected hit on z=2.5".to_owned()));
        };
        assert!((p_elev[0] - 3.5).abs() < 1e-9);
        assert!((p_elev[1] - 3.0).abs() < 1e-9);
        assert!((p_elev[2] - 2.5).abs() < 1e-9);

        // Plane above downward ray origin (t < 0) returns None.
        assert_eq!(ray_intersect_z_plane(&ray, 10.0), None);

        // Horizontal ray parallel to work plane returns None.
        let horizontal = Ray3::new([0.0, 0.0, 2.0], [1.0, 0.0, 0.0])?;
        assert_eq!(ray_intersect_z_plane(&horizontal, 0.0), None);

        // Non-finite plane elevation returns None.
        assert_eq!(ray_intersect_z_plane(&ray, f64::NAN), None);
        Ok(())
    }

    #[test]
    fn pixel_click_draw_wall_places_wall_on_active_work_plane() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        state.set_viewport_size(960, 600);
        let before_count = state.bus.graph().nodes().len();
        assert!((state.active_level_z_m() - 0.0).abs() < 1e-9);

        state.set_authoring_tool(AuthoringTool::DrawWall);
        let first = state.handle_viewport_pixel_click(380.0, 320.0)?;
        assert!(first.contains("start set"));
        let Some(start) = state.authoring.pending_start else {
            return Err(AppError::InvalidInput(
                "expected pending_start after first pixel click".to_owned(),
            ));
        };
        assert!((start[2] - 0.0).abs() < 1e-9);

        let second = state.handle_viewport_pixel_click(580.0, 320.0)?;
        assert!(second.contains("Created wall"));
        assert_eq!(state.authoring.pending_start, None);
        assert_eq!(state.bus.graph().nodes().len(), before_count + 1);

        state.undo()?;
        assert_eq!(state.bus.graph().nodes().len(), before_count);
        Ok(())
    }

    #[test]
    fn place_family_commits_bench_roof_stair_with_exact_undo_root_hash_parity()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        assert_eq!(state.family_catalog.families().len(), 54);

        let initial_hash = state.bus.graph().root_hash();
        let initial_count = state.bus.graph().nodes().len();

        let placements = [
            ("furn-plaza-bench", "2200-backless", [14.2, -1.8, 0.0]),
            ("roof-gable-pitched", "25deg-metal", [3.0, 2.0, 11.02]),
            ("stair-straight-rc", "1200-commercial", [8.4, 1.2, 0.25]),
        ];

        let mut hashes = vec![initial_hash];
        for (idx, (fam_id, type_id, pt)) in placements.iter().enumerate() {
            state.select_library_family(fam_id, type_id);
            assert_eq!(state.authoring.active_tool, AuthoringTool::PlaceFamily);
            assert_eq!(state.active_family_id, *fam_id);
            assert_eq!(state.active_family_type_id, *type_id);

            let msg = state.handle_viewport_world_click(*pt)?;
            assert!(msg.contains(fam_id));
            assert!(msg.contains(type_id));
            assert_eq!(state.bus.graph().nodes().len(), initial_count + idx + 1);
            assert_ne!(state.bus.graph().root_hash(), hashes[idx]);
            hashes.push(state.bus.graph().root_hash());
        }

        // Undo in reverse order and check exact Merkle root-hash parity at every step.
        for step in (0..placements.len()).rev() {
            state.undo()?;
            assert_eq!(state.bus.graph().nodes().len(), initial_count + step);
            assert_eq!(state.bus.graph().root_hash(), hashes[step]);
        }
        assert_eq!(state.bus.graph().root_hash(), initial_hash);
        Ok(())
    }

    #[test]
    fn place_hosted_family_auto_selects_nearest_wall_host() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        state.select_node(None);
        let initial_hash = state.bus.graph().root_hash();

        state.select_library_family("door-single-flush", "900x2100");
        let msg = state.handle_viewport_world_click([3.0, 11.7, 0.25])?;
        assert!(msg.contains("door-single-flush:900x2100"));

        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), initial_hash);
        Ok(())
    }

    #[test]
    fn placement_level_roof_places_gable_at_10_8m_and_mep_civil_undo_parity() -> Result<(), AppError>
    {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        state.set_viewport_size(960, 600);

        let initial_hash = state.bus.graph().root_hash();
        let initial_count = state.bus.graph().nodes().len();

        // Set placement level to Roof (+10.8 m) and place roof-gable-pitched via pixel click.
        state.set_placement_level("Roof");
        assert!((state.placement_level_z_m() - 10.8).abs() < 1e-9);
        state.select_library_family("roof-gable-pitched", "25deg-metal");
        let roof_msg = state.handle_viewport_pixel_click(480.0, 260.0)?;
        assert!(roof_msg.contains("roof-gable-pitched:25deg-metal"));
        let Some(roof_id) = state.primary_selected() else {
            return Err(AppError::InvalidInput(
                "expected placed roof to be selected".to_owned(),
            ));
        };
        let Some(roof_node) = state.bus.graph().get(roof_id) else {
            return Err(AppError::InvalidInput(
                "expected placed roof node in graph".to_owned(),
            ));
        };
        let NodePayload::CustomJson(ref roof_json) = roof_node.payload else {
            return Err(AppError::InvalidInput(
                "expected CustomJson payload for roof".to_owned(),
            ));
        };
        let placed_z = roof_json
            .get("origin")
            .and_then(serde_json::Value::as_array)
            .and_then(|arr| arr.get(2))
            .and_then(serde_json::Value::as_f64)
            .ok_or_else(|| AppError::InvalidInput("missing roof origin z".to_owned()))?;
        assert!(
            (placed_z - 10.8).abs() < 1e-6,
            "expected roof placed at z=10.8m, got {placed_z}"
        );

        let hash_after_roof = state.bus.graph().root_hash();

        // Place MEP and Civil families on Level 01 and check exact undo root-hash parity.
        state.set_placement_level("Level 01");
        assert!((state.placement_level_z_m() - 0.0).abs() < 1e-9);

        let placements = [
            ("mep-ahu-unit", "10000cfm", [2.0, 2.0, 0.0]),
            ("site-broadleaf-tree", "medium-6m", [2.0, -5.8, 0.0]),
            ("struct-pad-footing", "2000x2000", [6.0, 6.0, 0.0]),
            ("ramp-accessible-1-12", "1500-single", [15.0, -4.0, 0.0]),
        ];
        let mut hashes = vec![initial_hash, hash_after_roof];
        for (idx, (fam_id, type_id, pt)) in placements.iter().enumerate() {
            state.select_library_family(fam_id, type_id);
            let msg = state.handle_viewport_world_click(*pt)?;
            assert!(msg.contains(fam_id));
            assert!(msg.contains(type_id));
            assert_eq!(state.bus.graph().nodes().len(), initial_count + 2 + idx);
            let h = state.bus.graph().root_hash();
            assert_ne!(h, hashes[idx + 1]);
            hashes.push(h);
        }

        // Undo every placement (4 MEP/Civil + 1 Roof) back to exact initial root hash.
        for step in (0..=placements.len()).rev() {
            state.undo()?;
            assert_eq!(state.bus.graph().nodes().len(), initial_count + step);
            assert_eq!(state.bus.graph().root_hash(), hashes[step]);
        }
        assert_eq!(state.bus.graph().root_hash(), initial_hash);
        Ok(())
    }

    #[test]
    fn set_authoring_tool_clears_stale_selection_for_placement_but_keeps_modify()
    -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert_eq!(state.primary_selected(), Some(NodeId(14)));

        state.set_authoring_tool(AuthoringTool::Move);
        assert_eq!(state.primary_selected(), Some(NodeId(14)));

        state.set_authoring_tool(AuthoringTool::PlaceBeam);
        assert_eq!(state.primary_selected(), None);
        Ok(())
    }

    #[test]
    fn placement_rotation_and_offset_persist_onto_family_instance() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        state.select_library_family("furn-plaza-bench", "2200-backless");
        state.set_placement_rotation_deg(90);
        state.set_placement_offset_mm(150);

        let _ = state.handle_viewport_world_click([3.0, -3.0, 0.0])?;
        let Some(bench_id) = state.primary_selected() else {
            return Err(AppError::InvalidInput(
                "expected placed bench to be selected".to_owned(),
            ));
        };
        let Some(bench_node) = state.bus.graph().get(bench_id) else {
            return Err(AppError::InvalidInput(
                "expected bench node in graph".to_owned(),
            ));
        };
        let NodePayload::CustomJson(ref json) = bench_node.payload else {
            return Err(AppError::InvalidInput(
                "expected CustomJson payload for bench".to_owned(),
            ));
        };
        let rot = json
            .get("rotation_rad")
            .and_then(serde_json::Value::as_f64)
            .ok_or_else(|| AppError::InvalidInput("missing rotation_rad".to_owned()))?;
        let z = json
            .get("origin")
            .and_then(serde_json::Value::as_array)
            .and_then(|arr| arr.get(2))
            .and_then(serde_json::Value::as_f64)
            .ok_or_else(|| AppError::InvalidInput("missing origin z".to_owned()))?;
        assert!((rot - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert!((z - 0.15).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn family_dimension_steppers_update_placed_node() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;
        let initial_hash = state.bus.graph().root_hash();

        state.select_library_family("furn-plaza-bench", "2200-backless");
        assert!(state.family_param_overrides.is_empty());

        // Step width +300 mm (2200 -> 2500), height +100 mm (450 -> 550), and vertical offset +100 mm.
        state.adjust_family_length_param("width_m", 0.30);
        state.adjust_family_length_param("height_m", 0.10);
        state.adjust_placement_offset_mm(100);
        state.authoring.preview_cursor = Some([4.5, -2.8, 0.0]);

        let ghost = state.active_family_ghost_spec().ok_or_else(|| {
            AppError::InvalidInput("expected active family ghost spec".to_owned())
        })?;
        assert_eq!(ghost.0, "furn-plaza-bench");
        assert!((f64::from(ghost.2[0]) - 2.50).abs() < 1e-5);
        assert!((f64::from(ghost.2[2]) - 0.55).abs() < 1e-5);

        let _ = state.handle_viewport_world_click([4.5, -2.8, 0.0])?;
        let bench_id = state
            .primary_selected()
            .ok_or_else(|| AppError::InvalidInput("expected placed bench id".to_owned()))?;
        let bench_node = state
            .bus
            .graph()
            .get(bench_id)
            .ok_or_else(|| AppError::InvalidInput("expected placed bench node".to_owned()))?;
        let NodePayload::CustomJson(ref json) = bench_node.payload else {
            return Err(AppError::InvalidInput(
                "expected CustomJson payload on placed bench".to_owned(),
            ));
        };
        let dims = json
            .get("dimensions_m")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| AppError::InvalidInput("missing dimensions_m".to_owned()))?;
        let dx = dims
            .first()
            .and_then(serde_json::Value::as_f64)
            .ok_or_else(|| AppError::InvalidInput("missing dimensions_m[0]".to_owned()))?;
        let dz = dims
            .get(2)
            .and_then(serde_json::Value::as_f64)
            .ok_or_else(|| AppError::InvalidInput("missing dimensions_m[2]".to_owned()))?;
        let origin_z = json
            .get("origin")
            .and_then(serde_json::Value::as_array)
            .and_then(|arr| arr.get(2))
            .and_then(serde_json::Value::as_f64)
            .ok_or_else(|| AppError::InvalidInput("missing origin[2]".to_owned()))?;

        assert!((dx - 2.50).abs() < 1e-6);
        assert!((dz - 0.55).abs() < 1e-6);
        assert!((origin_z - 0.10).abs() < 1e-6);

        state.undo()?;
        assert_eq!(state.bus.graph().root_hash(), initial_hash);
        Ok(())
    }

    #[test]
    fn all_authoring_tools_execute_without_noops_and_undo_cleanly() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;

        // Seed a CustomJson parametric wall for wall-specific modify operations (Offset/Trim/Split).
        let base_wall = state.create_wall("Test-Wall", [1.0, 1.0], [7.0, 1.0], 3.2, 0.2)?;
        let col_a = NodeId(14);
        let col_b = NodeId(15);

        for tool in AuthoringTool::ALL {
            match tool {
                AuthoringTool::Select => {
                    state.set_authoring_tool(tool);
                    let msg = state.handle_viewport_world_click([2.0, 2.0, 0.0])?;
                    assert!(msg.contains("Select"));
                }
                AuthoringTool::Measure => {
                    state.set_authoring_tool(tool);
                    let _ = state.handle_viewport_world_click([0.0, 0.0, 0.0])?;
                    let msg = state.handle_viewport_world_click([3.0, 4.0, 0.0])?;
                    assert!(msg.contains("5.000 m"));
                    assert!(state.authoring.last_measure.is_some());
                }
                AuthoringTool::Pin => {
                    state.select_node(Some(col_a));
                    state.set_authoring_tool(tool);
                    let _ = state.handle_viewport_world_click([0.0, 0.0, 0.0])?;
                    assert!(state.pin_registry.is_pinned(col_a));
                }
                AuthoringTool::Unpin => {
                    state.pin_registry.pin(col_a);
                    state.select_node(Some(col_a));
                    state.set_authoring_tool(tool);
                    let _ = state.handle_viewport_world_click([0.0, 0.0, 0.0])?;
                    assert!(!state.pin_registry.is_pinned(col_a));
                }
                // Two-click placement tools
                AuthoringTool::DrawWall | AuthoringTool::PlaceSlab | AuthoringTool::PlaceGrid => {
                    let before_hash = state.bus.graph().root_hash();
                    state.set_authoring_tool(tool);
                    let _ = state.handle_viewport_world_click([2.0, 2.0, 0.0])?;
                    let msg = state.handle_viewport_world_click([6.0, 5.0, 0.0])?;
                    assert!(!msg.contains("picked ("), "unexpected no-op for {tool:?}");
                    assert_ne!(state.bus.graph().root_hash(), before_hash);
                    state.undo()?;
                    assert_eq!(state.bus.graph().root_hash(), before_hash);
                }
                // Single-click placement / analytical tools
                AuthoringTool::PlaceColumn
                | AuthoringTool::PlaceBeam
                | AuthoringTool::PlaceBrace
                | AuthoringTool::PlaceFooting
                | AuthoringTool::PlaceRebar
                | AuthoringTool::PlaceOpening
                | AuthoringTool::PlaceDoor
                | AuthoringTool::PlaceWindow
                | AuthoringTool::PlaceFamily
                | AuthoringTool::PlaceLevel
                | AuthoringTool::AssignSupports
                | AuthoringTool::AssignLoads => {
                    let before_hash = state.bus.graph().root_hash();
                    state.set_authoring_tool(tool);
                    let msg = state.handle_viewport_world_click([3.0, 4.0, 3.6])?;
                    assert!(!msg.contains("picked ("), "unexpected no-op for {tool:?}");
                    assert_ne!(state.bus.graph().root_hash(), before_hash);
                    state.undo()?;
                    assert_eq!(state.bus.graph().root_hash(), before_hash);
                }
                // Two-click modify tools operating on selected solid node
                AuthoringTool::Move
                | AuthoringTool::Copy
                | AuthoringTool::Rotate
                | AuthoringTool::Mirror
                | AuthoringTool::Array => {
                    state.pin_registry.unpin(col_a);
                    state.select_node(Some(col_a));
                    let before_hash = state.bus.graph().root_hash();
                    state.set_authoring_tool(tool);
                    let _ = state.handle_viewport_world_click([1.0, 1.0, 0.0])?;
                    let msg = state.handle_viewport_world_click([2.5, 2.0, 0.0])?;
                    assert!(!msg.contains("picked ("), "unexpected no-op for {tool:?}");
                    assert_ne!(state.bus.graph().root_hash(), before_hash);
                    state.undo()?;
                    assert_eq!(state.bus.graph().root_hash(), before_hash);
                }
                // Single-click Align on two selected nodes
                AuthoringTool::Align => {
                    state.pin_registry.unpin(col_a);
                    state.pin_registry.unpin(col_b);
                    state.select_node(Some(col_a));
                    state.toggle_select_node(col_b);
                    let before_hash = state.bus.graph().root_hash();
                    state.set_authoring_tool(tool);
                    let msg = state.handle_viewport_world_click([10.0, 0.0, 0.0])?;
                    assert!(msg.contains("Aligned"));
                    assert_ne!(state.bus.graph().root_hash(), before_hash);
                    state.undo()?;
                    assert_eq!(state.bus.graph().root_hash(), before_hash);
                }
                // Wall modify tools (Offset, Trim, Split)
                AuthoringTool::Offset => {
                    state.select_node(Some(base_wall));
                    let before_hash = state.bus.graph().root_hash();
                    state.set_authoring_tool(tool);
                    let msg = state.handle_viewport_world_click([4.0, 3.0, 0.0])?;
                    assert!(msg.contains("Offset wall"));
                    assert_ne!(state.bus.graph().root_hash(), before_hash);
                    state.undo()?;
                    assert_eq!(state.bus.graph().root_hash(), before_hash);
                }
                AuthoringTool::Trim => {
                    state.select_node(Some(base_wall));
                    let before_hash = state.bus.graph().root_hash();
                    state.set_authoring_tool(tool);
                    let _ = state.handle_viewport_world_click([5.0, 0.0, 0.0])?;
                    let msg = state.handle_viewport_world_click([5.0, 4.0, 0.0])?;
                    assert!(msg.contains("Trimmed/extended wall"));
                    assert_ne!(state.bus.graph().root_hash(), before_hash);
                    state.undo()?;
                    assert_eq!(state.bus.graph().root_hash(), before_hash);
                }
                AuthoringTool::Split => {
                    state.select_node(Some(base_wall));
                    let before_hash = state.bus.graph().root_hash();
                    state.set_authoring_tool(tool);
                    let msg = state.handle_viewport_world_click([4.0, 1.0, 0.0])?;
                    assert!(msg.contains("Split wall"));
                    assert_ne!(state.bus.graph().root_hash(), before_hash);
                    state.undo()?;
                    assert_eq!(state.bus.graph().root_hash(), before_hash);
                }
            }
        }

        Ok(())
    }

    #[test]
    fn wall_location_line_computes_exact_centerline_offsets_and_flips() {
        use aecr_arch::{LayerFunction, WallAssembly, WallLayer};

        use super::{WallLocationLine, wall_centerline_offset_m};

        let assembly = WallAssembly {
            name: "Insulated Brick Wall".to_owned(),
            layers: vec![
                WallLayer::new("Brick", LayerFunction::FinishExterior, 0.020, "Brick"),
                WallLayer::new(
                    "Insulation",
                    LayerFunction::Insulation,
                    0.050,
                    "MineralWool",
                ),
                WallLayer::new("Core", LayerFunction::Core, 0.150, "Concrete"),
                WallLayer::new("Plaster", LayerFunction::FinishInterior, 0.015, "Gypsum"),
            ],
        };
        assert!(
            (wall_centerline_offset_m(&assembly, WallLocationLine::Centerline) - 0.0).abs() < 1e-12
        );
        assert!(
            (wall_centerline_offset_m(&assembly, WallLocationLine::FinishFaceExterior) - 0.1175)
                .abs()
                < 1e-12
        );
        assert!(
            (wall_centerline_offset_m(&assembly, WallLocationLine::FinishFaceInterior) + 0.1175)
                .abs()
                < 1e-12
        );
        assert!(
            (wall_centerline_offset_m(&assembly, WallLocationLine::CoreFaceExterior) - 0.0475)
                .abs()
                < 1e-12
        );
        assert!(
            (wall_centerline_offset_m(&assembly, WallLocationLine::CoreFaceInterior) + 0.1025)
                .abs()
                < 1e-12
        );

        assert_eq!(
            WallLocationLine::FinishFaceExterior.flip(),
            WallLocationLine::FinishFaceInterior
        );
        assert_eq!(
            WallLocationLine::FinishFaceInterior.flip(),
            WallLocationLine::FinishFaceExterior
        );
        assert_eq!(
            WallLocationLine::CoreFaceExterior.flip(),
            WallLocationLine::CoreFaceInterior
        );
        assert_eq!(
            WallLocationLine::CoreFaceInterior.flip(),
            WallLocationLine::CoreFaceExterior
        );
        assert_ne!(
            WallLocationLine::Centerline.flip(),
            WallLocationLine::Centerline
        );
    }

    #[test]
    fn compute_alignment_guides_detects_orthogonal_and_endpoint_rays() -> Result<(), AppError> {
        use super::AuthoringSession;

        let state = AppState::with_demo_scene()?;
        let mut session = AuthoringSession {
            pending_start: Some([1.0, 2.0, 0.0]),
            ..AuthoringSession::default()
        };

        // Cursor within tolerance of pending_start Y=2.0 -> Ortho X (0°) ray.
        let guides_x = session.compute_alignment_guides(state.bus.graph(), [5.0, 2.05, 0.0], 0.2);
        assert!(guides_x.iter().any(|g| g.label.contains("Ortho X")));

        // Cursor within tolerance of pending_start X=1.0 -> Ortho Y (90°) ray.
        let guides_y = session.compute_alignment_guides(state.bus.graph(), [1.05, 8.0, 0.0], 0.2);
        assert!(guides_y.iter().any(|g| g.label.contains("Ortho Y")));

        // Cursor aligned to demo scene grid/column X=6.0, Y=6.0 endpoint without pending_start.
        session.pending_start = None;
        let guides_ep = session.compute_alignment_guides(state.bus.graph(), [6.04, 3.0, 0.0], 0.2);
        assert!(guides_ep.iter().any(|g| g.label == "Align X"));
        Ok(())
    }

    #[test]
    fn point_cloud_ray_cylinder_snap_hits_utm_point_within_1mm() -> Result<(), AppError> {
        use std::sync::Arc;

        use aecr_pig::SnapKind;
        use aecr_view::{OrbitCamera, ProjectionMode, Ray3};

        use super::{AuthoringTool, snap_ray_to_point_cloud};
        use crate::gpu_compositor::{PointCloudTilePayload, PointGpuVertex};

        let target_utm = [500_123.456, 4_500_789.123, 12.345];
        let tile = Arc::new(PointCloudTilePayload {
            tile_id: 7,
            tile_origin_m: [500_123.0, 4_500_789.0, 12.0],
            vertices: vec![
                PointGpuVertex::new([0.456_f32, 0.123_f32, 0.345_f32], 220, 180, 140, 255),
                PointGpuVertex::new([2.5_f32, -1.5_f32, 0.0_f32], 120, 160, 200, 255),
            ],
        });

        let ray = Ray3 {
            origin: [
                target_utm[0] + 0.002,
                target_utm[1] - 0.001,
                target_utm[2] + 10.0,
            ],
            direction: [0.0, 0.0, -1.0],
        };
        let (snapped_pt, perp_dist) = snap_ray_to_point_cloud(&ray, &[Arc::clone(&tile)], 0.05)
            .ok_or_else(|| {
                AppError::InvalidInput("expected ray-cylinder point-cloud snap".to_owned())
            })?;
        let err_m = (snapped_pt[0] - target_utm[0])
            .hypot(snapped_pt[1] - target_utm[1])
            .hypot(snapped_pt[2] - target_utm[2]);
        assert!(err_m < 1e-3, "UTM snap error {err_m} m exceeds 1 mm");
        assert!(perp_dist < 0.003);

        let mut state = AppState::new_blank_project()?;
        state.viewport_size = (800, 600);
        state.camera = OrbitCamera::new(
            target_utm,
            0.0,
            0.5,
            12.0,
            ProjectionMode::Perspective {
                fov_y_rad: 45.0_f64.to_radians(),
            },
        )?;
        state.point_cloud_tiles = vec![tile];
        state.set_authoring_tool(AuthoringTool::Measure);

        let preview = state
            .update_authoring_preview_cursor(400.0, 300.0)
            .ok_or_else(|| {
                AppError::InvalidInput("expected preview point-cloud snap".to_owned())
            })?;
        let preview_err = (preview[0] - target_utm[0])
            .hypot(preview[1] - target_utm[1])
            .hypot(preview[2] - target_utm[2]);
        assert!(
            preview_err < 1e-3,
            "preview snap error {preview_err} m exceeds 1 mm"
        );
        let last_snap = state
            .authoring
            .last_snap
            .ok_or_else(|| AppError::InvalidInput("missing last_snap on preview".to_owned()))?;
        assert_eq!(last_snap.kind, SnapKind::PointCloud);

        let _ = state.handle_viewport_pixel_click(400.0, 300.0)?;
        let click_snap = state
            .authoring
            .last_snap
            .ok_or_else(|| AppError::InvalidInput("missing last_snap on click".to_owned()))?;
        assert_eq!(click_snap.kind, SnapKind::PointCloud);
        let click_err = (click_snap.point[0] - target_utm[0])
            .hypot(click_snap.point[1] - target_utm[1])
            .hypot(click_snap.point[2] - target_utm[2]);
        assert!(
            click_err < 1e-3,
            "click snap error {click_err} m exceeds 1 mm"
        );
        Ok(())
    }
}
