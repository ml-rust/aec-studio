//! Clean 3D BIM viewport canvas hosting [`AecrViewportWidget`], pointer orbit/pan/zoom/pick,
//! crisp `ViewCube` (`TOP / FRONT / RIGHT`), bottom-left scale bar, live authoring snap/dimension
//! ghost overlay, and FEA displacement/utilization legend.
//!
//! Zero floating authoring toolbars on the canvas — all tools live in the single docked
//! `40px` Action Toolstrip.

use aecr_view::OrbitCamera;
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
        analysis_overlay,
        load_case,
        section_enabled,
        camera,
        viewport_size,
    ) = {
        let app = state.read();
        (
            app.authoring.active_tool,
            app.authoring.pending_start,
            app.analysis_overlay,
            app.active_load_case.clone(),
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
    let ghost_proj = if show_ghost {
        let p0 = pending_start.unwrap_or([6.0, 0.0, 3.6]);
        let p1 = [p0[0] + 6.0, p0[1], p0[2]];
        project_world_segment(&camera, vp_wf, vp_hf, p0, p1)
    } else {
        None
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
                    if current_drag.kind == DragKind::None {
                        return;
                    }
                    let coords = evt.element_coordinates();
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

                // Interactive ghost preview line + Endpoint snap pill + live temporary dimension
                // projected directly from real 3D Level 02 column-top coordinates
                if let Some((x0, y0, x1, y1)) = ghost_proj {
                    {
                        let vb = format!("0 0 {vp_wf:.1} {vp_hf:.1}");
                        let snap_left = ((x0 / vp_wf) * 100.0).clamp(2.0, 86.0);
                        let snap_top = (((y0 + 14.0) / vp_hf) * 100.0).clamp(4.0, 90.0);
                        let mid_x = 0.5 * (x0 + x1);
                        let mid_y = 0.5 * (y0 + y1);
                        let dim_left = (((mid_x - 76.0) / vp_wf) * 100.0).clamp(2.0, 72.0);
                        let dim_top = (((mid_y - 30.0) / vp_hf) * 100.0).clamp(4.0, 88.0);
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
                                        stroke_width: "3",
                                        stroke_dasharray: "7 4",
                                    }
                                    rect {
                                        x: "{x0 - 6.0:.1}",
                                        y: "{y0 - 6.0:.1}",
                                        width: "12",
                                        height: "12",
                                        fill: "#10b981",
                                        stroke: "#ffffff",
                                        stroke_width: "1.5",
                                    }
                                    circle {
                                        cx: "{x1:.1}",
                                        cy: "{y1:.1}",
                                        r: "5.5",
                                        fill: "#3b82f6",
                                        stroke: "#ffffff",
                                        stroke_width: "1.5",
                                    }
                                }
                                div { class: "ghost-snap-pill", style: "{snap_style}", "Endpoint" }
                                div { class: "ghost-dim-pill tabular-nums", style: "{dim_style}",
                                    "6,000 mm · {ghost_label}"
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

            // Bottom-left scale bar (plus active section chip when clipping is on)
            div { class: "viewport-bottom-left-hud",
                div { class: "scale-bar-chip",
                    span { class: "scale-bar-line" }
                    span { class: "tabular-nums", "5 m" }
                }
                if section_enabled {
                    div { class: "section-active-chip", "SECTION BOX ACTIVE · Z CUT" }
                }
            }

            // Bottom-right FEA displacement/utilization legend when Analysis overlay is active
            if analysis_overlay {
                div { class: "fea-legend-hud",
                    div { class: "fea-legend-title",
                        span { "Displacement δ" }
                        span { class: "tabular-nums", "{load_case}" }
                    }
                    div { class: "fea-legend-bar" }
                    div { class: "fea-legend-ticks tabular-nums",
                        span { "0.0 mm" }
                        span { "2.5 mm" }
                        span { "5.0 mm" }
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
    let project = |p: [f64; 3]| -> Option<(f64, f64)> {
        let cx = vp[0][0] * p[0] + vp[1][0] * p[1] + vp[2][0] * p[2] + vp[3][0];
        let cy = vp[0][1] * p[0] + vp[1][1] * p[1] + vp[2][1] * p[2] + vp[3][1];
        let cw = vp[0][3] * p[0] + vp[1][3] * p[1] + vp[2][3] * p[2] + vp[3][3];
        if !cw.is_finite() || cw <= 1e-5 {
            return None;
        }
        let sx = (cx / cw * 0.5 + 0.5) * vp_w;
        let sy = (0.5 - cy / cw * 0.5) * vp_h;
        (sx.is_finite() && sy.is_finite()).then_some((sx, sy))
    };
    let (x0, y0) = project(a)?;
    let (x1, y1) = project(b)?;
    Some((x0, y0, x1, y1))
}
