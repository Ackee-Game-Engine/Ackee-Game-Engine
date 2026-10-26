//! Fonts and text layout for the in-game UI (Phase 31b).
//!
//! [`UiFonts`] is a world resource holding the fonts text can be drawn in: Hack, which is the
//! default and is compiled in, the project's fallback chain (`[ui] fonts` in `ackee.toml`), and
//! the fonts gameplay loads by path (ABI 1.22's `ui_font`). Every font comes from the asset
//! directory or a mounted pack, never from the machine, so text looks the same everywhere.
//!
//! A character is drawn from the first font of its **chain** that has it: the font asked for,
//! then the fonts for the run's locale, then the fallbacks in order, then Hack (or, for the
//! default font, Hack and then the rest). A character no font has is drawn as the first font's
//! missing-glyph box.
//!
//! **Fonts by locale (Phase 70b).** Han characters are shared by Japanese, Chinese and Korean,
//! and each draws many of them its own way, so the project names fonts per locale
//! (`[ui.locale_fonts]` in `ackee.toml`: `ja`, `zh-Hans`, `zh-Hant`, `ko`, and any other
//! locale or language) and the run's locale puts its own ahead of the fallbacks
//! ([`UiFonts::set_locale`]). `zh-TW`, `zh-HK` and `zh-MO` take `zh-Hant`'s fonts and the
//! other Chinese locales `zh-Hans`'s. With none named, the chain is what it always was.
//!
//! [`layout`] breaks text into lines, in UI units: at `\n`, and, given a width, greedily at
//! the places the Unicode Line Breaking Algorithm allows: a piece goes on the line if the line
//! with it still fits, and otherwise starts the next line (a piece wider than the width has a
//! line to itself). Widths are advances at the text's size in UI units plus the fonts' kerning,
//! so measuring ([`measure`]) and drawing break at the same places at any window size, and the
//! host measures exactly what the renderer draws.
//!
//! **Line breaking (Phase 70a).** Break opportunities come from `unicode-linebreak` (UAX #14):
//! after spaces, as before, and also between ideographs and kana, so Chinese and Japanese
//! paragraphs wrap, after hyphens and dashes, and never at a no-break space or before closing
//! punctuation. Thai, Lao, Khmer and Myanmar write words without spaces, which UAX #14 leaves
//! to a dictionary: their runs are broken by ICU4X's dictionary segmenter (`icu_segmenter`).
//! One tailoring: after every space is a place to break, as it always was, where UAX #14 would
//! keep `!`, `?`, `/`, `;` and closing brackets with the word before them even after a space.
//! So text without a width is not broken at all, and a line of words with spaces between them
//! breaks exactly where it did before Phase 70, the one space at a break dropped; what is new
//! is the breaks inside words (after a hyphen or a dash, between ideographs, between Thai
//! words) and the places that hold (a no-break space, a word joiner).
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

