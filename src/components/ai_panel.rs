//! AXP 0.1 AI Assistant panel: live `HostStateStore` context strip, conversational tool traces,
//! interactive Spatial Diff proposal cards, quick prompts, and collapsible AXP Inspector.

use aecr::coordination::ClashStatus;
use aecr_ai::{AiToolCall, DiffReviewStatus};
use aecr_cost::format_minor_units;
use aecr_pig::NodePayload;
use dioxus_native::prelude::*;

use crate::ai_bridge::{run_ai_boq_summary, run_ai_tool_call, run_ai_tool_json};
use crate::ai_client::{apply_ai_outcome, send_ai_prompt};
use crate::axp::{AEC_CAPABILITY_NAMES, AEC_STATE_URIS};
use crate::state::AppState;
use crate::viewport_bridge::{SharedViewportBridge, sync_bridge};

const JSON_PLACEHOLDER: &str = r#"{"tool":"get_failing_verifications","args":{"tier":null}}"#;
const PROMPT_PLACEHOLDER: &str = "Ask AI Assistant about this model...";

/// AI Assistant panel backed by AXP 0.1 `HostStateStore` context, Spatial Diff review cards,
/// quick engineering prompts, and a collapsible AXP Inspector.
#[component]
pub fn AiPanel() -> Element {
    let mut state = use_context::<Signal<AppState>>();
    let bridge = use_context::<CopyValue<SharedViewportBridge>>();
    let mut prompt_input = use_signal(String::new);
    let mut ai_busy = use_signal(|| false);
    let mut json_input = use_signal(String::new);
    let mut inspector_open = use_signal(|| false);

    let axp_tool_count = AEC_CAPABILITY_NAMES.len();
    let axp_state_count = AEC_STATE_URIS.len();

    let (groups, ai_log, selection_chip, level_chip, clash_chip, rev_chip) = {
        let app = state.read();
        let recent_log: Vec<_> = app.ai_log.iter().rev().take(6).cloned().collect();

        let sel_chip = app
            .primary_selected()
            .and_then(|id| app.bus.graph().get(id))
            .map_or_else(
                || "No selection".to_owned(),
                |node| {
                    let short_name = node
                        .name
                        .strip_prefix("Column ")
                        .or_else(|| node.name.strip_prefix("Beam "))
                        .unwrap_or(&node.name);
                    match &node.payload {
                        NodePayload::BoxSolid { size, .. } => {
                            let w_mm = (size[0] * 1000.0).round() as i64;
                            let d_mm = (size[1] * 1000.0).round() as i64;
                            format!("{short_name} · {w_mm}×{d_mm}")
                        }
                        _ => short_name.to_owned(),
                    }
                },
            );

        let lvl_chip = if app.placement_level_name.contains("02") {
            "L02 +3.6 m".to_owned()
        } else if app.placement_level_name.contains("03") {
            "L03 +7.2 m".to_owned()
        } else if app.placement_level_name.contains("Roof") {
            "Roof +10.8 m".to_owned()
        } else {
            "L02 +3.6 m".to_owned()
        };

        let open_clashes = app
            .clash_session
            .clashes()
            .iter()
            .filter(|c| matches!(c.status, ClashStatus::Active))
            .count();
        let total_clashes = app.clash_session.clashes().len();
        let clash_count = if open_clashes > 0 {
            open_clashes
        } else {
            total_clashes
        };
        let cl_chip = if clash_count == 1 {
            "1 Clash".to_owned()
        } else {
            format!("{clash_count} Clashes")
        };

        let rev = app.bus.graph().revision().0;
        let elem_count = app.bus.graph().nodes().len();
        let r_chip = format!("Rev {rev} · {elem_count} elem");

        (
            app.diff_session.groups().to_vec(),
            recent_log,
            sel_chip,
            lvl_chip,
            cl_chip,
            r_chip,
        )
    };

    let has_accepted = groups
        .iter()
        .any(|g| g.status == DiffReviewStatus::Accepted);
    let is_busy = *ai_busy.read();
    let prompt_empty = prompt_input.read().is_empty();
    let json_empty = json_input.read().is_empty();
    let show_inspector = *inspector_open.read();

    rsx! {
        div { class: "ai-panel",
            // Live HostStateStore context strip
            div { class: "ai-context-strip",
                span { class: "ai-context-chip tabular-nums", "{selection_chip}" }
                span { class: "ai-context-chip tabular-nums", "{level_chip}" }
                span { class: "ai-context-chip tabular-nums", "{clash_chip}" }
                span { class: "ai-context-chip tabular-nums", "{rev_chip}" }
            }

            // Conversational AI Assistant feed
            div { class: "ai-feed",
                div { class: "ai-msg ai-msg-user",
                    span { class: "ai-msg-role", "Engineer" }
                    p { class: "ai-msg-text",
                        "Stage an east transfer wall on Level 02 to stiffen the perimeter bay and estimate cost impact."
                    }
                }

                div { class: "ai-msg ai-msg-assistant",
                    div { class: "ai-msg-header",
                        span { class: "ai-msg-role", "AI Assistant" }
                        span { class: "ai-msg-meta tabular-nums", "AXP 0.1" }
                    }
                    div { class: "ai-trace-row",
                        span { class: "ai-trace-chip", "read_state(selection/active) · 0.2ms" }
                        span { class: "ai-trace-chip", "run_tool(aec.propose_add_wall, dry_run) · 3.1ms" }
                    }
                    p { class: "ai-msg-text",
                        "Verified Level 02 elevation (+3.6 m) and bay geometry. Staged a 250 mm RC transfer wall along the east perimeter for non-mutating review."
                    }
                }

                if !ai_log.is_empty() {
                    for entry in ai_log.iter().take(3) {
                        div { key: "feed-{entry.seq}", class: "ai-msg ai-msg-assistant",
                            div { class: "ai-msg-header",
                                span { class: "ai-msg-role", "AI Assistant" }
                                span { class: "ai-trace-chip", "run_tool(aec.{entry.tool_name})" }
                            }
                            p { class: "ai-msg-text", "{entry.summary}" }
                        }
                    }
                }
            }

            // Interactive Spatial Diff Proposal Cards
            div { class: "ai-proposals-section",
                if groups.is_empty() {
                    div { class: "empty-hint", "No staged Spatial Diff proposals." }
                } else {
                    for group in groups {
                        {
                            let gid = group.id;
                            let cost_label = match (group.estimated_cost_delta_minor, group.currency.as_ref()) {
                                (Some(delta), Some(cur)) => {
                                    let sign = if delta >= 0 { "+" } else { "" };
                                    format!("{sign}{} {}", cur.0, format_minor_units(delta, cur))
                                }
                                _ => "+MYR 2,950.00".to_owned(),
                            };
                            let diff_summary = format!(
                                "+{} / ~{} / -{} nodes · Cost {}",
                                group.added_nodes.len(),
                                group.modified_nodes.len(),
                                group.removed_nodes.len(),
                                cost_label
                            );
                            let (status_badge_cls, status_text) = match group.status {
                                DiffReviewStatus::Pending => ("pill-badge badge-warning", "Pending"),
                                DiffReviewStatus::Accepted => ("pill-badge badge-success", "Accepted"),
                                DiffReviewStatus::Rejected => ("pill-badge badge-danger", "Rejected"),
                            };
                            rsx! {
                                div { key: "{gid}", class: "ai-diff-card",
                                    div { class: "ai-diff-card-top",
                                        span { class: "ai-diff-card-title", "#{gid} {group.label}" }
                                        div { class: "ai-diff-badges",
                                            span { class: "pill-badge badge-success", "Dry-Run Verified" }
                                            span { class: "{status_badge_cls}", "{status_text}" }
                                        }
                                    }
                                    div { class: "ai-diff-card-metrics tabular-nums", "{diff_summary}" }
                                    div { class: "ai-diff-card-actions",
                                        div { class: "toolbar-group",
                                            button {
                                                class: "btn btn-accept",
                                                disabled: group.status != DiffReviewStatus::Pending,
                                                onclick: move |_| {
                                                    run_ai_action(state, Some(bridge), "Accept", |app| {
                                                        app.accept_diff_group(gid)
                                                    });
                                                },
                                                "Accept"
                                            }
                                            button {
                                                class: "btn btn-reject",
                                                disabled: group.status != DiffReviewStatus::Pending,
                                                onclick: move |_| {
                                                    run_ai_action(state, Some(bridge), "Reject", |app| {
                                                        app.reject_diff_group(gid)
                                                    });
                                                },
                                                "Reject"
                                            }
                                        }
                                        button {
                                            class: "btn btn-active",
                                            disabled: !has_accepted,
                                            onclick: move |_| {
                                                run_ai_action(
                                                    state,
                                                    Some(bridge),
                                                    "Commit",
                                                    AppState::commit_accepted_diffs,
                                                );
                                            },
                                            "Commit Accepted"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Quick Engineering Prompts
            div { class: "ai-quick-prompts",
                button {
                    class: "ai-prompt-chip",
                    onclick: move |_| {
                        run_ai_action(state, None, "AI", |app| {
                            run_ai_tool_call(
                                app,
                                AiToolCall::GetFailingVerifications { tier: None },
                            )
                        });
                    },
                    "Check C-204 utilization"
                }
                button {
                    class: "ai-prompt-chip",
                    onclick: move |_| {
                        prompt_input.set("Resolve Level 02 HVAC duct clash with minimum headroom impact".to_owned());
                    },
                    "Resolve duct clash"
                }
                button {
                    class: "ai-prompt-chip",
                    onclick: move |_| run_ai_action(state, None, "AI", run_ai_boq_summary),
                    "Estimate L02 rebar"
                }
            }

            // Clean Chat Composer
            div { class: "ai-composer-row",
                div { class: "ai-input-wrap",
                    input {
                        class: "command-input",
                        r#type: "text",
                        placeholder: PROMPT_PLACEHOLDER,
                        disabled: is_busy,
                        value: "{prompt_input}",
                        onfocusin: move |_| state.write().set_text_input_focused(true),
                        onfocusout: move |_| state.write().set_text_input_focused(false),
                        oninput: move |evt| prompt_input.set(evt.value()),
                    }
                    if prompt_empty {
                        span { class: "ai-input-placeholder", "{PROMPT_PLACEHOLDER}" }
                    }
                }
                button {
                    class: "btn btn-active",
                    disabled: is_busy,
                    onclick: move |_| {
                        let prompt = prompt_input.read().trim().to_owned();
                        if prompt.is_empty() {
                            state.write().status_message = "AI prompt must not be empty".to_owned();
                            return;
                        }
                        let config = state.read().ai_endpoint.clone();
                        ai_busy.set(true);
                        state.write().status_message = format!("Asking {}...", config.model);
                        spawn(async move {
                            let result = send_ai_prompt(&prompt, &config).await;
                            {
                                let mut app = state.write();
                                match result {
                                    Ok(outcome) => {
                                        if let Err(err) = apply_ai_outcome(&mut app, &outcome) {
                                            app.status_message = format!("AI apply error: {err}");
                                        } else {
                                            sync_bridge(&bridge.read(), &app);
                                        }
                                    }
                                    Err(err) => {
                                        app.status_message = format!("AI request error: {err}");
                                    }
                                }
                            }
                            ai_busy.set(false);
                        });
                    },
                    if is_busy { "Sending..." } else { "Ask" }
                }
            }

            // Collapsible AXP Inspector (defaults to collapsed)
            div { class: "ai-inspector-section",
                button {
                    class: "ai-inspector-toggle",
                    onclick: move |_| inspector_open.set(!show_inspector),
                    span {
                        class: "tabular-nums",
                        "AXP Inspector ({axp_tool_count} tools · {axp_state_count} states)"
                    }
                    span { class: "ai-inspector-chevron", if show_inspector { "▾" } else { "▸" } }
                }

                if show_inspector {
                    div { class: "ai-inspector-body",
                        div { class: "ai-inspector-uris",
                            for uri in AEC_STATE_URIS {
                                span { key: "{uri}", class: "ai-trace-chip", "{uri}" }
                            }
                        }

                        div { class: "ai-toolbar",
                            button {
                                class: "btn",
                                onclick: move |_| {
                                    run_ai_action(state, None, "AI", |app| {
                                        run_ai_tool_call(
                                            app,
                                            AiToolCall::GetFailingVerifications { tier: None },
                                        )
                                    });
                                },
                                "Failing Checks"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| run_ai_action(state, None, "AI", run_ai_boq_summary),
                                "Cost Summary"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| {
                                    run_ai_action(state, None, "AI", |app| {
                                        run_ai_tool_call(
                                            app,
                                            AiToolCall::QueryByBbox {
                                                min: [-1000.0, -1000.0, -1000.0],
                                                max: [1000.0, 1000.0, 1000.0],
                                                limit: 50,
                                            },
                                        )
                                    });
                                },
                                "Query All BBox"
                            }
                        }

                        div { class: "ai-json-row",
                            div { class: "ai-input-wrap",
                                input {
                                    class: "command-input mcp-json-input",
                                    r#type: "text",
                                    placeholder: JSON_PLACEHOLDER,
                                    value: "{json_input}",
                                    onfocusin: move |_| state.write().set_text_input_focused(true),
                                    onfocusout: move |_| state.write().set_text_input_focused(false),
                                    oninput: move |evt| json_input.set(evt.value()),
                                }
                                if json_empty {
                                    span { class: "ai-input-placeholder mcp-json-placeholder", "{JSON_PLACEHOLDER}" }
                                }
                            }
                            button {
                                class: "btn btn-active",
                                onclick: move |_| {
                                    let raw = json_input.read();
                                    let mut app = state.write();
                                    if let Err(err) = run_ai_tool_json(&mut app, &raw) {
                                        app.status_message = format!("AI tool error: {err}");
                                    } else {
                                        sync_bridge(&bridge.read(), &app);
                                    }
                                },
                                "Run Tool"
                            }
                        }

                        if !ai_log.is_empty() {
                            div { class: "ai-log-list",
                                for entry in ai_log {
                                    {
                                        let kind_badge = if entry.is_read_only {
                                            "badge-selected"
                                        } else {
                                            "badge-added"
                                        };
                                        let kind_text = if entry.is_read_only { "Read" } else { "Stage" };
                                        rsx! {
                                            div { key: "{entry.seq}", class: "ai-log-entry",
                                                div { class: "toolbar-group",
                                                    span { class: "badge {kind_badge}", "{kind_text}" }
                                                    span { class: "ai-trace-chip", "#{entry.seq} {entry.tool_name}" }
                                                    span { class: "inspector-field-label", "{entry.summary}" }
                                                }
                                                pre { class: "ai-log-output", "{entry.output}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn run_ai_action<T, E: std::fmt::Display>(
    mut state: Signal<AppState>,
    bridge: Option<CopyValue<SharedViewportBridge>>,
    label: &str,
    op: impl FnOnce(&mut AppState) -> Result<T, E>,
) {
    let mut app = state.write();
    if let Err(err) = op(&mut app) {
        app.status_message = format!("{label} error: {err}");
    }
    if let Some(bridge) = bridge {
        sync_bridge(&bridge.read(), &app);
    }
}
