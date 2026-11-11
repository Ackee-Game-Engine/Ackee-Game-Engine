//! The built-in WESL shaders, compiled when the crate was built (`build.rs`, ADR 0124).
//!
//! A shader's WGSL depends only on the features its modules' `@if` conditions name, so each
//! shader is kept for the sets of those it can be asked for ([`super::features::requests`]),
//! and a request is looked up by its features among them. What is kept is each compile taken
//! apart: the module texts it wrote, shared by every compile that wrote the same, and per
//! compile its hoisted directives, the files it read and the texts in order. [`find`] puts the
//! [`Compiled`] back together, byte for byte what [`super::modules::compile`] returns for the
//! same shader and features (`tests/wesl.rs` compares them for every shader and feature set).
//!
//! Only the built-in sources come from here, and only without a build's own files: a shader
//! directory and a graph material's builds compile at run time.

use super::Compiled;

/// One module's text as a compile wrote it: `text` is a range of [`TEXT`], and `runs` a range
/// of [`RUNS`], `(first line, count)` of the 1-based lines of the file it was written from.
#[derive(Debug)]
pub(super) struct Segment {
    file: u16,
    text: (u32, u32),
    runs: (u32, u32),
}

/// One compile: the module, the features it was compiled with (those its modules test, sorted),
/// its directives, the files it read (indices into [`FILES`]) with their hashes, and the
/// [`SEGMENTS`] it wrote in order.
#[derive(Debug)]
pub(super) struct Plan {
    module: u16,
    features: &'static [&'static str],
    directives: &'static [&'static str],
    files: &'static [u16],
    hashes: &'static [u64],
    segments: &'static [u32],
}

include!(concat!(env!("OUT_DIR"), "/wesl_precompiled.rs"));

/// The precompiled build of the WESL module `module` (`forward.wesl`) with `features` (every
/// feature the run-time compile would be given), if the renderer can ask for it.
pub fn find(module: &str, features: &[&str]) -> Option<Compiled> {
    let file = FILES.binary_search(&module).ok()? as u16;
    let at = RELEVANT.binary_search_by_key(&file, |(f, _)| *f).ok()?;
    let tested = RELEVANT[at].1;
    let mut key: Vec<&str> = features
        .iter()
        .copied()
        .filter(|f| tested.contains(f))
        .collect();
    key.sort_unstable();
    key.dedup();
    let plan = &PLANS[PLANS
        .binary_search_by(|p| (p.module, p.features).cmp(&(file, key.as_slice())))
        .ok()?];
    let size: usize = plan
        .segments
        .iter()
        .map(|&s| {
            let segment = &SEGMENTS[s as usize];
            (segment.text.1 - segment.text.0) as usize
        })
        .sum::<usize>()
        + plan.directives.iter().map(|d| d.len() + 1).sum::<usize>();
    let mut wgsl = String::with_capacity(size);
    let mut lines = Vec::new();
    for directive in plan.directives {
        wgsl.push_str(directive);
        wgsl.push('\n');
        lines.push(None);
    }
    for &s in plan.segments {
        let segment = &SEGMENTS[s as usize];
        let index = plan.files.iter().position(|&f| f == segment.file)? as u32;
        wgsl.push_str(&TEXT[segment.text.0 as usize..segment.text.1 as usize]);
        for &(first, count) in &RUNS[segment.runs.0 as usize..segment.runs.1 as usize] {
            lines.extend((first..first + count).map(|number| Some((index, number))));
        }
    }
    let files = plan
        .files
        .iter()
        .zip(plan.hashes)
        .map(|(&f, &hash)| (FILES[f as usize].to_owned(), hash))
        .collect();
    Some(Compiled { wgsl, files, lines })
}

/// Every precompiled build, as `(module, features)`: what the tests compare with the run-time
/// compiler.
pub fn builds() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    PLANS
        .iter()
        .map(|plan| (FILES[plan.module as usize], plan.features))
}

/// The module files the builds were compiled from: the `.wesl` files of
/// [`super::BUILTIN_SHADERS`] when the crate was built.
pub fn files() -> &'static [&'static str] {
    FILES
}

/// The feature names the WGSL of the shader `module` can depend on: those the `@if` conditions
/// of every module it can reach name.
pub fn tested_features(module: &str) -> Option<&'static [&'static str]> {
    let file = FILES.binary_search(&module).ok()? as u16;
    let at = RELEVANT.binary_search_by_key(&file, |(f, _)| *f).ok()?;
    Some(RELEVANT[at].1)
}
