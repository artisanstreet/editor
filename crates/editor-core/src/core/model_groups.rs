use crate::core::{
    config_file,
    hosts::{DataDirError, EditorFiles},
};
use artisan_api::EngineId;
use std::{collections::BTreeMap, path::PathBuf};

pub type OpenModelGroups = BTreeMap<EngineId, BTreeMap<String, bool>>;

fn location(files: &EditorFiles) -> Result<PathBuf, DataDirError> {
    Ok(files.paths()?.state().join("model-groups.json"))
}

pub(crate) fn load(files: &EditorFiles) -> OpenModelGroups {
    let path = match location(files) {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(error = %::diagnostics::chain(&error), "locate the model picker's open groups");
            return OpenModelGroups::default();
        }
    };
    config_file::read(&path).unwrap_or_else(|error| {
        tracing::warn!(error = %::diagnostics::chain(&error), "read the model picker's open groups");
        OpenModelGroups::default()
    })
}

pub(crate) fn save(files: &EditorFiles, groups: &OpenModelGroups) {
    match location(files) {
        Ok(path) => {
            if let Err(error) = config_file::write(&path, groups) {
                tracing::warn!(error = %::diagnostics::chain(&error), "save the model picker's open groups");
            }
        }
        Err(error) => {
            tracing::warn!(error = %::diagnostics::chain(&error), "locate the model picker's open groups");
        }
    }
}
