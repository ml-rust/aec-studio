# Changelog

All notable changes to `aec-studio` are documented in this file.

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
`aec-studio` uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.30.0] - 2026-12-10

### Changed

- `structural`: Beam force diagrams, inspector results, and RC beam checks read solved `Tier2Report::member_forces` for the active load case instead of synthetic formulas, showing an uncalculated state until Tier 2 analysis runs. Run Tier 2 verification before inspecting beam forces or utilization.
- `viewport`: FEA displacement contours and deflected shapes interpolate real `femr` nodal displacements from `Tier2Report::nodal_displacements` with cubic Hermite member sag and dynamic max-displacement scaling, rendering neutral undeformed geometry when unanalysed. Run Tier 2 verification to populate live deflection contours.

## [0.29.0] - 2026-12-10

### Changed

- `rebar`: Beam bending and shear capacity in rebar schedules comes from `femr`'s Eurocode RC beam check. A beam with no room between its cover and links now shows zero capacity.
- `engines`: Built on `aecr` 0.29, `cadr` 0.6.5, `femr` 0.6, `electr` 0.2.1 and `mepr` 0.3.1. Some flush-valve plumbing branches size differently, and a supply root that carries fixture units is rejected. Re-run plumbing sizing on flush-valve systems.

## [0.28.0] - 2026-12-09

### Added

- `physics`: add `MultiphysicsAuditReport`, `run_multiphysics_suite()`, `summarize_from_tier2()`, and `AppState::run_multiphysics_audit()` exercising Eurocode 8 / ASCE 7 response spectrum, plastic-hinge pushover + N2 performance point, shallow/pile foundation design, ISO 52016-1 8760-hour annual energy, Perez daylight autonomy (`sDA`/`ASE`), and ISO 3382 room acoustics (`src/multiphysics_detail.rs`).
- `commands`: add `multiphysics` (`seismic`, `energy-annual`, `daylight`, `acoustics`) command-bar aliases and `Run Multiphysics Audit` command-palette action, plus conditional telemetry in `CodeAuditView` and `InspectorTab::Results`.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.28` and `mepr 0.3`.

## [0.27.0] - 2026-12-09

### Added

- `viewport`: add Cook-Torrance GGX PBR shading with per-instance material override storage buffer (`@binding(8)`) and multi-sample cavity ambient occlusion (`evaluate_ssao_cavity`) in the WGSL GPU compositor.
- `sun-path`: add `SunPathState` solar altitude/azimuth evaluation via `mepr::thermal::solar` driving dynamic viewport directional lighting (`sun` command).
- `materials`: add undo-safe per-element PBR material overrides (`set_node_pbr_material`, `pbr` command) backed by `Command::SetMaterialOverride`.
- `walkthrough`: add Catmull-Rom `CameraPath` keyframe capture (`capture_walkthrough_keyframe`, `walkthrough-keyframe` command) and opt-in pure-Rust AV1/MP4 export (`--features video`, `export_walkthrough_mp4` via `vidr`).

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.27`.

## [0.26.0] - 2026-12-09

### Added

- `family-studio`: add `StudioView::FamilyStudio` in-app 2D constraint sketcher (`H`/`V`/`Coincident`/`Parallel`/`Perp`/`Dist`/`Angle`, live DOF badge, `Extrude`/`Revolve`/`Sweep`/`Loft`/`VoidCut` form ops, Tarjan SCC Formula Matrix, `Place in 3D`, and `.aecrf` package export).
- `authoring`: add interactive curtain-wall bay split/merge/mullion/door actions (`edit_curtain_wall_demo`, `curtain-split`), roof skylight hosting (`add_roof_skylight`, `skylight`), civil pad cut/fill balancing (`balance_civil_grading_pad`, `grade-pad`), and ASCII DXF 3D contour-to-TIN import (`import_dxf_contours_tin`).
- `multi-window`: generalize multi-process loopback AXP detached windows to support `--plan-window` (`DetachedPlanRoot`) and `--schedule-window` (`DetachedScheduleRoot`) alongside `--assistant-window` without duplicating 3D GPU VRAM.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.26`.

## [0.25.0] - 2026-12-09

### Added

- `collaboration`: add live 3D borrow ownership tinting (`OverlayState::BorrowedBySelf` and `OverlayState::BorrowedByPeer` in CPU/WGSL viewports), projected peer presence cursor pins/badges (`PeerCursorPin`), and `apply_sync_event` state synchronization (`src/state.rs`, `src/viewport_bridge.rs`, `src/gpu_compositor.rs`).
- `sync-cde`: add `Branch: <name>` header pill, `Deny` borrow request action, named branch creation/switching/3-way merge (`create_named_branch`, `switch_branch`, `merge_branch_three_way`) surfacing `ConflictKind::ReferentialIntegrity` badges in `SyncCdeView`, and `branch-create`/`branch-switch`/`branch-merge`/`bcf-url` command-bar commands.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.25` (enabling `aecr/bcf-rest` and `aecr-sync/client`).

