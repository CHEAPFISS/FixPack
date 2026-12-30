//! Таблицы наград FTB Quests (`reward_tables/<filename>.snbt`).
//!
//! Поля сверены с `RewardTable.java`, `LootCrate.java` и `EntityWeight.java`
//! веток 1.20.1/1.21.1. Неизвестные поля и комментарии сохраняются в `raw`.

use serde::{Deserialize, Serialize};

use super::{HexId, ItemStackValue, QuestRewardKind, RawCompound, TableRef};

/// Взвешенная награда таблицы (`rewards[]`, `WeightedReward` в FTB Quests).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewardTableEntry {
    /// Id записи (1.21.x); в 1.20.x награды таблиц id не имеют.
    pub id: Option<HexId>,
    /// Тип награды (`type`; для item в таблице может отсутствовать).
    pub kind: QuestRewardKind,
    pub item: Option<ItemStackValue>,
    #[serde(with = "crate::domain::quest::long_serde::opt")]
    pub count: Option<i64>,
    #[serde(with = "crate::domain::quest::long_serde::opt")]
    pub random_bonus: Option<i64>,
    #[serde(with = "crate::domain::quest::long_serde::opt")]
    pub xp: Option<i64>,
    pub table_id: Option<TableRef>,
    pub command: Option<String>,
    /// Вес записи (`weight`, float; по умолчанию 1.0).
    pub weight: Option<f64>,
    pub team_reward: Option<bool>,
    pub auto: Option<String>,
    pub exclude_from_claim_all: Option<bool>,
    pub ignore_reward_blocking: Option<bool>,
    pub disable_reward_screen_blur: Option<bool>,
    /// Исходный узел записи: неизвестные поля и комментарии сохраняются как есть.
    pub raw: RawCompound,
}

/// Веса сущностей для дропа из лут-крэйта (`drops`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityWeight {
    pub passive: Option<i32>,
    pub monster: Option<i32>,
    pub boss: Option<i32>,
    /// Исходный узел: неизвестные поля и комментарии сохраняются как есть.
    pub raw: RawCompound,
}

/// Настройки лут-крэйта таблицы (`loot_crate`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LootCrate {
    pub string_id: Option<String>,
    pub item_name: Option<String>,
    /// Цвет в RGB (`color`, int).
    pub color: Option<i32>,
    pub glow: Option<bool>,
    pub drops: Option<EntityWeight>,
    /// Исходный узел: неизвестные поля и комментарии сохраняются как есть.
    pub raw: RawCompound,
}

/// Таблица наград (`reward_tables/<filename>.snbt`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewardTable {
    pub id: HexId,
    /// Имя файла без `.snbt` (не хранится в SNBT, берётся из имени файла).
    pub filename: String,
    pub order_index: Option<i32>,
    /// Суммарный вес пустого исхода (`empty_weight`, float).
    pub empty_weight: Option<f64>,
    pub loot_size: Option<i32>,
    pub hide_tooltip: Option<bool>,
    pub use_title: Option<bool>,
    pub rewards: Vec<RewardTableEntry>,
    pub loot_crate: Option<LootCrate>,
    pub loot_table_id: Option<String>,
    /// Исходный узел таблицы: неизвестные поля и комментарии сохраняются как есть.
    pub raw: RawCompound,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reward_table_entry_keeps_raw_and_optional_id() {
        let entry = RewardTableEntry {
            id: None,
            kind: QuestRewardKind::Item,
            item: Some(ItemStackValue::Id("minecraft:apple".to_string())),
            count: Some(2),
            random_bonus: None,
            xp: None,
            table_id: None,
            command: None,
            weight: Some(1.5),
            team_reward: None,
            auto: None,
            exclude_from_claim_all: None,
            ignore_reward_blocking: None,
            disable_reward_screen_blur: None,
            raw: RawCompound::new()
                .with_comment("// entry")
                .with_field("custom", super::super::RawTag::Int(1)),
        };
        assert_eq!(entry.id, None);
        assert_eq!(entry.count, Some(2));
        assert_eq!(entry.raw.len(), 2);
    }
}
