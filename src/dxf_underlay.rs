//! Lightweight pure-Rust 2D DXF tracing underlay parser (`LINE`, `LWPOLYLINE`, `CIRCLE`, `ARC`).

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use crate::error::AppError;

const CIRCLE_SEGMENTS: usize = 32;
const MIN_ARC_SEGMENTS: usize = 4;
const MAX_ARC_SEGMENTS: usize = 32;
const DEFAULT_UNDERLAY_OPACITY: f32 = 0.45;

/// Coordinate length units used by a 2D DXF drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DxfUnits {
    /// Coordinates are authored in meters (`$INSUNITS = 6`).
    #[default]
    Meters,
    /// Coordinates are authored in millimeters (`$INSUNITS = 4`).
    Millimeters,
}

impl DxfUnits {
    /// Multiplicative scale factor converting coordinates in this unit to world meters.
    #[must_use]
    pub const fn to_meters_scale(self) -> f64 {
        match self {
            Self::Meters => 1.0,
            Self::Millimeters => 0.001,
        }
    }
}

/// Single tessellated 2D segment in world meters extracted from a DXF underlay entity.
#[derive(Debug, Clone, PartialEq)]
pub struct DxfUnderlaySegment {
    /// Start point `[x, y]` in world meters.
    pub start: [f64; 2],
    /// End point `[x, y]` in world meters.
    pub end: [f64; 2],
    /// Source DXF layer name (group code `8`).
    pub layer: String,
}

/// Pure-Rust 2D DXF CAD tracing underlay rendered behind live plan elements.
#[derive(Debug, Clone, PartialEq)]
pub struct DxfUnderlay {
    /// Display name or filename of the loaded DXF underlay.
    pub name: String,
    /// Resolved coordinate units applied during parsing.
    pub units: DxfUnits,
    /// Whether the underlay is currently visible in the 2D plan viewport.
    pub visible: bool,
    /// Stroke opacity in `[0.05, 1.0]`.
    pub opacity: f32,
    /// Per-layer visibility toggles keyed by DXF layer name.
    pub layer_visibility: BTreeMap<String, bool>,
    /// Tessellated 2D underlay segments in world meters.
    pub segments: Vec<DxfUnderlaySegment>,
}

impl DxfUnderlay {
    /// Parses an ASCII DXF payload into a [`DxfUnderlay`], supporting `LINE`, `LWPOLYLINE`,
    /// `CIRCLE`, and `ARC` entities in meters or millimeters.
    ///
    /// When the DXF `HEADER` defines `$INSUNITS` (`4` = mm, `6` = m), that unit overrides
    /// `default_units`.
    pub fn parse(
        source: &str,
        name: impl Into<String>,
        default_units: DxfUnits,
    ) -> Result<Self, AppError> {
        let pairs = read_group_pairs(source)?;
        let units = detect_insunits(&pairs).unwrap_or(default_units);
        let scale = units.to_meters_scale();

        let mut segments = Vec::new();
        let mut layer_visibility = BTreeMap::new();

        let mut in_entities = false;
        let mut idx = 0usize;
        while idx < pairs.len() {
            let (code, value) = pairs[idx];
            if code == 0 && value.eq_ignore_ascii_case("SECTION") {
                if idx + 1 < pairs.len()
                    && pairs[idx + 1].0 == 2
                    && pairs[idx + 1].1.eq_ignore_ascii_case("ENTITIES")
                {
                    in_entities = true;
                    idx += 2;
                    continue;
                }
                idx += 1;
                continue;
            }
            if code == 0 && value.eq_ignore_ascii_case("ENDSEC") {
                in_entities = false;
                idx += 1;
                continue;
            }
            if !in_entities || code != 0 {
                idx += 1;
                continue;
            }

            let entity_type = value;
            let start_idx = idx + 1;
            let mut end_idx = start_idx;
            while end_idx < pairs.len() && pairs[end_idx].0 != 0 {
                end_idx += 1;
            }
            let body = &pairs[start_idx..end_idx];

            if entity_type.eq_ignore_ascii_case("LINE") {
                parse_line_entity(body, scale, &mut segments, &mut layer_visibility);
            } else if entity_type.eq_ignore_ascii_case("LWPOLYLINE") {
                parse_lwpolyline_entity(body, scale, &mut segments, &mut layer_visibility);
            } else if entity_type.eq_ignore_ascii_case("CIRCLE") {
                parse_circle_entity(body, scale, &mut segments, &mut layer_visibility);
            } else if entity_type.eq_ignore_ascii_case("ARC") {
                parse_arc_entity(body, scale, &mut segments, &mut layer_visibility);
            }

            idx = end_idx;
        }

        Ok(Self {
            name: name.into(),
            units,
            visible: true,
            opacity: DEFAULT_UNDERLAY_OPACITY,
            layer_visibility,
            segments,
        })
    }