## [0.24.0] - 2026-12-09

### Added

- `point-cloud`: replace fixed 32-tile drop cap with disk-backed out-of-core streaming (`PointCloudStreamHandle`, `OutOfCoreOctreeBuilder::finish_to_disk`, `OctreeTileCache` frustum streaming, `point_cloud_revision` redraw tracking, and LAS RGB color retention).
- `snapping`: add exact `f64` ray-cylinder `SnapKind::PointCloud` snapping (`<1 mm` at UTM coordinates) across active streamed point-cloud tiles (`src/authoring.rs`).
- `georef`: add CRS/Georeferencing Manager (`set_project_crs`, `crs <epsg>`, auto-detected LAS GeoTIFF EPSG, undo-safe `Command::SetSharedCoordinates`) and Reality Capture panel in `Inspector` (`Meta` tab).
- `scan-to-bim`: add Cloud-to-Model signed deviation heatmap recoloring (`±5 mm`/`±15 mm`/`>15 mm`, `cloud-deviation`) and RANSAC Scan-to-BIM extraction (`scan-to-bim`) staging native elements into Spatial Diff.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.24`.

## [0.23.0] - 2026-12-09

### Added

- `ids-audit`: add buildingSMART IDS 1.0 visual audit runner in `CodeAuditView` (`Physics & Code | IDS 1.0` switcher, `Load .ids` dialog, OS `.ids` drag-and-drop, per-spec KPI cards, and one-click `VisibilityMode::AllowList` 3D isolation of failing PIG nodes).
- `timeliner`: add 4D/5D Earned Value Management strip (`SPI`, `CPI`, `EV`, `EAC`) and deterministic seeded PERT Monte Carlo schedule risk (`P50`/`P80`/`P95`, `Run MC`, `[S-Curve | Tornado]` switcher) backed by `aecr::timeliner`.
- `schedules`: add inline conditional formatting badges (`HEAVY`, `SLENDER`, `LONG SPAN`), `Format Rules` toggle, 10-sheet official COBie 2.4 `.xlsx` handover export (`COBie .xlsx`), and multi-page Unicode Geist PDF binder export (`PDF Binder`) with `/Outlines` bookmarks.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.23` and add direct `ifcr 0.6` dependency.

## [0.22.0] - 2026-12-09

### Added

- `typography`: switch bundled UI font stack to **Geist** (`400`/`500`/`600`/`700`) + **JetBrains Mono** (`400`) at `12px / 1.35` base scale with optional `AECR_FONT_DIR` / `AECR_FONT_FAMILY` overrides (`src/fonts.rs`).
- `point-cloud`: add `PointCloudGpuRing` fixed-VRAM slot pool, 3-frame `wgpu::Buffer` staging ring, LRU slot eviction, and circular-disc `vs_point_cloud_rte` / `fs_point_cloud` WGSL pipeline (`<0.2 mm` precision at UTM `5,000 km`, `src/gpu_compositor.rs`).
- `input`: add `winit 0.31` OS drag-and-drop file import (`.ifc`, `.dxf`, `.stl`, `.obj`, `.glb`, `.las`, `.laz`, `.e57`, `.aecrt`) with viewport drop overlay and copyable error banner, plus continuous exponential trackpad/wheel normalization (`Pixels`/`Lines`/`Pages`, pinch `Ctrl+Wheel`, horizontal pan).
- `screenshots`: add `studio-panel-schedule` Dark and Light captures (`48` total PNGs) covering the `DB-L02` Panel Schedule table.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.22` and `ifcr 0.6`.

### Fixed

- `hidpi`: separate physical render dimensions from logical CSS pointer coordinates across `1.0x`/`1.25x`/`1.5x`/`2.0x` display scale factors in `AecrViewportWidget::paint` (`src/viewport_bridge.rs`).
- `ui`: widen schedule filter input to prevent placeholder ellipsis clipping, replace `Units` caret with inline SVG chevron, tighten `C-204` revision cloud clearance from Grid `A` bubble, align floating AI Assistant top edge with ViewCube (`top: 10px`), and render HTML subscripts (`I″k3`, `ip`) in electrical telemetry.

## [0.21.0] - 2026-12-09

### Added

- `sheets`: add `ScopeBox` crop preset switcher (`Full | Core | East | West`) + `Clip Anno` toggle in `PlanSheet2DView`, and Sanitary Sewerage L-Section (`C-201`) + Manhole Schedule (`C-202`) sheet modes in `CivilSheetView` powered by `aecr::civil_draw`.
- `schedules`: add Door & Window vector thumbnail schedule (`Elevation`, `Plan`, `Section` native SVG previews) and rule-driven Framing Cut-List (KPI cards, bar-cut table, CSV export) modes in `ScheduleView`.
- `electrical`: add balanced 7-way `DB-L02` `PanelSchedule` card in the Electrical Inspector and toggleable `Panel Schedule` table in the SLD bottom drawer.
- `release`: add opt-in Windows Authenticode signing, macOS `codesign` + `notarytool` notarization, and Linux `.deb` + opt-in GPG-signed APT repository metadata hooks in `.github/workflows/release.yml`.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.21`.

