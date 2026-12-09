//! Global CAD display-unit system, length formatting, and SI meter parsing.
//!
//! All Parametric Intent Graph (PIG) coordinates and dimensions remain canonical SI `f64` meters;
//! this module converts strictly at display and user-input boundaries.

use std::borrow::Cow;

use crate::error::AppError;

const MM_PER_METER: f64 = 1000.0;
const CM_PER_METER: f64 = 100.0;
const METERS_PER_INCH: f64 = 0.0254;
const METERS_PER_FOOT: f64 = 0.3048;
const INCHES_PER_FOOT: u64 = 12;
const SIXTEENTHS_PER_INCH: u64 = 16;

/// Global engineering display-unit system controlling coordinate readouts and inspector inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DisplayUnitSystem {
    /// Millimeters (`mm`), integer-rounded for standard metric BIM drafting.
    #[default]
    Mm,
    /// Centimeters (`cm`).
    Cm,
    /// Meters (`m`), 2-decimal architectural readout.
    M,
    /// Architectural feet and fractional inches (`12' 6"`).
    FtIn,
    /// Decimal feet (`12.50 ft`).
    DecimalFt,
}

impl DisplayUnitSystem {
    /// All supported display-unit systems in status-bar cycle order.
    pub const ALL: [Self; 5] = [Self::Mm, Self::Cm, Self::M, Self::FtIn, Self::DecimalFt];

    /// Stable lowercase identifier persisted in engine snapshots (`"mm"`, `"cm"`, `"m"`, `"ft-in"`, `"dec-ft"`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::FtIn => "ft-in",
            Self::DecimalFt => "dec-ft",
        }
    }

    /// Compact label displayed on the bottom status-bar unit switcher pill.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        self.code()
    }

    /// Returns the next [`DisplayUnitSystem`] in [`Self::ALL`] cycle order.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Mm => Self::Cm,
            Self::Cm => Self::M,
            Self::M => Self::FtIn,
            Self::FtIn => Self::DecimalFt,
            Self::DecimalFt => Self::Mm,
        }
    }

    /// Parses a unit-system code string case-insensitively (`"mm"`, `"cm"`, `"m"`, `"ft-in"`, `"dec-ft"`).
    #[must_use]
    pub fn from_code(raw: &str) -> Option<Self> {
        const ALIASES: &[(&str, DisplayUnitSystem)] = &[
            ("mm", DisplayUnitSystem::Mm),
            ("millimeter", DisplayUnitSystem::Mm),
            ("millimeters", DisplayUnitSystem::Mm),
            ("cm", DisplayUnitSystem::Cm),
            ("centimeter", DisplayUnitSystem::Cm),
            ("centimeters", DisplayUnitSystem::Cm),
            ("m", DisplayUnitSystem::M),
            ("meter", DisplayUnitSystem::M),
            ("meters", DisplayUnitSystem::M),
            ("ft-in", DisplayUnitSystem::FtIn),
            ("ft_in", DisplayUnitSystem::FtIn),
            ("ftin", DisplayUnitSystem::FtIn),
            ("imperial", DisplayUnitSystem::FtIn),
            ("dec-ft", DisplayUnitSystem::DecimalFt),
            ("dec_ft", DisplayUnitSystem::DecimalFt),
            ("decft", DisplayUnitSystem::DecimalFt),
            ("ft", DisplayUnitSystem::DecimalFt),
            ("feet", DisplayUnitSystem::DecimalFt),
        ];
        let trimmed = raw.trim();
        ALIASES
            .iter()
            .find_map(|&(alias, sys)| trimmed.eq_ignore_ascii_case(alias).then_some(sys))
    }
}

fn normalize_zero_f64(value: f64) -> f64 {
    if value.abs() < 1e-12 { 0.0 } else { value }
}