    /// Returns an iterator over segments belonging to currently enabled layers when the underlay
    /// itself is visible.
    pub fn visible_segments(&self) -> impl Iterator<Item = &DxfUnderlaySegment> {
        let visible = self.visible;
        self.segments.iter().filter(move |seg| {
            visible
                && self
                    .layer_visibility
                    .get(&seg.layer)
                    .copied()
                    .unwrap_or(true)
        })
    }

    /// Sets visibility for a specific DXF layer name.
    pub fn set_layer_visible(&mut self, layer: &str, visible: bool) {
        self.layer_visibility.insert(layer.to_owned(), visible);
    }

    /// Sets the underlay stroke opacity clamped to `[0.05, 1.0]`.
    pub fn set_opacity(&mut self, opacity: f32) {
        if opacity.is_finite() {
            self.opacity = opacity.clamp(0.05, 1.0);
        }
    }

    /// Builds a deterministic 2D architectural floor-plan DXF underlay aligned with the
    /// `Meridian Office` `18 m × 12 m` structural footprint (partitions, lobby rotunda, and
    /// door swings).
    pub fn demo_architectural_underlay() -> Result<Self, AppError> {
        Self::parse(
            DEMO_ARCHITECTURAL_DXF,
            "meridian-arch-underlay.dxf",
            DxfUnits::Meters,
        )
    }
}

fn read_group_pairs(source: &str) -> Result<Vec<(i32, &str)>, AppError> {
    let mut lines = source.lines();
    let mut pairs = Vec::new();
    while let Some(code_line) = lines.next() {
        let trimmed_code = code_line.trim();
        if trimmed_code.is_empty() {
            continue;
        }
        let Some(value_line) = lines.next() else {
            return Err(AppError::InvalidInput(
                "truncated DXF input: missing value line after group code".to_owned(),
            ));
        };
        let code = trimmed_code.parse::<i32>().map_err(|_| {
            AppError::InvalidInput(format!("invalid DXF group code '{trimmed_code}'"))
        })?;
        pairs.push((code, value_line.trim()));
    }
    Ok(pairs)
}

fn detect_insunits(pairs: &[(i32, &str)]) -> Option<DxfUnits> {
    for window in pairs.windows(2) {
        if window[0].0 == 9 && window[0].1.eq_ignore_ascii_case("$INSUNITS") && window[1].0 == 70 {
            match window[1].1.parse::<i32>().ok() {
                Some(4) => return Some(DxfUnits::Millimeters),
                Some(6) => return Some(DxfUnits::Meters),
                _ => {}
            }
        }
    }
    None
}

fn record_layer(layers: &mut BTreeMap<String, bool>, layer: &str) {
    layers.entry(layer.to_owned()).or_insert(true);
}