## [0.20.0] - 2026-12-09

### Added

- `units`: add `DisplayUnitSystem` (`mm`, `cm`, `m`, `ft-in`, `ft`) with SI-preserving formatting and parsing (`src/units.rs`) plus a clickable `Units` switcher pill in the status bar (`src/components/status_bar.rs`).
- `inspector`: add `FieldDraft` dirty-field `f64` preservation so untouched rounded inputs never overwrite thin layers, full-width color-coded `X`/`Y`/`Z` coordinate cells, and a `CustomJson` `WallSpec` layer editor (`src/components/inspector.rs`).
- `drafting`: add plain two-letter drafting chords (`WA`, `GR`, `DR`, `WN`, `CL`, `CS`, `AL`, `DI`) isolated from `Ctrl/Cmd+C/X/V`, `Spacebar` rotate/flip, arrow-key nudge (`1 mm` / `10 mm` / `100 mm`), `WallLocationLine` centerline offsets, dashed SVG `AlignmentGuide` overlays, selectable `ErrorToastBannerBar`, and diagnostic magenta missing-material fallback.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.20`.

### Fixed

- `docs`: fix broken intra-doc links in `src/gpu_sentinel.rs`.

## [0.19.0] - 2026-12-08

### Added

- `viewport`: add indexed GPU instancing (`MeshSlice`, `InstanceBatch`, `vs_instanced` in `gpu_compositor.rs`), bit-31 `INSTANCE_FLAG_HIDDEN` GPU/CPU culling, `TwoLevelBvh` ray picking, and O(1) `VisibilityMode::AllowList` Isolate / Show All HUD controls with zero geometry re-upload.
- `gpu`: add zero-`unsafe` pre-window startup Vulkan crash-sentinel (`src/gpu_sentinel.rs`) that steps down `WGPU_BACKEND` (`vulkan -> dx12 -> gl` on Windows, `vulkan -> gl` on Unix) via clean re-exec on stale sentinel and surfaces a dismissible copyable `GpuFallbackBannerBar` + log path.
- `ui`: add `ColumnarTextIndex` and `ColumnarFilterCache` (`src/virtual_table.rs`, `<5 ms` on 50k rows with `Arc<[usize]>` cache reuse) wired into `CostBoq5DView` and virtualized `ScheduleView`.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.19` and `ifcr 0.5`.

## [0.18.0] - 2026-12-08

### Added

- `assistant`: add floating, docked, and detached (`--assistant-window`) AI Assistant drawer (`src/components/assistant.rs`) backed by `aecr-axp` on an isolated `Signal<AssistantUiState>` with 33 ms coalesced token streaming, collapsible tool-trace pills, revision-aware Spatial Diff review cards, drag-to-chat + `@mention` picker, multi-line composer with `Stop` cancel and context budget meter, BYOK `Settings` tab, and 5 one-click AEC `Playbooks`.
- `markdown`: add pure-Rust block-memoized Markdown renderer (`src/components/markdown.rs`) supporting headings, lists, `tabular-nums` tables, inline styles, and fenced code blocks.
- `automation`: add opt-in loopback automation server (`--automation` / `AECR_AUTOMATION=1`, `src/automation.rs`) with CSPRNG bearer token, atomic `0600` per-PID + `latest.json` manifests, RAII cleanup guard, and semantic UI tree snapshots.
- `viewport`: add `ViewCubeHud` horizontal auto-offset when the floating AI Assistant is open so viewport navigation stays unobstructed.

### Changed