fn format_trimmed_decimals(value: f64, decimals: usize) -> String {
    let clean = normalize_zero_f64(value);
    let formatted = format!("{clean:.decimals$}");
    if !formatted.contains('.') {
        return formatted;
    }
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

fn format_feet_inches(meters: f64) -> String {
    let clean = normalize_zero_f64(meters);
    let sign = if clean < 0.0 { "-" } else { "" };
    let abs_inches = (clean.abs() / METERS_PER_INCH).max(0.0);
    let total_sixteenths = (abs_inches * SIXTEENTHS_PER_INCH as f64).round() as u64;
    if total_sixteenths == 0 {
        return "0' 0\"".to_owned();
    }
    let sixteenths_per_foot = INCHES_PER_FOOT * SIXTEENTHS_PER_INCH;
    let feet = total_sixteenths / sixteenths_per_foot;
    let rem_sixteenths = total_sixteenths % sixteenths_per_foot;
    let whole_inches = rem_sixteenths / SIXTEENTHS_PER_INCH;
    let frac = rem_sixteenths % SIXTEENTHS_PER_INCH;
    if frac == 0 {
        format!("{sign}{feet}' {whole_inches}\"")
    } else {
        let div = gcd_u64(frac, SIXTEENTHS_PER_INCH);
        let num = frac / div;
        let den = SIXTEENTHS_PER_INCH / div;
        if whole_inches == 0 {
            format!("{sign}{feet}' {num}/{den}\"")
        } else {
            format!("{sign}{feet}' {whole_inches} {num}/{den}\"")
        }
    }
}

/// Formats an SI length in `meters` with an explicit unit label in `sys` for readouts.
#[must_use]
pub fn format_length_si(meters: f64, sys: DisplayUnitSystem) -> String {
    if !meters.is_finite() {
        return "—".to_owned();
    }
    let clean = normalize_zero_f64(meters);
    match sys {
        DisplayUnitSystem::Mm => {
            let mm = clean * MM_PER_METER;
            if (mm - mm.round()).abs() < 1e-4 {
                format!("{} mm", mm.round() as i64)
            } else {
                format!("{} mm", format_trimmed_decimals(mm, 2))
            }
        }
        DisplayUnitSystem::Cm => {
            let cm = clean * CM_PER_METER;
            format!("{} cm", format_trimmed_decimals(cm, 2))
        }
        DisplayUnitSystem::M => format!("{clean:.2} m"),
        DisplayUnitSystem::FtIn => format_feet_inches(clean),
        DisplayUnitSystem::DecimalFt => {
            let ft = normalize_zero_f64(clean / METERS_PER_FOOT);
            format!("{ft:.2} ft")
        }
    }
}

/// Formats an SI length in `meters` for editable inspector input fields in `sys`.
///
/// Decimal systems (`mm`, `cm`, `m`, `dec-ft`) omit redundant unit suffixes so compact inputs stay
/// crisp; `ft-in` preserves `'` / `"` notation so edits round-trip unambiguously.
#[must_use]
pub fn format_input_si(meters: f64, sys: DisplayUnitSystem) -> String {
    if !meters.is_finite() {
        return "0".to_owned();
    }
    let clean = normalize_zero_f64(meters);
    match sys {
        DisplayUnitSystem::Mm => {
            let mm = clean * MM_PER_METER;
            if (mm - mm.round()).abs() < 1e-4 {
                format!("{}", mm.round() as i64)
            } else {
                format_trimmed_decimals(mm, 3)
            }
        }
        DisplayUnitSystem::Cm => format_trimmed_decimals(clean * CM_PER_METER, 3),
        DisplayUnitSystem::M => format!("{clean:.2}"),
        DisplayUnitSystem::FtIn => format_feet_inches(clean),
        DisplayUnitSystem::DecimalFt => {
            let ft = normalize_zero_f64(clean / METERS_PER_FOOT);
            format!("{ft:.2}")
        }
    }
}

fn parse_non_negative_f64(raw: &str, original: &str) -> Result<f64, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "invalid length '{original}': missing numeric value"
        )));
    }
    let val: f64 = trimmed.parse().map_err(|_| {
        AppError::InvalidInput(format!("invalid length '{original}': expected number"))
    })?;
    if !val.is_finite() || val < 0.0 {
        return Err(AppError::InvalidInput(format!(
            "invalid length '{original}': numeric value must be finite and non-negative"
        )));
    }
    Ok(val)
}

