//! Fonts and text layout for the in-game UI (Phase 31b).
//!
//! [`UiFonts`] is a world resource holding the fonts text can be drawn in: Hack, which is the
//! default and is compiled in, the project's fallback chain (`[ui] fonts` in `ackee.toml`), and
//! the fonts gameplay loads by path (ABI 1.22's `ui_font`). Every font comes from the asset
//! directory or a mounted pack, never from the machine, so text looks the same everywhere.
//!
//! A character is drawn from the first font of its **chain** that has it: the font asked for,
//! then the fallbacks in order, then Hack (or, for the default font, Hack and then the
//! fallbacks). A character no font has is drawn as the first font's missing-glyph box.
//!
//! [`layout`] breaks text into lines, in UI units: at `\n`, and, given a width, greedily
//! between words: a word goes on the line if the line with it still fits, and otherwise starts
//! the next line (a word wider than the width has a line to itself). Widths are advances at the
//! text's size in UI units plus the fonts' kerning, so measuring ([`measure`]) and drawing break
//! at the same places at any window size, and the host measures exactly what the renderer
//! draws.
//!
//! **Shaping and direction (Phase 59d).** A line in a script one character after another
//! can't draw -- Hebrew and Arabic, which run right to left, Arabic's joining forms and
//! ligatures, the Indic scripts, combining marks -- is put in visual order by the Unicode
//! Bidirectional Algorithm (`unicode-bidi`) and each run shaped by `rustybuzz`, HarfBuzz's
//! shaper ported to Rust, in the face that draws it: what is drawn is the shaper's glyphs at
//! the shaper's advances and offsets. Every other line is laid out as it always was, character
//! by character with the faces' kerning, so Latin, Greek, Cyrillic and CJK text, and every
//! existing image, is unchanged. Lines are broken before they are reordered, each line taking
//! its own direction from its first strong character.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The default UI font, Hack (see `fonts/Hack-LICENSE.txt`).
pub const DEFAULT_FONT_BYTES: &[u8] = include_bytes!("../fonts/Hack-Regular.ttf");

/// A font file, loaded.
pub struct Face {
    /// The path it was loaded from, relative to the asset directory (`Hack` for the default).
    pub path: String,
    pub font: fontdue::Font,
    /// The file's bytes, which the shaper reads its tables from.
    pub bytes: Arc<[u8]>,
}

impl std::fmt::Debug for Face {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Face").field("path", &self.path).finish()
    }
}

impl Face {
    /// A face from a font file's bytes, or why not.
    pub fn from_bytes(path: impl Into<String>, bytes: &[u8]) -> Result<Self, String> {
        let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default())
            .map_err(str::to_owned)?;
        Ok(Self {
            path: path.into(),
            font,
            bytes: Arc::from(bytes),
        })
    }

    /// Whether the face has a glyph for `character`.
    pub fn has(&self, character: char) -> bool {
        self.font.lookup_glyph_index(character) != 0
    }
}

/// The fonts the UI draws with. Ids are places in the list: 0 is Hack, the default.
#[derive(Debug, Clone)]
pub struct UiFonts {
    /// Where font paths are relative to.
    root: PathBuf,
    faces: Vec<Arc<Face>>,
    /// The project's fallback chain, as ids.
    fallbacks: Vec<u32>,
    /// Fonts loaded by path, by that path.
    by_path: HashMap<String, u32>,
}

impl Default for UiFonts {
    fn default() -> Self {
        Self::new(PathBuf::new())
    }
}