pub use ackee_scene::ui::TextStyle;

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
    /// Fonts by locale (Phase 70b), by the locale's key lowercased, as ids.
    locale_fonts: std::collections::BTreeMap<String, Vec<u32>>,
    /// The run's locale, which chooses among them.
    locale: String,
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
            locale_fonts: Default::default(),
            locale: String::new(),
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

    /// Loads the project's fonts by locale (`[ui.locale_fonts]`, Phase 70b), replacing any
    /// before them: for each locale or language, the fonts its text tries before the
    /// fallbacks. A font that cannot be loaded is left out with a warning.
    pub fn set_locale_fonts(&mut self, fonts: &std::collections::BTreeMap<String, Vec<String>>) {
        self.locale_fonts.clear();
        for (locale, paths) in fonts {
            let mut ids = Vec::new();
            for path in paths {
                match self.load(path) {
                    Ok(id) => ids.push(id),
                    Err(error) => {
                        ackee_core::log::warn!(%error, %locale, "locale font left out");
                    }
                }
            }
            self.locale_fonts.insert(locale.to_ascii_lowercase(), ids);
        }
    }

    /// Sets a locale's fonts to fonts already loaded, by id; ids that name none are left out.
    pub fn set_locale_font_ids(&mut self, locale: &str, ids: &[u32]) {
        let ids = ids
            .iter()
            .copied()
            .filter(|&id| (id as usize) < self.faces.len())
            .collect();
        self.locale_fonts.insert(locale.to_ascii_lowercase(), ids);
    }

    /// Sets the run's locale (`ja`, `zh-TW`, `pt-BR`), whose fonts text tries before the
    /// fallbacks from now on.
    pub fn set_locale(&mut self, locale: &str) {
        self.locale = locale.to_owned();
    }

    /// The run's locale, as last set.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// The fonts of the run's locale: those named for the locale itself, else for its script
    /// (`zh-Hant` for `zh-TW`), else for its language; none when nothing is named for it.
    pub fn locale_chain(&self) -> &[u32] {
        if self.locale_fonts.is_empty() {
            return &[];
        }
        font_locale_keys(&self.locale)
            .iter()
            .find_map(|key| self.locale_fonts.get(key))
            .map_or(&[], Vec::as_slice)
    }

    /// A face by id, or `None` for an id that names none.
    pub fn face(&self, id: u32) -> Option<&Arc<Face>> {
        self.faces.get(id as usize)
    }

    /// The faces a font draws from, in order: the font, the run's locale's fonts, the
    /// fallbacks, then Hack. An id that names no font is the default.
    pub fn chain(&self, font: u32) -> Vec<u32> {
        let font = if (font as usize) < self.faces.len() {
            font
        } else {
            0
        };
        let mut chain = vec![font];
        for &id in self
            .locale_chain()
            .iter()
            .chain(&self.fallbacks)
            .chain(std::iter::once(&0))
        {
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

/// The keys a locale's fonts may be named under, most particular first, lowercased: the locale
/// itself, then for Chinese its script (`zh-hant` for Taiwan, Hong Kong and Macau, `zh-hans`
/// for the rest), then its language.
pub fn font_locale_keys(locale: &str) -> Vec<String> {
    let locale = locale.replace('_', "-").to_ascii_lowercase();
    let locale = locale.split(['.', '@']).next().unwrap_or("").to_owned();
    let mut parts = locale.split('-');
    let language = parts.next().unwrap_or("").to_owned();
    let rest: Vec<&str> = parts.collect();
    let mut keys = vec![locale.clone()];
    if language == "zh" {
        let traditional = rest
            .iter()
            .any(|p| matches!(*p, "hant" | "tw" | "hk" | "mo"));
        keys.push(if traditional { "zh-hant" } else { "zh-hans" }.to_owned());
    }
    if !keys.contains(&language) {
        keys.push(language);
    }
    keys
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
    /// Its width in UI units at the size it was laid out at, kerning (and any letter spacing)
    /// included.
    pub width: f32,
    /// The bytes of the laid-out text the line holds, in logical order (Phase 70): a text
    /// field's caret and selection are found through it. An ellipsis the layout added is not
    /// in the text.
    pub source: std::ops::Range<usize>,
    /// Whether it ends its paragraph (at a `\n` or the text's end): justified text leaves such
    /// a line as it is.
    pub ends_paragraph: bool,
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
#[cfg(test)]
fn run_width(fonts: &UiFonts, glyphs: &[Placed], size: f32) -> f32 {
    spaced_width(fonts, glyphs, size, 0.0)
}

/// The width of a run of placed characters at `size`, kerning included, with `spacing` UI
/// units between characters (Phase 70c). No spacing adds nothing, so the sum is the one the
/// layout always made.
fn spaced_width(fonts: &UiFonts, glyphs: &[Placed], size: f32, spacing: f32) -> f32 {
    let mut width = 0.0;
    for (i, glyph) in glyphs.iter().enumerate() {
        if i > 0
            && let Some(k) = kern(fonts, glyphs[i - 1], *glyph, size)
        {
            width += k;
        }
        if i > 0 && spacing != 0.0 {
            width += spacing;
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
fn finish_line(
    fonts: &UiFonts,
    glyphs: Vec<Placed>,
    size: f32,
    spacing: f32,
    source: std::ops::Range<usize>,
    ends_paragraph: bool,
) -> Line {
    let glyphs = if needs_shaping(&glyphs.iter().map(|g| g.character).collect::<String>()) {
        shape_line(fonts, &glyphs)
    } else {
        glyphs
    };
    let width = spaced_width(fonts, &glyphs, size, spacing);
    Line {
        glyphs,
        width,
        source,
        ends_paragraph,
    }
}

/// Where a paragraph (text without `\n`) may break, by the Unicode Line Breaking Algorithm
/// (UAX #14) alone: the byte offset each line after a break would start at, and whether the
/// break is mandatory (a line separator, a carriage return). The paragraph's end is not
/// included. Runs UAX #14 leaves to a dictionary (class SA) are not broken here; see
/// [`break_opportunities`].
pub fn uax14_breaks(paragraph: &str) -> Vec<(usize, bool)> {
    unicode_linebreak::linebreaks(paragraph)
        .filter(|&(at, _)| at < paragraph.len())
        .map(|(at, kind)| (at, kind == unicode_linebreak::BreakOpportunity::Mandatory))
        .collect()
}

/// Whether a character is of the line-break class SA (Complex Context Dependent): Thai, Lao,
/// Khmer, Myanmar and the other scripts whose words are found with a dictionary.
fn complex_context(character: char) -> bool {
    unicode_linebreak::break_property(u32::from(character))
        == unicode_linebreak::BreakClass::ComplexContext
}

/// ICU4X's line segmenter with the dictionaries for Thai, Lao, Khmer and Myanmar, made once.
fn dictionary_segmenter() -> &'static icu_segmenter::LineSegmenterBorrowed<'static> {
    static SEGMENTER: std::sync::OnceLock<icu_segmenter::LineSegmenterBorrowed<'static>> =
        std::sync::OnceLock::new();
    SEGMENTER.get_or_init(|| icu_segmenter::LineSegmenter::new_dictionary(Default::default()))
}

/// Where a paragraph may break (Phase 70a): [`uax14_breaks`], with the breaks inside each run
/// of Thai, Lao, Khmer or Myanmar found by ICU4X's dictionary segmenter, and after every space
/// (the engine's one tailoring of UAX #14), in order.
pub fn break_opportunities(paragraph: &str) -> Vec<(usize, bool)> {
    let mut breaks = uax14_breaks(paragraph);
    if !paragraph.chars().any(complex_context) {
        return with_every_space(paragraph, breaks);
    }
    // Each run of SA characters, broken between its words.
    let mut run: Option<usize> = None;
    let mut runs = Vec::new();
    for (at, character) in paragraph.char_indices() {
        match (run, complex_context(character)) {
            (None, true) => run = Some(at),
            (Some(start), false) => {
                runs.push(start..at);
                run = None;
            }
            _ => {}
        }
    }
    if let Some(start) = run {
        runs.push(start..paragraph.len());
    }
    for range in runs {
        let text = &paragraph[range.clone()];
        for at in dictionary_segmenter().segment_str(text) {
            if at > 0 && at < text.len() {
                breaks.push((range.start + at, false));
            }
        }
    }
    with_every_space(paragraph, breaks)
}

/// The engine's one tailoring of UAX #14: after every space is a place to break, as it was
/// before Phase 70, so text that wrapped between its words wraps there still. UAX #14 alone
/// keeps `!`, `?`, `/`, `;` and closing brackets with the word before them even after a space
/// (LB13), and breaks a run of spaces only at its end.
fn with_every_space(paragraph: &str, mut breaks: Vec<(usize, bool)>) -> Vec<(usize, bool)> {
    breaks.extend(
        paragraph
            .match_indices(' ')
            .map(|(at, _)| (at + 1, false))
            .filter(|&(at, _)| at < paragraph.len()),
    );
    breaks.sort_unstable();
    // A mandatory break and an allowed one at the same place are the mandatory one.
    breaks.dedup_by(|later, earlier| {
        if later.0 == earlier.0 {
            earlier.1 |= later.1;
            true
        } else {
            false
        }
    });
    breaks
}

/// Breaks `text` in `font` at `size` UI units into lines: at `\n`, and where a line would be
/// wider than `max_width` (no wrapping at zero or less), at the last place before it that the
/// Unicode Line Breaking Algorithm allows ([`break_opportunities`]). One space at a break is
/// dropped; other spaces are kept as written.
pub fn layout(fonts: &UiFonts, font: u32, size: f32, text: &str, max_width: f32) -> Vec<Line> {
    layout_styled(fonts, font, size, text, max_width, &TextStyle::default())
}

/// [`layout`] with a [`TextStyle`] (Phase 70c): letter spacing widens every line, and
/// `max_lines` cuts the text short, ending it in "…" with `ellipsis` (as it does a line too
/// wide for `max_width` that cannot be broken). The default style is [`layout`] exactly.
pub fn layout_styled(
    fonts: &UiFonts,
    font: u32,
    size: f32,
    text: &str,
    max_width: f32,
    style: &TextStyle,
) -> Vec<Line> {
    let chain = fonts.chain(font);
    let place = |character| Placed {
        character,
        face: fonts.pick(&chain, character),
        shaped: None,
    };
    let spacing = style.letter_spacing;
    let wrapping = max_width > 0.0 && max_width.is_finite();
    let mut lines = Vec::new();
    // Each line's paragraph, as a byte range of `text`, for the ellipsis.
    let mut paragraphs = Vec::new();
    let mut offset = 0;
    for raw in text.split('\n') {
        let paragraph = raw.strip_suffix('\r').unwrap_or(raw);
        let glyphs: Vec<Placed> = paragraph.chars().map(place).collect();
        // The byte each glyph starts at, and the paragraph's end.
        let bytes: Vec<usize> = paragraph
            .char_indices()
            .map(|(at, _)| at)
            .chain(std::iter::once(paragraph.len()))
            .collect();
        let ranges = if wrapping {
            let mut glyph_at_byte = vec![0usize; paragraph.len() + 1];
            for (index, &byte) in bytes.iter().enumerate() {
                glyph_at_byte[byte] = index;
            }
            // Breaks as indices into the glyphs, the paragraph's end last.
            let breaks: Vec<(usize, bool)> = break_opportunities(paragraph)
                .into_iter()
                .map(|(at, mandatory)| (glyph_at_byte[at], mandatory))
                .chain(std::iter::once((glyphs.len(), true)))
                .collect();
            wrap(fonts, &glyphs, &breaks, size, spacing, max_width)
        } else {
            vec![(0, glyphs.len())]
        };
        let count = ranges.len();
        for (i, (start, end)) in ranges.into_iter().enumerate() {
            lines.push(finish_line(
                fonts,
                glyphs[start..end].to_vec(),
                size,
                spacing,
                offset + bytes[start]..offset + bytes[end],
                i + 1 == count,
            ));
            paragraphs.push(offset..offset + paragraph.len());
        }
        offset += raw.len() + 1;
    }
    let kept = match style.max_lines {
        0 => lines.len(),
        most => lines.len().min(most as usize),
    };
    let cut = kept < lines.len();
    let too_wide = wrapping && lines[..kept].last().is_some_and(|l| l.width > max_width);
    lines.truncate(kept);
    if style.ellipsis && (cut || too_wide) {
        let last = lines.len() - 1;
        let start = lines[last].source.start;
        let rest = &text[start..paragraphs[last].end];
        let mut glyphs: Vec<Placed> = rest.chars().map(place).collect();
        let ellipsis = place('\u{2026}');
        // The longest start of the rest that fits with the ellipsis after it, its width summed
        // once from the left as `spaced_width` sums it. Without a width, the last line is its
        // whole paragraph and the ellipsis follows it.
        if wrapping {
            let mut width = 0.0;
            let mut keep = 0;
            for i in 0..glyphs.len() {
                if i > 0 {
                    if let Some(k) = kern(fonts, glyphs[i - 1], glyphs[i], size) {
                        width += k;
                    }
                    if spacing != 0.0 {
                        width += spacing;
                    }
                }
                width += advance(fonts, glyphs[i], size);
                let mut with = width;
                if let Some(k) = kern(fonts, glyphs[i], ellipsis, size) {
                    with += k;
                }
                if spacing != 0.0 {
                    with += spacing;
                }
                if with + advance(fonts, ellipsis, size) > max_width {
                    break;
                }
                keep = i + 1;
            }
            glyphs.truncate(keep);
        }
        while glyphs.last().is_some_and(|g| g.character.is_whitespace()) {
            glyphs.pop();
        }
        let kept_bytes: usize = glyphs.iter().map(|g| g.character.len_utf8()).sum();
        glyphs.push(ellipsis);
        lines[last] = finish_line(
            fonts,
            glyphs,
            size,
            spacing,
            start..start + kept_bytes,
            true,
        );
    }
    lines
}

/// Where a line that breaks at `end` ends: the characters that end a line by themselves (a
/// line separator, a carriage return) are dropped, and at a break between pieces (`between`)
/// one space.
fn line_end(glyphs: &[Placed], start: usize, end: usize, between: bool) -> usize {
    let mut end = end;
    while end > start
        && matches!(
            glyphs[end - 1].character,
            '\r' | '\u{2028}' | '\u{2029}' | '\u{85}' | '\u{0B}' | '\u{0C}'
        )
    {
        end -= 1;
    }
    if between && end > start && glyphs[end - 1].character == ' ' {
        end -= 1;
    }
    end
}

/// Lays out one paragraph's `glyphs` greedily at `breaks` (glyph indices in order, the
/// paragraph's end last and mandatory), as each line's first and last glyph indices. The
/// width of a line with the next piece on it is summed from the line's start in order,
/// kerning included, which is the sum the word-by-word layout before Phase 70 made: a line of
/// words breaks where it always did, to the bit.
fn wrap(
    fonts: &UiFonts,
    glyphs: &[Placed],
    breaks: &[(usize, bool)],
    size: f32,
    spacing: f32,
    max_width: f32,
) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let mut start = 0;
    // The last break taken onto the line.
    let mut taken = 0;
    for &(at, mandatory) in breaks {
        // Nothing on the line yet: the next piece goes on it whatever its width, as a first
        // word always did.
        let last = at == glyphs.len();
        let empty = line_end(glyphs, start, taken.max(start), true) == start;
        let end = line_end(glyphs, start, at, !last);
        if !empty && spaced_width(fonts, &glyphs[start..end], size, spacing) > max_width {
            // The line ends at the last break taken, and this piece starts the next.
            lines.push((start, line_end(glyphs, start, taken, true)));
            start = taken;
        }
        taken = at;
        if mandatory {
            lines.push((start, line_end(glyphs, start, at, !last)));
            start = at;
        }
    }
    lines
}

/// The size `text` is drawn at in UI units: its widest line, and `size` times its lines.
pub fn measure(fonts: &UiFonts, font: u32, size: f32, text: &str, max_width: f32) -> [f32; 2] {
    let lines = layout(fonts, font, size, text, max_width);
    let width = lines.iter().map(|l| l.width).fold(0.0, f32::max);
    [width, size * lines.len() as f32]
}

/// The distance between lines of text at `size` in a style: `size`, or `line_height` times it.
pub fn line_advance(size: f32, style: &TextStyle) -> f32 {
    if style.line_height > 0.0 {
        size * style.line_height
    } else {
        size
    }
}

/// [`measure`] with a [`TextStyle`] (Phase 70c): its widest line (a justified one is as wide
/// as `max_width`), and its lines' height at the style's line height.
pub fn measure_styled(
    fonts: &UiFonts,
    font: u32,
    size: f32,
    text: &str,
    max_width: f32,
    style: &TextStyle,
) -> [f32; 2] {
    let lines = layout_styled(fonts, font, size, text, max_width, style);
    let mut width = lines.iter().map(|l| l.width).fold(0.0, f32::max);
    if style.justify && max_width > 0.0 && lines.iter().any(|l| !l.ends_paragraph) {
        width = width.max(max_width);
    }
    [width, line_advance(size, style) * lines.len() as f32]
}

#[cfg(test)]
mod tests {
    use super::*;

    const CJK: &[u8] = include_bytes!("../tests/fonts/NotoSansSC-subset.otf");

    /// How many tests of the Unicode data `unicode-linebreak` 0.1.5 answers differently, all
    /// of them in three corners of the algorithm (see `uax14_matches_the_unicode_test_data`).
    const KNOWN_UAX14_DIFFERENCES: usize = 59;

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

    /// The layout before Phase 70, word by word between ASCII spaces, kept to check that a
    /// line of words still breaks where it did.
    fn before_phase_70(
        fonts: &UiFonts,
        font: u32,
        size: f32,
        text: &str,
        max_width: f32,
    ) -> Vec<Line> {
        let chain = fonts.chain(font);
        let place = |character| Placed {
            character,
            face: fonts.pick(&chain, character),
            shaped: None,
        };
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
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
                    lines.push(finish_line(
                        fonts,
                        std::mem::take(&mut current),
                        size,
                        0.0,
                        0..0,
                        false,
                    ));
                    current = word;
                }
            }
            lines.push(finish_line(fonts, current, size, 0.0, 0..0, true));
        }
        lines
    }

    #[test]
    fn a_line_of_words_breaks_exactly_where_it_did_before_phase_70() {
        let fonts = with_cjk();
        let corpus = [
            "the quick brown fox jumps over the lazy dog",
            "Press Space to continue. Hold Shift to run, and Ctrl to crouch.",
            "Volume  80%   (double spaces kept)",
            "Wait ! Really ? Yes / no ; (maybe) [later]",
            "Supercalifragilisticexpialidocious is a long word",
            "Ünïcödé façade naïve café, Ελληνικά και Кириллица",
            "Score 1200 / Best 3400: new record!",
            "",
            " leading space",
            "a\nb c d e f g\r\nh",
        ];
        for text in corpus {
            for size in [10.0, 17.0, 24.0] {
                for width in [1.0, 30.0, 60.0, 61.5, 120.0, 200.0, 333.3, 1000.0] {
                    let now = layout(&fonts, 0, size, text, width);
                    let before = before_phase_70(&fonts, 0, size, text, width);
                    assert_eq!(now.len(), before.len(), "{text:?} at {size} in {width}");
                    for (a, b) in now.iter().zip(&before) {
                        assert_eq!(a.text(), b.text(), "{text:?} at {size} in {width}");
                        assert_eq!(a.width.to_bits(), b.width.to_bits(), "{text:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_run_of_spaces_breaks_as_it_did() {
        // After every space is a place to break, so a run of spaces breaks as the word-by-word
        // layout broke it, one space dropped at the break. Inside a line, spaces stay.
        let fonts = UiFonts::default();
        let lines: Vec<String> = layout(&fonts, 0, 10.0, "go  far   away", 40.0)
            .iter()
            .map(Line::text)
            .collect();
        assert_eq!(lines, ["go ", "far  ", "away"]);
        assert_eq!(
            layout(&fonts, 0, 10.0, "go  far", 1000.0)[0].text(),
            "go  far"
        );
    }

    #[test]
    fn uax14_matches_the_unicode_test_data() {
        let data = include_str!("../tests/data/LineBreakTest-15.0.0.txt");
        let (mut passed, mut failed) = (0, Vec::new());
        for line in data
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let mut text = String::new();
            let mut expected = Vec::new();
            for token in line.split_whitespace() {
                match token {
                    "\u{F7}" => expected.push(text.len()),
                    "\u{D7}" => {}
                    hex => {
                        text.push(char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap())
                    }
                }
            }
            // The test marks the start and the end; breaks are the places between.
            expected.retain(|&at| at > 0 && at < text.len());
            let found: Vec<usize> = uax14_breaks(&text).iter().map(|b| b.0).collect();
            if found == expected {
                passed += 1;
            } else {
                failed.push(line.to_owned());
            }
        }
        // unicode-linebreak 0.1.5 differs from the 15.0 tests in three places, none of which
        // moves a break in running text: it does not tell East Asian wide opening brackets
        // (U+2329, U+FF08) from narrow ones (LB30), it does not know an unassigned pictograph
        // takes an emoji modifier (LB30b, U+1F02C), and it leaves out the tests' tailoring of
        // numbers (UAX #14's example 7: currency, percent and separators round digits).
        let numeric = |line: &str| {
            [
                "0024", "0025", "0029", "002C", "002E", "002F", "0030", "0031", "0032", "0033",
                "0034", "005C", "007D",
            ]
            .iter()
            .any(|code| line.contains(code))
        };
        let explained = |line: &&String| {
            line.contains("2329")
                || line.contains("FF08")
                || line.contains("1F02C")
                || numeric(line)
        };
        let unexplained: Vec<&String> = failed.iter().filter(|l| !explained(l)).collect();
        assert!(unexplained.is_empty(), "{unexplained:#?}");
        assert_eq!(
            failed.len(),
            KNOWN_UAX14_DIFFERENCES,
            "{passed} pass, {} fail: {:#?}",
            failed.len(),
            failed
        );
        assert!(passed > 7500, "{passed}");
    }

    #[test]
    fn chinese_and_japanese_wrap_between_characters() {
        let fonts = with_cjk();
        // Each ideograph is a place to break: a width of three holds three.
        let one = fonts
            .face(1)
            .unwrap()
            .font
            .metrics('\u{4F60}', 20.0)
            .advance_width;
        let lines: Vec<String> = layout(
            &fonts,
            0,
            20.0,
            "\u{4F60}\u{597D}\u{4F60}\u{597D}\u{4F60}\u{597D}\u{4F60}",
            one * 3.0 + 0.5,
        )
        .iter()
        .map(Line::text)
        .collect();
        assert_eq!(
            lines,
            [
                "\u{4F60}\u{597D}\u{4F60}",
                "\u{597D}\u{4F60}\u{597D}",
                "\u{4F60}"
            ]
        );
        // Closing punctuation never starts a line: the full stop stays with what it ends.
        let breaks: Vec<usize> = break_opportunities("\u{4F60}\u{597D}\u{3002}\u{4F60}")
            .iter()
            .map(|b| b.0)
            .collect();
        assert_eq!(
            breaks,
            [3, 9],
            "between the ideographs, never before the stop"
        );
        // Japanese: kana and kanji break between them; a small kana (strict) does not start one.
        let breaks: Vec<usize> = break_opportunities("\u{3061}\u{3087}\u{3063}\u{3068}")
            .iter()
            .map(|b| b.0)
            .collect();
        assert_eq!(breaks, [9], "only before \u{3068}");
    }

    #[test]
    fn no_break_spaces_hold() {
        let fonts = UiFonts::default();
        // Hack at 10 is 6.021 a character: "10\u{A0}km" is five, wider than four.
        let lines: Vec<String> = layout(&fonts, 0, 10.0, "go 10\u{A0}km now", 26.0)
            .iter()
            .map(Line::text)
            .collect();
        assert_eq!(lines, ["go", "10\u{A0}km", "now"]);
        assert!(break_opportunities("a\u{A0}b\u{202F}c\u{2060}d").is_empty());
        // A hyphen is a place to break, after it.
        assert_eq!(break_opportunities("well-known"), [(5, false)]);
    }

    #[test]
    fn thai_breaks_between_words_by_dictionary() {
        // "Hello, welcome" with no spaces in its words: UAX #14 alone has nowhere to break.
        let text = "\u{E2A}\u{E27}\u{E31}\u{E2A}\u{E14}\u{E35}\u{E04}\u{E23}\u{E31}\u{E1A}";
        assert!(uax14_breaks(text).is_empty());
        let breaks = break_opportunities(text);
        // สวัสดี | ครับ: six characters of three bytes each, then the second word.
        assert_eq!(breaks, [(18, false)], "{breaks:?}");
        // In a line, the Thai is broken by dictionary and the Latin as before.
        let mixed = format!("Thai {text} ok");
        let found: Vec<usize> = break_opportunities(&mixed).iter().map(|b| b.0).collect();
        assert_eq!(found, [5, 23, 36]);
    }

    #[test]
    fn a_style_cuts_text_short_with_an_ellipsis_and_spaces_it() {
        let fonts = UiFonts::default();
        let text = "the quick brown fox jumps over the lazy dog";
        let style = TextStyle {
            max_lines: 2,
            ellipsis: true,
            ..Default::default()
        };
        // Hack at 10 is 6.021 a character: 60 units hold nine.
        let lines: Vec<String> = layout_styled(&fonts, 0, 10.0, text, 60.0, &style)
            .iter()
            .map(Line::text)
            .collect();
        assert_eq!(lines, ["the quick", "brown fo\u{2026}"]);
        let cut = &layout_styled(&fonts, 0, 10.0, text, 60.0, &style)[1];
        assert_eq!(
            &text[cut.source.clone()],
            "brown fo",
            "the ellipsis is not in the text"
        );
        assert!(cut.width <= 60.0);
        // Without the ellipsis the lines are only cut; a word too wide for one line ends in
        // one too.
        let lines = layout_styled(
            &fonts,
            0,
            10.0,
            text,
            60.0,
            &TextStyle {
                max_lines: 1,
                ..Default::default()
            },
        );
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text(), "the quick");
        let long = layout_styled(
            &fonts,
            0,
            10.0,
            "extraordinarily",
            60.0,
            &TextStyle {
                ellipsis: true,
                ..Default::default()
            },
        );
        assert_eq!(long[0].text(), "extraord\u{2026}");
        // Letter spacing: nine characters are eight gaps wider, and wrap sooner.
        let spaced = TextStyle {
            letter_spacing: 2.0,
            ..Default::default()
        };
        let plain = measure(&fonts, 0, 10.0, "the quick", 0.0)[0];
        let wide = measure_styled(&fonts, 0, 10.0, "the quick", 0.0, &spaced)[0];
        assert!((wide - plain - 16.0).abs() < 1e-4, "{plain} {wide}");
        assert_eq!(
            layout_styled(&fonts, 0, 10.0, "the quick", 60.0, &spaced).len(),
            2
        );
        // Line height and justification in the measure.
        let tall = TextStyle {
            line_height: 1.5,
            justify: true,
            ..Default::default()
        };
        assert_eq!(
            measure_styled(&fonts, 0, 10.0, text, 60.0, &tall),
            [60.0, 75.0]
        );
        // The default style is the plain layout.
        assert_eq!(
            layout_styled(&fonts, 0, 10.0, text, 60.0, &TextStyle::default()),
            layout(&fonts, 0, 10.0, text, 60.0)
        );
    }

    #[test]
    fn han_takes_the_font_of_the_runs_locale() {
        let fonts = || {
            let mut fonts = with_cjk();
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts");
            for (key, file) in [
                ("ja", "NotoSansJP-subset.otf"),
                ("zh-Hant", "NotoSansTC-subset.otf"),
                ("ko", "NotoSansKR-subset.otf"),
            ] {
                let bytes = std::fs::read(dir.join(file)).unwrap();
                let id = fonts.add(file, Face::from_bytes(file, &bytes).unwrap());
                fonts.set_locale_font_ids(key, &[id]);
            }
            fonts
        };
        let face_of = |locale: &str, character: char| {
            let mut fonts = fonts();
            fonts.set_locale(locale);
            layout(&fonts, 0, 20.0, &character.to_string(), 0.0)[0].glyphs[0].face
        };
        // 1 is the project's fallback (Simplified Chinese); 2, 3 and 4 the locales' fonts.
        assert_eq!(face_of("ja", '\u{76F4}'), 2);
        assert_eq!(face_of("ja-JP", '\u{76F4}'), 2, "by the language");
        assert_eq!(face_of("zh-TW", '\u{76F4}'), 3, "Taiwan reads Traditional");
        assert_eq!(face_of("zh_HK.UTF-8", '\u{76F4}'), 3);
        assert_eq!(face_of("ko", '\u{76F4}'), 4);
        // A locale with no fonts of its own, and Simplified Chinese, which names none here,
        // keep the chain as it was.
        assert_eq!(face_of("en", '\u{4F60}'), 1);
        assert_eq!(face_of("zh-CN", '\u{4F60}'), 1);
        // Latin is drawn by the font asked for whatever the locale.
        assert_eq!(face_of("ja", 'A'), 0);
        assert_eq!(
            font_locale_keys("zh-Hant-TW"),
            ["zh-hant-tw", "zh-hant", "zh"]
        );
        assert_eq!(font_locale_keys("zh"), ["zh", "zh-hans"]);
        // With no fonts by locale, the chain is what it always was.
        let mut plain = with_cjk();
        plain.set_locale("ja");
        assert_eq!(plain.chain(0), [0, 1]);
    }

    #[test]
    fn a_font_that_names_nothing_is_the_default_and_chains_end_in_hack() {
        let fonts = with_cjk();
        assert_eq!(fonts.chain(0), [0, 1]);
        assert_eq!(fonts.chain(1), [1, 0]);
        assert_eq!(fonts.chain(99), [0, 1]);
    }
}
