//! Pure domain model and rules. No file I/O, no `serde_json`/`zip`/`toml`,
//! no Tauri; serializable DTOs here only derive `Serialize`.

pub mod analysis;
pub mod issue;
pub mod items;
pub mod metadata;
pub mod overlap_review;
pub mod pack;
pub mod performance;
pub mod quest;
pub mod spark;
pub mod version;
