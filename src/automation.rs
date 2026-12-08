//! Opt-in loopback automation server, runtime manifest lifecycle, and live
//! semantic UI tree computation for `AEC Studio`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use aecr_axp::{
    ActivityBus, StudioAutomationState, UiElementRect, UiTreeSnapshot, WindowGeometry,
    build_automation_router, generate_loopback_token, now_unix_ms,
};
use serde::{Deserialize, Serialize};

use crate::assistant_state::{
    AssistantTab, AssistantUiState, config_dir_path, shared_axp_tokio_rt,
};
use crate::error::AppError;
use crate::state::{AppState, StudioView};

const HEADER_HEIGHT_PX: f32 = 44.0;
const TOOLSTRIP_HEIGHT_PX: f32 = 68.0;
const CENTER_TAB_BAR_HEIGHT_PX: f32 = 32.0;
const STATUS_BAR_HEIGHT_PX: f32 = 28.0;
const LEFT_BROWSER_WIDTH_PX: f32 = 248.0;
const RIGHT_INSPECTOR_WIDTH_PX: f32 = 288.0;
const BOTTOM_DRAWER_HEIGHT_PX: f32 = 210.0;
const MULTIVIEW_PANE_HEADER_PX: f32 = 28.0;

static ATOMIC_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Runtime discovery manifest written to `~/.config/aec-studio/run/<pid>.json`
/// and `~/.config/aec-studio/run/latest.json` when `--automation` or `AECR_AUTOMATION=1` is active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationManifest {
    /// Process identifier of the running `aec-studio` instance.
    pub pid: u32,
    /// Loopback HTTP base URL (`http://127.0.0.1:<port>`).
    pub url: String,
    /// OS CSPRNG bearer authentication token (`>= 256` bits) required on all routes.
    pub token: String,
    /// Server startup timestamp in milliseconds since the Unix epoch.
    pub started_ms: u64,
}

/// RAII guard for the opt-in loopback automation HTTP server and its runtime manifest files.
///
/// Dropping this guard aborts the background server task and removes the per-PID manifest
/// (and `latest.json` if it still points to this PID).
#[derive(Debug)]
pub struct AutomationServerGuard {
    manifest: AutomationManifest,
    pid_manifest_path: PathBuf,
    latest_manifest_path: PathBuf,
    abort_handle: tokio::task::AbortHandle,
}

impl AutomationServerGuard {
    /// Returns the runtime [`AutomationManifest`] for this server instance.
    #[must_use]
    pub const fn manifest(&self) -> &AutomationManifest {
        &self.manifest
    }

    /// Returns the filesystem path of the per-PID manifest file.
    #[must_use]
    pub fn pid_manifest_path(&self) -> &Path {
        &self.pid_manifest_path
    }
}

impl Drop for AutomationServerGuard {
    fn drop(&mut self) {
        self.abort_handle.abort();
        let _ = fs::remove_file(&self.pid_manifest_path);
        if let Ok(raw) = fs::read_to_string(&self.latest_manifest_path)
            && let Ok(latest) = serde_json::from_str::<AutomationManifest>(&raw)
            && latest.pid == self.manifest.pid
        {
            let _ = fs::remove_file(&self.latest_manifest_path);
        }
    }
}

/// Returns `true` when automation mode was explicitly opted in via `AECR_AUTOMATION=1`
/// or `--automation`.
#[must_use]
pub fn is_automation_enabled() -> bool {
    if std::env::args_os().any(|arg| arg == "--automation") {
        return true;
    }
    std::env::var("AECR_AUTOMATION")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
}

/// Returns the runtime manifest directory (`~/.config/aec-studio/run` on Linux).
#[must_use]
pub fn automation_run_dir() -> PathBuf {
    config_dir_path().join("run")
}

/// Returns the default `latest.json` manifest path under [`automation_run_dir`].
#[must_use]
pub fn latest_manifest_path() -> PathBuf {
    automation_run_dir().join("latest.json")
}

