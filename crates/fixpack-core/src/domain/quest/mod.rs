//! Доменная модель книги квестов FTB Quests (1.20.x и 1.21.x, SNBT).
//!
//! Здесь только чистые данные и правила: без файлового ввода-вывода и без
//! разбора SNBT (парсер живёт в `adapters/snbt.rs`). Неизвестные поля и
//! комментарии `//`/`#` сохраняются в `RawCompound` в исходном порядке.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};

pub mod reward_table;
pub mod validate;

use reward_table::RewardTable;

/// Serde-хелперы для `i64`: в JSON пишутся строкой (без потери точности в JS),
/// при чтении принимаются и строка, и число.
pub(crate) mod long_serde {
    use serde::de::{self, Deserializer};
    use serde::ser::Serializer;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Number(i64),
        Text(String),
    }

    impl Repr {
        fn into_i64<E: de::Error>(self) -> Result<i64, E> {
            match self {
                Self::Number(value) => Ok(value),
                Self::Text(text) => text.trim().parse::<i64>().map_err(E::custom),
            }
        }
    }

    pub fn serialize<S: Serializer>(value: &i64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
        Repr::deserialize(deserializer)?.into_i64()
    }

    pub mod opt {
        use super::Repr;
        use serde::de::Deserializer;
        use serde::ser::Serializer;
        use serde::{Deserialize, Serialize};

        pub fn serialize<S: Serializer>(
            value: &Option<i64>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            value
                .as_ref()
                .map(|value| value.to_string())
                .serialize(serializer)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<i64>, D::Error> {
            Option::<Repr>::deserialize(deserializer)?
                .map(|repr| repr.into_i64())
                .transpose()
        }
    }

    pub mod vec {
        use super::Repr;
        use serde::de::Deserializer;
        use serde::ser::Serializer;
        use serde::{Deserialize, Serialize};

        pub fn serialize<S: Serializer>(
            values: &Vec<i64>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            values
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .serialize(serializer)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<i64>, D::Error> {
            Vec::<Repr>::deserialize(deserializer)?
                .into_iter()
                .map(Repr::into_i64)
                .collect()
        }
    }
}

/// Версия формата SNBT книги квестов FTB Quests (`version` в `data.snbt`).
pub const QUEST_BOOK_FORMAT_VERSION: i32 = 13;

/// 16-значный hex-идентификатор объекта книги квестов (`%016X`).
///
/// Существующие id сохраняются как есть (включая регистр букв); новые
/// форматируются канонически в верхнем регистре. Сравнение, хэширование и
/// упорядочивание регистронезависимые: числовой id FTB от регистра не зависит.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HexId(String);

impl PartialEq for HexId {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for HexId {}

impl Hash for HexId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_ascii_uppercase().hash(state);
    }
}

impl PartialOrd for HexId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HexId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .to_ascii_uppercase()
            .cmp(&other.0.to_ascii_uppercase())
    }
}

impl HexId {
    /// Проверяет, что строка состоит ровно из 16 hex-цифр.
    pub fn is_valid(raw: &str) -> bool {
        raw.len() == 16 && raw.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    /// Разбирает hex-id, сохраняя исходный текст без изменений.
    pub fn parse(raw: &str) -> Option<Self> {
        Self::is_valid(raw).then(|| Self(raw.to_string()))
    }

    /// Строит канонический id из числа: 16 hex-цифр в верхнем регистре.
    pub fn from_u64(value: u64) -> Self {
        Self(format!("{value:016X}"))
    }

    /// Исходный текст id.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Числовое значение id, если текст разбирается как hex.
    pub fn to_u64(&self) -> Option<u64> {
        u64::from_str_radix(&self.0, 16).ok()
    }

    /// Каноническая запись `%016X` (верхний регистр).
    pub fn canonical(&self) -> String {
        self.to_u64()
            .map(|value| format!("{value:016X}"))
            .unwrap_or_else(|| self.0.to_ascii_uppercase())
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

/// Детерминированно генерирует новый id из `seed`, пропуская занятые id из
/// `existing` и зарезервированные значения `0`/`1`. Старший бит не ставится,
/// чтобы id оставался положительным `long` (как у FTB Quests).
pub fn generate_hex_id(seed: &str, existing: &HashSet<HexId>) -> HexId {
    let mut attempt = 0u64;
    loop {
        let material = format!("{seed}#{attempt}");
        let mut value = fnv1a64(material.as_bytes()) & 0x7FFF_FFFF_FFFF_FFFF;
        if value <= 1 {
            value += 2;
        }
        let candidate = HexId::from_u64(value);
        if !existing.contains(&candidate) {
            return candidate;
        }
        attempt += 1;
    }
}

fn parse_hex_text(raw: &str) -> Option<HexId> {
    HexId::parse(raw.trim())
}

/// Ссылка на квест (зависимость, связь, автофокус) с исходным текстом.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestRef {
    /// Разобранный id цели; `None`, если исходный текст не является hex-id.
    pub target: Option<HexId>,
    /// Исходный текст ссылки из SNBT (hex-строка или legacy-число).
    pub raw: String,
}

impl QuestRef {
    /// Ссылка из hex-строки (существующий id сохраняется как есть).
    pub fn parse_hex(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        Self {
            target: parse_hex_text(&raw),
            raw,
        }
    }

    /// Ссылка из legacy-числового id (старый int-array в `dependencies`).
    pub fn from_legacy_number(value: i64) -> Self {
        Self {
            raw: value.to_string(),
            target: Some(HexId::from_u64(value as u64)),
        }
    }

    /// Ссылка на канонический hex-id.
    pub fn from_hex(id: HexId) -> Self {
        Self {
            raw: id.as_str().to_string(),
            target: Some(id),
        }
    }

    /// Пустая ссылка (поле отсутствует или равно пустой строке).
    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }
}

/// Ссылка на группу глав: пустая строка означает группу по умолчанию.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRef {
    /// Разобранный id группы; `None` для группы по умолчанию или битой ссылки.
    pub target: Option<HexId>,
    /// Исходный текст ссылки (`""` — группа по умолчанию).
    pub raw: String,
}

impl GroupRef {
    /// Ссылка из hex-строки; пустая строка — группа по умолчанию.
    pub fn parse_hex(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        Self {
            target: parse_hex_text(&raw),
            raw,
        }
    }

    /// Ссылка на канонический hex-id.
    pub fn from_hex(id: HexId) -> Self {
        Self {
            raw: id.as_str().to_string(),
            target: Some(id),
        }
    }

    /// Явная ссылка на группу по умолчанию.
    pub fn default_group() -> Self {
        Self::default()
    }
}

/// Ссылка на таблицу наград (`table_id` — NBT long) с исходным текстом.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRef {
    /// Числовой id таблицы (`None`, если исходный текст не разобран).
    /// В JSON сериализуется строкой, чтобы не терять точность `i64` в JS.
    #[serde(with = "long_serde::opt")]
    pub id: Option<i64>,
    /// Исходный текст значения из SNBT.
    pub raw: String,
}

impl TableRef {
    /// Ссылка из числового long (каноническая запись).
    pub fn from_long(value: i64) -> Self {
        Self {
            id: Some(value),
            raw: value.to_string(),
        }
    }

    /// Ссылка из десятичного текста NBT long.
    pub fn parse_long(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        let id = raw.trim().parse::<i64>().ok();
        Self { id, raw }
    }

    /// Ссылка из hex-строки id таблицы (встречается в отдельных версиях).
    pub fn parse_hex(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        let id = HexId::parse(raw.trim())
            .and_then(|hex| hex.to_u64())
            .and_then(|value| i64::try_from(value).ok());
        Self { id, raw }
    }
}

