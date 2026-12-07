//! In-process AXP capability provider exposing AEC Studio BIM, verification, 4D/5D, thermal,
//! coordination, and Spatial Diff tools under the `"aec"` namespace.

use std::fmt::Write as _;
use std::sync::Arc;

use aecr::coordination::ClashStatus;
use aecr_ai::DiffReviewStatus;
use aecr_cost::{compute_material_takeoff, format_minor_units};
use aecr_pig::{
    Command, ContentHash, ElementGuid, NodeId, NodeKind, NodePayload, PigNode, VerificationState,
    aec_material_registry, material_pbr_rgba, resolve_aec_material,
};
use axp_core::{
    Error as AxpError, HostStateStore, InProcessOutput, InProcessProvider, Provider,
    RuntimeCapability,
};
use axp_proto::{ApprovalDecision, CapabilityAnnotations};
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::axp::meta_tools::sync_state_store_to;
use crate::civil_detail::{SewerCodePreset, analyze_meridian_sewerage};
use crate::state::AppState;
use crate::thermal_detail::meridian_thermal_envelope;

/// Canonical list of all capability names exposed by the in-process `"aec"` provider.
pub const AEC_CAPABILITY_NAMES: &[&str] = &[
    "aec.query_elements",
    "aec.get_element_details",
    "aec.get_failing_verifications",
    "aec.get_cost_summary",
    "aec.list_clashes",
    "aec.get_timeliner_status",
    "aec.get_thermal_summary",
    "aec.lookup_material",
    "aec.analyze_sewerage",
    "aec.export_boq_csv",
    "aec.propose_add_wall",
    "aec.propose_resize_member",
    "aec.propose_add_beam",
    "aec.stage_spatial_diff_commit",
];

/// Returns `RuntimeCapability::Tool(...)` grants for every `"aec"` in-process capability.
#[must_use]
pub fn all_aec_capabilities() -> Vec<RuntimeCapability> {
    AEC_CAPABILITY_NAMES
        .iter()
        .map(|name| RuntimeCapability::Tool((*name).to_owned()))
        .collect()
}

/// Computes the canonical AXP optimistic-concurrency revision tag for `app`.
#[must_use]
pub fn revision_tag_for(app: &AppState) -> String {
    let graph_rev = app.bus.graph().revision().0;
    let diff_groups = app.diff_session.groups().len();
    format!("rev-{graph_rev}-d{diff_groups}")
}

fn read_only_annotations() -> Option<CapabilityAnnotations> {
    Some(CapabilityAnnotations {
        read_only: true,
        destructive: false,
        idempotent: true,
        requires_approval: false,
    })
}

fn mutating_annotations(idempotent: bool) -> Option<CapabilityAnnotations> {
    Some(CapabilityAnnotations {
        read_only: false,
        destructive: false,
        idempotent,
        requires_approval: false,
    })
}

fn approval_mutating_annotations() -> Option<CapabilityAnnotations> {
    Some(CapabilityAnnotations {
        read_only: false,
        destructive: true,
        idempotent: false,
        requires_approval: true,
    })
}

fn empty_object_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    })
}

fn required_string<'a>(params: &'a Value, field: &str) -> Result<&'a str, AxpError> {
    params
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AxpError::InvalidParams {
            reason: format!("missing or empty string parameter `{field}`"),
        })
}

fn required_u64(params: &Value, field: &str) -> Result<u64, AxpError> {
    params
        .get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| AxpError::InvalidParams {
            reason: format!("missing or invalid unsigned integer parameter `{field}`"),
        })
}

fn optional_f64(params: &Value, field: &str) -> Option<f64> {
    params
        .get(field)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
}

fn parse_vec3(params: &Value, field: &str, default: [f64; 3]) -> Result<[f64; 3], AxpError> {
    let Some(raw) = params.get(field) else {
        return Ok(default);
    };
    let arr = raw.as_array().ok_or_else(|| AxpError::InvalidParams {
        reason: format!("parameter `{field}` must be a 3-element numeric array"),
    })?;
    if arr.len() != 3 {
        return Err(AxpError::InvalidParams {
            reason: format!("parameter `{field}` must contain exactly 3 numbers"),
        });
    }
    let mut out = [0.0_f64; 3];
    for (idx, item) in arr.iter().enumerate() {
        let val = item.as_f64().ok_or_else(|| AxpError::InvalidParams {
            reason: format!("parameter `{field}[{idx}]` must be a finite number"),
        })?;
        if !val.is_finite() {
            return Err(AxpError::InvalidParams {
                reason: format!("parameter `{field}[{idx}]` must be finite"),
            });
        }
        out[idx] = val;
    }
    Ok(out)
}

