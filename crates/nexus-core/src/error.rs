use std::path::PathBuf;
use thiserror::Error;

/// Core errors returned while parsing, validating, or exporting Nexus manifests and schemas.
#[derive(Debug, Error)]
pub enum NexusError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("TOML parse error in {path}: {source}")]
    TomlParse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid policy expression: {0}")]
    PolicyExpr(String),

    #[error("could not classify manifest file {path}: expected top-level [provider], [offload], or [workload] table")]
    UnknownManifestKind { path: PathBuf },
}
