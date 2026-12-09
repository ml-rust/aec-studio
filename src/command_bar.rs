//! Rhino-style deterministic command-line parser and executor for the `aec-studio` workbench.

use std::collections::BTreeMap;
use std::path::PathBuf;

use aecr_ai::AiToolCall;
use aecr_axp::{AEC_CAPABILITY_NAMES, LlmProviderPreset, validate_base_url};
use aecr_pig::{
    ActorId, NodeId, NodePayload, PbrMaterialSpec, PlaceInstanceSpec, SnapEngine, SnapMask,
    SnapQuery, copy_nodes, linear_array, measure_between, move_nodes, rotate_nodes,
};
use aecr_sync::CdeState;

use crate::ai_bridge::{list_mcp_tools, run_ai_boq_summary, run_ai_tool_call, run_ai_tool_json};
use crate::authoring::AuthoringTool;
use crate::error::AppError;
use crate::io::{
    SheetExportFormat, export_bbs_csv, export_bcf3_file, export_boq_csv, export_boq_xlsx,
    export_dossier_pdf, export_ifc_file, export_saf_file, export_selected_rebar_ifc43,
    export_sheet_file, export_sld_svg_file, import_ifc_file, open_project_store,
    publish_plan_sheet_set, save_project_store,
};
use crate::state::{AppState, CurtainWallEditAction, StudioView, WorkspaceRole};

const DEFAULT_WALL_THICKNESS_M: f64 = 0.2;
const DEFAULT_SNAP_TOLERANCE_M: f64 = 5.0;

const HELP_TEXT: &str = "Commands: help | new-blank | undo | redo | fit | section | verify | \
tool <select|wall|column|beam|door|window|measure|move> | cancel | \
role <arch|struct|civil|mep|qs|codes> | level <name> <elev_m> | \
box <name> <x,y,z> <dx,dy,dz> | cyl <name> <x,y,z> <r> <h> | \
wall <name> <x0,y0> <x1,y1> <h> [t] | delete | \
move <dx,dy,dz> | copy <dx,dy,dz> | rotate <px,py> <deg> | array <dx,dy,dz> <count> | \
pin | unpin | measure <x0,y0,z0> <x1,y1,z1> | snap <x,y,z> | \
families | place <family_id> <type_id> <x,y,z> | publish-set <dir> | \
borrow | release | promote <shared|published> [waiver] | sync-url <url> | \
branch-create <name> | branch-switch <name> | branch-merge <name> | bcf-url <url> <project_id> | \
ai-tools | mcp-tools | ai-failing | ai-boq | ai-endpoint <url> [model] | ai <json> | \
save <path> | open <path> | export-ifc <path> | export-ifc-rebar <path> | import-ifc <path> | \
export-svg <path> | export-pdf <path> | export-dxf <path> | export-boq <path> | \
export-xlsx <path> | export-dossier <path> | export-bbs <path> | export-saf <path> | \
export-sld <path> | clash-run | export-bcf <path> | \
crs <epsg> [survey_x,y,z] [true_north_deg] | cloud-deviation | scan-to-bim | \
family-studio | grade-pad <w> <l> | skylight <w> <l> | curtain-split <col> <ratio> | \
sun <day> <hour> | pbr <roughness> <metallic> | walkthrough-keyframe";

/// Parsed workbench command emitted by [`parse_command_line`].
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedCommand {
    /// Display command syntax help.
    Help,
    /// Reset the workbench to a blank metric project with `Level 01 (0.0 m)`.
    NewBlank,
    /// Undo the latest committed Command Bus transaction.
    Undo,
    /// Redo the most recently undone Command Bus transaction.
    Redo,
    /// Fit the orbit camera to active scene bounds.
    Fit,
    /// Toggle the 6-face section clipping box.
    Section,
    /// Run live Tier 2 multi-physics verification (`femr`/`electr`/`mepr`).
    Verify,
    /// Run multiphysics audit (seismic, pushover, foundations, annual energy, daylight, acoustics).
    Multiphysics,
    /// Activate an interactive viewport [`AuthoringTool`].
    Tool(AuthoringTool),
    /// Cancel the active interactive authoring tool and return to [`AuthoringTool::Select`].
    Cancel,
    /// Switch the active [`WorkspaceRole`].
    Role(WorkspaceRole),
    /// Author a new `Level` datum node.
    Level {
        /// Level display name.
        name: String,
        /// Level elevation in meters.
        elevation_m: f64,
    },
    /// Author a new `BoxSolid` node.
    Box {
        /// Solid name.
        name: String,
        /// Box origin `[x, y, z]` in meters.
        origin: [f64; 3],
        /// Box extents `[dx, dy, dz]` in meters.
        size: [f64; 3],
    },
    /// Author a new vertical `CylinderSolid` node.
    Cylinder {
        /// Solid name.
        name: String,
        /// Base center `[x, y, z]` in meters.
        origin: [f64; 3],
        /// Cylinder radius in meters.
        radius: f64,
        /// Cylinder height in meters.
        height: f64,
    },
    /// Author a new parametric wall anchored to the lowest level datum.
    Wall {
        /// Wall name / identifier.
        name: String,
        /// Centerline start `[x, y]` in meters.
        start: [f64; 2],
        /// Centerline end `[x, y]` in meters.
        end: [f64; 2],
        /// Wall height in meters.
        height_m: f64,
        /// Wall thickness in meters.
        thickness_m: f64,
    },
    /// Delete the currently selected PIG nodes.
    Delete,
    /// Translate the currently selected PIG nodes in place by `[dx, dy, dz]` meters.
    Move {
        /// Translation offset `[dx, dy, dz]` in meters.
        delta: [f64; 3],
    },
    /// Duplicate the currently selected PIG nodes translated by `[dx, dy, dz]` meters.
    Copy {
        /// Translation offset `[dx, dy, dz]` in meters.
        delta: [f64; 3],
    },
    /// Rotate the currently selected PIG nodes around 2D pivot `[px, py]` by `angle_deg` degrees.
    Rotate {
        /// Rotation pivot `[px, py]` in meters.
        pivot: [f64; 2],
        /// Counter-clockwise rotation angle in degrees.
        angle_deg: f64,
    },
    /// Create `count` linearly spaced copies of the currently selected PIG nodes.
    Array {
        /// Step offset `[dx, dy, dz]` per copy in meters.
        step: [f64; 3],
        /// Number of copies to generate.
        count: usize,
    },
    /// Pin the currently selected PIG nodes against in-place CAD modification.
    Pin,
    /// Unpin the currently selected PIG nodes to allow in-place CAD modification.
    Unpin,
    /// Measure 3D distance, horizontal span, and XY azimuth between two world points.
    Measure {
        /// Start point `[x0, y0, z0]` in meters.
        start: [f64; 3],
        /// End point `[x1, y1, z1]` in meters.
        end: [f64; 3],
    },
    /// Query the nearest CAD object snap target to `cursor`.
    Snap {
        /// Cursor query point `[x, y, z]` in meters.
        cursor: [f64; 3],
    },
    /// List registered parametric family identifiers in the starter library.
    Families,
    /// Place a parametric family instance at `origin` (using first selected wall when hosted).
    Place {
        /// Registered family identifier.
        family_id: String,
        /// Registered type identifier within `family_id`.
        type_id: String,
        /// Placement origin `[x, y, z]` in meters.
        origin: [f64; 3],
    },
    /// Publish the active plan sheet in PDF/A-2b + DXF + `transmittal.csv` into a directory.
    PublishSet(PathBuf),
    /// Acquire ISO 19650 workset borrow locks on currently selected nodes.
    Borrow,
    /// Release ISO 19650 workset borrow locks on selected nodes (or all owned locks).
    Release,
    /// Promote the ISO 19650 CDE container to `target`, optionally recording a waiver reason.
    Promote {
        /// Target ISO 19650 lifecycle state (`Shared`, `Published`, or `Archived`).
        target: CdeState,
        /// Optional signed waiver justification for `WIP -> Shared`.
        waiver: Option<String>,
    },
    /// Configure the remote `aecr-sync` HTTP synchronization server base URL.
    SyncUrl(String),
    /// Create a new named collaboration branch forked from the active branch.
    BranchCreate(String),
    /// Switch the active collaboration branch to an existing named branch.
    BranchSwitch(String),
    /// Three-way Merkle merge an existing named branch into the active branch.
    BranchMerge(String),
    /// Configure the BCF 3.0 REST server base URL and project identifier.
    BcfUrl {
        /// BCF 3.0 REST server base URL.
        url: String,
        /// BCF 3.0 project identifier.
        project_id: String,
    },
    /// List canonical Sovereign AI MCP tool names.
    AiTools,
    /// List live open-session Studio MCP tools (session controls + canonical `aecr-ai` tools).
    McpTools,
    /// Query failing verification checks through the Sovereign AI MCP router.
    AiFailing,
    /// Query the live 5D BOQ summary through the Sovereign AI bridge.
    AiBoq,
    /// Configure the Sovereign AI (`blazr` / OpenAI-compatible) endpoint URL and optional model.
    AiEndpoint {
        /// Base URL of the OpenAI-compatible API (for example, `http://127.0.0.1:8080/v1`).
        base_url: String,
        /// Optional model name override.
        model: Option<String>,
    },
    /// Execute a raw JSON-encoded [`AiToolCall`] through the Sovereign AI MCP router.
    AiJson(String),
    /// Save the active project to an `.aecr` store file.
    Save(PathBuf),
    /// Open an `.aecr` project store file, replacing the active workbench state.
    Open(PathBuf),
    /// Export the active PIG graph to an IFC4.3 STEP file.
    ExportIfc(PathBuf),
    /// Export the active member's BS 8666:2020 3D rebar cage to an IFC4.3 STEP file.
    ExportIfcRebar(PathBuf),
    /// Import an IFC4 / IFC4.3 STEP file into the active Command Bus.
    ImportIfc(PathBuf),
    /// Export a 2D plan sheet as SVG.
    ExportSvg(PathBuf),
    /// Export a 2D plan sheet as PDF/A-2b.
    ExportPdf(PathBuf),
    /// Export a 2D plan sheet as AutoCAD DXF R2000.
    ExportDxf(PathBuf),
    /// Export the live 5D Bill of Quantities as RFC 4180 CSV.
    ExportBoq(PathBuf),
    /// Export the live 5D Bill of Quantities as a multi-sheet OOXML `.xlsx` workbook.
    ExportXlsx(PathBuf),
    /// Export the engineering calculation dossier as ISO 19005-2 PDF/A-2b.
    ExportDossier(PathBuf),
    /// Export the BS 8666:2020 Bar Bending Schedule as RFC 4180 CSV.
    ExportBbs(PathBuf),
    /// Export the structural analytical model as SAF 2.x JSON.
    ExportSaf(PathBuf),
    /// Export the electrical distribution Single-Line Diagram as IEC 60617 SVG.
    ExportSld(PathBuf),
    /// Run 3D multi-discipline clash detection and revision reconciliation.
    ClashRun,
    /// Export tracked clashes as a buildingSMART BCF 3.0 `.bcfzip` archive.
    ExportBcf(PathBuf),
    /// Configure project Coordinate Reference System (EPSG), optional survey point, and true north.
    Crs {
        /// EPSG registry code (for example, `32647` or `4326`).
        epsg: u32,
        /// Optional survey point `[east, north, elev]` in meters.
        survey_point_m: [f64; 3],
        /// Optional true north clockwise rotation in degrees.
        true_north_deg: f64,
    },
    /// Run cloud-to-model deviation heatmap evaluation on active point-cloud tiles.
    CloudDeviation,
    /// Extract BIM primitives via RANSAC from active point-cloud tiles and stage into Spatial Diff.
    ScanToBim,
    /// Switch the active workspace view to the 2D Constraint Sketcher / Family Studio.
    FamilyStudio,
    /// Balance a rectangular civil grading pad (`width_m` x `length_m`) on the Meridian site TIN.
    GradePad {
        /// Grading pad width along X in meters (`> 0`).
        width_m: f64,
        /// Grading pad length along Y in meters (`> 0`).
        length_m: f64,
    },
    /// Add a validated roof skylight (`width_m` x `length_m`) centered on the Meridian main roof.
    Skylight {
        /// Skylight opening width in meters (`> 0`).
        width_m: f64,
        /// Skylight opening length in meters (`> 0`).
        length_m: f64,
    },
    /// Split vertical bay `col` of the active Meridian curtain wall at fractional `ratio`.
    CurtainSplit {
        /// Zero-based vertical bay column index.
        col: usize,
        /// Fractional split ratio in `(0.05..0.95)`.
        ratio: f64,
    },
    /// Configure astronomical sun-path shading for `day_of_year` (`1..=365`) and `local_hour` (`0..=24`).
    Sun {
        /// Day of the year (`1..=365`).
        day_of_year: u16,
        /// Local standard clock hour (`0.0..=24.0`).
        local_hour: f64,
    },
    /// Apply a per-node PBR material roughness and metallic override to the selected node.
    Pbr {
        /// Microfacet surface roughness in `[0.0, 1.0]`.
        roughness: f32,
        /// Metallic reflectance factor in `[0.0, 1.0]`.
        metallic: f32,
    },
    /// Capture the current 3D orbit camera pose as a new Catmull-Rom walkthrough keyframe.
    WalkthroughKeyframe,
}

