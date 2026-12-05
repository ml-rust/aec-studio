//! Desktop launcher binary for AEC Studio (`aec-studio`), the pure-Rust Dioxus Native workbench.

use dioxus_native::{LogicalSize, WindowAttributes, launch_cfg};

fn main() {
    let window_attrs = WindowAttributes::default()
        .with_title("AEC Studio — Parametric BIM Workbench")
        .with_surface_size(LogicalSize::new(1440.0, 900.0));
    launch_cfg(
        aec_studio::RootApp,
        Vec::new(),
        vec![Box::new(window_attrs)],
    );
}
