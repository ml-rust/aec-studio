//! Clean 3D BIM viewport canvas hosting [`AecrViewportWidget`], pointer orbit/pan/zoom/pick,
//! live projected 3D `ViewCube` with RGB `X / Y / Z` orientation triad, bottom-left scale bar,
//! live authoring snap/dimension ghost overlay, and FEA displacement/utilization legend.
//!
//! Zero floating authoring toolbars on the canvas — all tools live in the single docked
//! `40px` Action Toolstrip.

use std::f64::consts::{FRAC_PI_2, PI};

use aecr_pig::SnapKind;
use aecr_view::{FACE_MAX_X, FACE_MAX_Y, FACE_MAX_Z, OrbitCamera, ProjectionMode};
use dioxus_native::CustomWidgetAttr;
use dioxus_native::prelude::dioxus_html::geometry::WheelDelta;
use dioxus_native::prelude::dioxus_html::input_data::MouseButton;
use dioxus_native::prelude::*;

use crate::assistant_state::{AssistantUiState, PopupDragMode, PopupDragState};
use crate::authoring::AuthoringTool;
use crate::components::assistant::AssistantDrawer;
use crate::state::{
    AppState, AppearanceProfile, CameraSignalState, NavigationMode, SelectionSignalState, ThemeMode,
};
use crate::thermal_detail::meridian_thermal_envelope;
use crate::units::{DisplayUnitSystem, format_length_si};
use crate::viewport_bridge::{
    AecrViewportWidget, SharedViewportBridge, bridge_size, hit_test_section_handle,
    project_peer_cursors, project_section_handles, sync_bridge,
};

/// Normalized trackpad or mouse-wheel gesture intent derived from a raw [`WheelDelta`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NormalizedWheelAction {
    /// Continuous zoom in/out measured in standardized mouse-wheel notches (positive = zoom out).
    Zoom {
        /// Normalized notch delta (`Pixels / 120.0`, `Lines / 3.0`, `Pages * 3.0`, pinch `* 2.0`).
        notches: f64,
    },
    /// Screen-aligned camera pan in logical CSS pixels.
    Pan {
        /// Horizontal pan delta in logical pixels.
        dx_px: f64,
        /// Vertical pan delta in logical pixels.
        dy_px: f64,
    },
}

