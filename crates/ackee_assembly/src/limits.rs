//! What is wrong with an assembly.

use std::collections::BTreeMap;

use ackee_scene::assembly::{AssemblyDesc, LimitsDesc};

use crate::{Built, Parts};

fn called(place: &str) -> &str {
    if place.is_empty() {
        "the first part"
    } else {
        place
    }
}

/// Holds an assembly against what it must be anyway, and against a game's limits: one line for each
/// thing that is wrong, which starts with where it is.
pub fn problems(
    desc: &AssemblyDesc,
    parts: &Parts,
    built: &Built,
    limits: &LimitsDesc,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let listed = |files: &[String], file: &str| {
        (files.iter()).any(|f| f == file || (f.ends_with('/') && file.starts_with(f.as_str())))
    };
    let mut kinds: BTreeMap<&str, u32> = BTreeMap::new();
    let mut fitted: Vec<_> = desc.parts.iter().enumerate().collect();
    fitted.sort_by(|a, b| a.1.place.cmp(&b.1.place));
    for (index, on) in fitted {
        let at = called(&on.place);
        let Some(part) = parts.get(&on.part) else {
            wrong.push(format!("{at}: the part `{}` cannot be read", on.part));
            continue;
        };
        match built.places.get(&on.place) {
            Some(place) if place.part == Some(index) => {
                if !place.fits(part) {
                    let takes = place.takes.join("`, `");
                    wrong.push(format!(
                        "{at}: `{}` is a `{}`, and `{takes}` goes here",
                        on.part, part.kind
                    ));
                }
            }
            _ => {
                wrong.push(format!("{at}: there is no such place for `{}`", on.part));
                continue;
            }
        }
        *kinds.entry(&part.kind).or_default() += 1;
        if !limits.kinds.is_empty() && !limits.kinds.contains(&part.kind) {
            wrong.push(format!("{at}: no `{}` is allowed", part.kind));
        }
        if (!limits.parts.is_empty() && !listed(&limits.parts, &on.part))
            || listed(&limits.not, &on.part)
        {
            wrong.push(format!("{at}: `{}` is not allowed", on.part));
        }
    }
    for (path, place) in &built.places {
        if place.needed && place.part.is_none() && !desc.parts.iter().any(|p| p.place == *path) {
            wrong.push(format!("{}: a part is needed here", called(path)));
        }
    }
    for kind in &limits.needs {
        if !kinds.contains_key(kind.as_str()) {
            wrong.push(format!("a `{kind}` is needed"));
        }
    }
    for (kind, most) in &limits.most {
        let count = kinds.get(kind.as_str()).copied().unwrap_or(0);
        if count > *most {
            wrong.push(format!(
                "there are {count} of `{kind}`, and at most {most} are allowed"
            ));
        }
    }
    let between = |[least, most]: [f32; 2], value: f32| (least..=most).contains(&value);
    for tune in &desc.tuning {
        match built.changes.get(&tune.name).and_then(|c| c.bounds) {
            Some([least, most]) if !between([least, most], tune.value) => wrong.push(format!(
                "`{}` is tuned to {}, and goes from {least} to {most}",
                tune.name, tune.value
            )),
            None => wrong.push(format!("`{}` cannot be tuned with these parts", tune.name)),
            _ => {}
        }
    }
    for tune in &desc.curves {
        match built.curve_bounds.get(&tune.name) {
            Some(b) if tune.points.iter().any(|p| !between(*b, p[1])) => wrong.push(format!(
                "`{}` is tuned past {} to {}",
                tune.name, b[0], b[1]
            )),
            None => wrong.push(format!("`{}` cannot be tuned with these parts", tune.name)),
            _ => {}
        }
    }
    for (name, [least, most]) in &limits.values {
        let value = built.values.get(name).copied().unwrap_or(0.0);
        if !between([*least, *most], value) {
            wrong.push(format!(
                "`{name}` is {value}, and must be from {least} to {most}"
            ));
        }
    }
    wrong
}
