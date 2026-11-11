//! Checks over the registry: references by id and through redirects (73a), and the rules per
//! asset type `[assets]` sets (73e). Each finding names the asset, the rule and the fix.

use ackee_project::AssetsSection;
use serde::Serialize;

use crate::facts;
use crate::meta;
use crate::refs;
use crate::registry::{AssetRecord, Registry, Resolution, glob};

/// Which rule a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// A reference whose path and id are both nowhere.
    MissingReference,
    /// A reference to an asset that moved: its id is at another path.
    MovedReference,
    /// A reference to a path a rename left a redirect at.
    RedirectedReference,
    /// A reference whose path now holds a different asset than the one it recorded.
    ReplacedReference,
    /// Two assets with one stored id: a file copied with its header or side-car.
    DuplicateId,
    /// A header or side-car that does not read.
    BadMeta,
    TextureSize,
    MissingLods,
    NoLicence,
    Naming,
}

impl Rule {
    pub fn label(self) -> &'static str {
        match self {
            Self::MissingReference => "missing reference",
            Self::MovedReference => "moved reference",
            Self::RedirectedReference => "redirected reference",
            Self::ReplacedReference => "replaced reference",
            Self::DuplicateId => "duplicate id",
            Self::BadMeta => "unreadable asset header",
            Self::TextureSize => "texture size",
            Self::MissingLods => "missing levels of detail",
            Self::NoLicence => "no licence",
            Self::Naming => "naming",
        }
    }
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Problem {
    /// The asset it is about, as other assets write it.
    pub asset: String,
    /// The line in it, where the finding is about one.
    pub line: Option<u32>,
    pub rule: Rule,
    pub message: String,
    /// What to do about it.
    pub fix: String,
    /// Whether it fails the cook.
    pub error: bool,
}

impl Problem {
    /// `asset:line: message (fix)`, as the cook and `ackee assets validate` print it.
    pub fn to_text(&self) -> String {
        let place = match self.line {
            Some(line) => format!("{}:{line}", self.asset),
            None => self.asset.clone(),
        };
        format!("{place}: {} -- {}", self.message, self.fix)
    }
}

/// The references that cannot be followed as written (73a): every recorded id whose path is
/// gone, and every path a rename left a redirect at. Missing and moved references are errors.
pub fn check_references(registry: &Registry) -> Vec<Problem> {
    let mut out = Vec::new();
    for record in registry.assets.values() {
        check_record_references(registry, record, &mut out);
        if let Some(first) = &record.duplicate_of {
            out.push(Problem {
                asset: record.path.clone(),
                line: None,
                rule: Rule::DuplicateId,
                message: format!(
                    "has the same id as `{first}`, so it is known by its path until it has its own"
                ),
                fix: "a copy should not keep its original's id: run `ackee assets assign-ids`, \
                      which gives it a new one"
                    .into(),
                error: false,
            });
        }
        if let Some(error) = &record.meta_error {
            out.push(Problem {
                asset: record.path.clone(),
                line: Some(1),
                rule: Rule::BadMeta,
                message: error.clone(),
                fix: format!(
                    "correct the `{}` lines, or delete them to give it its derived id",
                    meta::HEADER_PREFIX
                ),
                error: false,
            });
        }
    }
    out.sort();
    out
}