/// Parses a single Rhino-style command bar string into a [`ParsedCommand`].
pub fn parse_command_line(input: &str) -> Result<ParsedCommand, AppError> {
    let trimmed = input.trim();
    if let Some(raw_json) = strip_raw_verb(trimmed, "ai") {
        let payload = raw_json.trim();
        if payload.is_empty() {
            return Err(AppError::InvalidInput("usage: ai <json>".to_owned()));
        }
        return Ok(ParsedCommand::AiJson(payload.to_owned()));
    }

    let tokens = tokenize(input)?;
    let Some((verb, args)) = tokens.split_first() else {
        return Err(AppError::InvalidInput(
            "empty command; type 'help' for available commands".to_owned(),
        ));
    };

    match verb.to_ascii_lowercase().as_str() {
        "help" | "?" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Help)
        }
        "new-blank" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::NewBlank)
        }
        "undo" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Undo)
        }
        "redo" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Redo)
        }
        "fit" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Fit)
        }
        "section" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Section)
        }
        "verify" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Verify)
        }
        "multiphysics" | "seismic" | "energy-annual" | "daylight" | "acoustics" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Multiphysics)
        }
        "tool" => {
            let [raw_tool] = expect_args(verb, args)?;
            let tool = AuthoringTool::parse_slug(raw_tool).ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "unknown authoring tool '{raw_tool}'; expected select|wall|column|beam|door|window|measure|move",
                ))
            })?;
            Ok(ParsedCommand::Tool(tool))
        }
        "cancel" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Cancel)
        }
        "delete" | "del" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Delete)
        }
        "move" => {
            let [raw_delta] = expect_args(verb, args)?;
            let delta = parse_tuple::<3>(raw_delta, "delta", "dx,dy,dz")?;
            Ok(ParsedCommand::Move { delta })
        }
        "copy" => {
            let [raw_delta] = expect_args(verb, args)?;
            let delta = parse_tuple::<3>(raw_delta, "delta", "dx,dy,dz")?;
            Ok(ParsedCommand::Copy { delta })
        }
        "rotate" => {
            let [raw_pivot, raw_deg] = expect_args(verb, args)?;
            let pivot = parse_tuple::<2>(raw_pivot, "pivot", "px,py")?;
            let angle_deg = parse_f64(raw_deg, "angle_deg")?;
            Ok(ParsedCommand::Rotate { pivot, angle_deg })
        }
        "array" => {
            let [raw_step, raw_count] = expect_args(verb, args)?;
            let step = parse_tuple::<3>(raw_step, "step", "dx,dy,dz")?;
            let count: usize = raw_count.parse().map_err(|_| {
                AppError::InvalidInput(format!(
                    "invalid integer value '{raw_count}' for array count"
                ))
            })?;
            Ok(ParsedCommand::Array { step, count })
        }
        "pin" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Pin)
        }
        "unpin" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Unpin)
        }
        "measure" => {
            let [raw_start, raw_end] = expect_args(verb, args)?;
            let start = parse_tuple::<3>(raw_start, "start", "x0,y0,z0")?;
            let end = parse_tuple::<3>(raw_end, "end", "x1,y1,z1")?;
            Ok(ParsedCommand::Measure { start, end })
        }
        "snap" => {
            let [raw_cursor] = expect_args(verb, args)?;
            let cursor = parse_tuple::<3>(raw_cursor, "cursor", "x,y,z")?;
            Ok(ParsedCommand::Snap { cursor })
        }
        "families" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Families)
        }
        "place" => {
            let [family_id, type_id, raw_origin] = expect_args(verb, args)?;
            let origin = parse_tuple::<3>(raw_origin, "origin", "x,y,z")?;
            Ok(ParsedCommand::Place {
                family_id: family_id.to_owned(),
                type_id: type_id.to_owned(),
                origin,
            })
        }
        "publish-set" => {
            let [dir] = expect_args(verb, args)?;
            Ok(ParsedCommand::PublishSet(PathBuf::from(dir)))
        }
        "borrow" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Borrow)
        }
        "release" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::Release)
        }
        "promote" => {
            let Some((raw_target, rest)) = args.split_first() else {
                return Err(AppError::InvalidInput(
                    "usage: promote <shared|published> [waiver]".to_owned(),
                ));
            };
            let target = match raw_target.to_ascii_lowercase().as_str() {
                "shared" => CdeState::Shared,
                "published" | "publish" => CdeState::Published,
                "archived" | "archive" => CdeState::Archived,
                _ => {
                    return Err(AppError::InvalidInput(format!(
                        "unknown CDE state '{raw_target}'; expected shared|published|archived"
                    )));
                }
            };
            let waiver = if rest.is_empty() {
                None
            } else {
                Some(rest.join(" "))
            };
            Ok(ParsedCommand::Promote { target, waiver })
        }
        "sync-url" => {
            let [url] = expect_args(verb, args)?;
            Ok(ParsedCommand::SyncUrl(url.to_owned()))
        }
        "branch-create" => {
            let [name] = expect_args(verb, args)?;
            Ok(ParsedCommand::BranchCreate(name.to_owned()))
        }
        "branch-switch" => {
            let [name] = expect_args(verb, args)?;
            Ok(ParsedCommand::BranchSwitch(name.to_owned()))
        }
        "branch-merge" => {
            let [name] = expect_args(verb, args)?;
            Ok(ParsedCommand::BranchMerge(name.to_owned()))
        }
        "bcf-url" => {
            let [url, project_id] = expect_args(verb, args)?;
            Ok(ParsedCommand::BcfUrl {
                url: url.to_owned(),
                project_id: project_id.to_owned(),
            })
        }
        "ai-tools" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::AiTools)
        }
        "mcp-tools" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::McpTools)
        }
        "ai-failing" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::AiFailing)
        }
        "ai-boq" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::AiBoq)
        }
        "ai-endpoint" => match args {
            [base_url] => Ok(ParsedCommand::AiEndpoint {
                base_url: base_url.clone(),
                model: None,
            }),
            [base_url, model] => Ok(ParsedCommand::AiEndpoint {
                base_url: base_url.clone(),
                model: Some(model.clone()),
            }),
            _ => Err(AppError::InvalidInput(
                "usage: ai-endpoint <url> [model]".to_owned(),
            )),
        },
        "role" => {
            let [raw_role] = expect_args(verb, args)?;
            let role = WorkspaceRole::parse_slug(raw_role).ok_or_else(|| {
                AppError::InvalidInput(format!(
                    "unknown workspace role '{raw_role}'; expected arch|struct|civil|mep|qs|codes",
                ))
            })?;
            Ok(ParsedCommand::Role(role))
        }
        "level" => {
            let [name, raw_elev] = expect_args(verb, args)?;
            let elevation_m = parse_f64(raw_elev, "elevation_m")?;
            Ok(ParsedCommand::Level {
                name: name.to_owned(),
                elevation_m,
            })
        }
        "box" => {
            let [name, raw_origin, raw_size] = expect_args(verb, args)?;
            let origin = parse_tuple::<3>(raw_origin, "origin", "x,y,z")?;
            let size = parse_tuple::<3>(raw_size, "size", "x,y,z")?;
            Ok(ParsedCommand::Box {
                name: name.to_owned(),
                origin,
                size,
            })
        }
        "cyl" | "cylinder" => {
            let [name, raw_origin, raw_radius, raw_height] = expect_args(verb, args)?;
            let origin = parse_tuple::<3>(raw_origin, "origin", "x,y,z")?;
            let radius = parse_f64(raw_radius, "radius")?;
            let height = parse_f64(raw_height, "height")?;
            Ok(ParsedCommand::Cylinder {
                name: name.to_owned(),
                origin,
                radius,
                height,
            })
        }
        "wall" => {
            let (name, raw_start, raw_end, raw_height, raw_thickness) = match args {
                [name, start, end, height] => (name, start, end, height, None),
                [name, start, end, height, thickness] => {
                    (name, start, end, height, Some(thickness.as_str()))
                }
                _ => {
                    return Err(AppError::InvalidInput(
                        "usage: wall <name> <x0>,<y0> <x1>,<y1> <height_m> [thickness_m]"
                            .to_owned(),
                    ));
                }
            };
            let start = parse_tuple::<2>(raw_start, "start", "x,y")?;
            let end = parse_tuple::<2>(raw_end, "end", "x,y")?;
            let height_m = parse_f64(raw_height, "height_m")?;
            let thickness_m = match raw_thickness {
                Some(raw) => parse_f64(raw, "thickness_m")?,
                None => DEFAULT_WALL_THICKNESS_M,
            };
            Ok(ParsedCommand::Wall {
                name: name.to_owned(),
                start,
                end,
                height_m,
                thickness_m,
            })
        }
        "save" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::Save(PathBuf::from(path)))
        }
        "open" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::Open(PathBuf::from(path)))
        }
        "export-ifc" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportIfc(PathBuf::from(path)))
        }
        "export-ifc-rebar" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportIfcRebar(PathBuf::from(path)))
        }
        "import-ifc" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ImportIfc(PathBuf::from(path)))
        }
        "export-svg" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportSvg(PathBuf::from(path)))
        }
        "export-pdf" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportPdf(PathBuf::from(path)))
        }
        "export-dxf" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportDxf(PathBuf::from(path)))
        }
        "export-boq" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportBoq(PathBuf::from(path)))
        }
        "export-xlsx" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportXlsx(PathBuf::from(path)))
        }
        "export-dossier" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportDossier(PathBuf::from(path)))
        }
        "export-bbs" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportBbs(PathBuf::from(path)))
        }
        "export-saf" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportSaf(PathBuf::from(path)))
        }
        "export-sld" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportSld(PathBuf::from(path)))
        }
        "clash-run" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::ClashRun)
        }
        "export-bcf" => {
            let [path] = expect_args(verb, args)?;
            Ok(ParsedCommand::ExportBcf(PathBuf::from(path)))
        }
        "crs" => {
            let (raw_epsg, survey_point_m, true_north_deg) = match args {
                [epsg] => (epsg.as_str(), [0.0; 3], 0.0),
                [epsg, raw_survey] => (
                    epsg.as_str(),
                    parse_tuple::<3>(raw_survey, "survey_point_m", "x,y,z")?,
                    0.0,
                ),
                [epsg, raw_survey, raw_north] => (
                    epsg.as_str(),
                    parse_tuple::<3>(raw_survey, "survey_point_m", "x,y,z")?,
                    parse_f64(raw_north, "true_north_deg")?,
                ),
                _ => {
                    return Err(AppError::InvalidInput(
                        "usage: crs <epsg> [survey_x,y,z] [true_north_deg]".to_owned(),
                    ));
                }
            };
            let epsg: u32 = raw_epsg.parse().map_err(|_| {
                AppError::InvalidInput(format!("invalid EPSG integer code '{raw_epsg}'"))
            })?;
            Ok(ParsedCommand::Crs {
                epsg,
                survey_point_m,
                true_north_deg,
            })
        }
        "cloud-deviation" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::CloudDeviation)
        }
        "scan-to-bim" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::ScanToBim)
        }
        "family-studio" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::FamilyStudio)
        }
        "grade-pad" => {
            let [raw_w, raw_l] = expect_args(verb, args)?;
            let width_m = parse_f64(raw_w, "width_m")?;
            let length_m = parse_f64(raw_l, "length_m")?;
            Ok(ParsedCommand::GradePad { width_m, length_m })
        }
        "skylight" => {
            let [raw_w, raw_l] = expect_args(verb, args)?;
            let width_m = parse_f64(raw_w, "width_m")?;
            let length_m = parse_f64(raw_l, "length_m")?;
            Ok(ParsedCommand::Skylight { width_m, length_m })
        }
        "curtain-split" => {
            let [raw_col, raw_ratio] = expect_args(verb, args)?;
            let col: usize = raw_col.parse().map_err(|_| {
                AppError::InvalidInput(format!(
                    "invalid column index '{raw_col}' for curtain-split"
                ))
            })?;
            let ratio = parse_f64(raw_ratio, "ratio")?;
            Ok(ParsedCommand::CurtainSplit { col, ratio })
        }
        "sun" => {
            let [raw_day, raw_hour] = expect_args(verb, args)?;
            let day_of_year: u16 = raw_day.parse().map_err(|_| {
                AppError::InvalidInput(format!("invalid day_of_year '{raw_day}' for sun"))
            })?;
            let local_hour = parse_f64(raw_hour, "local_hour")?;
            Ok(ParsedCommand::Sun {
                day_of_year,
                local_hour,
            })
        }
        "pbr" => {
            let [raw_rough, raw_metal] = expect_args(verb, args)?;
            let roughness = parse_f64(raw_rough, "roughness")? as f32;
            let metallic = parse_f64(raw_metal, "metallic")? as f32;
            Ok(ParsedCommand::Pbr {
                roughness,
                metallic,
            })
        }
        "walkthrough-keyframe" => {
            expect_args::<0>(verb, args)?;
            Ok(ParsedCommand::WalkthroughKeyframe)
        }
        other => Err(AppError::InvalidInput(format!(
            "unknown command '{other}'; type 'help' for available commands"
        ))),
    }
}

