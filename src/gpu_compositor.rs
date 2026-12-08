//! Zero-readback GPU viewport compositor on `anyrender_vello_gpu`'s shared `wgpu` device.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::num::NonZeroU64;

use aecr_pig::NodeId;
use aecr_view::{OverlayState, RenderMode, VisibilityMode};
use anyrender::{RenderContext, ResourceId};
use anyrender_vello_gpu::wgpu;
use bytemuck::{Pod, Zeroable};
use wgpu_context::DeviceHandle;

use crate::state::ThemeMode;
use crate::viewport_bridge::{UnifiedSceneMesh, ViewportSnapshot, build_unified_gpu_mesh};

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

const DARK_CLEAR_COLOR: wgpu::Color = wgpu::Color {
    r: 13.0 / 255.0,
    g: 17.0 / 255.0,
    b: 23.0 / 255.0,
    a: 1.0,
};
const LIGHT_CLEAR_COLOR: wgpu::Color = wgpu::Color {
    r: 241.0 / 255.0,
    g: 245.0 / 255.0,
    b: 249.0 / 255.0,
    a: 1.0,
};

const DARK_BASE_COLOR: [f32; 4] = [0.76, 0.75, 0.72, 1.0];
const LIGHT_BASE_COLOR: [f32; 4] = [0.72, 0.71, 0.68, 1.0];

const DARK_WIRE_COLOR: [f32; 4] = [0.48, 0.68, 0.94, 1.0];
const LIGHT_WIRE_COLOR: [f32; 4] = [0.15, 0.28, 0.48, 1.0];

const DEFAULT_WIRE_WIDTH_PX: f32 = 1.25;

/// Vertex-pulling WGSL shader with 6 section planes, 4 render modes, architectural lighting
/// (hemisphere IBL, GGX-lite specular, contact AO, ACES filmic tone map), per-instance RGBA
/// colors, and selection highlights.
const AECR_WGSL_SHADER: &str = r"
struct FrameUniforms {
    view_proj: mat4x4<f32>,
    section_planes: array<vec4<f32>, 6>,
    sun_dir_intensity: vec4<f32>,
    sun_color_ao: vec4<f32>,
    sky_color_exposure: vec4<f32>,
    ground_color_pad: vec4<f32>,
    base_color: vec4<f32>,
    wire_color: vec4<f32>,
    render_mode: u32,
    wire_width_px: f32,
    pad0: u32,
    pad1: u32,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var<storage, read> positions: array<f32>;
@group(0) @binding(2) var<storage, read> normals: array<f32>;
@group(0) @binding(3) var<storage, read> indices: array<i32>;
@group(0) @binding(4) var<storage, read> vertex_instance: array<i32>;
@group(0) @binding(5) var<storage, read> instance_transforms: array<mat4x4<f32>>;
@group(0) @binding(6) var<storage, read> instance_states: array<i32>;
@group(0) @binding(7) var<storage, read> instance_colors: array<vec4<f32>>;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_nrm: vec3<f32>,
    @location(2) bary: vec3<f32>,
    @location(3) @interpolate(flat) state: u32,
    @location(4) @interpolate(flat) inst_color: vec4<f32>,
};

fn build_vertex_out(vert_idx: u32, inst_idx: u32, corner: u32) -> VertexOut {
    let raw_state = bitcast<u32>(instance_states[inst_idx]);
    let state = raw_state & 0x7FFFFFFFu;
    let inst_color = instance_colors[inst_idx];

    var bary = vec3<f32>(0.0, 0.0, 1.0);
    if (corner == 0u) {
        bary = vec3<f32>(1.0, 0.0, 0.0);
    } else if (corner == 1u) {
        bary = vec3<f32>(0.0, 1.0, 0.0);
    }

    if ((raw_state & 0x80000000u) != 0u) {
        var hidden_out: VertexOut;
        hidden_out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        hidden_out.world_pos = vec3<f32>(0.0, 0.0, 0.0);
        hidden_out.world_nrm = vec3<f32>(0.0, 0.0, 1.0);
        hidden_out.bary = bary;
        hidden_out.state = state;
        hidden_out.inst_color = inst_color;
        return hidden_out;
    }

    let p_off = vert_idx * 3u;
    let local_pos = vec3<f32>(
        positions[p_off],
        positions[p_off + 1u],
        positions[p_off + 2u],
    );
    let local_nrm = vec3<f32>(
        normals[p_off],
        normals[p_off + 1u],
        normals[p_off + 2u],
    );

    let model_mat = instance_transforms[inst_idx];
    let world_pos4 = model_mat * vec4<f32>(local_pos, 1.0);
    let clip_pos = frame.view_proj * world_pos4;

    let c0 = model_mat[0].xyz;
    let c1 = model_mat[1].xyz;
    let c2 = model_mat[2].xyz;
    let cof0 = cross(c1, c2);
    let cof1 = cross(c2, c0);
    let cof2 = cross(c0, c1);
    let det_sign = select(-1.0, 1.0, dot(c0, cof0) >= 0.0);
    let world_nrm_raw = (cof0 * local_nrm.x + cof1 * local_nrm.y + cof2 * local_nrm.z) * det_sign;
    let nrm_len = length(world_nrm_raw);
    let world_nrm = select(vec3<f32>(0.0, 0.0, 1.0), world_nrm_raw / nrm_len, nrm_len > 1e-6);

    var out: VertexOut;
    out.clip_pos = clip_pos;
    out.world_pos = world_pos4.xyz;
    out.world_nrm = world_nrm;
    out.bary = bary;
    out.state = state;
    out.inst_color = inst_color;
    return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vidx: u32) -> VertexOut {
    let vert_idx = u32(indices[vidx]);
    let inst_idx = u32(vertex_instance[vert_idx]);
    return build_vertex_out(vert_idx, inst_idx, vidx % 3u);
}

