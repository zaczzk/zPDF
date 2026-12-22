// zPDF: Zero-dependency native Rust PDF viewer & editor
// Module: picks an installed Windows font for text the built-in PDF fonts can't show

use std::path::PathBuf;

/// Tried in order; the first that has every letter is embedded. Plain .ttf only: PDF can't embed
/// a .ttc collection. Arial comes first because it matches Helvetica.
const CANDIDATES: [&str; 7] = ["arial.ttf", "segoeui.ttf", "seguisym.ttf", "malgun.ttf", "Deng.ttf", "simhei.ttf", "calibri.ttf"];

/// The look of a font, to choose a replacement that fits in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub serif: bool,
    pub mono: bool,
    pub bold: bool,
    pub italic: bool,
}

impl Style {
    /// The built-in PDF font closest to this style.
    pub fn standard_font(self) -> &'static str {
        let names = if self.mono {
            ["Courier", "Courier-Oblique", "Courier-Bold", "Courier-BoldOblique"]
        } else if self.serif {
            ["Times-Roman", "Times-Italic", "Times-Bold", "Times-BoldItalic"]
        } else {
            ["Helvetica", "Helvetica-Oblique", "Helvetica-Bold", "Helvetica-BoldOblique"]
        };
        names[self.bold as usize * 2 + self.italic as usize]
    }

    /// The Windows font file closest to this style.
    fn font_file(self) -> &'static str {
        let names = if self.mono {
            ["cour.ttf", "couri.ttf", "courbd.ttf", "courbi.ttf"]
        } else if self.serif {
            ["times.ttf", "timesi.ttf", "timesbd.ttf", "timesbi.ttf"]
        } else {
            ["arial.ttf", "ariali.ttf", "arialbd.ttf", "arialbi.ttf"]
        };
        names[self.bold as usize * 2 + self.italic as usize]
    }
}

/// Characters 0x80..=0x9F of Windows-1252, the encoding of the built-in PDF fonts.
const WINANSI_HIGH: &str = "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ";

/// True when the built-in PDF fonts can show all of `text`.
pub fn is_winansi(text: &str) -> bool {
    text.chars().all(|c| matches!(c, ' '..='~' | '\u{a0}'..='\u{ff}') || WINANSI_HIGH.contains(c))
}

/// Scripts whose letters change shape or run right to left. PDFium places glyphs one after the
/// other, so typing these would look wrong; refusing is better than writing broken text.
fn needs_shaping(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08ff}' | '\u{0900}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
}

/// Bytes of the first installed font that covers `text`, preferring one in the given style.
pub fn find_covering(text: &str, style: Style) -> Result<Vec<u8>, String> {
    if text.chars().any(needs_shaping) {
        return Err("typing in this script isn't supported yet".to_string());
    }
    let windir = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let dir = PathBuf::from(windir).join("Fonts");
    std::iter::once(style.font_file())
        .chain(CANDIDATES)
        .filter_map(|name| std::fs::read(dir.join(name)).ok())
        .find(|data| covers(data, text))
        .ok_or_else(|| "no installed font has all of these characters".to_string())
}

/// True when a TrueType font maps every visible character of `text` to a glyph.
fn covers(font: &[u8], text: &str) -> bool {
    let Some(cmap) = Cmap::find(font) else { return false };
    text.chars().filter(|c| !c.is_whitespace() && !c.is_control()).all(|c| cmap.glyph(c as u32).is_some_and(|g| g != 0))
}

