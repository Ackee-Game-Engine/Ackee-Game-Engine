//! OBJ sources. Read through tobj in Phase 24c.

use std::path::Path;

use crate::{ImportError, ImportSettings, SourceModel};

pub(crate) fn read(path: &Path, _settings: &ImportSettings) -> Result<SourceModel, ImportError> {
    Err(ImportError::unsupported(
        path,
        "OBJ import is not built yet",
    ))
}
