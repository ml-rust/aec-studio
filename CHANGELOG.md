# Changelog

## 0.1.0

- `aec-studio`: initial standalone pure-Rust `dioxus-native` AEC and BIM desktop studio built on `aecr 0.7`, `cadr 0.3`, `ifcr 0.3`, `femr 0.2`, `electr 0.2`, `mepr 0.2`, `zerompk 0.8`, and `sonic-rs 0.5`.
- `viewport`: add zero-readback GPU compositing (`wgpu_context::DeviceHandle` + `Paint::Resource`) with independent geometry, overlay, and camera revisions, shaded-with-edges rendering, continuous FEA displacement contours, projected 3D grid bubbles and level tags, and ortho-only linear scale bar.
- `ui`: add 68 px Icon CAD/BIM Ribbon across Structure, Architecture, MEP, and Civil disciplines, 3-tab Left Browser (`Model`/`Views`/`Coord`), multi-view Plan + 3D split, collapsible Bottom Drawer (BMD/SFD, Clashes, AI Diff, Log), zero-duplication Right Inspector, and 28 px CAD status bar.
- `authoring`: add click-to-draw tool session (`Select`, `Wall`, `Column`, `Beam`, `Measure`, `Move`, etc.) with precision `SnapEngine` snaps, `PinRegistry`, parametric starter families, Rhino-style command bar, and `Cmd+K` palette.
- `deliverables`: add ISO A3 `S-101` framing plan export (`PDF/A-2b`, `DXF`, `SVG`), virtualized 5D BOQ with BS 8666:2020 Bar Bending Schedule reconciliation, split 3D Clash Coordination with BCF 3.0 export, ISO 19650 CDE push/pull, `DRAFT_WAL` crash recovery, and 13-tool live open-session MCP server.