/// Parses and executes a command bar line against `state`, returning a concise status response.
pub fn execute_command_line(state: &mut AppState, input: &str) -> Result<String, AppError> {
    let cmd = parse_command_line(input)?;
    let msg = match cmd {
        ParsedCommand::Help => HELP_TEXT.to_owned(),
        ParsedCommand::NewBlank => {
            *state = AppState::new_blank_project()?;
            state.status_message.clone()
        }
        ParsedCommand::Undo => {
            state.undo()?;
            state.status_message.clone()
        }
        ParsedCommand::Redo => {
            state.redo()?;
            state.status_message.clone()
        }
        ParsedCommand::Fit => {
            state.fit_view()?;
            state.status_message.clone()
        }
        ParsedCommand::Section => {
            state.toggle_section_box();
            state.status_message.clone()
        }
        ParsedCommand::Verify => {
            let _ = state.run_tier2_verification()?;
            state.status_message.clone()
        }
        ParsedCommand::Multiphysics => {
            let report = state.run_multiphysics_audit()?;
            report.summary_line()
        }
        ParsedCommand::Tool(tool) => {
            state.set_authoring_tool(tool);
            state.status_message.clone()
        }
        ParsedCommand::Cancel => {
            state.cancel_authoring_tool();
            state.status_message.clone()
        }
        ParsedCommand::Role(role) => {
            state.set_workspace_role(role);
            state.status_message.clone()
        }
        ParsedCommand::Level { name, elevation_m } => {
            let id = state.create_level(&name, elevation_m)?;
            format!(
                "Created level '{name}' at {elevation_m:.2} m (#{})",
                id.get()
            )
        }
        ParsedCommand::Box { name, origin, size } => {
            let id = state.create_box_solid(&name, origin, size)?;
            format!("Created box '{name}' (#{})", id.get())
        }
        ParsedCommand::Cylinder {
            name,
            origin,
            radius,
            height,
        } => {
            let id = state.create_cylinder_solid(&name, origin, radius, height)?;
            format!("Created cylinder '{name}' (#{})", id.get())
        }
        ParsedCommand::Wall {
            name,
            start,
            end,
            height_m,
            thickness_m,
        } => {
            let id = state.create_wall(&name, start, end, height_m, thickness_m)?;
            format!("Created wall '{name}' (#{})", id.get())
        }
        ParsedCommand::Delete => {
            let count = state.delete_selected()?;
            format!("Deleted {count} element(s)")
        }
        ParsedCommand::Move { delta } => {
            let nodes = selected_nodes_or_err(state)?;
            let ts = state.alloc_timestamp();
            let record = move_nodes(
                &mut state.bus,
                &state.pin_registry,
                &nodes,
                delta,
                ActorId::new("author"),
                ts,
            )?;
            let msg = format!(
                "Moved {} node(s) by ({:.2}, {:.2}, {:.2}) m",
                nodes.len(),
                delta[0],
                delta[1],
                delta[2]
            );
            state.finish_external_mutation(&record.affected_nodes, msg.clone())?;
            msg
        }
        ParsedCommand::Copy { delta } => {
            let nodes = selected_nodes_or_err(state)?;
            let ts = state.alloc_timestamp();
            let (record, created) =
                copy_nodes(&mut state.bus, &nodes, delta, ActorId::new("author"), ts)?;
            let msg = format!(
                "Copied {} node(s) by ({:.2}, {:.2}, {:.2}) m",
                created.len(),
                delta[0],
                delta[1],
                delta[2]
            );
            state.finish_external_mutation(&record.affected_nodes, msg.clone())?;
            msg
        }
        ParsedCommand::Rotate { pivot, angle_deg } => {
            let nodes = selected_nodes_or_err(state)?;
            let ts = state.alloc_timestamp();
            let record = rotate_nodes(
                &mut state.bus,
                &state.pin_registry,
                &nodes,
                pivot,
                angle_deg.to_radians(),
                ActorId::new("author"),
                ts,
            )?;
            let msg = format!(
                "Rotated {} node(s) by {angle_deg:.2} deg around ({:.2}, {:.2})",
                nodes.len(),
                pivot[0],
                pivot[1]
            );
            state.finish_external_mutation(&record.affected_nodes, msg.clone())?;
            msg
        }
        ParsedCommand::Array { step, count } => {
            let nodes = selected_nodes_or_err(state)?;
            let ts = state.alloc_timestamp();
            let (record, created) = linear_array(
                &mut state.bus,
                &nodes,
                step,
                count,
                ActorId::new("author"),
                ts,
            )?;
            let msg = format!(
                "Arrayed {} node(s) x{count} ({} created)",
                nodes.len(),
                created.len()
            );
            state.finish_external_mutation(&record.affected_nodes, msg.clone())?;
            msg
        }
        ParsedCommand::Pin => {
            let nodes = selected_nodes_or_err(state)?;
            let mut newly_pinned = 0_usize;
            for id in &nodes {
                if state.pin_registry.pin(*id) {
                    newly_pinned += 1;
                }
            }
            format!(
                "Pinned {newly_pinned} node(s) ({} total pinned)",
                state.pin_registry.pinned_nodes().len()
            )
        }
        ParsedCommand::Unpin => {
            let nodes = selected_nodes_or_err(state)?;
            let mut unpinned = 0_usize;
            for id in &nodes {
                if state.pin_registry.unpin(*id) {
                    unpinned += 1;
                }
            }
            format!(
                "Unpinned {unpinned} node(s) ({} remaining pinned)",
                state.pin_registry.pinned_nodes().len()
            )
        }
        ParsedCommand::Measure { start, end } => {
            let res = measure_between(start, end)?;
            format!(
                "Distance: {:.3} m (horizontal {:.3} m, angle {:.2} deg)",
                res.distance_m, res.horizontal_m, res.angle_xy_deg
            )
        }
        ParsedCommand::Snap { cursor } => {
            let query = SnapQuery {
                cursor,
                tolerance_m: DEFAULT_SNAP_TOLERANCE_M,
                mask: SnapMask::all(),
            };
            match SnapEngine::find_nearest(state.bus.graph(), &query) {
                Some(hit) => format!(
                    "Snap {:?} at ({:.3}, {:.3}, {:.3}) m (dist {:.4} m)",
                    hit.kind, hit.point[0], hit.point[1], hit.point[2], hit.distance_m
                ),
                None => format!("No snap target within {DEFAULT_SNAP_TOLERANCE_M:.2} m"),
            }
        }
        ParsedCommand::Families => {
            let ids: Vec<&str> = state
                .family_catalog
                .families()
                .keys()
                .map(String::as_str)
                .collect();
            format!("Families ({}): {}", ids.len(), ids.join(", "))
        }
        ParsedCommand::Place {
            family_id,
            type_id,
            origin,
        } => {
            let is_hosted = state
                .family_catalog
                .family(&family_id)
                .is_some_and(|def| def.hosted);
            let host_node_id = if is_hosted {
                find_selected_wall_host(state)
            } else {
                None
            };
            let ts = state.alloc_timestamp();
            let spec = PlaceInstanceSpec {
                node_id: None,
                name: None,
                family_id: family_id.clone(),
                type_id: type_id.clone(),
                host_node_id,
                level_id: None,
                origin,
                rotation_rad: 0.0,
                flipped: false,
                instance_overrides: BTreeMap::new(),
                phase: None,
                adaptive_points: Vec::new(),
            };
            let (record, instance) = state.family_catalog.place_instance(
                &mut state.bus,
                spec,
                ActorId::new("author"),
                ts,
            )?;
            let msg = format!(
                "Placed {family_id}:{type_id} (#{}) at ({:.2}, {:.2}, {:.2}) m",
                instance.node_id.get(),
                origin[0],
                origin[1],
                origin[2]
            );
            state.finish_external_mutation(&record.affected_nodes, msg.clone())?;
            msg
        }
        ParsedCommand::PublishSet(dir) => {
            let report = publish_plan_sheet_set(state, &dir)?;
            format!(
                "Published {} artifact(s) + transmittal.csv to {}",
                report.items.len(),
                dir.display()
            )
        }
        ParsedCommand::Borrow => {
            let count = state.borrow_selected()?;
            format!("Borrowed {count} node(s)")
        }
        ParsedCommand::Release => {
            let count = state.release_selected()?;
            format!("Released {count} workset lock(s)")
        }
        ParsedCommand::Promote { target, waiver } => {
            let next = state.promote_cde(target, waiver)?;
            format!("Promoted CDE container to {next}")
        }
        ParsedCommand::SyncUrl(url) => {
            let normalized = state.cde.set_sync_url(&url)?;
            format!("Sync server URL: {normalized}")
        }
        ParsedCommand::BranchCreate(name) => state.create_named_branch(&name)?,
        ParsedCommand::BranchSwitch(name) => state.switch_branch(&name)?,
        ParsedCommand::BranchMerge(name) => state.merge_branch_three_way(&name)?,
        ParsedCommand::BcfUrl { url, project_id } => {
            state.configure_bcf_server(&url, &project_id)?
        }
        ParsedCommand::AiTools => {
            let tools = list_mcp_tools();
            format!("MCP tools ({}): {}", tools.len(), tools.join(", "))
        }
        ParsedCommand::McpTools => {
            format!(
                "AXP capabilities ({}): {}",
                AEC_CAPABILITY_NAMES.len(),
                AEC_CAPABILITY_NAMES.join(", ")
            )
        }
        ParsedCommand::AiFailing => {
            run_ai_tool_call(state, AiToolCall::GetFailingVerifications { tier: None })?
        }
        ParsedCommand::AiBoq => run_ai_boq_summary(state)?,
        ParsedCommand::AiEndpoint { base_url, model } => {
            let trimmed_url = base_url.trim();
            let validated = validate_base_url(trimmed_url)?;
            let normalized_url = validated.as_str().trim_end_matches('/').to_owned();
            let trimmed_model = match model.as_deref() {
                Some(m) => {
                    let trimmed = m.trim();
                    if trimmed.is_empty() {
                        return Err(AppError::InvalidInput(
                            "ai-endpoint model must not be empty".to_owned(),
                        ));
                    }
                    Some(trimmed)
                }
                None => None,
            };
            state.llm_config.preset = LlmProviderPreset::detect_from_url(&normalized_url);
            state.llm_config.base_url = normalized_url;
            if let Some(trimmed) = trimmed_model {
                state.llm_config.model = trimmed.to_owned();
            }
            format!(
                "AI endpoint: {} (model: {})",
                state.llm_config.base_url, state.llm_config.model
            )
        }
        ParsedCommand::AiJson(raw_json) => run_ai_tool_json(state, &raw_json)?,
        ParsedCommand::Save(path) => {
            save_project_store(state, &path)?;
            state.mark_project_saved(path.clone());
            format!("Saved project store to {}", path.display())
        }
        ParsedCommand::Open(path) => {
            let loaded = open_project_store(&path)?;
            *state = loaded;
            format!("Opened project store from {}", path.display())
        }
        ParsedCommand::ExportIfc(path) => {
            let bytes = export_ifc_file(state, &path)?;
            format!("Exported IFC ({bytes} bytes) to {}", path.display())
        }
        ParsedCommand::ExportIfcRebar(path) => {
            let bytes = export_selected_rebar_ifc43(state, &path)?;
            format!(
                "Exported IFC4.3 rebar cage ({bytes} bytes) to {}",
                path.display()
            )
        }
        ParsedCommand::ImportIfc(path) => {
            let report = import_ifc_file(state, &path)?;
            let total = report.storeys
                + report.spaces
                + report.walls
                + report.openings
                + report.doors
                + report.windows
                + report.slabs
                + report.stairs
                + report.roofs
                + report.beams
                + report.columns
                + report.alignments
                + report.terrains
                + report.generic_solids;
            format!("Imported IFC ({total} element(s)) from {}", path.display())
        }
        ParsedCommand::ExportSvg(path) => {
            let bytes = export_sheet_file(state, &path, SheetExportFormat::Svg)?;
            format!("Exported SVG sheet ({bytes} bytes) to {}", path.display())
        }
        ParsedCommand::ExportPdf(path) => {
            let bytes = export_sheet_file(state, &path, SheetExportFormat::PdfA2b)?;
            format!(
                "Exported PDF/A-2b sheet ({bytes} bytes) to {}",
                path.display()
            )
        }
        ParsedCommand::ExportDxf(path) => {
            let bytes = export_sheet_file(state, &path, SheetExportFormat::DxfR2000)?;
            format!(
                "Exported DXF R2000 sheet ({bytes} bytes) to {}",
                path.display()
            )
        }
        ParsedCommand::ExportBoq(path) => {
            let bytes = export_boq_csv(state, &path)?;
            format!("Exported BOQ CSV ({bytes} bytes) to {}", path.display())
        }
        ParsedCommand::ExportXlsx(path) => {
            let bytes = export_boq_xlsx(state, &path)?;
            format!("Exported BOQ XLSX ({bytes} bytes) to {}", path.display())
        }
        ParsedCommand::ExportDossier(path) => {
            let bytes = export_dossier_pdf(state, &path)?;
            format!(
                "Exported engineering dossier PDF/A-2b ({bytes} bytes) to {}",
                path.display()
            )
        }
        ParsedCommand::ExportBbs(path) => {
            let bytes = export_bbs_csv(state, &path)?;
            format!(
                "Exported BS 8666:2020 BBS CSV ({bytes} bytes) to {}",
                path.display()
            )
        }
        ParsedCommand::ExportSaf(path) => {
            let bytes = export_saf_file(state, &path)?;
            format!("Exported SAF JSON ({bytes} bytes) to {}", path.display())
        }
        ParsedCommand::ExportSld(path) => {
            let bytes = export_sld_svg_file(state, &path)?;
            format!(
                "Exported IEC 60617 SLD SVG ({bytes} bytes) to {}",
                path.display()
            )
        }
        ParsedCommand::ClashRun => {
            let _ = state.run_clash_detection();
            state.status_message.clone()
        }
        ParsedCommand::ExportBcf(path) => {
            let bytes = export_bcf3_file(state, &path)?;
            format!(
                "Exported BCF 3.0 archive ({bytes} bytes) to {}",
                path.display()
            )
        }
        ParsedCommand::Crs {
            epsg,
            survey_point_m,
            true_north_deg,
        } => state.set_project_crs(epsg, survey_point_m, true_north_deg)?,
        ParsedCommand::CloudDeviation => state.run_point_cloud_deviation_heatmap()?,
        ParsedCommand::ScanToBim => state.run_scan_to_bim_extract()?,
        ParsedCommand::FamilyStudio => {
            state.set_studio_view(StudioView::FamilyStudio);
            state.status_message.clone()
        }
        ParsedCommand::GradePad { width_m, length_m } => {
            state.balance_civil_grading_pad(width_m, length_m)?
        }
        ParsedCommand::Skylight { width_m, length_m } => {
            state.add_roof_skylight([9.0, 6.0], width_m, length_m)?
        }
        ParsedCommand::CurtainSplit { col, ratio } => {
            state.edit_curtain_wall_demo(CurtainWallEditAction::SplitVertical {
                col_idx: col,
                ratio,
            })?
        }
        ParsedCommand::Sun {
            day_of_year,
            local_hour,
        } => state.set_sun_path(
            state.sun_path.latitude_deg,
            state.sun_path.longitude_deg,
            day_of_year,
            local_hour,
        )?,
        ParsedCommand::Pbr {
            roughness,
            metallic,
        } => {
            let node_id = state
                .selected_ids
                .last()
                .copied()
                .or_else(|| state.selected.iter().next().copied())
                .ok_or(AppError::NoSelection)?;
            let existing = state
                .bus
                .graph()
                .bim_context()
                .material_overrides
                .get(&node_id)
                .cloned()
                .unwrap_or_default();
            let spec = PbrMaterialSpec {
                roughness,
                metallic,
                ..existing
            };
            state.set_node_pbr_material(node_id, Some(spec))?
        }
        ParsedCommand::WalkthroughKeyframe => state.capture_walkthrough_keyframe()?,
    };
    state.status_message = msg.clone();
    Ok(msg)
}