- `state`: migrate `AppState` to single-authority `Arc<aecr_axp::BimSessionEngine>` + `Arc<aecr_axp::ActivityBus>` and deduplicate civil site/sewerage summaries onto `aecr-civil 0.18`.
- `deps`: upgrade workspace engine dependencies to `aecr 0.18` and `aecr-axp 0.18`; remove legacy `ai_client`, `live_mcp`, `ai_panel`, and duplicate `src/axp/` modules.

## [0.17.0] - 2026-12-07

### Added

- `civil`: expose live generic Sanitary Sewerage Design card in the Civil Inspector (`studio-civil-site.png`) with global standard switcher (`EN 752 | Ten States | MSIG`), live PE/PWWF/`d/D`/velocity/tractive-shear (`Pa`)/backdrop metrics, and Sewage Pumping Station (`TDH`, wet-well `m³`, `kW`) powered by `aecr-civil::sewerage`.
- `axp`: register `aec.analyze_sewerage` read-only AXP capability (14 total tools) evaluating live gravity sanitary sewer networks and pumping stations across `en_752`, `ten_states_us`, and `msig_vol3`.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.17` (generic sanitary sewerage design engine).

## [0.16.0] - 2026-12-07

### Added

- `axp`: add `aec.lookup_material` read-only AXP capability backed by `matlr 0.2.0` (`aecr-pig::material` + `aecr-cost::material_carbon`) returning density, mass, PBR appearance, thermal conductivity, and `kgCO2e` embodied carbon for EC2/EC3 BIM grades and presets.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.16` (wiring standalone leaf `matlr 0.2.0`).

## [0.15.0] - 2026-12-07

### Added

- `axp`: embed `axp-core 0.1`, `axp-proto 0.1`, and `axp-transport 0.1` in-process (`src/axp/`) registering 12 BIM/engineering capabilities (`InProcessProvider::builder("aec")`, `ctx.dry_run`, `expected_revision`, `undo_token`, `emit_artifact` for >8 KB BOQ CSV, and `request_approval`), 5 live `HostStateStore` `state://` URIs, 6 thin LLM meta-tools (`find_tools`, `inspect_tools`, `read_state`, `run_tool`, `approve_job`, `read_artifact`), child session delegation, and loopback AXP + MCP router (`127.0.0.1` with bootstrap token and workspace root policy).

### Changed

- `ai-ui`: replace the raw JSON tool box in `AiPanel` / `AiDiffView` with an AXP 0.1 `AI Assistant` featuring live `state://` context chips, conversational thread with monospace AXP tool trace chips, `Dry-Run Verified` Spatial Diff proposal cards, quick engineering prompt chips, clean chat composer, and a collapsed-by-default `AXP Inspector (12 tools · 5 states)`.

## [0.14.0] - 2026-12-07

### Added

- `views`: add live bidirectional orthographic mode switcher (`Plan | Section A–A | North Elev | Callout`) in `PlanViewportPane` driven directly by `PigGraph` with synchronized 3D selection highlights and `Cmd+K` commands.
- `worksharing`: wire live `aecr_sync::WorksetRegistry` leases, pending borrow queue (`Request Borrow`, `Acquire`, `Grant`, `Force Relinquish`), and 3D branch merge conflict resolution (`Local` vs `Remote` Merkle hashes, `Keep Local`, `Accept Remote`, `Focus in 3D`) in `SyncCdeView`.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.15` (2D PDF vector QTO, detached CMS/PKCS#7 PDF/A-2b signing, `cadr 0.5.1` constraint-sketch parametric family modeler, directional 3x3 PCF shadow-map and SSAO shading passes).
- `ui`: align dark-mode `Evaluate` button in `VisualScriptView` to dark secondary surface tokens and promote `Export PDF` as primary CTA on `CivilSheetView`.

## [0.13.0] - 2026-12-07

### Added

- `civil`: add live Civil Plan-and-Profile production sheet view (`StudioView::CivilSheet`, `studio-civil-sheet.png`, `44` PNGs total) powered by `aecr_draw::build_plan_profile_sheet` with upper Plan view, lower `10x` EG/PG Profile + 4-row data band, and `Export PDF` / `Export DXF R2018` / `Export SVG`.
- `script`: add interactive inline parameter/formula editing (`bay_span`, `clear_height`) with live topological re-evaluation and smooth node header dragging in `VisualScriptView`.
- `families`: add `+ Clone Type` action in Family Library Inspector backed by `aecr_pig::FamilyCatalog::{clone_type, evaluate_type_formulas}`.
- `authoring`: wire all 28 `AuthoringTool` variants (`Copy`, `Rotate`, `Mirror`, `Array`, `Align`, `Offset`, `Trim`, `Split`, `Pin`/`Unpin`, structural/datum/load tools) through `aecr_pig::modify` in single undoable transactions with zero no-ops.
- `underlay`: add pure-Rust 2D DXF tracing underlay (`LINE`, `LWPOLYLINE`, `CIRCLE`, `ARC`, `$INSUNITS` auto-detection, per-layer visibility) rendered behind live `PigGraph` geometry in `PlanViewportPane`.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.14` (`hydr 0.5.0`, `CheckKind::Hydraulics2d`, LandXML/LAS/SurfaceDAG, `ElementSpec` migration, Tier 1 algebraic checks, BCF PNG snapshots, multi-format `.aecr-cache` federation) and `cadr 0.5.1`.
- `typography`: unify UI chrome, inspector values, badges, callouts, schedule cells, and status bar readouts on bundled `Inter` (`400`/`500`) with `tabular-nums`, reducing `var(--font-mono)` from `83` to `5` code/JSON/hash/log surfaces, eliminating all `62` synthetic `600`/`700` weights, and calming pill borders and tracking.
- `performance`: split monolithic `Signal<AppState>` hot paths into fine-grained `Signal<CameraSignalState>` and `Signal<SelectionSignalState>` so 60fps viewport orbit, pan, zoom, walk/fly, and hover skip sidebar/schedule/inspector DOM diffs.