fn parse_fraction(raw: &str, original: &str) -> Result<f64, AppError> {
    let Some((num_s, den_s)) = raw.split_once('/') else {
        return parse_non_negative_f64(raw, original);
    };
    if den_s.contains('/') {
        return Err(AppError::InvalidInput(format!(
            "invalid length '{original}': malformed fraction"
        )));
    }
    let num = parse_non_negative_f64(num_s, original)?;
    let den = parse_non_negative_f64(den_s, original)?;
    if den <= 0.0 {
        return Err(AppError::InvalidInput(format!(
            "invalid length '{original}': fraction denominator must be > 0"
        )));
    }
    Ok(num / den)
}

fn parse_inches_expr(raw: &str, original: &str) -> Result<f64, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0.0);
    }
    let mut parts = trimmed.split_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some(single), None, None) => {
            if let Some((whole, frac)) = single.split_once('-')
                && frac.contains('/')
            {
                let w = parse_non_negative_f64(whole, original)?;
                let f = parse_fraction(frac, original)?;
                return Ok(w + f);
            }
            parse_fraction(single, original)
        }
        (Some(whole), Some(frac), None) if frac.contains('/') => {
            let w = parse_non_negative_f64(whole, original)?;
            let f = parse_fraction(frac, original)?;
            Ok(w + f)
        }
        _ => Err(AppError::InvalidInput(format!(
            "invalid length '{original}': malformed inches expression"
        ))),
    }
}

fn normalize_imperial_tokens(raw: &str) -> Cow<'_, str> {
    const KEYWORDS: &[(&str, char)] = &[
        ("feet", '\''),
        ("foot", '\''),
        ("ft", '\''),
        ("inches", '"'),
        ("inch", '"'),
        ("in", '"'),
    ];
    let bytes = raw.as_bytes();
    let mut out: Option<String> = None;
    let mut copied_until = 0;
    let mut i = 0;
    while i < bytes.len() {
        let rest = &raw[i..];
        let word_match = KEYWORDS.iter().copied().find(|&(kw, _)| {
            let Some(head) = rest.as_bytes().get(..kw.len()) else {
                return false;
            };
            if !head.eq_ignore_ascii_case(kw.as_bytes()) {
                return false;
            }
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphabetic();
            let after_idx = i + kw.len();
            let next_ok = after_idx >= bytes.len() || !bytes[after_idx].is_ascii_alphabetic();
            prev_ok && next_ok
        });
        if let Some((kw, symbol)) = word_match {
            let buf = out.get_or_insert_with(|| String::with_capacity(raw.len()));
            buf.push_str(&raw[copied_until..i]);
            buf.push(symbol);
            i += kw.len();
            copied_until = i;
        } else if let Some(ch) = rest.chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&raw[copied_until..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(raw),
    }
}

fn strip_suffix_ascii_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let split = s.len().checked_sub(suffix.len())?;
    let (head, tail) = s.split_at_checked(split)?;
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

