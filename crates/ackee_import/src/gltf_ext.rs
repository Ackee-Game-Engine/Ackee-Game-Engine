//! glTF files that require extensions the `gltf` crate refuses at validation: meshopt,
//! Draco, mesh quantization and Basis Universal textures. Decoded in Phase 24b.

use std::path::Path;

use ackee_asset::ModelData;

use crate::ImportError;

/// Decodes a glTF whose `extensionsRequired` names `required`, none of which the `gltf`
/// crate accepts.
pub(crate) fn decode(
    path: &Path,
    _bytes: &[u8],
    required: &[String],
) -> Result<ModelData, ImportError> {
    Err(ImportError::unsupported(
        path,
        format!(
            "the file requires {}, which the importer cannot decode yet",
            required.join(", ")
        ),
    ))
}
