//! Bundled SIL OFL typography (`Geist` Regular/Medium/SemiBold/Bold and `JetBrains Mono` Regular)
//! embedded via `include_bytes!` for identical cross-platform rendering without
//! host system font dependency.

use std::sync::Arc;

use parley::FontContext;
use parley::fontique::{Blob, Collection, CollectionOptions, GenericFamily, Script, SourceCache};

/// Bundled `Geist` Regular (`400`) TrueType font bytes (SIL OFL 1.1).
pub const GEIST_REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/Geist-Regular.ttf");

/// Bundled `Geist` Medium (`500`) TrueType font bytes (SIL OFL 1.1).
pub const GEIST_MEDIUM_TTF: &[u8] = include_bytes!("../assets/fonts/Geist-Medium.ttf");

/// Bundled `Geist` SemiBold (`600`) TrueType font bytes (SIL OFL 1.1).
pub const GEIST_SEMIBOLD_TTF: &[u8] = include_bytes!("../assets/fonts/Geist-SemiBold.ttf");

/// Bundled `Geist` Bold (`700`) TrueType font bytes (SIL OFL 1.1).
pub const GEIST_BOLD_TTF: &[u8] = include_bytes!("../assets/fonts/Geist-Bold.ttf");

/// Bundled `JetBrains Mono` Regular (`400`) TrueType font bytes (SIL OFL 1.1).
pub const JETBRAINS_MONO_TTF: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

fn format_font_override_css(raw: &str) -> Option<String> {
    let family = raw.trim().replace('"', "");
    if family.is_empty() {
        return None;
    }
    Some(format!(
        ":root, [data-theme=\"dark\"], [data-theme=\"light\"] {{ --font-sans: \"{family}\", \"Geist\", -apple-system, BlinkMacSystemFont, \"Segoe UI\", sans-serif; }}"
    ))
}

/// Returns an optional CSS rule overriding `--font-sans` when `AECR_FONT_FAMILY` is set.
#[must_use]
pub fn font_override_css() -> Option<String> {
    let raw = std::env::var("AECR_FONT_FAMILY").ok()?;
    format_font_override_css(&raw)
}

/// Registers the bundled `Geist` (`400`, `500`, `600`, `700`) — or custom UI weights
/// (`400.ttf`, `500.ttf`, `600.ttf`, `700.ttf`) when `AECR_FONT_DIR` is set — along with
/// `JetBrains Mono` (`400`) and Blitz's embedded bullet glyph font into `font_ctx`, configuring
/// generic family and script fallbacks so UI chrome and monospace readouts resolve
/// deterministically.
pub fn register_bundled_fonts(font_ctx: &mut FontContext) {
    let mut loaded_custom = false;
    let mut primary_sans_id = None;

    if let Ok(dir) = std::env::var("AECR_FONT_DIR") {
        let dir_path = std::path::Path::new(dir.trim());
        if dir_path.is_dir() {
            for weight in ["400.ttf", "500.ttf", "600.ttf", "700.ttf"] {
                let path = dir_path.join(weight);
                if let Ok(bytes) = std::fs::read(&path)
                    && !bytes.is_empty()
                {
                    let registered = font_ctx
                        .collection
                        .register_fonts(Blob::new(Arc::new(bytes) as _), None);
                    if primary_sans_id.is_none() {
                        primary_sans_id = registered.first().map(|(id, _)| *id);
                    }
                    loaded_custom = true;
                }
            }
        }
    }

    if !loaded_custom {
        for bytes in [
            GEIST_REGULAR_TTF,
            GEIST_MEDIUM_TTF,
            GEIST_SEMIBOLD_TTF,
            GEIST_BOLD_TTF,
        ] {
            let registered = font_ctx
                .collection
                .register_fonts(Blob::new(Arc::new(bytes) as _), None);
            if primary_sans_id.is_none() {
                primary_sans_id = registered.first().map(|(id, _)| *id);
            }
        }
    }

    let jetbrains_mono = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(JETBRAINS_MONO_TTF) as _), None);
    let bullet = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _), None);

    let sans_id = primary_sans_id.or_else(|| font_ctx.collection.family_id("Geist"));
    let mono_id = jetbrains_mono
        .first()
        .map(|(id, _)| *id)
        .or_else(|| font_ctx.collection.family_id("JetBrains Mono"));
    let bullet_id = bullet.first().map(|(id, _)| *id);

    let sans_stack: Vec<_> = [sans_id, mono_id, bullet_id]
        .into_iter()
        .flatten()
        .collect();
    let mono_stack: Vec<_> = [mono_id, sans_id, bullet_id]
        .into_iter()
        .flatten()
        .collect();

    if !sans_stack.is_empty() {
        for generic in [
            GenericFamily::SansSerif,
            GenericFamily::SystemUi,
            GenericFamily::Serif,
        ] {
            font_ctx
                .collection
                .set_generic_families(generic, sans_stack.iter().copied());
        }
        for script_bytes in [b"Latn", b"Zyyy", b"Zinh", b"Grek"] {
            font_ctx.collection.set_fallbacks(
                Script::from_bytes(*script_bytes),
                sans_stack.iter().copied(),
            );
        }
    }

    if !mono_stack.is_empty() {
        font_ctx
            .collection
            .set_generic_families(GenericFamily::Monospace, mono_stack.iter().copied());
    }
}