@vertex
fn vs_instanced(@builtin(vertex_index) vidx: u32, @builtin(instance_index) inst_idx: u32) -> VertexOut {
    return build_vertex_out(vidx, inst_idx, vidx % 3u);
}

fn overlay_state_color(state: u32, base_rgb: vec3<f32>) -> vec3<f32> {
    switch state {
        case 1u: {
            return vec3<f32>(0.063, 0.725, 0.506); // Added (#10b981)
        }
        case 2u: {
            return vec3<f32>(0.961, 0.620, 0.043); // Modified (#f59e0b)
        }
        case 3u: {
            return vec3<f32>(0.937, 0.267, 0.267); // Deleted (#ef4444)
        }
        case 4u: {
            return vec3<f32>(0.231, 0.510, 0.965); // Selected (#3b82f6)
        }
        case 5u: {
            return vec3<f32>(0.925, 0.282, 0.600); // FailingCheck (#ec4899)
        }
        default: {
            return base_rgb; // Unchanged
        }
    }
}

fn aces_tonemap(hdr: vec3<f32>) -> vec3<f32> {
    let v = max(hdr, vec3<f32>(0.0));
    let num = v * (2.51 * v + vec3<f32>(0.03));
    let den = v * (2.43 * v + vec3<f32>(0.59)) + vec3<f32>(0.14);
    return clamp(num / den, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn evaluate_architectural_shading(
    normal: vec3<f32>,
    world_pos: vec3<f32>,
    base_rgb: vec3<f32>,
) -> vec3<f32> {
    let l_raw = frame.sun_dir_intensity.xyz;
    let l_len = length(l_raw);
    let l_dir = select(vec3<f32>(0.42, 0.56, 0.71), l_raw / l_len, l_len > 1e-6);
    let v_dir = vec3<f32>(0.0, 0.0, 1.0);
    let h_raw = l_dir + v_dir;
    let h_len = length(h_raw);
    let h_dir = select(v_dir, h_raw / h_len, h_len > 1e-6);

    let hemi_t = clamp(0.5 * normal.z + 0.5, 0.0, 1.0);
    let hemi_ibl = mix(frame.ground_color_pad.xyz, frame.sky_color_exposure.xyz, hemi_t);

    let ao_strength = clamp(frame.sun_color_ao.w, 0.0, 1.0);
    let ground_contact = smoothstep(0.0, 1.5, max(world_pos.z, 0.0));
    let sky_openness = clamp(0.35 + 0.65 * hemi_t, 0.0, 1.0);
    let contact_factor = mix(0.45, 1.0, ground_contact) * mix(0.65, 1.0, sky_openness);
    let ao = mix(1.0, contact_factor, ao_strength);

    let ndotl = max(dot(normal, l_dir), 0.0);
    let ndoth = max(dot(normal, h_dir), 0.0);
    let vdoth = max(dot(v_dir, h_dir), 0.0);

    let sun_rad = max(frame.sun_color_ao.xyz, vec3<f32>(0.0)) * max(frame.sun_dir_intensity.w, 0.0);
    let alpha = 0.45 * 0.45;
    let alpha2 = alpha * alpha;
    let denom = ndoth * ndoth * (alpha2 - 1.0) + 1.0;
    let d_ggx = alpha2 / max(3.14159265 * denom * denom, 1e-6);
    let f_schlick = 0.04 + 0.96 * pow(clamp(1.0 - vdoth, 0.0, 1.0), 5.0);
    let spec_weight = d_ggx * f_schlick * 0.25 * ndotl;

    let exposure = max(frame.sky_color_exposure.w, 0.0);
    let hdr = (max(base_rgb, vec3<f32>(0.0)) * (max(hemi_ibl, vec3<f32>(0.0)) * ao + sun_rad * ndotl)
        + sun_rad * spec_weight) * exposure;
    return aces_tonemap(hdr);
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let bary_fw = fwidth(in.bary);

    if (in.state == 1u && frame.render_mode != 3u) {
        discard;
    }

    for (var i: u32 = 0u; i < 6u; i = i + 1u) {
        let plane = frame.section_planes[i];
        if (dot(plane.xyz, in.world_pos) + plane.w < 0.0) {
            discard;
        }
    }

    let n_len = length(in.world_nrm);
    var nrm = select(vec3<f32>(0.0, 0.0, 1.0), in.world_nrm / n_len, n_len > 1e-6);
    if (!is_front) {
        nrm = -nrm;
    }

    let hemi = 0.5 + 0.5 * nrm.z;

    let edge_width = max(bary_fw * max(frame.wire_width_px, 0.5), vec3<f32>(1e-5));
    let a3 = smoothstep(vec3<f32>(0.0), edge_width, in.bary);
    let edge_factor = 1.0 - min(min(a3.x, a3.y), a3.z);

    let alpha = select(frame.base_color.a, in.inst_color.a, in.inst_color.a > 0.0);
    let inst_rgb = select(frame.base_color.rgb, in.inst_color.rgb, in.inst_color.a > 0.0);

    if (frame.render_mode == 2u) {
        let surface_tint = inst_rgb * (0.28 + 0.14 * hemi);
        let wire_col = select(
            frame.wire_color.rgb,
            overlay_state_color(in.state, frame.wire_color.rgb),
            in.state == 4u || in.state == 5u,
        );
        let wire_rgb = mix(surface_tint, wire_col, edge_factor);
        return vec4<f32>(wire_rgb, alpha);
    }

    if (frame.render_mode == 3u) {
        let state_rgb = overlay_state_color(in.state, inst_rgb);
        let shaded = evaluate_architectural_shading(nrm, in.world_pos, state_rgb);
        let outlined = mix(shaded, frame.wire_color.rgb, edge_factor * 0.25);
        return vec4<f32>(outlined, alpha);
    }

    if (frame.render_mode == 1u) {
        let surface_rgb = select(
            inst_rgb,
            overlay_state_color(in.state, inst_rgb),
            in.state == 4u || in.state == 5u,
        );
        let lit = evaluate_architectural_shading(nrm, in.world_pos, surface_rgb);
        let pbr_rgb = mix(lit, frame.wire_color.rgb, edge_factor * 0.12);
        return vec4<f32>(pbr_rgb, alpha);
    }

    // Clay (0u)
    let clay_base = select(
        frame.base_color.rgb,
        overlay_state_color(in.state, frame.base_color.rgb),
        in.state == 4u,
    );
    let clay_rgb = evaluate_architectural_shading(nrm, in.world_pos, clay_base);
    return vec4<f32>(clay_rgb, alpha);
}
";

/// Contiguous index range in the shared `u32` GPU index buffer for one prototype mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshSlice {
    /// Starting index offset inside the `u32` GPU index buffer.
    pub first_index: u32,
    /// Number of triangle indices belonging to this prototype slice.
    pub index_count: u32,
    /// Signed base vertex offset added to each `u32` index before vertex fetch.
    pub base_vertex: i32,
    /// Whether instances using this prototype require alpha blending.
    pub is_alpha: bool,
}

/// Contiguous instance range drawing one [`MeshSlice`] via hardware instancing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceBatch {
    /// Zero-based index into the scene's [`MeshSlice`] table.
    pub mesh_slice_idx: u32,
    /// Starting instance index into `instance_transforms`, `instance_states`, and `instance_colors`.
    pub first_instance: u32,
    /// Number of consecutive instances drawn by this batch.
    pub instance_count: u32,
}

