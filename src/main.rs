//! Desktop launcher binary for AEC Studio (`aec-studio`), the pure-Rust Dioxus Native workbench.

#![forbid(unsafe_code)]

use std::sync::{Arc, OnceLock};

use aecr_axp::ActivityBus;
use dioxus_native::prelude::*;
use dioxus_native::{Config, LogicalSize, WindowAttributes, launch_cfg};

static DETACHED_ENDPOINT: OnceLock<Option<String>> = OnceLock::new();
static SHARED_ACTIVITY_BUS: OnceLock<Arc<ActivityBus>> = OnceLock::new();

#[component]
fn InteractiveLaunchApp() -> Element {
    let shared_bus = SHARED_ACTIVITY_BUS.get().map(Arc::clone);
    let _provided = use_context_provider(|| shared_bus);
    rsx! {
        aec_studio::RootApp {}
    }
}

#[component]
fn DetachedAssistantApp() -> Element {
    let endpoint = DETACHED_ENDPOINT.get().cloned().flatten();
    rsx! {
        aec_studio::DetachedAssistantRoot { endpoint }
    }
}

#[component]
fn DetachedPlanApp() -> Element {
    let endpoint = DETACHED_ENDPOINT.get().cloned().flatten();
    rsx! {
        aec_studio::DetachedPlanRoot { endpoint }
    }
}

