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

struct LaunchArgs {
    assistant_window: bool,
    endpoint: Option<String>,
    automation: bool,
}

fn parse_launch_args() -> LaunchArgs {
    let mut args = std::env::args().skip(1);
    let mut assistant_window = false;
    let mut endpoint = None;
    let mut automation = false;
    while let Some(arg) = args.next() {
        if arg == "--assistant-window" {
            assistant_window = true;
        } else if arg == "--automation" {
            automation = true;
        } else if arg == "--endpoint" {
            endpoint = args.next();
        } else if let Some(val) = arg.strip_prefix("--endpoint=") {
            endpoint = Some(val.to_owned());
        }
    }
    LaunchArgs {
        assistant_window,
        endpoint,
        automation,
    }
}

fn main() {
    let launch_args = parse_launch_args();
    if !launch_args.assistant_window {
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

    if launch_args.assistant_window {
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