## [0.12.0] - 2026-12-07

### Added

- `script`: add interactive Visual Scripting Studio (`StudioView::VisualScript`, `studio-visual-script.png`) powered by `aecr::script` with SVG node-graph canvas, cubic Bezier wires, Kahn topological execution inspector, `.aecr-script.json` preview, and atomic undoable `Apply to Model` emission.
- `lighting`: add architectural lighting presets (`Daylight | Overcast | Golden Hour`) via `aecr_view::LightingConfig` with matching Hemisphere IBL, GGX-lite specular, analytic contact AO, and ACES filmic tone mapping across CPU and GPU pipelines.
- `civil`: wire live `aecr-civil` `CorridorEngine`, `GradingEngine`, and gravity `PipeNetwork` solvers into `CivilView` HUD and Inspector KPIs (corridor stations/cut-fill/pavement volume, pad daylighting, Manning capacity, velocity, cover, and HGL pass/fail).
- `sheet`: render deterministic scalloped red `SheetPrimitive::RevisionCloud` (`REV 01 · C-204 BEAM-COLUMN JOINT`) with delta `1` callout and linked revision table row atop the ISO A3 `S-101` title block.
- `timeliner`: add `Play / Pause` toggle button in the scrubber bar, `D30`/`D60`/`D90` vertical gridlines in the Gantt track, and `MYR` Y-axis unit label on the 5D S-Curve.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.13` (`aecr::script`, `aecr-view` architectural IBL/AO/ACES shading, `aecr-civil` `DataShortcutManifest`, `aecr-draw` Civil Plan-and-Profile & Cross-Section sheets).
- `schedule`: right-align editable `WIDTH (MM)` and `DEPTH (MM)` numeric values to match `LENGTH (M)` and raise selected-row input border contrast in Dark and Light themes.

## [0.11.0] - 2026-12-07

### Added

- `timeliner`: add interactive 4D/5D `TimeLinerView` (`studio-timeliner-4d.png`) powered by `aecr::timeliner` with live day scrubber (`-5d`, `+5d`, `Reset`, slider), 3-state 4D viewport coloring (`Completed`, `Constructing`, `Not Started`), CPM Gantt table (`CRIT`/`FLOAT` badges, current-day cursor), and reconciled SVG 5D Cumulative Cost S-Curve.
- `authoring`: add `Shift+Click` multi-select with batch `MULTI-SELECTION` Inspector actions (`Copy Selected`, `Shift Level (+3.6 m)`, `Delete Selected`), `Ctrl+C`/`Ctrl+V` atomic offset copy-paste, and mid-command typed dimensions (`Length` / `Angle`) for parametric walls, beams, and columns.
- `schedule`: add live two-way editable `ScheduleView` (`studio-schedule.png`) committing inline name, width, and depth edits directly through `CommandBus` with instant 3D/2D/Merkle updates.
- `viewport`: add `Orbit | Walk | Fly` navigation modes (`WASD`/`Q`/`E` + look-around drag with eye-height lock at `level + 1.65 m` in `Walk` mode), `AppearanceProfile` per-instance RGBA overrides (`Default`, `ByDiscipline`, `ByLevel`, `ByStructuralRole`, `ClashXRay`) shared across CPU and GPU pipelines, and 3D point-to-point `Measure` tool (`M` shortcut, `ΔX`/`ΔY`/`ΔZ`/`L` readout).

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.12` (parallel narrow-phase clash, 4D/5D `timeliner`, `aecr-civil` `TinSpatialIndex`/corridor/grading/pipe network, `aecr-pig` parametric formulas/`copy_elements_to_level`, `aecr-draw` `RevisionCloud`/DXF R2018).
- `coordination`: bind `ClashCoordView` link counts, discipline badges, clash rows, and 3D clash framing directly to live `linked_models` and `clash_session` state, dimming non-clashing shells to `18%` opacity with Element A (red), Element B (cyan), and a 3D wireframe clash bounding box.
- `viewport`: replace static `PlanViewportPane` SVG with live `PigGraph` extraction (active level slice, grid axes, bay dimensions, column/beam/wall/slab/family footprints, and synchronized 2D/3D selection highlights).
- `renderer`: unify `GpuCompositor::upload_geometry` on `CachedCpuScene::pack_unified_gpu_mesh` so `CustomJson` families, rebar cages, discipline overlays, 4D TimeLiner states, and clash markers upload with `f64` `origin_shift_m` parity and per-instance color/alpha shading.