/// Uniform block uploaded per frame matching the embedded `aecr.wgsl` shader.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct FrameUniforms {
    /// Column-major shifted view-projection matrix (`proj * view_shifted`).
    pub view_proj: [[f32; 4]; 4],
    /// Six section box clipping planes `(nx, ny, nz, d)` in shifted coordinates.
    pub section_planes: [[f32; 4]; 6],
    /// Directional sun vector (`xyz`) and intensity (`w`).
    pub sun_dir_intensity: [f32; 4],
    /// Linear sun RGB color (`xyz`) and contact AO strength (`w`).
    pub sun_color_ao: [f32; 4],
    /// Linear sky-dome RGB color (`xyz`) and pre-tonemap exposure (`w`).
    pub sky_color_exposure: [f32; 4],
    /// Linear ground-bounce RGB color (`xyz`) and alignment padding (`w`).
    pub ground_color_pad: [f32; 4],
    /// Base clay/material RGBA color.
    pub base_color: [f32; 4],
    /// Wireframe edge RGBA color.
    pub wire_color: [f32; 4],
    /// Active [`RenderMode`] discriminant (`0..=3`).
    pub render_mode: u32,
    /// Wireframe edge thickness in pixels.
    pub wire_width_px: f32,
    /// Reserved alignment field.
    pub pad0: u32,
    /// Reserved alignment field.
    pub pad1: u32,
}