/// Parses a user-entered length string into canonical SI meters (`f64`).
///
/// Supports explicit unit suffixes (`mm`, `cm`, `m`, `'`, `"`, `ft`, `in`), compound
/// feet-and-inches (`12' 6"`, `12'-6 1/2"`), and bare numbers interpreted under `default_sys`.
pub fn parse_length_to_si(raw: &str, default_sys: DisplayUnitSystem) -> Result<f64, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "length input cannot be empty".to_owned(),
        ));
    }

    let without_commas: Cow<'_, str> = if trimmed.contains(',') {
        Cow::Owned(trimmed.chars().filter(|&c| c != ',').collect())
    } else {
        Cow::Borrowed(trimmed)
    };
    let (sign, unsigned_raw) = if let Some(rest) = without_commas.strip_prefix('-') {
        (-1.0_f64, rest.trim_start())
    } else if let Some(rest) = without_commas.strip_prefix('+') {
        (1.0_f64, rest.trim_start())
    } else {
        (1.0_f64, without_commas.as_ref())
    };
    if unsigned_raw.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "invalid length '{trimmed}': missing numeric value"
        )));
    }

    let imperial_norm = normalize_imperial_tokens(unsigned_raw);
    if imperial_norm.contains('\'') || imperial_norm.contains('"') {
        let meters_abs = if let Some((feet_part, inch_part)) = imperial_norm.split_once('\'') {
            if inch_part.contains('\'') {
                return Err(AppError::InvalidInput(format!(
                    "invalid length '{trimmed}': multiple feet markers"
                )));
            }
            let feet = parse_non_negative_f64(feet_part, trimmed)?;
            let inch_clean = inch_part.trim().trim_start_matches('-').trim();
            let inches = if inch_clean.is_empty() {
                0.0
            } else {
                let stripped = inch_clean.strip_suffix('"').unwrap_or(inch_clean).trim();
                if stripped.contains('"') {
                    return Err(AppError::InvalidInput(format!(
                        "invalid length '{trimmed}': multiple inch markers"
                    )));
                }
                parse_inches_expr(stripped, trimmed)?
            };
            feet * METERS_PER_FOOT + inches * METERS_PER_INCH
        } else {
            let Some(inch_only) = imperial_norm.trim().strip_suffix('"') else {
                return Err(AppError::InvalidInput(format!(
                    "invalid length '{trimmed}': malformed inch notation"
                )));
            };
            if inch_only.contains('"') {
                return Err(AppError::InvalidInput(format!(
                    "invalid length '{trimmed}': multiple inch markers"
                )));
            }
            let inches = parse_inches_expr(inch_only, trimmed)?;
            inches * METERS_PER_INCH
        };
        let result = normalize_zero_f64(sign * meters_abs);
        if !result.is_finite() {
            return Err(AppError::InvalidInput(format!(
                "invalid length '{trimmed}': non-finite value"
            )));
        }
        return Ok(result);
    }

    let (num_str, factor) = if let Some(s) = strip_suffix_ascii_ci(unsigned_raw, "millimeters")
        .or_else(|| strip_suffix_ascii_ci(unsigned_raw, "millimeter"))
        .or_else(|| strip_suffix_ascii_ci(unsigned_raw, "mm"))
    {
        (s, 0.001)
    } else if let Some(s) = strip_suffix_ascii_ci(unsigned_raw, "centimeters")
        .or_else(|| strip_suffix_ascii_ci(unsigned_raw, "centimeter"))
        .or_else(|| strip_suffix_ascii_ci(unsigned_raw, "cm"))
    {
        (s, 0.01)
    } else if let Some(s) = strip_suffix_ascii_ci(unsigned_raw, "meters")
        .or_else(|| strip_suffix_ascii_ci(unsigned_raw, "meter"))
        .or_else(|| strip_suffix_ascii_ci(unsigned_raw, "m"))
    {
        (s, 1.0)
    } else {
        let default_factor = match default_sys {
            DisplayUnitSystem::Mm => 0.001,
            DisplayUnitSystem::Cm => 0.01,
            DisplayUnitSystem::M => 1.0,
            DisplayUnitSystem::FtIn | DisplayUnitSystem::DecimalFt => METERS_PER_FOOT,
        };
        (unsigned_raw, default_factor)
    };

    let magnitude = parse_non_negative_f64(num_str, trimmed)?;
    let meters = normalize_zero_f64(sign * magnitude * factor);
    if !meters.is_finite() {
        return Err(AppError::InvalidInput(format!(
            "invalid length '{trimmed}': non-finite value"
        )));
    }
    Ok(meters)
}

#[cfg(test)]
mod tests {
    use super::{DisplayUnitSystem, format_input_si, format_length_si, parse_length_to_si};
    use crate::error::AppError;
    use crate::state::AppState;

