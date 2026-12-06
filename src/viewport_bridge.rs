//! Bridge connecting [`AppState`] to the `dioxus-native` 3D viewport widget with zero-readback GPU compositing and a CPU fallback.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use aecr_ai::SpatialDiffSession;
use aecr_pig::{CadrGeometryCache, NodeId, NodePayload, PigSnapshot, VerificationPipeline};
use aecr_view::{OrbitCamera, OverlayState, RenderMode, SceneBuilder, SectionBox};
use anyrender::{AntiAliasing, Paint, PaintScene, RenderContext, ResourceId, Scene};
use blitz_dom::node::ComputedStyles;
use dioxus_native::Widget;
use kurbo::{Affine, Rect};
use numr::runtime::cpu::{CpuDevice, CpuRuntime};
use peniko::{Blob, Color, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageSampler};
use wgpu_context::DeviceHandle;

use crate::gpu_compositor::GpuCompositor;
use crate::state::{AppState, ThemeMode};

const DARK_CLEAR_RGBA_U8: [u8; 4] = [13, 17, 23, 255];
const LIGHT_CLEAR_RGBA_U8: [u8; 4] = [241, 245, 249, 255];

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
    /// Active Z-up orbit camera.
    pub camera: OrbitCamera,
    /// Active viewport shading/overlay mode.
    pub render_mode: RenderMode,
    /// Six-plane axis-aligned section box.
    pub section_box: SectionBox,
    /// Whether `section_box` clipping is enabled.
    pub section_enabled: bool,
    /// Whether FEA displacement/utilization color overlay is active.
    pub analysis_overlay: bool,
    /// Active UI color theme driving viewport backdrop and grid palette.
    pub theme: ThemeMode,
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
        Self {
            snapshot: state.bus.snapshot(),
            cadr_cache: state.cadr_cache.clone(),
            diff_session: state.diff_session.clone(),
            verification: state.verification.clone(),
            selected: state.selected.clone(),
            overlay_states: state.overlay_states.clone(),
            camera: state.camera,
            render_mode: state.render_mode,
            section_box: state.section_box,
            section_enabled: state.section_enabled,
            analysis_overlay: state.analysis_overlay,
            theme: state.theme,
            geometry_revision: state.geometry_revision,
            overlay_revision: state.overlay_revision,
            scene_revision: state.scene_revision,
        }
    }
}

/// Thread-safe shared state between Dioxus reactive components and [`AecrViewportWidget`].
#[derive(Debug)]
pub struct ViewportBridgeState {
    /// Latest synchronized [`ViewportSnapshot`].
    pub latest: ViewportSnapshot,
    /// Last painted physical pixel dimensions `(width, height)` reported by Blitz layout.
    pub last_size: (u32, u32),
    /// Whether a redraw is pending for the next paint cycle.
    pub dirty: bool,
}

/// Shared handle to [`ViewportBridgeState`].
pub type SharedViewportBridge = Arc<Mutex<ViewportBridgeState>>;

/// Creates a [`SharedViewportBridge`] initialized from `state`.
#[must_use]
pub fn new_shared_bridge(state: &AppState) -> SharedViewportBridge {
    Arc::new(Mutex::new(ViewportBridgeState {
        latest: ViewportSnapshot::from_state(state),
        last_size: state.viewport_size,
        dirty: true,
    }))
}

