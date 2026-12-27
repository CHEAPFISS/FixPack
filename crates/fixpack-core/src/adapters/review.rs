//! Reading/writing AI verdicts (`fixpack-overlaps-review.json`) and user
//! decisions (`fixpack-overlaps-manual.json`) stored next to the pack.
//! Limits: schemaVersion ≤ 1, each JSON file ≤ 16 MiB; malformed entries are
//! skipped and reported as warnings.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::domain::overlap_review::{
    canonical_candidate_id, OverlapReview, ReviewEntry, ReviewVerdict, SuggestedPair,
};

/// Highest supported schema version for review and manual files.
const SUPPORTED_SCHEMA_VERSION: u32 = 1;
const MAX_REVIEW_SIZE: u64 = 16 * 1024 * 1024;
const REVIEW_FILE_NAME: &str = "fixpack-overlaps-review.json";
const MANUAL_DECISIONS_FILE_NAME: &str = "fixpack-overlaps-manual.json";

#[derive(Debug, Error)]
pub enum ReviewError {
    #[error("Ошибка чтения файла проверки ИИ: {0}")]
    Io(String),
    #[error("Некорректный JSON проверки ИИ: {0}")]
    Parse(String),
    #[error("Версия файла проверки ИИ {0} не поддерживается (ожидается {1})")]
    UnsupportedVersion(u32, u32),
    #[error("Некорректное ручное решение: {0}")]
    InvalidDecision(String),
    #[error("Некорректная запись проверки ИИ: {0}")]
    InvalidEntry(String),
    #[error("Ошибка записи файла решений: {0}")]
    Write(String),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManualDecisionsFile {
    schema_version: u32,
    reviews: Vec<ReviewEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawReview {
    #[serde(default)]
    schema_version: Option<u32>,
    #[serde(default, deserialize_with = "null_default")]
    reviews: Vec<serde_json::Value>,
    #[serde(default, deserialize_with = "null_default")]
    suggested_pairs: Vec<serde_json::Value>,
}

fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Looks for stored AI verdicts next to the pack/instance (root, `minecraft/`,
/// `config/fixpack/`, and parent of a `mods` folder).
pub fn find_review_file(pack_path: &Path) -> Option<PathBuf> {
    find_named_file(pack_path, REVIEW_FILE_NAME)
}

/// Looks for user decisions in the same places as the AI review file.
pub fn find_manual_decisions_file(pack_path: &Path) -> Option<PathBuf> {
    find_named_file(pack_path, MANUAL_DECISIONS_FILE_NAME)
}

fn find_named_file(pack_path: &Path, file_name: &str) -> Option<PathBuf> {
    let mut candidates = vec![
        pack_path.join(file_name),
        pack_path.join("minecraft").join(file_name),
        pack_path.join("config").join("fixpack").join(file_name),
        pack_path
            .join("minecraft")
            .join("config")
            .join("fixpack")
            .join(file_name),
    ];
    if is_mods_dir(pack_path) {
        if let Some(parent) = pack_path.parent() {
            candidates.push(parent.join(file_name));
            candidates.push(parent.join("config").join("fixpack").join(file_name));
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn is_mods_dir(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "mods")
}

/// Path where UI saves manual decisions: the existing file if present, otherwise
/// `config/fixpack/fixpack-overlaps-manual.json` in the pack/instance (or in its
/// parent for a `mods` directory).
pub fn manual_decisions_save_path(pack_path: &Path) -> PathBuf {
    if let Some(existing) = find_manual_decisions_file(pack_path) {
        return existing;
    }
    let base = if is_mods_dir(pack_path) {
        pack_path.parent().unwrap_or(pack_path)
    } else {
        pack_path
    };
    base.join("config")
        .join("fixpack")
        .join(MANUAL_DECISIONS_FILE_NAME)
}

/// Path where AI verdicts are saved: the existing review file if present,
/// otherwise `config/fixpack/fixpack-overlaps-review.json` in the pack/instance
/// (or in its parent for a `mods` directory).
pub fn review_save_path(pack_path: &Path) -> PathBuf {
    if let Some(existing) = find_review_file(pack_path) {
        return existing;
    }
    let base = if is_mods_dir(pack_path) {
        pack_path.parent().unwrap_or(pack_path)
    } else {
        pack_path
    };
    base.join("config").join("fixpack").join(REVIEW_FILE_NAME)
}

pub fn load_review(path: &Path) -> Result<OverlapReview, ReviewError> {
    load_parsed(path, parse_review)
}

pub fn load_manual_decisions(path: &Path) -> Result<OverlapReview, ReviewError> {
    load_parsed(path, parse_manual_decisions)
}

fn load_parsed(
    path: &Path,
    parse: fn(&str) -> Result<OverlapReview, ReviewError>,
) -> Result<OverlapReview, ReviewError> {
    let metadata = fs::metadata(path)
        .map_err(|error| ReviewError::Io(format!("{}: {error}", path.display())))?;
    if metadata.len() > MAX_REVIEW_SIZE {
        return Err(ReviewError::Io(format!(
            "{}: файл больше {} МиБ",
            path.display(),
            MAX_REVIEW_SIZE / (1024 * 1024)
        )));
    }
    let content = fs::read_to_string(path)
        .map_err(|error| ReviewError::Io(format!("{}: {error}", path.display())))?;
    parse(&content)
}

/// Parses a review file; requires `schemaVersion` and tolerates `null` arrays.
/// Malformed entries (missing/empty `candidateId`, unknown verdict, wrong
/// field types) are skipped and collected into `OverlapReview::warnings`.
pub fn parse_review(content: &str) -> Result<OverlapReview, ReviewError> {
    parse_review_with(content, true)
}

/// Parses `fixpack-overlaps-manual.json`: same `reviews` entries as an AI
/// review, `suggestedPairs` are intentionally ignored.
pub fn parse_manual_decisions(content: &str) -> Result<OverlapReview, ReviewError> {
    parse_review_with(content, false)
}

fn parse_review_with(content: &str, include_suggested: bool) -> Result<OverlapReview, ReviewError> {
    let raw: RawReview = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|error| ReviewError::Parse(error.to_string()))?;
    let Some(schema_version) = raw.schema_version else {
        return Err(ReviewError::Parse(
            "не указано обязательное поле schemaVersion".to_string(),
        ));
    };
    if schema_version > SUPPORTED_SCHEMA_VERSION {
        return Err(ReviewError::UnsupportedVersion(
            schema_version,
            SUPPORTED_SCHEMA_VERSION,
        ));
    }
    let mut warnings = Vec::new();
    let mut reviews = Vec::new();
    for (index, value) in raw.reviews.into_iter().enumerate() {
        match serde_json::from_value::<ReviewEntry>(value) {
            Ok(entry) if entry.candidate_id.trim().is_empty() => warnings.push(format!(
                "Запись reviews[{}] пропущена: отсутствует candidateId.",
                index + 1
            )),
            Ok(entry) => reviews.push(entry),
            Err(error) => {
                warnings.push(format!("Запись reviews[{}] пропущена: {error}.", index + 1))
            }
        }
    }
    let mut suggested_pairs = Vec::new();
    if include_suggested {
        for (index, value) in raw.suggested_pairs.into_iter().enumerate() {
            match serde_json::from_value::<SuggestedPair>(value) {
                Ok(pair) => {
                    let mods: Vec<&str> = pair.mods.iter().map(|id| id.trim()).collect();
                    let problem = if mods.len() != 2 || mods.iter().any(|id| id.is_empty()) {
                        Some("должно быть ровно два непустых modId")
                    } else if mods[0].eq_ignore_ascii_case(mods[1]) {
                        Some("моды должны быть разными")
                    } else if pair.verdict == ReviewVerdict::Different {
                        Some("вердикт different запрещён")
                    } else if pair.reason.trim().is_empty() {
                        Some("пустое обоснование")
                    } else {
                        None
                    };
                    match problem {
                        Some(problem) => warnings.push(format!(
                            "Запись suggestedPairs[{}] пропущена: {problem}.",
                            index + 1
                        )),
                        None => suggested_pairs.push(pair),
                    }
                }
                Err(error) => warnings.push(format!(
                    "Запись suggestedPairs[{}] пропущена: {error}.",
                    index + 1
                )),
            }
        }
    }
    Ok(OverlapReview {
        schema_version,
        reviews,
        suggested_pairs,
        warnings,
    })
}

/// Adds, replaces or clears (`verdict == None`) one user decision, keeping
/// other entries and writing the file atomically. An existing malformed file
/// is not overwritten.
pub fn save_manual_decision(
    pack_path: &Path,
    candidate_id: &str,
    verdict: Option<ReviewVerdict>,
) -> Result<(), ReviewError> {
    if !pack_path.is_dir() {
        return Err(ReviewError::Write(format!(
            "{}: путь сборки не является папкой",
            pack_path.display()
        )));
    }
    let candidate_id = canonical_candidate_id(candidate_id).ok_or_else(|| {
        ReviewError::InvalidDecision(format!(
            "ID кандидата «{}» должен иметь вид rule:<category> или index:<modId>:<modId>",
            candidate_id.trim()
        ))
    })?;
    let path = manual_decisions_save_path(pack_path);
    let mut manual = if path.exists() {
        let manual = load_manual_decisions(&path)?;
        if !manual.warnings.is_empty() {
            return Err(ReviewError::Parse(format!(
                "{}: файл содержит некорректные записи; исправьте его вручную",
                path.display()
            )));
        }
        manual
    } else {
        OverlapReview {
            schema_version: SUPPORTED_SCHEMA_VERSION,
            reviews: Vec::new(),
            suggested_pairs: Vec::new(),
            warnings: Vec::new(),
        }
    };
    let existing = manual
        .reviews
        .iter()
        .find(|entry| {
            canonical_candidate_id(&entry.candidate_id).as_deref() == Some(candidate_id.as_str())
        })
        .cloned();
    if verdict.is_none() && existing.is_none() {
        return Ok(());
    }
    manual.reviews.retain(|entry| {
        canonical_candidate_id(&entry.candidate_id).as_deref() != Some(candidate_id.as_str())
    });
    if let Some(verdict) = verdict {
        let mut entry = existing.unwrap_or_else(|| ReviewEntry {
            candidate_id: candidate_id.clone(),
            verdict,
            reason: String::new(),
            confidence: None,
            category: None,
        });
        entry.candidate_id = candidate_id;
        entry.verdict = verdict;
        manual.reviews.push(entry);
    }
    manual
        .reviews
        .sort_by(|a, b| a.candidate_id.cmp(&b.candidate_id));
    write_manual_decisions(&path, &manual.reviews)
}

/// Adds or replaces a batch of AI verdicts in one read-modify-write pass.
/// All entries are validated before the file is touched; duplicate candidate
/// ids in the batch are rejected. Returns the stored review contents.
pub fn save_ai_verdicts(
    pack_path: &Path,
    entries: &[ReviewEntry],
) -> Result<OverlapReview, ReviewError> {
    if entries.is_empty() {
        return Err(ReviewError::InvalidEntry(
            "пустой список вердиктов".to_string(),
        ));
    }
    let mut prepared = Vec::with_capacity(entries.len());
    let mut seen = std::collections::HashSet::with_capacity(entries.len());
    for entry in entries {
        let candidate_id = canonical_candidate_id(&entry.candidate_id).ok_or_else(|| {
            ReviewError::InvalidEntry(format!(
                "ID кандидата «{}» должен начинаться с rule: или index:",
                entry.candidate_id.trim()
            ))
        })?;
        let reason = entry.reason.trim().to_string();
        if reason.is_empty() {
            return Err(ReviewError::InvalidEntry(format!(
                "пустое обоснование для «{candidate_id}»"
            )));
        }
        if !seen.insert(candidate_id.clone()) {
            return Err(ReviewError::InvalidEntry(format!(
                "повторяется кандидат «{candidate_id}»"
            )));
        }
        prepared.push(ReviewEntry {
            candidate_id,
            verdict: entry.verdict,
            reason,
            confidence: entry.confidence,
            category: entry
                .category
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        });
    }
    let (path, mut review) = load_or_empty_review(pack_path)?;
    for entry in prepared {
        review.reviews.retain(|existing| {
            canonical_candidate_id(&existing.candidate_id)
                .as_deref()
                .is_none_or(|id| !id.eq_ignore_ascii_case(&entry.candidate_id))
        });
        review.reviews.push(entry);
    }
    review
        .reviews
        .sort_by(|a, b| a.candidate_id.cmp(&b.candidate_id));
    review.warnings.clear();
    review.schema_version = SUPPORTED_SCHEMA_VERSION;
    write_review(&path, &review)?;
    Ok(review)
}

/// Loads the current AI review file (empty review when no file exists yet).
pub fn load_current_review(pack_path: &Path) -> Result<OverlapReview, ReviewError> {
    match find_review_file(pack_path) {
        Some(path) => load_review(&path),
        None => Ok(OverlapReview {
            schema_version: SUPPORTED_SCHEMA_VERSION,
            reviews: Vec::new(),
            suggested_pairs: Vec::new(),
            warnings: Vec::new(),
        }),
    }
}

/// Removes one AI verdict; returns `true` if an entry was removed.
pub fn remove_ai_verdict(pack_path: &Path, candidate_id: &str) -> Result<bool, ReviewError> {
    ensure_pack_dir(pack_path)?;
    let candidate_id = canonical_candidate_id(candidate_id).ok_or_else(|| {
        ReviewError::InvalidEntry(format!(
            "ID кандидата «{}» должен начинаться с rule: или index:",
            candidate_id.trim()
        ))
    })?;
    let path = review_save_path(pack_path);
    if !path.exists() {
        return Ok(false);
    }
    let mut review = load_editable_review(&path)?;
    let before = review.reviews.len();
    review.reviews.retain(|entry| {
        canonical_candidate_id(&entry.candidate_id)
            .as_deref()
            .is_none_or(|id| !id.eq_ignore_ascii_case(&candidate_id))
    });
    if review.reviews.len() == before {
        return Ok(false);
    }
    review.warnings.clear();
    review.schema_version = SUPPORTED_SCHEMA_VERSION;
    write_review(&path, &review)?;
    Ok(true)
}

/// Adds or replaces one AI-suggested pair (matched order-insensitively by the
/// two mod ids) in the review storage.
pub fn save_suggested_pair(pack_path: &Path, pair: SuggestedPair) -> Result<(), ReviewError> {
    if pair.verdict == ReviewVerdict::Different {
        return Err(ReviewError::InvalidEntry(
            "suggestedPairs не поддерживают вердикт different".to_string(),
        ));
    }
    let mods: Vec<String> = pair
        .mods
        .iter()
        .map(|value| value.trim().to_string())
        .collect();
    if mods.len() != 2 || mods.iter().any(|value| value.is_empty()) {
        return Err(ReviewError::InvalidEntry(
            "suggestedPairs должны содержать ровно два modId".to_string(),
        ));
    }
    if mods[0].eq_ignore_ascii_case(&mods[1]) {
        return Err(ReviewError::InvalidEntry(
            "suggestedPairs должны ссылаться на два разных мода".to_string(),
        ));
    }
    let reason = pair.reason.trim().to_string();
    if reason.is_empty() {
        return Err(ReviewError::InvalidEntry(
            "пустое обоснование предложенной пары".to_string(),
        ));
    }
    let (path, mut review) = load_or_empty_review(pack_path)?;
    let (first, second) = if mods[0].to_ascii_lowercase() <= mods[1].to_ascii_lowercase() {
        (mods[0].clone(), mods[1].clone())
    } else {
        (mods[1].clone(), mods[0].clone())
    };
    review
        .suggested_pairs
        .retain(|existing| !pair_matches(&existing.mods, &first, &second));
    review.suggested_pairs.push(SuggestedPair {
        mods: vec![first, second],
        verdict: pair.verdict,
        reason,
        confidence: pair.confidence,
        category: pair
            .category
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
    });
    review.suggested_pairs.sort_by(|a, b| {
        a.mods[0]
            .to_ascii_lowercase()
            .cmp(&b.mods[0].to_ascii_lowercase())
            .then_with(|| {
                a.mods[1]
                    .to_ascii_lowercase()
                    .cmp(&b.mods[1].to_ascii_lowercase())
            })
    });
    review.warnings.clear();
    review.schema_version = SUPPORTED_SCHEMA_VERSION;
    write_review(&path, &review)
}

/// Removes an AI-suggested pair matched order-insensitively; returns `true` if
/// an entry was removed.
pub fn remove_suggested_pair(
    pack_path: &Path,
    first: &str,
    second: &str,
) -> Result<bool, ReviewError> {
    let (first, second) = (first.trim(), second.trim());
    if first.is_empty() || second.is_empty() || first.eq_ignore_ascii_case(second) {
        return Err(ReviewError::InvalidEntry(
            "suggestedPairs должны ссылаться на два разных непустых мода".to_string(),
        ));
    }
    ensure_pack_dir(pack_path)?;
    let path = review_save_path(pack_path);
    if !path.exists() {
        return Ok(false);
    }
    let mut review = load_editable_review(&path)?;
    let before = review.suggested_pairs.len();
    review
        .suggested_pairs
        .retain(|pair| !pair_matches(&pair.mods, first, second));
    if review.suggested_pairs.len() == before {
        return Ok(false);
    }
    review.warnings.clear();
    review.schema_version = SUPPORTED_SCHEMA_VERSION;
    write_review(&path, &review)?;
    Ok(true)
}

fn ensure_pack_dir(pack_path: &Path) -> Result<(), ReviewError> {
    if pack_path.is_dir() {
        Ok(())
    } else {
        Err(ReviewError::Write(format!(
            "{}: путь сборки не является папкой",
            pack_path.display()
        )))
    }
}

fn load_editable_review(path: &Path) -> Result<OverlapReview, ReviewError> {
    let review = load_review(path)?;
    if !review.warnings.is_empty() {
        return Err(ReviewError::Parse(format!(
            "{}: файл содержит некорректные записи; исправьте его вручную",
            path.display()
        )));
    }
    Ok(review)
}

fn load_or_empty_review(pack_path: &Path) -> Result<(PathBuf, OverlapReview), ReviewError> {
    ensure_pack_dir(pack_path)?;
    let path = review_save_path(pack_path);
    if path.exists() {
        let review = load_editable_review(&path)?;
        Ok((path, review))
    } else {
        Ok((
            path,
            OverlapReview {
                schema_version: SUPPORTED_SCHEMA_VERSION,
                reviews: Vec::new(),
                suggested_pairs: Vec::new(),
                warnings: Vec::new(),
            },
        ))
    }
}

fn pair_matches(mods: &[String], first: &str, second: &str) -> bool {
    if mods.len() != 2 {
        return false;
    }
    let (a, b) = (mods[0].trim(), mods[1].trim());
    (a.eq_ignore_ascii_case(first) && b.eq_ignore_ascii_case(second))
        || (a.eq_ignore_ascii_case(second) && b.eq_ignore_ascii_case(first))
}

fn write_review(path: &Path, review: &OverlapReview) -> Result<(), ReviewError> {
    let content = serde_json::to_string_pretty(review)
        .map_err(|error| ReviewError::Write(error.to_string()))?;
    write_json_atomic(path, &content)
}

fn write_manual_decisions(path: &Path, reviews: &[ReviewEntry]) -> Result<(), ReviewError> {
    let content = serde_json::to_string_pretty(&ManualDecisionsFile {
        schema_version: SUPPORTED_SCHEMA_VERSION,
        reviews: reviews.to_vec(),
    })
    .map_err(|error| ReviewError::Write(error.to_string()))?;
    write_json_atomic(path, &content)
}

fn write_json_atomic(path: &Path, content: &str) -> Result<(), ReviewError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| ReviewError::Write(format!("{}: {error}", parent.display())))?;
    }
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, content)
        .map_err(|error| ReviewError::Write(format!("{}: {error}", temp.display())))?;
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        ReviewError::Write(format!("{}: {error}", path.display()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_or_future_schema_version() {
        assert!(matches!(
            parse_review(r#"{}"#).unwrap_err(),
            ReviewError::Parse(_)
        ));
        let error = parse_review(r#"{"schemaVersion": 2}"#).unwrap_err();
        assert!(matches!(error, ReviewError::UnsupportedVersion(2, 1)));
    }

    #[test]
    fn parses_review_and_suggested_pairs_with_null_arrays() {
        let review = parse_review(
            r#"{
              "schemaVersion": 1,
              "reviews": [
                {"candidateId": "rule:energy", "verdict": "different", "reason": "разные задачи"}
              ],
              "suggestedPairs": [
                {"mods": ["jei", "emi"], "verdict": "same_function", "reason": "один просмотр рецептов"}
              ]
            }"#,
        )
        .unwrap();
        assert_eq!(review.reviews.len(), 1);
        assert_eq!(review.suggested_pairs.len(), 1);
        let empty =
            parse_review(r#"{"schemaVersion": 1, "reviews": null, "suggestedPairs": null}"#)
                .unwrap();
        assert!(empty.reviews.is_empty());
        assert!(empty.suggested_pairs.is_empty());
    }

    #[test]
    fn skips_malformed_entries_with_warnings() {
        let review = parse_review(
            r#"{
              "schemaVersion": 1,
              "reviews": [
                {"candidateId": "", "verdict": "different", "reason": "x"},
                {"candidateId": "rule:a", "verdict": "weird", "reason": "x"},
                {"candidateId": "rule:b", "verdict": "same_function", "reason": "ok"}
              ],
              "suggestedPairs": [{"mods": "not-an-array", "verdict": "same_function", "reason": "x"}]
            }"#,
        )
        .unwrap();
        assert_eq!(review.reviews.len(), 1);
        assert_eq!(review.reviews[0].candidate_id, "rule:b");
        assert!(review.suggested_pairs.is_empty());
        assert_eq!(review.warnings.len(), 3);
    }
}