/// Builds a self-contained [`FontContext`] with system font discovery disabled and all
/// bundled fonts (`Geist` 400/500/600/700, `JetBrains Mono` 400, and bullet glyphs) registered.
#[must_use]
pub fn build_bundled_font_context() -> FontContext {
    let mut font_ctx = FontContext {
        source_cache: SourceCache::new_shared(),
        collection: Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        }),
    };
    register_bundled_fonts(&mut font_ctx);
    font_ctx
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use parley::fontique::{Attributes, FontWeight, GenericFamily, QueryFamily};
    use parley::{
        FontContext, FontFamily, FontFamilyName, LayoutContext, PositionedLayoutItem, StyleProperty,
    };

    use super::{
        GEIST_BOLD_TTF, GEIST_MEDIUM_TTF, GEIST_REGULAR_TTF, GEIST_SEMIBOLD_TTF,
        JETBRAINS_MONO_TTF, build_bundled_font_context, format_font_override_css,
        register_bundled_fonts,
    };
    use crate::error::AppError;

    fn query_first_font(
        ctx: &mut FontContext,
        families: &[QueryFamily<'_>],
        weight: FontWeight,
    ) -> Result<parley::fontique::QueryFont, AppError> {
        let mut query = ctx.collection.query(&mut ctx.source_cache);
        query.set_families(families.iter().copied());
        query.set_attributes(Attributes {
            weight,
            ..Attributes::default()
        });
        query.first_available_font().ok_or_else(|| {
            AppError::InvalidInput(format!("missing font match for weight {weight:?}"))
        })
    }

    #[test]
    fn bundled_fonts_register_geist_and_jetbrains_mono_without_system_fonts() -> Result<(), AppError>
    {
        let mut ctx = build_bundled_font_context();

        let geist_family = ctx
            .collection
            .family_by_name("Geist")
            .ok_or_else(|| AppError::InvalidInput("missing Geist family".to_owned()))?;
        let geist_weights: Vec<f32> = geist_family
            .fonts()
            .iter()
            .map(|f| f.weight().value())
            .collect();
        for expected in [400.0_f32, 500.0, 600.0, 700.0] {
            assert!(
                geist_weights.contains(&expected),
                "expected Geist weight {expected}, got {geist_weights:?}"
            );
        }

        let mono_family = ctx
            .collection
            .family_by_name("JetBrains Mono")
            .ok_or_else(|| AppError::InvalidInput("missing JetBrains Mono family".to_owned()))?;
        let mono_weights: Vec<f32> = mono_family
            .fonts()
            .iter()
            .map(|f| f.weight().value())
            .collect();
        assert!(
            mono_weights.contains(&400.0),
            "expected JetBrains Mono weight 400, got {mono_weights:?}"
        );

        // System fonts are disabled, so OS fallback families must not appear.
        assert!(ctx.collection.family_by_name("DejaVu Sans").is_none());
        assert!(ctx.collection.family_by_name("Liberation Sans").is_none());

        let geist_400 =
            query_first_font(&mut ctx, &[QueryFamily::Named("Geist")], FontWeight::NORMAL)?;
        assert_eq!(geist_400.blob.as_ref(), GEIST_REGULAR_TTF);
        assert!(!geist_400.synthesis.any());

        let geist_500 =
            query_first_font(&mut ctx, &[QueryFamily::Named("Geist")], FontWeight::MEDIUM)?;
        assert_eq!(geist_500.blob.as_ref(), GEIST_MEDIUM_TTF);
        assert!(!geist_500.synthesis.any());

        let geist_600 = query_first_font(
            &mut ctx,
            &[QueryFamily::Named("Geist")],
            FontWeight::new(600.0),
        )?;
        assert_eq!(geist_600.blob.as_ref(), GEIST_SEMIBOLD_TTF);
        assert!(!geist_600.synthesis.any());

        let geist_700 =
            query_first_font(&mut ctx, &[QueryFamily::Named("Geist")], FontWeight::BOLD)?;
        assert_eq!(geist_700.blob.as_ref(), GEIST_BOLD_TTF);
        assert!(!geist_700.synthesis.any());

        let mono_400 = query_first_font(
            &mut ctx,
            &[QueryFamily::Named("JetBrains Mono")],
            FontWeight::NORMAL,
        )?;
        assert_eq!(mono_400.blob.as_ref(), JETBRAINS_MONO_TTF);
        assert!(!mono_400.synthesis.any());

        let mono_500 = query_first_font(
            &mut ctx,
            &[QueryFamily::Named("JetBrains Mono")],
            FontWeight::MEDIUM,
        )?;
        assert_eq!(mono_500.blob.as_ref(), JETBRAINS_MONO_TTF);
        assert!(!mono_500.synthesis.embolden());

        let generic_sans = query_first_font(
            &mut ctx,
            &[QueryFamily::Generic(GenericFamily::SansSerif)],
            FontWeight::MEDIUM,
        )?;
        assert_eq!(generic_sans.blob.as_ref(), GEIST_MEDIUM_TTF);

        let generic_mono = query_first_font(
            &mut ctx,
            &[QueryFamily::Generic(GenericFamily::Monospace)],
            FontWeight::NORMAL,
        )?;
        assert_eq!(generic_mono.blob.as_ref(), JETBRAINS_MONO_TTF);

        // Also ensure registering into a default system-enabled FontContext overrides system fonts.
        let mut system_ctx = FontContext::new();
        register_bundled_fonts(&mut system_ctx);
        let resolved_geist = query_first_font(
            &mut system_ctx,
            &[QueryFamily::Named("Geist")],
            FontWeight::MEDIUM,
        )?;
        assert_eq!(resolved_geist.blob.as_ref(), GEIST_MEDIUM_TTF);

        let resolved_mono = query_first_font(
            &mut system_ctx,
            &[QueryFamily::Named("JetBrains Mono")],
            FontWeight::NORMAL,
        )?;
        assert_eq!(resolved_mono.blob.as_ref(), JETBRAINS_MONO_TTF);

        Ok(())
    }

    #[test]
    fn parley_shapes_studio_ui_and_symbols_from_bundled_fonts_only() -> Result<(), AppError> {
        let mut font_ctx = build_bundled_font_context();
        let mut layout_ctx: LayoutContext<()> = LayoutContext::new();

        let ui_sample =
            "AEC Studio — Meridian Office · 6,000 × 400 mm · δ ≤ 4.2 mm · ΔV ±1.5% · Ø16 · ▸ ▾";
        let mut builder = layout_ctx.ranged_builder(&mut font_ctx, ui_sample, 1.0, true);
        builder.push_default(StyleProperty::FontFamily(FontFamily::List(Cow::Owned(
            vec![
                FontFamilyName::Named(Cow::Borrowed("Geist")),
                FontFamilyName::Generic(GenericFamily::SansSerif),
            ],
        ))));
        builder.push_default(StyleProperty::FontWeight(FontWeight::MEDIUM));
        builder.push_default(StyleProperty::FontSize(13.0));
        let mut layout = builder.build(ui_sample);
        layout.break_all_lines(None);

        let mut glyph_count = 0usize;
        for line in layout.lines() {
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(glyph_run) = item {
                    let run = glyph_run.run();
                    let font_bytes = run.font().data.as_ref();
                    let is_bundled = font_bytes == GEIST_REGULAR_TTF
                        || font_bytes == GEIST_MEDIUM_TTF
                        || font_bytes == GEIST_SEMIBOLD_TTF
                        || font_bytes == GEIST_BOLD_TTF
                        || font_bytes == JETBRAINS_MONO_TTF
                        || font_bytes == blitz_dom::BULLET_FONT;
                    assert!(is_bundled, "shaped run must come only from bundled fonts");
                    for glyph in glyph_run.positioned_glyphs() {
                        assert_ne!(
                            glyph.id, 0,
                            "missing glyph (.notdef) in shaped studio UI run"
                        );
                        glyph_count += 1;
                    }
                }
            }
        }
        assert!(glyph_count > 30);

        let mono_sample = "AECR-STR-ZZ-00-M3-S-0001 · 1000 kVA Dyn11 · ±92.6 kN · B500B";
        let mut mono_builder = layout_ctx.ranged_builder(&mut font_ctx, mono_sample, 1.0, true);
        mono_builder.push_default(StyleProperty::FontFamily(FontFamily::List(Cow::Owned(
            vec![
                FontFamilyName::Named(Cow::Borrowed("JetBrains Mono")),
                FontFamilyName::Generic(GenericFamily::Monospace),
            ],
        ))));
        mono_builder.push_default(StyleProperty::FontWeight(FontWeight::NORMAL));
        mono_builder.push_default(StyleProperty::FontSize(11.0));
        let mut mono_layout = mono_builder.build(mono_sample);
        mono_layout.break_all_lines(None);

        for line in mono_layout.lines() {
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(glyph_run) = item {
                    assert_eq!(glyph_run.run().font().data.as_ref(), JETBRAINS_MONO_TTF);
                    for glyph in glyph_run.positioned_glyphs() {
                        assert_ne!(glyph.id, 0, "missing glyph (.notdef) in mono run");
                    }
                }
            }
        }

        Ok(())
    }

    #[test]
    fn font_override_css_formats_custom_family_and_ignores_blank() {
        assert_eq!(format_font_override_css("   "), None);
        assert_eq!(
            format_font_override_css(" \"IBM Plex Sans\" ").as_deref(),
            Some(
                ":root, [data-theme=\"dark\"], [data-theme=\"light\"] { --font-sans: \"IBM Plex Sans\", \"Geist\", -apple-system, BlinkMacSystemFont, \"Segoe UI\", sans-serif; }"
            )
        );
    }
}
