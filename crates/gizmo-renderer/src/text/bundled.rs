//! The fonts the engine carries, behind the default-off `bundled-font` feature: **Noto Sans
//! Regular** (version 2.015) for text, and **Noto Sans Symbols Regular** (version 2.003) behind it
//! for what a text face leaves out.
//!
//! The engine shipped no font, and on the desktop it did not need to — `load_system_font` finds
//! the machine's. The browser has no file system to look in, so every web build fell back to the
//! synthetic face: ASCII shapes only, every Turkish letter (and every other non-ASCII one) blank.
//! This is the face [`Renderer::default_font`](crate::renderer::Renderer::default_font) uses when
//! the machine lends none.
//!
//! Licensed under the SIL Open Font License 1.1 — the text is `assets/fonts/OFL.txt` in this
//! crate, and a binary that carries the font carries that notice with it. Copyright 2022 The Noto
//! Project Authors (<https://github.com/notofonts/latin-greek-cyrillic>).
//!
//! # Symbols
//!
//! Noto Sans has no arrows: a control hint written "↑ ↓ ← →" — the commonest non-letters a game's
//! menu shows — drew as four empty boxes in the browser, and drew correctly on every developer's
//! desktop, where the machine's own font has them (`kazma`, 2026-12-24). The second face,
//! [`noto_sans_symbols`], is added to the fallback chain by
//! [`Renderer::default_font`](crate::renderer::Renderer::default_font): the arrows `←↑→↓↔↕↖↗↘↙`
//! (U+2190–2199), the circled and parenthesised digits and letters (U+2460–24FF), Roman numerals,
//! card suits, music notes, the zodiac and the other miscellaneous symbols of U+2600–26FF it
//! covers, keyboard symbols (U+2300–23FF, in part). It does **not** have the geometric shapes
//! (`▲ ▶ ● ■`, U+25A0–25FF), the stars or the check marks: those are in Noto Sans Symbols 2,
//! 672 KB against this face's 146, and were left out for the size of a web build. A game that
//! wants them loads a face of its own and calls
//! [`add_font_fallback`](crate::renderer::Renderer::add_font_fallback).
//!
//! Same licence, its own notice: `assets/fonts/OFL-NotoSansSymbols.txt`, Copyright 2022 The Noto
//! Project Authors (<https://github.com/notofonts/symbols>).

/// The face's bytes, for [`FontLibrary::load`](super::FontLibrary::load) or
/// [`Renderer::load_font`](crate::renderer::Renderer::load_font).
#[must_use]
pub fn noto_sans() -> Vec<u8> {
    NOTO_SANS.to_vec()
}

/// The font file itself, embedded.
pub const NOTO_SANS: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Regular.ttf");

/// The licence the face is distributed under, to show or ship next to it.
pub const NOTO_SANS_LICENSE: &str = include_str!("../../assets/fonts/OFL.txt");

/// The symbols face's bytes — arrows and the other symbols listed in the module's docs — for
/// [`FontLibrary::load`](super::FontLibrary::load) and
/// [`FontLibrary::add_fallback`](super::FontLibrary::add_fallback).
#[must_use]
pub fn noto_sans_symbols() -> Vec<u8> {
    NOTO_SANS_SYMBOLS.to_vec()
}

/// The symbols font file itself, embedded.
pub const NOTO_SANS_SYMBOLS: &[u8] =
    include_bytes!("../../assets/fonts/NotoSansSymbols-Regular.ttf");

/// The licence the symbols face is distributed under.
pub const NOTO_SANS_SYMBOLS_LICENSE: &str =
    include_str!("../../assets/fonts/OFL-NotoSansSymbols.txt");

#[cfg(test)]
mod tests {
    use super::super::FontLibrary;

    /// Every letter of the Turkish alphabet has a real glyph — the reason the face is here.
    #[test]
    fn the_bundled_face_draws_turkish() {
        let mut lib = FontLibrary::new();
        let font = lib
            .load(super::noto_sans())
            .expect("the bundled face parses");
        let letters = "ÇĞİÖŞÜçğıöşü";
        let layout = lib.layout(font, 32.0, letters).expect("it lays out");
        assert_eq!(
            layout.glyphs.len(),
            letters.chars().count(),
            "a letter laid out as nothing"
        );
        assert!(
            layout.glyphs.iter().all(|g| g.glyph != 0),
            "a letter fell to .notdef: {:?}",
            layout.glyphs
        );
        assert!(super::NOTO_SANS_LICENSE.contains("SIL OPEN FONT LICENSE Version 1.1"));
    }

    /// **A control hint's arrows draw.** Noto Sans alone lays every one of them out as its
    /// missing glyph — the empty box a web build showed; with the symbols face behind it each
    /// comes from that face, and the letters between them still come from Noto Sans.
    #[test]
    fn the_bundled_faces_draw_arrows() {
        let mut lib = FontLibrary::new();
        let text = lib
            .load(super::noto_sans())
            .expect("the bundled face parses");
        let arrows = "←↑→↓↔↕";
        let alone = lib.layout(text, 24.0, arrows).expect("it lays out");
        assert!(
            alone.glyphs.iter().all(|g| g.glyph == 0),
            "Noto Sans has arrows after all — is the symbols face still needed?"
        );
        let symbols = lib
            .load(super::noto_sans_symbols())
            .expect("the symbols face parses");
        lib.add_fallback(symbols);
        let hint = lib
            .layout(text, 24.0, "↑ ↓ seç  ← → ayarla")
            .expect("it lays out");
        assert!(
            hint.glyphs.iter().all(|g| g.glyph != 0),
            "a character fell to .notdef: {:?}",
            hint.glyphs
        );
        let from = |c: char| {
            let at = "↑ ↓ seç  ← → ayarla".find(c).unwrap() as u32;
            hint.glyphs.iter().find(|g| g.cluster == at).unwrap().font
        };
        assert_eq!(
            (from('↑'), from('←'), from('→')),
            (symbols, symbols, symbols)
        );
        assert_eq!(
            (from('s'), from('ç')),
            (text, text),
            "letters stay in the text face"
        );
        let all = lib.layout(text, 24.0, arrows).expect("it lays out");
        assert!(all.glyphs.iter().all(|g| g.glyph != 0 && g.font == symbols));
        assert!(super::NOTO_SANS_SYMBOLS_LICENSE.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(super::NOTO_SANS_SYMBOLS_LICENSE.contains("notofonts/symbols"));
    }
}