fn selected_nodes_or_err(state: &AppState) -> Result<Vec<NodeId>, AppError> {
    if state.selected.is_empty() {
        return Err(AppError::NoSelection);
    }
    Ok(state.selected.iter().copied().collect())
}

fn find_selected_wall_host(state: &AppState) -> Option<NodeId> {
    state
        .selected
        .iter()
        .copied()
        .find(|&id| {
            state.bus.graph().get(id).is_some_and(|node| {
                node.name.to_ascii_lowercase().contains("wall")
                    || matches!(
                        &node.payload,
                        NodePayload::CustomJson(val)
                            if val
                                .get("kind")
                                .or_else(|| val.get("category"))
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|tag| tag.to_ascii_lowercase().contains("wall"))
                    )
            })
        })
        .or_else(|| state.primary_selected())
}

fn strip_raw_verb<'a>(trimmed: &'a str, verb: &str) -> Option<&'a str> {
    let prefix = trimmed.get(..verb.len())?;
    if !prefix.eq_ignore_ascii_case(verb) {
        return None;
    }
    let rest = trimmed.get(verb.len()..)?;
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        Some(rest)
    } else {
        None
    }
}

fn tokenize(input: &str) -> Result<Vec<String>, AppError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }

    if in_quotes {
        return Err(AppError::InvalidInput(
            "unterminated double quote in command".to_owned(),
        ));
    }
    if has_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn expect_args<'a, const N: usize>(
    verb: &str,
    args: &'a [String],
) -> Result<[&'a str; N], AppError> {
    if args.len() != N {
        return Err(AppError::InvalidInput(format!(
            "command '{verb}' expects {N} argument(s), got {}",
            args.len()
        )));
    }
    let mut out = [""; N];
    for (slot, arg) in out.iter_mut().zip(args) {
        *slot = arg.as_str();
    }
    Ok(out)
}

