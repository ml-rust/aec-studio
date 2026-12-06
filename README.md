<div align="center">

# AEC Studio

<h3>Native pure-Rust AEC and BIM desktop studio. Zero Electron. Zero C++ kernels.</h3>

<p>
Interactive 3D/2D BIM authoring, zero-readback GPU compositing, live physics and code checks, 5D BOQ and BS 8666 rebar schedules, BCF 3.0 clash coordination, ISO 19650 CDE sync, and live MCP AI staging, built on <a href="https://github.com/ml-rust/aecr">aecr</a>, <a href="https://github.com/ml-rust/cadr">cadr</a>, <a href="https://github.com/ml-rust/ifcr">ifcr</a>, and <a href="https://github.com/ml-rust/numr">numr</a>.
</p>

<p>
  <a href="#screenshots"><strong>Screenshots</strong></a>
  ·
  <a href="#capabilities"><strong>Capabilities</strong></a>
  ·
  <a href="#architecture"><strong>Architecture</strong></a>
  ·
  <a href="#build"><strong>Build</strong></a>
  ·
  <a href="https://github.com/ml-rust/aecr"><strong>Engine (aecr)</strong></a>
</p>

<p>
  <a href="https://discord.gg/jBhFk9kHPg">
    <img src="https://img.shields.io/discord/1453357769720594543?label=Discord&logo=discord&logoColor=white&color=5865F2" alt="Join the Discord">
  </a>
</p>

<p>
  <a href="https://github.com/ml-rust/aec-studio/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/ml-rust/aec-studio/ci.yml?branch=main&label=ci" alt="CI status">
  </a>
  <a href="https://github.com/ml-rust/aec-studio/actions/workflows/screenshots.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/ml-rust/aec-studio/screenshots.yml?branch=main&label=screenshots" alt="Screenshots status">
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/github/license/ml-rust/aec-studio" alt="License">
  </a>
  <a href="https://github.com/ml-rust/aec-studio/stargazers">
    <img src="https://img.shields.io/github/stars/ml-rust/aec-studio?style=social" alt="GitHub stars">
  </a>
</p>

</div>