fn parse_f64(raw: &str) -> Option<f64> {
    raw.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_line_entity(
    body: &[(i32, &str)],
    scale: f64,
    out: &mut Vec<DxfUnderlaySegment>,
    layers: &mut BTreeMap<String, bool>,
) {
    let mut layer = "0";
    let mut x1 = None;
    let mut y1 = None;
    let mut x2 = None;
    let mut y2 = None;

    for &(code, val) in body {
        match code {
            8 if !val.is_empty() => layer = val,
            10 => x1 = parse_f64(val),
            20 => y1 = parse_f64(val),
            11 => x2 = parse_f64(val),
            21 => y2 = parse_f64(val),
            _ => {}
        }
    }

    if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (x1, y1, x2, y2) {
        let p0 = [x1 * scale, y1 * scale];
        let p1 = [x2 * scale, y2 * scale];
        if (p1[0] - p0[0]).hypot(p1[1] - p0[1]) > 1e-9 {
            record_layer(layers, layer);
            out.push(DxfUnderlaySegment {
                start: p0,
                end: p1,
                layer: layer.to_owned(),
            });
        }
    }
}

fn parse_lwpolyline_entity(
    body: &[(i32, &str)],
    scale: f64,
    out: &mut Vec<DxfUnderlaySegment>,
    layers: &mut BTreeMap<String, bool>,
) {
    let mut layer = "0";
    let mut closed = false;
    let mut vertices: Vec<[f64; 2]> = Vec::new();
    let mut pending_x: Option<f64> = None;

    for &(code, val) in body {
        match code {
            8 if !val.is_empty() => layer = val,
            70 => {
                if let Ok(flags) = val.parse::<i32>() {
                    closed = (flags & 1) != 0;
                }
            }
            10 => {
                pending_x = parse_f64(val);
            }
            20 => {
                if let (Some(x), Some(y)) = (pending_x.take(), parse_f64(val)) {
                    vertices.push([x * scale, y * scale]);
                }
            }
            _ => {}
        }
    }

    if vertices.len() < 2 {
        return;
    }

    record_layer(layers, layer);
    for pair in vertices.windows(2) {
        let p0 = pair[0];
        let p1 = pair[1];
        if (p1[0] - p0[0]).hypot(p1[1] - p0[1]) > 1e-9 {
            out.push(DxfUnderlaySegment {
                start: p0,
                end: p1,
                layer: layer.to_owned(),
            });
        }
    }

    if closed
        && let (Some(&last), Some(&first)) = (vertices.last(), vertices.first())
        && (first[0] - last[0]).hypot(first[1] - last[1]) > 1e-9
    {
        out.push(DxfUnderlaySegment {
            start: last,
            end: first,
            layer: layer.to_owned(),
        });
    }
}

fn parse_circle_entity(
    body: &[(i32, &str)],
    scale: f64,
    out: &mut Vec<DxfUnderlaySegment>,
    layers: &mut BTreeMap<String, bool>,
) {
    let mut layer = "0";
    let mut cx = None;
    let mut cy = None;
    let mut radius = None;

    for &(code, val) in body {
        match code {
            8 if !val.is_empty() => layer = val,
            10 => cx = parse_f64(val),
            20 => cy = parse_f64(val),
            40 => radius = parse_f64(val),
            _ => {}
        }
    }

    if let (Some(cx), Some(cy), Some(r)) = (cx, cy, radius)
        && r > 1e-9
    {
        let c = [cx * scale, cy * scale];
        let r_m = r * scale;
        record_layer(layers, layer);
        for i in 0..CIRCLE_SEGMENTS {
            let a0 = TAU * (i as f64) / (CIRCLE_SEGMENTS as f64);
            let a1 = TAU * ((i + 1) as f64) / (CIRCLE_SEGMENTS as f64);
            out.push(DxfUnderlaySegment {
                start: [c[0] + r_m * a0.cos(), c[1] + r_m * a0.sin()],
                end: [c[0] + r_m * a1.cos(), c[1] + r_m * a1.sin()],
                layer: layer.to_owned(),
            });
        }
    }
}

fn parse_arc_entity(
    body: &[(i32, &str)],
    scale: f64,
    out: &mut Vec<DxfUnderlaySegment>,
    layers: &mut BTreeMap<String, bool>,
) {
    let mut layer = "0";
    let mut cx = None;
    let mut cy = None;
    let mut radius = None;
    let mut start_deg = None;
    let mut end_deg = None;

    for &(code, val) in body {
        match code {
            8 if !val.is_empty() => layer = val,
            10 => cx = parse_f64(val),
            20 => cy = parse_f64(val),
            40 => radius = parse_f64(val),
            50 => start_deg = parse_f64(val),
            51 => end_deg = parse_f64(val),
            _ => {}
        }
    }

    if let (Some(cx), Some(cy), Some(r), Some(s_deg), Some(e_deg)) =
        (cx, cy, radius, start_deg, end_deg)
        && r > 1e-9
    {
        let mut sweep_deg = e_deg - s_deg;
        while sweep_deg <= 0.0 {
            sweep_deg += 360.0;
        }
        let steps = ((sweep_deg / 360.0) * (MAX_ARC_SEGMENTS as f64))
            .ceil()
            .clamp(MIN_ARC_SEGMENTS as f64, MAX_ARC_SEGMENTS as f64) as usize;
        let c = [cx * scale, cy * scale];
        let r_m = r * scale;
        let start_rad = s_deg.to_radians();
        let sweep_rad = sweep_deg.to_radians();
        record_layer(layers, layer);
        for i in 0..steps {
            let a0 = start_rad + sweep_rad * (i as f64) / (steps as f64);
            let a1 = start_rad + sweep_rad * ((i + 1) as f64) / (steps as f64);
            out.push(DxfUnderlaySegment {
                start: [c[0] + r_m * a0.cos(), c[1] + r_m * a0.sin()],
                end: [c[0] + r_m * a1.cos(), c[1] + r_m * a1.sin()],
                layer: layer.to_owned(),
            });
        }
    }
}

const DEMO_ARCHITECTURAL_DXF: &str = "\
0
SECTION
2
HEADER
9
$INSUNITS
70
6
0
ENDSEC
0
SECTION
2
ENTITIES
0
LWPOLYLINE
8
A-WALL
70
1
10
-0.25
20
-0.25
10
18.25
20
-0.25
10
18.25
20
12.25
10
-0.25
20
12.25
0
LINE
8
A-WALL
10
6.0
20
0.0
11
6.0
21
6.0
0
LINE
8
A-WALL
10
12.0
20
0.0
11
12.0
21
12.0
0
LINE
8
A-WALL
10
0.0
20
6.0
11
12.0
21
6.0
0
CIRCLE
8
A-FURN
10
9.0
20
3.0
40
1.2
0
ARC
8
A-DOOR
10
6.0
20
2.0
40
0.9
50
0.0
51
90.0
0
ENDSEC
0
EOF
";

#[cfg(test)]
mod tests {
    use super::{DxfUnderlay, DxfUnits};
    use crate::error::AppError;

    #[test]
    fn dxf_underlay_parses_lines_polylines_and_circles_accurately() -> Result<(), AppError> {
        let dxf_mm = "\
0
SECTION
2
HEADER
9
$INSUNITS
70
4
0
ENDSEC
0
SECTION
2
ENTITIES
0
LINE
8
A-WALL
10
0
20
0
11
6000
21
0
0
LWPOLYLINE
8
A-CORE
70
1
10
0
20
0
10
4000
20
0
10
4000
20
3000
10
0
20
3000
0
CIRCLE
8
A-COL
10
2000
20
1500
40
500
0
ARC
8
A-DOOR
10
1000
20
0
40
900
50
0
51
90
0
ENDSEC
0
EOF
";

        let mut underlay = DxfUnderlay::parse(dxf_mm, "floor-01.dxf", DxfUnits::Meters)?;
        assert_eq!(underlay.units, DxfUnits::Millimeters);
        assert!(underlay.visible);
        assert_eq!(underlay.layer_visibility.len(), 4);

        // 1 LINE + 4 closed LWPOLYLINE edges + 32 CIRCLE chords + 8 ARC chords = 45 segments.
        let line_segs: Vec<_> = underlay
            .segments
            .iter()
            .filter(|s| s.layer == "A-WALL")
            .collect();
        assert_eq!(line_segs.len(), 1);
        assert!((line_segs[0].start[0] - 0.0).abs() < 1e-9);
        assert!((line_segs[0].end[0] - 6.0).abs() < 1e-9);

        let poly_segs: Vec<_> = underlay
            .segments
            .iter()
            .filter(|s| s.layer == "A-CORE")
            .collect();
        assert_eq!(poly_segs.len(), 4);
        assert!((poly_segs[3].end[0] - 0.0).abs() < 1e-9);
        assert!((poly_segs[3].end[1] - 0.0).abs() < 1e-9);

        let circle_segs: Vec<_> = underlay
            .segments
            .iter()
            .filter(|s| s.layer == "A-COL")
            .collect();
        assert_eq!(circle_segs.len(), 32);
        for seg in &circle_segs {
            let r0 = (seg.start[0] - 2.0).hypot(seg.start[1] - 1.5);
            let r1 = (seg.end[0] - 2.0).hypot(seg.end[1] - 1.5);
            assert!((r0 - 0.5).abs() < 1e-9);
            assert!((r1 - 0.5).abs() < 1e-9);
        }

        let arc_segs: Vec<_> = underlay
            .segments
            .iter()
            .filter(|s| s.layer == "A-DOOR")
            .collect();
        assert!(arc_segs.len() >= 4);
        assert!((arc_segs[0].start[0] - 1.9).abs() < 1e-9);
        assert!((arc_segs[0].start[1] - 0.0).abs() < 1e-9);
        if let Some(last) = arc_segs.last() {
            assert!((last.end[0] - 1.0).abs() < 1e-9);
            assert!((last.end[1] - 0.9).abs() < 1e-9);
        }

        // Layer visibility toggle hides only that layer.
        let total_visible = underlay.visible_segments().count();
        underlay.set_layer_visible("A-COL", false);
        assert_eq!(underlay.visible_segments().count(), total_visible - 32);

        // Master visibility toggle hides all segments.
        underlay.visible = false;
        assert_eq!(underlay.visible_segments().count(), 0);
        Ok(())
    }
}