#[component]
fn DetachedScheduleApp() -> Element {
    let endpoint = DETACHED_ENDPOINT.get().cloned().flatten();
    rsx! {
        aec_studio::DetachedScheduleRoot { endpoint }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowMode {
    Main,
    Assistant,
    Plan,
    Schedule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchArgs {
    mode: WindowMode,
    endpoint: Option<String>,
    automation: bool,
}

fn parse_launch_args_from<I, S>(iter: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut args = iter.into_iter();
    let mut mode = WindowMode::Main;
    let mut endpoint = None;
    let mut automation = false;
    while let Some(arg) = args.next() {
        let arg = arg.as_ref();
        if arg == "--assistant-window" {
            mode = WindowMode::Assistant;
        } else if arg == "--plan-window" {
            mode = WindowMode::Plan;
        } else if arg == "--schedule-window" {
            mode = WindowMode::Schedule;
        } else if arg == "--automation" {
            automation = true;
        } else if arg == "--endpoint" {
            endpoint = args.next().map(|v| v.as_ref().to_owned());
        } else if let Some(val) = arg.strip_prefix("--endpoint=") {
            endpoint = Some(val.to_owned());
        }
    }
    LaunchArgs {
        mode,
        endpoint,
        automation,
    }
}

fn parse_launch_args() -> LaunchArgs {
    parse_launch_args_from(std::env::args().skip(1))
}

fn main() {
    let launch_args = parse_launch_args();
    if launch_args.mode == WindowMode::Main {
        match aec_studio::prepare_startup_sentinel() {
            Ok(aec_studio::SentinelAction::Continue(_)) => {}
            Ok(aec_studio::SentinelAction::ReexecWithBackend {
                next_backend,
                banner,
            }) => {
                eprintln!(
                    "aec-studio: GPU startup crash sentinel detected ({} -> {}); relaunching with WGPU_BACKEND={next_backend} (log: {})",
                    banner.previous_backend,
                    banner.active_backend,
                    banner.log_path.display()
                );
                if let Ok(exe) = std::env::current_exe() {
                    match std::process::Command::new(exe)
                        .args(std::env::args_os().skip(1))
                        .env("WGPU_BACKEND", &next_backend)
                        .env("AECR_GPU_REEXEC", "1")
                        .status()
                    {
                        Ok(exit) => std::process::exit(exit.code().unwrap_or(1)),
                        Err(err) => {
                            eprintln!(
                                "aec-studio: failed to relaunch with WGPU_BACKEND={next_backend}: {err}"
                            );
                        }
                    }
                }
            }
            Err(err) => {
                eprintln!("aec-studio: failed to prepare GPU startup crash-sentinel: {err}");
            }
        }
    }

    match launch_args.mode {
        WindowMode::Assistant => {
            let _ = DETACHED_ENDPOINT.set(launch_args.endpoint);
            let window_attrs = WindowAttributes::default()
                .with_title("AEC Studio — AI Assistant")
                .with_surface_size(LogicalSize::new(440.0, 720.0))
                .with_resizable(true)
                .with_decorations(true);
            let config = Config::new()
                .with_window_attributes(window_attrs)
                .with_font_ctx(aec_studio::build_bundled_font_context());
            launch_cfg(DetachedAssistantApp, Vec::new(), vec![Box::new(config)]);
            return;
        }
        WindowMode::Plan => {
            let _ = DETACHED_ENDPOINT.set(launch_args.endpoint);
            let window_attrs = WindowAttributes::default()
                .with_title("AEC Studio — 2D Plan Sheet")
                .with_surface_size(LogicalSize::new(1120.0, 780.0))
                .with_resizable(true)
                .with_decorations(true);
            let config = Config::new()
                .with_window_attributes(window_attrs)
                .with_font_ctx(aec_studio::build_bundled_font_context());
            launch_cfg(DetachedPlanApp, Vec::new(), vec![Box::new(config)]);
            return;
        }
        WindowMode::Schedule => {
            let _ = DETACHED_ENDPOINT.set(launch_args.endpoint);
            let window_attrs = WindowAttributes::default()
                .with_title("AEC Studio — Element Schedule")
                .with_surface_size(LogicalSize::new(1080.0, 720.0))
                .with_resizable(true)
                .with_decorations(true);
            let config = Config::new()
                .with_window_attributes(window_attrs)
                .with_font_ctx(aec_studio::build_bundled_font_context());
            launch_cfg(DetachedScheduleApp, Vec::new(), vec![Box::new(config)]);
            return;
        }
        WindowMode::Main => {}
    }

    let _automation_guard = if launch_args.automation || aec_studio::is_automation_enabled() {
        let bus = Arc::new(ActivityBus::new());
        let _ = SHARED_ACTIVITY_BUS.set(Arc::clone(&bus));
        match aec_studio::start_automation_server(bus) {
            Ok(guard) => {
                eprintln!(
                    "aec-studio: automation loopback server listening at {} (manifest: {})",
                    guard.manifest().url,
                    guard.pid_manifest_path().display()
                );
                Some(guard)
            }
            Err(err) => {
                eprintln!("aec-studio: failed to start automation loopback server: {err}");
                None
            }
        }
    } else {
        None
    };

    let window_attrs = WindowAttributes::default()
        .with_title("AEC Studio — Parametric BIM Workbench")
        .with_surface_size(LogicalSize::new(1440.0, 900.0));
    let config = Config::new()
        .with_window_attributes(window_attrs)
        .with_font_ctx(aec_studio::build_bundled_font_context());
    launch_cfg(InteractiveLaunchApp, Vec::new(), vec![Box::new(config)]);
}

#[cfg(test)]
mod tests {
    use super::{WindowMode, parse_launch_args_from};

    #[test]
    fn parse_launch_args_handles_plan_and_schedule_detached_windows() {
        let plan = parse_launch_args_from(["--plan-window", "--endpoint", "http://127.0.0.1:4123"]);
        assert_eq!(plan.mode, WindowMode::Plan);
        assert_eq!(plan.endpoint.as_deref(), Some("http://127.0.0.1:4123"));
        assert!(!plan.automation);

        let schedule =
            parse_launch_args_from(["--schedule-window", "--endpoint", "http://127.0.0.1:4123"]);
        assert_eq!(schedule.mode, WindowMode::Schedule);
        assert_eq!(schedule.endpoint.as_deref(), Some("http://127.0.0.1:4123"));

        let assistant =
            parse_launch_args_from(["--assistant-window", "--endpoint=http://127.0.0.1:4124"]);
        assert_eq!(assistant.mode, WindowMode::Assistant);
        assert_eq!(assistant.endpoint.as_deref(), Some("http://127.0.0.1:4124"));

        let main = parse_launch_args_from(["--automation"]);
        assert_eq!(main.mode, WindowMode::Main);
        assert!(main.automation);
    }
}