## [0.10.0] - 2026-12-06

### Added

- `file-io`: add native OS Open, Save, Save As, Import IFC, and Export file dialogs via `rfd` (`Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`, header Open/Save buttons, `FILE & PROJECT` `Cmd+K` actions, and `new-blank` empty metric project template) with headless test/CI fallback.
- `recovery`: add `DRAFT_WAL` crash-recovery startup banner (`Recover Draft` / `Discard Draft`) when reopening a project with an unrecovered in-flight draft.
- `geodesy`: add dynamic `origin_shift_m` subtraction in `f64` across `SceneBuilder`, `CachedCpuScene`, and `GpuCompositor` preserving sub-0.1 mm `f32` precision at Malaysian GDM2000/RSO coordinates.

### Changed

- `deps`: upgrade workspace engine dependencies to `aecr 0.11` (`UndoDeltaFrame`, incremental dirty Merkle hashing, persistent `redb` `aecr-sync`, Deflate `.bcfzip`), `ifcr 0.4`, `solvr 0.6.1`, and `numr 1.1`.

### Fixed

- `shortcuts`: add `text_input_focused` guard on `GlobalShortcutsHost` so bare keys (`Backspace`, `Delete`, `f`, `x`, `p`, `1`–`4`) never delete 3D elements or trigger camera actions while typing in inputs.

## [0.9.0] - 2026-12-06

### Added

- `section`: offset `+X`, `+Y`, and `+Z` section-cut drag handles cleanly outside the cut bounding frame with bold filled directional arrowheads, display all 3 active axes in the `SECTION CUT · X 12.60m · Y 12.30m · Z 6.90m` pill, and draw the dashed 3D selection outline on `Column C-203`.
- `sheet`: add `6,000` / `18,000 mm` and `12,000 mm` outer dimension chains, rotated West dimensions, `A–A` section-cut line with directional North arrows, and explicit bundled `Inter` / `JetBrains Mono` SVG fonts on ISO A3 `S-101` (`studio-2d-sheet.png`).
- `ui`: add live Undo/Redo step counts and counter badges in the Studio header.

### Changed

- `ui`: darken Light-theme SFD `±V_Rd,s` amber labels (`#92400e` / `#b45309`) for WCAG AA contrast, standardize `×` and spaced SI units in `Electrical 3D` and `MEP Systems 3D` legends, and keep `Reference Level` and `BS 8666:2020 BAR SCHEDULE` single-line above all 5 unclipped bar rows.

## [0.8.0] - 2026-12-06

### Added

- `fonts`: bundle SIL OFL `Inter-Regular.ttf` (400), `Inter-Medium.ttf` (500), and `JetBrainsMono-Regular.ttf` (400) with OFL license files via `include_bytes!` (`src/fonts.rs`), wiring `build_bundled_font_context()` (`system_fonts: false`) into both desktop (`main.rs`) and headless screenshot (`screenshots.rs`) runtimes for identical cross-platform rendering.

### Changed

- `ui`: replace chunky `font-weight: 700/800` styles across `theme.css` with crisp `500` (`Inter-Medium`), standardize UI typography on `Inter` and numeric/telemetry readouts on `JetBrains Mono`, and replace the system-font `⤢` split-maximize character with an inline SVG icon.

## [0.7.0] - 2026-12-06

### Added

