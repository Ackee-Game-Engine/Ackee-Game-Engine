//! Rich text (Phase 59b): inline spans in a UI text draw.
//!
//! | Markup | Span |
//! | --- | --- |
//! | `[color=#ff8800]…[/color]` (`#rrggbb` or `#rrggbbaa`) | its colour |
//! | `[b]…[/b]` | bold, through the draw's bold font |
//! | `[size=40]…[/size]` | its size in UI units |
//! | `[img=ui/coin.png]` | an image as tall as the text |
//! | `[icon=Jump]` | the button an action is bound to on the device the player last touched |
//! | `[[` | a literal `[` |
//!
//! An icon becomes `[img=ui/glyphs/<binding>.png|<label>]` before drawing
//! ([`resolve_icons`]): the image where the game has it, its label in brackets where not, so
//! "Press [icon=Jump]" shows the pad's south button after the pad was touched and "Space"
//! after the keyboard was.

/// One run of text, or an image, and how it is drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub color: Option<[f32; 4]>,
    pub bold: bool,
    pub size: Option<f32>,
    /// An image's path, and the label drawn when there is no such image.
    pub image: Option<(String, String)>,
    /// An action whose button glyph goes here, not yet resolved.
    pub icon: Option<String>,
}

/// Whether `text` has any markup: one without is drawn exactly as plain text is.
pub fn has_markup(text: &str) -> bool {
    text.contains('[')
}

fn hex_color(text: &str) -> Option<[f32; 4]> {
    let hex = text.strip_prefix('#')?;
    let byte = |i: usize| {
        u8::from_str_radix(hex.get(i..i + 2)?, 16)
            .ok()
            .map(|v| f32::from(v) / 255.0)
    };
    match hex.len() {
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 1.0]),
        8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
        _ => None,
    }
}

/// The spans of a marked-up string, adjacent text with the same style merged. Unknown or
/// malformed tags are kept as text.
pub fn parse(text: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let (mut colors, mut sizes): (Vec<[f32; 4]>, Vec<f32>) = (Vec::new(), Vec::new());
    let mut bold = 0u32;
    let push_text =
        |spans: &mut Vec<Span>, s: &str, color: Option<[f32; 4]>, bold: bool, size: Option<f32>| {
            if s.is_empty() {
                return;
            }
            match spans.last_mut() {
                Some(last)
                    if last.image.is_none()
                        && last.icon.is_none()
                        && last.color == color
                        && last.bold == bold
                        && last.size == size =>
                {
                    last.text.push_str(s)
                }
                _ => spans.push(Span {
                    text: s.to_owned(),
                    color,
                    bold,
                    size,
                    ..Default::default()
                }),
            }
        };
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        push_text(
            &mut spans,
            &rest[..at],
            colors.last().copied(),
            bold > 0,
            sizes.last().copied(),
        );
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("[[") {
            push_text(
                &mut spans,
                "[",
                colors.last().copied(),
                bold > 0,
                sizes.last().copied(),
            );
            rest = after;
            continue;
        }
        let Some(end) = tail.find(']') else {
            push_text(
                &mut spans,
                tail,
                colors.last().copied(),
                bold > 0,
                sizes.last().copied(),
            );
            rest = "";
            break;
        };
        let tag = &tail[1..end];
        let handled = match tag.split_once('=') {
            Some(("color", value)) => hex_color(value).map(|c| colors.push(c)).is_some(),
            Some(("size", value)) => value
                .parse::<f32>()
                .ok()
                .filter(|v| *v > 0.0)
                .map(|v| sizes.push(v))
                .is_some(),
            Some(("img", value)) => {
                let (path, label) = value.split_once('|').unwrap_or((value, ""));
                spans.push(Span {
                    color: colors.last().copied(),
                    size: sizes.last().copied(),
                    image: Some((path.to_owned(), label.to_owned())),
                    ..Default::default()
                });
                true
            }
            Some(("icon", value)) => {
                spans.push(Span {
                    color: colors.last().copied(),
                    size: sizes.last().copied(),
                    icon: Some(value.to_owned()),
                    ..Default::default()
                });
                true
            }
            _ => match tag {
                "b" => {
                    bold += 1;
                    true
                }
                "/b" => {
                    bold = bold.saturating_sub(1);
                    true
                }
                "/color" => colors.pop().is_some(),
                "/size" => sizes.pop().is_some(),
                _ => false,
            },
        };
        if !handled {
            push_text(
                &mut spans,
                &tail[..=end],
                colors.last().copied(),
                bold > 0,
                sizes.last().copied(),
            );
        }
        rest = &tail[end + 1..];
    }
    push_text(
        &mut spans,
        rest,
        colors.last().copied(),
        bold > 0,
        sizes.last().copied(),
    );
    spans
}

/// Replaces every `[icon=Action]` with `[img=<path>|<label>]` from `glyph(action)`, or with
/// the action's name in brackets when it has no binding.
pub fn resolve_icons(text: &str, glyph: impl Fn(&str) -> Option<(String, String)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("[icon=") {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 6..];
        let Some(end) = tail.find(']') else {
            out.push_str(&rest[at..]);
            return out;
        };
        let action = &tail[..end];
        match glyph(action) {
            Some((path, label)) => out.push_str(&format!("[img={path}|{label}]")),
            None => out.push_str(&format!("[[{action}]")),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// A binding's glyph image under `ui/glyphs/` and its label: `KeyW` is `W`, `Space` stays.
pub fn glyph_for(binding_name: &str) -> (String, String) {
    let label = binding_name
        .strip_prefix("Key")
        .filter(|rest| rest.len() == 1)
        .or_else(|| binding_name.strip_prefix("Digit"))
        .unwrap_or(binding_name)
        .to_owned();
    (format!("ui/glyphs/{binding_name}.png"), label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_carry_colour_bold_size_and_images() {
        let spans = parse(
            "Press [b]now[/b] for [color=#ff0000]red[/color] [size=40]big[/size][img=ui/coin.png] [[x]",
        );
        let texts: Vec<_> = spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Press ", "now", " for ", "red", " ", "big", "", " [x]"]
        );
        assert!(spans[1].bold);
        assert_eq!(spans[3].color, Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(spans[5].size, Some(40.0));
        assert_eq!(spans[6].image, Some(("ui/coin.png".into(), String::new())));
        assert_eq!(
            parse("plain"),
            [Span {
                text: "plain".into(),
                ..Default::default()
            }]
        );
        assert!(!has_markup("plain"));
        // Malformed tags are text.
        assert_eq!(parse("[nope] [color=bad]x")[0].text, "[nope] [color=bad]x");
    }

    #[test]
    fn icons_follow_the_device() {
        let pad = |action: &str| (action == "Jump").then(|| glyph_for("PadSouth"));
        let keys = |action: &str| (action == "Jump").then(|| glyph_for("Space"));
        assert_eq!(
            resolve_icons("Press [icon=Jump]!", pad),
            "Press [img=ui/glyphs/PadSouth.png|PadSouth]!"
        );
        assert_eq!(
            resolve_icons("Press [icon=Jump]!", keys),
            "Press [img=ui/glyphs/Space.png|Space]!"
        );
        assert_eq!(resolve_icons("[icon=Fly]", keys), "[[Fly]");
        assert_eq!(glyph_for("KeyW").1, "W");
    }
}
