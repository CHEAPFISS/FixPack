//! Applying external AI verdicts and user decisions to overlap candidates:
//! resolves rule/Jaccard candidate ids, attaches verdicts, and turns
//! `suggestedPairs` into extra suggestions. Unknown ids/pairs become warnings
//! instead of hard failures; user decisions override AI verdicts.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::analysis::ModNode;
use super::items::{
    build_recommendation, suggested_pair_recommendation, FunctionalOverlap, IndexSimilarity,
    ItemIndexView, ModRef, OverlapConfidence,
};

/// Verdict produced by an external AI agent for an overlap candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    SameFunction,
    Different,
    CompatibleAddition,
}

/// Where an attached verdict came from; user decisions override AI verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerdictSource {
    Ai,
    User,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiVerdict {
    pub verdict: ReviewVerdict,
    pub reason: String,
    #[serde(default)]
    pub confidence: Option<OverlapConfidence>,
    #[serde(default)]
    pub category: Option<String>,
    pub source: VerdictSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEntry {
    pub candidate_id: String,
    pub verdict: ReviewVerdict,
    pub reason: String,
    #[serde(default)]
    pub confidence: Option<OverlapConfidence>,
    #[serde(default)]
    pub category: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedPair {
    pub mods: Vec<String>,
    pub verdict: ReviewVerdict,
    pub reason: String,
    #[serde(default)]
    pub confidence: Option<OverlapConfidence>,
    #[serde(default)]
    pub category: Option<String>,
}

/// Parsed content of `fixpack-overlaps-review.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlapReview {
    pub schema_version: u32,
    #[serde(default)]
    pub reviews: Vec<ReviewEntry>,
    #[serde(default)]
    pub suggested_pairs: Vec<SuggestedPair>,
    /// Non-fatal parse warnings (skipped malformed entries), merged into
    /// `ItemIndexView.review_warnings` by [`apply_review`].
    #[serde(skip)]
    pub warnings: Vec<String>,
}

/// A pair of mods proposed by AI that was not among rule/Jaccard candidates.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedOverlap {
    pub mods: Vec<ModRef>,
    pub verdict: ReviewVerdict,
    pub confidence: OverlapConfidence,
    pub reason: String,
    pub recommendation: String,
    pub category: Option<String>,
}

/// Stable candidate id for a rule-based overlap group: `rule:<category>`.
pub fn rule_candidate_id(category: &str) -> String {
    format!("rule:{category}")
}

/// Stable candidate id for an index similarity pair: `index:<a>:<b>` with
/// mod ids sorted, so order in the review file does not matter.
pub fn index_candidate_id(first: &str, second: &str) -> String {
    if first <= second {
        format!("index:{first}:{second}")
    } else {
        format!("index:{second}:{first}")
    }
}

/// Canonical form of a candidate id (`rule:<category>` or sorted
/// `index:<a>:<b>`), or `None` when it is not a candidate id at all.
pub fn canonical_candidate_id(candidate_id: &str) -> Option<String> {
    let candidate_id = candidate_id.trim();
    if let Some(category) = candidate_id.strip_prefix("rule:") {
        return (!category.trim().is_empty()).then(|| format!("rule:{}", category.trim()));
    }
    if let Some(pair) = candidate_id.strip_prefix("index:") {
        let (first, second) = pair.split_once(':')?;
        let (first, second) = (first.trim(), second.trim());
        if first.is_empty() || second.is_empty() {
            return None;
        }
        return Some(index_candidate_id(first, second));
    }
    None
}

const AI_UNKNOWN_WARNING_PREFIX: &str = "Вердикты ИИ для неизвестных кандидатов";
const AI_SUGGESTED_WARNING_PREFIX: &str = "Предложенная ИИ пара пропущена";
const AI_REVIEW_PARSE_WARNING_PREFIX: &str = "Запись ";