- `section`: add interactive 3D Section-Cut gizmo (cyan/amber bounding frame with draggable `+X`, `+Y`, `+Z` face handles), 45-degree hatched red/amber architectural poché cut caps along sliced structural elements, and `Section Box Cutaway` inspector steppers with `Reset Cutaway` (`studio-section-cut.png`).
- `rebar`: add one-click IFC4.3 `IFCREINFORCINGBAR` export (`export-ifc-rebar` command bar, `Cmd+K` palette entry, and inline `Export IFC4.3` button in `BS 8666:2020 Bar Schedule`) backed by `aecr 0.10`'s `export_rebar_cage_ifc43`.
- `thermal`: add 3D `Therm` viewport mode (`studio-thermal-envelope.png`) backed by `mepr::thermal` (`evaluate_ottv`, `evaluate_rttv`, `solve_rts`) rendering color-coded 5-surface envelope heat gain (`OTTV 37.3 W/m² <= 50`, `RTTV 17.8 W/m² <= 25`, `Peak Cooling 68.4 kW`), `Thermal Envelope` Left Browser, and `MS 1525 / ASHRAE 90.1` inspector telemetry.

## [0.6.0] - 2026-12-06

### Added

- `electrical`: add 3D `Elec` viewport mode (`studio-electrical-sld.png`) backed by `electr 0.2` Newton-Raphson load flow, IEC 60909 3-phase short-circuit fault analysis, and IEC 60364 cable sizing rendering `TX-01 (1000 kVA)`, `MSB-01 (1600 A)`, rising copper busbar `BB-01`, `DB-L01..L03` boards, `300x60` cable trays, 8 unobstructed `600x600` LED panels, Electrical Left Browser, and embedded vector IEC 60617 Single-Line Diagram in the Bottom Drawer.
- `rebar`: upgrade workspace dependencies to `aecr 0.10` and enable automatic BS 8666:2020 12.0 m stock-length staggered lap splices (`40d` overlap) on `Beam B-201` with unique sequential bar marks (`01`–`05`) and exact schedule reconciliation (`432.9 kg`, `89` bars).

### Fixed

- `inspector`: omit raw `PayloadEditor` when `BS 8666:2020 Bar Schedule` is active so all 5 spliced schedule rows render unclipped above the status bar with zero scrollbar.

## [0.5.0] - 2026-12-06

### Added

- `viewport`: replace flat navigation buttons with a live camera-projected interactive SVG 3D ViewCube (`TOP`, `BTM`, `FRONT`, `BACK`, `LEFT`, `RIGHT` clickable faces with backface culling and painter sorting), compact `ISO`/`FIT` pills, and a right-handed RGB `X / Y / Z` orientation triad.
- `browser`: add discipline-aware Left `Model` Browsers and dynamic 3D tab titles (`3D MEP`, `3D Civil`, `3D Rebar`, `3D Structure`) surfacing live `mepr` HVAC/CHW/Fire hierarchies in `MEP` mode and `aecr-civil` TIN/Corridor/OSD hierarchies in `Civil` mode.

### Fixed

- `viewport`: clear stale structural column selection in `MEP` and `Civil` modes, omit the red world X-axis ground line in `MEP` mode so `FIRE-R` stays unmistakable, and draw the dashed selection outline around `Beam B-201` in `Rebar` mode.

## [0.4.0] - 2026-12-06

### Added

- `mep`: add 3D `MEP` viewport mode (`studio-mep-systems.png`) backed by `mepr::duct::size_duct_tree` and `darcy_weisbach_headloss` rendering rooftop `AHU-01`, `600x400` vertical supply shaft, `500x300` plenum trunks, `300x200` zone branches, 8 unobstructed `600x600` supply diffusers, `CHW-S`/`CHW-R` loops, orthogonal `FIRE-R` wet riser, and `ASHRAE 90.1 / MS 1525` telemetry.
- `civil`: add 3D `Civil` viewport mode (`studio-civil-site.png`) backed by `aecr::civil` (`TinSurface`, `GradingPad`, `compute_cut_fill_tin`, `Alignment3D`, `evaluate_detention_pond`) rendering smooth hypsometric terrain with `0.5 m` and `1.0 m` marching-triangles iso-elevation contours, curved asphalt road corridor, East OSD stormwater pond with safety berm, and `MSMA / HDS-5` telemetry.
- `fea`: add Eurocode 2 hogging flexural resistance (`M_Rd- = 184.3 kN·m`, `M D/C 0.35 PASS`) from scheduled `3 B20` top reinforcement and dashed amber `±V_Rd,s = ±149.8 kN` shear capacity envelopes on the SFD chart.

### Changed

- `release`: extract GitHub Release descriptions automatically from the matching Keep a Changelog 1.1.0 section in `CHANGELOG.md`.

## [0.3.0] - 2026-12-06