impl FrameUniforms {
    /// Packs per-frame uniforms from `snap`, viewport `aspect`, and `origin_shift_m`.
    #[must_use]
    pub fn from_snapshot(
        snap: &ViewportSnapshot,
        aspect: f64,
        origin_shift_m: [f64; 3],
    ) -> Option<Self> {
        let view_proj = snap.camera.view_proj_f32(aspect, origin_shift_m).ok()?;
        let section_planes = if snap.section_enabled {
            snap.section_box.to_gpu_planes(origin_shift_m)
        } else {
            [[0.0, 0.0, 0.0, 1.0]; 6]
        };
        let (base_color, wire_color) = match snap.theme {
            ThemeMode::Dark => (DARK_BASE_COLOR, DARK_WIRE_COLOR),
            ThemeMode::Light => (LIGHT_BASE_COLOR, LIGHT_WIRE_COLOR),
        };
        let lighting = snap.lighting_preset.to_config();
        Some(Self {
            view_proj,
            section_planes,
            sun_dir_intensity: [
                lighting.sun_direction[0],
                lighting.sun_direction[1],
                lighting.sun_direction[2],
                lighting.sun_intensity,
            ],
            sun_color_ao: [
                lighting.sun_color[0],
                lighting.sun_color[1],
                lighting.sun_color[2],
                lighting.ao_strength,
            ],
            sky_color_exposure: [
                lighting.sky_color[0],
                lighting.sky_color[1],
                lighting.sky_color[2],
                lighting.exposure,
            ],
            ground_color_pad: [
                lighting.ground_color[0],
                lighting.ground_color[1],
                lighting.ground_color[2],
                0.0,
            ],
            base_color,
            wire_color,
            render_mode: render_mode_discriminant(snap.render_mode),
            wire_width_px: DEFAULT_WIRE_WIDTH_PX,
            pad0: 0,
            pad1: 0,
        })
    }
}

#[inline]
const fn render_mode_discriminant(mode: RenderMode) -> u32 {
    match mode {
        RenderMode::Clay => 0,
        RenderMode::PbrLite => 1,
        RenderMode::Wireframe => 2,
        RenderMode::DiffOverlay => 3,
    }
}

struct GpuTargets {
    width: u32,
    height: u32,
    _color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    _depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    resource_id: ResourceId,
}

struct GpuSceneBuffers {
    _positions: wgpu::Buffer,
    _normals: wgpu::Buffer,
    _indices: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    _vertex_instance: wgpu::Buffer,
    _instance_transforms: wgpu::Buffer,
    instance_states: wgpu::Buffer,
    _instance_colors: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    opaque_index_count: u32,
    total_index_count: u32,
    mesh_slices: Vec<MeshSlice>,
    instance_batches: Vec<InstanceBatch>,
    instance_nodes: Vec<NodeId>,
    origin_shift_m: [f64; 3],
}

#[derive(Debug, Clone, PartialEq)]
struct UploadedSceneKey {
    geometry_revision: u64,
    origin_shift_m: [f64; 3],
    show_rebar_cages: bool,
    show_mep_systems: bool,
    show_civil_site: bool,
    show_electrical: bool,
    show_thermal_envelope: bool,
    show_clash_markers: bool,
    theme: ThemeMode,
    rebar_overlay_revision: Option<u64>,
    clash_overlay_revision: Option<u64>,
}

impl UploadedSceneKey {
    fn from_snapshot(snap: &ViewportSnapshot) -> Self {
        Self {
            geometry_revision: snap.geometry_revision,
            origin_shift_m: snap.origin_shift_m,
            show_rebar_cages: snap.show_rebar_cages,
            show_mep_systems: snap.show_mep_systems,
            show_civil_site: snap.show_civil_site,
            show_electrical: snap.show_electrical,
            show_thermal_envelope: snap.show_thermal_envelope,
            show_clash_markers: snap.show_clash_markers,
            theme: snap.theme,
            rebar_overlay_revision: snap.show_rebar_cages.then_some(snap.overlay_revision),
            clash_overlay_revision: snap.show_clash_markers.then_some(snap.overlay_revision),
        }
    }
}

/// Zero-readback GPU viewport compositor on `anyrender_vello_gpu`'s shared `wgpu` device.
pub struct GpuCompositor {
    handle: DeviceHandle,
    bind_group_layout: wgpu::BindGroupLayout,
    render_pipeline: wgpu::RenderPipeline,
    alpha_pipeline: wgpu::RenderPipeline,
    instanced_pipeline: wgpu::RenderPipeline,
    instanced_alpha_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    targets: Option<GpuTargets>,
    scene_buffers: Option<GpuSceneBuffers>,
    uploaded_key: Option<UploadedSceneKey>,
    uploaded_overlay_revision: u64,
    uploaded_visibility: VisibilityMode,
    last_frame_revision: u64,
    last_frame_size: (u32, u32),
    last_frame_theme: ThemeMode,
    last_frame_visibility: VisibilityMode,
}

