//! Finding and rewriting the paths a text asset names.
//!
//! A reference is a quoted string that names a file in the asset directory, either as other
//! assets write it (relative to the asset root, forward slashes: `"textures/brick.png"`) or
//! relative to the referring file's own folder, which is how a glTF names its buffers and
//! images. Comments are skipped, so a path in a note is not a dependency.

/// The longest string worth reading as a path; a glTF's embedded `data:` URIs are megabytes.
const MAX_PATH: usize = 1024;

/// A quoted string and the line it starts on (from 1).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Quoted {
    pub text: String,
    pub line: u32,
}

/// The quoted strings in RON or JSON text, comments skipped, escapes undone, strings that
/// cannot be a path (empty, very long, or holding a newline) left out.
pub fn quoted_strings(text: &str) -> Vec<Quoted> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut line = 1u32;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => {
                line += 1;
                at += 1;
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at += 2;
                while at < bytes.len() && !(bytes[at] == b'*' && bytes.get(at + 1) == Some(&b'/')) {
                    if bytes[at] == b'\n' {
                        line += 1;
                    }
                    at += 1;
                }
                at += 2;
            }
            b'"' => {
                let start_line = line;
                let mut value = Vec::new();
                let mut usable = true;
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    match bytes[at] {
                        b'\\' if at + 1 < bytes.len() => {
                            match bytes[at + 1] {
                                b'"' => value.push(b'"'),
                                b'\\' => value.push(b'\\'),
                                b'/' => value.push(b'/'),
                                // Any other escape is not in a path anyone writes.
                                _ => usable = false,
                            }
                            at += 2;
                        }
                        b'\n' => {
                            line += 1;
                            usable = false;
                            at += 1;
                        }
                        byte => {
                            value.push(byte);
                            at += 1;
                        }
                    }
                }
                at += 1;
                if usable
                    && !value.is_empty()
                    && value.len() <= MAX_PATH
                    && let Ok(value) = String::from_utf8(value)
                {
                    out.push(Quoted {
                        text: value,
                        line: start_line,
                    });
                }
            }
            // A raw string, `r"..."` or `r#"..."#`, is skipped whole: nobody writes paths so.
            b'r' if matches!(bytes.get(at + 1), Some(b'#' | b'"'))
                && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric()) =>
            {
                let hashes = bytes[at + 1..].iter().take_while(|&&b| b == b'#').count();
                if bytes.get(at + 1 + hashes) != Some(&b'"') {
                    at += 1;
                    continue;
                }
                at += 2 + hashes;
                let close: Vec<u8> = std::iter::once(b'"')
                    .chain(std::iter::repeat_n(b'#', hashes))
                    .collect();
                while at < bytes.len() && !bytes[at..].starts_with(&close) {
                    if bytes[at] == b'\n' {
                        line += 1;
                    }
                    at += 1;
                }
                at += close.len();
            }
            _ => at += 1,
        }
    }
    out
}

/// `path` with `.` and `..` resolved and backslashes made forward; `None` if it climbs out.
pub fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The folder part of an asset name: `models/robot.gltf` is in `models`.
pub fn folder_of(name: &str) -> &str {
    name.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The asset names `reference` (written in `file`) could mean: as written from the root, then
/// relative to `file`'s folder. URIs (`data:`, `http:`) and absolute paths name nothing here.
pub fn candidates(file: &str, reference: &str) -> Vec<String> {
    if reference.contains("://")
        || reference.starts_with("data:")
        || reference.starts_with('/')
        || reference.as_bytes().get(1) == Some(&b':')
    {
        return Vec::new();
    }
    let decoded = percent_decode(reference);
    let mut out = Vec::new();
    if let Some(from_root) = normalize(&decoded) {
        out.push(from_root);
    }
    let folder = folder_of(file);
    if !folder.is_empty()
        && let Some(relative) = normalize(&format!("{folder}/{decoded}"))
        && !out.contains(&relative)
    {
        out.push(relative);
    }
    out
}

/// glTF URIs may be percent-encoded (`my%20texture.png`).
fn percent_decode(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && at + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[at + 1..at + 3], 16)
        {
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The path from `folder` (an asset folder, `""` for the root) to `target` (an asset name),
/// as a relative reference: `../textures/a.png`.
pub fn relative_from(folder: &str, target: &str) -> String {
    let from: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    let to: Vec<&str> = target.split('/').filter(|p| !p.is_empty()).collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = std::iter::repeat_n("..", from.len() - common).collect();
    parts.extend(&to[common..]);
    parts.join("/")
}

/// `text` with every quoted reference to `old` (and, for a folder, to anything in it) written
/// from the root replaced by `new`: only whole strings, so a name inside other text is left.
pub fn rewrite_root_references(text: &str, old: &str, new: &str) -> String {
    text.replace(&format!("\"{old}\""), &format!("\"{new}\""))
        .replace(&format!("\"{old}/"), &format!("\"{new}/"))
}

/// Rewrites the quoted strings of `text` (a file named `file`, now at `new_file`) that `map`
/// says moved: each string is resolved as [`candidates`] does, and one that names a moved
/// asset is written again the way it was written (from the root, or relative to the file).
/// `map` takes an old asset name to its new one. Returns the new text and how many strings
/// changed.
pub fn rewrite_moved(
    text: &str,
    file: &str,
    new_file: &str,
    map: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&str) -> bool,
) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut changed = 0;
    let mut last = 0;
    for (start, end, value) in string_spans(text) {
        let replacement = (|| {
            let decoded = percent_decode(&value);
            if let Some(from_root) = normalize(&decoded)
                && (exists(&from_root) || map(&from_root).is_some())
                && !decoded.starts_with("..")
            {
                // Written from the root: rewrite only if it moved.
                return map(&from_root);
            }
            let folder = folder_of(file);
            let relative = normalize(&format!("{folder}/{decoded}"))?;
            let moved = map(&relative);
            if !(moved.is_some() || (exists(&relative) && file != new_file)) {
                return None;
            }
            let target = moved.unwrap_or(relative);
            let rewritten = relative_from(folder_of(new_file), &target);
            (rewritten != decoded).then_some(rewritten)
        })();
        if let Some(new_value) = replacement {
            out.push_str(&text[last..start]);
            out.push('"');
            out.push_str(&escape(&new_value));
            out.push('"');
            last = end;
            changed += 1;
        }
    }
    out.push_str(&text[last..]);
    (out, changed)
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Every plain quoted string's byte span (quotes included) and value, comments skipped.
fn string_spans(text: &str) -> Vec<(usize, usize, String)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at += 2;
                while at < bytes.len() && !(bytes[at] == b'*' && bytes.get(at + 1) == Some(&b'/')) {
                    at += 1;
                }
                at += 2;
            }
            b'"' => {
                let start = at;
                let mut value = Vec::new();
                let mut plain = true;
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    if bytes[at] == b'\\' && at + 1 < bytes.len() {
                        match bytes[at + 1] {
                            b'"' => value.push(b'"'),
                            b'\\' => value.push(b'\\'),
                            b'/' => value.push(b'/'),
                            _ => plain = false,
                        }
                        at += 2;
                    } else {
                        if bytes[at] == b'\n' {
                            plain = false;
                        }
                        value.push(bytes[at]);
                        at += 1;
                    }
                }
                at += 1;
                if plain
                    && !value.is_empty()
                    && value.len() <= MAX_PATH
                    && let Ok(value) = String::from_utf8(value)
                {
                    out.push((start, at.min(bytes.len()), value));
                }
            }
            _ => at += 1,
        }
    }
    out
}

