//! Bundled SIL OFL typography (`Inter` Regular/Medium and `JetBrains Mono` Regular)
//! embedded via `include_bytes!` for identical cross-platform rendering without
//! host system font dependency.

use std::sync::Arc;

use parley::FontContext;
use parley::fontique::{Blob, Collection, CollectionOptions, GenericFamily, Script, SourceCache};

/// Bundled `Inter` Regular (`400`) TrueType font bytes (SIL OFL 1.1).
pub const INTER_REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");

/// Bundled `Inter` Medium (`500`) TrueType font bytes (SIL OFL 1.1).
pub const INTER_MEDIUM_TTF: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");

/// Bundled `JetBrains Mono` Regular (`400`) TrueType font bytes (SIL OFL 1.1).
pub const JETBRAINS_MONO_TTF: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// Registers the bundled `Inter` (`400`, `500`), `JetBrains Mono` (`400`), and Blitz's
/// embedded bullet glyph font into `font_ctx`, configuring generic family and script
/// fallbacks so UI chrome and monospace readouts resolve deterministically.
pub fn register_bundled_fonts(font_ctx: &mut FontContext) {
    let inter_regular = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(INTER_REGULAR_TTF) as _), None);
    let inter_medium = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(INTER_MEDIUM_TTF) as _), None);
    let jetbrains_mono = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(JETBRAINS_MONO_TTF) as _), None);
    let bullet = font_ctx
        .collection
        .register_fonts(Blob::new(Arc::new(blitz_dom::BULLET_FONT) as _), None);

    let inter_id = inter_regular
        .first()
        .or_else(|| inter_medium.first())
        .map(|(id, _)| *id)
        .or_else(|| font_ctx.collection.family_id("Inter"));
    let mono_id = jetbrains_mono
        .first()
        .map(|(id, _)| *id)
        .or_else(|| font_ctx.collection.family_id("JetBrains Mono"));
    let bullet_id = bullet.first().map(|(id, _)| *id);

    let sans_stack: Vec<_> = [inter_id, mono_id, bullet_id]
        .into_iter()
        .flatten()
        .collect();
    let mono_stack: Vec<_> = [mono_id, inter_id, bullet_id]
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
/// bundled fonts (`Inter` 400/500, `JetBrains Mono` 400, and bullet glyphs) registered.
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
        INTER_MEDIUM_TTF, INTER_REGULAR_TTF, JETBRAINS_MONO_TTF, build_bundled_font_context,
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
    fn bundled_fonts_register_inter_and_jetbrains_mono_without_system_fonts() -> Result<(), AppError>
    {
        let mut ctx = build_bundled_font_context();

        let inter_family = ctx
            .collection
            .family_by_name("Inter")
            .ok_or_else(|| AppError::InvalidInput("missing Inter family".to_owned()))?;
        let inter_weights: Vec<f32> = inter_family
            .fonts()
            .iter()
            .map(|f| f.weight().value())
            .collect();
        assert!(
            inter_weights.contains(&400.0) && inter_weights.contains(&500.0),
            "expected Inter weights 400 and 500, got {inter_weights:?}"
        );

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

        let inter_400 =
            query_first_font(&mut ctx, &[QueryFamily::Named("Inter")], FontWeight::NORMAL)?;
        assert_eq!(inter_400.blob.as_ref(), INTER_REGULAR_TTF);
        assert!(!inter_400.synthesis.any());

        let inter_500 =
            query_first_font(&mut ctx, &[QueryFamily::Named("Inter")], FontWeight::MEDIUM)?;
        assert_eq!(inter_500.blob.as_ref(), INTER_MEDIUM_TTF);
        assert!(!inter_500.synthesis.any());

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
        assert_eq!(generic_sans.blob.as_ref(), INTER_MEDIUM_TTF);

        let generic_mono = query_first_font(
            &mut ctx,
            &[QueryFamily::Generic(GenericFamily::Monospace)],
            FontWeight::NORMAL,
        )?;
        assert_eq!(generic_mono.blob.as_ref(), JETBRAINS_MONO_TTF);

        // Also ensure registering into a default system-enabled FontContext overrides system fonts.
        let mut system_ctx = FontContext::new();
        register_bundled_fonts(&mut system_ctx);
        let resolved_inter = query_first_font(
            &mut system_ctx,
            &[QueryFamily::Named("Inter")],
            FontWeight::MEDIUM,
        )?;
        assert_eq!(resolved_inter.blob.as_ref(), INTER_MEDIUM_TTF);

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
                FontFamilyName::Named(Cow::Borrowed("Inter")),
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
                    let is_bundled = font_bytes == INTER_REGULAR_TTF
                        || font_bytes == INTER_MEDIUM_TTF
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
}