/// Упорядоченное значение SNBT с сохранением исходного скалярного типа,
/// комментариев внутри списков и маркера `End`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RawTag {
    String(String),
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(#[serde(with = "long_serde")] i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    IntArray(Vec<i32>),
    LongArray(#[serde(with = "long_serde::vec")] Vec<i64>),
    List(Vec<RawTag>),
    Compound(RawCompound),
    /// Комментарий как элемент списка SNBT (в числовых массивах не хранится).
    Comment(String),
    /// Значение `null`/`end` SNBT; при записи воспроизводится как `null`.
    End,
}

impl RawTag {
    /// Строковое значение SNBT.
    pub fn string(value: impl Into<String>) -> Self {
        Self::String(value.into())
    }

    /// Целое (int) значение SNBT.
    pub fn int(value: i32) -> Self {
        Self::Int(value)
    }

    /// Список значений SNBT.
    pub fn list(values: Vec<RawTag>) -> Self {
        Self::List(values)
    }

    /// Вложенный compound SNBT.
    pub fn compound(compound: RawCompound) -> Self {
        Self::Compound(compound)
    }

    /// Комментарий внутри списка SNBT (вместе с маркером `//` или `#`).
    pub fn comment(text: impl Into<String>) -> Self {
        Self::Comment(text.into())
    }

    /// Значение `null`/`end` SNBT.
    pub fn end() -> Self {
        Self::End
    }
}

/// Запись упорядоченного compound: поле или комментарий.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RawEntry {
    /// Поле `key: value`.
    Field { key: String, value: RawTag },
    /// Комментарий целиком, включая маркер (`//` или `#`): FixPack сохраняет
    /// комментарии и воспроизводит их при записи (игра их вырезает).
    Comment(String),
}

/// Упорядоченное представление SNBT-compound (Vec, а не map).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawCompound {
    /// Записи в исходном порядке: поля и комментарии.
    pub entries: Vec<RawEntry>,
}

impl RawCompound {
    /// Пустой compound.
    pub fn new() -> Self {
        Self::default()
    }

    /// Добавляет поле в конец.
    pub fn push_field(&mut self, key: impl Into<String>, value: RawTag) {
        self.entries.push(RawEntry::Field {
            key: key.into(),
            value,
        });
    }

    /// Добавляет комментарий (вместе с маркером `//` или `#`) в конец.
    pub fn push_comment(&mut self, text: impl Into<String>) {
        self.entries.push(RawEntry::Comment(text.into()));
    }

    /// Строит compound с одним полем (удобно для тестов и сборки).
    pub fn with_field(mut self, key: impl Into<String>, value: RawTag) -> Self {
        self.push_field(key, value);
        self
    }

    /// Добавляет комментарий и возвращает compound (цепочка сборки).
    pub fn with_comment(mut self, text: impl Into<String>) -> Self {
        self.push_comment(text);
        self
    }

    /// Первое значение поля по ключу.
    pub fn get(&self, key: &str) -> Option<&RawTag> {
        self.entries.iter().find_map(|entry| match entry {
            RawEntry::Field {
                key: entry_key,
                value,
            } if entry_key == key => Some(value),
            _ => None,
        })
    }

    /// Число записей (полей и комментариев).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Пуст ли compound.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Текст квеста/главы: inline-строки из SNBT (1.20.x) либо ключ lang (1.21.x).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestText {
    /// Inline-значение из файла: одна строка или список строк.
    Inline(Vec<String>),
    /// Ключ локализации, например `quest.<HEX>.title`.
    LangKey(String),
}

impl QuestText {
    /// Inline-текст из одной строки.
    pub fn line(text: impl Into<String>) -> Self {
        Self::Inline(vec![text.into()])
    }

    /// Inline-текст из нескольких строк.
    pub fn lines(lines: Vec<String>) -> Self {
        Self::Inline(lines)
    }

    /// Ссылка на ключ локализации.
    pub fn lang_key(key: impl Into<String>) -> Self {
        Self::LangKey(key.into())
    }
}

/// Значение записи файла локализации: строка или список строк.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LangValue {
    String(String),
    List(Vec<String>),
}

/// Запись файла локализации: комментарий или ключ со значением.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LangEntry {
    /// Комментарий целиком, включая маркер (`//` или `#`).
    Comment(String),
    Field {
        key: String,
        value: LangValue,
    },
}

/// Исходный список строк значения `lang` с комментариями между строками.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LangRawList {
    pub key: String,
    pub items: Vec<RawTag>,
}

/// Файл локализации `lang/<locale>.snbt` (1.21.x): упорядоченные записи с
/// сохранением комментариев.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LangFile {
    /// Локаль без `.snbt`, например `en_us`.
    pub locale: String,
    /// Записи в исходном порядке: поля и комментарии.
    pub entries: Vec<LangEntry>,
    /// Исходные списки строк (для splice-сохранения комментариев внутри них).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_lists: Vec<LangRawList>,
}

impl LangFile {
    pub fn new(locale: impl Into<String>) -> Self {
        Self {
            locale: locale.into(),
            entries: Vec::new(),
            raw_lists: Vec::new(),
        }
    }

    /// Исходный список строк ключа (с комментариями) для splice при записи.
    pub fn raw_list(&self, key: &str) -> Option<&[RawTag]> {
        self.raw_lists
            .iter()
            .find(|list| list.key == key)
            .map(|list| list.items.as_slice())
    }

    /// Запоминает исходный список строк ключа.
    pub fn set_raw_list(&mut self, key: impl Into<String>, items: Vec<RawTag>) {
        let key = key.into();
        if let Some(list) = self.raw_lists.iter_mut().find(|list| list.key == key) {
            list.items = items;
        } else {
            self.raw_lists.push(LangRawList { key, items });
        }
    }

    /// Первое значение ключа.
    pub fn get(&self, key: &str) -> Option<&LangValue> {
        self.entries.iter().find_map(|entry| match entry {
            LangEntry::Field {
                key: entry_key,
                value,
            } if entry_key == key => Some(value),
            _ => None,
        })
    }

    /// Строковое значение ключа (для `title`/`quest_subtitle`).
    pub fn get_string(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            LangValue::String(text) => Some(text),
            LangValue::List(_) => None,
        }
    }

    /// Список строк значения ключа (для `quest_desc`/`chapter_subtitle`).
    pub fn get_list(&self, key: &str) -> Option<&[String]> {
        match self.get(key)? {
            LangValue::List(lines) => Some(lines),
            LangValue::String(_) => None,
        }
    }

    /// Устанавливает строковое значение ключа, сохраняя позицию и порядок
    /// остальных записей; новый ключ добавляется в конец.
    pub fn set_string(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.set_value(key.into(), LangValue::String(value.into()));
    }

    /// Устанавливает значение-список строк.
    pub fn set_list(&mut self, key: impl Into<String>, lines: Vec<String>) {
        self.set_value(key.into(), LangValue::List(lines));
    }

    /// Удаляет запись ключа (и связанный исходный raw-список, если есть),
    /// возвращает `true`, если запись была удалена.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(
            |entry| !matches!(entry, LangEntry::Field { key: entry_key, .. } if entry_key == key),
        );
        self.raw_lists.retain(|list| list.key != key);
        self.entries.len() != before
    }

    /// Устанавливает значение ключа (строка или список).
    pub fn set_value(&mut self, key: String, value: LangValue) {
        for entry in &mut self.entries {
            if let LangEntry::Field {
                key: entry_key,
                value: entry_value,
            } = entry
            {
                if entry_key == &key {
                    *entry_value = value;
                    return;
                }
            }
        }
        self.entries.push(LangEntry::Field { key, value });
    }
}

/// Поле квеста, для которого строится ключ локализации 1.21.x.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestTextField {
    Title,
    Subtitle,
    Description,
}

impl QuestTextField {
    /// Ключ `quest.<HEX>.title` / `quest_subtitle` / `quest_desc`.
    pub fn lang_key(self, id: &HexId) -> String {
        let suffix = match self {
            QuestTextField::Title => "title",
            QuestTextField::Subtitle => "quest_subtitle",
            QuestTextField::Description => "quest_desc",
        };
        format!("quest.{}.{}", id.canonical(), suffix)
    }
}