    #[test]
    fn unit_system_cycle_and_codes_match_expected_variants() {
        assert_eq!(DisplayUnitSystem::ALL.len(), 5);
        assert_eq!(DisplayUnitSystem::default(), DisplayUnitSystem::Mm);
        let mut sys = DisplayUnitSystem::Mm;
        let expected = [
            (DisplayUnitSystem::Mm, "mm"),
            (DisplayUnitSystem::Cm, "cm"),
            (DisplayUnitSystem::M, "m"),
            (DisplayUnitSystem::FtIn, "ft-in"),
            (DisplayUnitSystem::DecimalFt, "dec-ft"),
        ];
        for (expected_sys, code) in expected {
            assert_eq!(sys, expected_sys);
            assert_eq!(sys.code(), code);
            assert_eq!(DisplayUnitSystem::from_code(code), Some(sys));
            sys = sys.next();
        }
        assert_eq!(sys, DisplayUnitSystem::Mm);
        assert_eq!(DisplayUnitSystem::from_code("unknown"), None);
    }

    #[test]
    fn round_trip_formatting_and_parsing_across_all_unit_systems() -> Result<(), AppError> {
        let parsed_3mm = parse_length_to_si("3 mm", DisplayUnitSystem::M)?;
        assert!((parsed_3mm - 0.003).abs() < 1e-12);

        let parsed_ft_in = parse_length_to_si("12' 6\"", DisplayUnitSystem::Mm)?;
        assert!((parsed_ft_in - 3.81).abs() < 1e-12);

        let canonical_m = 3.81;
        for sys in DisplayUnitSystem::ALL {
            let display = format_length_si(canonical_m, sys);
            let input = format_input_si(canonical_m, sys);
            let back_display = parse_length_to_si(&display, sys)?;
            let back_input = parse_length_to_si(&input, sys)?;
            assert!(
                (back_display - canonical_m).abs() < 1e-6,
                "display round-trip failed for {sys:?}: '{display}' -> {back_display}"
            );
            assert!(
                (back_input - canonical_m).abs() < 1e-6,
                "input round-trip failed for {sys:?}: '{input}' -> {back_input}"
            );
        }

        assert_eq!(format_length_si(0.003, DisplayUnitSystem::Mm), "3 mm");
        assert_eq!(format_length_si(0.003, DisplayUnitSystem::Cm), "0.3 cm");
        assert_eq!(format_length_si(0.003, DisplayUnitSystem::M), "0.00 m");
        assert_eq!(format_length_si(3.81, DisplayUnitSystem::FtIn), "12' 6\"");
        assert_eq!(
            format_length_si(3.81, DisplayUnitSystem::DecimalFt),
            "12.50 ft"
        );

        // Bare values use active default_sys.
        assert!((parse_length_to_si("3600", DisplayUnitSystem::Mm)? - 3.6).abs() < 1e-12);
        assert!((parse_length_to_si("360", DisplayUnitSystem::Cm)? - 3.6).abs() < 1e-12);
        assert!((parse_length_to_si("3.6", DisplayUnitSystem::M)? - 3.6).abs() < 1e-12);
        assert!((parse_length_to_si("12.5", DisplayUnitSystem::DecimalFt)? - 3.81).abs() < 1e-12);
        assert!((parse_length_to_si("-12' 6\"", DisplayUnitSystem::Mm)? + 3.81).abs() < 1e-12);
        assert!((parse_length_to_si("6 in", DisplayUnitSystem::Mm)? - 0.1524).abs() < 1e-12);
        assert!((parse_length_to_si("12'-6 1/2\"", DisplayUnitSystem::Mm)? - 3.8227).abs() < 1e-9);
        assert!(parse_length_to_si("", DisplayUnitSystem::Mm).is_err());
        assert!(parse_length_to_si("invalid", DisplayUnitSystem::Mm).is_err());
        Ok(())
    }

    #[test]
    fn switching_display_unit_system_never_mutates_pig_graph_coordinates() -> Result<(), AppError> {
        let mut state = AppState::with_demo_scene()?;
        let initial_hash = state.bus.graph().root_hash();
        let initial_rev = state.bus.graph().revision();

        for sys in DisplayUnitSystem::ALL {
            state.set_display_unit_system(sys);
            assert_eq!(state.display_unit_system, sys);
            assert_eq!(state.display_units, sys.code());
            assert_eq!(state.bus.graph().root_hash(), initial_hash);
            assert_eq!(state.bus.graph().revision(), initial_rev);
        }
        Ok(())
    }
}