impl GpuCompositor {
    /// Creates a [`GpuCompositor`] on `handle`'s shared `wgpu` device and queue.
    #[must_use]
    pub fn new(handle: DeviceHandle) -> Self {
        let device = &handle.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("aec-studio zero-readback vertex-pulling shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(AECR_WGSL_SHADER)),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("aec-studio scene bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<FrameUniforms>() as u64
                        ),
                    },
                    count: None,
                },
                storage_read_entry(1, wgpu::ShaderStages::VERTEX),
                storage_read_entry(2, wgpu::ShaderStages::VERTEX),
                storage_read_entry(3, wgpu::ShaderStages::VERTEX),
                storage_read_entry(4, wgpu::ShaderStages::VERTEX),
                storage_read_entry(5, wgpu::ShaderStages::VERTEX),
                storage_read_entry(6, wgpu::ShaderStages::VERTEX),
                storage_read_entry(7, wgpu::ShaderStages::VERTEX),
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("aec-studio scene pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let render_pipeline = create_scene_pipeline(
            device,
            &pipeline_layout,
            &shader,
            "vs_main",
            "aec-studio scene render pipeline",
            None,
            Some(true),
        );
        let alpha_pipeline = create_scene_pipeline(
            device,
            &pipeline_layout,
            &shader,
            "vs_main",
            "aec-studio scene alpha pipeline",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            Some(false),
        );
        let instanced_pipeline = create_scene_pipeline(
            device,
            &pipeline_layout,
            &shader,
            "vs_instanced",
            "aec-studio instanced scene render pipeline",
            None,
            Some(true),
        );
        let instanced_alpha_pipeline = create_scene_pipeline(
            device,
            &pipeline_layout,
            &shader,
            "vs_instanced",
            "aec-studio instanced scene alpha pipeline",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            Some(false),
        );

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("aec-studio frame uniforms"),
            size: std::mem::size_of::<FrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            handle,
            bind_group_layout,
            render_pipeline,
            alpha_pipeline,
            instanced_pipeline,
            instanced_alpha_pipeline,
            uniform_buffer,
            targets: None,
            scene_buffers: None,
            uploaded_key: None,
            uploaded_overlay_revision: 0,
            uploaded_visibility: VisibilityMode::All,
            last_frame_revision: 0,
            last_frame_size: (0, 0),
            last_frame_theme: ThemeMode::Dark,
            last_frame_visibility: VisibilityMode::All,
        }
    }

    /// Packs the unified tessellated triangle mesh (B-Rep solids, `CustomJson` families, rebar
    /// bars, active discipline overlays, and clash coordination geometry) from `snap`, shifted by
    /// `snap.origin_shift_m` in `f64`.
    #[must_use]
    pub fn pack_unified_mesh(snap: &ViewportSnapshot) -> Option<UnifiedSceneMesh> {
        build_unified_gpu_mesh(snap)
    }

    /// Packs [`OverlayState`] discriminants and [`VisibilityMode`] bit-31 hidden flags for
    /// `instance_nodes` into `i32` buffer values.
    #[must_use]
    pub fn pack_instance_states(
        instance_nodes: &[NodeId],
        overlay_states: &BTreeMap<NodeId, OverlayState>,
        visibility: &VisibilityMode,
    ) -> Vec<i32> {
        instance_nodes
            .iter()
            .map(|&node_id| {
                let overlay = overlay_states
                    .get(&node_id)
                    .copied()
                    .unwrap_or(OverlayState::Unchanged) as u32;
                (overlay | visibility.hidden_flag(node_id)) as i32
            })
            .collect()
    }

    /// Drops offscreen GPU textures and returns any previously registered [`ResourceId`].
    pub fn release_targets(&mut self) -> Option<ResourceId> {
        self.last_frame_size = (0, 0);
        self.targets.take().map(|t| t.resource_id)
    }

    /// Uploads dirty geometry or overlays and renders the viewport on the shared `wgpu` device.
    ///
    /// Returns the registered [`ResourceId`] for zero-readback `Paint::Resource` compositing.
    pub fn render_frame(
        &mut self,
        render_ctx: &mut dyn RenderContext,
        snap: &ViewportSnapshot,
        width: u32,
        height: u32,
    ) -> Option<ResourceId> {
        if width == 0 || height == 0 {
            return None;
        }

        self.ensure_targets(render_ctx, width, height)?;

        let desired_key = UploadedSceneKey::from_snapshot(snap);
        if self.uploaded_key.as_ref() != Some(&desired_key) {
            self.upload_geometry(snap)?;
        } else if self.uploaded_overlay_revision != snap.overlay_revision
            || self.uploaded_visibility != snap.visibility
        {
            self.upload_overlay_states(snap);
        }

        let needs_draw = self.last_frame_revision != snap.scene_revision
            || self.last_frame_size != (width, height)
            || self.last_frame_theme != snap.theme
            || self.last_frame_visibility != snap.visibility;

        if needs_draw {
            let aspect = f64::from(width) / f64::from(height);
            let origin_shift_m = self
                .scene_buffers
                .as_ref()
                .map_or([0.0; 3], |b| b.origin_shift_m);
            let uniforms = FrameUniforms::from_snapshot(snap, aspect, origin_shift_m)?;
            self.handle
                .queue
                .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

            let targets = self.targets.as_ref()?;
            let clear_color = match snap.theme {
                ThemeMode::Dark => DARK_CLEAR_COLOR,
                ThemeMode::Light => LIGHT_CLEAR_COLOR,
            };

            let mut encoder =
                self.handle
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("aec-studio viewport render encoder"),
                    });

            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("aec-studio viewport render pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(clear_color),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &targets.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                if let Some(buffers) = &self.scene_buffers {
                    if !buffers.instance_batches.is_empty() && !buffers.mesh_slices.is_empty() {
                        pass.set_index_buffer(
                            buffers.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        draw_instanced_pass(
                            &mut pass,
                            &self.instanced_pipeline,
                            &buffers.bind_group,
                            &buffers.mesh_slices,
                            &buffers.instance_batches,
                            false,
                        );
                        draw_instanced_pass(
                            &mut pass,
                            &self.instanced_alpha_pipeline,
                            &buffers.bind_group,
                            &buffers.mesh_slices,
                            &buffers.instance_batches,
                            true,
                        );
                    } else if buffers.total_index_count > 0 {
                        if buffers.opaque_index_count > 0 {
                            pass.set_pipeline(&self.render_pipeline);
                            pass.set_bind_group(0, &buffers.bind_group, &[]);
                            pass.draw(0..buffers.opaque_index_count, 0..1);
                        }
                        if buffers.total_index_count > buffers.opaque_index_count {
                            pass.set_pipeline(&self.alpha_pipeline);
                            pass.set_bind_group(0, &buffers.bind_group, &[]);
                            pass.draw(buffers.opaque_index_count..buffers.total_index_count, 0..1);
                        }
                    }
                }
            }

            self.handle.queue.submit(std::iter::once(encoder.finish()));
            self.last_frame_revision = snap.scene_revision;
            self.last_frame_size = (width, height);
            self.last_frame_theme = snap.theme;
            self.last_frame_visibility = snap.visibility.clone();
        }

        self.targets.as_ref().map(|t| t.resource_id)
    }

    fn ensure_targets(
        &mut self,
        render_ctx: &mut dyn RenderContext,
        width: u32,
        height: u32,
    ) -> Option<()> {
        if let Some(existing) = &self.targets
            && existing.width == width
            && existing.height == height
        {
            return Some(());
        }

        if let Some(old) = self.targets.take() {
            render_ctx.unregister_resource(old.resource_id);
        }

        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let color_texture = self.handle.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aec-studio viewport color target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let compositor_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let depth_texture = self.handle.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aec-studio viewport depth target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let resource_id = render_ctx
            .try_register_custom_resource(Box::new(compositor_view))
            .ok()?;

        self.targets = Some(GpuTargets {
            width,
            height,
            _color_texture: color_texture,
            color_view,
            _depth_texture: depth_texture,
            depth_view,
            resource_id,
        });
        self.last_frame_size = (0, 0);
        Some(())
    }

    fn upload_geometry(&mut self, snap: &ViewportSnapshot) -> Option<()> {
        let mesh = Self::pack_unified_mesh(snap)?;
        let key = UploadedSceneKey::from_snapshot(snap);

        if mesh.is_empty() {
            self.scene_buffers = None;
            self.uploaded_key = Some(key);
            self.uploaded_overlay_revision = snap.overlay_revision;
            self.uploaded_visibility = snap.visibility.clone();
            return Some(());
        }

        let total_index_count = u32::try_from(mesh.indices.len()).ok()?;
        let opaque_index_count = mesh.opaque_index_count.min(total_index_count);
        let indices_buf = create_storage_buffer(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio indices",
            &mesh.indices,
        );
        let index_buffer = create_buffer_with_usage(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio instanced index buffer",
            wgpu::BufferUsages::INDEX,
            &mesh.instanced_indices,
        );
        let positions_buf = create_storage_buffer(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio positions",
            &mesh.positions,
        );
        let normals_buf = create_storage_buffer(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio normals",
            &mesh.normals,
        );
        let vertex_instance_buf = create_storage_buffer(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio vertex_instance",
            &mesh.vertex_instance,
        );
        let instance_transforms_buf = create_storage_buffer(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio instance_transforms",
            &mesh.instance_transforms,
        );

        let instance_states = Self::pack_instance_states(
            &mesh.instance_nodes,
            &snap.overlay_states,
            &snap.visibility,
        );
        let instance_states_buf = create_storage_buffer(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio instance_states",
            &instance_states,
        );
        let instance_colors_buf = create_storage_buffer(
            &self.handle.device,
            &self.handle.queue,
            "aec-studio instance_colors",
            &mesh.instance_colors,
        );

        let bind_group = self
            .handle
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("aec-studio scene bind group"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.uniform_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: positions_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: normals_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: indices_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: vertex_instance_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: instance_transforms_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: instance_states_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: instance_colors_buf.as_entire_binding(),
                    },
                ],
            });

        self.scene_buffers = Some(GpuSceneBuffers {
            _positions: positions_buf,
            _normals: normals_buf,
            _indices: indices_buf,
            index_buffer,
            _vertex_instance: vertex_instance_buf,
            _instance_transforms: instance_transforms_buf,
            instance_states: instance_states_buf,
            _instance_colors: instance_colors_buf,
            bind_group,
            opaque_index_count,
            total_index_count,
            mesh_slices: mesh.mesh_slices,
            instance_batches: mesh.instance_batches,
            instance_nodes: mesh.instance_nodes,
            origin_shift_m: mesh.origin_shift_m,
        });
        self.uploaded_key = Some(key);
        self.uploaded_overlay_revision = snap.overlay_revision;
        self.uploaded_visibility = snap.visibility.clone();
        Some(())
    }

    fn upload_overlay_states(&mut self, snap: &ViewportSnapshot) {
        if let Some(buffers) = &self.scene_buffers {
            let states = Self::pack_instance_states(
                &buffers.instance_nodes,
                &snap.overlay_states,
                &snap.visibility,
            );
            if !states.is_empty() {
                self.handle.queue.write_buffer(
                    &buffers.instance_states,
                    0,
                    bytemuck::cast_slice(&states),
                );
            }
        }
        self.uploaded_overlay_revision = snap.overlay_revision;
        self.uploaded_visibility = snap.visibility.clone();
    }
}

