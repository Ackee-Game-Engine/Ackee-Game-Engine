//! The WGSL sources of the frame generation port and the preprocessing they need: a line
//! `// #include name.wgsl` is replaced by that file (each file once per module), as in the
//! upscaler's port, whose SPD (`spd.wgsl`) the pyramids share unchanged; and the storage format
//! of the two passes whose output format varies is filled in.

/// Every source file, by the name the includes use.
const FILES: &[(&str, &str)] = &[
    (
        "port_common.wgsl",
        include_str!("../shaders/frame_generation/port_common.wgsl"),
    ),
    ("spd.wgsl", include_str!("../shaders/fsr3/spd.wgsl")),
    (
        "of_common.wgsl",
        include_str!("../shaders/frame_generation/of_common.wgsl"),
    ),
    (
        "of_luma.wgsl",
        include_str!("../shaders/frame_generation/of_luma.wgsl"),
    ),
    (
        "of_prepare_luma.wgsl",
        include_str!("../shaders/frame_generation/of_prepare_luma.wgsl"),
    ),
    (
        "of_luma_pyramid.wgsl",
        include_str!("../shaders/frame_generation/of_luma_pyramid.wgsl"),
    ),
    (
        "of_scd_histogram.wgsl",
        include_str!("../shaders/frame_generation/of_scd_histogram.wgsl"),
    ),
    (
        "of_scd_divergence.wgsl",
        include_str!("../shaders/frame_generation/of_scd_divergence.wgsl"),
    ),
    (
        "of_scd_finish.wgsl",
        include_str!("../shaders/frame_generation/of_scd_finish.wgsl"),
    ),
    (
        "of_search.wgsl",
        include_str!("../shaders/frame_generation/of_search.wgsl"),
    ),
    (
        "of_filter.wgsl",
        include_str!("../shaders/frame_generation/of_filter.wgsl"),
    ),
    (
        "of_scale.wgsl",
        include_str!("../shaders/frame_generation/of_scale.wgsl"),
    ),
    (
        "fi_common.wgsl",
        include_str!("../shaders/frame_generation/fi_common.wgsl"),
    ),
    (
        "fi_vector_field.wgsl",
        include_str!("../shaders/frame_generation/fi_vector_field.wgsl"),
    ),
    (
        "fi_spd_common.wgsl",
        include_str!("../shaders/frame_generation/fi_spd_common.wgsl"),
    ),
    (
        "fi_reconstruct_and_dilate.wgsl",
        include_str!("../shaders/frame_generation/fi_reconstruct_and_dilate.wgsl"),
    ),
    (
        "fi_setup.wgsl",
        include_str!("../shaders/frame_generation/fi_setup.wgsl"),
    ),
    (
        "fi_reconstruct_previous_depth.wgsl",
        include_str!("../shaders/frame_generation/fi_reconstruct_previous_depth.wgsl"),
    ),
    (
        "fi_game_motion_vector_field.wgsl",
        include_str!("../shaders/frame_generation/fi_game_motion_vector_field.wgsl"),
    ),
    (
        "fi_game_vector_field_inpainting_pyramid.wgsl",
        include_str!("../shaders/frame_generation/fi_game_vector_field_inpainting_pyramid.wgsl"),
    ),
    (
        "fi_optical_flow_vector_field.wgsl",
        include_str!("../shaders/frame_generation/fi_optical_flow_vector_field.wgsl"),
    ),
    (
        "fi_disocclusion_mask.wgsl",
        include_str!("../shaders/frame_generation/fi_disocclusion_mask.wgsl"),
    ),
    (
        "fi_interpolation.wgsl",
        include_str!("../shaders/frame_generation/fi_interpolation.wgsl"),
    ),
    (
        "fi_inpainting_pyramid.wgsl",
        include_str!("../shaders/frame_generation/fi_inpainting_pyramid.wgsl"),
    ),
    (
        "fi_inpainting.wgsl",
        include_str!("../shaders/frame_generation/fi_inpainting.wgsl"),
    ),
    (
        "blit.wgsl",
        include_str!("../shaders/frame_generation/blit.wgsl"),
    ),
];

const INCLUDE: &str = "// #include ";

/// The placeholder for the interpolation pass's intermediate storage format.
pub(crate) const INTERMEDIATE_FORMAT: &str = "FI_INTERMEDIATE_FORMAT";
/// The placeholder for the inpainting pass's output storage format.
pub(crate) const OUTPUT_FORMAT: &str = "FI_OUTPUT_FORMAT";

/// One shader module: a pass's file and its entry points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Module {
    pub file: &'static str,
    pub entry_points: &'static [&'static str],
}

/// The optical flow's passes, in the order the SDK dispatches them.
pub(crate) const OF_PREPARE_LUMA: Module = Module {
    file: "of_prepare_luma.wgsl",
    entry_points: &["cs_prepare_luma"],
};
pub(crate) const OF_LUMA_PYRAMID: Module = Module {
    file: "of_luma_pyramid.wgsl",
    entry_points: &["cs_luma_pyramid"],
};
pub(crate) const OF_SCD_HISTOGRAM: Module = Module {
    file: "of_scd_histogram.wgsl",
    entry_points: &["cs_scd_histogram"],
};
pub(crate) const OF_SCD_DIVERGENCE: Module = Module {
    file: "of_scd_divergence.wgsl",
    entry_points: &["cs_scd_divergence"],
};
pub(crate) const OF_SCD_FINISH: Module = Module {
    file: "of_scd_finish.wgsl",
    entry_points: &["cs_scd_finish"],
};
pub(crate) const OF_SEARCH: Module = Module {
    file: "of_search.wgsl",
    entry_points: &["cs_search"],
};
pub(crate) const OF_FILTER: Module = Module {
    file: "of_filter.wgsl",
    entry_points: &["cs_filter"],
};
pub(crate) const OF_SCALE: Module = Module {
    file: "of_scale.wgsl",
    entry_points: &["cs_scale"],
};

