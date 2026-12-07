//! In-process `axp 0.1` AI-native host, BIM capability provider, 6 thin LLM meta-tools,
//! live `HostStateStore` snapshots, and loopback AXP + MCP router for `AEC Studio`.

pub mod meta_tools;
pub mod provider;
pub mod server;

pub use meta_tools::{
    AEC_STATE_URIS, AecAxpHost, ArtifactSlice, STATE_URI_COORDINATION_SUMMARY,
    STATE_URI_PROJECT_SUMMARY, STATE_URI_SELECTION_ACTIVE, STATE_URI_TIMELINER_STATUS,
    STATE_URI_VERIFICATION_STATUS, build_host_from_state, capability_set_for_tools,
    sync_state_store_to,
};
pub use provider::{
    AEC_CAPABILITY_NAMES, all_aec_capabilities, build_aec_provider, revision_tag_for,
};
pub use server::build_loopback_axp_router;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axp_proto::JobStatusProto;
    use serde_json::json;
    use tokio::sync::Mutex;

    use super::{
        AEC_CAPABILITY_NAMES, AEC_STATE_URIS, AecAxpHost, STATE_URI_PROJECT_SUMMARY,
        STATE_URI_SELECTION_ACTIVE, build_loopback_axp_router, revision_tag_for,
    };
    use crate::error::AppError;
    use crate::state::AppState;

    #[tokio::test]
    async fn axp_host_registers_all_capabilities_and_passes_meta_tool_loop() -> Result<(), AppError>
    {
        let app = AppState::with_demo_scene()?;
        let host = AecAxpHost::new(Arc::new(Mutex::new(app)))?;
        let workspace = std::env::temp_dir();
        let (sid, _token) = host.open_session(&workspace, None).await?;

        // 1. find_tools discovers all 14 registered capabilities (including matlr & sewerage).
        let found = host.find_tools(&sid, None, Some("aec"), Some(50))?;
        assert_eq!(found.entries.len(), AEC_CAPABILITY_NAMES.len());
        assert_eq!(found.entries.len(), 14);

        let mat_resp = host
            .run_tool(
                &sid,
                "aec.lookup_material",
                serde_json::json!({ "grade_or_id": "C30/37", "volume_m3": 2.0 }),
                false,
                None,
                Some(5000),
            )
            .await?;
        let mat_result = mat_resp
            .result
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("missing matlr lookup result".to_owned()))?;
        assert!(
            mat_result["mass_kg"]
                .as_f64()
                .is_some_and(|mass| mass > 4000.0)
        );

        // 2. inspect_tools fetches on-demand JSON Schemas & annotations.
        let inspected = host.inspect_tools(
            &sid,
            &[
                "aec.propose_add_wall".to_owned(),
                "aec.export_boq_csv".to_owned(),
                "aec.stage_spatial_diff_commit".to_owned(),
            ],
        )?;
        assert_eq!(inspected.capabilities.len(), 3);
        let commit_meta = inspected
            .capabilities
            .get("aec.stage_spatial_diff_commit")
            .ok_or_else(|| AppError::InvalidInput("missing commit capability".to_owned()))?;
        assert!(
            commit_meta
                .annotations
                .as_ref()
                .is_some_and(|a| a.requires_approval)
        );

        // 3. read_state returns live HostStateStore snapshots.
        let listed = host.list_state(&sid, Some("state://"))?;
        assert_eq!(listed.entries.len(), AEC_STATE_URIS.len());
        let state_batch = host.read_state(
            &sid,
            &[
                STATE_URI_PROJECT_SUMMARY.to_owned(),
                STATE_URI_SELECTION_ACTIVE.to_owned(),
            ],
        )?;
        assert_eq!(state_batch.entries.len(), 2);

        // 4. run_tool with dry_run = true previews without mutating diff_session.
        let initial_groups = host.state().lock().await.diff_session.groups().len();
        let dry_resp = host
            .run_tool(
                &sid,
                "aec.propose_add_wall",
                json!({ "name": "Level 02 Partition Wall" }),
                true,
                None,
                Some(5_000),
            )
            .await?;
        assert_eq!(dry_resp.status, Some(JobStatusProto::Exited { code: 0 }));
        assert_eq!(
            dry_resp
                .result
                .as_ref()
                .and_then(|v| v.get("dry_run"))
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert_eq!(
            host.state().lock().await.diff_session.groups().len(),
            initial_groups
        );

        // 5. run_tool with dry_run = false stages the proposal and advances revision.
        let live_resp = host
            .run_tool(
                &sid,
                "aec.propose_add_wall",
                json!({ "name": "Level 02 Partition Wall" }),
                false,
                None,
                Some(5_000),
            )
            .await?;
        assert_eq!(live_resp.status, Some(JobStatusProto::Exited { code: 0 }));
        assert_eq!(
            live_resp
                .result
                .as_ref()
                .and_then(|v| v.get("status"))
                .and_then(serde_json::Value::as_str),
            Some("Pending")
        );
        assert!(live_resp.revision.is_some());
        assert!(live_resp.undo_token.is_some());
        assert_eq!(
            host.state().lock().await.diff_session.groups().len(),
            initial_groups + 1
        );

        // 6. export_boq_csv emits >8 KB CSV artifact and read_artifact reads byte ranges.
        let csv_resp = host
            .run_tool(
                &sid,
                "aec.export_boq_csv",
                json!({}),
                false,
                None,
                Some(5_000),
            )
            .await?;
        assert_eq!(csv_resp.status, Some(JobStatusProto::Exited { code: 0 }));
        let artifact_id = csv_resp
            .result
            .as_ref()
            .and_then(|v| v.get("artifact_id"))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| AppError::InvalidInput("missing artifact_id".to_owned()))?;
        let byte_len = csv_resp
            .result
            .as_ref()
            .and_then(|v| v.get("byte_len"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        assert!(
            byte_len > 8_192,
            "expected BOQ CSV artifact > 8192 bytes, got {byte_len}"
        );

        let slice = host.read_artifact(artifact_id, Some(0), Some(128))?;
        assert_eq!(slice.media_type, "text/csv");
        assert_eq!(slice.bytes.len(), 128);
        assert!(slice.bytes.starts_with(b"Section,ItemCode,ElementId"));

        let _ = host.close(&sid)?;
        Ok(())
    }

    #[tokio::test]
    async fn axp_host_enforces_expected_revision_and_least_privilege_delegation()
    -> Result<(), AppError> {
        let app = AppState::with_demo_scene()?;
        let initial_rev = revision_tag_for(&app);
        let host = AecAxpHost::new(Arc::new(Mutex::new(app)))?;
        let workspace = std::env::temp_dir();
        let (parent_sid, _token) = host.open_session(&workspace, None).await?;

        // Stale expected_revision must be rejected with RevisionConflict.
        let stale_err = host
            .run_tool(
                &parent_sid,
                "aec.propose_add_beam",
                json!({ "name": "Stale Beam" }),
                false,
                Some("rev-9999-stale".to_owned()),
                Some(5_000),
            )
            .await;
        assert!(stale_err.is_err());

        // Matching expected_revision succeeds.
        let ok_resp = host
            .run_tool(
                &parent_sid,
                "aec.propose_add_beam",
                json!({ "name": "Transfer Beam B-901" }),
                false,
                Some(initial_rev),
                Some(5_000),
            )
            .await?;
        assert_eq!(ok_resp.status, Some(JobStatusProto::Exited { code: 0 }));

        // Delegate least-privilege read-only child session.
        let (child_sid, _tier, _child_token) = host
            .delegate_child_session(
                &parent_sid,
                &["aec.query_elements", "aec.get_cost_summary"],
                Some(300),
            )
            .await?;
        let child_tools = host.find_tools(&child_sid, None, Some("aec"), Some(50))?;
        assert_eq!(child_tools.entries.len(), 2);

        // Child session can call granted read-only tool.
        let cost_resp = host
            .run_tool(
                &child_sid,
                "aec.get_cost_summary",
                json!({}),
                false,
                None,
                Some(5_000),
            )
            .await?;
        assert_eq!(cost_resp.status, Some(JobStatusProto::Exited { code: 0 }));

        // Child session is denied ungranted mutating tool.
        let denied = host
            .run_tool(
                &child_sid,
                "aec.propose_add_wall",
                json!({ "name": "Unauthorized Wall" }),
                false,
                None,
                Some(5_000),
            )
            .await;
        assert!(denied.is_err());

        let _ = host.close(&parent_sid)?;
        Ok(())
    }

    #[test]
    fn axp_loopback_router_builds_with_bootstrap_token_policy() -> Result<(), AppError> {
        let app = AppState::with_demo_scene()?;
        let host = AecAxpHost::new(Arc::new(Mutex::new(app)))?;
        let workspace = std::env::temp_dir();
        let router = build_loopback_axp_router(
            Arc::clone(host.runtime()),
            &workspace,
            "aec-studio-bootstrap-token-0123456789abcdef",
        )?;
        let _ = router;
        Ok(())
    }

    #[tokio::test]
    async fn axp_analyze_sewerage_evaluates_all_three_global_presets() -> Result<(), AppError> {
        let app = AppState::with_demo_scene()?;
        let host = AecAxpHost::new(Arc::new(Mutex::new(app)))?;
        let workspace = std::env::temp_dir();
        let (sid, _token) = host.open_session(&workspace, None).await?;

        let mut pwwf_by_code = Vec::new();
        for (slug, expected_name) in [
            ("en_752", "EN 752 / Sewers for Adoption"),
            ("ten_states_us", "Ten States Standards (GLUMRB)"),
            ("msig_vol3", "MSIG Vol. 3 (Sewerage)"),
        ] {
            let resp = host
                .run_tool(
                    &sid,
                    "aec.analyze_sewerage",
                    json!({ "code": slug }),
                    false,
                    None,
                    Some(5_000),
                )
                .await?;
            assert_eq!(resp.status, Some(JobStatusProto::Exited { code: 0 }));
            let payload = resp
                .result
                .as_ref()
                .ok_or_else(|| AppError::InvalidInput("missing sewerage result".to_owned()))?;
            assert_eq!(payload["code_slug"].as_str(), Some(slug));
            assert_eq!(payload["code_name"].as_str(), Some(expected_name));
            assert!(
                payload["total_pe"]
                    .as_f64()
                    .is_some_and(|pe| (pe - 180.0).abs() < 1e-6)
            );
            let pwwf_ls = payload["outfall_pwwf_ls"]
                .as_f64()
                .ok_or_else(|| AppError::InvalidInput("missing outfall_pwwf_ls".to_owned()))?;
            assert!(pwwf_ls > 1.5);
            assert_eq!(
                payload["network_report"]["pipe_schedule"]
                    .as_array()
                    .map(Vec::len),
                Some(3)
            );
            assert_eq!(
                payload["network_report"]["manhole_schedule"]
                    .as_array()
                    .map(Vec::len),
                Some(4)
            );
            assert!(
                payload["pumping_station_report"]["total_dynamic_head_m"]
                    .as_f64()
                    .is_some_and(|tdh| tdh > 10.5)
            );
            pwwf_by_code.push((slug, pwwf_ls));
        }

        // Ten States (100 gpcd + Harmon) yields a strictly higher outfall PWWF than EN 752 & MSIG.
        assert!(pwwf_by_code[1].1 > pwwf_by_code[0].1);
        assert!(pwwf_by_code[1].1 > pwwf_by_code[2].1);

        let _ = host.close(&sid)?;
        Ok(())
    }
}
