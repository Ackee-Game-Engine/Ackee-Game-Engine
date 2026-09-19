//! A `.target`: one `<vertex index> <dx> <dy> <dz>` per line, `#` for a comment.
//!
//! MakeHuman's own library ships them gzipped (`.target.gz`) and the community's add-on packs
//! ship them plain, so [`read`] takes either and decides by the file's first two bytes rather
//! than by its name. Nothing else about the format changes between the two.

use std::io::Read;
use std::path::Path;

use super::MakeHumanError;

/// The deltas of one target, sorted by vertex and with duplicates summed, so that two reads of
/// one file add up the same way.
pub type Deltas = Vec<(u32, [f32; 3])>;

/// Parses a target out of text.
pub fn parse(text: &str, path: &str) -> Result<Deltas, MakeHumanError> {
    let mut deltas: Deltas = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let fail = |message: &str| MakeHumanError::Target {
            path: path.to_owned(),
            line: number + 1,
            message: message.to_owned(),
        };
        if words.len() < 4 {
            return Err(fail("a line is a vertex index and three numbers"));
        }
        let vertex: u32 = words[0].parse().map_err(|_| fail("not a vertex index"))?;
        let mut delta = [0.0f32; 3];
        for (axis, into) in delta.iter_mut().enumerate() {
            *into = words[axis + 1].parse().map_err(|_| fail("not a number"))?;
        }
        deltas.push((vertex, delta));
    }
    deltas.sort_by_key(|(vertex, _)| *vertex);
    Ok(deltas)
}

/// Reads a target off the disk, gunzipping it when it is gzipped.
pub fn read(path: &Path) -> Result<Deltas, MakeHumanError> {
    let bytes = std::fs::read(path).map_err(|error| MakeHumanError::Io {
        path: path.to_owned(),
        message: error.to_string(),
    })?;
    let text = decompress(&bytes, path)?;
    parse(&text, &path.display().to_string())
}

/// The text of a target file, gunzipped if the bytes begin with gzip's two magic bytes.
pub fn decompress(bytes: &[u8], path: &Path) -> Result<String, MakeHumanError> {
    let fail = |message: String| MakeHumanError::Io {
        path: path.to_owned(),
        message,
    };
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut text = String::new();
        flate2::read::GzDecoder::new(bytes)
            .read_to_string(&mut text)
            .map_err(|error| fail(error.to_string()))?;
        return Ok(text);
    }
    String::from_utf8(bytes.to_vec()).map_err(|error| fail(error.to_string()))
}

/// Adds `deltas` into a dense displacement field, scaled.
pub fn accumulate(deltas: &Deltas, scale: f32, into: &mut [[f32; 3]]) {
    for (vertex, delta) in deltas {
        if let Some(target) = into.get_mut(*vertex as usize) {
            for axis in 0..3 {
                target[axis] += delta[axis] * scale;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_is_a_vertex_and_three_numbers_a_line() {
        let deltas = parse("# up\n4 0 1 0\n1 -.5 0 .25\n", "t.target").unwrap();
        assert_eq!(deltas, [(1, [-0.5, 0.0, 0.25]), (4, [0.0, 1.0, 0.0])]);
        assert_eq!(parse("\n# nothing\n\n", "t").unwrap(), []);
        let error = parse("4 0 1\n", "t.target").unwrap_err();
        assert!(error.to_string().contains("t.target"), "{error}");
    }

    #[test]
    fn gzipped_and_plain_targets_read_the_same() {
        use std::io::Write;
        let text = "3 0.5 0 0\n";
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(text.as_bytes()).unwrap();
        let gzipped = encoder.finish().unwrap();
        let path = Path::new("t.target.gz");
        assert_eq!(decompress(&gzipped, path).unwrap(), text);
        assert_eq!(decompress(text.as_bytes(), path).unwrap(), text);
    }

    #[test]
    fn deltas_add_into_a_dense_field_at_the_scale_they_are_given() {
        let deltas = parse("1 2 0 0\n", "t").unwrap();
        let mut field = vec![[0.0f32; 3]; 3];
        accumulate(&deltas, 0.5, &mut field);
        accumulate(&deltas, 0.5, &mut field);
        assert_eq!(field[1], [2.0, 0.0, 0.0]);
        // A vertex the field has not got is ignored rather than fatal: a target library is
        // written against a whole mesh and a part of one is fitted from it.
        accumulate(&parse("9 1 1 1\n", "t").unwrap(), 1.0, &mut field);
    }
}