fn draw_instanced_pass<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    pipeline: &'a wgpu::RenderPipeline,
    bind_group: &'a wgpu::BindGroup,
    mesh_slices: &[MeshSlice],
    instance_batches: &[InstanceBatch],
    alpha_pass: bool,
) {
    let mut pipeline_bound = false;
    for batch in instance_batches {
        let Some(slice) = mesh_slices.get(batch.mesh_slice_idx as usize) else {
            continue;
        };
        if slice.is_alpha != alpha_pass || slice.index_count == 0 || batch.instance_count == 0 {
            continue;
        }
        if !pipeline_bound {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pipeline_bound = true;
        }
        pass.draw_indexed(
            slice.first_index..(slice.first_index + slice.index_count),
            slice.base_vertex,
            batch.first_instance..(batch.first_instance + batch.instance_count),
        );
    }
}

fn create_scene_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    vertex_entry: &str,
    label: &str,
    blend: Option<wgpu::BlendState>,
    depth_write_enabled: Option<bool>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOR_FORMAT,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled,
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn storage_read_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn create_storage_buffer<T: Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    data: &[T],
) -> wgpu::Buffer {
    create_buffer_with_usage(device, queue, label, wgpu::BufferUsages::STORAGE, data)
}

fn create_buffer_with_usage<T: Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    usage: wgpu::BufferUsages,
    data: &[T],
) -> wgpu::Buffer {
    let bytes = bytemuck::cast_slice(data);
    let size = (bytes.len() as u64).max(16);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    if !bytes.is_empty() {
        queue.write_buffer(&buffer, 0, bytes);
    }
    buffer
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};

    use aecr_pig::NodeId;
    use aecr_view::{INSTANCE_FLAG_HIDDEN, OverlayState, VisibilityMode, is_hidden_flag};

    use super::{GpuCompositor, UploadedSceneKey};

    #[test]
    fn pack_instance_states_maps_nodes_deterministically_without_mesh_rebuild() {
        let nodes = vec![
            NodeId(10),
            NodeId(20),
            NodeId(30),
            NodeId(40),
            NodeId(50),
            NodeId(60),
            NodeId(70),
        ];
        let mut overlays = BTreeMap::new();
        overlays.insert(NodeId(10), OverlayState::Unchanged);
        overlays.insert(NodeId(20), OverlayState::Added);
        overlays.insert(NodeId(30), OverlayState::Modified);
        overlays.insert(NodeId(40), OverlayState::Deleted);
        overlays.insert(NodeId(50), OverlayState::Selected);
        overlays.insert(NodeId(60), OverlayState::FailingCheck);

        let packed = GpuCompositor::pack_instance_states(&nodes, &overlays, &VisibilityMode::All);
        assert_eq!(packed, vec![0, 1, 2, 3, 4, 5, 0]);
        assert!(packed.iter().all(|&s| !is_hidden_flag(s)));

        overlays.insert(NodeId(10), OverlayState::Selected);
        overlays.remove(&NodeId(50));
        let repacked = GpuCompositor::pack_instance_states(&nodes, &overlays, &VisibilityMode::All);
        assert_eq!(repacked, vec![4, 1, 2, 3, 0, 5, 0]);

        let allow = VisibilityMode::AllowList(HashSet::from([NodeId(20), NodeId(60)]));
        let isolated = GpuCompositor::pack_instance_states(&nodes, &overlays, &allow);
        assert!(is_hidden_flag(isolated[0]));
        assert!(!is_hidden_flag(isolated[1]));
        assert!(is_hidden_flag(isolated[2]));
        assert!(!is_hidden_flag(isolated[5]));
        assert_eq!((isolated[0] as u32) & !INSTANCE_FLAG_HIDDEN, 4);
        assert_eq!((isolated[1] as u32) & !INSTANCE_FLAG_HIDDEN, 1);

        let deny = VisibilityMode::DenyList(HashSet::from([NodeId(30)]));
        let denied = GpuCompositor::pack_instance_states(&nodes, &overlays, &deny);
        assert!(!is_hidden_flag(denied[0]));
        assert!(is_hidden_flag(denied[2]));
    }

    #[test]
    fn unified_gpu_mesh_packs_custom_json_families_and_respects_origin_shift()
    -> Result<(), crate::error::AppError> {
        use std::collections::BTreeMap;

        use aecr_pig::FamilyParamValue;

        use crate::error::AppError;
        use crate::state::{AppState, StudioView};
        use crate::viewport_bridge::ViewportSnapshot;

        // 1. Blank project at geodetic GDM2000 coordinates with roof-gable-pitched + furn-plaza-bench.
        let mut blank = AppState::new_blank_project()?;
        blank.authoring.snap_tolerance_m = 0.0;
        let base_origin = [400_000.0_f64, 4_500_000.0, 0.0];
        let mut roof_overrides = BTreeMap::new();
        roof_overrides.insert("width_m".to_owned(), FamilyParamValue::LengthM(12.0));
        roof_overrides.insert("depth_m".to_owned(), FamilyParamValue::LengthM(8.0));
        roof_overrides.insert("height_m".to_owned(), FamilyParamValue::LengthM(2.6));
        let _ = blank.place_family_with_overrides(
            "roof-gable-pitched",
            "25deg-metal",
            [base_origin[0], base_origin[1], 11.0],
            false,
            roof_overrides,
        )?;
        let _ = blank.place_family_with_overrides(
            "furn-plaza-bench",
            "2200-backless",
            [base_origin[0] + 4.0, base_origin[1] - 3.0, 0.0],
            false,
            BTreeMap::new(),
        )?;
        blank.fit_view()?;

        let snap = ViewportSnapshot::from_state(&blank);
        assert!(snap.origin_shift_m[0] > 399_000.0);
        assert!(snap.origin_shift_m[1] > 4_499_000.0);

        let unified = GpuCompositor::pack_unified_mesh(&snap)
            .ok_or_else(|| AppError::InvalidInput("pack_unified_mesh returned None".to_owned()))?;
        assert!(!unified.is_empty());
        assert!(
            unified.indices.len() >= 100,
            "expected rich faceted CustomJson roof+bench triangles, got {} indices",
            unified.indices.len()
        );
        assert_eq!(unified.origin_shift_m, snap.origin_shift_m);
        assert_eq!(unified.instance_colors.len(), unified.instance_nodes.len());
        assert_eq!(unified.positions.len() / 3, unified.vertex_instance.len());

        // Every vertex position must be pre-shifted near local origin (no large 400k/4.5M coords).
        for xyz in unified.positions.as_chunks::<3>().0 {
            assert!(
                xyz[0].abs() < 30.0 && xyz[1].abs() < 30.0 && xyz[2].abs() < 30.0,
                "expected origin-shifted local f32 vertex, got {xyz:?}"
            );
            let world_x = f64::from(xyz[0]) + unified.origin_shift_m[0];
            let world_y = f64::from(xyz[1]) + unified.origin_shift_m[1];
            assert!(
                (world_x - base_origin[0]).abs() < 20.0 && (world_y - base_origin[1]).abs() < 20.0
            );
        }

        // 2. Demo scene with rebar cages, discipline overlays, and clash markers appends GPU geometry.
        let mut demo = AppState::with_demo_scene()?;
        let base_mesh = GpuCompositor::pack_unified_mesh(&ViewportSnapshot::from_state(&demo))
            .ok_or_else(|| AppError::InvalidInput("demo base mesh failed".to_owned()))?;

        demo.set_show_rebar_cages(true);
        let rebar_mesh = GpuCompositor::pack_unified_mesh(&ViewportSnapshot::from_state(&demo))
            .ok_or_else(|| AppError::InvalidInput("demo rebar mesh failed".to_owned()))?;
        assert!(rebar_mesh.indices.len() > base_mesh.indices.len());
        assert!(rebar_mesh.opaque_index_count < rebar_mesh.indices.len() as u32);

        demo.set_show_mep_systems(true);
        let mep_mesh = GpuCompositor::pack_unified_mesh(&ViewportSnapshot::from_state(&demo))
            .ok_or_else(|| AppError::InvalidInput("demo mep mesh failed".to_owned()))?;
        assert!(mep_mesh.indices.len() > base_mesh.indices.len());

        demo.set_show_mep_systems(false);
        demo.set_studio_view(StudioView::ClashCoord);
        let clash_mesh = GpuCompositor::pack_unified_mesh(&ViewportSnapshot::from_state(&demo))
            .ok_or_else(|| AppError::InvalidInput("demo clash mesh failed".to_owned()))?;
        assert!(clash_mesh.indices.len() > base_mesh.indices.len());

        // 3. Instanced prototype slices & batches deduplicate Meridian Office columns/beams and
        //    isolating via VisibilityMode::AllowList leaves UploadedSceneKey unchanged.
        assert!(!base_mesh.mesh_slices.is_empty());
        assert!(!base_mesh.instance_batches.is_empty());
        assert!(
            base_mesh
                .instance_batches
                .iter()
                .any(|b| b.instance_count > 1),
            "expected shared prototype batching across identical structural members"
        );
        demo.set_studio_view(StudioView::Model3D);
        let key_before = UploadedSceneKey::from_snapshot(&ViewportSnapshot::from_state(&demo));
        let geo_before = demo.geometry_revision;
        demo.isolate_selected();
        assert_eq!(demo.geometry_revision, geo_before);
        let key_after = UploadedSceneKey::from_snapshot(&ViewportSnapshot::from_state(&demo));
        assert_eq!(key_before, key_after);

        Ok(())
    }
}
