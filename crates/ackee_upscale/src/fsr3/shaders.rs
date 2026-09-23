//! The WGSL sources of the FSR 3.1 port and the one preprocessing step they need: a line
//! `// #include name.wgsl` is replaced by that file (each file once per module), so the shared
//! constants, helpers and SPD live in one place, as the SDK's headers do.

/// Every source file, by the name the includes use.
const FILES: &[(&str, &str)] = &[
    ("common.wgsl", include_str!("../shaders/fsr3/common.wgsl")),
    ("spd.wgsl", include_str!("../shaders/fsr3/spd.wgsl")),
    (
        "prepare_inputs.wgsl",
        include_str!("../shaders/fsr3/prepare_inputs.wgsl"),
    ),
    (
        "luma_pyramid.wgsl",
        include_str!("../shaders/fsr3/luma_pyramid.wgsl"),
    ),
    (
        "shading_change_pyramid.wgsl",
        include_str!("../shaders/fsr3/shading_change_pyramid.wgsl"),
    ),
    (
        "shading_change.wgsl",
        include_str!("../shaders/fsr3/shading_change.wgsl"),
    ),
    (
        "prepare_reactivity.wgsl",
        include_str!("../shaders/fsr3/prepare_reactivity.wgsl"),
    ),
    (
        "luma_instability.wgsl",
        include_str!("../shaders/fsr3/luma_instability.wgsl"),
    ),
    (
        "accumulate.wgsl",
        include_str!("../shaders/fsr3/accumulate.wgsl"),
    ),
    ("rcas.wgsl", include_str!("../shaders/fsr3/rcas.wgsl")),
];

const INCLUDE: &str = "// #include ";

/// One shader module: a pass's file and its entry points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Module {
    pub file: &'static str,
    pub entry_points: &'static [&'static str],
}

/// The passes, in the order the SDK dispatches them.
pub(crate) const PREPARE_INPUTS: Module = Module {
    file: "prepare_inputs.wgsl",
    entry_points: &["cs_prepare_inputs"],
};
pub(crate) const LUMA_PYRAMID: Module = Module {
    file: "luma_pyramid.wgsl",
    entry_points: &["cs_luma_pyramid", "cs_luma_pyramid_last"],
};
pub(crate) const SHADING_CHANGE_PYRAMID: Module = Module {
    file: "shading_change_pyramid.wgsl",
    entry_points: &["cs_shading_change_pyramid"],
};
pub(crate) const SHADING_CHANGE: Module = Module {
    file: "shading_change.wgsl",
    entry_points: &["cs_shading_change"],
};
pub(crate) const PREPARE_REACTIVITY: Module = Module {
    file: "prepare_reactivity.wgsl",
    entry_points: &["cs_prepare_reactivity"],
};
pub(crate) const LUMA_INSTABILITY: Module = Module {
    file: "luma_instability.wgsl",
    entry_points: &["cs_luma_instability"],
};
pub(crate) const ACCUMULATE: Module = Module {
    file: "accumulate.wgsl",
    entry_points: &["cs_accumulate", "cs_accumulate_sharpen"],
};
pub(crate) const RCAS: Module = Module {
    file: "rcas.wgsl",
    entry_points: &["cs_rcas"],
};

/// Every module.
#[cfg(test)]
pub(crate) const MODULES: [Module; 8] = [
    PREPARE_INPUTS,
    LUMA_PYRAMID,
    SHADING_CHANGE_PYRAMID,
    SHADING_CHANGE,
    PREPARE_REACTIVITY,
    LUMA_INSTABILITY,
    ACCUMULATE,
    RCAS,
];

fn file(name: &str) -> &'static str {
    FILES
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, source)| *source)
        .unwrap_or_else(|| panic!("no FSR 3 shader file {name}"))
}

/// The module's source with its includes expanded.
pub(crate) fn source(module: Module) -> String {
    let mut included = Vec::new();
    let mut out = String::new();
    expand(module.file, &mut included, &mut out);
    out
}

fn expand(name: &'static str, included: &mut Vec<&'static str>, out: &mut String) {
    if included.contains(&name) {
        return;
    }
    included.push(name);
    for line in file(name).lines() {
        match line.trim().strip_prefix(INCLUDE) {
            Some(include) => {
                let target = FILES
                    .iter()
                    .map(|(file, _)| *file)
                    .find(|file| *file == include.trim())
                    .unwrap_or_else(|| panic!("{name} includes unknown file {include}"));
                expand(target, included, out);
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_expand_once() {
        let accumulate = source(ACCUMULATE);
        assert_eq!(
            accumulate.matches("struct Fsr3UpscalerConstants").count(),
            1
        );
        assert!(!accumulate.contains(INCLUDE));
        let luma = source(LUMA_PYRAMID);
        assert_eq!(luma.matches("fn SpdDownsampleTiles").count(), 1);
    }

    /// Every module parses and validates with naga, so a broken shader fails here even on a
    /// machine with no GPU. The GPU tests build the pipelines too.
    #[test]
    fn every_module_validates() {
        for module in MODULES {
            let source = source(module);
            let parsed = naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("{}: {}", module.file, e.emit_to_string(&source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&parsed)
            .unwrap_or_else(|e| panic!("{}: {}", module.file, e.emit_to_string(&source)));
            for entry in module.entry_points {
                assert!(
                    parsed.entry_points.iter().any(|e| e.name == *entry),
                    "{} has no entry point {entry}",
                    module.file
                );
            }
        }
    }
}
