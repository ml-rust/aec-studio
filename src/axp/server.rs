//! Loopback HTTP JSON-RPC + SSE + MCP router wrapping an in-process [`AxpRuntime`].

use std::path::Path;
use std::sync::Arc;

use axp_core::AxpRuntime;
use axp_transport::{AppState as TransportAppState, ServerPolicy};

use crate::error::AppError;

/// Builds a security-hardened loopback [`axum::Router`] backed by `runtime`, enforcing
/// bearer bootstrap token authentication and workspace root confinement.
///
/// Exposes both AXP (`POST /`, `GET /job/attach?format=structured`, `GET /artifacts/{id}`)
/// and MCP (`POST /mcp`) routes via `axp-transport::build_router`.
pub fn build_loopback_axp_router(
    runtime: Arc<AxpRuntime>,
    workspace_dir: impl AsRef<Path>,
    bootstrap_token: &str,
) -> Result<axum::Router, AppError> {
    let policy = ServerPolicy::default()
        .with_bootstrap_token(bootstrap_token)?
        .with_workspace_roots(vec![workspace_dir])?;
    Ok(axp_transport::build_router(
        TransportAppState::with_runtime((*runtime).clone()).with_policy(policy),
    ))
}