/// Attaches AI verdicts to rule/Jaccard candidates and resolves suggested pairs.
/// Unknown candidates, undocumented mod ids and repeated suggested mods are
/// reported as warnings instead of failing the whole import. Suggested pairs
/// with fewer than two mods or a `different` verdict are skipped.
/// Returns the warnings list that is also stored in `view.review_warnings`.
pub fn apply_review(
    view: &mut ItemIndexView,
    mods: &[ModNode],
    review: &OverlapReview,
) -> Vec<String> {
    let mut warnings = view.review_warnings.clone();
    warnings.extend(review.warnings.iter().cloned());
    let unknown_candidates = attach_entries(view, &review.reviews, VerdictSource::Ai);
    if unknown_candidates > 0 {
        warnings.push(format!(
            "{AI_UNKNOWN_WARNING_PREFIX} пропущены: {unknown_candidates}."
        ));
    }

    let by_mod_id = mods_by_id(mods);
    let mut seen_suggested = HashSet::new();
    let mut suggested = Vec::new();
    for pair in &review.suggested_pairs {
        if pair.verdict == ReviewVerdict::Different {
            continue;
        }
        if pair.mods.len() != 2 || pair.mods.iter().any(|id| id.trim().is_empty()) {
            warnings.push(format!(
                "{AI_SUGGESTED_WARNING_PREFIX}: требуется ровно два modId."
            ));
            continue;
        }
        if pair.reason.trim().is_empty() {
            warnings.push(format!(
                "{AI_SUGGESTED_WARNING_PREFIX}: отсутствует обоснование."
            ));
            continue;
        }
        let Some(first_id) = pair.mods.first().map(|id| id.trim().to_ascii_lowercase()) else {
            continue;
        };
        let Some(second_id) = pair.mods.get(1).map(|id| id.trim().to_ascii_lowercase()) else {
            continue;
        };
        if first_id == second_id {
            warnings.push(format!(
                "{AI_SUGGESTED_WARNING_PREFIX}: повторяется мод «{first_id}»."
            ));
            continue;
        }
        let (Some(first), Some(second)) = (
            by_mod_id.get(first_id.as_str()),
            by_mod_id.get(second_id.as_str()),
        ) else {
            warnings.push(format!(
                "{AI_SUGGESTED_WARNING_PREFIX}: моды «{first_id}» и «{second_id}» не найдены в сборке."
            ));
            continue;
        };
        let pair_key = index_candidate_id(&first_id, &second_id);
        if !seen_suggested.insert(pair_key) {
            continue;
        }
        suggested.push(SuggestedOverlap {
            mods: vec![mod_ref(first), mod_ref(second)],
            verdict: pair.verdict,
            confidence: pair.confidence.unwrap_or(OverlapConfidence::Medium),
            reason: pair.reason.trim().to_string(),
            recommendation: suggested_pair_recommendation(VerdictSource::Ai),
            category: pair
                .category
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        });
    }
    suggested.sort_by(|a, b| {
        a.mods[0]
            .mod_id
            .cmp(&b.mods[0].mod_id)
            .then_with(|| a.mods[1].mod_id.cmp(&b.mods[1].mod_id))
    });
    view.suggested_overlaps = suggested;
    view.review_warnings = warnings.clone();
    warnings
}

/// Reapplies an edited AI review to an already analyzed view without reading
/// jars or the index again: previous AI verdicts are dropped (user decisions
/// stay), suggested pairs and AI warnings are rebuilt. AI entries never
/// override user decisions.
pub fn reapply_review(
    view: &mut ItemIndexView,
    mods: &[ModNode],
    review: &OverlapReview,
) -> Vec<String> {
    for overlap in &mut view.functional_overlaps {
        if matches!(
            overlap.ai.as_ref(),
            Some(verdict) if verdict.source == VerdictSource::Ai
        ) {
            overlap.ai = None;
            refresh_overlap_recommendation(overlap);
        }
    }
    for similarity in &mut view.index_similarities {
        if matches!(
            similarity.ai.as_ref(),
            Some(verdict) if verdict.source == VerdictSource::Ai
        ) {
            similarity.ai = None;
            refresh_similarity_recommendation(similarity);
        }
    }
    view.review_warnings.retain(|warning| {
        !warning.starts_with(AI_UNKNOWN_WARNING_PREFIX)
            && !warning.starts_with(AI_SUGGESTED_WARNING_PREFIX)
            && !warning.starts_with(AI_REVIEW_PARSE_WARNING_PREFIX)
    });
    apply_review(view, mods, review)
}

/// Applies user decisions on top of previously applied AI verdicts. Matching
/// candidates get their verdict replaced; decisions are not limited to
/// candidates the AI rejected. Unknown candidates are reported as warnings.
/// `suggested_pairs` are ignored: those are proposals, not candidates.
pub fn apply_manual_decisions(view: &mut ItemIndexView, manual: &OverlapReview) -> Vec<String> {
    let mut warnings = view.review_warnings.clone();
    warnings.extend(manual.warnings.iter().cloned());
    let unknown_candidates = attach_entries(view, &manual.reviews, VerdictSource::User);
    if unknown_candidates > 0 {
        warnings.push(format!(
            "Ручные решения для неизвестных кандидатов пропущены: {unknown_candidates}."
        ));
    }
    view.review_warnings = warnings.clone();
    warnings
}

