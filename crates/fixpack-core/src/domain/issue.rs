//! Issues reported by the static analysis (not heuristics such as overlaps).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// Hard analysis findings; heuristics (index duplicates/overlaps) live in `items`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssueKind {
    MissingDependency,
    VersionMismatch,
    Incompatible,
    Discouraged,
    DuplicateModId,
    LoaderMismatch,
    UnidentifiedJar,
    UnreadableJar,
}

impl IssueKind {
    pub fn label(self) -> &'static str {
        match self {
            IssueKind::MissingDependency => "Нет зависимости",
            IssueKind::VersionMismatch => "Версия не подходит",
            IssueKind::Incompatible => "Несовместимость",
            IssueKind::Discouraged => "Не рекомендовано",
            IssueKind::DuplicateModId => "Дубликат мода",
            IssueKind::LoaderMismatch => "Другой загрузчик",
            IssueKind::UnidentifiedJar => "Неопознанный файл",
            IssueKind::UnreadableJar => "Файл не читается",
        }
    }
}

/// One issue in the report. `mod_keys` is empty when no mod node is involved
/// (e.g. an unidentified jar).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub severity: Severity,
    pub kind: IssueKind,
    pub message: String,
    /// Node keys of the mods involved (empty for issues about a file without metadata).
    pub mod_keys: Vec<String>,
}