fn next_free_node_id(app: &AppState) -> NodeId {
    let graph_max = app
        .bus
        .graph()
        .nodes()
        .keys()
        .map(|id| id.0)
        .max()
        .unwrap_or(100);
    let diff_max = app
        .diff_session
        .groups()
        .iter()
        .flat_map(|g| g.added_nodes.iter())
        .map(|id| id.0)
        .max()
        .unwrap_or(100);
    NodeId(graph_max.max(diff_max).saturating_add(1))
}

fn node_summary_json(node: &PigNode) -> Value {
    let geometry = match &node.payload {
        NodePayload::BoxSolid { origin, size } => json!({
            "type": "BoxSolid",
            "origin_m": origin,
            "size_m": size,
            "volume_m3": (size[0] * size[1] * size[2]).abs(),
        }),
        NodePayload::Level { elevation_m, name } => json!({
            "type": "Level",
            "elevation_m": elevation_m,
            "level_name": name,
        }),
        NodePayload::GridAxis { start, end, label } => json!({
            "type": "GridAxis",
            "start_m": start,
            "end_m": end,
            "label": label,
        }),
        NodePayload::ScalarParam { value, unit } => json!({
            "type": "ScalarParam",
            "value": value,
            "unit": unit,
        }),
        other => json!({
            "type": format!("{other:?}").split('{').next().unwrap_or("Other").trim(),
        }),
    };
    json!({
        "id": node.id.0,
        "name": node.name,
        "kind": format!("{:?}", node.kind),
        "input_count": node.inputs.len(),
        "geometry": geometry,
    })
}

fn build_detailed_boq_csv(app: &AppState) -> (String, usize) {
    let mut csv = String::with_capacity(12_288);
    csv.push_str(
        "Section,ItemCode,ElementId,ElementName,Category,Length_m,Width_m,Height_m,Volume_m3,Area_m2,RateCode,Currency,AmountFormatted,Remarks\n",
    );
    let currency = app
        .boq
        .as_ref()
        .map_or(app.rate_book.currency.0.as_str(), |doc| {
            doc.currency.0.as_str()
        });
    let mut rows = 0usize;

    if let Some(doc) = &app.boq {
        for line in &doc.lines {
            let amount = format_minor_units(line.amount_minor, &doc.currency);
            let desc = line.description.replace(',', ";");
            let _ = writeln!(
                csv,
                "BOQ_SUMMARY,{},0,\"{}\",{:?},0.000,0.000,0.000,{:.3},0.000,{},{},{},\"Compiled 5D takeoff line item for Meridian Office\"",
                line.item_no, desc, line.unit, line.net_qty, line.rate_code, currency, amount,
            );
            rows += 1;
        }
    }

    for node in app.bus.graph().nodes().values() {
        let (dx, dy, dz, vol, area, rate_code) = match &node.payload {
            NodePayload::BoxSolid { size, .. } => {
                let v = (size[0] * size[1] * size[2]).abs();
                let a = (size[0] * size[1]).abs();
                let rc = if node.name.contains("Slab") {
                    "ISO-CONC-C25"
                } else if node.name.contains("Wall") {
                    "ISO-BRK-115"
                } else {
                    "ISO-CONC-C30"
                };
                (size[0], size[1], size[2], v, a, rc)
            }
            _ => (0.0, 0.0, 0.0, 0.0, 0.0, "DATUM-REF"),
        };
        let clean_name = node.name.replace(',', ";");
        let _ = writeln!(
            csv,
            "ELEMENT_TAKEOFF,ELM-{:04},{},\"{}\",{:?},{:.3},{:.3},{:.3},{:.3},{:.3},{},{},0.00,\"Parametric Intent Graph live schedule takeoff record\"",
            node.id.0, node.id.0, clean_name, node.kind, dx, dy, dz, vol, area, rate_code, currency
        );
        rows += 1;
    }

    (csv, rows)
}