/// The frame interpolation's passes, in the order the SDK dispatches them.
pub(crate) const FI_RECONSTRUCT_AND_DILATE: Module = Module {
    file: "fi_reconstruct_and_dilate.wgsl",
    entry_points: &["cs_reconstruct_and_dilate"],
};
pub(crate) const FI_SETUP: Module = Module {
    file: "fi_setup.wgsl",
    entry_points: &["cs_setup"],
};
pub(crate) const FI_RECONSTRUCT_PREVIOUS_DEPTH: Module = Module {
    file: "fi_reconstruct_previous_depth.wgsl",
    entry_points: &["cs_reconstruct_previous_depth"],
};
pub(crate) const FI_GAME_MOTION_VECTOR_FIELD: Module = Module {
    file: "fi_game_motion_vector_field.wgsl",
    entry_points: &["cs_primary", "cs_secondary"],
};
pub(crate) const FI_GAME_VECTOR_FIELD_INPAINTING_PYRAMID: Module = Module {
    file: "fi_game_vector_field_inpainting_pyramid.wgsl",
    entry_points: &["cs_tiles", "cs_last"],
};
pub(crate) const FI_OPTICAL_FLOW_VECTOR_FIELD: Module = Module {
    file: "fi_optical_flow_vector_field.wgsl",
    entry_points: &["cs_optical_flow_vector_field"],
};
pub(crate) const FI_DISOCCLUSION_MASK: Module = Module {
    file: "fi_disocclusion_mask.wgsl",
    entry_points: &["cs_disocclusion_mask"],
};
pub(crate) const FI_INTERPOLATION: Module = Module {
    file: "fi_interpolation.wgsl",
    entry_points: &["cs_interpolation"],
};
pub(crate) const FI_INPAINTING_PYRAMID: Module = Module {
    file: "fi_inpainting_pyramid.wgsl",
    entry_points: &["cs_tiles", "cs_last"],
};
pub(crate) const FI_INPAINTING: Module = Module {
    file: "fi_inpainting.wgsl",
    entry_points: &["cs_inpainting"],
};
pub(crate) const BLIT: Module = Module {
    file: "blit.wgsl",
    entry_points: &["vs_fullscreen", "fs_blit"],
};

/// Every module.
#[cfg(test)]
pub(crate) const MODULES: [Module; 19] = [
    OF_PREPARE_LUMA,
    OF_LUMA_PYRAMID,
    OF_SCD_HISTOGRAM,
    OF_SCD_DIVERGENCE,
    OF_SCD_FINISH,
    OF_SEARCH,
    OF_FILTER,
    OF_SCALE,
    FI_RECONSTRUCT_AND_DILATE,
    FI_SETUP,
    FI_RECONSTRUCT_PREVIOUS_DEPTH,
    FI_GAME_MOTION_VECTOR_FIELD,
    FI_GAME_VECTOR_FIELD_INPAINTING_PYRAMID,
    FI_OPTICAL_FLOW_VECTOR_FIELD,
    FI_DISOCCLUSION_MASK,
    FI_INTERPOLATION,
    FI_INPAINTING_PYRAMID,
    FI_INPAINTING,
    BLIT,
];

fn file(name: &str) -> &'static str {
    FILES
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, source)| *source)
        .unwrap_or_else(|| panic!("no frame generation shader file {name}"))
}

/// The module's source with its includes expanded.
pub(crate) fn source(module: Module) -> String {
    let mut included = Vec::new();
    let mut out = String::new();
    expand(module.file, &mut included, &mut out);
    out
}

/// The module's source with its includes expanded and each placeholder replaced by a WGSL
/// storage format.
pub(crate) fn source_with(module: Module, formats: &[(&str, &str)]) -> String {
    let mut source = source(module);
    for (placeholder, format) in formats {
        source = source.replace(placeholder, format);
    }
    source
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
        let search = source(OF_SEARCH);
        assert_eq!(search.matches("struct OpticalFlowConstants").count(), 1);
        assert!(!search.contains(INCLUDE));
        let pyramid = source(FI_INPAINTING_PYRAMID);
        assert_eq!(pyramid.matches("fn SpdDownsampleTiles").count(), 1);
        assert_eq!(pyramid.matches("fn F32ToF16Bits").count(), 1);
    }

    /// Every module parses and validates with naga, for each storage format it is built with, so
    /// a broken shader fails here even on a machine with no GPU. The GPU tests build the
    /// pipelines too.
    #[test]
    fn every_module_validates() {
        for module in MODULES {
            for format in ["rgba16float", "rgba8unorm"] {
                let source = source_with(
                    module,
                    &[(INTERMEDIATE_FORMAT, format), (OUTPUT_FORMAT, format)],
                );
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
}