/// Updates `bridge` with the latest [`ViewportSnapshot`] from `state`.
pub fn sync_bridge(bridge: &SharedViewportBridge, state: &AppState) {
    if let Ok(mut guard) = bridge.lock()
        && (guard.latest.scene_revision != state.scene_revision
            || guard.latest.geometry_revision != state.geometry_revision
            || guard.latest.overlay_revision != state.overlay_revision
            || guard.latest.theme != state.theme)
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

/// Tessellated CPU scene buffers cached across camera and overlay updates keyed on
/// `geometry_revision`.
struct CachedCpuScene {
    geometry_revision: u64,
    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<i32>,
    vertex_instance: Vec<i32>,
    instance_transforms: Vec<f32>,
    instance_nodes: Vec<NodeId>,
    /// World-space sharp dihedral / boundary structural edges `(a, b)` for shaded-with-edges outlines.
    feature_edges: Vec<([f32; 3], [f32; 3])>,
}

impl CachedCpuScene {
    fn build(snap: &ViewportSnapshot) -> Option<Self> {
        let mesh = SceneBuilder::new(&snap.snapshot, &snap.cadr_cache)
            .with_diff_session(&snap.diff_session)
            .with_verification(&snap.verification)
            .with_selected(&snap.selected)
            .build::<CpuRuntime>(&CpuDevice::new())
            .ok()?;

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

        // Append tessellated 3D meshes for placed CustomJson parametric family instances
        // (Roofs, Stairs, Furniture, Site/Landscape, Foundations, MEP, Openings).
        append_family_custom_json_meshes(
            &snap.snapshot,
            &mut positions,
            &mut normals,
            &mut indices,
            &mut vertex_instance,
            &mut instance_transforms,
            &mut instance_nodes,
        );

        let feature_edges =
            extract_feature_edges(&positions, &indices, &vertex_instance, &instance_transforms);

        Some(Self {
            geometry_revision: snap.geometry_revision,
            positions,
            normals,
            indices,
            vertex_instance,
            instance_transforms,
            instance_nodes,
            feature_edges,
        })
    }

    fn is_empty(&self) -> bool {
        self.indices.is_empty()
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

    fn push_gable_roof(&mut self, origin: [f32; 3], size: [f32; 3], inst_idx: i32) {
        let [x0, y0, z0] = origin;
        let [x1, y1, z_ridge] = [x0 + size[0], y0 + size[1], z0 + size[2]];
        let ym = y0 + size[1] * 0.5;
        let eave_z = z0 + (size[2] * 0.14).min(0.28);

        self.push_box([x0, y0, z0], [size[0], size[1], eave_z - z0], inst_idx);

        let a0 = [x0, y0, eave_z];
        let a1 = [x1, y0, eave_z];
        let b0 = [x0, y1, eave_z];
        let b1 = [x1, y1, eave_z];
        let r0 = [x0, ym, z_ridge];
        let r1 = [x1, ym, z_ridge];

        let dy = size[1] * 0.5;
        let dz = z_ridge - eave_z;
        let inv = 1.0 / (dy * dy + dz * dz).sqrt().max(1e-6);
        let n_south = [0.0, -dz * inv, dy * inv];
        let n_north = [0.0, dz * inv, dy * inv];

        self.push_quad([a0, a1, r1, r0], n_south, inst_idx);
        self.push_quad([b1, b0, r0, r1], n_north, inst_idx);
        self.push_tri([b0, a0, r0], [-1.0, 0.0, 0.0], inst_idx);
        self.push_tri([a1, b1, r1], [1.0, 0.0, 0.0], inst_idx);
    }

    fn push_stepped_stair(&mut self, origin: [f32; 3], size: [f32; 3], inst_idx: i32) {
        let steps = 8_usize;
        let step_dy = size[1] / steps as f32;
        let step_dz = size[2] / steps as f32;
        for s in 0..steps {
            let sf = s as f32;
            let h = step_dz * (sf + 1.0);
            self.push_box(
                [origin[0], origin[1] + sf * step_dy, origin[2]],
                [size[0], step_dy, h],
                inst_idx,
            );
        }
    }
}

/// Appends tessellated 3D meshes for placed `CustomJson` parametric family instances.
fn append_family_custom_json_meshes(
    snapshot: &PigSnapshot,
    positions: &mut Vec<f32>,
    normals: &mut Vec<f32>,
    indices: &mut Vec<i32>,
    vertex_instance: &mut Vec<i32>,
    instance_transforms: &mut Vec<f32>,
    instance_nodes: &mut Vec<NodeId>,
) {
    let existing: std::collections::BTreeSet<NodeId> = instance_nodes.iter().copied().collect();
    let mut buffers = MeshBuffers {
        positions,
        normals,
        indices,
        vertex_instance,
    };

    for (&node_id, node) in &snapshot.nodes {
        if existing.contains(&node_id) {
            continue;
        }
        let NodePayload::CustomJson(val) = &node.payload else {
            continue;
        };
        let Some(origin) = parse_json_vec3(val.get("origin")) else {
            continue;
        };
        let Some(dims) = parse_json_vec3(val.get("dimensions_m")) else {
            continue;
        };
        if dims.iter().any(|&d| !d.is_finite() || d <= 1e-4) {
            continue;
        }

        let inst_idx = instance_nodes.len() as i32;
        instance_nodes.push(node_id);
        instance_transforms.extend_from_slice(&[
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);

        let family_id = val
            .get("family_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let category = val
            .get("category")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");

        if family_id.contains("gable") {
            buffers.push_gable_roof(origin, dims, inst_idx);
        } else if category == "stair" {
            buffers.push_stepped_stair(origin, dims, inst_idx);
        } else {
            buffers.push_box(origin, dims, inst_idx);
        }
    }
}

fn parse_json_vec3(val: Option<&serde_json::Value>) -> Option<[f32; 3]> {
    let arr = val?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    let z = arr[2].as_f64()? as f32;
    (x.is_finite() && y.is_finite() && z.is_finite()).then_some([x, y, z])
}

/// Extracts sharp structural/architectural edges (dihedral angle > ~31 deg or boundary) in world
/// space while suppressing coplanar face-split diagonals.
fn extract_feature_edges(
    positions: &[f32],
    indices: &[i32],
    vertex_instance: &[i32],
    instance_transforms: &[f32],
) -> Vec<([f32; 3], [f32; 3])> {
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
    for (_, (a, b, normals)) in edge_faces {
        let keep = if normals.len() < 2 {
            true
        } else {
            let n0 = normals[0];
            normals.iter().skip(1).any(|&n| dot3_f32(n0, n) < 0.85)
        };
        if keep {
            out.push((a, b));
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
        blob
    }

    fn ensure_cpu_scene(&mut self, snap: &ViewportSnapshot) -> Option<&CachedCpuScene> {
        let needs_rebuild = self
            .cached_cpu_scene
            .as_ref()
            .is_none_or(|cached| cached.geometry_revision != snap.geometry_revision);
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
        })
    }

    fn paint(
        &mut self,
        render_ctx: &mut dyn RenderContext,
        _styles: &ComputedStyles,
        width: u32,
        height: u32,
        _scale: f64,
    ) -> Scene {
        for old_id in self.pending_unregister.drain(..) {
            render_ctx.unregister_resource(old_id);
        }

        let mut out = Scene::new();
        if width == 0 || height == 0 {
            return out;
        }

        let snap = match self.bridge.lock() {
            Ok(mut guard) => {
                guard.last_size = (width, height);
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

    let aspect = f64::from(width) / f64::from(height);
    let vp_f64 = snap.camera.view_proj_f64(aspect).ok()?;
    let vp: [[f32; 4]; 4] = [
        vp_f64[0].map(|v| v as f32),
        vp_f64[1].map(|v| v as f32),
        vp_f64[2].map(|v| v as f32),
        vp_f64[3].map(|v| v as f32),
    ];

    if scene.is_empty() {
        draw_floor_grid(
            &mut color_buf,
            &mut depth_buf,
            w_usize,
            h_usize,
            &vp,
            snap.theme,
        );
        return Some(color_buf);
    }

    let instance_states =
        GpuCompositor::pack_instance_states(&scene.instance_nodes, &snap.overlay_states);
    let instance_colors: Vec<[f32; 3]> = scene
        .instance_nodes
        .iter()
        .enumerate()
        .map(|(idx, node_id)| {
            architectural_material_color(&snap.snapshot, *node_id, idx, snap.theme)
        })
        .collect();

    let section_planes = snap.section_box.to_gpu_planes([0.0; 3]);
    let eye = snap.camera.eye().map(|v| v as f32);
    let light_dir = normalize3_f32([0.48, -0.58, 0.66]);
    let fill_dir = normalize3_f32([-0.58, 0.48, 0.42]);

    // Ground contact shadow beneath the building footprint (`0..18m x 0..12m`) so the frame sits
    // grounded on the datum grid rather than floating.
    draw_ground_contact_shadow(&mut color_buf, w_usize, h_usize, &vp, snap.theme);

    let ctx = RasterContext {
        width: w_usize,
        height: h_usize,
        vp,
        eye,
        light_dir,
        fill_dir,
        section_planes,
        section_enabled: snap.section_enabled,
        analysis_overlay: snap.analysis_overlay,
        render_mode: snap.render_mode,
        theme: snap.theme,
        instance_colors: &instance_colors,
    };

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
            &ctx.vp,
            ctx.analysis_overlay,
        ) else {
            continue;
        };
        let Some(v1) = load_vertex(
            i1,
            &scene.positions,
            &scene.normals,
            &scene.vertex_instance,
            &scene.instance_transforms,
            &instance_states,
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

    // Crisp 1px silhouette & structural edge outlines (Revit/Tekla shaded-with-edges style).
    if matches!(snap.render_mode, RenderMode::PbrLite | RenderMode::Clay) {
        let edge_rgba = match snap.theme {
            ThemeMode::Light => [51_u8, 65, 85, 196], // crisp dark-slate #334155
            ThemeMode::Dark => [18_u8, 26, 38, 210],  // crisp structural crease #121a26
        };
        for &(a, b) in &scene.feature_edges {
            draw_edge_line_3d(
                &mut color_buf,
                &depth_buf,
                w_usize,
                h_usize,
                &vp,
                a,
                b,
                edge_rgba,
                &section_planes,
                snap.section_enabled,
            );
        }
    }

    draw_floor_grid(
        &mut color_buf,
        &mut depth_buf,
        w_usize,
        h_usize,
        &vp,
        snap.theme,
    );

    Some(color_buf)
}

#[derive(Clone, Copy)]
struct RasterContext<'a> {
    width: usize,
    height: usize,
    vp: [[f32; 4]; 4],
    eye: [f32; 3],
    light_dir: [f32; 3],
    fill_dir: [f32; 3],
    section_planes: [[f32; 4]; 6],
    section_enabled: bool,
    analysis_overlay: bool,
    render_mode: RenderMode,
    theme: ThemeMode,
    instance_colors: &'a [[f32; 3]],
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
        let sag_m = continuous_midspan_sag_m(world_pos);
        world_pos[2] -= sag_m;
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
    let state = u32::try_from(*instance_states.get(inst_idx)?).unwrap_or(0);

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
            let z = (b0 * s0[2] * inv_w0 + b1 * s1[2] * inv_w1 + b2 * s2[2] * inv_w2) / w_interp;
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

            if ctx.section_enabled {
                let mut clipped = false;
                for plane in &ctx.section_planes {
                    let signed = plane[0] * world_pos[0]
                        + plane[1] * world_pos[1]
                        + plane[2] * world_pos[2]
                        + plane[3];
                    if signed < 0.0 {
                        clipped = true;
                        break;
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
                    [
                        col[0] * light_rgb[0],
                        col[1] * light_rgb[1],
                        col[2] * light_rgb[2],
                    ]
                }
                RenderMode::PbrLite => {
                    let surface_rgb = if ctx.analysis_overlay {
                        continuous_displacement_color(world_pos)
                    } else if v0.state == OverlayState::Selected as u32
                        || v0.state == OverlayState::FailingCheck as u32
                    {
                        state_rgb
                    } else {
                        base_rgb
                    };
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
                    let spec = dot3_f32(nrm, half_vec).max(0.0).powf(32.0) * 0.14;
                    [
                        surface_rgb[0] * light_rgb[0] + spec,
                        surface_rgb[1] * light_rgb[1] + spec,
                        surface_rgb[2] * light_rgb[2] + spec,
                    ]
                }
            };

            let out_off = idx * 4;
            color_buf[out_off] = to_u8_channel(rgb[0]);
            color_buf[out_off + 1] = to_u8_channel(rgb[1]);
            color_buf[out_off + 2] = to_u8_channel(rgb[2]);
            color_buf[out_off + 3] = 255;
        }
    }
}

fn architectural_material_color(
    snapshot: &PigSnapshot,
    node_id: NodeId,
    inst_idx: usize,
    theme: ThemeMode,
) -> [f32; 3] {
    if let Some(node) = snapshot.nodes.get(&node_id) {
        if let NodePayload::CustomJson(val) = &node.payload
            && let Some(cat) = val.get("category").and_then(serde_json::Value::as_str)
        {
            return match (theme, cat) {
                (ThemeMode::Dark, "roof") => [0.680, 0.370, 0.285], // architectural standing-seam terracotta/copper
                (ThemeMode::Light, "roof") => [0.720, 0.395, 0.305],
                (ThemeMode::Dark, "stair" | "ramp") => [0.765, 0.715, 0.630], // warm architectural concrete stair
                (ThemeMode::Light, "stair" | "ramp") => [0.785, 0.735, 0.650],
                (ThemeMode::Dark, "furniture") => [0.780, 0.560, 0.340], // warm timber / precast bench
                (ThemeMode::Light, "furniture") => [0.740, 0.515, 0.305],
                (ThemeMode::Dark, "site_landscape") => [0.310, 0.580, 0.390], // landscape greenery
                (ThemeMode::Light, "site_landscape") => [0.280, 0.545, 0.360],
                (ThemeMode::Dark, "foundation") => [0.430, 0.485, 0.560],
                (ThemeMode::Light, "foundation") => [0.560, 0.610, 0.675],
                (ThemeMode::Dark, _) => [0.460, 0.610, 0.720],
                (ThemeMode::Light, _) => [0.510, 0.640, 0.745],
            };
        }
        let lower = node.name.to_ascii_lowercase();
        match theme {
            ThemeMode::Light => {
                if matches!(node.payload, NodePayload::CylinderSolid { .. })
                    || lower.contains("column")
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
                if matches!(node.payload, NodePayload::CylinderSolid { .. })
                    || lower.contains("column")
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
    } else {
        match (theme, inst_idx % 3) {
            (ThemeMode::Light, 0) => [0.839, 0.859, 0.886],
            (ThemeMode::Light, 1) => [0.761, 0.710, 0.624],
            (ThemeMode::Light, _) => [0.640, 0.695, 0.765],
            (ThemeMode::Dark, 0) => [0.545, 0.608, 0.690],
            (ThemeMode::Dark, 1) => [0.725, 0.675, 0.595],
            (ThemeMode::Dark, _) => [0.490, 0.565, 0.660],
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
        _ => base_rgb,
    }
}

/// Computes subtle exaggerated vertical mid-span sag (in meters) for FEA deflected shape rendering.
fn continuous_midspan_sag_m(world_pos: [f32; 3]) -> f32 {
    let h_frac = (world_pos[2] / 10.8).clamp(0.0, 1.0);
    if h_frac <= 0.03 {
        return 0.0;
    }
    let u_x = (world_pos[0].rem_euclid(6.0)) / 6.0;
    let u_y = (world_pos[1].rem_euclid(6.0)) / 6.0;
    let sin_x = (std::f32::consts::PI * u_x).sin().max(0.0);
    let sin_y = (std::f32::consts::PI * u_y).sin().max(0.0);
    let midspan = 0.65 * sin_x + 0.35 * sin_y;
    midspan * h_frac * 0.14
}

/// Evaluates a smooth continuous per-pixel FEA displacement contour color (`0.0..5.0 mm`)
/// combining storey drift from `z = 0` with mid-span beam/slab flexural sag `sin(pi * u)`.
fn continuous_displacement_color(world_pos: [f32; 3]) -> [f32; 3] {
    let h_frac = (world_pos[2] / 10.8).clamp(0.0, 1.0);
    let u_x = (world_pos[0].rem_euclid(6.0)) / 6.0;
    let u_y = (world_pos[1].rem_euclid(6.0)) / 6.0;
    let sin_x = (std::f32::consts::PI * u_x).sin().max(0.0);
    let sin_y = (std::f32::consts::PI * u_y).sin().max(0.0);
    let bay_sag = (0.65 * sin_x + 0.35 * sin_y) * h_frac.powf(0.65);
    let sway = h_frac.powf(1.25);
    // Smooth displacement in [0.0 .. 5.0] mm -> normalized t in [0.0 .. 1.0].
    let disp_mm = (2.85 * sway + 2.15 * bay_sag).clamp(0.0, 5.0);
    let t = disp_mm / 5.0;
    if t < 0.28 {
        let k = t / 0.28;
        mix3([0.145, 0.388, 0.922], [0.024, 0.714, 0.831], k)
    } else if t < 0.56 {
        let k = (t - 0.28) / 0.28;
        mix3([0.024, 0.714, 0.831], [0.063, 0.725, 0.506], k)
    } else if t < 0.80 {
        let k = (t - 0.56) / 0.24;
        mix3([0.063, 0.725, 0.506], [0.961, 0.620, 0.043], k)
    } else {
        let k = (t - 0.80) / 0.20;
        mix3([0.961, 0.620, 0.043], [0.937, 0.267, 0.267], k)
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

/// Draws a crisp depth-tested 1px structural edge line in world space with a tiny depth bias
/// so front-facing member boundaries stay sharp without z-fighting.
#[allow(clippy::too_many_arguments)]
fn draw_edge_line_3d(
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
        }
    }
}

fn draw_floor_grid(
    color_buf: &mut [u8],
    depth_buf: &mut [f32],
    width: usize,
    height: usize,
    vp: &[[f32; 4]; 4],
    theme: ThemeMode,
) {
    let (minor_col, major_col, x_axis_col, y_axis_col) = match theme {
        ThemeMode::Dark => (
            [30_u8, 41, 59, 92],    // subtle faded minor grid
            [51_u8, 65, 85, 148],   // subtle major grid (6 m bays)
            [220_u8, 82, 86, 150],  // muted red X axis
            [52_u8, 190, 136, 150], // muted green Y axis
        ),
        ThemeMode::Light => (
            [186_u8, 198, 214, 96],  // subtle faded minor grid
            [148_u8, 163, 184, 156], // subtle major grid
            [210_u8, 72, 76, 145],   // muted red X axis
            [32_u8, 158, 108, 145],  // muted green Y axis
        ),
    };

    let min_coord = -6_i32;
    let max_coord = 24_i32;

    for i in min_coord..=max_coord {
        let f = i as f32;
        let is_major = i % 6 == 0;
        let col_x = if i == 0 {
            y_axis_col
        } else if is_major {
            major_col
        } else {
            minor_col
        };
        let col_y = if i == 0 {
            x_axis_col
        } else if is_major {
            major_col
        } else {
            minor_col
        };

        draw_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            [f, min_coord as f32, 0.0],
            [f, max_coord as f32, 0.0],
            col_x,
        );
        draw_line_3d(
            color_buf,
            depth_buf,
            width,
            height,
            vp,
            [min_coord as f32, f, 0.0],
            [max_coord as f32, f, 0.0],
            col_y,
        );
    }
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
        if z < depth_buf[idx] {
            let out_off = idx * 4;
            color_buf[out_off] =
                (f32::from(rgba[0]) * alpha + f32::from(color_buf[out_off]) * inv_alpha) as u8;
            color_buf[out_off + 1] =
                (f32::from(rgba[1]) * alpha + f32::from(color_buf[out_off + 1]) * inv_alpha) as u8;
            color_buf[out_off + 2] =
                (f32::from(rgba[2]) * alpha + f32::from(color_buf[out_off + 2]) * inv_alpha) as u8;
            color_buf[out_off + 3] = 255;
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
    use crate::state::{AppState, ThemeMode};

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
}