impl UiFonts {
    /// Hack alone, with font paths relative to `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        // Parsed once a process: every frame without fonts of its own makes one of these.
        static HACK: std::sync::OnceLock<Arc<Face>> = std::sync::OnceLock::new();
        let hack = HACK.get_or_init(|| {
            Arc::new(
                Face::from_bytes("Hack", DEFAULT_FONT_BYTES).expect("the bundled font is valid"),
            )
        });
        Self {
            root: root.into(),
            faces: vec![hack.clone()],
            fallbacks: Vec::new(),
            by_path: HashMap::new(),
        }
    }

    /// The directory font paths are relative to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Changes the directory later font paths are relative to (a scene from another directory).
    pub fn set_root(&mut self, root: impl Into<PathBuf>) {
        self.root = root.into();
    }

    /// Loads a font by path (relative to the root, from the disk or a pack) and returns its id;
    /// the same id for a path loaded before.
    pub fn load(&mut self, path: &str) -> Result<u32, String> {
        let key = path.replace('\\', "/");
        if let Some(&id) = self.by_path.get(&key) {
            return Ok(id);
        }
        let bytes = ackee_vfs::read(self.root.join(path))
            .map_err(|e| format!("cannot read font `{path}`: {e}"))?;
        let face =
            Face::from_bytes(key.clone(), &bytes).map_err(|e| format!("font `{path}`: {e}"))?;
        Ok(self.add(key, face))
    }

    /// Adds an already-loaded face under `path` and returns its id.
    pub fn add(&mut self, path: impl Into<String>, face: Face) -> u32 {
        let id = self.faces.len() as u32;
        self.faces.push(Arc::new(face));
        self.by_path.insert(path.into(), id);
        id
    }

    /// Loads the project's fallback chain (`[ui] fonts`), replacing any before it. A font that
    /// cannot be loaded is left out with a warning, so a game still starts.
    pub fn set_fallbacks(&mut self, paths: &[String]) {
        self.fallbacks.clear();
        for path in paths {
            match self.load(path) {
                Ok(id) => self.fallbacks.push(id),
                Err(error) => ackee_core::log::warn!(%error, "fallback font left out"),
            }
        }
    }

    /// Sets the fallback chain to fonts already loaded, by id; ids that name none are left out.
    pub fn set_fallback_ids(&mut self, ids: &[u32]) {
        self.fallbacks = ids
            .iter()
            .copied()
            .filter(|&id| (id as usize) < self.faces.len())
            .collect();
    }

    /// The fallback chain, as ids.
    pub fn fallbacks(&self) -> &[u32] {
        &self.fallbacks
    }

    /// A face by id, or `None` for an id that names none.
    pub fn face(&self, id: u32) -> Option<&Arc<Face>> {
        self.faces.get(id as usize)
    }

    /// The faces a font draws from, in order: the font, the fallbacks, then Hack. An id that
    /// names no font is the default.
    pub fn chain(&self, font: u32) -> Vec<u32> {
        let font = if (font as usize) < self.faces.len() {
            font
        } else {
            0
        };
        let mut chain = vec![font];
        for &id in self.fallbacks.iter().chain(std::iter::once(&0)) {
            if !chain.contains(&id) {
                chain.push(id);
            }
        }
        chain
    }

    /// The face of `chain` that draws `character`: the first that has it, or the first.
    pub fn pick(&self, chain: &[u32], character: char) -> u32 {
        chain
            .iter()
            .copied()
            .find(|&id| self.faces[id as usize].has(character))
            .unwrap_or(chain[0])
    }
}

/// A character of a laid-out line and the face that draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// The character, or for a shaped glyph the first character of the cluster it draws.
    pub character: char,
    pub face: u32,
    /// What the shaper made of it, in a line that needed shaping.
    pub shaped: Option<Shaped>,
}

/// A glyph the shaper placed (Phase 59d). Advances and offsets are in ems, so they scale to
/// any size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shaped {
    /// The glyph's index in its face.
    pub glyph: u16,
    pub advance: f32,
    /// How far the glyph sits from the pen, right and up.
    pub offset: [f32; 2],
}

/// Whether text needs the shaper and the bidirectional algorithm: right-to-left and joining
/// scripts, the scripts that reorder or stack marks, combining marks, and the characters that
/// steer direction or joining.
pub fn needs_shaping(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            u32::from(c),
            0x0300..=0x036F
                | 0x0590..=0x08FF
                | 0x0900..=0x0DFF
                | 0x0E00..=0x0EFF
                | 0x0F00..=0x109F
                | 0x1780..=0x17FF
                | 0x1AB0..=0x1AFF
                | 0x1DC0..=0x1DFF
                | 0x200C..=0x200F
                | 0x202A..=0x202E
                | 0x2066..=0x2069
                | 0x20D0..=0x20FF
                | 0xFB1D..=0xFDFF
                | 0xFE00..=0xFE0F
                | 0xFE20..=0xFE2F
                | 0xFE70..=0xFEFF
                | 0x10800..=0x10FFF
                | 0x1E800..=0x1EFFF
        )
    })
}

/// A line of laid-out text.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub glyphs: Vec<Placed>,
    /// Its width in UI units at the size it was laid out at, kerning included.
    pub width: f32,
}

impl Line {
    /// The line's text.
    pub fn text(&self) -> String {
        self.glyphs.iter().map(|g| g.character).collect()
    }
}

/// The advance of a placed character in its face at `size` UI units: the shaper's, where it
/// shaped it.
fn advance(fonts: &UiFonts, placed: Placed, size: f32) -> f32 {
    match placed.shaped {
        Some(shaped) => shaped.advance * size,
        None => {
            fonts.faces[placed.face as usize]
                .font
                .metrics(placed.character, size)
                .advance_width
        }
    }
}