/// Значение предмета в задаче или награде; поддерживает оба профиля SNBT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemStackValue {
    /// Строка `"namespace:id"` (1.20.x).
    Id(String),
    /// Compound 1.20.x: `{ id, Count, tag }`.
    LegacyCompound {
        id: String,
        count: Option<i32>,
        tag: Option<RawTag>,
    },
    /// Compound 1.21.x: `{ id, count, components }`.
    Components {
        id: String,
        count: Option<i32>,
        components: Option<RawTag>,
    },
}

/// Поля item-задачи обоих профилей (1.20.x и 1.21.x).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemTaskFields {
    /// Поле `item`: строка `ns:id` (1.20.x) или compound предмета.
    pub item: Option<ItemStackValue>,
    /// Количество в задаче (NBT long, отдельно от стека); в JSON — строка.
    #[serde(with = "long_serde::opt")]
    pub count: Option<i64>,
    /// Тристат `consume_items` (1.20.x).
    pub consume_items: Option<bool>,
    /// Тристат `only_from_crafting` (1.20.x).
    pub only_from_crafting: Option<bool>,
    /// Тристат `match_nbt` (1.20.x).
    pub match_nbt: Option<bool>,
    /// `weak_nbt_match` (1.20.x).
    pub weak_nbt_match: Option<bool>,
    /// Режим сравнения компонентов (1.21.x, например `"strict"`).
    pub match_components: Option<String>,
    /// Задача доступна только на экране задач (`task_screen_only`, обе ветки).
    pub task_screen_only: Option<bool>,
}

/// Тип задачи FTB Quests; неизвестный тип сохраняется строкой и сырым узлом.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestTaskKind {
    Item,
    Custom,
    Xp,
    Dimension,
    Stat,
    Kill,
    Location,
    Checkmark,
    Advancement,
    Observation,
    Biome,
    Structure,
    Gamestage,
    Fluid,
    Interaction,
    /// Энергия Forge/NeoForge (`forge_energy`, платформенная регистрация).
    #[serde(rename = "forge_energy")]
    ForgeEnergy,
    /// Энергия Tech Reborn (`tech_reborn_energy`, платформенная регистрация Fabric).
    #[serde(rename = "tech_reborn_energy")]
    TechRebornEnergy,
    Unknown(String),
}

impl QuestTaskKind {
    /// Разбирает значение поля `type` (имена FTB Quests); неизвестное — `Unknown`.
    pub fn from_type_name(name: &str) -> Self {
        match name {
            "item" => Self::Item,
            "custom" => Self::Custom,
            "xp" => Self::Xp,
            "dimension" => Self::Dimension,
            "stat" => Self::Stat,
            "kill" => Self::Kill,
            "location" => Self::Location,
            "checkmark" => Self::Checkmark,
            "advancement" => Self::Advancement,
            "observation" => Self::Observation,
            "biome" => Self::Biome,
            "structure" => Self::Structure,
            "gamestage" => Self::Gamestage,
            "fluid" => Self::Fluid,
            "interaction" => Self::Interaction,
            "forge_energy" => Self::ForgeEnergy,
            "tech_reborn_energy" => Self::TechRebornEnergy,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// Имя типа для записи в SNBT.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Item => "item",
            Self::Custom => "custom",
            Self::Xp => "xp",
            Self::Dimension => "dimension",
            Self::Stat => "stat",
            Self::Kill => "kill",
            Self::Location => "location",
            Self::Checkmark => "checkmark",
            Self::Advancement => "advancement",
            Self::Observation => "observation",
            Self::Biome => "biome",
            Self::Structure => "structure",
            Self::Gamestage => "gamestage",
            Self::Fluid => "fluid",
            Self::Interaction => "interaction",
            Self::ForgeEnergy => "forge_energy",
            Self::TechRebornEnergy => "tech_reborn_energy",
            Self::Unknown(name) => name,
        }
    }

    /// Русская подпись типа для UI.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Item => "Предмет",
            Self::Custom => "Другое",
            Self::Xp => "Опыт",
            Self::Dimension => "Измерение",
            Self::Stat => "Статистика",
            Self::Kill => "Убийство",
            Self::Location => "Локация",
            Self::Checkmark => "Отметка",
            Self::Advancement => "Достижение",
            Self::Observation => "Наблюдение",
            Self::Biome => "Биом",
            Self::Structure => "Структура",
            Self::Gamestage => "Стадия игры",
            Self::Fluid => "Жидкость",
            Self::Interaction => "Взаимодействие",
            Self::ForgeEnergy => "Энергия Forge",
            Self::TechRebornEnergy => "Энергия Tech Reborn",
            Self::Unknown(_) => "Неизвестный тип",
        }
    }

    /// Известен ли тип (неизвестные не редактируются, raw сохраняется).
    pub fn is_known(&self) -> bool {
        !matches!(self, Self::Unknown(_))
    }
}

/// Задача квеста: id, тип, общие/типоспецифичные поля и исходный узел.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestTask {
    pub id: HexId,
    /// Тип задачи (`type` в SNBT).
    pub kind: QuestTaskKind,
    /// Общее поле `optional_task` для всех типов задач.
    pub optional_task: Option<bool>,
    /// Поля item-задачи; `None` для остальных типов.
    pub item: Option<ItemTaskFields>,
    /// Простые поля типов xp/kill/stat (`value`, NBT long).
    #[serde(with = "long_serde::opt")]
    pub value: Option<i64>,
    /// `points` задачи xp.
    pub points: Option<bool>,
    /// `entity` задачи kill.
    pub entity: Option<String>,
    /// `dimension` задачи dimension.
    pub dimension: Option<String>,
    /// `stat` задачи stat.
    pub stat: Option<String>,
    /// `advancement`/`criterion` задачи advancement.
    pub advancement: Option<String>,
    pub criterion: Option<String>,
    /// `biome` задачи biome.
    pub biome: Option<String>,
    /// `structure` задачи structure.
    pub structure: Option<String>,
    /// `stage` задачи gamestage.
    pub stage: Option<String>,
    /// Исходный узел задачи; для `Unknown` не редактируется и сохраняется как есть.
    pub raw: RawCompound,
}

/// Тип награды FTB Quests; неизвестный тип сохраняется строкой и сырым узлом.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestRewardKind {
    Item,
    Choice,
    AllTable,
    Random,
    Loot,
    Command,
    Custom,
    Xp,
    XpLevels,
    Advancement,
    Toast,
    Gamestage,
    Currency,
    Unknown(String),
}

impl QuestRewardKind {
    /// Разбирает значение поля `type`; неизвестное — `Unknown`.
    pub fn from_type_name(name: &str) -> Self {
        match name {
            "item" => Self::Item,
            "choice" => Self::Choice,
            "all_table" => Self::AllTable,
            "random" => Self::Random,
            "loot" => Self::Loot,
            "command" => Self::Command,
            "custom" => Self::Custom,
            "xp" => Self::Xp,
            "xp_levels" => Self::XpLevels,
            "advancement" => Self::Advancement,
            "toast" => Self::Toast,
            "gamestage" => Self::Gamestage,
            "currency" => Self::Currency,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// Имя типа для записи в SNBT.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Item => "item",
            Self::Choice => "choice",
            Self::AllTable => "all_table",
            Self::Random => "random",
            Self::Loot => "loot",
            Self::Command => "command",
            Self::Custom => "custom",
            Self::Xp => "xp",
            Self::XpLevels => "xp_levels",
            Self::Advancement => "advancement",
            Self::Toast => "toast",
            Self::Gamestage => "gamestage",
            Self::Currency => "currency",
            Self::Unknown(name) => name,
        }
    }