### Added

- `rebar`: add `Rebar` X-ray concrete viewport mode rendering 3D `B20`/`B25` longitudinal steel and `B10` `Shape 51` closed seismic stirrups from `aecr 0.9` (`RebarCage3D`) with exact BS 8666:2020 Bar Bending Schedule mass reconciliation (`studio-rebar-cage.png`).
- `fea`: couple Eurocode 2 flexural (`M_Rd`) and stirrup shear (`V_Rd,s`) design capacities directly to scheduled section reinforcement, add 3D fixed-support cones at `L01` column bases, and add `0` baseline ticks and split `M D/C` / `V D/C` badges on BMD/SFD.
- `library`: add live `-` / `+` parametric dimension steppers (`Width`, `Depth`/`Length`, `Height`, `Offset`) in the `Place Family` inspector and render translucent 3D placement ghosts on the active work plane.

### Fixed

- `fea`: fix beam elevation schema (`Reference Level` + `Soffit Elev`).

## [0.2.0] - 2026-12-06

### Added

- `library`: add searchable 54-family parametric Library browser (`Model`/`Views`/`Library`/`Coord`), interactive `Ref Level` (`L01`/`L02`/`L03`/`Roof`) and rotation pills, and full-width unclipped family cards.
- `viewport`: add rich 3D mesh tessellation for full-footprint gable roofs with overhangs and ridge trim, flush floor-to-floor RC staircases with balusters, precast concrete benches, broadleaf and palm trees in raised planters, ramps, glass railings, pad footings, and 3D beam authoring ghost solids.

### Changed

- `ribbon`: wire every Architecture, Structure, MEP, and Civil ribbon button to real parametric families, authoring tools, or code audit views with active tool highlighting.
- `fea`: align 3D displacement contours with column axial shortening, zero-at-support bay bending, and open-bay `Beam B-201` mid-span deflection (`4.2 mm`), and report flexural (`M_Ed / M_Rd`), stirrup shear (`V_Ed / V_Rd,s`), and SLS checks.

## [0.1.0] - 2026-12-06

### Added

- `aec-studio`: initial standalone pure-Rust `dioxus-native` AEC and BIM desktop studio built on `aecr 0.7`, `cadr 0.3`, `ifcr 0.3`, `femr 0.2`, `electr 0.2`, `mepr 0.2`, `zerompk 0.8`, and `sonic-rs 0.5`.
- `viewport`: add zero-readback GPU compositing (`wgpu_context::DeviceHandle` + `Paint::Resource`) with independent geometry, overlay, and camera revisions, shaded-with-edges rendering, continuous FEA displacement contours, projected 3D grid bubbles and level tags, and ortho-only linear scale bar.
- `ui`: add 68 px Icon CAD/BIM Ribbon across Structure, Architecture, MEP, and Civil disciplines, 3-tab Left Browser (`Model`/`Views`/`Coord`), multi-view Plan + 3D split, collapsible Bottom Drawer (BMD/SFD, Clashes, AI Diff, Log), zero-duplication Right Inspector, and 28 px CAD status bar.
- `authoring`: add click-to-draw tool session (`Select`, `Wall`, `Column`, `Beam`, `Measure`, `Move`, etc.) with precision `SnapEngine` snaps, `PinRegistry`, parametric starter families, Rhino-style command bar, and `Cmd+K` palette.
- `deliverables`: add ISO A3 `S-101` framing plan export (`PDF/A-2b`, `DXF`, `SVG`), virtualized 5D BOQ with BS 8666:2020 Bar Bending Schedule reconciliation, split 3D Clash Coordination with BCF 3.0 export, ISO 19650 CDE push/pull, `DRAFT_WAL` crash recovery, and 13-tool live open-session MCP server.

[Unreleased]: https://github.com/ml-rust/aec-studio/compare/v0.30.0...HEAD
[0.30.0]: https://github.com/ml-rust/aec-studio/compare/v0.29.0...v0.30.0
[0.17.0]: https://github.com/ml-rust/aec-studio/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/ml-rust/aec-studio/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/ml-rust/aec-studio/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/ml-rust/aec-studio/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/ml-rust/aec-studio/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/ml-rust/aec-studio/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/ml-rust/aec-studio/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/ml-rust/aec-studio/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/ml-rust/aec-studio/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/ml-rust/aec-studio/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/ml-rust/aec-studio/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/ml-rust/aec-studio/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/ml-rust/aec-studio/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/ml-rust/aec-studio/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/ml-rust/aec-studio/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/ml-rust/aec-studio/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/ml-rust/aec-studio/releases/tag/v0.1.0
