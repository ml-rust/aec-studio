//! Modular Dioxus Native UI components for AEC Studio.

mod assistant;
mod bottom_drawer;
mod cde_panel;
mod command_palette;
mod header;
mod icons;
mod inspector;
mod markdown;
mod model_views;
mod project_tree;
mod root;
mod sidebar;
mod status_bar;
mod toolstrip;
mod viewport;

pub use assistant::{
    AssistantDrawer, DetachedAssistantProps, DetachedAssistantRoot, DetachedPlanProps,
    DetachedPlanRoot, DetachedScheduleProps, DetachedScheduleRoot, DetachedWindowMode,
    detach_studio_window,
};
pub use root::{RootApp, StudioRoot, StudioRootProps};
