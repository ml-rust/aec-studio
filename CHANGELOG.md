# Changelog

All notable changes to `aec-studio` are documented in this file.

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
`aec-studio` uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/ml-rust/aec-studio/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/ml-rust/aec-studio/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/ml-rust/aec-studio/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/ml-rust/aec-studio/releases/tag/v0.1.0