/// Normalizes trackpad pixel deltas, discrete mouse-wheel line deltas, page deltas, pinch-zoom
/// (`Ctrl`/`Meta` + wheel), and horizontal / `Shift`+wheel pan gestures.
#[must_use]
pub fn normalize_wheel_input(
    delta: WheelDelta,
    ctrl_or_meta: bool,
    shift: bool,
) -> NormalizedWheelAction {
    let (dx_notches, dy_notches, dx_px, dy_px) = match delta {
        WheelDelta::Pixels(v) => (v.x / 120.0, v.y / 120.0, v.x, v.y),
        WheelDelta::Lines(v) => (v.x / 3.0, v.y / 3.0, v.x * 40.0, v.y * 40.0),
        WheelDelta::Pages(v) => (v.x * 3.0, v.y * 3.0, v.x * 360.0, v.y * 360.0),
    };

    if ctrl_or_meta {
        return NormalizedWheelAction::Zoom {
            notches: dy_notches * 2.0,
        };
    }

    if shift {
        if dx_px.abs() > 1e-6 {
            return NormalizedWheelAction::Pan { dx_px, dy_px };
        }
        return NormalizedWheelAction::Pan {
            dx_px: dy_px,
            dy_px: 0.0,
        };
    }

    if dx_notches.abs() > dy_notches.abs() * 1.25 && dx_px.abs() > 1e-6 {
        return NormalizedWheelAction::Pan { dx_px, dy_px };
    }

    NormalizedWheelAction::Zoom {
        notches: dy_notches,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DragKind {
    #[default]
    None,
    Orbit,
    Pan,
    SectionHandle(usize),
}

#[derive(Debug, Clone, Copy, Default)]
struct PointerDragState {
    kind: DragKind,
    last_x: f64,
    last_y: f64,
    moved_px: f64,
}

/// Mutates `Signal<AppState>` without notifying unrelated subscribers (sidebar, inspector,
/// schedule) during high-frequency viewport camera/hover updates; viewport consumers subscribe
/// to `Signal<CameraSignalState>` and `Signal<SelectionSignalState>` instead.
#[allow(deprecated)]
fn with_silent_app_mut<R>(state: &mut Signal<AppState>, f: impl FnOnce(&mut AppState) -> R) -> R {
    let mut guard = state.write_silent();
    f(&mut guard)
}

/// Interactive 3D BIM viewport canvas with ViewCube, scale bar, authoring ghost, and FEA legend.
#[component]
pub fn Viewport(#[props(default = false)] compact: bool) -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let mut camera_signal = use_context::<Signal<CameraSignalState>>();
    let mut selection_signal = use_context::<Signal<SelectionSignalState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut assistant = try_consume_context::<Signal<AssistantUiState>>();
    let mut popup_drag = try_consume_context::<Signal<Option<PopupDragState>>>();
    let mut drag = use_signal(PointerDragState::default);

    let widget_attr = use_hook(|| {
        let widget = AecrViewportWidget::new(bridge.read().clone());
        CustomWidgetAttr::new(widget)
    });

    let cam_state = camera_signal.read().clone();
    let sel_state = selection_signal.read().clone();
    let has_selection = !sel_state.selected_ids.is_empty();
    let is_visibility_filtered = sel_state.visibility_filtered;
    let (
        active_tool,
        pending_start,
        preview_cursor,
        last_snap,
        alignment_guides,
        display_unit_system,
        analysis_overlay,
        show_rebar_cages,
        show_mep_systems,
        show_civil_site,
        civil_summary,
        show_electrical,
        show_thermal_envelope,
        section_enabled,
        section_box,
        camera,
        navigation_mode,
        appearance_profile,
        measure,
        typed_dim,
        theme,
        viewport_size,
        drop_zone_active,
        peer_presences,
    ) = {
        let app = state.read();
        (
            sel_state.active_tool,
            app.authoring.pending_start,
            app.authoring.preview_cursor,
            app.authoring.last_snap,
            app.authoring.alignment_guides.clone(),
            app.display_unit_system,
            app.analysis_overlay,
            app.show_rebar_cages,
            app.show_mep_systems,
            app.show_civil_site,
            app.civil_summary.clone(),
            app.show_electrical,
            app.show_thermal_envelope,
            cam_state.section_enabled,
            cam_state.section_box,
            cam_state.camera,
            cam_state.navigation_mode,
            app.appearance_profile,
            app.measure,
            app.typed_dim.clone(),
            app.theme,
            cam_state.viewport_size,
            app.drop_zone_active,
            app.peer_presences.clone(),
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
        let span_str = if display_unit_system == DisplayUnitSystem::Mm {
            let mm = (span_m * 1000.0).round() as i64;
            if mm >= 1000 {
                format!("{},{:03} mm", mm / 1000, mm % 1000)
            } else {
                format!("{mm} mm")
            }
        } else {
            format_length_si(span_m, display_unit_system)
        };
        let snap_str = last_snap
            .map(|s| match s.kind {
                SnapKind::Endpoint => "Endpoint",
                SnapKind::GridIntersection => "Grid",
                SnapKind::Intersection => "Intersect",
                SnapKind::Midpoint => "Midpoint",
                SnapKind::Center => "Center",
                SnapKind::Perpendicular => "Perp",
                SnapKind::PointCloud => "Point Cloud",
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

    let projected_guides: Vec<(f64, f64, f64, f64, String)> =
        if !compact && !alignment_guides.is_empty() {
            alignment_guides
                .iter()
                .filter_map(|g| {
                    let (gx0, gy0, gx1, gy1) =
                        project_world_segment(&camera, vp_wf, vp_hf, g.start_m, g.end_m)?;
                    Some((gx0, gy0, gx1, gy1, g.label.clone()))
                })
                .collect()
        } else {
            Vec::new()
        };

    let measure_proj = if !compact && measure.active {
        if let (Some(p0), Some(p1)) = (measure.start_m, measure.end_m) {
            project_world_segment(&camera, vp_wf, vp_hf, p0, p1)
        } else {
            None
        }
    } else {
        None
    };
    let measure_readout = if measure.active {
        measure.format_readout().or_else(|| {
            if measure.start_m.is_some() {
                Some("Measure: click end point".to_owned())
            } else {
                Some("Measure: click start point".to_owned())
            }
        })
    } else {
        None
    };

    let datum_overlay = if !compact {
        project_datum_callouts(&camera, vp_wf, vp_hf)
    } else {
        DatumCallouts::default()
    };

    let section_handles = if !compact && section_enabled {
        project_section_handles(&camera, &section_box, vp_wf, vp_hf)
    } else {
        Vec::new()
    };

    let peer_cursors = if !compact && !peer_presences.is_empty() {
        project_peer_cursors(&camera, &peer_presences, vp_wf, vp_hf)
    } else {
        Vec::new()
    };

    let section_chip_label = if section_enabled {
        let mut parts = Vec::new();
        let axes = [
            ('X', 0_usize, FACE_MAX_X),
            ('Y', 1_usize, FACE_MAX_Y),
            ('Z', 2_usize, FACE_MAX_Z),
        ];
        for (ch, axis, face) in axes {
            if section_box.active[face] {
                parts.push(format!("{ch} {:.2}m", section_box.max[axis]));
            }
        }
        if parts.is_empty() {
            "SECTION BOX ACTIVE".to_owned()
        } else {
            format!("SECTION CUT · {}", parts.join(" · "))
        }
    } else {
        String::new()
    };

    rsx! {
        section {
            class: "viewport-stage-shell",
            onmousemove: move |evt| {
                let Some(active_drag) = popup_drag.as_ref().and_then(|s| *s.peek()) else {
                    return;
                };
                let Some(ref mut ui_sig) = assistant else {
                    return;
                };
                let coords = evt.client_coordinates();
                let dx = coords.x as f32 - active_drag.start_pointer_x;
                let dy = coords.y as f32 - active_drag.start_pointer_y;
                if let Some((w, h)) = bridge_size(&bridge.read()) {
                    let next_cam = with_silent_app_mut(&mut state, |app| {
                        app.set_viewport_size(w, h);
                        app.camera_signal_state()
                    });
                    if *camera_signal.peek() != next_cam {
                        camera_signal.set(next_cam);
                    }
                }
                let (vp_w, vp_h) = camera_signal.peek().viewport_size;
                let vp_wf = vp_w as f32;
                let vp_hf = vp_h as f32;
                let mut next = active_drag.start_rect;
                match active_drag.mode {
                    PopupDragMode::Move => {
                        let base_x = if active_drag.start_rect.docked_right {
                            (vp_wf - active_drag.start_rect.width - 12.0).max(12.0)
                        } else {
                            active_drag.start_rect.x
                        };
                        next.x = base_x + dx;
                        next.y += dy;
                        next.docked_right = (next.x + next.width + 24.0) >= vp_wf;
                    }
                    PopupDragMode::ResizeBottomRight => {
                        next.width += dx;
                        next.height += dy;
                        next.docked_right = false;
                    }
                    PopupDragMode::ResizeLeft => {
                        let clamped_w = (active_drag.start_rect.width - dx).clamp(300.0, 640.0);
                        let applied_dx = active_drag.start_rect.width - clamped_w;
                        if !active_drag.start_rect.docked_right {
                            next.x = active_drag.start_rect.x + applied_dx;
                        }
                        next.width = clamped_w;
                    }
                    PopupDragMode::ResizeBottom => {
                        next.height += dy;
                    }
                }
                next.clamp_to_viewport(vp_wf, vp_hf);
                ui_sig.write().popup_rect = next;
            },
            onmouseup: move |_| {
                if let Some(ref mut drag_sig) = popup_drag
                    && drag_sig.peek().is_some()
                {
                    drag_sig.set(None);
                }
            },
            div {
                class: "viewport-canvas-stage",
                onmousedown: move |evt| {
                    let coords = evt.element_coordinates();
                    let btn = evt.trigger_button();
                    let shift = evt.modifiers().shift();
                    if let Some((w, h)) = bridge_size(&bridge.read()) {
                        let next_cam = with_silent_app_mut(&mut state, |app| {
                            app.set_viewport_size(w, h);
                            app.camera_signal_state()
                        });
                        if *camera_signal.peek() != next_cam {
                            camera_signal.set(next_cam);
                        }
                    }
                    let (cur_section_on, cur_section_box, cur_cam, cur_vp) = {
                        let cam = camera_signal.peek();
                        (
                            cam.section_enabled,
                            cam.section_box,
                            cam.camera,
                            cam.viewport_size,
                        )
                    };
                    let handle_hit = if !compact
                        && cur_section_on
                        && btn == Some(MouseButton::Primary)
                        && !shift
                    {
                        hit_test_section_handle(
                            &cur_cam,
                            &cur_section_box,
                            f64::from(cur_vp.0.max(1)),
                            f64::from(cur_vp.1.max(1)),
                            coords.x,
                            coords.y,
                            18.0,
                        )
                    } else {
                        None
                    };
                    let kind = match (handle_hit, btn) {
                        (Some(handle), _) => DragKind::SectionHandle(handle.axis),
                        (None, Some(MouseButton::Auxiliary | MouseButton::Secondary)) => {
                            DragKind::Pan
                        }
                        (None, Some(MouseButton::Primary)) if shift => DragKind::Pan,
                        (None, Some(MouseButton::Primary)) => DragKind::Orbit,
                        _ => DragKind::None,
                    };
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
                        let cur_tool = selection_signal.peek().active_tool;
                        if cur_tool == AuthoringTool::Select {
                            let next_hover = with_silent_app_mut(&mut state, |app| {
                                app.hover_at(coords.x, coords.y)
                            });
                            if selection_signal.peek().hovered_id != next_hover {
                                selection_signal.write().hovered_id = next_hover;
                            }
                        } else {
                            let next_cam = with_silent_app_mut(&mut state, |app| {
                                if app.update_authoring_preview_cursor(coords.x, coords.y).is_some() {
                                    sync_bridge(&bridge.read(), app);
                                    Some(app.camera_signal_state())
                                } else {
                                    None
                                }
                            });
                            if let Some(cam) = next_cam {
                                camera_signal.set(cam);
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

                    // High-frequency camera/section drag mutates AppState silently and notifies
                    // only `camera_signal` so sidebar, schedule, and inspector never re-render.
                    let next_cam = with_silent_app_mut(&mut state, |app| {
                        let res = match current_drag.kind {
                            DragKind::Orbit => {
                                if app.navigation_mode == NavigationMode::Orbit {
                                    app.orbit_by(dx, dy)
                                } else {
                                    app.step_camera_walk_fly(0.0, 0.0, 0.0, -dx * 0.006, dy * 0.006)
                                }
                            }
                            DragKind::Pan => app.pan_by(dx, dy),
                            DragKind::SectionHandle(axis) => {
                                let (w, h) =
                                    bridge_size(&bridge.read()).unwrap_or(app.viewport_size);
                                let handles = project_section_handles(
                                    &app.camera,
                                    &app.section_box,
                                    f64::from(w.max(1)),
                                    f64::from(h.max(1)),
                                );
                                if let Some(hnd) = handles.into_iter().find(|h| h.axis == axis) {
                                    let delta_m = (dx * hnd.axis_ux + dy * hnd.axis_uy)
                                        / hnd.px_per_meter.max(4.0);
                                    app.adjust_section_face_max(axis, delta_m).map(|_| ())
                                } else {
                                    Ok(())
                                }
                            }
                            DragKind::None => Ok(()),
                        };
                        if let Err(err) = res {
                            app.status_message = format!("Viewport error: {err}");
                        }
                        sync_bridge(&bridge.read(), app);
                        app.camera_signal_state()
                    });
                    camera_signal.set(next_cam);
                },
                onmouseup: move |evt| {
                    let current_drag = *drag.read();
                    drag.set(PointerDragState::default());
                    if current_drag.kind == DragKind::Orbit && current_drag.moved_px < 4.0 {
                        let coords = evt.element_coordinates();
                        let (next_cam, next_sel) = {
                            let mut app = state.write();
                            if let Some((w, h)) = bridge_size(&bridge.read()) {
                                app.set_viewport_size(w, h);
                            }
                            if app.measure.active {
                                if let Err(err) = app.pick_measure_at(coords.x, coords.y) {
                                    app.status_message = format!("Measure error: {err}");
                                }
                            } else if app.authoring.active_tool == AuthoringTool::Select {
                                let shift = evt.modifiers().shift();
                                if let Err(err) =
                                    app.pick_at_with_modifiers(coords.x, coords.y, shift)
                                {
                                    app.status_message = format!("Pick error: {err}");
                                }
                            } else if let Err(err) =
                                app.handle_viewport_pixel_click(coords.x, coords.y)
                            {
                                app.status_message = format!("Authoring error: {err}");
                            }
                            sync_bridge(&bridge.read(), &app);
                            (app.camera_signal_state(), app.selection_signal_state())
                        };
                        if *camera_signal.peek() != next_cam {
                            camera_signal.set(next_cam);
                        }
                        if *selection_signal.peek() != next_sel {
                            selection_signal.set(next_sel);
                        }
                    }
                },
                onwheel: move |evt| {
                    let mods = evt.modifiers();
                    let action = normalize_wheel_input(
                        evt.delta(),
                        mods.ctrl() || mods.meta(),
                        mods.shift(),
                    );
                    let next_cam = with_silent_app_mut(&mut state, |app| {
                        let res = match action {
                            NormalizedWheelAction::Zoom { notches } => app.zoom_by(notches),
                            NormalizedWheelAction::Pan { dx_px, dy_px } => app.pan_by(dx_px, dy_px),
                        };
                        if let Err(err) = res {
                            app.status_message = format!("Viewport error: {err}");
                        }
                        sync_bridge(&bridge.read(), app);
                        app.camera_signal_state()
                    });
                    camera_signal.set(next_cam);
                },
                object {
                    class: "viewport-surface",
                    data: widget_attr,
                }

                if !compact && drop_zone_active {
                    div { class: "viewport-drop-overlay",
                        div { class: "viewport-drop-card",
                            span { class: "pill-badge badge-accent", "IMPORT" }
                            span { class: "viewport-drop-title", "Drop file to import into AEC Studio" }
                            span { class: "viewport-drop-hint", "IFC · DXF · STL · OBJ · GLB · LAS/LAZ · E57 · IDS · .aecrt" }
                        }
                    }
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

                // Interactive ghost preview line + alignment guides + End XYZ snap pill + live
                // temporary dimension projected directly from real 3D coordinates.
                if ghost_proj.is_some() || !projected_guides.is_empty() {
                    {
                        let vb = format!("0 0 {vp_wf:.1} {vp_hf:.1}");
                        rsx! {
                            div { class: "viewport-ghost-overlay",
                                svg {
                                    class: "ghost-svg",
                                    width: "{vp_w}",
                                    height: "{vp_h}",
                                    view_box: "{vb}",
                                    fill: "none",
                                    for (g_idx, (gx0, gy0, gx1, gy1, _lbl)) in projected_guides.iter().enumerate() {
                                        line {
                                            key: "guide-{g_idx}",
                                            x1: "{gx0:.1}",
                                            y1: "{gy0:.1}",
                                            x2: "{gx1:.1}",
                                            y2: "{gy1:.1}",
                                            stroke: "#10b981",
                                            stroke_width: "1.4",
                                            stroke_dasharray: "5 4",
                                            opacity: "0.85",
                                        }
                                    }
                                    if let Some((x0, y0, x1, y1)) = ghost_proj {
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
                                }
                                if let Some((x0, y0, x1, y1)) = ghost_proj {
                                    {
                                        let snap_left = (((x1 - 24.0) / vp_wf) * 100.0).clamp(2.0, 86.0);
                                        let snap_top = (((y1 + 14.0) / vp_hf) * 100.0).clamp(4.0, 90.0);
                                        let mid_x = 0.5 * (x0 + x1);
                                        let high_y = y0.min(y1);
                                        let dim_left = (((mid_x - 104.0) / vp_wf) * 100.0).clamp(2.0, 70.0);
                                        let dim_top = (((high_y - 38.0) / vp_hf) * 100.0).clamp(4.0, 88.0);
                                        let snap_style = format!("left: {snap_left:.2}%; top: {snap_top:.2}%;");
                                        let dim_style = format!("left: {dim_left:.2}%; top: {dim_top:.2}%;");
                                        rsx! {
                                            div { class: "ghost-snap-pill", style: "{snap_style}", "{ghost_snap_label}" }
                                            div { class: "ghost-dim-pill tabular-nums", style: "{dim_style}",
                                                "{ghost_span_label} · {ghost_label}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Compact live typed dimension input pill (shown only when typed_dim.active)
                if !compact && typed_dim.active {
                    div { class: "typed-dim-pill",
                        span { class: "typed-dim-label", "L (mm)" }
                        input {
                            class: "typed-dim-input tabular-nums",
                            r#type: "text",
                            value: "{typed_dim.length_mm}",
                            onfocusin: move |_| state.write().set_text_input_focused(true),
                            onfocusout: move |_| state.write().set_text_input_focused(false),
                            oninput: move |evt| {
                                state.write().typed_dim.length_mm = evt.value();
                            },
                            onkeydown: move |evt| {
                                match evt.key() {
                                    Key::Named(NamedKey::Enter) => {
                                        let mut app = state.write();
                                        if let Err(err) = app.apply_typed_dimension() {
                                            app.status_message = format!("Dimension error: {err}");
                                        }
                                        sync_bridge(&bridge.read(), &app);
                                    }
                                    Key::Named(NamedKey::Escape) => {
                                        let mut app = state.write();
                                        app.typed_dim.active = false;
                                        app.set_text_input_focused(false);
                                    }
                                    _ => {}
                                }
                            },
                        }
                        span { class: "typed-dim-label", "∠ (°)" }
                        input {
                            class: "typed-dim-input typed-dim-angle tabular-nums",
                            r#type: "text",
                            value: "{typed_dim.angle_deg}",
                            onfocusin: move |_| state.write().set_text_input_focused(true),
                            onfocusout: move |_| state.write().set_text_input_focused(false),
                            oninput: move |evt| {
                                state.write().typed_dim.angle_deg = evt.value();
                            },
                            onkeydown: move |evt| {
                                match evt.key() {
                                    Key::Named(NamedKey::Enter) => {
                                        let mut app = state.write();
                                        if let Err(err) = app.apply_typed_dimension() {
                                            app.status_message = format!("Dimension error: {err}");
                                        }
                                        sync_bridge(&bridge.read(), &app);
                                    }
                                    Key::Named(NamedKey::Escape) => {
                                        let mut app = state.write();
                                        app.typed_dim.active = false;
                                        app.set_text_input_focused(false);
                                    }
                                    _ => {}
                                }
                            },
                        }
                        button {
                            class: "btn btn-active typed-dim-apply",
                            onclick: move |_| {
                                let mut app = state.write();
                                if let Err(err) = app.apply_typed_dimension() {
                                    app.status_message = format!("Dimension error: {err}");
                                }
                                sync_bridge(&bridge.read(), &app);
                            },
                            "Apply"
                        }
                    }
                }

                // Interactive 3D point-to-point measure dimension line + endpoint ticks + floating pill
                if !compact && measure.active {
                    {
                        let vb = format!("0 0 {vp_wf:.1} {vp_hf:.1}");
                        rsx! {
                            div { class: "viewport-measure-overlay",
                                if let Some((x0, y0, x1, y1)) = measure_proj {
                                    {
                                        let dx = x1 - x0;
                                        let dy = y1 - y0;
                                        let len = dx.hypot(dy).max(1.0);
                                        let nx = (-dy / len) * 7.5;
                                        let ny = (dx / len) * 7.5;
                                        let mid_x = 0.5 * (x0 + x1);
                                        let mid_y = 0.5 * (y0 + y1);
                                        let pill_left =
                                            (((mid_x - 130.0) / vp_wf) * 100.0).clamp(2.0, 62.0);
                                        let pill_top =
                                            (((mid_y - 34.0) / vp_hf) * 100.0).clamp(12.0, 86.0);
                                        let pill_style =
                                            format!("left: {pill_left:.2}%; top: {pill_top:.2}%;");
                                        let readout_text = measure_readout.clone().unwrap_or_default();
                                        rsx! {
                                            svg {
                                                class: "measure-svg",
                                                width: "{vp_w}",
                                                height: "{vp_h}",
                                                view_box: "{vb}",
                                                fill: "none",
                                                line {
                                                    x1: "{x0:.1}",
                                                    y1: "{y0:.1}",
                                                    x2: "{x1:.1}",
                                                    y2: "{y1:.1}",
                                                    stroke: "#f59e0b",
                                                    stroke_width: "2.2",
                                                }
                                                line {
                                                    x1: "{x0 - nx:.1}",
                                                    y1: "{y0 - ny:.1}",
                                                    x2: "{x0 + nx:.1}",
                                                    y2: "{y0 + ny:.1}",
                                                    stroke: "#f59e0b",
                                                    stroke_width: "2.2",
                                                }
                                                line {
                                                    x1: "{x1 - nx:.1}",
                                                    y1: "{y1 - ny:.1}",
                                                    x2: "{x1 + nx:.1}",
                                                    y2: "{y1 + ny:.1}",
                                                    stroke: "#f59e0b",
                                                    stroke_width: "2.2",
                                                }
                                                circle {
                                                    cx: "{x0:.1}",
                                                    cy: "{y0:.1}",
                                                    r: "4.0",
                                                    fill: "#f59e0b",
                                                    stroke: "#0f172a",
                                                    stroke_width: "1.4",
                                                }
                                                circle {
                                                    cx: "{x1:.1}",
                                                    cy: "{y1:.1}",
                                                    r: "4.0",
                                                    fill: "#f59e0b",
                                                    stroke: "#0f172a",
                                                    stroke_width: "1.4",
                                                }
                                            }
                                            div {
                                                class: "measure-readout-pill tabular-nums",
                                                style: "{pill_style}",
                                                "{readout_text}"
                                            }
                                        }
                                    }
                                } else if let Some(ref prompt_text) = measure_readout {
                                    div {
                                        class: "measure-readout-pill measure-readout-top tabular-nums",
                                        "{prompt_text}"
                                    }
                                }
                            }
                        }
                    }
                }

                // Interactive +X / +Y / +Z section-box drag handle axis tags
                if !section_handles.is_empty() {
                    div { class: "viewport-section-handles",
                        for hnd in &section_handles {
                            {
                                let lx = (hnd.screen_x + 11.0).clamp(8.0, (vp_wf - 34.0).max(8.0));
                                let ly = (hnd.screen_y - 16.0).clamp(8.0, (vp_hf - 28.0).max(8.0));
                                let hits_viewcube = lx > vp_wf - 122.0 && ly < 192.0;
                                let style = format!(
                                    "left: {:.2}%; top: {:.2}%;",
                                    (lx / vp_wf) * 100.0,
                                    (ly / vp_hf) * 100.0
                                );
                                rsx! {
                                    if !hits_viewcube {
                                        span {
                                            key: "sh-{hnd.label}",
                                            class: "section-handle-pill tabular-nums",
                                            style: "{style}",
                                            "{hnd.label}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Live remote collaborator 3D cursor pins (rendered only when peers are present)
                if !peer_cursors.is_empty() {
                    div { class: "viewport-peer-cursors",
                        for pin in &peer_cursors {
                            if pin.visible {
                                {
                                    let [r, g, b, _] = pin.color_rgba;
                                    let style = format!(
                                        "left: {:.2}%; top: {:.2}%; --peer-color: rgb({r}, {g}, {b});",
                                        (pin.x_px / vp_wf) * 100.0,
                                        (pin.y_px / vp_hf) * 100.0
                                    );
                                    rsx! {
                                        div {
                                            key: "peer-{pin.actor_id.as_str()}",
                                            class: "peer-cursor-pin",
                                            style: "{style}",
                                            span { class: "peer-cursor-dot" }
                                            span { class: "peer-cursor-badge", "{pin.display_name}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Compact top-left viewport navigation, appearance profiler, and measure HUD
            if !compact {
                div { class: "viewport-nav-hud",
                    div { class: "vp-hud-seg",
                        for mode in NavigationMode::ALL {
                            button {
                                key: "nav-{mode.label()}",
                                class: if navigation_mode == mode {
                                    "vp-hud-btn active"
                                } else {
                                    "vp-hud-btn"
                                },
                                title: match mode {
                                    NavigationMode::Orbit => "Orbit Camera",
                                    NavigationMode::Walk => "Walk Camera (WASD, eye locked +1.65 m)",
                                    NavigationMode::Fly => "Fly Camera (WASD + Q/E)",
                                },
                                onclick: move |_| {
                                    let mut app = state.write();
                                    app.set_navigation_mode(mode);
                                    sync_bridge(&bridge.read(), &app);
                                },
                                "{mode.label()}"
                            }
                        }
                    }
                    div { class: "vp-hud-sep" }
                    button {
                        class: if appearance_profile != AppearanceProfile::Default {
                            "vp-hud-btn active"
                        } else {
                            "vp-hud-btn"
                        },
                        title: "Cycle Appearance Profiler preset (Default / Discipline / Level / Role / Clash X-Ray)",
                        onclick: move |_| {
                            let next = match appearance_profile {
                                AppearanceProfile::Default => AppearanceProfile::ByDiscipline,
                                AppearanceProfile::ByDiscipline => AppearanceProfile::ByLevel,
                                AppearanceProfile::ByLevel => AppearanceProfile::ByStructuralRole,
                                AppearanceProfile::ByStructuralRole => AppearanceProfile::ClashXRay,
                                AppearanceProfile::ClashXRay => AppearanceProfile::Default,
                            };
                            let mut app = state.write();
                            app.set_appearance_profile(next);
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Style: {appearance_profile.label()}"
                    }
                    div { class: "vp-hud-sep" }
                    button {
                        class: if measure.active {
                            "vp-hud-btn active"
                        } else {
                            "vp-hud-btn"
                        },
                        title: "3D Point-to-Point Measure (M)",
                        onclick: move |_| {
                            let mut app = state.write();
                            app.toggle_measure_tool();
                            sync_bridge(&bridge.read(), &app);
                        },
                        "Measure"
                    }
                    if has_selection || is_visibility_filtered {
                        div { class: "vp-hud-sep" }
                        if has_selection {
                            button {
                                class: if is_visibility_filtered {
                                    "vp-hud-btn active"
                                } else {
                                    "vp-hud-btn"
                                },
                                title: "Isolate selected element(s) via O(1) visibility allow-list",
                                onclick: move |_| {
                                    let next_sel = {
                                        let mut app = state.write();
                                        app.isolate_selected();
                                        sync_bridge(&bridge.read(), &app);
                                        app.selection_signal_state()
                                    };
                                    selection_signal.set(next_sel);
                                },
                                "Isolate"
                            }
                        }
                        if is_visibility_filtered {
                            button {
                                class: "vp-hud-btn",
                                title: "Show all elements (clear visibility filter)",
                                onclick: move |_| {
                                    let next_sel = {
                                        let mut app = state.write();
                                        app.show_all();
                                        sync_bridge(&bridge.read(), &app);
                                        app.selection_signal_state()
                                    };
                                    selection_signal.set(next_sel);
                                },
                                "Show All"
                            }
                        }
                    }
                }
            }

            // Live projected 3D ViewCube + ISO/FIT pills + RGB X/Y/Z orientation triad (top-right)
            if !compact {
                ViewCubeHud {
                    yaw_rad: camera.yaw_rad,
                    pitch_rad: camera.pitch_rad,
                    theme,
                    vp_width: vp_w,
                    vp_height: vp_h,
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
                        div { class: "section-active-chip tabular-nums", "{section_chip_label}" }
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
                        span { class: "rebar-legend-text", "Supply Duct (500×300 mm)" }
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
                        span { class: "rebar-legend-text", "Supply Diffuser (600×600 mm)" }
                    }
                }
            } else if show_civil_site {
                {
                    let (road_lbl, pipe_lbl, pipe_dot_cls) = match &civil_summary {
                        Some(cs) => {
                            let road = format!(
                                "Corridor ({} stn · {:.0} m³ pave)",
                                cs.corridor_stations, cs.corridor_pavement_m3
                            );
                            let hgl_status = if cs.pipe_passes_all_checks {
                                "PASS"
                            } else {
                                "FAIL"
                            };
                            let pipe = format!(
                                "Pipes: {} · {:.0} L/s · HGL {hgl_status}",
                                cs.pipe_count, cs.pipe_max_capacity_ls
                            );
                            let dot = if cs.pipe_passes_all_checks {
                                "rebar-dot civil-dot-water"
                            } else {
                                "rebar-dot mep-dot-fire"
                            };
                            (road, pipe, dot)
                        }
                        None => (
                            "Road Corridor (6.5 m)".to_owned(),
                            "OSD Stormwater Pond".to_owned(),
                            "rebar-dot civil-dot-water",
                        ),
                    };
                    rsx! {
                        div { class: "rebar-legend-hud civil-legend-hud",
                            div { class: "fea-legend-title",
                                span { "Civil Site 3D" }
                                span { class: "tabular-nums", "aecr-civil 0.12" }
                            }
                            div { class: "civil-legend-bar" }
                            div { class: "fea-legend-ticks tabular-nums",
                                span { "-1.6 m" }
                                span { "+0.0 m" }
                                span { "+3.2 m" }
                            }
                            div { class: "rebar-legend-row",
                                span { class: "rebar-dot civil-dot-road" }
                                span { class: "rebar-legend-text tabular-nums", "{road_lbl}" }
                            }
                            div { class: "rebar-legend-row",
                                span { class: "{pipe_dot_cls}" }
                                span { class: "rebar-legend-text tabular-nums", "{pipe_lbl}" }
                            }
                        }
                    }
                }
            } else if show_electrical {
                div { class: "rebar-legend-hud elec-legend-hud",
                    div { class: "fea-legend-title",
                        span { "Electrical 3D" }
                        span { class: "tabular-nums", "electr 0.2" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot elec-dot-msb" }
                        span { class: "rebar-legend-text", "TX-01 / MSB-01" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot elec-dot-busbar" }
                        span { class: "rebar-legend-text", "Busbar BB-01 (800 A)" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot elec-dot-tray" }
                        span { class: "rebar-legend-text", "Cable Tray (300×60 mm)" }
                    }
                    div { class: "rebar-legend-row",
                        span { class: "rebar-dot elec-dot-led" }
                        span { class: "rebar-legend-text", "LED Panel (600×600 mm)" }
                    }
                }
            } else if show_thermal_envelope {
                {
                    let peak_lbl = match meridian_thermal_envelope() {
                        Ok(t) => {
                            let peak = t
                                .surfaces
                                .iter()
                                .find(|s| s.is_peak)
                                .map_or(t.overall_ottv_w_m2, |s| s.heat_gain_w_m2);
                            format!("OTTV {:.1} · Peak {peak:.1} W/m²", t.overall_ottv_w_m2)
                        }
                        Err(_) => "Peak West 53.8 W/m²".to_owned(),
                    };
                    rsx! {
                        div { class: "rebar-legend-hud thermal-legend-hud",
                            div { class: "fea-legend-title",
                                span { "Thermal OTTV (W/m²)" }
                                span { class: "tabular-nums", "mepr 0.2" }
                            }
                            div { class: "thermal-legend-bar" }
                            div { class: "fea-legend-ticks tabular-nums",
                                span { "15" }
                                span { "30" }
                                span { "45" }
                                span { "60 W/m²" }
                            }
                            div { class: "rebar-legend-row",
                                span { class: "rebar-dot thermal-dot-west" }
                                span { class: "rebar-legend-text tabular-nums", "{peak_lbl}" }
                            }
                        }
                    }
                }
            }

            if !compact {
                AssistantDrawer {}
            }
        }
    }
}

/// Interactive 3D ViewCube + ISO/FIT quick buttons + RGB `X / Y / Z` orientation triad.
///
/// Isolated in its own component so floating Assistant open/drag layout updates never invalidate
/// the 3D viewport canvas, and token streaming never triggers ViewCube repaints.
#[derive(Props, Clone, Copy, PartialEq)]
struct ViewCubeHudProps {
    yaw_rad: f64,
    pitch_rad: f64,
    theme: ThemeMode,
    vp_width: u32,
    vp_height: u32,
}

fn apply_viewcube_preset(
    mut state: Signal<AppState>,
    mut camera_signal: Signal<CameraSignalState>,
    bridge: CopyValue<SharedViewportBridge>,
    azimuth: f64,
    elevation: f64,
    label: &'static str,
) {
    let next_cam = with_silent_app_mut(&mut state, |app| {
        if let Ok(cam) = OrbitCamera::new(
            app.camera.target,
            azimuth,
            elevation,
            app.camera.distance,
            app.camera.projection,
        ) {
            app.camera = cam;
            app.status_message = format!("Camera preset: {label}");
            app.bump_camera_revision();
        }
        sync_bridge(&bridge.read(), app);
        app.camera_signal_state()
    });
    camera_signal.set(next_cam);
}

#[component]
fn ViewCubeHud(props: ViewCubeHudProps) -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let camera_signal = use_context::<Signal<CameraSignalState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let assistant = try_consume_context::<Signal<AssistantUiState>>();

    let default_w = props.vp_width;
    let default_h = props.vp_height;
    let viewcube_right_px = use_memo(move || -> i32 {
        assistant
            .as_ref()
            .and_then(|sig| {
                let ui = sig.read();
                if !ui.open || !ui.floating || ui.detached {
                    return None;
                }
                let (cur_w, cur_h) = bridge_size(&bridge.read()).unwrap_or((default_w, default_h));
                let vp_w = cur_w.max(1) as f32;
                let vp_h = cur_h.max(1) as f32;
                let mut rect = ui.popup_rect;
                rect.clamp_to_viewport(vp_w, vp_h);
                let max_right = (vp_w - 118.0).max(10.0);
                if rect.docked_right {
                    Some((rect.width + 24.0).min(max_right).round() as i32)
                } else if rect.x + rect.width > vp_w - 126.0 && rect.y < 200.0 {
                    Some((vp_w - rect.x + 12.0).min(max_right).round() as i32)
                } else {
                    None
                }
            })
            .unwrap_or(10)
    });

    let right_px = *viewcube_right_px.read();
    let hud_style = format!("right: {right_px}px;");
    let vc_proj = project_viewcube_and_triad(props.yaw_rad, props.pitch_rad);
    let cube_vb = format!("0 0 {VIEWCUBE_SVG_W:.0} {VIEWCUBE_SVG_H:.0}");
    let triad_vb = format!("0 0 {TRIAD_SVG_W:.0} {TRIAD_SVG_H:.0}");
    let theme = props.theme;
    let pivot_col = match theme {
        ThemeMode::Dark => "#94a3b8",
        ThemeMode::Light => "#475569",
    };

    rsx! {
        div {
            class: "viewcube-hud",
            style: "{hud_style}",
            div { class: "viewcube-stage",
                svg {
                    class: "viewcube-svg",
                    width: "{VIEWCUBE_SVG_W:.0}",
                    height: "{VIEWCUBE_SVG_H:.0}",
                    view_box: "{cube_vb}",
                    for face in &vc_proj.faces {
                        {
                            let (fill_col, stroke_col, _) = viewcube_face_palette(face.kind, theme);
                            rsx! {
                                polygon {
                                    key: "vcf-{face.label}",
                                    points: "{face.points_attr}",
                                    fill: "{fill_col}",
                                    stroke: "{stroke_col}",
                                    stroke_width: "1.2",
                                    stroke_linejoin: "round",
                                }
                            }
                        }
                    }
                }
                for face in &vc_proj.faces {
                    {
                        let (_, _, text_col) = viewcube_face_palette(face.kind, theme);
                        let hit_w = (face.span_x * 0.68).clamp(16.0, 56.0);
                        let hit_h = (face.span_y * 0.62).clamp(12.0, 44.0);
                        let btn_style = format!(
                            "left: {:.1}px; top: {:.1}px; width: {hit_w:.1}px; height: {hit_h:.1}px; color: {text_col};",
                            face.center_x, face.center_y
                        );
                        let yaw = face.preset_yaw;
                        let pitch = face.preset_pitch;
                        let lbl = face.label;
                        rsx! {
                            button {
                                key: "vcb-{face.label}",
                                class: "viewcube-face-btn",
                                style: "{btn_style}",
                                title: "{face.title}",
                                onclick: move |_| {
                                    apply_viewcube_preset(
                                        state,
                                        camera_signal,
                                        bridge,
                                        yaw,
                                        pitch,
                                        lbl,
                                    );
                                },
                                if face.show_label {
                                    span { class: "viewcube-face-text", "{face.label}" }
                                }
                            }
                        }
                    }
                }
            }

            div { class: "viewcube-actions",
                button {
                    class: "viewcube-mini-btn",
                    title: "Home Isometric View",
                    onclick: move |_| {
                        apply_viewcube_preset(
                            state,
                            camera_signal,
                            bridge,
                            -0.68,
                            0.36,
                            "ISO",
                        );
                        let mut app = state.write();
                        let _ = app.fit_view();
                        sync_bridge(&bridge.read(), &app);
                    },
                    svg {
                        class: "viewcube-mini-icon",
                        width: "10",
                        height: "10",
                        view_box: "0 0 16 16",
                        fill: "none",
                        stroke: "currentColor",
                        stroke_width: "1.6",
                        stroke_linejoin: "round",
                        polygon { points: "8 1.5 14 5 14 11 8 14.5 2 11 2 5 8 1.5" }
                        polyline { points: "2.3 5.2 8 8.5 13.7 5.2" }
                        line { x1: "8", y1: "8.5", x2: "8", y2: "14.3" }
                    }
                    span { "ISO" }
                }
                button {
                    class: "viewcube-mini-btn",
                    title: "Fit Scene",
                    onclick: move |_| {
                        let mut app = state.write();
                        let _ = app.fit_view();
                        sync_bridge(&bridge.read(), &app);
                    },
                    svg {
                        class: "viewcube-mini-icon",
                        width: "10",
                        height: "10",
                        view_box: "0 0 16 16",
                        fill: "none",
                        stroke: "currentColor",
                        stroke_width: "1.6",
                        stroke_linecap: "round",
                        polyline { points: "5.5 2.5 2.5 2.5 2.5 5.5" }
                        polyline { points: "10.5 2.5 13.5 2.5 13.5 5.5" }
                        polyline { points: "2.5 10.5 2.5 13.5 5.5 13.5" }
                        polyline { points: "13.5 10.5 13.5 13.5 10.5 13.5" }
                    }
                    span { "FIT" }
                }
            }

            div { class: "viewcube-triad-wrap",
                svg {
                    class: "viewcube-triad-svg",
                    width: "{TRIAD_SVG_W:.0}",
                    height: "{TRIAD_SVG_H:.0}",
                    view_box: "{triad_vb}",
                    for axis in &vc_proj.triad_axes {
                        {
                            let axis_col = match theme {
                                ThemeMode::Dark => axis.color_dark,
                                ThemeMode::Light => axis.color_light,
                            };
                            rsx! {
                                if axis.length_2d >= 3.5 {
                                    line {
                                        key: "tr-l-{axis.label}",
                                        x1: "{vc_proj.triad_origin.0:.1}",
                                        y1: "{vc_proj.triad_origin.1:.1}",
                                        x2: "{axis.shaft_x:.1}",
                                        y2: "{axis.shaft_y:.1}",
                                        stroke: "{axis_col}",
                                        stroke_width: "2.0",
                                        stroke_linecap: "round",
                                    }
                                }
                                if !axis.arrow_points.is_empty() {
                                    polygon {
                                        key: "tr-a-{axis.label}",
                                        points: "{axis.arrow_points}",
                                        fill: "{axis_col}",
                                    }
                                }
                            }
                        }
                    }
                    circle {
                        cx: "{vc_proj.triad_origin.0:.1}",
                        cy: "{vc_proj.triad_origin.1:.1}",
                        r: "2.2",
                        fill: "{pivot_col}",
                    }
                }
                for axis in &vc_proj.triad_axes {
                    {
                        let axis_col = match theme {
                            ThemeMode::Dark => axis.color_dark,
                            ThemeMode::Light => axis.color_light,
                        };
                        let lbl_style = format!(
                            "left: {:.1}px; top: {:.1}px; color: {axis_col};",
                            axis.label_x, axis.label_y
                        );
                        rsx! {
                            span {
                                key: "tr-t-{axis.label}",
                                class: "viewcube-triad-label tabular-nums",
                                style: "{lbl_style}",
                                "{axis.label}"
                            }
                        }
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
        let hits_viewcube = x > vp_w - 138.0 && y < 200.0;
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

const VIEWCUBE_SVG_W: f64 = 92.0;
const VIEWCUBE_SVG_H: f64 = 84.0;
const CUBE_CX: f64 = 46.0;
const CUBE_CY: f64 = 42.0;
const CUBE_SCALE: f64 = 22.0;
const CUBE_CAM_DIST: f64 = 8.5;

const TRIAD_SVG_W: f64 = 96.0;
const TRIAD_SVG_H: f64 = 56.0;
const TRIAD_OX: f64 = 48.0;
const TRIAD_OY: f64 = 38.0;
const TRIAD_ARM_LEN: f64 = 22.0;
const TRIAD_LABEL_DIST: f64 = 30.5;

/// Semantic face identifier for the live 3D navigation ViewCube.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewCubeFaceKind {
    /// `+Z` top plan face (`TOP`).
    Top,
    /// `-Z` bottom soffit face (`BTM`).
    Bottom,
    /// `-Y` south elevation face (`FRONT`).
    Front,
    /// `+Y` north elevation face (`BACK`).
    Back,
    /// `-X` west elevation face (`LEFT`).
    Left,
    /// `+X` east elevation face (`RIGHT`).
    Right,
}

/// Projected 2D polygon and snap metadata for a single visible ViewCube face.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedViewCubeFace {
    /// Semantic cube face identifier.
    pub kind: ViewCubeFaceKind,
    /// Face caption (`TOP`, `BTM`, `FRONT`, `BACK`, `LEFT`, `RIGHT`).
    pub label: &'static str,
    /// Tooltip title when hovering the clickable face.
    pub title: &'static str,
    /// SVG `<polygon points="...">` string in `VIEWCUBE_SVG_W × VIEWCUBE_SVG_H` coordinates.
    pub points_attr: String,
    /// Projected 2D face centroid X in SVG pixels.
    pub center_x: f64,
    /// Projected 2D face centroid Y in SVG pixels.
    pub center_y: f64,
    /// Projected horizontal bounding span in pixels.
    pub span_x: f64,
    /// Projected vertical bounding span in pixels.
    pub span_y: f64,
    /// Camera-space face normal Z (`to_eye` dot product) for back-to-front painter sorting.
    pub depth_z: f64,
    /// Target camera yaw in radians when clicking this face.
    pub preset_yaw: f64,
    /// Target camera pitch in radians when clicking this face.
    pub preset_pitch: f64,
    /// Whether the face is wide/tall enough to display its caption cleanly.
    pub show_label: bool,
}

/// Projected 2D arrow and label geometry for one axis of the RGB `X / Y / Z` triad.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectedTriadAxis {
    /// Axis label (`"X"`, `"Y"`, or `"Z"`).
    pub label: &'static str,
    /// Stroke and label hex color in Dark theme.
    pub color_dark: &'static str,
    /// Stroke and label hex color in Light theme.
    pub color_light: &'static str,
    /// Line shaft endpoint X in SVG pixels.
    pub shaft_x: f64,
    /// Line shaft endpoint Y in SVG pixels.
    pub shaft_y: f64,
    /// Tip label center X in SVG pixels.
    pub label_x: f64,
    /// Tip label center Y in SVG pixels.
    pub label_y: f64,
    /// SVG `<polygon points="...">` arrowhead triangle (empty when foreshortened).
    pub arrow_points: String,
    /// Camera-space depth (`to_eye` dot product) for back-to-front painter sorting.
    pub depth_z: f64,
    /// Projected 2D arm length in pixels.
    pub length_2d: f64,
}

/// Complete live 3D ViewCube and RGB `X / Y / Z` triad projection for `(yaw_rad, pitch_rad)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewCubeProjection {
    /// Visible faces sorted back-to-front by `depth_z`.
    pub faces: Vec<ProjectedViewCubeFace>,
    /// RGB world axes sorted back-to-front by `depth_z`.
    pub triad_axes: Vec<ProjectedTriadAxis>,
    /// Origin `(x, y)` of the RGB triad in SVG coordinates.
    pub triad_origin: (f64, f64),
}

struct ViewCubeFaceSpec {
    kind: ViewCubeFaceKind,
    label: &'static str,
    title: &'static str,
    normal: [f64; 3],
    corners: [[f64; 3]; 4],
    preset_yaw: f64,
    preset_pitch: f64,
}

const VIEWCUBE_FACES: [ViewCubeFaceSpec; 6] = [
    ViewCubeFaceSpec {
        kind: ViewCubeFaceKind::Top,
        label: "TOP",
        title: "Top Plan View",
        normal: [0.0, 0.0, 1.0],
        corners: [
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ],
        preset_yaw: 0.0,
        preset_pitch: FRAC_PI_2,
    },
    ViewCubeFaceSpec {
        kind: ViewCubeFaceKind::Bottom,
        label: "BTM",
        title: "Bottom View",
        normal: [0.0, 0.0, -1.0],
        corners: [
            [-1.0, 1.0, -1.0],
            [1.0, 1.0, -1.0],
            [1.0, -1.0, -1.0],
            [-1.0, -1.0, -1.0],
        ],
        preset_yaw: 0.0,
        preset_pitch: -FRAC_PI_2,
    },
    ViewCubeFaceSpec {
        kind: ViewCubeFaceKind::Front,
        label: "FRONT",
        title: "Front Elevation View",
        normal: [0.0, -1.0, 0.0],
        corners: [
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, -1.0, 1.0],
            [-1.0, -1.0, 1.0],
        ],
        preset_yaw: 0.0,
        preset_pitch: 0.0,
    },
    ViewCubeFaceSpec {
        kind: ViewCubeFaceKind::Back,
        label: "BACK",
        title: "Back Elevation View",
        normal: [0.0, 1.0, 0.0],
        corners: [
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
        ],
        preset_yaw: PI,
        preset_pitch: 0.0,
    },
    ViewCubeFaceSpec {
        kind: ViewCubeFaceKind::Left,
        label: "LEFT",
        title: "Left Elevation View",
        normal: [-1.0, 0.0, 0.0],
        corners: [
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ],
        preset_yaw: -FRAC_PI_2,
        preset_pitch: 0.0,
    },
    ViewCubeFaceSpec {
        kind: ViewCubeFaceKind::Right,
        label: "RIGHT",
        title: "Right Elevation View",
        normal: [1.0, 0.0, 0.0],
        corners: [
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [1.0, 1.0, 1.0],
            [1.0, -1.0, 1.0],
        ],
        preset_yaw: FRAC_PI_2,
        preset_pitch: 0.0,
    },
];

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn viewcube_face_palette(
    kind: ViewCubeFaceKind,
    theme: ThemeMode,
) -> (&'static str, &'static str, &'static str) {
    match (theme, kind) {
        (ThemeMode::Dark, ViewCubeFaceKind::Top) => ("#475569", "#94a3b8", "#f8fafc"),
        (ThemeMode::Dark, ViewCubeFaceKind::Front | ViewCubeFaceKind::Back) => {
            ("#334155", "#64748b", "#e2e8f0")
        }
        (ThemeMode::Dark, ViewCubeFaceKind::Left | ViewCubeFaceKind::Right) => {
            ("#1e293b", "#64748b", "#cbd5e1")
        }
        (ThemeMode::Dark, ViewCubeFaceKind::Bottom) => ("#0f172a", "#475569", "#94a3b8"),
        (ThemeMode::Light, ViewCubeFaceKind::Top) => ("#ffffff", "#64748b", "#0f172a"),
        (ThemeMode::Light, ViewCubeFaceKind::Front | ViewCubeFaceKind::Back) => {
            ("#e2e8f0", "#64748b", "#1e293b")
        }
        (ThemeMode::Light, ViewCubeFaceKind::Left | ViewCubeFaceKind::Right) => {
            ("#cbd5e1", "#64748b", "#334155")
        }
        (ThemeMode::Light, ViewCubeFaceKind::Bottom) => ("#94a3b8", "#475569", "#0f172a"),
    }
}

/// Projects the 6 faces of the unit 3D ViewCube (with backface culling and painter sorting) and
/// the RGB `X / Y / Z` orientation triad from `OrbitCamera` `yaw_rad` and `pitch_rad`.
#[must_use]
pub fn project_viewcube_and_triad(yaw_rad: f64, pitch_rad: f64) -> ViewCubeProjection {
    let clamped_pitch = pitch_rad.clamp(-FRAC_PI_2, FRAC_PI_2);
    let (sy, cy) = yaw_rad.sin_cos();
    let (sp, cp) = clamped_pitch.sin_cos();

    // Exact match to `aecr_view::OrbitCamera` orthonormal camera basis.
    let right = [cy, sy, 0.0];
    let up = [-sy * sp, cy * sp, cp];
    let to_eye = [cp * sy, -cp * cy, sp];

    let mut faces = Vec::with_capacity(3);
    for spec in &VIEWCUBE_FACES {
        let depth_z = dot3(spec.normal, to_eye);
        // Perspective pinhole front-facing criterion: `dot(n, eye_cam - n_cam) > 0`.
        if depth_z * CUBE_CAM_DIST - 1.0 <= 1.0e-4 {
            continue;
        }

        let mut pts = [(0.0_f64, 0.0_f64); 4];
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut sum_x = 0.0;
        let mut sum_y = 0.0;

        for (idx, corner) in spec.corners.iter().enumerate() {
            let x_cam = dot3(*corner, right);
            let y_cam = dot3(*corner, up);
            let z_cam = dot3(*corner, to_eye);
            let persp = CUBE_CAM_DIST / (CUBE_CAM_DIST - z_cam);
            let sx = CUBE_CX + x_cam * persp * CUBE_SCALE;
            let sy_px = CUBE_CY - y_cam * persp * CUBE_SCALE;
            pts[idx] = (sx, sy_px);
            min_x = min_x.min(sx);
            max_x = max_x.max(sx);
            min_y = min_y.min(sy_px);
            max_y = max_y.max(sy_px);
            sum_x += sx;
            sum_y += sy_px;
        }

        let span_x = max_x - min_x;
        let span_y = max_y - min_y;
        let points_attr = format!(
            "{:.1},{:.1} {:.1},{:.1} {:.1},{:.1} {:.1},{:.1}",
            pts[0].0, pts[0].1, pts[1].0, pts[1].1, pts[2].0, pts[2].1, pts[3].0, pts[3].1
        );

        faces.push(ProjectedViewCubeFace {
            kind: spec.kind,
            label: spec.label,
            title: spec.title,
            points_attr,
            center_x: sum_x * 0.25,
            center_y: sum_y * 0.25,
            span_x,
            span_y,
            depth_z,
            preset_yaw: spec.preset_yaw,
            preset_pitch: spec.preset_pitch,
            show_label: span_x >= 18.0 && span_y >= 11.0 && depth_z > 0.16,
        });
    }
    faces.sort_by(|a, b| a.depth_z.total_cmp(&b.depth_z));

    let axis_specs: [(&str, [f64; 3], &str, &str); 3] = [
        ("X", [1.0, 0.0, 0.0], "#ef4444", "#dc2626"),
        ("Y", [0.0, 1.0, 0.0], "#22c55e", "#16a34a"),
        ("Z", [0.0, 0.0, 1.0], "#3b82f6", "#2563eb"),
    ];

    let mut triad_axes = Vec::with_capacity(3);
    for (idx, (label, vec, color_dark, color_light)) in axis_specs.iter().enumerate() {
        let dx_cam = dot3(*vec, right);
        let dy_cam = dot3(*vec, up);
        let depth_z = dot3(*vec, to_eye);

        let tip_x = TRIAD_OX + dx_cam * TRIAD_ARM_LEN;
        let tip_y = TRIAD_OY - dy_cam * TRIAD_ARM_LEN;
        let vec_x = tip_x - TRIAD_OX;
        let vec_y = tip_y - TRIAD_OY;
        let length_2d = vec_x.hypot(vec_y);

        let (shaft_x, shaft_y, arrow_points, label_x, label_y) = if length_2d >= 4.5 {
            let ux = vec_x / length_2d;
            let uy = vec_y / length_2d;
            let px = -uy;
            let py = ux;
            let base_x = tip_x - ux * 5.0;
            let base_y = tip_y - uy * 5.0;
            let shaft_end_x = tip_x - ux * 3.8;
            let shaft_end_y = tip_y - uy * 3.8;
            let p1x = base_x + px * 2.4;
            let p1y = base_y + py * 2.4;
            let p2x = base_x - px * 2.4;
            let p2y = base_y - py * 2.4;
            let arrow = format!("{tip_x:.1},{tip_y:.1} {p1x:.1},{p1y:.1} {p2x:.1},{p2y:.1}");
            let lx = (TRIAD_OX + dx_cam * TRIAD_LABEL_DIST).clamp(8.0, TRIAD_SVG_W - 8.0);
            let ly = (TRIAD_OY - dy_cam * TRIAD_LABEL_DIST).clamp(7.0, TRIAD_SVG_H - 7.0);
            (shaft_end_x, shaft_end_y, arrow, lx, ly)
        } else {
            let offset_sign = if idx == 1 { -1.0 } else { 1.0 };
            let lx = (TRIAD_OX + 9.0 * offset_sign).clamp(8.0, TRIAD_SVG_W - 8.0);
            let ly = (TRIAD_OY - 9.0).clamp(7.0, TRIAD_SVG_H - 7.0);
            (tip_x, tip_y, String::new(), lx, ly)
        };

        triad_axes.push(ProjectedTriadAxis {
            label,
            color_dark,
            color_light,
            shaft_x,
            shaft_y,
            label_x,
            label_y,
            arrow_points,
            depth_z,
            length_2d,
        });
    }
    triad_axes.sort_by(|a, b| a.depth_z.total_cmp(&b.depth_z));

    ViewCubeProjection {
        faces,
        triad_axes,
        triad_origin: (TRIAD_OX, TRIAD_OY),
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_2;

    use aecr_view::{OrbitCamera, ProjectionMode};

    use super::{TRIAD_ARM_LEN, ViewCubeFaceKind, project_viewcube_and_triad};
    use crate::error::AppError;

    #[test]
    fn viewcube_projection_iso_culls_backfaces_and_painter_sorts() {
        let proj = project_viewcube_and_triad(-0.68, 0.36);
        assert_eq!(proj.faces.len(), 3);
        assert_eq!(proj.faces[0].kind, ViewCubeFaceKind::Top);
        assert_eq!(proj.faces[1].kind, ViewCubeFaceKind::Left);
        assert_eq!(proj.faces[2].kind, ViewCubeFaceKind::Front);
        assert!(proj.faces[0].depth_z < proj.faces[1].depth_z);
        assert!(proj.faces[1].depth_z < proj.faces[2].depth_z);
        assert!(proj.faces.iter().all(|f| f.show_label));

        assert_eq!(proj.triad_axes.len(), 3);
        assert!(proj.triad_axes[0].depth_z <= proj.triad_axes[1].depth_z);
        assert!(proj.triad_axes[1].depth_z <= proj.triad_axes[2].depth_z);
        assert!(proj.triad_axes.iter().all(|a| a.length_2d > 4.5));
    }

    #[test]
    fn viewcube_projection_top_front_and_right_isolate_single_face() {
        let top = project_viewcube_and_triad(0.0, FRAC_PI_2);
        assert_eq!(top.faces.len(), 1);
        assert_eq!(top.faces[0].kind, ViewCubeFaceKind::Top);
        assert_eq!(top.faces[0].label, "TOP");
        assert!(top.faces[0].show_label);

        let front = project_viewcube_and_triad(0.0, 0.0);
        assert_eq!(front.faces.len(), 1);
        assert_eq!(front.faces[0].kind, ViewCubeFaceKind::Front);
        assert_eq!(front.faces[0].label, "FRONT");
        assert!(front.faces[0].show_label);

        let right = project_viewcube_and_triad(FRAC_PI_2, 0.0);
        assert_eq!(right.faces.len(), 1);
        assert_eq!(right.faces[0].kind, ViewCubeFaceKind::Right);
        assert_eq!(right.faces[0].label, "RIGHT");
        assert!(right.faces[0].show_label);
    }

    #[test]
    fn triad_projection_matches_orbit_camera_basis() -> Result<(), AppError> {
        let yaw = -0.68;
        let pitch = 0.58;
        let cam = OrbitCamera::new(
            [9.0, 6.0, 6.0],
            yaw,
            pitch,
            31.5,
            ProjectionMode::Orthographic { half_height: 10.0 },
        )?;
        let proj = project_viewcube_and_triad(yaw, pitch);
        let right = cam.right();
        let up = cam.up();

        let z_axis = proj
            .triad_axes
            .iter()
            .find(|a| a.label == "Z")
            .ok_or_else(|| AppError::InvalidInput("missing Z axis".to_owned()))?;
        let expected_z_len = (right[2].hypot(up[2])) * TRIAD_ARM_LEN;
        assert!((z_axis.length_2d - expected_z_len).abs() < 1.0e-6);
        Ok(())
    }

    #[test]
    fn wheel_normalization_handles_pixels_lines_pages_pinch_and_pan() -> Result<(), AppError> {
        use dioxus_native::prelude::dioxus_html::geometry::WheelDelta;

        use super::{NormalizedWheelAction, normalize_wheel_input};
        use crate::state::AppState;

        assert_eq!(
            normalize_wheel_input(WheelDelta::pixels(0.0, 120.0, 0.0), false, false),
            NormalizedWheelAction::Zoom { notches: 1.0 }
        );
        assert_eq!(
            normalize_wheel_input(WheelDelta::lines(0.0, 3.0, 0.0), false, false),
            NormalizedWheelAction::Zoom { notches: 1.0 }
        );
        assert_eq!(
            normalize_wheel_input(WheelDelta::pages(0.0, 1.0, 0.0), false, false),
            NormalizedWheelAction::Zoom { notches: 3.0 }
        );
        assert_eq!(
            normalize_wheel_input(WheelDelta::pixels(0.0, 60.0, 0.0), true, false),
            NormalizedWheelAction::Zoom { notches: 1.0 }
        );
        assert_eq!(
            normalize_wheel_input(WheelDelta::pixels(0.0, 48.0, 0.0), false, true),
            NormalizedWheelAction::Pan {
                dx_px: 48.0,
                dy_px: 0.0,
            }
        );
        assert_eq!(
            normalize_wheel_input(WheelDelta::pixels(40.0, 5.0, 0.0), false, false),
            NormalizedWheelAction::Pan {
                dx_px: 40.0,
                dy_px: 5.0,
            }
        );

        let mut app = AppState::with_demo_scene()?;
        let initial_dist = app.camera.distance;
        app.zoom_by(0.5)?;
        let expected_half = initial_dist / 1.12_f64.powf(0.5);
        assert!((app.camera.distance - expected_half).abs() < 1.0e-6);
        app.zoom_by(-0.5)?;
        assert!((app.camera.distance - initial_dist).abs() < 1.0e-6);
        Ok(())
    }
}