`aec-studio` is the native desktop workbench for the [aecr](https://github.com/ml-rust/aecr) AEC/BIM platform, built with `dioxus-native` and `wgpu` with no browser engine, no C++ CAD kernel, and no Python runtime.

## Capabilities

- **Zero-readback GPU viewport**: Renders directly into a persistent `wgpu` texture shared with the `dioxus-native` compositor (`Paint::Resource`) with independent geometry, overlay, and camera revisions.
- **54-family Library & multi-discipline authoring**: Searchable 4-tab Left Browser (`Model`/`Views`/`Library`/`Coord`) covering 54 parametric families across Architecture, Structure, MEP, and Civil with live click-to-place, `Ref Level` (`L01`/`L02`/`L03`/`Roof`) and rotation controls, rich 3D mesh tessellation (gable roofs with overhangs, staircases with balusters, precast benches, broadleaf/palm trees, ramps, railings, pad footings), and interactive CAD tools (`Select`, `Wall`, `Column`, `Beam`, `Measure`, `Move`, `Cmd+K` palette).
- **2D documentation and batch publishing**: Live ISO A3 plan sheets, symbolic slicing, PDF/A-2b calculation dossiers, IEC 60617 single-line diagrams, DXF R2000, and multi-sheet `TransmittalMatrix` publishing.
- **3D Rebar Cages & Eurocode 2 checks**: X-ray concrete mode rendering real 3D longitudinal bars (`B20`/`B25`) and `Shape 51` closed seismic stirrups (`B10`) from `aecr::rebar_cage::RebarCage3D`, reconciled 1:1 with BS 8666:2020 Bar Bending Schedules and coupled directly to Eurocode 2 sagging (`M_Rd+`), hogging (`M_Rd-`), stirrup shear (`V_Rd,s`), and SLS checks.
- **3D MEP, Electrical, Thermal & Civil Engineering**: Live `mepr`-sized HVAC supply ductwork, chilled water loops, fire risers, and diffusers (`ASHRAE 90.1 / MS 1525`); `mepr::thermal` 3D facade OTTV/RTTV heat-gain contours and RTS cooling load; `electr` Newton-Raphson load flow, IEC 60909 faults, 3D switchgear/busbar/trays/LEDs, and embedded IEC 60617 Single-Line Diagrams; plus `aecr-civil` triangulated TIN terrain with `0.5 m` contours, curved road corridors, earthworks cut/fill, and stormwater OSD ponds (`MSMA / HDS-5`).
- **5D cost and rebar**: Virtualized BOQ table, OOXML `.xlsx` workbooks, and BS 8666:2020 Bar Bending Schedules.
- **Coordination and AI**: Multi-discipline IFC4.3 links, stateful 3D clash detection with BCF 3.0 `.bcfzip` export, ISO 19650 CDE push/pull with borrow locks, ACID `DRAFT_WAL` crash recovery, and a 13-tool live open-session MCP server with Spatial Diff staging.

## Architecture

`aec-studio` sits at the Applications layer of the 4-layer `ml-rust` engineering stack alongside `Calibr`:

| Layer | Role | Repos / Crates |
| --- | --- | --- |
| **Applications** | End-user desktop studios | `AEC Studio` (`aec-studio`), `Calibr` (MCAD + FEA) |
| **Domain engines** | Industry formats and physics | [aecr](https://github.com/ml-rust/aecr), [ifcr](https://github.com/ml-rust/ifcr), [femr](https://github.com/ml-rust/femr), [hydr](https://github.com/ml-rust/hydr), [electr](https://github.com/ml-rust/electr), [mepr](https://github.com/ml-rust/mepr) |
| **Geometry kernel** | Exact B-Rep, NURBS, constraints, HLR, STEP | [cadr](https://github.com/ml-rust/cadr) |
| **Math & compute** | Tensors, GPU backends, solvers | [solvr](https://github.com/ml-rust/solvr), [numr](https://github.com/ml-rust/numr) |

## Screenshots

Captured on every push to `main` from the `dioxus-native` app (`18` zero-overlap views × `dark` and `light` themes = `36` PNGs on the [`screenshots`](https://github.com/ml-rust/aec-studio/tree/screenshots) branch).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-family-library.png">
  <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-family-library.png">
  <img alt="AEC Studio 54-Family Parametric Library and 3D Authoring" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-family-library.png">
</picture>

| 3D Thermal Envelope (OTTV / RTTV) | 3D Section Cutaway & Poché Caps |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-thermal-envelope.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-thermal-envelope.png"><img alt="AEC Studio 3D Thermal Envelope OTTV and RTTV" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-thermal-envelope.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-section-cut.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-section-cut.png"><img alt="AEC Studio 3D Section Cutaway and Gizmo" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-section-cut.png"></picture> |

| 3D Electrical Distribution & IEC 60617 SLD | 3D MEP Ductwork & Chilled Water Systems |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-electrical-sld.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-electrical-sld.png"><img alt="AEC Studio 3D Electrical Distribution and IEC 60617 SLD" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-electrical-sld.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-mep-systems.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-mep-systems.png"><img alt="AEC Studio 3D MEP Systems" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-mep-systems.png"></picture> |

| 3D Civil TIN Terrain, Road & OSD Pond | 3D Rebar Cage & BS 8666:2020 Schedule |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-civil-site.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-civil-site.png"><img alt="AEC Studio 3D Civil Site TIN and Corridor" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-civil-site.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-rebar-cage.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-rebar-cage.png"><img alt="AEC Studio 3D Rebar Cage and BS 8666 Schedule" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-rebar-cage.png"></picture> |

| Parametric Beam Authoring & 3D Ghost | 2D Framing Plan Sheet (ISO A3) |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-authoring-beam.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-authoring-beam.png"><img alt="AEC Studio Parametric Beam Authoring" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-authoring-beam.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-2d-sheet.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-2d-sheet.png"><img alt="AEC Studio 2D Framing Plan Sheet" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-2d-sheet.png"></picture> |

| 5D Cost BOQ & BS 8666:2020 BBS | Multi-View Plan + 3D Split |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-5d-boq-bbs.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-5d-boq-bbs.png"><img alt="AEC Studio 5D Cost BOQ and BS 8666 BBS" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-5d-boq-bbs.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-multiview-split.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-multiview-split.png"><img alt="AEC Studio Multi-View Plan and 3D Split" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-multiview-split.png"></picture> |

| AI Spatial Diff & MCP | Code Audit & Compliance |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-spatial-diff.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-spatial-diff.png"><img alt="AEC Studio AI Spatial Diff" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-spatial-diff.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-code-audit.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-code-audit.png"><img alt="AEC Studio Code Audit" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-code-audit.png"></picture> |

## Build

Requires Rust 1.95 or newer. On Linux, install `libfontconfig1-dev` and `libxkbcommon-dev`.

```bash
git clone https://github.com/ml-rust/aec-studio.git
cd aec-studio
cargo run --release --bin aec-studio
```

Run tests and headless screenshots:

```bash
cargo nextest run --all-targets
bash scripts/screenshots.sh screenshots
```

For local development against an adjacent `../aecr` checkout, copy `.cargo/config.toml.example` to `.cargo/config.toml`.

## License

Apache License 2.0. See [LICENSE](LICENSE).