/// Builds the in-process `"aec"` [`Provider`] wired to shared `state` and `state_store`.
pub fn build_aec_provider(
    state: Arc<Mutex<AppState>>,
    state_store: HostStateStore,
) -> Result<Arc<dyn Provider>, crate::error::AppError> {
    let mut builder = InProcessProvider::builder("aec");

    // 1. aec.query_elements
    {
        let st = Arc::clone(&state);
        builder = builder.capability_with_meta(
            "aec.query_elements",
            "Search model elements by optional category kind, name substring, or result limit",
            "aec.query_elements(kind?: string, name_contains?: string, limit?: integer): ElementList",
            json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string" },
                    "name_contains": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                },
                "additionalProperties": false
            }),
            Some(json!({
                "type": "object",
                "properties": {
                    "total_matched": { "type": "integer" },
                    "returned": { "type": "integer" },
                    "elements": { "type": "array" }
                },
                "required": ["total_matched", "returned", "elements"]
            })),
            read_only_annotations(),
            move |params, _ctx| {
                let st = Arc::clone(&st);
                let params_owned = params.clone();
                Box::pin(async move {
                    let kind_filter = params_owned
                        .get("kind")
                        .and_then(Value::as_str)
                        .map(str::to_ascii_lowercase);
                    let name_filter = params_owned
                        .get("name_contains")
                        .and_then(Value::as_str)
                        .map(str::to_ascii_lowercase);
                    let limit = usize::try_from(
                        params_owned
                            .get("limit")
                            .and_then(Value::as_u64)
                            .unwrap_or(50),
                    )
                    .unwrap_or(50);

                    let app = st.lock().await;
                    let matched: Vec<Value> = app
                        .bus
                        .graph()
                        .nodes()
                        .values()
                        .filter(|node| {
                            let kind_ok = kind_filter.as_ref().is_none_or(|k| {
                                format!("{:?}", node.kind).to_ascii_lowercase().contains(k)
                            });
                            let name_ok = name_filter
                                .as_ref()
                                .is_none_or(|n| node.name.to_ascii_lowercase().contains(n));
                            kind_ok && name_ok
                        })
                        .map(node_summary_json)
                        .collect();
                    let total_matched = matched.len();
                    let elements: Vec<Value> = matched.into_iter().take(limit).collect();
                    InProcessOutput::json(&json!({
                        "total_matched": total_matched,
                        "returned": elements.len(),
                        "elements": elements,
                    }))
                })
            },
        );
    }

    // 2. aec.get_element_details
    {
        let st = Arc::clone(&state);
        builder =
            builder.capability_with_meta(
                "aec.get_element_details",
                "Inspect geometry, dependencies, hash, and selection status for one model node",
                "aec.get_element_details(node_id: integer): ElementDetails",
                json!({
                    "type": "object",
                    "properties": {
                        "node_id": { "type": "integer", "minimum": 1 }
                    },
                    "required": ["node_id"],
                    "additionalProperties": false
                }),
                None,
                read_only_annotations(),
                move |params, _ctx| {
                    let st = Arc::clone(&st);
                    let params_owned = params.clone();
                    Box::pin(async move {
                        let raw_id = required_u64(&params_owned, "node_id")?;
                        let node_id = NodeId(raw_id);
                        let app = st.lock().await;
                        let node = app.bus.graph().get(node_id).ok_or_else(|| {
                            AxpError::InvalidParams {
                                reason: format!("node {raw_id} not found in active PIG graph"),
                            }
                        })?;
                        let summary = node_summary_json(node);
                        let selected = app.selected.contains(&node_id);
                        let inputs: Vec<u64> = node.inputs.iter().map(|id| id.0).collect();
                        let hash = format!("{:?}", node.content_hash);
                        InProcessOutput::json(&json!({
                            "element": summary,
                            "selected": selected,
                            "inputs": inputs,
                            "content_hash": hash,
                        }))
                    })
                },
            );
    }

    // 3. aec.get_failing_verifications
    {
        let st = Arc::clone(&state);
        builder = builder.capability_with_meta(
            "aec.get_failing_verifications",
            "List failing structural, geometric, or regulatory verification diagnostics",
            "aec.get_failing_verifications(): FailingVerificationReport",
            empty_object_schema(),
            None,
            read_only_annotations(),
            move |_params, _ctx| {
                let st = Arc::clone(&st);
                Box::pin(async move {
                    let app = st.lock().await;
                    let mut findings = Vec::new();
                    for (kind, entry) in app.verification.records() {
                        for diag in &entry.diagnostics {
                            findings.push(json!({
                                "check_kind": format!("{kind:?}"),
                                "state": format!("{:?}", entry.state),
                                "node_id": diag.node.map(|n| n.0),
                                "code": diag.code,
                                "message": diag.message,
                                "severity": format!("{:?}", diag.severity),
                            }));
                        }
                    }
                    let failed_checks = app
                        .verification
                        .records()
                        .values()
                        .filter(|e| matches!(e.state, VerificationState::FreshFail))
                        .count();
                    InProcessOutput::json(&json!({
                        "failed_check_count": failed_checks,
                        "diagnostic_count": findings.len(),
                        "diagnostics": findings,
                    }))
                })
            },
        );
    }

    // 4. aec.get_cost_summary
    {
        let st = Arc::clone(&state);
        builder = builder.capability_with_meta(
            "aec.get_cost_summary",
            "Return compiled 5D Bill of Quantities totals, currency, and line items",
            "aec.get_cost_summary(): CostSummary",
            empty_object_schema(),
            None,
            read_only_annotations(),
            move |_params, _ctx| {
                let st = Arc::clone(&st);
                Box::pin(async move {
                    let app = st.lock().await;
                    let payload = match &app.boq {
                        Some(doc) => {
                            let lines: Vec<Value> = doc
                                .lines
                                .iter()
                                .map(|line| {
                                    json!({
                                        "item_no": line.item_no,
                                        "rate_code": line.rate_code,
                                        "description": line.description,
                                        "net_qty": line.net_qty,
                                        "unit": format!("{:?}", line.unit),
                                        "amount_minor": line.amount_minor,
                                        "amount_formatted": format_minor_units(line.amount_minor, &doc.currency),
                                    })
                                })
                                .collect();
                            json!({
                                "project": doc.project_name,
                                "currency": doc.currency.0,
                                "region": doc.region.as_str(),
                                "total_minor": doc.total_minor,
                                "total_formatted": doc.total_formatted(),
                                "line_count": doc.lines.len(),
                                "lines": lines,
                            })
                        }
                        None => json!({
                            "project": app.project_title,
                            "currency": app.rate_book.currency.0,
                            "region": app.region.as_str(),
                            "total_minor": 0,
                            "total_formatted": "0.00",
                            "line_count": 0,
                            "lines": [],
                        }),
                    };
                    InProcessOutput::json(&payload)
                })
            },
        );
    }

    // 5. aec.list_clashes
    {
        let st = Arc::clone(&state);
        builder = builder.capability_with_meta(
            "aec.list_clashes",
            "List active multi-discipline coordination clashes with clearance and status",
            "aec.list_clashes(only_open?: boolean): ClashList",
            json!({
                "type": "object",
                "properties": {
                    "only_open": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
            None,
            read_only_annotations(),
            move |params, _ctx| {
                let st = Arc::clone(&st);
                let only_open = params
                    .get("only_open")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                Box::pin(async move {
                    let app = st.lock().await;
                    let clashes: Vec<Value> = app
                        .clash_session
                        .clashes()
                        .iter()
                        .filter(|rec| !only_open || matches!(rec.status, ClashStatus::Active))
                        .map(|rec| {
                            json!({
                                "id": rec.id,
                                "status": format!("{:?}", rec.status),
                                "kind": format!("{:?}", rec.kind),
                                "clash_point_m": rec.clash_point,
                            })
                        })
                        .collect();
                    InProcessOutput::json(&json!({
                        "total_clashes": app.clash_session.clashes().len(),
                        "returned": clashes.len(),
                        "clashes": clashes,
                    }))
                })
            },
        );
    }

    // 6. aec.get_timeliner_status
    {
        let st = Arc::clone(&state);
        builder = builder.capability_with_meta(
            "aec.get_timeliner_status",
            "Read active 4D construction schedule day, CPM duration, and 5D cash flow",
            "aec.get_timeliner_status(): TimeLinerStatus",
            empty_object_schema(),
            None,
            read_only_annotations(),
            move |_params, _ctx| {
                let st = Arc::clone(&st);
                Box::pin(async move {
                    let app = st.lock().await;
                    let duration_days = app
                        .timeliner_cpm
                        .as_ref()
                        .map_or(0.0, |c| c.project_duration_days);
                    let critical_count = app
                        .timeliner_cpm
                        .as_ref()
                        .map_or(0, |c| c.critical_path.len());
                    InProcessOutput::json(&json!({
                        "current_day": app.timeliner_day,
                        "playing": app.timeliner_playing,
                        "task_count": app.timeliner.tasks.len(),
                        "project_duration_days": duration_days,
                        "critical_task_count": critical_count,
                        "scurve_points": app.timeliner_scurve.len(),
                    }))
                })
            },
        );
    }

    // 7. aec.get_thermal_summary
    {
        builder = builder.capability_with_meta(
            "aec.get_thermal_summary",
            "Compute facade OTTV, roof RTTV, and peak ASHRAE RTS cooling load metrics",
            "aec.get_thermal_summary(): ThermalSummary",
            empty_object_schema(),
            None,
            read_only_annotations(),
            move |_params, _ctx| {
                Box::pin(async move {
                    let report = meridian_thermal_envelope().map_err(|err| AxpError::JobSpawn {
                        reason: err.to_string(),
                    })?;
                    InProcessOutput::json(&json!({
                        "overall_ottv_w_m2": report.overall_ottv_w_m2,
                        "max_ottv_w_m2": report.max_ottv_w_m2,
                        "overall_rttv_w_m2": report.overall_rttv_w_m2,
                        "max_rttv_w_m2": report.max_rttv_w_m2,
                        "peak_cooling_kw": report.peak_cooling_kw,
                        "peak_cooling_hour": report.peak_cooling_hour,
                        "overall_wwr": report.overall_wwr,
                        "code_compliant": report.code_compliant,
                        "surface_count": report.surfaces.len(),
                    }))
                })
            },
        );
    }

    // 8. aec.export_boq_csv (emits >8 KB artifact via ctx.emitter.emit_artifact)
    {
        let st = Arc::clone(&state);
        builder = builder.capability_with_meta(
            "aec.export_boq_csv",
            "Generate detailed 5D takeoff CSV and emit a content-addressed AXP artifact",
            "aec.export_boq_csv(): ArtifactExportResult",
            empty_object_schema(),
            Some(json!({
                "type": "object",
                "properties": {
                    "artifact_id": { "type": "string" },
                    "media_type": { "type": "string" },
                    "byte_len": { "type": "integer" },
                    "row_count": { "type": "integer" }
                },
                "required": ["artifact_id", "media_type", "byte_len", "row_count"]
            })),
            read_only_annotations(),
            move |_params, ctx| {
                let st = Arc::clone(&st);
                Box::pin(async move {
                    let (csv_text, row_count) = {
                        let app = st.lock().await;
                        build_detailed_boq_csv(&app)
                    };
                    let emitter = ctx.emitter.ok_or_else(|| AxpError::JobSpawn {
                        reason: "CSV artifact export requires an active job emitter".to_owned(),
                    })?;
                    let meta = emitter.emit_artifact("text/csv", Bytes::from(csv_text))?;
                    InProcessOutput::json(&json!({
                        "artifact_id": meta.id,
                        "media_type": meta.media_type,
                        "byte_len": meta.byte_len,
                        "row_count": row_count,
                    }))
                })
            },
        );
    }

    // 9. aec.propose_add_wall
    {
        let st = Arc::clone(&state);
        let store = state_store.clone();
        builder = builder.capability_with_meta(
            "aec.propose_add_wall",
            "Stage a proposed parametric wall solid into the Spatial Diff review session",
            "aec.propose_add_wall(name: string, origin_m?: number[3], size_m?: number[3]): ProposalOutcome",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "origin_m": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "size_m": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            None,
            mutating_annotations(false),
            move |params, ctx| {
                let st = Arc::clone(&st);
                let store = store.clone();
                let params_owned = params.clone();
                Box::pin(async move {
                    let name = required_string(&params_owned, "name")?.to_owned();
                    let origin = parse_vec3(&params_owned, "origin_m", [17.75, 0.20, 3.82])?;
                    let size = parse_vec3(&params_owned, "size_m", [0.25, 5.60, 3.38])?;
                    if size.iter().any(|v| *v <= 0.0) {
                        return Err(AxpError::InvalidParams {
                            reason: "wall `size_m` dimensions must all be positive".to_owned(),
                        });
                    }

                    let mut app = st.lock().await;
                    let new_id = next_free_node_id(&app);
                    let rev_before = revision_tag_for(&app);
                    if ctx.dry_run {
                        let vol = size[0] * size[1] * size[2];
                        return InProcessOutput::json(&json!({
                            "dry_run": true,
                            "proposed_node_id": new_id.0,
                            "name": name,
                            "origin_m": origin,
                            "size_m": size,
                            "volume_m3": vol,
                            "current_revision": rev_before,
                        }));
                    }

                    let seed = format!("axp-wall-{}-{}", new_id.0, name);
                    let cmd = Command::UpsertNode {
                        node: PigNode {
                            id: new_id,
                            guid: ElementGuid::from_seed(seed.as_bytes()),
                            name: name.clone(),
                            kind: NodeKind::SolidFeature,
                            inputs: vec![NodeId(2)],
                            anchors: Vec::new(),
                            payload: NodePayload::BoxSolid { origin, size },
                            content_hash: ContentHash::ZERO,
                        },
                    };
                    let app_ref = &mut *app;
                    let group_id = app_ref
                        .diff_session
                        .stage_commands(
                            format!("Add {name}"),
                            vec![cmd],
                            &app_ref.bus,
                            Some(&app_ref.rate_book),
                            Some(&app_ref.region),
                        )
                        .map_err(|err| AxpError::JobSpawn {
                            reason: err.to_string(),
                        })?
                        .id;
                    let rev_after = revision_tag_for(&app);
                    let undo_token = format!("undo-diff-group-{group_id}");
                    sync_state_store_to(&store, &app);
                    let payload = json!({
                        "dry_run": false,
                        "staged_group_id": group_id,
                        "proposed_node_id": new_id.0,
                        "name": name,
                        "status": "Pending",
                        "revision": rev_after,
                    });
                    Ok(InProcessOutput::json(&payload)?
                        .with_revision(rev_after)
                        .with_undo_token(undo_token))
                })
            },
        );
    }

    // 10. aec.propose_resize_member
    {
        let st = Arc::clone(&state);
        let store = state_store.clone();
        builder = builder.capability_with_meta(
            "aec.propose_resize_member",
            "Stage a cross-section resize for an existing structural box solid element",
            "aec.propose_resize_member(node_id: integer, width_m: number, depth_m: number): ProposalOutcome",
            json!({
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "width_m": { "type": "number", "exclusiveMinimum": 0 },
                    "depth_m": { "type": "number", "exclusiveMinimum": 0 }
                },
                "required": ["node_id", "width_m", "depth_m"],
                "additionalProperties": false
            }),
            None,
            mutating_annotations(true),
            move |params, ctx| {
                let st = Arc::clone(&st);
                let store = store.clone();
                let params_owned = params.clone();
                Box::pin(async move {
                    let raw_id = required_u64(&params_owned, "node_id")?;
                    let width_m =
                        optional_f64(&params_owned, "width_m").ok_or_else(|| {
                            AxpError::InvalidParams {
                                reason: "missing or invalid `width_m`".to_owned(),
                            }
                        })?;
                    let depth_m =
                        optional_f64(&params_owned, "depth_m").ok_or_else(|| {
                            AxpError::InvalidParams {
                                reason: "missing or invalid `depth_m`".to_owned(),
                            }
                        })?;
                    if width_m <= 0.0 || depth_m <= 0.0 {
                        return Err(AxpError::InvalidParams {
                            reason: "`width_m` and `depth_m` must be positive".to_owned(),
                        });
                    }

                    let mut app = st.lock().await;
                    let node_id = NodeId(raw_id);
                    let existing = app
                        .bus
                        .graph()
                        .get(node_id)
                        .cloned()
                        .ok_or_else(|| AxpError::InvalidParams {
                            reason: format!("node {raw_id} not found"),
                        })?;
                    let NodePayload::BoxSolid { origin, size } = existing.payload else {
                        return Err(AxpError::InvalidParams {
                            reason: format!("node {raw_id} is not a resizable BoxSolid"),
                        });
                    };
                    let new_size = [width_m, depth_m, size[2]];
                    let rev_before = revision_tag_for(&app);
                    if ctx.dry_run {
                        return InProcessOutput::json(&json!({
                            "dry_run": true,
                            "node_id": raw_id,
                            "name": existing.name,
                            "old_size_m": size,
                            "new_size_m": new_size,
                            "current_revision": rev_before,
                        }));
                    }

                    let mut updated = existing.clone();
                    updated.payload = NodePayload::BoxSolid {
                        origin,
                        size: new_size,
                    };
                    let app_ref = &mut *app;
                    let group_id = app_ref
                        .diff_session
                        .stage_commands(
                            format!("Resize {} to {:.2}x{:.2} m", existing.name, width_m, depth_m),
                            vec![Command::UpsertNode { node: updated }],
                            &app_ref.bus,
                            Some(&app_ref.rate_book),
                            Some(&app_ref.region),
                        )
                        .map_err(|err| AxpError::JobSpawn {
                            reason: err.to_string(),
                        })?
                        .id;
                    let rev_after = revision_tag_for(&app);
                    let undo_token = format!("undo-diff-group-{group_id}");
                    sync_state_store_to(&store, &app);
                    let payload = json!({
                        "dry_run": false,
                        "staged_group_id": group_id,
                        "node_id": raw_id,
                        "new_size_m": new_size,
                        "status": "Pending",
                        "revision": rev_after,
                    });
                    Ok(InProcessOutput::json(&payload)?
                        .with_revision(rev_after)
                        .with_undo_token(undo_token))
                })
            },
        );
    }

    // 11. aec.propose_add_beam
    {
        let st = Arc::clone(&state);
        let store = state_store.clone();
        builder = builder.capability_with_meta(
            "aec.propose_add_beam",
            "Stage a proposed structural beam solid into the Spatial Diff review session",
            "aec.propose_add_beam(name: string, origin_m?: number[3], size_m?: number[3]): ProposalOutcome",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "origin_m": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "size_m": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            None,
            mutating_annotations(false),
            move |params, ctx| {
                let st = Arc::clone(&st);
                let store = store.clone();
                let params_owned = params.clone();
                Box::pin(async move {
                    let name = required_string(&params_owned, "name")?.to_owned();
                    let origin = parse_vec3(&params_owned, "origin_m", [6.0, 6.0, 3.20])?;
                    let size = parse_vec3(&params_owned, "size_m", [6.0, 0.30, 0.50])?;
                    if size.iter().any(|v| *v <= 0.0) {
                        return Err(AxpError::InvalidParams {
                            reason: "beam `size_m` dimensions must all be positive".to_owned(),
                        });
                    }

                    let mut app = st.lock().await;
                    let new_id = next_free_node_id(&app);
                    let rev_before = revision_tag_for(&app);
                    if ctx.dry_run {
                        return InProcessOutput::json(&json!({
                            "dry_run": true,
                            "proposed_node_id": new_id.0,
                            "name": name,
                            "origin_m": origin,
                            "size_m": size,
                            "current_revision": rev_before,
                        }));
                    }

                    let seed = format!("axp-beam-{}-{}", new_id.0, name);
                    let cmd = Command::UpsertNode {
                        node: PigNode {
                            id: new_id,
                            guid: ElementGuid::from_seed(seed.as_bytes()),
                            name: name.clone(),
                            kind: NodeKind::SolidFeature,
                            inputs: vec![NodeId(2)],
                            anchors: Vec::new(),
                            payload: NodePayload::BoxSolid { origin, size },
                            content_hash: ContentHash::ZERO,
                        },
                    };
                    let app_ref = &mut *app;
                    let group_id = app_ref
                        .diff_session
                        .stage_commands(
                            format!("Add Beam {name}"),
                            vec![cmd],
                            &app_ref.bus,
                            Some(&app_ref.rate_book),
                            Some(&app_ref.region),
                        )
                        .map_err(|err| AxpError::JobSpawn {
                            reason: err.to_string(),
                        })?
                        .id;
                    let rev_after = revision_tag_for(&app);
                    let undo_token = format!("undo-diff-group-{group_id}");
                    sync_state_store_to(&store, &app);
                    let payload = json!({
                        "dry_run": false,
                        "staged_group_id": group_id,
                        "proposed_node_id": new_id.0,
                        "name": name,
                        "status": "Pending",
                        "revision": rev_after,
                    });
                    Ok(InProcessOutput::json(&payload)?
                        .with_revision(rev_after)
                        .with_undo_token(undo_token))
                })
            },
        );
    }

    // 12. aec.stage_spatial_diff_commit (requires explicit approval)
    {
        let st = Arc::clone(&state);
        let store = state_store;
        builder = builder.capability_with_meta(
            "aec.stage_spatial_diff_commit",
            "Commit accepted Spatial Diff proposals into the live graph after caller approval",
            "aec.stage_spatial_diff_commit(accept_all_pending?: boolean): CommitDiffOutcome",
            json!({
                "type": "object",
                "properties": {
                    "accept_all_pending": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
            None,
            approval_mutating_annotations(),
            move |params, ctx| {
                let st = Arc::clone(&st);
                let store = store.clone();
                let accept_all_pending = params
                    .get("accept_all_pending")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                Box::pin(async move {
                    let (pending_ids, accepted_count, rev_before) = {
                        let app = st.lock().await;
                        let pending: Vec<u64> = app
                            .diff_session
                            .groups()
                            .iter()
                            .filter(|g| g.status == DiffReviewStatus::Pending)
                            .map(|g| g.id)
                            .collect();
                        let accepted = app
                            .diff_session
                            .groups()
                            .iter()
                            .filter(|g| g.status == DiffReviewStatus::Accepted)
                            .count();
                        (pending, accepted, revision_tag_for(&app))
                    };

                    if ctx.dry_run {
                        return InProcessOutput::json(&json!({
                            "dry_run": true,
                            "accepted_groups": accepted_count,
                            "pending_groups": pending_ids.len(),
                            "accept_all_pending": accept_all_pending,
                            "current_revision": rev_before,
                        }));
                    }

                    // Drop lock before awaiting caller approval.
                    let emitter = ctx.emitter.ok_or_else(|| AxpError::JobSpawn {
                        reason: "spatial diff commit requires an active approval emitter"
                            .to_owned(),
                    })?;
                    let approval = emitter
                        .request_approval(
                            "Commit Spatial Diff proposals to live PIG graph",
                            "Applies accepted Spatial Diff proposals to the transactional CommandBus.",
                            None,
                        )
                        .await?;

                    match approval.decision {
                        ApprovalDecision::Approve => {
                            let mut app = st.lock().await;
                            if accept_all_pending {
                                for gid in pending_ids {
                                    let _ = app.accept_diff_group(gid);
                                }
                            }
                            app.commit_accepted_diffs().map_err(|err| AxpError::JobSpawn {
                                reason: err.to_string(),
                            })?;
                            let commit_summary = app.status_message.clone();
                            let rev_after = revision_tag_for(&app);
                            let undo_token = format!("undo-commit-{rev_after}");
                            sync_state_store_to(&store, &app);
                            let payload = json!({
                                "approved": true,
                                "committed": true,
                                "summary": commit_summary,
                                "revision": rev_after,
                            });
                            Ok(InProcessOutput::json(&payload)?
                                .with_revision(rev_after)
                                .with_undo_token(undo_token))
                        }
                        other => InProcessOutput::json(&json!({
                            "approved": false,
                            "committed": false,
                            "decision": format!("{other:?}"),
                        })),
                    }
                })
            },
        );
    }

    // 13. aec.lookup_material (read-only, matlr 0.2.0)
    {
        builder = builder.capability_with_meta(
            "aec.lookup_material",
            "Resolve EC2/EC3 BIM grade or preset ID to density, stiffness, PBR color, and embodied carbon",
            "aec.lookup_material(grade_or_id: string, volume_m3?: number) -> MaterialCard",
            json!({
                "type": "object",
                "properties": {
                    "grade_or_id": { "type": "string", "minLength": 1 },
                    "volume_m3": { "type": "number", "exclusiveMinimum": 0.0 }
                },
                "required": ["grade_or_id"],
                "additionalProperties": false
            }),
            Some(json!({
                "type": "object",
                "properties": {
                    "material_id": { "type": "string" },
                    "display_name": { "type": "string" },
                    "density_kg_m3": { "type": "number" },
                    "mass_kg": { "type": "number" },
                    "embodied_carbon_kg_co2e": { "type": ["number", "null"] },
                    "thermal_conductivity_w_mk": { "type": ["number", "null"] },
                    "pbr_rgba": { "type": "array", "items": { "type": "number" } }
                },
                "required": ["material_id", "display_name", "density_kg_m3", "mass_kg", "pbr_rgba"]
            })),
            read_only_annotations(),
            move |params, _ctx| {
                Box::pin(async move {
                    let grade_or_id = params
                        .get("grade_or_id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| AxpError::InvalidParams {
                            reason: "grade_or_id must be a non-empty string".to_owned(),
                        })?;
                    let volume_m3 = params
                        .get("volume_m3")
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0);
                    let registry = aec_material_registry();
                    let solid =
                        resolve_aec_material(&registry, grade_or_id).ok_or_else(|| {
                            AxpError::InvalidParams {
                                reason: format!("unknown BIM material or grade '{grade_or_id}'"),
                            }
                        })?;
                    let takeoff = compute_material_takeoff(&registry, grade_or_id, volume_m3)
                        .map_err(|err| AxpError::InvalidParams {
                            reason: err.to_string(),
                        })?;
                    let rgba = material_pbr_rgba(solid);
                    InProcessOutput::json(&json!({
                        "material_id": takeoff.material_id,
                        "display_name": takeoff.display_name,
                        "volume_m3": takeoff.volume_m3,
                        "density_kg_m3": takeoff.density_kg_m3,
                        "mass_kg": takeoff.mass_kg,
                        "embodied_carbon_kg_co2e": takeoff.embodied_carbon_kg_co2e,
                        "thermal_conductivity_w_mk": takeoff.thermal_conductivity_w_mk,
                        "pbr_rgba": rgba,
                    }))
                })
            },
        );
    }

    // 14. aec.analyze_sewerage (read-only, aecr-civil 0.17 sanitary sewerage solver)
    {
        let st = state;
        builder = builder.capability_with_meta(
            "aec.analyze_sewerage",
            "Evaluate sanitary gravity sewer hydraulics, backdrops, and terminal pump station under global design codes",
            "aec.analyze_sewerage(code?: \"en_752\" | \"ten_states_us\" | \"msig_vol3\") -> SewerageAnalysis",
            json!({
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "enum": ["en_752", "ten_states_us", "msig_vol3"]
                    }
                },
                "additionalProperties": false
            }),
            Some(json!({
                "type": "object",
                "properties": {
                    "code_slug": { "type": "string" },
                    "code_name": { "type": "string" },
                    "total_pe": { "type": "number" },
                    "outfall_pwwf_ls": { "type": "number" },
                    "passes_all_checks": { "type": "boolean" },
                    "network_report": { "type": "object" },
                    "pumping_station_report": { "type": "object" }
                },
                "required": [
                    "code_slug",
                    "code_name",
                    "total_pe",
                    "outfall_pwwf_ls",
                    "passes_all_checks",
                    "network_report",
                    "pumping_station_report"
                ]
            })),
            read_only_annotations(),
            move |params, _ctx| {
                let st = Arc::clone(&st);
                let code_param = params
                    .get("code")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                Box::pin(async move {
                    let preset = match code_param {
                        Some(raw) => {
                            SewerCodePreset::parse_slug(&raw).ok_or_else(|| {
                                AxpError::InvalidParams {
                                    reason: format!(
                                        "unsupported sewerage code '{raw}'; expected en_752, ten_states_us, or msig_vol3"
                                    ),
                                }
                            })?
                        }
                        None => st.lock().await.sewer_code_preset,
                    };
                    let (network_report, pumping_station_report) =
                        analyze_meridian_sewerage(preset).map_err(|err| AxpError::JobSpawn {
                            reason: err.to_string(),
                        })?;
                    let passes_all_checks =
                        network_report.passes_all_checks && pumping_station_report.passes_all_checks;
                    InProcessOutput::json(&json!({
                        "code_slug": preset.slug(),
                        "code_name": network_report.code_name,
                        "total_pe": network_report.total_pe,
                        "outfall_pwwf_ls": network_report.outfall_pwwf_m3s * 1_000.0,
                        "passes_all_checks": passes_all_checks,
                        "network_report": network_report,
                        "pumping_station_report": pumping_station_report,
                    }))
                })
            },
        );
    }

    Ok(Arc::new(builder.build()?))
}