fn check_record_references(registry: &Registry, record: &AssetRecord, out: &mut Vec<Problem>) {
    if !facts::is_text_type(&record.path) {
        return;
    }
    let mut seen = std::collections::BTreeSet::new();
    for quoted in &record.quoted {
        let candidates = refs::candidates(&record.path, &quoted.text);
        // A path that is there names it; only the root-relative reading counts as a path
        // someone meant, since relative strings are often just names.
        if candidates.iter().any(|c| registry.get(c).is_some()) {
            if let Some((path, recorded)) = candidates
                .iter()
                .find_map(|c| record.refs.get(c).map(|id| (c, *id)))
                && let Some(asset) = registry.get(path)
                && asset.id != recorded
                && registry.by_id(recorded).is_none()
                && seen.insert(path.clone())
            {
                out.push(Problem {
                    asset: record.path.clone(),
                    line: Some(quoted.line),
                    rule: Rule::ReplacedReference,
                    message: format!(
                        "names `{path}`, recorded as asset {}, but the asset there now is {}",
                        recorded.short(),
                        asset.id.short()
                    ),
                    fix: "if it was replaced on purpose, save this file again (or run `ackee \
                          assets assign-ids`) to record the new one"
                        .into(),
                    error: false,
                });
            }
            continue;
        }
        let Some(path) = candidates.first() else {
            continue;
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        let recorded = record.refs.get(path).copied();
        if let Some(id) = recorded {
            if let Some(found) = registry.by_id(id) {
                out.push(Problem {
                    asset: record.path.clone(),
                    line: Some(quoted.line),
                    rule: Rule::MovedReference,
                    message: format!(
                        "names `{path}` (asset {}), which is now `{}`",
                        id.short(),
                        found.path
                    ),
                    fix: format!(
                        "run `ackee assets fix-redirects`, or write `{}` here",
                        found.path
                    ),
                    error: true,
                });
                continue;
            }
            if let Resolution::Redirected { to } = registry.resolve_path(path) {
                out.push(redirected(record, quoted.line, path, &to));
                continue;
            }
            out.push(Problem {
                asset: record.path.clone(),
                line: Some(quoted.line),
                rule: Rule::MissingReference,
                message: format!(
                    "names `{path}` (asset {}), which is not in the asset directory, and no \
                     asset has its id",
                    id.short()
                ),
                fix: "restore the asset, or point the reference at another one".into(),
                error: true,
            });
        } else if let Resolution::Redirected { to } = registry.resolve_path(path) {
            out.push(redirected(record, quoted.line, path, &to));
        }
    }
}

fn redirected(record: &AssetRecord, line: u32, path: &str, to: &str) -> Problem {
    Problem {
        asset: record.path.clone(),
        line: Some(line),
        rule: Rule::RedirectedReference,
        message: format!("names `{path}`, which was renamed to `{to}`"),
        fix: format!("run `ackee assets fix-redirects`, or write `{to}` here"),
        error: true,
    }
}

/// The `[assets]` rules over every asset (73e).
pub fn validate(registry: &Registry, rules: &AssetsSection) -> Vec<Problem> {
    let mut out: Vec<Problem> = registry
        .assets
        .keys()
        .flat_map(|path| validate_asset(registry, path, rules))
        .collect();
    out.sort();
    out
}

/// The `[assets]` rules over one asset: what the editor runs when it is saved.
pub fn validate_asset(registry: &Registry, path: &str, rules: &AssetsSection) -> Vec<Problem> {
    let Some(record) = registry.get(path) else {
        return Vec::new();
    };
    let error = rules.validation_errors;
    let mut out = Vec::new();
    let problem = |rule, message: String, fix: String| Problem {
        asset: record.path.clone(),
        line: None,
        rule,
        message,
        fix,
        error,
    };
    let owner = registry.owner(path);

    // Texture size, by the longest folder group that holds it, or the project's limit.
    if record.kind == "Texture"
        && let Some((width, height)) = record.facts.size
    {
        let group = rules
            .texture_groups
            .iter()
            .filter(|(folder, _)| {
                let folder = folder.trim_matches('/');
                folder.is_empty() || path.starts_with(&format!("{folder}/"))
            })
            .max_by_key(|(folder, _)| folder.len());
        let (limit, from) = match group {
            Some((folder, limit)) => (*limit, format!("the `{folder}` group's")),
            None => (rules.texture_max_size, "the project's".to_owned()),
        };
        let settings = registry.get(&format!("{path}.texture.ron"));
        let cooked_limit = settings.and_then(|s| s.facts.max_size);
        let largest = width.max(height);
        let cooked = cooked_limit.map_or(largest, |l| largest.min(l));
        if limit > 0 && cooked > limit {
            out.push(problem(
                Rule::TextureSize,
                format!("is {width}x{height}, over {from} limit of {limit}"),
                format!(
                    "export it at {limit} or less, or give `{path}.texture.ron` \
                     `max_size: (full: Some({limit}))`"
                ),
            ));
        }
    }

    // A heavy model without levels of detail (virtual geometry needs none).
    if record.kind == "Model"
        && rules.lod_triangles > 0
        && let Some(triangles) = record.facts.triangles
        && triangles > rules.lod_triangles
    {
        let settings = registry.get(&format!("{path}.model.ron"));
        let has_lods = settings.is_some_and(|s| s.facts.lods.unwrap_or(0) > 0)
            || settings.is_some_and(|s| s.facts.virtual_geometry)
            || registry.get(&format!("{path}.lods.ron")).is_some();
        if !has_lods {
            out.push(problem(
                Rule::MissingLods,
                format!(
                    "has {triangles} triangles and no levels of detail (the limit is {})",
                    rules.lod_triangles
                ),
                format!(
                    "reimport it with `import.lods` set, list levels in `{path}.model.ron`, or \
                     mark it `virtual: true` there"
                ),
            ));
        }
    }

    // An asset from outside the project with no licence.
    if rules.require_licence
        && let Some(source) = &record.source
        && record
            .licence
            .as_deref()
            .is_none_or(|l| l.trim().is_empty())
    {
        out.push(problem(
            Rule::NoLicence,
            format!("came from {source} and has no licence"),
            "add the licence the library gives it -- a `Licence:` in its `LICENSES.md` row, or \
             `licence` in its meta -- or remove it"
                .into(),
        ));
    }

    // Naming: side-cars follow their owners and documents their own conventions.
    let file_name = path.rsplit('/').next().unwrap_or(path);
    if owner.is_none() && record.kind != "Document" {
        let naming = &rules.naming;
        let key = record.kind.to_lowercase().replace(' ', "_");
        if let Some(pattern) = naming.patterns.get(&key)
            && !glob(pattern, file_name)
        {
            let suggestion = match (pattern.strip_suffix('*'), pattern.strip_prefix('*')) {
                (Some(prefix), _) if !prefix.contains('*') => Some(format!("{prefix}{file_name}")),
                (_, Some(suffix)) if !suffix.contains('*') => {
                    let (stem, extension) = split_extension(file_name);
                    let suffix_stem = split_extension(suffix).0;
                    Some(format!("{stem}{suffix_stem}{extension}"))
                }
                _ => None,
            };
            out.push(problem(
                Rule::Naming,
                format!("does not match the {key} pattern `{pattern}`"),
                match suggestion {
                    Some(name) => format!("rename it `{name}`"),
                    None => format!("rename it to match `{pattern}`"),
                },
            ));
        }
        if naming.lowercase && file_name.chars().any(char::is_uppercase) {
            out.push(problem(
                Rule::Naming,
                "has capitals in its name".into(),
                format!("rename it `{}`", file_name.to_lowercase()),
            ));
        }
        if naming.no_spaces && file_name.contains(' ') {
            out.push(problem(
                Rule::Naming,
                "has spaces in its name".into(),
                format!("rename it `{}`", file_name.replace(' ', "_")),
            ));
        }
    }
    out
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.find('.') {
        Some(0) | None => (name, ""),
        Some(dot) => name.split_at(dot),
    }
}