/// The kerning between two neighbours drawn from the same face, at `size`; zero across faces
/// and in shaped text, whose advances the shaper kerned already.
pub fn kern(fonts: &UiFonts, left: Placed, right: Placed, size: f32) -> Option<f32> {
    if left.face != right.face || left.shaped.is_some() || right.shaped.is_some() {
        return None;
    }
    fonts.faces[left.face as usize]
        .font
        .horizontal_kern(left.character, right.character, size)
}

/// The width of a run of placed characters at `size`, kerning included.
fn run_width(fonts: &UiFonts, glyphs: &[Placed], size: f32) -> f32 {
    let mut width = 0.0;
    for (i, glyph) in glyphs.iter().enumerate() {
        if i > 0
            && let Some(k) = kern(fonts, glyphs[i - 1], *glyph, size)
        {
            width += k;
        }
        width += advance(fonts, *glyph, size);
    }
    width
}

/// A line's characters in visual order, each run shaped in the face that draws it (see the
/// module's *Shaping and direction*). `glyphs` are the line's characters in logical order.
pub fn shape_line(fonts: &UiFonts, glyphs: &[Placed]) -> Vec<Placed> {
    use unicode_bidi::BidiInfo;
    let text: String = glyphs.iter().map(|g| g.character).collect();
    if text.is_empty() {
        return Vec::new();
    }
    // The placed character each byte of the text starts.
    let mut glyph_at_byte = vec![usize::MAX; text.len() + 1];
    for (index, (byte, _)) in text.char_indices().enumerate() {
        glyph_at_byte[byte] = index;
    }
    let bidi = BidiInfo::new(&text, None);
    let mut out = Vec::with_capacity(glyphs.len());
    for paragraph in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
        for run in runs {
            let rtl = levels[run.start].is_rtl();
            // The run in pieces of one face each, in logical order, then in visual order.
            let mut pieces: Vec<(u32, std::ops::Range<usize>)> = Vec::new();
            for (offset, character) in text[run.clone()].char_indices() {
                let byte = run.start + offset;
                let face = glyphs[glyph_at_byte[byte]].face;
                let end = byte + character.len_utf8();
                match pieces.last_mut() {
                    Some((last, range)) if *last == face && range.end == byte => range.end = end,
                    _ => pieces.push((face, byte..end)),
                }
            }
            if rtl {
                pieces.reverse();
            }
            for (face, range) in pieces {
                shape_piece(fonts, face, &text, range, rtl, &mut out);
            }
        }
    }
    out
}

/// One run of one face, shaped, onto `out` in visual order. A face the shaper can't read
/// draws the run's characters as they are, reversed when it runs right to left.
fn shape_piece(
    fonts: &UiFonts,
    face: u32,
    text: &str,
    range: std::ops::Range<usize>,
    rtl: bool,
    out: &mut Vec<Placed>,
) {
    let piece = &text[range];
    let Some(shaper) = rustybuzz::Face::from_slice(&fonts.faces[face as usize].bytes, 0) else {
        let mut characters: Vec<char> = piece.chars().collect();
        if rtl {
            characters.reverse();
        }
        out.extend(characters.into_iter().map(|character| Placed {
            character,
            face,
            shaped: None,
        }));
        return;
    };
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(piece);
    buffer.set_direction(if rtl {
        rustybuzz::Direction::RightToLeft
    } else {
        rustybuzz::Direction::LeftToRight
    });
    buffer.guess_segment_properties();
    let shaped = rustybuzz::shape(&shaper, &[], buffer);
    let em = f32::from(shaper.units_per_em().max(1) as u16);
    for (info, position) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
        let character = piece[info.cluster as usize..].chars().next().unwrap_or(' ');
        out.push(Placed {
            character,
            face,
            shaped: Some(Shaped {
                glyph: info.glyph_id as u16,
                advance: position.x_advance as f32 / em,
                offset: [position.x_offset as f32 / em, position.y_offset as f32 / em],
            }),
        });
    }
}

/// A line of `glyphs` (logical order), shaped and reordered if it needs it.
fn finish_line(fonts: &UiFonts, glyphs: Vec<Placed>, size: f32) -> Line {
    let glyphs = if needs_shaping(&glyphs.iter().map(|g| g.character).collect::<String>()) {
        shape_line(fonts, &glyphs)
    } else {
        glyphs
    };
    let width = run_width(fonts, &glyphs, size);
    Line { glyphs, width }
}