/// Writes `content` to `path` with `0600` owner-only permissions on Unix using an atomic rename.
fn write_private_file_atomic(path: &Path, content: &[u8]) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let seq = ATOMIC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.tmp.{}.{seq}",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("manifest"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);

    let write_res = (|| -> Result<(), AppError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

/// Removes stale `<pid>.json` (and `latest.json` if pointing to a dead PID) manifest files
/// in `run_dir` whose process no longer exists.
pub fn prune_stale_manifests(run_dir: &Path) {
    let Ok(entries) = fs::read_dir(run_dir) else {
        return;
    };
    let current_pid = std::process::id();
    let is_pid_alive = |pid: u32| -> bool {
        if pid == current_pid {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            Path::new("/proc").join(pid.to_string()).exists()
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pid;
            true
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem == "latest" {
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(manifest) = serde_json::from_str::<AutomationManifest>(&raw)
                && !is_pid_alive(manifest.pid)
            {
                let _ = fs::remove_file(&path);
            }
        } else if let Ok(pid) = stem.parse::<u32>()
            && !is_pid_alive(pid)
        {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Starts the opt-in loopback automation HTTP server bound to `127.0.0.1:0` on
/// [`shared_axp_tokio_rt`], writes `0600` manifests to `run_dir`, and returns an RAII guard.
///
/// # Errors
///
/// Returns [`AppError`] if generating the CSPRNG token, building the router, binding loopback,
/// spawning on Tokio, or writing the manifest fails.
pub fn start_automation_server_in(
    bus: Arc<ActivityBus>,
    run_dir: &Path,
) -> Result<AutomationServerGuard, AppError> {
    prune_stale_manifests(run_dir);
    let token = generate_loopback_token("aec-studio-automation")?;
    let router = build_automation_router(bus, &token)?;

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let url = format!("http://{addr}");

    let rt = shared_axp_tokio_rt()?;
    let join_handle = rt.spawn(async move {
        if let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) {
            let _ = axum::serve(listener, router).await;
        }
    });
    let abort_handle = join_handle.abort_handle();

    let pid = std::process::id();
    let manifest = AutomationManifest {
        pid,
        url,
        token,
        started_ms: now_unix_ms(),
    };
    let payload = serde_json::to_vec_pretty(&manifest)
        .map_err(|err| AppError::InvalidInput(format!("manifest serialize failed: {err}")))?;

    let pid_manifest_path = run_dir.join(format!("{pid}.json"));
    let latest_path = run_dir.join("latest.json");
    if let Err(err) = write_private_file_atomic(&pid_manifest_path, &payload)
        .and_then(|()| write_private_file_atomic(&latest_path, &payload))
    {
        abort_handle.abort();
        let _ = fs::remove_file(&pid_manifest_path);
        return Err(err);
    }

    Ok(AutomationServerGuard {
        manifest,
        pid_manifest_path,
        latest_manifest_path: latest_path,
        abort_handle,
    })
}

/// Starts the opt-in loopback automation HTTP server using the default [`automation_run_dir`].
///
/// # Errors
///
/// Returns [`AppError`] if startup or manifest creation fails.
pub fn start_automation_server(bus: Arc<ActivityBus>) -> Result<AutomationServerGuard, AppError> {
    let run_dir = automation_run_dir();
    start_automation_server_in(bus, &run_dir)
}

/// Builds a [`StudioAutomationState`] snapshot from the current [`AppState`] and [`AssistantUiState`].
#[must_use]
pub fn build_studio_automation_state(
    app: &AppState,
    assistant: &AssistantUiState,
) -> StudioAutomationState {
    StudioAutomationState {
        project_title: app.project_title.clone(),
        revision: app.scene_revision,
        element_count: app.bus.graph().nodes().len(),
        active_view: app.build_active_view_snapshot(),
        assistant_open: assistant.open,
        last_assistant_reply: assistant.last_assistant_reply().map(ToOwned::to_owned),
        toast: (!app.status_message.is_empty()).then(|| app.status_message.clone()),
    }
}

/// Computes physical screen bounds for `AEC Studio`'s semantic UI tree (`viewport.canvas`,
/// `assistant.toggle`, `assistant.tab.*`, `assistant.input`, `assistant.send`) and
/// `safe_open_center` avoiding any floating/docked Assistant overlay.
#[must_use]
pub fn compute_ui_tree(
    app: &AppState,
    assistant: &AssistantUiState,
    window_origin: (i32, i32),
    window_size: (u32, u32),
    scale: f32,
) -> UiTreeSnapshot {
    let safe_scale = if scale.is_finite() && scale > 0.1 {
        scale
    } else {
        1.0
    };
    let (ox, oy) = window_origin;
    let (phys_w, phys_h) = (window_size.0.max(1), window_size.1.max(1));
    let win_w = (phys_w as f32 / safe_scale).max(1.0);
    let win_h = (phys_h as f32 / safe_scale).max(1.0);

    let to_phys_rect = |lx: f32, ly: f32, lw: f32, lh: f32| -> [i32; 4] {
        [
            ox.saturating_add((lx * safe_scale).round() as i32),
            oy.saturating_add((ly * safe_scale).round() as i32),
            (lw * safe_scale).round().max(1.0) as i32,
            (lh * safe_scale).round().max(1.0) as i32,
        ]
    };

    let show_inspector = matches!(app.studio_view, StudioView::Model3D);
    let right_inspector_px = if show_inspector {
        RIGHT_INSPECTOR_WIDTH_PX
    } else {
        0.0
    };
    let bottom_drawer_px = if app.bottom_drawer_tab.is_some() {
        BOTTOM_DRAWER_HEIGHT_PX
    } else {
        0.0
    };

    let center_x = LEFT_BROWSER_WIDTH_PX;
    let center_y = HEADER_HEIGHT_PX + TOOLSTRIP_HEIGHT_PX + CENTER_TAB_BAR_HEIGHT_PX;
    let center_w = (win_w - LEFT_BROWSER_WIDTH_PX - right_inspector_px).max(1.0);
    let center_h = (win_h - center_y - bottom_drawer_px - STATUS_BAR_HEIGHT_PX).max(1.0);

    let (vp_x, vp_y, vp_w, vp_h) = if show_inspector && app.multiview_split {
        let plan_w = ((center_w - 1.0) / 2.15).max(1.0);
        let right_x = center_x + plan_w + 1.0;
        let right_w = (center_w - plan_w - 1.0).max(1.0);
        let right_y = center_y + MULTIVIEW_PANE_HEADER_PX;
        let right_h = (center_h - MULTIVIEW_PANE_HEADER_PX).max(1.0);
        (right_x, right_y, right_w, right_h)
    } else {
        (center_x, center_y, center_w, center_h)
    };

    let mut elements = Vec::with_capacity(8);

    // 1. Top-header Assistant toggle button (next to Theme toggle on header-right)
    {
        let btn_w = 80.0;
        let btn_h = 28.0;
        let btn_y = (HEADER_HEIGHT_PX - btn_h) * 0.5;
        let btn_x = (win_w - 12.0 - 28.0 - 8.0 - btn_w).max(0.0);
        elements.push(UiElementRect {
            id: "assistant.toggle".to_owned(),
            role: "button".to_owned(),
            enabled: true,
            visible: true,
            rect_physical: to_phys_rect(btn_x, btn_y, btn_w, btn_h),
        });
    }

    // 2. Floating/docked Assistant popup tabs & composer controls inside the viewport stage
    let mut popup = assistant.popup_rect;
    popup.clamp_to_viewport(vp_w, vp_h);
    let pop_w = popup.width.min(vp_w.max(1.0));
    let pop_h = popup.height.min(vp_h.max(1.0));
    let pop_x = if !assistant.floating || popup.docked_right {
        vp_x + (vp_w - pop_w - 12.0).max(12.0)
    } else {
        vp_x + popup.x
    };
    let pop_y = vp_y + popup.y;

    let assistant_visible = assistant.open && !assistant.detached;
    let chat_visible = assistant_visible && assistant.active_tab == AssistantTab::Chat;

    elements.push(UiElementRect {
        id: "assistant.tab.chat".to_owned(),
        role: "tab".to_owned(),
        enabled: assistant_visible,
        visible: assistant_visible,
        rect_physical: to_phys_rect(pop_x + 96.0, pop_y + 8.0, 46.0, 24.0),
    });
    elements.push(UiElementRect {
        id: "assistant.tab.playbooks".to_owned(),
        role: "tab".to_owned(),
        enabled: assistant_visible,
        visible: assistant_visible,
        rect_physical: to_phys_rect(pop_x + 146.0, pop_y + 8.0, 66.0, 24.0),
    });
    elements.push(UiElementRect {
        id: "assistant.tab.settings".to_owned(),
        role: "tab".to_owned(),
        enabled: assistant_visible,
        visible: assistant_visible,
        rect_physical: to_phys_rect(pop_x + 216.0, pop_y + 8.0, 60.0, 24.0),
    });

    let composer_top = (pop_y + pop_h - 114.0).max(pop_y + 44.0);
    elements.push(UiElementRect {
        id: "assistant.input".to_owned(),
        role: "textbox".to_owned(),
        enabled: chat_visible,
        visible: chat_visible,
        rect_physical: to_phys_rect(
            pop_x + 12.0,
            composer_top + 10.0,
            (pop_w - 24.0).max(40.0),
            56.0,
        ),
    });
    elements.push(UiElementRect {
        id: "assistant.send".to_owned(),
        role: "button".to_owned(),
        enabled: chat_visible && !assistant.is_streaming,
        visible: chat_visible,
        rect_physical: to_phys_rect(
            (pop_x + pop_w - 72.0).max(pop_x + 12.0),
            (pop_y + pop_h - 42.0).max(pop_y + 44.0),
            54.0,
            26.0,
        ),
    });

    // 3. 3D Viewport canvas & safe open center avoiding the floating/docked Assistant popup
    let canvas_visible = matches!(app.studio_view, StudioView::Model3D);
    elements.push(UiElementRect {
        id: "viewport.canvas".to_owned(),
        role: "canvas".to_owned(),
        enabled: canvas_visible,
        visible: canvas_visible,
        rect_physical: to_phys_rect(vp_x, vp_y, vp_w, vp_h),
    });

    let (safe_lx, safe_ly) = if assistant_visible {
        let left_free_w = (pop_x - vp_x).max(0.0);
        let right_free_w = ((vp_x + vp_w) - (pop_x + pop_w)).max(0.0);
        if left_free_w >= right_free_w && left_free_w >= 64.0 {
            (vp_x + left_free_w * 0.5, vp_y + vp_h * 0.5)
        } else if right_free_w >= 64.0 {
            (pop_x + pop_w + right_free_w * 0.5, vp_y + vp_h * 0.5)
        } else {
            (vp_x + vp_w * 0.5, vp_y + vp_h * 0.5)
        }
    } else {
        (vp_x + vp_w * 0.5, vp_y + vp_h * 0.5)
    };

    let safe_open_center = [
        ox.saturating_add((safe_lx * safe_scale).round() as i32),
        oy.saturating_add((safe_ly * safe_scale).round() as i32),
    ];

    UiTreeSnapshot {
        window_geometry: WindowGeometry {
            x: ox,
            y: oy,
            w: phys_w,
            h: phys_h,
            scale: safe_scale,
        },
        safe_open_center,
        elements,
    }
}

/// Synchronizes `app.activity_bus`'s semantic UI tree and studio state snapshots using
/// the currently known window geometry (or default `1440x900` at `(0, 0)`).
pub fn sync_automation_snapshots(
    app: &AppState,
    assistant: &AssistantUiState,
    window_geometry_override: Option<WindowGeometry>,
) {
    if let Some(geom) = window_geometry_override
        && let Ok(mut guard) = app.automation_window_geometry.lock()
    {
        *guard = Some(geom);
    }
    let geom = window_geometry_override
        .or_else(|| app.automation_window_geometry.lock().ok().and_then(|g| *g))
        .unwrap_or(WindowGeometry {
            x: 0,
            y: 0,
            w: 1440,
            h: 900,
            scale: 1.0,
        });
    let tree = compute_ui_tree(
        app,
        assistant,
        (geom.x, geom.y),
        (geom.w, geom.h),
        geom.scale,
    );
    app.activity_bus.set_ui_tree(tree);
    app.activity_bus
        .set_studio_state(build_studio_automation_state(app, assistant));
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use aecr_axp::{ActivityBus, now_unix_ms};

    use super::{
        AutomationManifest, compute_ui_tree, prune_stale_manifests, start_automation_server_in,
        sync_automation_snapshots,
    };
    use crate::assistant_state::{AssistantMessage, AssistantTab, AssistantUiState};
    use crate::error::AppError;
    use crate::state::AppState;

    #[test]
    fn manifest_roundtrip_and_guard_permissions_cleanup_on_drop() -> Result<(), AppError> {
        let dir = std::env::temp_dir().join(format!(
            "aec_studio_automation_test_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let bus = Arc::new(ActivityBus::new());
        let guard = start_automation_server_in(bus, &dir)?;

        let pid_path = guard.pid_manifest_path().to_path_buf();
        let latest_path = dir.join("latest.json");
        assert!(pid_path.exists());
        assert!(latest_path.exists());
        assert!(!guard.manifest().token.is_empty());
        assert!(guard.manifest().token.len() >= 32);
        assert!(guard.manifest().url.starts_with("http://127.0.0.1:"));

        let raw = fs::read_to_string(&pid_path)?;
        let decoded: AutomationManifest = serde_json::from_str(&raw)
            .map_err(|err| AppError::InvalidInput(format!("manifest decode failed: {err}")))?;
        assert_eq!(&decoded, guard.manifest());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let pid_mode = fs::metadata(&pid_path)?.permissions().mode() & 0o777;
            let latest_mode = fs::metadata(&latest_path)?.permissions().mode() & 0o777;
            assert_eq!(pid_mode, 0o600);
            assert_eq!(latest_mode, 0o600);
        }

        drop(guard);
        assert!(!pid_path.exists());
        assert!(!latest_path.exists());

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn prune_stale_manifests_removes_dead_pid_files() -> Result<(), AppError> {
        let dir = std::env::temp_dir().join(format!(
            "aec_studio_prune_test_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        fs::create_dir_all(&dir)?;
        let stale_pid_path = dir.join("999999999.json");
        let stale_manifest = AutomationManifest {
            pid: 999_999_999,
            url: "http://127.0.0.1:1".to_owned(),
            token: "00".repeat(32),
            started_ms: 1,
        };
        let payload = serde_json::to_vec(&stale_manifest)
            .map_err(|err| AppError::InvalidInput(format!("serialize failed: {err}")))?;
        fs::write(&stale_pid_path, &payload)?;
        let latest_path = dir.join("latest.json");
        fs::write(&latest_path, &payload)?;

        prune_stale_manifests(&dir);
        #[cfg(target_os = "linux")]
        {
            assert!(!stale_pid_path.exists());
            assert!(!latest_path.exists());
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn compute_ui_tree_tracks_viewport_assistant_and_safe_open_center() -> Result<(), AppError> {
        let app = AppState::with_demo_scene()?;
        let mut assistant = AssistantUiState {
            open: false,
            active_tab: AssistantTab::Chat,
            ..Default::default()
        };

        let closed_tree = compute_ui_tree(&app, &assistant, (100, 50), (1440, 900), 1.0);
        let vp_closed = closed_tree
            .elements
            .iter()
            .find(|e| e.id == "viewport.canvas")
            .ok_or_else(|| AppError::InvalidInput("missing viewport.canvas".to_owned()))?;
        assert!(vp_closed.visible);
        assert!(vp_closed.enabled);
        assert_eq!(vp_closed.rect_physical, [100 + 248, 50 + 144, 904, 728]);
        assert_eq!(
            closed_tree.safe_open_center[0],
            vp_closed.rect_physical[0] + vp_closed.rect_physical[2] / 2
        );

        let toggle = closed_tree
            .elements
            .iter()
            .find(|e| e.id == "assistant.toggle")
            .ok_or_else(|| AppError::InvalidInput("missing assistant.toggle".to_owned()))?;
        assert!(toggle.visible && toggle.enabled);

        assistant.open = true;
        assistant.popup_rect.docked_right = true;
        assistant.popup_rect.width = 410.0;
        assistant.messages.push(AssistantMessage::assistant(
            "Ready to audit Meridian Office.",
            Vec::new(),
            None,
        ));

        let open_tree = compute_ui_tree(&app, &assistant, (100, 50), (1440, 900), 1.0);
        let input = open_tree
            .elements
            .iter()
            .find(|e| e.id == "assistant.input")
            .ok_or_else(|| AppError::InvalidInput("missing assistant.input".to_owned()))?;
        let send = open_tree
            .elements
            .iter()
            .find(|e| e.id == "assistant.send")
            .ok_or_else(|| AppError::InvalidInput("missing assistant.send".to_owned()))?;
        let tab_playbooks = open_tree
            .elements
            .iter()
            .find(|e| e.id == "assistant.tab.playbooks")
            .ok_or_else(|| AppError::InvalidInput("missing assistant.tab.playbooks".to_owned()))?;

        assert!(input.visible && input.enabled && input.rect_physical[2] > 100);
        assert!(send.visible && send.enabled && send.rect_physical[2] > 20);
        assert!(tab_playbooks.visible && tab_playbooks.enabled);
        assert!(
            open_tree.safe_open_center[0] < input.rect_physical[0],
            "safe_open_center {:?} must avoid docked Assistant at x={}",
            open_tree.safe_open_center,
            input.rect_physical[0]
        );
        assert!(open_tree.safe_open_center[0] < closed_tree.safe_open_center[0]);

        sync_automation_snapshots(&app, &assistant, None);
        let bus_state = app.activity_bus.studio_state();
        assert!(bus_state.assistant_open);
        assert_eq!(
            bus_state.last_assistant_reply.as_deref(),
            Some("Ready to audit Meridian Office.")
        );
        assert_eq!(bus_state.project_title, "Meridian Office");
        Ok(())
    }
}
