<div align="center">

# aec-studio

<h3>Pure-Rust AEC/BIM desktop studio built on aecr, cadr, and dioxus-native.</h3>

<p>
  <a href="#screenshots"><strong>Screenshots</strong></a>
  ·
  <a href="#architecture"><strong>Architecture</strong></a>
  ·
  <a href="#build"><strong>Build</strong></a>
</p>

<p>
  <a href="https://github.com/ml-rust/aec-studio/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/ml-rust/aec-studio/ci.yml?branch=main&label=ci" alt="CI status">
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/github/license/ml-rust/aec-studio" alt="License">
  </a>
</p>

</div>

`aec-studio` is the native desktop workbench for the [aecr](https://github.com/ml-rust/aecr) AEC/BIM platform. It renders interactive 3D/2D viewports, 5D Bill of Quantities, code compliance audits, AI spatial diffs, clash coordination, and ISO 19650 CDE workflows using `dioxus-native` and `wgpu` with no browser engine or Python runtime.

## Architecture

`aec-studio` sits at the application layer of the 4-layer `ml-rust` engineering stack:

| Layer | Crates | Role |
| --- | --- | --- |
| Application | `aec-studio` | Native `dioxus-native` desktop workbench, command palette, live Studio MCP server |
| Domain Engine | `aecr` (`aecr-pig`, `aecr-arch`, `aecr-cost`, `aecr-draw`, `aecr-sync`, `aecr-ai`, `aecr-view`) | Parametric graph, BOQ, 2D sheets, ISO 19650 sync, AI tools, `wgpu` viewport |
| Engineering Kernels | `cadr`, `ifcr`, `femr`, `electr`, `mepr`, `hydr` | 3D CAD, IFC4/IFC4.3, FEA, power systems, HVAC/piping, hydraulics |
| Numerical Core | `numr`, `solvr` | GPU/CPU tensors, linear algebra, optimization, ODE/PDE solvers |

## Screenshots

Captured on every push to `main` from the `dioxus-native` app (`dark` and `light` themes on the [`screenshots`](https://github.com/ml-rust/aec-studio/tree/screenshots) branch).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-3d-model.png">
  <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-3d-model.png">
  <img alt="AEC Studio 3D Model" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-3d-model.png">
</picture>

| 2D Plan Sheet (ISO A3) | AI Spatial Diff & MCP |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-2d-sheet.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-2d-sheet.png"><img alt="AEC Studio 2D Plan Sheet" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-2d-sheet.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-ai-diff.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-ai-diff.png"><img alt="AEC Studio AI Spatial Diff" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-ai-diff.png"></picture> |

| 5D Cost BOQ | Sync & ISO 19650 CDE |
| --- | --- |
| <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-5d-boq.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-5d-boq.png"><img alt="AEC Studio 5D Cost BOQ" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-5d-boq.png"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-sync-cde.png"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/light/studio-sync-cde.png"><img alt="AEC Studio Sync and CDE" src="https://raw.githubusercontent.com/ml-rust/aec-studio/screenshots/dark/studio-sync-cde.png"></picture> |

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