    /// Русская подпись типа для UI.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Item => "Предмет",
            Self::Choice => "Выбор",
            Self::AllTable => "Вся таблица",
            Self::Random => "Случайная награда",
            Self::Loot => "Лут",
            Self::Command => "Команда",
            Self::Custom => "Другое",
            Self::Xp => "Опыт",
            Self::XpLevels => "Уровни опыта",
            Self::Advancement => "Достижение",
            Self::Toast => "Уведомление",
            Self::Gamestage => "Стадия игры",
            Self::Currency => "Валюта",
            Self::Unknown(_) => "Неизвестный тип",
        }
    }

    /// Известен ли тип (неизвестные не редактируются, raw сохраняется).
    pub fn is_known(&self) -> bool {
        !matches!(self, Self::Unknown(_))
    }
}

/// Награда квеста: id, тип, поля и исходный узел.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestReward {
    pub id: HexId,
    /// Тип награды (`type` в SNBT).
    pub kind: QuestRewardKind,
    /// Предмет награды (строка 1.20.x или compound 1.21.x).
    pub item: Option<ItemStackValue>,
    #[serde(with = "long_serde::opt")]
    pub count: Option<i64>,
    #[serde(with = "long_serde::opt")]
    pub random_bonus: Option<i64>,
    #[serde(with = "long_serde::opt")]
    pub xp: Option<i64>,
    /// Ссылка на таблицу наград (`table_id`, NBT long).
    pub table_id: Option<TableRef>,
    pub command: Option<String>,
    pub weight: Option<f64>,
    /// Тристат `team_reward` (общее поле награды).
    pub team_reward: Option<bool>,
    /// Режим автополучения (`auto`, `RewardAutoClaim.id`).
    pub auto: Option<String>,
    pub exclude_from_claim_all: Option<bool>,
    pub ignore_reward_blocking: Option<bool>,
    /// 1.21.x: отключить размытие экрана награды.
    pub disable_reward_screen_blur: Option<bool>,
    /// `xp_levels` награды xp_levels.
    #[serde(with = "long_serde::opt")]
    pub xp_levels: Option<i64>,
    /// `description` награды toast.
    pub description: Option<String>,
    /// `stage`/`remove` награды gamestage.
    pub stage: Option<String>,
    pub stage_remove: Option<bool>,
    /// `advancement`/`criterion` награды advancement.
    pub advancement: Option<String>,
    pub criterion: Option<String>,
    /// Исходный узел награды; для `Unknown` не редактируется и сохраняется как есть.
    pub raw: RawCompound,
}

/// Квест внутри главы.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quest {
    pub id: HexId,
    pub x: f64,
    pub y: f64,
    pub shape: Option<String>,
    /// Заголовок: inline (1.20.x) или ключ lang (1.21.x).
    pub title: Option<QuestText>,
    /// Подзаголовок: inline (1.20.x) или ключ lang (1.21.x).
    pub subtitle: Option<QuestText>,
    /// Описание: inline (1.20.x) или ключ lang (1.21.x).
    pub description: Option<QuestText>,
    pub icon: Option<ItemStackValue>,
    pub guide_page: Option<String>,
    /// Тристат `disable_recipe_mod` (1.21.x; в 1.20.x в файл не пишется).
    pub disable_recipe_mod: Option<bool>,
    pub hide_dependency_lines: Option<bool>,
    pub hide_dependent_lines: Option<bool>,
    pub min_required_dependencies: Option<i32>,
    /// Зависимости (hex-id; legacy int-array тоже встречается).
    pub dependencies: Vec<QuestRef>,
    pub dependency_requirement: Option<String>,
    pub hide_until_deps_visible: Option<bool>,
    pub hide_until_deps_complete: Option<bool>,
    pub hide_text_until_complete: Option<bool>,
    pub size: Option<f64>,
    pub icon_scale: Option<f64>,
    pub optional: Option<bool>,
    pub min_width: Option<i32>,
    pub can_repeat: Option<bool>,
    pub invisible: Option<bool>,
    /// Счётчик задач (`invisible_until_tasks`, int, обе ветки), не флаг.
    pub invisible_until_tasks: Option<i32>,
    pub ignore_reward_blocking: Option<bool>,
    pub progression_mode: Option<String>,
    pub hide_details_until_startable: Option<bool>,
    pub require_sequential_tasks: Option<bool>,
    pub max_completable_dependents: Option<i32>,
    pub hide_lock_icon: Option<bool>,
    pub repeat_cooldown: Option<i32>,
    pub tasks: Vec<QuestTask>,
    pub rewards: Vec<QuestReward>,
    /// Исходный узел квеста: неизвестные поля и комментарии сохраняются как есть.
    pub raw: RawCompound,
}

/// Связь квеста между главами (хранится в `quest_links` файла главы).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestLink {
    pub id: HexId,
    /// Целевой квест (`linked_quest`).
    pub linked_quest: QuestRef,
    /// Исходный узел связи (координаты, форма, размер и прочие поля).
    pub raw: RawCompound,
}

/// Изображение главы; в 1.21.x имеет собственный id и входит в `questObjectMap`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterImage {
    /// Глобальный id изображения (1.21.x); `None` для 1.20.x, где id у изображений нет.
    pub id: Option<HexId>,
    /// Строка ресурса изображения (`image`).
    pub image: Option<String>,
    /// Координаты и размер в единицах сетки главы.
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// Исходный узел изображения (поворот, действия клика, неизвестные поля и комментарии).
    pub raw: RawCompound,
}

/// Глава книги квестов (один файл `chapters/<filename>.snbt`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    pub id: HexId,
    /// Имя файла главы без `.snbt` (произвольное, НЕ id).
    pub filename: String,
    /// Группа глав; пустая строка — группа по умолчанию.
    pub group: GroupRef,
    pub order_index: i32,
    pub title: Option<QuestText>,
    pub subtitle: Option<QuestText>,
    pub icon: Option<ItemStackValue>,
    pub always_invisible: Option<bool>,
    pub default_quest_shape: Option<String>,
    pub default_quest_size: Option<f64>,
    pub default_hide_dependency_lines: Option<bool>,
    /// Изображения главы (id в 1.21.x + исходный узел).
    pub images: Vec<ChapterImage>,
    pub default_min_width: Option<i32>,
    pub progression_mode: Option<String>,
    pub consume_items: Option<bool>,
    pub hide_quest_details_until_startable: Option<bool>,
    pub hide_quest_until_deps_visible: Option<bool>,
    pub hide_quest_until_deps_complete: Option<bool>,
    pub default_repeatable_quest: Option<bool>,
    pub require_sequential_tasks: Option<bool>,
    pub autofocus_id: Option<QuestRef>,
    pub quests: Vec<Quest>,
    /// Связи квестов между главами (внутри этого файла главы).
    pub quest_links: Vec<QuestLink>,
    /// Исходный узел главы: неизвестные поля и комментарии сохраняются как есть.
    pub raw: RawCompound,
}

/// Группа глав из `chapter_groups.snbt`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterGroup {
    pub id: HexId,
    pub title: Option<QuestText>,
    /// Исходный узел группы: неизвестные поля и комментарии сохраняются как есть.
    pub raw: RawCompound,
}

/// Запись упорядоченной карты `default_reward_team_by_type` (1.21.x).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewardTeamByTypeEntry {
    /// Ключ карты — id типа награды (ResourceLocation, например `ftbquests:item`).
    pub reward_type: String,
    /// Флаг команды для этого типа награды.
    pub team_reward: bool,
}

