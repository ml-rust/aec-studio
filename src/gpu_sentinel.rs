//! Zero-`unsafe` pre-window GPU startup crash-sentinel and automatic backend step-down.
//!
//! Before opening the `dioxus-native` window, [`prepare_startup_sentinel`] writes
//! `gpu_startup.sentinel` in [`config_dir_path()`]. If a prior launch crashed inside a graphics
//! driver before [`mark_first_frame_rendered`] ran, the sentinel persists on disk and the next
//! launch steps `WGPU_BACKEND` down the platform fallback chain (`vulkan -> dx12 -> gl` on
//! Windows, `vulkan -> gl` on Linux/Unix) via a clean `Command` re-exec with zero `unsafe`
//! environment mutation.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::assistant_state::config_dir_path;
use crate::error::AppError;

const SENTINEL_FILENAME: &str = "gpu_startup.sentinel";
const LOG_FILENAME: &str = "gpu_startup.log";
const ENV_WGPU_BACKEND: &str = "WGPU_BACKEND";
const ENV_GPU_REEXEC: &str = "AECR_GPU_REEXEC";

#[cfg(target_os = "windows")]
const BACKEND_CHAIN: &[&str] = &["vulkan", "dx12", "gl"];
#[cfg(not(target_os = "windows"))]
const BACKEND_CHAIN: &[&str] = &["vulkan", "gl"];

static FIRST_FRAME_MARKED: AtomicBool = AtomicBool::new(false);
static ACTIVE_FALLBACK_BANNER: OnceLock<Mutex<Option<GpuFallbackBanner>>> = OnceLock::new();

/// Diagnostic details displayed when a prior GPU startup crash forced a backend step-down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuFallbackBanner {
    /// Backend active during the crashed startup attempt (for example `"vulkan"`).
    pub previous_backend: String,
    /// Safer fallback backend selected for the current launch (for example `"dx12"` or `"gl"`).
    pub active_backend: String,
    /// Path to the append-only GPU startup crash log file.
    pub log_path: PathBuf,
    /// Single-line selectable diagnostic summary for issue reporting.
    pub diagnostic_summary: String,
}

/// Startup decision produced by [`prepare_startup_sentinel`] prior to creating the desktop window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SentinelAction {
    /// Launch the window in the current process, optionally showing a fallback notice banner.
    Continue(Option<GpuFallbackBanner>),
    /// Re-execute the binary with `WGPU_BACKEND` stepped down to `next_backend`.
    ReexecWithBackend {
        /// Next backend name in the platform fallback chain.
        next_backend: String,
        /// Diagnostic banner describing the detected crash and backend step-down.
        banner: GpuFallbackBanner,
    },
}

fn banner_store() -> &'static Mutex<Option<GpuFallbackBanner>> {
    ACTIVE_FALLBACK_BANNER.get_or_init(|| Mutex::new(None))
}

fn set_active_fallback_banner(banner: Option<GpuFallbackBanner>) {
    if let Ok(mut guard) = banner_store().lock() {
        *guard = banner;
    }
}

/// Returns the active [`GpuFallbackBanner`] if this session stepped down from a crashed backend.
#[must_use]
pub fn fallback_banner() -> Option<GpuFallbackBanner> {
    banner_store().lock().ok().and_then(|guard| guard.clone())
}

/// Clears the active [`GpuFallbackBanner`] after the user dismisses the startup warning bar.
pub fn dismiss_fallback_banner() {
    set_active_fallback_banner(None);
}

/// Returns the platform GPU fallback chain used for automatic crash step-down.
#[must_use]
pub const fn backend_step_down_chain() -> &'static [&'static str] {
    BACKEND_CHAIN
}

fn normalize_backend(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_ascii_lowercase())
    }
}

fn next_backend_after(previous: &str) -> Option<&'static str> {
    let norm = previous.trim();
    let idx = BACKEND_CHAIN
        .iter()
        .position(|&b| b.eq_ignore_ascii_case(norm));
    match idx {
        Some(pos) => BACKEND_CHAIN.get(pos + 1).copied(),
        None => BACKEND_CHAIN.get(1).copied(),
    }
}