/// The first line of `text` (from 1) holding `"reference"`, for errors that name a line.
pub fn line_of(text: &str, reference: &str) -> Option<u32> {
    let quoted = format!("\"{reference}\"");
    text.lines()
        .position(|line| line.contains(&quoted))
        .map(|index| index as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_come_with_their_lines_and_comments_are_skipped() {
        let text = "(\n  // \"textures/old.png\"\n  mesh: Gltf(\"models/a.gltf\"),\n  /* \"x.png\"\n */ t: \"b \\\"c\\\".png\", r: r#\"raw\"#,\n)";
        let found = quoted_strings(text);
        assert_eq!(
            found,
            vec![
                Quoted {
                    text: "models/a.gltf".into(),
                    line: 3
                },
                Quoted {
                    text: "b \"c\".png".into(),
                    line: 5
                },
            ]
        );
    }

    #[test]
    fn references_resolve_from_the_root_then_the_folder() {
        assert_eq!(
            candidates("models/robot.gltf", "robot.bin"),
            ["robot.bin", "models/robot.bin"]
        );
        assert_eq!(
            candidates("models/robot.gltf", "../textures/a%20b.png"),
            ["textures/a b.png"]
        );
        assert!(candidates("a.ron", "https://example.com/x.png").is_empty());
        assert!(candidates("a.ron", "data:application/octet-stream;base64,AAAA").is_empty());
        assert_eq!(
            relative_from("models", "textures/a.png"),
            "../textures/a.png"
        );
        assert_eq!(relative_from("models", "models/a.bin"), "a.bin");
        assert_eq!(relative_from("", "a.bin"), "a.bin");
    }

    #[test]
    fn moved_references_are_written_the_way_they_were() {
        let exists = |name: &str| ["textures/a.png", "models/m.bin"].contains(&name);
        let map = |name: &str| match name {
            "textures/a.png" => Some("art/a.png".to_owned()),
            _ => None,
        };
        // From the root, in a RON file.
        let (text, n) = rewrite_moved(
            "(t: \"textures/a.png\", o: \"textures/a.png.bak\")",
            "m.material.ron",
            "m.material.ron",
            &map,
            &exists,
        );
        assert_eq!(text, "(t: \"art/a.png\", o: \"textures/a.png.bak\")");
        assert_eq!(n, 1);
        // Relative, in a glTF that itself moved: its buffer did not move, its image did.
        let (text, n) = rewrite_moved(
            "{\"uri\": \"m.bin\", \"images\": [{\"uri\": \"../textures/a.png\"}]}",
            "models/m.gltf",
            "props/m.gltf",
            &map,
            &exists,
        );
        assert_eq!(
            text,
            "{\"uri\": \"../models/m.bin\", \"images\": [{\"uri\": \"../art/a.png\"}]}"
        );
        assert_eq!(n, 2);
        assert_eq!(line_of("a\n(t: \"x.png\")", "x.png"), Some(2));
    }
}