/// Настройки по умолчанию из `data.snbt`. Поля `Option`, чтобы отличать
/// отсутствие поля в файле от значения по умолчанию.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestDefaults {
    pub default_reward_team: Option<bool>,
    pub default_consume_items: Option<bool>,
    /// Строка-режим `RewardAutoClaim.id` (обе ветки).
    pub default_autoclaim_rewards: Option<String>,
    pub default_quest_shape: Option<String>,
    pub default_quest_disable_jei: Option<bool>,
    pub emergency_items: Option<Vec<RawTag>>,
    /// Задержка аварийных предметов (`emergency_items_cooldown`, int, обе ветки).
    pub emergency_items_cooldown: Option<i32>,
    pub drop_loot_crates: Option<bool>,
    /// Compound весов (`loot_crate_no_drop`, обе ветки).
    pub loot_crate_no_drop: Option<RawCompound>,
    pub disable_gui: Option<bool>,
    pub grid_scale: Option<f64>,
    pub pause_game: Option<bool>,
    pub lock_message: Option<String>,
    pub progression_mode: Option<String>,
    pub detection_delay: Option<i32>,
    pub drop_book_on_death: Option<bool>,
    pub show_lock_icons: Option<bool>,
    pub hide_excluded_quests: Option<bool>,
    /// 1.21.x: compound-карта `default_reward_team_by_type` (порядок записей сохраняется).
    pub default_reward_team_by_type: Option<Vec<RewardTeamByTypeEntry>>,
    /// 1.21.x: запасная локаль переводов.
    pub fallback_locale: Option<String>,
    /// 1.21.x: проверка зависимостей при загрузке.
    pub verify_on_load: Option<bool>,
    /// 1.21.x: подавить автополучение всех наград.
    pub suppress_all_autoclaiming: Option<bool>,
    /// 1.21.x: визуальные пресеты (compound-карта).
    pub presets: Option<RawTag>,
    /// 1.21.x: пресет по умолчанию.
    pub preset: Option<String>,
}

/// Профиль книги: ветка формата FTB Quests, определяющая правила новых полей.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestBookProfile {
    /// 1.20.x: inline-тексты в файлах; item stack — строка или `{ id, Count, tag }`.
    Legacy,
    /// 1.21.x: тексты через `lang/`; item stack — `{ id, count, components }`.
    Modern,
}

/// Книга квестов FTB Quests целиком.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestBook {
    /// Версия формата SNBT (`version` в `data.snbt`, обычно 13).
    pub version: i32,
    /// Профиль ветки (1.20.x / 1.21.x) для правил создания новых значений.
    pub profile: QuestBookProfile,
    /// Настройки по умолчанию из `data.snbt`.
    pub defaults: QuestDefaults,
    /// Группы глав (`chapter_groups.snbt`).
    pub chapter_groups: Vec<ChapterGroup>,
    /// Главы с квестами (`chapters/<filename>.snbt`).
    pub chapters: Vec<Chapter>,
    /// Таблицы наград (`reward_tables/<filename>.snbt`).
    pub reward_tables: Vec<RewardTable>,
    /// Файлы локализации `lang/<locale>.snbt` (1.21.x).
    pub translations: Vec<LangFile>,
    /// Неизвестные поля `data.snbt` и комментарии.
    pub raw: RawCompound,
}

impl QuestBook {
    /// Все id объектов книги в порядке обхода (группы, главы, изображения глав,
    /// связи, квесты, задачи, награды, таблицы наград и их записи).
    pub fn object_ids(&self) -> Vec<&HexId> {
        let mut ids = Vec::new();
        for group in &self.chapter_groups {
            ids.push(&group.id);
        }
        for chapter in &self.chapters {
            ids.push(&chapter.id);
            for image in &chapter.images {
                if let Some(id) = &image.id {
                    ids.push(id);
                }
            }
            for link in &chapter.quest_links {
                ids.push(&link.id);
            }
            for quest in &chapter.quests {
                ids.push(&quest.id);
                for task in &quest.tasks {
                    ids.push(&task.id);
                }
                for reward in &quest.rewards {
                    ids.push(&reward.id);
                }
            }
        }
        for table in &self.reward_tables {
            ids.push(&table.id);
            for entry in &table.rewards {
                if let Some(id) = &entry.id {
                    ids.push(id);
                }
            }
        }
        ids
    }

    /// Id, встречающиеся в книге более одного раза (коллизии в рамках книги).
    pub fn duplicate_ids(&self) -> Vec<HexId> {
        let mut seen = HashSet::new();
        let mut duplicates = Vec::new();
        for id in self.object_ids() {
            if !seen.insert(id) && !duplicates.contains(id) {
                duplicates.push(id.clone());
            }
        }
        duplicates
    }