fn parse_f64(raw: &str, label: &str) -> Result<f64, AppError> {
    let val: f64 = raw.parse().map_err(|_| {
        AppError::InvalidInput(format!("invalid numeric value '{raw}' for {label}"))
    })?;
    if !val.is_finite() {
        return Err(AppError::InvalidInput(format!(
            "non-finite value '{raw}' for {label}"
        )));
    }
    Ok(val)
}

fn parse_tuple<const N: usize>(
    raw: &str,
    label: &str,
    expected_fmt: &str,
) -> Result<[f64; N], AppError> {
    let mut raw_parts = [""; N];
    let mut iter = raw.split(',');
    for slot in &mut raw_parts {
        let Some(part) = iter.next() else {
            return Err(AppError::InvalidInput(format!(
                "expected '{expected_fmt}' tuple for {label}, got '{raw}'"
            )));
        };
        *slot = part;
    }
    if iter.next().is_some() {
        return Err(AppError::InvalidInput(format!(
            "expected '{expected_fmt}' tuple for {label}, got '{raw}'"
        )));
    }
    let mut out = [0.0; N];
    for (slot, part) in out.iter_mut().zip(raw_parts) {
        *slot = parse_f64(part, label)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{ParsedCommand, execute_command_line, parse_command_line};
    use crate::error::AppError;
    use crate::state::{AppState, DockTab, WorkspaceRole};

    static NEXT_CMD_TMP: AtomicU64 = AtomicU64::new(1);

    fn temp_path(stem: &str, ext: &str) -> PathBuf {
        let id = NEXT_CMD_TMP.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        std::env::temp_dir().join(format!("aecr_app_cmd_{pid}_{id}_{stem}.{ext}"))
    }

    #[test]
    fn parses_all_command_variants_including_quoted_names() -> Result<(), AppError> {
        assert_eq!(parse_command_line("help")?, ParsedCommand::Help);
        assert_eq!(parse_command_line("undo")?, ParsedCommand::Undo);
        assert_eq!(parse_command_line("redo")?, ParsedCommand::Redo);
        assert_eq!(parse_command_line("fit")?, ParsedCommand::Fit);
        assert_eq!(parse_command_line("section")?, ParsedCommand::Section);
        assert_eq!(parse_command_line("verify")?, ParsedCommand::Verify);
        assert_eq!(parse_command_line("delete")?, ParsedCommand::Delete);
        assert_eq!(
            parse_command_line("role qs")?,
            ParsedCommand::Role(WorkspaceRole::CostQs)
        );
        assert_eq!(
            parse_command_line("level \"Level 02\" 3.5")?,
            ParsedCommand::Level {
                name: "Level 02".to_owned(),
                elevation_m: 3.5,
            }
        );
        assert_eq!(
            parse_command_line("box Pad 1,2,0 3,4,0.5")?,
            ParsedCommand::Box {
                name: "Pad".to_owned(),
                origin: [1.0, 2.0, 0.0],
                size: [3.0, 4.0, 0.5],
            }
        );
        assert_eq!(
            parse_command_line("cyl Pier 2,2,0 0.4 3.0")?,
            ParsedCommand::Cylinder {
                name: "Pier".to_owned(),
                origin: [2.0, 2.0, 0.0],
                radius: 0.4,
                height: 3.0,
            }
        );
        assert_eq!(
            parse_command_line("wall W1 0,0 5,0 3.0")?,
            ParsedCommand::Wall {
                name: "W1".to_owned(),
                start: [0.0, 0.0],
                end: [5.0, 0.0],
                height_m: 3.0,
                thickness_m: 0.2,
            }
        );
        assert_eq!(
            parse_command_line("wall W2 0,0 5,0 3.0 0.35")?,
            ParsedCommand::Wall {
                name: "W2".to_owned(),
                start: [0.0, 0.0],
                end: [5.0, 0.0],
                height_m: 3.0,
                thickness_m: 0.35,
            }
        );
        assert_eq!(
            parse_command_line("export-sld pavilion.svg")?,
            ParsedCommand::ExportSld(PathBuf::from("pavilion.svg"))
        );
        assert_eq!(parse_command_line("clash-run")?, ParsedCommand::ClashRun);
        assert_eq!(parse_command_line("mcp-tools")?, ParsedCommand::McpTools);
        assert_eq!(
            parse_command_line("export-bcf issues.bcfzip")?,
            ParsedCommand::ExportBcf(PathBuf::from("issues.bcfzip"))
        );
        assert!(parse_command_line("unknown-verb").is_err());
        assert!(parse_command_line("level \"unterminated").is_err());
        Ok(())
    }

    #[test]
    fn executes_authoring_role_verify_delete_and_file_commands() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let base_count = state.bus.graph().nodes().len();

        let help_msg = execute_command_line(&mut state, "help")?;
        assert!(help_msg.contains("export-boq"));
        assert!(help_msg.contains("export-bbs"));
        assert!(help_msg.contains("export-saf"));
        assert!(help_msg.contains("export-sld"));

        let _ = execute_command_line(&mut state, "role qs")?;
        assert_eq!(state.workspace_role, WorkspaceRole::CostQs);
        assert_eq!(state.active_dock_tab, DockTab::CostBoq);

        let _ = execute_command_line(&mut state, "level \"Level 02\" 3.6")?;
        let _ = execute_command_line(&mut state, "box Footing 0,0,-0.5 2,2,0.5")?;
        let _ = execute_command_line(&mut state, "cyl Column2 4,4,0 0.25 3.2")?;
        let _ = execute_command_line(&mut state, "wall \"Partition A\" 1,3 7,3 3.0 0.2")?;
        assert_eq!(state.bus.graph().nodes().len(), base_count + 4);

        // Delete removes the currently selected element (Partition A), then undo restores it.
        let _ = execute_command_line(&mut state, "delete")?;
        assert_eq!(state.bus.graph().nodes().len(), base_count + 3);
        let _ = execute_command_line(&mut state, "undo")?;
        assert_eq!(state.bus.graph().nodes().len(), base_count + 4);
        let _ = execute_command_line(&mut state, "redo")?;
        assert_eq!(state.bus.graph().nodes().len(), base_count + 3);

        let _ = execute_command_line(&mut state, "section")?;
        assert!(state.section_enabled);
        let _ = execute_command_line(&mut state, "fit")?;
        let verify_msg = execute_command_line(&mut state, "verify")?;
        assert!(verify_msg.contains("Tier 2 physics"));

        // Save, open, export-ifc, export-svg, export-pdf, export-dxf, export-boq via command bar.
        let store_path = temp_path("cmd_proj", "aecr");
        let ifc_path = temp_path("cmd_out", "ifc");
        let ifc_rebar_path = temp_path("cmd_rebar_out", "ifc");
        let svg_path = temp_path("cmd_out", "svg");
        let pdf_path = temp_path("cmd_out", "pdf");
        let dxf_path = temp_path("cmd_out", "dxf");
        let boq_path = temp_path("cmd_out", "csv");
        let xlsx_path = temp_path("cmd_out", "xlsx");
        let dossier_path = temp_path("cmd_out", "pdf");
        let bbs_path = temp_path("cmd_out", "bbs.csv");
        let saf_path = temp_path("cmd_out", "saf.json");
        let sld_path = temp_path("cmd_out", "sld.svg");
        let bcf_path = temp_path("cmd_out", "bcfzip");

        let _ = execute_command_line(&mut state, &format!("save \"{}\"", store_path.display()))?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-ifc \"{}\"", ifc_path.display()),
        )?;
        let rebar_msg = execute_command_line(
            &mut state,
            &format!("export-ifc-rebar \"{}\"", ifc_rebar_path.display()),
        )?;
        assert!(rebar_msg.contains("IFC4.3 rebar cage"));
        let rebar_ifc = std::fs::read_to_string(&ifc_rebar_path)?;
        assert!(rebar_ifc.contains("IFCREINFORCINGBAR("));
        let _ = execute_command_line(
            &mut state,
            &format!("export-svg \"{}\"", svg_path.display()),
        )?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-pdf \"{}\"", pdf_path.display()),
        )?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-dxf \"{}\"", dxf_path.display()),
        )?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-boq \"{}\"", boq_path.display()),
        )?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-xlsx \"{}\"", xlsx_path.display()),
        )?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-dossier \"{}\"", dossier_path.display()),
        )?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-bbs \"{}\"", bbs_path.display()),
        )?;
        let _ = execute_command_line(
            &mut state,
            &format!("export-saf \"{}\"", saf_path.display()),
        )?;
        let sld_msg = execute_command_line(
            &mut state,
            &format!("export-sld \"{}\"", sld_path.display()),
        )?;
        assert!(sld_msg.contains("IEC 60617 SLD SVG"));

        let clash_msg = execute_command_line(&mut state, "clash-run")?;
        assert!(clash_msg.contains("Clash check rev"));

        let bcf_msg = execute_command_line(
            &mut state,
            &format!("export-bcf \"{}\"", bcf_path.display()),
        )?;
        assert!(bcf_msg.contains("BCF 3.0 archive"));
        let bcf_bytes = std::fs::read(&bcf_path)?;
        assert!(bcf_bytes.starts_with(b"PK\x03\x04"));

        let saved_hash = state.bus.graph().root_hash();
        let _ = execute_command_line(&mut state, &format!("open \"{}\"", store_path.display()))?;
        assert_eq!(state.bus.graph().root_hash(), saved_hash);

        let _ = execute_command_line(
            &mut state,
            &format!("import-ifc \"{}\"", ifc_path.display()),
        )?;
        assert!(state.bus.graph().nodes().len() > base_count + 3);

        for p in [
            store_path,
            ifc_path,
            ifc_rebar_path,
            svg_path,
            pdf_path,
            dxf_path,
            boq_path,
            xlsx_path,
            dossier_path,
            bbs_path,
            saf_path,
            sld_path,
            bcf_path,
        ] {
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    }

    #[test]
    fn executes_cde_workset_promotion_and_ai_commands() -> Result<(), AppError> {
        use aecr_pig::NodeId;
        use aecr_sync::CdeState;

        let mut state = AppState::with_demo_scene()?;
        state.select_node(Some(NodeId(10)));

        let borrow_msg = execute_command_line(&mut state, "borrow")?;
        assert!(borrow_msg.contains("Borrowed 1"));
        assert!(state.cde.worksets.owner_of(NodeId(10)).is_some());

        let release_msg = execute_command_line(&mut state, "release")?;
        assert!(release_msg.contains("Released 1"));
        assert!(state.cde.worksets.owner_of(NodeId(10)).is_none());

        let promote_shared = execute_command_line(&mut state, "promote shared")?;
        assert!(promote_shared.contains("Shared"));
        assert_eq!(state.cde.state(), CdeState::Shared);

        let promote_pub = execute_command_line(&mut state, "promote published")?;
        assert!(promote_pub.contains("Published"));
        assert_eq!(state.cde.state(), CdeState::Published);

        let sync_url_msg = execute_command_line(&mut state, "sync-url http://127.0.0.1:4040/")?;
        assert!(sync_url_msg.contains("http://127.0.0.1:4040"));
        assert_eq!(state.cde.sync_url.as_deref(), Some("http://127.0.0.1:4040"));

        let tools_msg = execute_command_line(&mut state, "ai-tools")?;
        assert!(tools_msg.contains("query_by_bbox"));
        assert!(tools_msg.contains("propose_commands"));

        let mcp_tools_msg = execute_command_line(&mut state, "mcp-tools")?;
        assert!(mcp_tools_msg.contains("24"));
        assert!(mcp_tools_msg.contains("aec.query_elements"));
        assert!(mcp_tools_msg.contains("aec.audit_model"));
        assert!(mcp_tools_msg.contains("aec.validate_ids"));

        let failing_msg = execute_command_line(&mut state, "ai-failing")?;
        assert!(failing_msg.contains("get_failing_verifications"));

        let boq_msg = execute_command_line(&mut state, "ai-boq")?;
        assert!(boq_msg.contains("get_cost_summary"));

        let endpoint_msg = execute_command_line(
            &mut state,
            "ai-endpoint http://127.0.0.1:9090/v1 qwen3-coder",
        )?;
        assert!(endpoint_msg.contains("http://127.0.0.1:9090/v1"));
        assert!(endpoint_msg.contains("qwen3-coder"));
        assert_eq!(state.llm_config.base_url, "http://127.0.0.1:9090/v1");
        assert_eq!(state.llm_config.model, "qwen3-coder");

        let raw_ai_msg = execute_command_line(
            &mut state,
            r#"ai {"tool":"query_by_bbox","args":{"min":[-1,-1,-1],"max":[12,10,5],"limit":10}}"#,
        )?;
        assert!(raw_ai_msg.contains("Level 01 Slab"));
        assert_eq!(state.ai_log.len(), 3);
        Ok(())
    }

    #[test]
    fn parses_cad_modify_snap_family_and_publish_commands() -> Result<(), AppError> {
        assert_eq!(
            parse_command_line("move 1.5,-2,0.5")?,
            ParsedCommand::Move {
                delta: [1.5, -2.0, 0.5],
            }
        );
        assert_eq!(
            parse_command_line("copy 3,0,0")?,
            ParsedCommand::Copy {
                delta: [3.0, 0.0, 0.0],
            }
        );
        assert_eq!(
            parse_command_line("rotate 4,2 90")?,
            ParsedCommand::Rotate {
                pivot: [4.0, 2.0],
                angle_deg: 90.0,
            }
        );
        assert_eq!(
            parse_command_line("array 2,0,0 3")?,
            ParsedCommand::Array {
                step: [2.0, 0.0, 0.0],
                count: 3,
            }
        );
        assert_eq!(parse_command_line("pin")?, ParsedCommand::Pin);
        assert_eq!(parse_command_line("unpin")?, ParsedCommand::Unpin);
        assert_eq!(
            parse_command_line("measure 0,0,0 3,4,0")?,
            ParsedCommand::Measure {
                start: [0.0, 0.0, 0.0],
                end: [3.0, 4.0, 0.0],
            }
        );
        assert_eq!(
            parse_command_line("snap 0.05,0.02,0")?,
            ParsedCommand::Snap {
                cursor: [0.05, 0.02, 0.0],
            }
        );
        assert_eq!(parse_command_line("families")?, ParsedCommand::Families);
        assert_eq!(
            parse_command_line("place col-rc-circ D500 5,5,0")?,
            ParsedCommand::Place {
                family_id: "col-rc-circ".to_owned(),
                type_id: "D500".to_owned(),
                origin: [5.0, 5.0, 0.0],
            }
        );
        assert_eq!(
            parse_command_line("publish-set out/set")?,
            ParsedCommand::PublishSet(PathBuf::from("out/set"))
        );
        Ok(())
    }

    #[test]
    fn executes_cad_modify_pin_and_undo_restores_exact_root_hash() -> Result<(), AppError> {
        use aecr_pig::NodeId;

        let mut state = AppState::with_demo_scene()?;
        let base_hash = state.bus.graph().root_hash();
        let base_count = state.bus.graph().nodes().len();

        state.select_node(Some(NodeId(14)));

        // Pin blocks in-place move and rotate; unpin re-enables them.
        let pin_msg = execute_command_line(&mut state, "pin")?;
        assert!(pin_msg.contains("Pinned 1"));
        assert!(state.pin_registry.is_pinned(NodeId(14)));
        assert!(execute_command_line(&mut state, "move 1,0,0").is_err());
        assert!(execute_command_line(&mut state, "rotate 0,0 45").is_err());

        let unpin_msg = execute_command_line(&mut state, "unpin")?;
        assert!(unpin_msg.contains("Unpinned 1"));
        assert!(!state.pin_registry.is_pinned(NodeId(14)));

        let geo_before_move = state.geometry_revision;
        let move_msg = execute_command_line(&mut state, "move 1,2,0")?;
        assert!(move_msg.contains("Moved 1"));
        assert!(state.geometry_revision > geo_before_move);
        assert_ne!(state.bus.graph().root_hash(), base_hash);

        let rotate_msg = execute_command_line(&mut state, "rotate 8,0.45 90")?;
        assert!(rotate_msg.contains("Rotated 1"));

        let copy_msg = execute_command_line(&mut state, "copy 0,3,0")?;
        assert!(copy_msg.contains("Copied 1"));
        assert_eq!(state.bus.graph().nodes().len(), base_count + 1);

        let array_msg = execute_command_line(&mut state, "array 2,0,0 2")?;
        assert!(array_msg.contains("2 created"));
        assert_eq!(state.bus.graph().nodes().len(), base_count + 3);

        // Undo all 4 transactions (array, copy, rotate, move) -> exact initial root hash.
        for _ in 0..4 {
            let _ = execute_command_line(&mut state, "undo")?;
        }
        assert_eq!(state.bus.graph().nodes().len(), base_count);
        assert_eq!(state.bus.graph().root_hash(), base_hash);
        Ok(())
    }

    #[test]
    fn executes_measure_snap_families_place_and_publish_set() -> Result<(), AppError> {
        use aecr_pig::NodeId;

        let mut state = AppState::with_demo_scene()?;
        let base_hash = state.bus.graph().root_hash();
        let base_count = state.bus.graph().nodes().len();

        let help_msg = execute_command_line(&mut state, "help")?;
        assert!(help_msg.contains("move"));
        assert!(help_msg.contains("publish-set"));
        assert!(help_msg.contains("families"));

        let measure_msg = execute_command_line(&mut state, "measure 0,0,0 3,4,0")?;
        assert!(measure_msg.contains("5.000 m"));
        assert!(measure_msg.contains("horizontal 5.000 m"));
        assert!(measure_msg.contains("53.13 deg"));

        let snap_msg = execute_command_line(&mut state, "snap 0.02,0.01,0")?;
        assert!(snap_msg.starts_with("Snap "));
        assert!(snap_msg.contains("dist "));

        let families_msg = execute_command_line(&mut state, "families")?;
        assert!(families_msg.contains("Families (54)"));
        assert!(families_msg.contains("col-rc-circ"));
        assert!(families_msg.contains("door-single-flush"));

        // Non-hosted family placement.
        let geo_before_place = state.geometry_revision;
        let place_col = execute_command_line(&mut state, "place col-rc-circ D500 5,5,0")?;
        assert!(place_col.contains("Placed col-rc-circ:D500"));
        assert!(state.geometry_revision > geo_before_place);
        assert_eq!(state.bus.graph().nodes().len(), base_count + 1);

        // Hosted family placement uses first selected wall as host_node_id.
        state.select_node(Some(NodeId(11)));
        let place_door =
            execute_command_line(&mut state, "place door-single-flush 900x2100 2,0,0.3")?;
        assert!(place_door.contains("Placed door-single-flush:900x2100"));
        assert_eq!(state.bus.graph().nodes().len(), base_count + 2);

        // Undo both placements restores exact root hash.
        let _ = execute_command_line(&mut state, "undo")?;
        let _ = execute_command_line(&mut state, "undo")?;
        assert_eq!(state.bus.graph().nodes().len(), base_count);
        assert_eq!(state.bus.graph().root_hash(), base_hash);

        // Batch publish active plan sheet (PDF/A-2b + DXF + transmittal.csv).
        let publish_dir = temp_path("publish_set", "dir");
        let pub_msg = execute_command_line(
            &mut state,
            &format!("publish-set \"{}\"", publish_dir.display()),
        )?;
        assert!(pub_msg.contains("Published 2 artifact(s) + transmittal.csv"));

        let pdf_bytes = std::fs::read(publish_dir.join("S-101.pdf"))?;
        let dxf_bytes = std::fs::read(publish_dir.join("S-101.dxf"))?;
        let csv_text = std::fs::read_to_string(publish_dir.join("transmittal.csv"))?;
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        assert!(!dxf_bytes.is_empty());
        assert!(csv_text.contains("S-101"));

        let _ = std::fs::remove_dir_all(&publish_dir);
        Ok(())
    }

    #[test]
    fn parses_and_executes_authoring_tool_and_cancel_commands() -> Result<(), AppError> {
        use crate::authoring::AuthoringTool;

        assert_eq!(
            parse_command_line("tool select")?,
            ParsedCommand::Tool(AuthoringTool::Select)
        );
        assert_eq!(
            parse_command_line("tool wall")?,
            ParsedCommand::Tool(AuthoringTool::DrawWall)
        );
        assert_eq!(
            parse_command_line("tool column")?,
            ParsedCommand::Tool(AuthoringTool::PlaceColumn)
        );
        assert_eq!(
            parse_command_line("tool measure")?,
            ParsedCommand::Tool(AuthoringTool::Measure)
        );
        assert_eq!(
            parse_command_line("tool move")?,
            ParsedCommand::Tool(AuthoringTool::Move)
        );
        assert_eq!(parse_command_line("cancel")?, ParsedCommand::Cancel);
        assert!(parse_command_line("tool unknown-mode").is_err());

        let mut state = AppState::with_demo_scene()?;
        state.authoring.snap_tolerance_m = 0.0;

        let msg = execute_command_line(&mut state, "tool wall")?;
        assert!(msg.contains("Draw Wall"));
        assert_eq!(state.authoring.active_tool, AuthoringTool::DrawWall);

        let _ = state.handle_viewport_world_click([0.0, 0.0, 0.0])?;
        assert!(state.authoring.pending_start.is_some());

        let cancel_msg = execute_command_line(&mut state, "cancel")?;
        assert!(cancel_msg.contains("cancelled"));
        assert_eq!(state.authoring.active_tool, AuthoringTool::Select);
        assert_eq!(state.authoring.pending_start, None);

        let _ = execute_command_line(&mut state, "tool column")?;
        assert_eq!(state.authoring.active_tool, AuthoringTool::PlaceColumn);
        let _ = execute_command_line(&mut state, "tool measure")?;
        assert_eq!(state.authoring.active_tool, AuthoringTool::Measure);
        let _ = execute_command_line(&mut state, "tool move")?;
        assert_eq!(state.authoring.active_tool, AuthoringTool::Move);
        let _ = execute_command_line(&mut state, "tool select")?;
        assert_eq!(state.authoring.active_tool, AuthoringTool::Select);
        Ok(())
    }

    #[test]
    fn new_blank_command_creates_empty_metric_project() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        assert!(state.bus.graph().nodes().len() > 1);

        let msg = execute_command_line(&mut state, "new-blank")?;
        assert!(msg.contains("blank metric project"));
        assert_eq!(state.bus.graph().nodes().len(), 1);
        assert!(state.world_bounds.is_empty());
        assert!(state.active_project_path.is_none());
        assert!(!state.project_dirty);
        assert_eq!(state.display_units, "mm");
        Ok(())
    }

    #[test]
    fn collaboration_branch_and_bcf_commands_parse_and_execute() -> Result<(), AppError> {
        assert_eq!(
            parse_command_line("branch-create feat-core")?,
            ParsedCommand::BranchCreate("feat-core".to_owned())
        );
        assert_eq!(
            parse_command_line("branch-switch feat-core")?,
            ParsedCommand::BranchSwitch("feat-core".to_owned())
        );
        assert_eq!(
            parse_command_line("branch-merge feat-core")?,
            ParsedCommand::BranchMerge("feat-core".to_owned())
        );
        assert_eq!(
            parse_command_line("bcf-url http://127.0.0.1:4050/ proj-meridian")?,
            ParsedCommand::BcfUrl {
                url: "http://127.0.0.1:4050/".to_owned(),
                project_id: "proj-meridian".to_owned(),
            }
        );

        let mut state = AppState::new_blank_project()?;
        let create_msg = execute_command_line(&mut state, "branch-create feat-core")?;
        assert!(create_msg.contains("feat-core"));
        assert!(state.branches.contains(&"feat-core".to_owned()));

        let switch_msg = execute_command_line(&mut state, "branch-switch feat-core")?;
        assert!(switch_msg.contains("feat-core"));
        assert_eq!(state.active_branch, "feat-core");

        let bcf_msg =
            execute_command_line(&mut state, "bcf-url http://127.0.0.1:4050/ proj-meridian")?;
        assert!(bcf_msg.contains("proj-meridian"));
        assert_eq!(state.bcf_server_url, "http://127.0.0.1:4050");
        assert_eq!(state.bcf_project_id, "proj-meridian");
        Ok(())
    }

    #[test]
    fn family_studio_grading_skylight_and_curtain_split_commands_parse_and_execute()
    -> Result<(), AppError> {
        assert_eq!(
            parse_command_line("family-studio")?,
            ParsedCommand::FamilyStudio
        );
        assert_eq!(
            parse_command_line("grade-pad 16 12")?,
            ParsedCommand::GradePad {
                width_m: 16.0,
                length_m: 12.0,
            }
        );
        assert_eq!(
            parse_command_line("skylight 2.4 1.6")?,
            ParsedCommand::Skylight {
                width_m: 2.4,
                length_m: 1.6,
            }
        );
        assert_eq!(
            parse_command_line("curtain-split 1 0.5")?,
            ParsedCommand::CurtainSplit { col: 1, ratio: 0.5 }
        );

        let mut state = AppState::with_demo_scene()?;
        let fs_msg = execute_command_line(&mut state, "family-studio")?;
        assert!(fs_msg.contains("Family Studio"));
        assert_eq!(state.studio_view, crate::state::StudioView::FamilyStudio);

        let pad_msg = execute_command_line(&mut state, "grade-pad 16 12")?;
        assert!(pad_msg.contains("Balanced 16.0x12.0 m pad"));

        let sky_msg = execute_command_line(&mut state, "skylight 2.4 1.6")?;
        assert!(sky_msg.contains("SKY-01"));

        let cw_msg = execute_command_line(&mut state, "curtain-split 1 0.5")?;
        assert!(cw_msg.contains("Split curtain wall vertical bay 1"));

        assert_eq!(
            parse_command_line("sun 172 14.5")?,
            ParsedCommand::Sun {
                day_of_year: 172,
                local_hour: 14.5,
            }
        );
        assert_eq!(
            parse_command_line("pbr 0.30 0.85")?,
            ParsedCommand::Pbr {
                roughness: 0.30,
                metallic: 0.85,
            }
        );
        assert_eq!(
            parse_command_line("walkthrough-keyframe")?,
            ParsedCommand::WalkthroughKeyframe
        );

        let sun_msg = execute_command_line(&mut state, "sun 172 14.5")?;
        assert!(sun_msg.contains("Sun path: day 172"));
        assert!(state.sun_path.enabled);

        let first_solid = state
            .bus
            .graph()
            .nodes()
            .values()
            .find(|n| n.kind == aecr_pig::NodeKind::SolidFeature)
            .map(|n| n.id)
            .ok_or(AppError::NoSelection)?;
        state.select_node(Some(first_solid));
        let pbr_msg = execute_command_line(&mut state, "pbr 0.30 0.85")?;
        assert!(pbr_msg.contains("roughness=0.30"));

        let prev_kfs = state.walkthrough_path.keyframes.len();
        let kf_msg = execute_command_line(&mut state, "walkthrough-keyframe")?;
        assert!(kf_msg.contains("Captured walkthrough keyframe"));
        assert_eq!(state.walkthrough_path.keyframes.len(), prev_kfs + 1);
        Ok(())
    }

    #[test]
    fn multiphysics_command_aliases_and_execution() -> Result<(), AppError> {
        for alias in [
            "multiphysics",
            "seismic",
            "energy-annual",
            "daylight",
            "acoustics",
        ] {
            assert_eq!(parse_command_line(alias)?, ParsedCommand::Multiphysics);
        }

        let mut state = AppState::with_demo_scene()?;
        let msg = execute_command_line(&mut state, "multiphysics")?;
        assert!(msg.contains("Vb="));
        assert!(msg.contains("Pushover="));
        assert!(msg.contains("Fdn="));
        assert!(msg.contains("Heat="));
        assert!(msg.contains("Cool="));
        assert!(msg.contains("sDA="));
        assert!(msg.contains("ASE="));
        assert!(msg.contains("RT60="));
        assert!(msg.contains("STI="));
        assert!(state.multiphysics_report.is_some());
        Ok(())
    }
}
