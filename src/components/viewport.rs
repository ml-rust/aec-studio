//! Clean 3D BIM viewport canvas hosting [`AecrViewportWidget`], pointer orbit/pan/zoom/pick,
//! crisp `ViewCube` (`TOP / FRONT / RIGHT`), bottom-left scale bar, live authoring snap/dimension
//! ghost overlay, and FEA displacement/utilization legend.
//!
//! Zero floating authoring toolbars on the canvas — all tools live in the single docked
//! `40px` Action Toolstrip.

use aecr_pig::SnapKind;
use aecr_view::{OrbitCamera, ProjectionMode};
use dioxus_native::CustomWidgetAttr;
use dioxus_native::prelude::dioxus_html::input_data::MouseButton;
use dioxus_native::prelude::*;

use crate::authoring::AuthoringTool;
use crate::state::AppState;
use crate::viewport_bridge::{AecrViewportWidget, SharedViewportBridge, bridge_size, sync_bridge};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DragKind {
    #[default]
    None,
    Orbit,
    Pan,
}

#[derive(Debug, Clone, Copy, Default)]
struct PointerDragState {
    kind: DragKind,
    last_x: f64,
    last_y: f64,
    moved_px: f64,
}

/// Interactive 3D BIM viewport canvas with ViewCube, scale bar, authoring ghost, and FEA legend.
#[component]
pub fn Viewport(#[props(default = false)] compact: bool) -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut drag = use_signal(PointerDragState::default);

    let widget_attr = use_hook(|| {
        let widget = AecrViewportWidget::new(bridge.read().clone());
        CustomWidgetAttr::new(widget)
    });

    let (
        active_tool,
        pending_start,
        preview_cursor,
        last_snap,
        analysis_overlay,
        show_rebar_cages,
        show_mep_systems,
        show_civil_site,
        section_enabled,
        camera,
        viewport_size,
    ) = {
        let app = state.read();
        (
            app.authoring.active_tool,
            app.authoring.pending_start,
            app.authoring.preview_cursor,
            app.authoring.last_snap,
            app.analysis_overlay,
            app.show_rebar_cages,
            app.show_mep_systems,
            app.show_civil_site,
            app.section_enabled,
            app.camera,
            app.viewport_size,
        )
    };

    let show_ghost = !compact
        && matches!(
            active_tool,
            AuthoringTool::DrawWall | AuthoringTool::PlaceBeam
        )
        && pending_start.is_some();

    let ghost_label = match active_tool {
        AuthoringTool::PlaceBeam => "Beam B-208 · 300×550",
        AuthoringTool::DrawWall => "Wall · 250 mm",
        _ => "Draft",
    };

    let (vp_w, vp_h) = bridge_size(&bridge.read()).unwrap_or(viewport_size);
    let vp_wf = f64::from(vp_w.max(1));
    let vp_hf = f64::from(vp_h.max(1));
    let (ghost_proj, ghost_span_label, ghost_snap_label) = if show_ghost {
        let p0 = pending_start.unwrap_or([6.0, 3.0, 3.6]);
        let p1 = preview_cursor
            .or_else(|| last_snap.map(|s| s.point))
            .unwrap_or([p0[0] + 6.0, p0[1], p0[2]]);
        let span_m = (p1[0] - p0[0]).hypot(p1[1] - p0[1]).hypot(p1[2] - p0[2]);
        let mm = (span_m * 1000.0).round() as i64;
        let span_str = if mm >= 1000 {
            format!("{},{:03} mm", mm / 1000, mm % 1000)
        } else {
            format!("{mm} mm")
        };
        let snap_str = last_snap
            .map(|s| match s.kind {
                SnapKind::Endpoint => "Endpoint",
                SnapKind::GridIntersection => "Grid",
                SnapKind::Intersection => "Intersect",
                SnapKind::Midpoint => "Midpoint",
                SnapKind::Center => "Center",
                SnapKind::Perpendicular => "Perp",
                SnapKind::Nearest => "Nearest",
            })
            .unwrap_or("Endpoint");
        (
            project_world_segment(&camera, vp_wf, vp_hf, p0, p1),
            span_str,
            snap_str,
        )
    } else {
        (None, String::new(), "Endpoint")
    };

    let datum_overlay = if !compact {
        project_datum_callouts(&camera, vp_wf, vp_hf)
    } else {
        DatumCallouts::default()
    };

    let mut set_preset_view = move |azimuth: f64, elevation: f64, label: &'static str| {
        let mut app = state.write();
        if let Ok(cam) = OrbitCamera::new(
            app.camera.target,
            azimuth,
            elevation,
            app.camera.distance,
            app.camera.projection,
        ) {
            app.camera = cam;
            app.status_message = format!("Camera preset: {label}");
            app.bump_overlay_revision_pub();
        }
        sync_bridge(&bridge.read(), &app);
    };

    rsx! {
        section { class: "viewport-stage-shell",
            div {
                class: "viewport-canvas-stage",
                onmousedown: move |evt| {
                    let coords = evt.element_coordinates();
                    let btn = evt.trigger_button();
                    let shift = evt.modifiers().shift();
                    let kind = match btn {
                        Some(MouseButton::Auxiliary | MouseButton::Secondary) => DragKind::Pan,
                        Some(MouseButton::Primary) if shift => DragKind::Pan,
                        Some(MouseButton::Primary) => DragKind::Orbit,
                        _ => DragKind::None,
                    };
                    if let Some((w, h)) = bridge_size(&bridge.read()) {
                        state.write().set_viewport_size(w, h);
                    }
                    drag.set(PointerDragState {
                        kind,
                        last_x: coords.x,
                        last_y: coords.y,
                        moved_px: 0.0,
                    });
                },
                onmousemove: move |evt| {
                    let current_drag = *drag.read();
                    let coords = evt.element_coordinates();
                    if current_drag.kind == DragKind::None {
                        if active_tool == AuthoringTool::PlaceFamily {
                            let mut app = state.write();
                            if app.update_family_preview_cursor(coords.x, coords.y).is_some() {
                                sync_bridge(&bridge.read(), &app);
                            }
                        }
                        return;
                    }
                    let dx = coords.x - current_drag.last_x;
                    let dy = coords.y - current_drag.last_y;
                    let step = dx.hypot(dy);

                    drag.set(PointerDragState {
                        kind: current_drag.kind,
                        last_x: coords.x,
                        last_y: coords.y,
                        moved_px: current_drag.moved_px + step,
                    });

                    let mut app = state.write();
                    let res = match current_drag.kind {
                        DragKind::Orbit => app.orbit_by(dx, dy),
                        DragKind::Pan => app.pan_by(dx, dy),
                        DragKind::None => Ok(()),
                    };
                    if let Err(err) = res {
                        app.status_message = format!("Camera error: {err}");
                    }
                    sync_bridge(&bridge.read(), &app);
                },
                onmouseup: move |evt| {
                    let current_drag = *drag.read();
                    drag.set(PointerDragState::default());
                    if current_drag.kind == DragKind::Orbit && current_drag.moved_px < 4.0 {
                        let coords = evt.element_coordinates();
                        let mut app = state.write();
                        if let Some((w, h)) = bridge_size(&bridge.read()) {
                            app.set_viewport_size(w, h);
                        }
                        if app.authoring.active_tool == AuthoringTool::Select {
                            if let Err(err) = app.pick_at(coords.x, coords.y) {
                                app.status_message = format!("Pick error: {err}");
                            }
                        } else if let Err(err) = app.handle_viewport_pixel_click(coords.x, coords.y) {
                            app.status_message = format!("Authoring error: {err}");
                        }
                        sync_bridge(&bridge.read(), &app);
                    }
                },
                onwheel: move |evt| {
                    let delta_y = evt.delta().strip_units().y;
                    let mut app = state.write();
                    if let Err(err) = app.zoom_by(delta_y) {
                        app.status_message = format!("Zoom error: {err}");
                    }
                    sync_bridge(&bridge.read(), &app);
                },
                object {
                    class: "viewport-surface",
                    data: widget_attr,
                }

                // 3D Projected Grid Bubbles (1-4, A-C) & Level Elevation Tags (L01..Roof)
                if !compact && (!datum_overlay.grids.is_empty() || !datum_overlay.levels.is_empty()) {
                    {
                        let vb = format!("0 0 {vp_wf:.1} {vp_hf:.1}");
                        rsx! {
                            div { class: "viewport-datum-overlay",
                                svg {
                                    class: "datum-leader-svg",
                                    width: "{vp_w}",
                                    height: "{vp_h}",
                                    view_box: "{vb}",
                                    fill: "none",
                                    for g in &datum_overlay.grids {
                                        line {
                                            key: "gl-{g.label}",
                                            x1: "{g.anchor_x:.1}",
                                            y1: "{g.anchor_y:.1}",
                                            x2: "{g.bubble_x:.1}",
                                            y2: "{g.bubble_y:.1}",
                                            stroke: "currentColor",
                                            stroke_width: "1.1",
                                            stroke_dasharray: "3 2.5",
                                            opacity: "0.55",
                                        }
                                    }
                                    for l in &datum_overlay.levels {
                                        line {
                                            key: "ll-{l.label}",
                                            x1: "{l.anchor_x:.1}",
                                            y1: "{l.anchor_y:.1}",
                                            x2: "{l.tag_x:.1}",
                                            y2: "{l.tag_y:.1}",
                                            stroke: "currentColor",
                                            stroke_width: "1.1",
                                            stroke_dasharray: "4 2.5",
                                            opacity: "0.60",
                                        }
                                    }
                                }
                                for g in &datum_overlay.grids {
                                    {
                                        let left_pct = (g.bubble_x / vp_wf) * 100.0;
                                        let top_pct = (g.bubble_y / vp_hf) * 100.0;
                                        let style = format!("left: {left_pct:.2}%; top: {top_pct:.2}%;");
                                        rsx! {
                                            span {
                                                key: "gb-{g.label}",
                                                class: "grid-bubble-3d tabular-nums",
                                                style: "{style}",
                                                "{g.label}"
                                            }
                                        }
                                    }
                                }
                                for l in &datum_overlay.levels {
                                    {
                                        let clamped_left_px =
                                            (l.tag_x - 86.0).clamp(16.0, (vp_wf - 108.0).max(16.0));
                                        let left_pct = (clamped_left_px / vp_wf) * 100.0;
                                        let top_pct = (l.tag_y / vp_hf) * 100.0;
                                        let style = format!("left: {left_pct:.2}%; top: {top_pct:.2}%;");
                                        rsx! {
                                            span {
                                                key: "lt-{l.label}",
                                                class: "level-tag-3d tabular-nums",
                                                style: "{style}",
                                                span { class: "level-tag-dot" }
                                                "{l.label}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Interactive ghost preview line + End XYZ snap pill + live temporary dimension
                // projected directly from real 3D Level 02 coordinates
                if let Some((x0, y0, x1, y1)) = ghost_proj {
                    {
                        let vb = format!("0 0 {vp_wf:.1} {vp_hf:.1}");
                        let snap_left = (((x1 - 24.0) / vp_wf) * 100.0).clamp(2.0, 86.0);
                        let snap_top = (((y1 + 14.0) / vp_hf) * 100.0).clamp(4.0, 90.0);
                        let mid_x = 0.5 * (x0 + x1);
                        let high_y = y0.min(y1);
                        let dim_left = (((mid_x - 104.0) / vp_wf) * 100.0).clamp(2.0, 70.0);
                        let dim_top = (((high_y - 38.0) / vp_hf) * 100.0).clamp(4.0, 88.0);
                        let snap_style = format!("left: {snap_left:.2}%; top: {snap_top:.2}%;");
                        let dim_style = format!("left: {dim_left:.2}%; top: {dim_top:.2}%;");
                        rsx! {
                            div { class: "viewport-ghost-overlay",
                                svg {
                                    class: "ghost-svg",
                                    width: "{vp_w}",
                                    height: "{vp_h}",
                                    view_box: "{vb}",
                                    fill: "none",
                                    line {
                                        x1: "{x0:.1}",
                                        y1: "{y0:.1}",
                                        x2: "{x1:.1}",
                                        y2: "{y1:.1}",
                                        stroke: "#3b82f6",
                                        stroke_width: "2.5",
                                        stroke_dasharray: "7 4",
                                    }
                                    circle {
                                        cx: "{x0:.1}",
                                        cy: "{y0:.1}",
                                        r: "5.5",
                                        fill: "#3b82f6",
                                        stroke: "#ffffff",
                                        stroke_width: "1.5",
                                    }
                                    rect {
                                        x: "{x1 - 6.0:.1}",
                                        y: "{y1 - 6.0:.1}",
                                        width: "12",
                                        height: "12",
                                        fill: "#10b981",
                                        stroke: "#ffffff",
                                        stroke_width: "1.5",
                                    }
                                }
                                div { class: "ghost-snap-pill", style: "{snap_style}", "{ghost_snap_label}" }
                                div { class: "ghost-dim-pill tabular-nums", style: "{dim_style}",
                                    "{ghost_span_label} · {ghost_label}"
                                }
                            }
                        }
                    }
                }
            }

            // Crisp ViewCube (TOP / FRONT / RIGHT) top-right
            if !compact {
                div { class: "viewcube-hud",
                    button {
                        class: "viewcube-face viewcube-top",
                        title: "Top Plan View",
                        onclick: move |_| set_preset_view(-0.68, 1.48, "TOP"),
                        "TOP"
                    }
                    div { class: "viewcube-mid-row",
                        button {
                            class: "viewcube-face",
                            title: "Front Elevation View",
                            onclick: move |_| set_preset_view(-std::f64::consts::FRAC_PI_2, 0.08, "FRONT"),
                            "FRONT"
                        }
                        button {
                            class: "viewcube-face",
                            title: "Right Elevation View",
                            onclick: move |_| set_preset_view(0.0, 0.08, "RIGHT"),
                            "RIGHT"
                        }
                    }
                    div { class: "viewcube-actions",
                        button {
                            class: "viewcube-mini-btn",
                            title: "Home Isometric View",
                            onclick: move |_| {
                                set_preset_view(-0.68, 0.36, "ISO");
                                let mut app = state.write();
                                let _ = app.fit_view();
                                sync_bridge(&bridge.read(), &app);
                            },
                            "ISO"
                        }
                        button {
                            class: "viewcube-mini-btn",
                            title: "Fit Scene",
                            onclick: move |_| {
                                let mut app = state.write();
                                let _ = app.fit_view();
                                sync_bridge(&bridge.read(), &app);
                            },
                            "FIT"
                        }
                    }
                }
            }

            // Bottom-left linear scale bar ONLY in Orthographic mode (plus active section chip)
            if matches!(camera.projection, ProjectionMode::Orthographic { .. }) || section_enabled {
                div { class: "viewport-bottom-left-hud",
                    if matches!(camera.projection, ProjectionMode::Orthographic { .. }) {
                        div { class: "scale-bar-chip",
                            span { class: "scale-bar-line" }
                            span { class: "tabular-nums", "5 m" }
                        }
                    }
                    if section_enabled {
                        div { class: "section-active-chip", "SECTION BOX ACTIVE · Z CUT" }
                    }
                }
            }

            // Bottom-right FEA displacement or BS 8666 Rebar Cage legend
            if analysis_overlay {
                div { class: "fea-legend-hud",
                    div { class: "fea-legend-title",
                        span { "Displacement δ" }
                        span { class: "tabular-nums", "SLS 01" }
                    }
                    div { class: "fea-legend-bar" }
                    div { class: "fea-legend-ticks tabular-nums",
                        span { "0.0 mm" }
                        span { "2.5 mm" }
                        span { "5.0 mm" }
                    }
                }
            } else if show_rebar_cages {
                div { class: "rebar-legend-hud",
                    div { class: "fea-legend-title",
                        span { "Rebar Cage 3D" }
                        span { class: "tabular-nums", "B500B" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot rebar-dot-main" }
                        span { class: "rebar-legend-text", "B20 / B25 Main Bars" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot rebar-dot-link" }
                        span { class: "rebar-legend-text", "B10 Shape 51 · 40 mm" }
                    }
                }
            } else if show_mep_systems {
                div { class: "rebar-legend-hud mep-legend-hud",
                    div { class: "fea-legend-title",
                        span { "MEP Systems 3D" }
                        span { class: "tabular-nums", "mepr 0.2" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot mep-dot-duct" }
                        span { class: "rebar-legend-text", "Supply Duct (500×300)" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot mep-dot-chw-s" }
                        span { class: "rebar-legend-text", "CHW Supply (CHW-S)" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot mep-dot-chw-r" }
                        span { class: "rebar-legend-text", "CHW Return (CHW-R)" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot mep-dot-fire" }
                        span { class: "rebar-legend-text", "Fire Riser (FIRE-R)" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot mep-dot-diffuser" }
                        span { class: "rebar-legend-text", "Supply Diffuser (600×600)" }
                    }
                }
            } else if show_civil_site {
                div { class: "rebar-legend-hud civil-legend-hud",
                    div { class: "fea-legend-title",
                        span { "Civil Site 3D" }
                        span { class: "tabular-nums", "TIN 0.5m" }
                    }
                    div { class: "civil-legend-bar" }
                    div { class: "fea-legend-ticks tabular-nums",
                        span { "-1.6 m" }
                        span { "+0.0 m" }
                        span { "+3.2 m" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot civil-dot-road" }
                        span { class: "rebar-legend-text", "Road Corridor (6.5 m)" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot civil-dot-water" }
                        span { class: "rebar-legend-text", "OSD Stormwater Pond" }
                    }
                }
            }
        }
    }
}

/// Projects two 3D world-space points `[x, y, z]` into 2D viewport pixel coordinates
/// `(x0, y0, x1, y1)` using `camera.view_proj_f64(aspect)`.
fn project_world_segment(
    camera: &OrbitCamera,
    vp_w: f64,
    vp_h: f64,
    a: [f64; 3],
    b: [f64; 3],
) -> Option<(f64, f64, f64, f64)> {
    let aspect = vp_w / vp_h.max(1.0);
    let vp = camera.view_proj_f64(aspect).ok()?;
    let (x0, y0) = project_with_vp(&vp, vp_w, vp_h, a)?;
    let (x1, y1) = project_with_vp(&vp, vp_w, vp_h, b)?;
    Some((x0, y0, x1, y1))
}

#[derive(Debug, Clone, Copy)]
struct ProjectedGridBubble {
    label: &'static str,
    anchor_x: f64,
    anchor_y: f64,
    bubble_x: f64,
    bubble_y: f64,
}

#[derive(Debug, Clone, Copy)]
struct ProjectedLevelTag {
    label: &'static str,
    anchor_x: f64,
    anchor_y: f64,
    tag_x: f64,
    tag_y: f64,
}

#[derive(Debug, Default)]
struct DatumCallouts {
    grids: Vec<ProjectedGridBubble>,
    levels: Vec<ProjectedLevelTag>,
}

fn project_with_vp(vp: &[[f64; 4]; 4], vp_w: f64, vp_h: f64, p: [f64; 3]) -> Option<(f64, f64)> {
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

fn project_datum_callouts(camera: &OrbitCamera, vp_w: f64, vp_h: f64) -> DatumCallouts {
    let aspect = vp_w / vp_h.max(1.0);
    let Ok(vp) = camera.view_proj_f64(aspect) else {
        return DatumCallouts::default();
    };

    let in_safe_frame = |x: f64, y: f64, right_margin: f64| -> bool {
        let in_bounds = x >= 22.0 && x <= vp_w - right_margin && y >= 18.0 && y <= vp_h - 38.0;
        let hits_viewcube = x > vp_w - 138.0 && y < 112.0;
        in_bounds && !hits_viewcube
    };

    let grid_defs: [(&str, [f64; 3], [f64; 3]); 7] = [
        ("1", [0.0, -0.35, 0.0], [0.0, -1.85, 0.0]),
        ("2", [6.0, -0.35, 0.0], [6.0, -1.85, 0.0]),
        ("3", [12.0, -0.35, 0.0], [12.0, -1.85, 0.0]),
        ("4", [18.0, -0.35, 0.0], [18.0, -1.85, 0.0]),
        ("A", [-0.35, 0.0, 0.0], [-1.65, 0.0, 0.0]),
        ("B", [-0.35, 6.0, 0.0], [-1.65, 6.0, 0.0]),
        ("C", [-0.35, 12.0, 0.0], [-1.65, 12.0, 0.0]),
    ];

    let mut grids = Vec::with_capacity(grid_defs.len());
    for (label, anchor, bubble) in grid_defs {
        if let (Some((ax, ay)), Some((bx, by))) = (
            project_with_vp(&vp, vp_w, vp_h, anchor),
            project_with_vp(&vp, vp_w, vp_h, bubble),
        ) && in_safe_frame(bx, by, 24.0)
        {
            grids.push(ProjectedGridBubble {
                label,
                anchor_x: ax,
                anchor_y: ay,
                bubble_x: bx,
                bubble_y: by,
            });
        }
    }

    let level_defs: [(&str, f64); 4] = [
        ("L01 +0.0 m", 0.0),
        ("L02 +3.6 m", 3.6),
        ("L03 +7.2 m", 7.2),
        ("Roof +10.8 m", 10.8),
    ];

    let mut levels = Vec::with_capacity(level_defs.len());
    for (label, z) in level_defs {
        let anchor = [-0.35, 12.4, z];
        let tag = [-2.4, 12.4, z];
        if let (Some((ax, ay)), Some((tx, ty))) = (
            project_with_vp(&vp, vp_w, vp_h, anchor),
            project_with_vp(&vp, vp_w, vp_h, tag),
        ) && ty >= 18.0
            && ty <= vp_h - 38.0
            && ax >= 0.0
            && ax <= vp_w
        {
            let clamped_tag_right = tx.clamp(104.0, (vp_w - 20.0).max(104.0));
            levels.push(ProjectedLevelTag {
                label,
                anchor_x: ax,
                anchor_y: ay,
                tag_x: clamped_tag_right,
                tag_y: ty,
            });
        }
    }

    DatumCallouts { grids, levels }
}