fn read_sentinel_backend(sentinel_path: &Path) -> Result<Option<String>, AppError> {
    match std::fs::read_to_string(sentinel_path) {
        Ok(contents) => Ok(Some(
            normalize_backend(&contents).unwrap_or_else(|| BACKEND_CHAIN[0].to_owned()),
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(AppError::Io(err)),
    }
}

fn build_banner(
    previous_backend: String,
    active_backend: String,
    log_path: PathBuf,
    exhausted: bool,
) -> GpuFallbackBanner {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let version = env!("CARGO_PKG_VERSION");
    let diagnostic_summary = if exhausted {
        format!(
            "aec-studio {version} ({os}/{arch}) | prior gpu crash on {previous_backend} | fallback chain exhausted, running {active_backend}"
        )
    } else {
        format!(
            "aec-studio {version} ({os}/{arch}) | prior gpu crash on {previous_backend} -> stepped down to WGPU_BACKEND={active_backend}"
        )
    };
    GpuFallbackBanner {
        previous_backend,
        active_backend,
        log_path,
        diagnostic_summary,
    }
}

fn append_crash_log(
    log_path: &Path,
    previous_backend: &str,
    next_backend: &str,
    note: &str,
) -> Result<(), AppError> {
    let ts_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    writeln!(
        file,
        "[{ts_secs}] stale gpu_startup.sentinel detected (previous_backend={previous_backend}, next_backend={next_backend}): {note}"
    )?;
    Ok(())
}

/// Checks and arms the GPU startup crash-sentinel inside `dir` before creating any window.
///
/// Behavior:
/// - Clean launch (no sentinel present): writes `current_backend` (default `"vulkan"`) to
///   `gpu_startup.sentinel` and returns [`SentinelAction::Continue`] with `None`.
/// - Stale sentinel with `already_reexeced == false`: appends an entry to `gpu_startup.log` and
///   returns [`SentinelAction::ReexecWithBackend`] stepping down `vulkan -> dx12 -> gl` (Windows)
///   or `vulkan -> gl` (Linux/Unix). If the chain is exhausted, continues with a diagnostic banner.
/// - Re-executed child (`already_reexeced == true`): re-arms `gpu_startup.sentinel` with
///   `current_backend` and returns [`SentinelAction::Continue`] with `Some(banner)`.
pub fn prepare_startup_sentinel_in(
    dir: &Path,
    current_backend: Option<&str>,
    already_reexeced: bool,
) -> Result<SentinelAction, AppError> {
    std::fs::create_dir_all(dir)?;
    let sentinel_path = dir.join(SENTINEL_FILENAME);
    let log_path = dir.join(LOG_FILENAME);

    let effective_current = current_backend
        .and_then(normalize_backend)
        .unwrap_or_else(|| BACKEND_CHAIN[0].to_owned());

    let Some(previous_backend) = read_sentinel_backend(&sentinel_path)? else {
        std::fs::write(&sentinel_path, format!("{effective_current}\n"))?;
        return Ok(SentinelAction::Continue(None));
    };

    if already_reexeced {
        std::fs::write(&sentinel_path, format!("{effective_current}\n"))?;
        let banner = build_banner(previous_backend, effective_current, log_path, false);
        return Ok(SentinelAction::Continue(Some(banner)));
    }

    if let Some(next_backend) = next_backend_after(&previous_backend)
        && next_backend != effective_current
    {
        append_crash_log(
            &log_path,
            &previous_backend,
            next_backend,
            "stepping down GPU backend for safe relaunch",
        )?;
        let banner = build_banner(previous_backend, next_backend.to_owned(), log_path, false);
        return Ok(SentinelAction::ReexecWithBackend {
            next_backend: next_backend.to_owned(),
            banner,
        });
    }

    append_crash_log(
        &log_path,
        &previous_backend,
        &effective_current,
        "fallback chain exhausted; continuing on active backend",
    )?;
    std::fs::write(&sentinel_path, format!("{effective_current}\n"))?;
    let banner = build_banner(previous_backend, effective_current, log_path, true);
    Ok(SentinelAction::Continue(Some(banner)))
}

/// Checks and arms the GPU startup crash-sentinel in [`config_dir_path()`].
pub fn prepare_startup_sentinel() -> Result<SentinelAction, AppError> {
    let dir = config_dir_path();
    let current_backend = std::env::var(ENV_WGPU_BACKEND)
        .ok()
        .filter(|v| !v.trim().is_empty());
    let already_reexeced = std::env::var(ENV_GPU_REEXEC)
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let action = prepare_startup_sentinel_in(&dir, current_backend.as_deref(), already_reexeced)?;
    match &action {
        SentinelAction::Continue(banner) => set_active_fallback_banner(banner.clone()),
        SentinelAction::ReexecWithBackend { banner, .. } => {
            set_active_fallback_banner(Some(banner.clone()));
        }
    }
    Ok(action)
}

/// Removes `gpu_startup.sentinel` inside `dir` once the first rendered frame completes safely.
pub fn mark_first_frame_rendered_in(dir: &Path) -> Result<(), AppError> {
    let sentinel_path = dir.join(SENTINEL_FILENAME);
    match std::fs::remove_file(&sentinel_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(AppError::Io(err)),
    }
}

/// Marks the first rendered frame complete and removes [`config_dir_path()`]'s startup sentinel
/// at most once per process.
pub fn mark_first_frame_rendered() {
    if FIRST_FRAME_MARKED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let _ = mark_first_frame_rendered_in(&config_dir_path());
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        LOG_FILENAME, SENTINEL_FILENAME, SentinelAction, backend_step_down_chain,
        mark_first_frame_rendered_in, prepare_startup_sentinel_in,
    };
    use crate::error::AppError;

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(label: &str) -> Result<Self, AppError> {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("aec_studio_{label}_{pid}_{nanos}"));
            std::fs::create_dir_all(&path)?;
            Ok(Self { path })
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn clean_launch_arms_sentinel_and_first_frame_clears_it() -> Result<(), AppError> {
        let dir = TempDirGuard::new("sentinel_clean")?;
        let sentinel_path = dir.path.join(SENTINEL_FILENAME);

        let action = prepare_startup_sentinel_in(&dir.path, None, false)?;
        assert_eq!(action, SentinelAction::Continue(None));
        assert!(sentinel_path.exists());
        let armed = std::fs::read_to_string(&sentinel_path)?;
        assert_eq!(armed.trim(), "vulkan");

        mark_first_frame_rendered_in(&dir.path)?;
        assert!(!sentinel_path.exists());

        // Idempotent second cleanup must succeed cleanly without an error.
        mark_first_frame_rendered_in(&dir.path)?;
        Ok(())
    }

    #[test]
    fn stale_sentinel_steps_down_backend_writes_log_and_continues_after_reexec()
    -> Result<(), AppError> {
        let dir = TempDirGuard::new("sentinel_stepdown")?;
        let sentinel_path = dir.path.join(SENTINEL_FILENAME);
        let log_path = dir.path.join(LOG_FILENAME);

        // Simulate prior startup crash before first frame on default vulkan backend.
        let first = prepare_startup_sentinel_in(&dir.path, None, false)?;
        assert_eq!(first, SentinelAction::Continue(None));
        assert!(sentinel_path.exists());

        // Second launch detects stale sentinel and triggers step-down re-exec.
        let expected_next = if cfg!(target_os = "windows") {
            "dx12"
        } else {
            "gl"
        };
        assert_eq!(backend_step_down_chain()[0], "vulkan");
        assert_eq!(backend_step_down_chain()[1], expected_next);

        let second = prepare_startup_sentinel_in(&dir.path, None, false)?;
        match second {
            SentinelAction::ReexecWithBackend {
                next_backend,
                banner,
            } => {
                assert_eq!(next_backend, expected_next);
                assert_eq!(banner.previous_backend, "vulkan");
                assert_eq!(banner.active_backend, expected_next);
                assert_eq!(banner.log_path, log_path);
                assert!(banner.diagnostic_summary.contains("vulkan"));
                assert!(banner.diagnostic_summary.contains(expected_next));
            }
            SentinelAction::Continue(other) => {
                return Err(AppError::InvalidInput(format!(
                    "expected ReexecWithBackend, got Continue({other:?})"
                )));
            }
        }

        assert!(log_path.exists());
        let log_contents = std::fs::read_to_string(&log_path)?;
        assert!(log_contents.contains("previous_backend=vulkan"));
        assert!(log_contents.contains(&format!("next_backend={expected_next}")));

        // Re-execed child runs with WGPU_BACKEND=expected_next and AECR_GPU_REEXEC=1.
        let third = prepare_startup_sentinel_in(&dir.path, Some(expected_next), true)?;
        match third {
            SentinelAction::Continue(Some(banner)) => {
                assert_eq!(banner.previous_backend, "vulkan");
                assert_eq!(banner.active_backend, expected_next);
                assert_eq!(banner.log_path, log_path);
            }
            other => {
                return Err(AppError::InvalidInput(format!(
                    "expected Continue(Some(banner)), got {other:?}"
                )));
            }
        }
        assert_eq!(
            std::fs::read_to_string(&sentinel_path)?.trim(),
            expected_next
        );

        // First rendered frame cleans up the sentinel so the next launch starts clean.
        mark_first_frame_rendered_in(&dir.path)?;
        assert!(!sentinel_path.exists());
        let fourth = prepare_startup_sentinel_in(&dir.path, None, false)?;
        assert_eq!(fourth, SentinelAction::Continue(None));
        Ok(())
    }
}