fn attach_entries(
    view: &mut ItemIndexView,
    entries: &[ReviewEntry],
    source: VerdictSource,
) -> usize {
    let mut unknown_candidates = 0usize;
    for entry in entries {
        let Some(canonical_id) = canonical_candidate_id(&entry.candidate_id) else {
            unknown_candidates += 1;
            continue;
        };
        let mut matched = false;
        if let Some(category) = canonical_id.strip_prefix("rule:") {
            if let Some(overlap) = view
                .functional_overlaps
                .iter_mut()
                .find(|overlap| overlap.category == category)
            {
                attach_verdict(&mut overlap.ai, entry, source);
                refresh_overlap_recommendation(overlap);
                matched = true;
            }
        } else if let Some(pair) = canonical_id.strip_prefix("index:") {
            if let Some((first, second)) = pair.split_once(':') {
                if let Some(similarity) = view
                    .index_similarities
                    .iter_mut()
                    .find(|similarity| similarity_matches(similarity, first, second))
                {
                    attach_verdict(&mut similarity.ai, entry, source);
                    refresh_similarity_recommendation(similarity);
                    matched = true;
                }
            }
        }
        if !matched {
            unknown_candidates += 1;
        }
    }
    unknown_candidates
}

fn refresh_overlap_recommendation(overlap: &mut FunctionalOverlap) {
    overlap.recommendation = build_recommendation(
        Some(&overlap.category),
        overlap.confidence,
        overlap
            .ai
            .as_ref()
            .map(|verdict| (verdict.verdict, verdict.source)),
    );
}

fn refresh_similarity_recommendation(similarity: &mut IndexSimilarity) {
    similarity.recommendation = build_recommendation(
        None,
        similarity.confidence,
        similarity
            .ai
            .as_ref()
            .map(|verdict| (verdict.verdict, verdict.source)),
    );
}

/// AI verdicts must not hide an already attached user decision; user
/// decisions are applied on top of AI verdicts during import.
fn attach_verdict(slot: &mut Option<AiVerdict>, entry: &ReviewEntry, source: VerdictSource) {
    if source == VerdictSource::Ai
        && matches!(slot.as_ref(), Some(current) if current.source == VerdictSource::User)
    {
        return;
    }
    *slot = Some(AiVerdict {
        verdict: entry.verdict,
        reason: entry.reason.trim().to_string(),
        confidence: entry.confidence,
        category: entry
            .category
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        source,
    });
}

fn similarity_matches(similarity: &IndexSimilarity, first: &str, second: &str) -> bool {
    let Some(left) = similarity.mods.first() else {
        return false;
    };
    let Some(right) = similarity.mods.get(1) else {
        return false;
    };
    let (a, b) = (left.mod_id.as_str(), right.mod_id.as_str());
    (a.eq_ignore_ascii_case(first) && b.eq_ignore_ascii_case(second))
        || (a.eq_ignore_ascii_case(second) && b.eq_ignore_ascii_case(first))
}

/// Whether `candidate_id` refers to a candidate currently present in the view:
/// either `rule:<category>` or an `index:<a>:<b>` pair (any order).
pub fn candidate_exists(view: &ItemIndexView, candidate_id: &str) -> bool {
    let Some(canonical_id) = canonical_candidate_id(candidate_id) else {
        return false;
    };
    if let Some(category) = canonical_id.strip_prefix("rule:") {
        return view
            .functional_overlaps
            .iter()
            .any(|overlap| overlap.category == category);
    }
    if let Some(pair) = canonical_id.strip_prefix("index:") {
        if let Some((first, second)) = pair.split_once(':') {
            return view
                .index_similarities
                .iter()
                .any(|similarity| similarity_matches(similarity, first, second));
        }
    }
    false
}

/// AI/user verdict attached to `candidate_id`, if one was applied.
pub fn find_verdict<'a>(view: &'a ItemIndexView, candidate_id: &str) -> Option<&'a AiVerdict> {
    let canonical_id = canonical_candidate_id(candidate_id)?;
    if let Some(category) = canonical_id.strip_prefix("rule:") {
        return view
            .functional_overlaps
            .iter()
            .find(|overlap| overlap.category == category)
            .and_then(|overlap| overlap.ai.as_ref());
    }
    if let Some(pair) = canonical_id.strip_prefix("index:") {
        if let Some((first, second)) = pair.split_once(':') {
            return view
                .index_similarities
                .iter()
                .find(|similarity| similarity_matches(similarity, first, second))
                .and_then(|similarity| similarity.ai.as_ref());
        }
    }
    None
}

fn mods_by_id(mods: &[ModNode]) -> std::collections::BTreeMap<&str, &ModNode> {
    let mut map = std::collections::BTreeMap::new();
    for node in mods {
        map.entry(node.mod_id.as_str()).or_insert(node);
    }
    map
}

fn mod_ref(node: &ModNode) -> ModRef {
    ModRef {
        key: node.key.clone(),
        mod_id: node.mod_id.clone(),
        name: node.name.clone(),
    }
}
