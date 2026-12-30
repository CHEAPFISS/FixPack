//! Adapters that read external files and formats into domain types. Each module
//! has its own error enum; `application` maps them to user-facing errors.

pub mod client_config;
pub mod curseforge;
pub mod download;
pub mod fabric;
pub mod fingerprint;
pub mod index;
pub mod jar;
pub mod keyring_store;
pub mod neoforge;
pub mod pack;
pub mod pack_archive;
pub mod quest_book;
pub mod review;
pub mod sha1;
mod snbt;
pub mod spark;