/// A Unicode character-to-glyph table: format 4 (BMP) or 12 (full range). Reads are bounds-checked,
/// so a damaged font file simply doesn't match.
struct Cmap<'a> {
    table: &'a [u8],
    format: u16,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(o..o.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

impl<'a> Cmap<'a> {
    fn find(font: &'a [u8]) -> Option<Self> {
        let tables = u16_at(font, 4)? as usize;
        let entry = (0..tables).map(|i| 12 + i * 16).find(|&o| font.get(o..o + 4) == Some(b"cmap"))?;
        let cmap = font.get(u32_at(font, entry + 8)? as usize..)?;
        let mut best: Option<Self> = None;
        for i in 0..u16_at(cmap, 2)? as usize {
            let rec = 4 + i * 8;
            let (platform, encoding) = (u16_at(cmap, rec)?, u16_at(cmap, rec + 2)?);
            if !matches!((platform, encoding), (0, _) | (3, 1) | (3, 10)) {
                continue;
            }
            let Some(table) = cmap.get(u32_at(cmap, rec + 4)? as usize..) else { continue };
            let format = u16_at(table, 0)?;
            if format == 12 || (format == 4 && best.is_none()) {
                best = Some(Cmap { table, format });
            }
        }
        best
    }

    fn glyph(&self, c: u32) -> Option<u32> {
        if self.format == 12 { self.glyph_12(c) } else { self.glyph_4(c) }
    }

    fn glyph_12(&self, c: u32) -> Option<u32> {
        for i in 0..u32_at(self.table, 12)? as usize {
            let g = 16 + i * 12;
            let (start, end) = (u32_at(self.table, g)?, u32_at(self.table, g + 4)?);
            if c < start {
                return None; // groups are sorted
            }
            if c <= end {
                return u32_at(self.table, g + 8)?.checked_add(c - start);
            }
        }
        None
    }

    fn glyph_4(&self, c: u32) -> Option<u32> {
        let c = u16::try_from(c).ok()?;
        let n = u16_at(self.table, 6)? as usize; // segment count * 2
        for i in (0..n).step_by(2) {
            if u16_at(self.table, 14 + i)? < c {
                continue;
            }
            let start = u16_at(self.table, 16 + n + i)?;
            if start > c {
                return None;
            }
            let delta = u16_at(self.table, 16 + 2 * n + i)?;
            let range_at = 16 + 3 * n + i;
            let range = u16_at(self.table, range_at)? as usize;
            let glyph = if range == 0 { c } else { u16_at(self.table, range_at + range + (c - start) as usize * 2)? };
            return Some(if range != 0 && glyph == 0 { 0 } else { glyph.wrapping_add(delta) as u32 });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font holding only a cmap table with the given subtable.
    fn font_with(platform: u16, encoding: u16, subtable: &[u16]) -> Vec<u8> {
        let mut f: Vec<u8> = Vec::new();
        f.extend([0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        f.extend(b"cmap");
        f.extend([0u8; 4]);
        f.extend(28u32.to_be_bytes());
        f.extend([0u8; 4]);
        for v in [0, 1, platform, encoding, 0, 12] {
            f.extend(v.to_be_bytes());
        }
        f.extend(subtable.iter().flat_map(|v| v.to_be_bytes()));
        f
    }

    #[test]
    fn winansi_covers_western_text_only() {
        assert!(is_winansi("Café – “Zoë” €5 ÿ"));
        assert!(!is_winansi("Zażółć"));
        assert!(!is_winansi("Привет"));
    }

    #[test]
    fn replacement_fonts_keep_the_style() {
        assert_eq!(Style::default().standard_font(), "Helvetica");
        let s = Style { serif: true, bold: true, italic: true, mono: false };
        assert_eq!((s.standard_font(), s.font_file()), ("Times-BoldItalic", "timesbi.ttf"));
        assert_eq!(Style { mono: true, italic: true, ..Style::default() }.font_file(), "couri.ttf");
    }

    #[test]
    fn cmap_format_4() {
        // Segments: U+0041..0043 -> glyphs 5..7, then the mandatory 0xFFFF end segment.
        let sub = [4, 32, 0, 4, 4, 1, 0, 0x43, 0xFFFF, 0, 0x41, 0xFFFF, 5u16.wrapping_sub(0x41), 1, 0, 0];
        let font = font_with(3, 1, &sub);
        assert!(covers(&font, "A B C"));
        assert!(!covers(&font, "ABD"));
        assert!(!covers(&font, "😀"));
    }

    #[test]
    fn cmap_format_12() {
        let sub = [12, 0, 0, 28, 0, 0, 0, 1, 0x1, 0xF600, 0x1, 0xF601, 0, 9];
        let font = font_with(3, 10, &sub);
        assert!(covers(&font, "😀😁"));
        assert!(!covers(&font, "😂"));
    }

    #[test]
    fn damaged_fonts_never_match_or_panic() {
        let font = font_with(3, 1, &[4, 32, 0, 0xFFFE, 4, 1, 0, 0x43]);
        for n in 0..font.len() {
            assert!(!covers(&font[..n], "A"));
        }
        assert!(!covers(&font, "A"));
        assert!(!covers(b"", "A"));
    }

    #[test]
    fn shaped_scripts_are_refused() {
        for s in ["שלום", "سلام", "नमस्ते", "ไทย"] {
            assert!(find_covering(s, Style::default()).is_err(), "{s}");
        }
    }
}
