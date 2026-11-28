use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{0}")]
    Corrupt(String),
    #[error("file was written by a newer version (schema {found}, this build supports {supported})")]
    NewerVersion { found: u32, supported: u32 },
    #[error("could not encode configuration: {0}")]
    Encode(String),
}

impl StorageError {
    pub(crate) fn io(action: &str, path: &Path) -> impl FnOnce(std::io::Error) -> StorageError {
        let context = format!("{action} {}", path.display());
        move |source| StorageError::Io { context, source }
    }
}