/// Breaks `text` in `font` at `size` UI units into lines: at `\n`, and between words where a
/// line would be wider than `max_width` (no wrapping at zero or less). Spaces at a break are
/// dropped; other spaces are kept as written.
pub fn layout(fonts: &UiFonts, font: u32, size: f32, text: &str, max_width: f32) -> Vec<Line> {
    let chain = fonts.chain(font);
    let place = |character| Placed {
        character,
        face: fonts.pick(&chain, character),
        shaped: None,
    };
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
        if max_width <= 0.0 || !max_width.is_finite() {
            let glyphs: Vec<Placed> = paragraph.chars().map(place).collect();
            lines.push(finish_line(fonts, glyphs, size));
            continue;
        }
        let mut current: Vec<Placed> = Vec::new();
        for (i, word) in paragraph.split(' ').enumerate() {
            let word: Vec<Placed> = word.chars().map(place).collect();
            if i == 0 {
                current = word;
                continue;
            }
            let mut joined = current.clone();
            joined.push(place(' '));
            joined.extend_from_slice(&word);
            if current.is_empty() || run_width(fonts, &joined, size) <= max_width {
                current = joined;
            } else {
                lines.push(finish_line(fonts, std::mem::take(&mut current), size));
                current = word;
            }
        }
        lines.push(finish_line(fonts, current, size));
    }
    lines
}

/// The size `text` is drawn at in UI units: its widest line, and `size` times its lines.
pub fn measure(fonts: &UiFonts, font: u32, size: f32, text: &str, max_width: f32) -> [f32; 2] {
    let lines = layout(fonts, font, size, text, max_width);
    let width = lines.iter().map(|l| l.width).fold(0.0, f32::max);
    [width, size * lines.len() as f32]
}

#[cfg(test)]
mod tests {
    use super::*;

    const CJK: &[u8] = include_bytes!("../tests/fonts/NotoSansSC-subset.otf");

    fn with_cjk() -> UiFonts {
        let mut fonts = UiFonts::default();
        let id = fonts.add(
            "fonts/NotoSansSC.otf",
            Face::from_bytes("fonts/NotoSansSC.otf", CJK).unwrap(),
        );
        fonts.set_fallback_ids(&[id]);
        fonts
    }

    #[test]
    fn hack_has_no_kerning_so_its_text_lays_out_as_it_always_has() {
        let fonts = UiFonts::default();
        let hack = &fonts.face(0).unwrap().font;
        for left in ' '..='~' {
            for right in ' '..='~' {
                assert_eq!(
                    hack.horizontal_kern(left, right, 24.0),
                    None,
                    "{left}{right}"
                );
            }
        }
        // And every advance is the monospace one `text_width` assumes.
        let width = measure(&fonts, 0, 20.0, "Score 1200", 0.0)[0];
        let expected = ackee_scene::ui::text_width("Score 1200", 20.0);
        assert!((width - expected).abs() < 0.01, "{width} {expected}");
    }

    #[test]
    fn a_cjk_string_draws_through_the_fallback_font() {
        let fonts = with_cjk();
        let lines = layout(&fonts, 0, 24.0, "Hi 你好", 0.0);
        let faces: Vec<u32> = lines[0].glyphs.iter().map(|g| g.face).collect();
        assert_eq!(faces, [0, 0, 0, 1, 1]);
        // Without the fallback, Hack is asked for everything.
        let alone = layout(&UiFonts::default(), 0, 24.0, "你好", 0.0);
        assert!(alone[0].glyphs.iter().all(|g| g.face == 0));
    }

    #[test]
    fn a_paragraph_wraps_greedily_between_words() {
        let fonts = UiFonts::default();
        // Hack at 10 units is 6.021 a character: 60 units hold nine of them.
        let text = "the quick brown fox jumps over the lazy dog";
        let lines: Vec<String> = layout(&fonts, 0, 10.0, text, 60.0)
            .iter()
            .map(Line::text)
            .collect();
        assert_eq!(
            lines,
            ["the quick", "brown fox", "jumps", "over the", "lazy dog"]
        );
        for line in layout(&fonts, 0, 10.0, text, 60.0) {
            assert!(line.width <= 60.0, "{line:?}");
        }
        // A word wider than the width has a line to itself, and `\n` always breaks.
        let lines: Vec<String> = layout(&fonts, 0, 10.0, "a extraordinarily b\nc", 60.0)
            .iter()
            .map(Line::text)
            .collect();
        assert_eq!(lines, ["a", "extraordinarily", "b", "c"]);
        assert_eq!(measure(&fonts, 0, 10.0, "one\ntwo", 0.0)[1], 20.0);
    }

    #[test]
    fn a_font_that_names_nothing_is_the_default_and_chains_end_in_hack() {
        let fonts = with_cjk();
        assert_eq!(fonts.chain(0), [0, 1]);
        assert_eq!(fonts.chain(1), [1, 0]);
        assert_eq!(fonts.chain(99), [0, 1]);
    }
}