    /// Множество занятых id книги (для `generate_hex_id`), регистронезависимое,
    /// включая таблицы наград и их записи.
    pub fn occupied_ids(&self) -> HashSet<HexId> {
        self.object_ids().into_iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(value: u64) -> HexId {
        HexId::from_u64(value)
    }

    fn sample_task(id: HexId, kind: QuestTaskKind) -> QuestTask {
        QuestTask {
            id,
            kind,
            optional_task: None,
            item: None,
            value: None,
            points: None,
            entity: None,
            dimension: None,
            stat: None,
            advancement: None,
            criterion: None,
            biome: None,
            structure: None,
            stage: None,
            raw: RawCompound::new()
                .with_comment("// task comment")
                .with_field("custom_flag", RawTag::Int(7)),
        }
    }

    fn sample_reward(id: HexId, kind: QuestRewardKind) -> QuestReward {
        QuestReward {
            id,
            kind,
            item: None,
            count: None,
            random_bonus: None,
            xp: None,
            table_id: None,
            command: None,
            weight: None,
            team_reward: None,
            auto: None,
            exclude_from_claim_all: None,
            ignore_reward_blocking: None,
            disable_reward_screen_blur: None,
            xp_levels: None,
            description: None,
            stage: None,
            stage_remove: None,
            advancement: None,
            criterion: None,
            raw: RawCompound::new()
                .with_comment("# reward comment")
                .with_field("extra", RawTag::string("keep")),
        }
    }

    fn sample_book() -> QuestBook {
        let group_id = hex(0x10);
        let chapter_id = hex(0x20);
        let quest_id = hex(0x30);

        let item_task = QuestTask {
            id: hex(0x3001),
            kind: QuestTaskKind::Item,
            optional_task: Some(false),
            item: Some(ItemTaskFields {
                item: Some(ItemStackValue::Id("minecraft:stone".to_string())),
                count: Some(64),
                consume_items: Some(true),
                only_from_crafting: None,
                match_nbt: Some(false),
                weak_nbt_match: None,
                match_components: None,
                task_screen_only: Some(false),
            }),
            value: None,
            points: None,
            entity: None,
            dimension: None,
            stat: None,
            advancement: None,
            criterion: None,
            biome: None,
            structure: None,
            stage: None,
            raw: RawCompound::new().with_field("count", RawTag::Long(64)),
        };

        let item_reward = QuestReward {
            id: hex(0x4001),
            kind: QuestRewardKind::Item,
            item: Some(ItemStackValue::Components {
                id: "minecraft:diamond".to_string(),
                count: Some(1),
                components: Some(RawTag::compound(
                    RawCompound::new().with_field("ftbquests:icon", RawTag::string("diamond")),
                )),
            }),
            count: Some(4),
            random_bonus: None,
            xp: None,
            table_id: None,
            command: None,
            weight: Some(1.0),
            team_reward: Some(false),
            auto: Some("disabled".to_string()),
            exclude_from_claim_all: Some(false),
            ignore_reward_blocking: None,
            disable_reward_screen_blur: Some(true),
            xp_levels: None,
            description: None,
            stage: None,
            stage_remove: None,
            advancement: None,
            criterion: None,
            raw: RawCompound::new(),
        };

        let quest = Quest {
            id: quest_id.clone(),
            x: 1.5,
            y: -2.0,
            shape: Some("square".to_string()),
            title: Some(QuestText::line("Start")),
            subtitle: Some(QuestText::lang_key(
                QuestTextField::Subtitle.lang_key(&quest_id),
            )),
            description: Some(QuestText::lines(vec![
                "Line 1".to_string(),
                "Line 2".to_string(),
            ])),
            icon: Some(ItemStackValue::Id("minecraft:book".to_string())),
            guide_page: None,
            disable_recipe_mod: Some(true),
            hide_dependency_lines: Some(false),
            hide_dependent_lines: None,
            min_required_dependencies: Some(0),
            dependencies: vec![
                QuestRef::parse_hex("00000000000000AB"),
                QuestRef::from_legacy_number(123),
            ],
            dependency_requirement: Some("one_completed".to_string()),
            hide_until_deps_visible: None,
            hide_until_deps_complete: Some(true),
            hide_text_until_complete: None,
            size: Some(1.25),
            icon_scale: Some(1.0),
            optional: None,
            min_width: None,
            can_repeat: Some(false),
            invisible: Some(true),
            invisible_until_tasks: Some(2),
            ignore_reward_blocking: None,
            progression_mode: Some("flexible".to_string()),
            hide_details_until_startable: None,
            require_sequential_tasks: None,
            max_completable_dependents: None,
            hide_lock_icon: None,
            repeat_cooldown: Some(600),
            tasks: vec![
                item_task,
                sample_task(hex(0x3002), QuestTaskKind::Unknown("mod_task".to_string())),
            ],
            rewards: vec![
                item_reward,
                sample_reward(
                    hex(0x4002),
                    QuestRewardKind::Unknown("mod_reward".to_string()),
                ),
            ],
            raw: RawCompound::new()
                .with_comment("// quest comment")
                .with_field("tags", RawTag::List(vec![RawTag::string("intro")])),
        };

        let chapter = Chapter {
            id: chapter_id,
            filename: "getting_started".to_string(),
            group: GroupRef::from_hex(group_id.clone()),
            order_index: 0,
            title: Some(QuestText::line("Getting Started")),
            subtitle: None,
            icon: Some(ItemStackValue::Id("minecraft:book".to_string())),
            always_invisible: Some(false),
            default_quest_shape: Some("square".to_string()),
            default_quest_size: Some(1.5),
            default_hide_dependency_lines: Some(false),
            images: vec![ChapterImage {
                id: Some(hex(0x6001)),
                image: Some("bg.png".to_string()),
                x: None,
                y: None,
                width: None,
                height: None,
                raw: RawCompound::new().with_field("image", RawTag::string("bg.png")),
            }],
            default_min_width: Some(180),
            progression_mode: Some("flexible".to_string()),
            consume_items: Some(false),
            hide_quest_details_until_startable: None,
            hide_quest_until_deps_visible: None,
            hide_quest_until_deps_complete: Some(false),
            default_repeatable_quest: Some(false),
            require_sequential_tasks: None,
            autofocus_id: Some(QuestRef::from_hex(quest_id)),
            quests: vec![quest],
            quest_links: vec![QuestLink {
                id: hex(0x5001),
                linked_quest: QuestRef::parse_hex("0000000000000030"),
                raw: RawCompound::new()
                    .with_field("x", RawTag::Double(8.0))
                    .with_field("y", RawTag::Double(0.0)),
            }],
            raw: RawCompound::new()
                .with_comment("// chapter comment")
                .with_field("unknown_chapter_field", RawTag::Byte(1)),
        };

        let group = ChapterGroup {
            id: group_id,
            title: Some(QuestText::line("Main")),
            raw: RawCompound::new().with_field("tags", RawTag::List(Vec::new())),
        };

        let mut raw_defaults = RawCompound::new();
        raw_defaults.push_comment("// data.snbt comment");
        raw_defaults.push_field("unknown_global", RawTag::string("value"));

        QuestBook {
            version: QUEST_BOOK_FORMAT_VERSION,
            profile: QuestBookProfile::Modern,
            defaults: QuestDefaults {
                default_reward_team: Some(true),
                default_consume_items: Some(false),
                default_autoclaim_rewards: Some("disabled".to_string()),
                default_quest_shape: Some("square".to_string()),
                emergency_items_cooldown: Some(300),
                loot_crate_no_drop: Some(
                    RawCompound::new().with_field("passive", RawTag::Int(4000)),
                ),
                grid_scale: Some(0.5),
                progression_mode: Some("flexible".to_string()),
                default_reward_team_by_type: Some(vec![
                    RewardTeamByTypeEntry {
                        reward_type: "ftbquests:item".to_string(),
                        team_reward: true,
                    },
                    RewardTeamByTypeEntry {
                        reward_type: "ftbquests:xp".to_string(),
                        team_reward: false,
                    },
                ]),
                ..QuestDefaults::default()
            },
            chapter_groups: vec![group],
            chapters: vec![chapter],
            reward_tables: Vec::new(),
            translations: Vec::new(),
            raw: raw_defaults,
        }
    }

    #[test]
    fn raw_compound_keeps_entry_order_and_comments() {
        let compound = RawCompound::new()
            .with_field("beta", RawTag::Int(2))
            .with_comment("// keep me")
            .with_field("alpha", RawTag::string("value"))
            .with_comment("# hash comment");

        assert_eq!(compound.len(), 4);
        assert_eq!(
            compound.entries[0],
            RawEntry::Field {
                key: "beta".to_string(),
                value: RawTag::Int(2),
            }
        );
        assert_eq!(
            compound.entries[1],
            RawEntry::Comment("// keep me".to_string())
        );
        assert_eq!(
            compound.entries[2],
            RawEntry::Field {
                key: "alpha".to_string(),
                value: RawTag::String("value".to_string()),
            }
        );
        assert_eq!(
            compound.entries[3],
            RawEntry::Comment("# hash comment".to_string())
        );
        assert_eq!(compound.get("beta"), Some(&RawTag::Int(2)));
        assert_eq!(
            compound.get("alpha"),
            Some(&RawTag::String("value".to_string()))
        );
        assert!(compound.get("missing").is_none());
        assert!(!compound.is_empty());
    }

    #[test]
    fn raw_compound_preserves_nested_values_and_scalar_types() {
        let nested = RawCompound::new()
            .with_field("double", RawTag::Double(1.5))
            .with_field("float", RawTag::Float(2.5))
            .with_field("ints", RawTag::IntArray(vec![1, 2, 3]))
            .with_field("bytes", RawTag::ByteArray(vec![1, 2]))
            .with_field("longs", RawTag::LongArray(vec![1, 2, 3]));
        let first = RawCompound::new().with_field("name", RawTag::string("first"));
        let second = RawCompound::new().with_field("name", RawTag::string("second"));
        let list = RawTag::list(vec![
            RawTag::compound(nested.clone()),
            RawTag::compound(first.clone()),
            RawTag::compound(second.clone()),
        ]);

        assert_eq!(nested.get("double"), Some(&RawTag::Double(1.5)));
        assert_eq!(nested.get("float"), Some(&RawTag::Float(2.5)));
        assert_eq!(nested.get("ints"), Some(&RawTag::IntArray(vec![1, 2, 3])));
        assert_eq!(nested.get("bytes"), Some(&RawTag::ByteArray(vec![1, 2])));
        assert_eq!(nested.get("longs"), Some(&RawTag::LongArray(vec![1, 2, 3])));
        assert_eq!(
            list,
            RawTag::List(vec![
                RawTag::Compound(nested),
                RawTag::Compound(first),
                RawTag::Compound(second),
            ])
        );
    }

    #[test]
    fn raw_list_keeps_comments_and_end_markers() {
        let end_list = RawTag::List(vec![RawTag::end(), RawTag::End]);
        assert_eq!(end_list, RawTag::List(vec![RawTag::End, RawTag::End]));

        let int_list_with_comments = RawTag::List(vec![
            RawTag::comment("// inside int list"),
            RawTag::Int(1),
            RawTag::Int(2),
            RawTag::comment("# trailing"),
        ]);
        assert_eq!(
            int_list_with_comments,
            RawTag::List(vec![
                RawTag::Comment("// inside int list".to_string()),
                RawTag::Int(1),
                RawTag::Int(2),
                RawTag::Comment("# trailing".to_string()),
            ])
        );

        let compound = RawCompound::new()
            .with_field("marker", RawTag::end())
            .with_comment("// field end");
        assert_eq!(compound.get("marker"), Some(&RawTag::End));
    }

    #[test]
    fn energy_task_kinds_serialize_with_snbt_names() {
        for (kind, name) in [
            (QuestTaskKind::ForgeEnergy, "forge_energy"),
            (QuestTaskKind::TechRebornEnergy, "tech_reborn_energy"),
        ] {
            let serialized = serde_json::to_string(&kind).expect("serialize");
            assert_eq!(serialized, format!("\"{name}\""));
            let parsed: QuestTaskKind = serde_json::from_str(&serialized).expect("deserialize");
            assert_eq!(parsed, kind);
            assert_eq!(kind.as_str(), name);
        }
    }

    #[test]
    fn hex_id_validates_and_formats_canonically() {
        assert!(HexId::is_valid("0123456789ABCDEF"));
        assert!(HexId::is_valid("0123456789abcdef"));
        assert!(!HexId::is_valid(""));
        assert!(!HexId::is_valid("1234"));
        assert!(!HexId::is_valid("0123456789ABCDEF0"));
        assert!(!HexId::is_valid("0123456789ABCDEG"));

        let parsed = HexId::parse("00000000000000ab").expect("valid hex");
        assert_eq!(parsed.as_str(), "00000000000000ab");
        assert_eq!(parsed.canonical(), "00000000000000AB");
        assert_eq!(parsed.to_u64(), Some(0xAB));
        assert_eq!(HexId::from_u64(0xAB).as_str(), "00000000000000AB");
        assert_eq!(HexId::from_u64(u64::MAX).as_str(), "FFFFFFFFFFFFFFFF");
        assert!(HexId::parse("not-a-hex-id!!").is_none());

        let upper = HexId::parse("00000000000000AB").expect("valid hex");
        assert_eq!(parsed, upper);
        assert_eq!(
            HashSet::from([parsed.clone()]).contains(&upper),
            true,
            "HashSet должен быть регистронезависимым"
        );
        assert_eq!(parsed.cmp(&upper), Ordering::Equal);
    }

    #[test]
    fn generated_ids_are_deterministic_and_skip_collisions() {
        let empty = HashSet::new();
        let first = generate_hex_id("quest-1", &empty);
        assert_eq!(first, generate_hex_id("quest-1", &empty));
        assert!(HexId::is_valid(first.as_str()));
        assert_ne!(first, generate_hex_id("quest-2", &empty));

        let value = first.to_u64().expect("hex id");
        assert!(value > 1);
        assert!(value < 0x8000_0000_0000_0000);

        let mut existing = HashSet::new();
        existing.insert(first.clone());
        let next = generate_hex_id("quest-1", &existing);
        assert_ne!(next, first);
        assert!(!existing.contains(&next));
    }

    #[test]
    fn book_detects_duplicate_ids_and_lists_occupied_ids() {
        let mut book = sample_book();
        assert!(book.duplicate_ids().is_empty());
        assert!(book.occupied_ids().contains(&hex(0x30)));
        assert!(book.occupied_ids().contains(&hex(0x6001)));

        let duplicate_id = hex(0x20);
        let mut chapter = book.chapters[0].clone();
        chapter.id = duplicate_id.clone();
        chapter.quests.clear();
        chapter.quest_links.clear();
        chapter.images.clear();
        book.chapters.push(chapter);
        assert_eq!(book.duplicate_ids(), vec![duplicate_id]);

        // Дубль в другом регистре определяется как тот же id.
        book = sample_book();
        let lower_hex = "00000000000000ab";
        let upper_hex = "00000000000000AB";
        book.chapter_groups.push(ChapterGroup {
            id: HexId::parse(lower_hex).expect("hex"),
            title: None,
            raw: RawCompound::new(),
        });
        book.chapter_groups.push(ChapterGroup {
            id: HexId::parse(upper_hex).expect("hex"),
            title: None,
            raw: RawCompound::new(),
        });
        assert_eq!(book.duplicate_ids(), vec![HexId::from_u64(0xAB)]);
        assert!(book.occupied_ids().contains(&HexId::from_u64(0xAB)));

        // Занятый lowercase-id защищает генерацию от коллизии.
        let seed = "occupied-lowercase";
        let empty = HashSet::new();
        let candidate = generate_hex_id(seed, &empty);
        let lowercase = candidate.as_str().to_ascii_lowercase();
        let occupied = HashSet::from([HexId::parse(&lowercase).expect("hex")]);
        assert!(occupied.contains(&candidate));
        assert_ne!(generate_hex_id(seed, &occupied), candidate);
    }

    #[test]
    fn references_keep_typed_target_and_raw_text() {
        let hex_ref = QuestRef::parse_hex("00000000000000aB");
        assert_eq!(hex_ref.target, HexId::parse("00000000000000aB"));
        assert_eq!(hex_ref.raw, "00000000000000aB");

        let legacy = QuestRef::from_legacy_number(123_456_789);
        assert_eq!(legacy.raw, "123456789");
        assert_eq!(legacy.target, Some(HexId::from_u64(123_456_789)));

        let broken = QuestRef::parse_hex("not-a-hex");
        assert_eq!(broken.target, None);
        assert_eq!(broken.raw, "not-a-hex");

        assert_eq!(GroupRef::default_group(), GroupRef::default());
        assert_eq!(GroupRef::default_group().target, None);
        assert_eq!(GroupRef::default_group().raw, "");
        let named = GroupRef::parse_hex("1000000000000001");
        assert_eq!(named.target, HexId::parse("1000000000000001"));
        assert_eq!(named.raw, "1000000000000001");

        let table = TableRef::parse_long("5764607523034234881");
        assert_eq!(table.id, Some(5_764_607_523_034_234_881));
        assert_eq!(table.raw, "5764607523034234881");
        assert_eq!(TableRef::from_long(-1).id, Some(-1));
        let hex_table = TableRef::parse_hex("5000000000000001");
        assert_eq!(hex_table.id, Some(0x5000_0000_0000_0001));
        assert_eq!(hex_table.raw, "5000000000000001");
        assert_eq!(TableRef::parse_long("bad").id, None);
    }

    #[test]
    fn task_and_reward_kinds_roundtrip_names_and_unknowns() {
        let task_kind = QuestTaskKind::from_type_name("item");
        assert_eq!(task_kind, QuestTaskKind::Item);
        assert_eq!(task_kind.as_str(), "item");
        assert!(task_kind.is_known());
        let energy_kind = QuestTaskKind::from_type_name("forge_energy");
        assert_eq!(energy_kind, QuestTaskKind::ForgeEnergy);
        assert_eq!(energy_kind.as_str(), "forge_energy");
        assert!(energy_kind.is_known());
        assert_eq!(
            QuestTaskKind::from_type_name("tech_reborn_energy"),
            QuestTaskKind::TechRebornEnergy
        );
        let unknown_task = QuestTaskKind::from_type_name("mod_task");
        assert_eq!(unknown_task, QuestTaskKind::Unknown("mod_task".to_string()));
        assert_eq!(unknown_task.as_str(), "mod_task");
        assert!(!unknown_task.is_known());
        assert_eq!(unknown_task.label(), "Неизвестный тип");

        let reward_kind = QuestRewardKind::from_type_name("all_table");
        assert_eq!(reward_kind, QuestRewardKind::AllTable);
        assert_eq!(reward_kind.as_str(), "all_table");
        assert!(reward_kind.is_known());
        let unknown_reward = QuestRewardKind::from_type_name("mod_reward");
        assert_eq!(
            unknown_reward,
            QuestRewardKind::Unknown("mod_reward".to_string())
        );
        assert_eq!(unknown_reward.as_str(), "mod_reward");
        assert!(!unknown_reward.is_known());
        assert_eq!(unknown_reward.label(), "Неизвестный тип");
    }

    #[test]
    fn unknown_task_and_reward_keep_raw_node() {
        let task = sample_task(hex(0x3003), QuestTaskKind::Unknown("mod_task".to_string()));
        assert_eq!(task.kind.as_str(), "mod_task");
        assert_eq!(task.raw.len(), 2);
        assert_eq!(
            task.raw.entries[0],
            RawEntry::Comment("// task comment".to_string())
        );
        assert_eq!(task.raw.get("custom_flag"), Some(&RawTag::Int(7)));

        let reward = sample_reward(
            hex(0x4003),
            QuestRewardKind::Unknown("mod_reward".to_string()),
        );
        assert_eq!(reward.kind.as_str(), "mod_reward");
        assert_eq!(reward.raw.len(), 2);
        assert_eq!(
            reward.raw.entries[0],
            RawEntry::Comment("# reward comment".to_string())
        );
        assert_eq!(
            reward.raw.get("extra"),
            Some(&RawTag::String("keep".to_string()))
        );
    }

    #[test]
    fn domain_book_roundtrip_keeps_fields_and_raw() {
        let book = sample_book();
        let cloned = book.clone();
        assert_eq!(book, cloned);
        assert_eq!(book.version, QUEST_BOOK_FORMAT_VERSION);
        assert_eq!(book.profile, QuestBookProfile::Modern);
        assert_eq!(book.chapters.len(), 1);

        let chapter = &book.chapters[0];
        assert_eq!(chapter.filename, "getting_started");
        assert_eq!(chapter.group.raw, hex(0x10).as_str());
        assert_eq!(chapter.quests.len(), 1);
        assert_eq!(chapter.quest_links.len(), 1);
        assert_eq!(chapter.images.len(), 1);
        assert_eq!(chapter.images[0].id, Some(hex(0x6001)));
        assert_eq!(
            chapter.images[0].raw.get("image"),
            Some(&RawTag::String("bg.png".to_string()))
        );
        assert_eq!(
            chapter.raw.entries[0],
            RawEntry::Comment("// chapter comment".to_string())
        );

        let quest = &chapter.quests[0];
        assert_eq!(quest.x, 1.5);
        assert_eq!(quest.y, -2.0);
        assert_eq!(quest.dependencies.len(), 2);
        assert_eq!(
            quest.dependencies[0].target,
            Some(HexId::parse("00000000000000AB").expect("hex"))
        );
        assert_eq!(quest.dependencies[1].raw, "123");
        assert_eq!(
            quest.title,
            Some(QuestText::Inline(vec!["Start".to_string()]))
        );
        assert_eq!(
            quest.subtitle,
            Some(QuestText::LangKey(format!(
                "quest.{}.quest_subtitle",
                hex(0x30).as_str()
            )))
        );
        assert_eq!(quest.tasks.len(), 2);
        assert_eq!(quest.rewards.len(), 2);

        assert_eq!(quest.disable_recipe_mod, Some(true));
        assert_eq!(quest.invisible_until_tasks, Some(2));
        assert_eq!(quest.ignore_reward_blocking, None);

        let item_task = &quest.tasks[0];
        let item_fields = item_task.item.as_ref().expect("item fields");
        assert_eq!(
            item_fields.item,
            Some(ItemStackValue::Id("minecraft:stone".to_string()))
        );
        assert_eq!(item_fields.count, Some(64));
        assert_eq!(item_fields.consume_items, Some(true));
        assert_eq!(item_fields.task_screen_only, Some(false));

        let item_reward = &quest.rewards[0];
        assert_eq!(item_reward.count, Some(4));
        assert_eq!(item_reward.weight, Some(1.0));
        assert_eq!(item_reward.team_reward, Some(false));
        assert_eq!(item_reward.auto.as_deref(), Some("disabled"));
        assert_eq!(item_reward.exclude_from_claim_all, Some(false));
        assert_eq!(item_reward.disable_reward_screen_blur, Some(true));
        assert!(matches!(
            item_reward.item,
            Some(ItemStackValue::Components { .. })
        ));

        let link = &chapter.quest_links[0];
        assert_eq!(link.linked_quest.raw, "0000000000000030");
        assert_eq!(link.raw.get("x"), Some(&RawTag::Double(8.0)));

        assert_eq!(book.defaults.default_reward_team, Some(true));
        assert_eq!(
            book.defaults.default_autoclaim_rewards.as_deref(),
            Some("disabled")
        );
        assert_eq!(book.defaults.emergency_items_cooldown, Some(300));
        assert_eq!(book.defaults.grid_scale, Some(0.5));
        let team_by_type = book
            .defaults
            .default_reward_team_by_type
            .as_ref()
            .expect("team by type");
        assert_eq!(
            team_by_type
                .iter()
                .map(|e| e.reward_type.as_str())
                .collect::<Vec<_>>(),
            vec!["ftbquests:item", "ftbquests:xp"]
        );
        assert_eq!(team_by_type[0].team_reward, true);
        assert_eq!(team_by_type[1].team_reward, false);
        let title_key = QuestTextField::Title.lang_key(&hex(0x30));
        assert_eq!(title_key, "quest.0000000000000030.title");
        let desc_key = QuestTextField::Description.lang_key(&hex(0x30));
        assert_eq!(desc_key, "quest.0000000000000030.quest_desc");
    }

    #[test]
    fn lang_key_uses_canonical_uppercase_id() {
        let lowercase = HexId::parse("00000000000000ab").expect("hex");
        assert_eq!(
            QuestTextField::Title.lang_key(&lowercase),
            "quest.00000000000000AB.title"
        );
        assert_eq!(
            QuestTextField::Subtitle.lang_key(&lowercase),
            "quest.00000000000000AB.quest_subtitle"
        );
        assert_eq!(
            QuestTextField::Description.lang_key(&lowercase),
            "quest.00000000000000AB.quest_desc"
        );
    }

    #[test]
    fn long_fields_serialize_as_json_strings_and_accept_numbers() {
        let big = 7_197_061_527_498_167_330i64;

        let table = TableRef::from_long(big);
        let json = serde_json::to_value(&table).unwrap();
        assert_eq!(json["id"], big.to_string());
        let from_string: TableRef = serde_json::from_value(serde_json::json!({
            "id": big.to_string(),
            "raw": big.to_string()
        }))
        .unwrap();
        assert_eq!(from_string.id, Some(big));
        let from_number: TableRef = serde_json::from_value(serde_json::json!({
            "id": big,
            "raw": big.to_string()
        }))
        .unwrap();
        assert_eq!(from_number.id, Some(big));
        let none = serde_json::to_value(TableRef::parse_long("bad")).unwrap();
        assert!(none["id"].is_null());

        let long = RawTag::Long(big);
        let json = serde_json::to_value(&long).unwrap();
        assert_eq!(json["long"], big.to_string());
        let long_from_string: RawTag = serde_json::from_value(serde_json::json!({
            "long": big.to_string()
        }))
        .unwrap();
        assert_eq!(long_from_string, RawTag::Long(big));
        let long_from_number: RawTag =
            serde_json::from_value(serde_json::json!({ "long": big })).unwrap();
        assert_eq!(long_from_number, RawTag::Long(big));

        let array = RawTag::LongArray(vec![big, -big]);
        let json = serde_json::to_value(&array).unwrap();
        assert_eq!(
            json["longArray"],
            serde_json::json!([big.to_string(), (-big).to_string()])
        );
        let array_from_numbers: RawTag = serde_json::from_value(serde_json::json!({
            "longArray": [big, -big]
        }))
        .unwrap();
        assert_eq!(array_from_numbers, array);
    }
}
