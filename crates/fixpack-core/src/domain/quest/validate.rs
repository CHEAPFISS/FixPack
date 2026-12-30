//! Валидация книги квестов FTB Quests (PLAN §5.4).
//!
//! Чистые функции без файлового ввода-вывода: на вход книга и опциональный
//! индекс предметов (`ItemIndexView`), на выход — список `QuestIssue` с
//! привязкой к главе/квесту для кликабельности в UI. Правила по ID предметов
//! работают только при наличии доступного индекса (`available == true`).
//!
//! Определение достижимости (правило «недостижимый квест»): корневые квесты —
//! это квесты без записей в `dependencies` (пустой список или отсутствующее
//! поле); от них по рёбрам «зависимость → зависимый» достижимы все квесты,
//! которые можно пройти по цепочке зависимостей. Дополнительно учитываются
//! `quest_links` главы как связи: если в главе есть хотя бы один достижимый
//! квест, то целевой квест каждой связи этой главы тоже считается достижимым
//! (связь размещается в главе и ведёт на квест из другой/своей главы).
//!
//! Блокировка: источником блокировки считается квест в цикле зависимостей,
//! самоссылающийся квест или квест с битой ссылкой в зависимостях; все квесты,
//! которые (транзитивно) зависят от такого источника, получают предупреждение
//! «заблокирован». Сами источники уже имеют ошибку и отдельно не дублируются.
//!
//! Неизвестные типы задач/наград не считаются проблемой: они не редактируются,
//! а их поля сохраняются как есть.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use super::reward_table::RewardTableEntry;
use super::{
    Chapter, HexId, ItemStackValue, LangValue, Quest, QuestBook, QuestRef, QuestReward,
    QuestRewardKind, QuestTask, QuestTaskKind, QuestText,
};
use crate::domain::items::ItemIndexView;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestSeverity {
    Error,
    Warning,
    Info,
}

impl QuestSeverity {
    /// Русская подпись уровня для UI/отчёта.
    pub fn label(self) -> &'static str {
        match self {
            QuestSeverity::Error => "Ошибка",
            QuestSeverity::Warning => "Предупреждение",
            QuestSeverity::Info => "Информация",
        }
    }
}

/// Вид находки валидации книги квестов.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestIssueKind {
    BrokenReference,
    DuplicateId,
    DependencyCycle,
    SelfDependency,
    UnreachableQuest,
    BlockedQuest,
    MissingTasks,
    EmptyRewards,
    ZeroCount,
    MissingItem,
    DuplicateTitle,
    MissingDescription,
    MissingRequiredField,
    OverlappingCoordinates,
    /// Ошибка чтения индекса предметов (проверки по предметам пропущены).
    IndexError,
}

impl QuestIssueKind {
    /// Русская подпись вида находки для UI/отчёта.
    pub fn label(self) -> &'static str {
        match self {
            QuestIssueKind::BrokenReference => "Битая ссылка",
            QuestIssueKind::DuplicateId => "Дублирующийся ID",
            QuestIssueKind::DependencyCycle => "Цикл зависимостей",
            QuestIssueKind::SelfDependency => "Самоссылка",
            QuestIssueKind::UnreachableQuest => "Недостижимый квест",
            QuestIssueKind::BlockedQuest => "Заблокированный квест",
            QuestIssueKind::MissingTasks => "Нет задач",
            QuestIssueKind::EmptyRewards => "Пустые награды",
            QuestIssueKind::ZeroCount => "Нулевое количество",
            QuestIssueKind::MissingItem => "Предмет отсутствует в индексе",
            QuestIssueKind::DuplicateTitle => "Дублирующийся заголовок",
            QuestIssueKind::MissingDescription => "Нет описания",
            QuestIssueKind::MissingRequiredField => "Нет обязательного поля",
            QuestIssueKind::OverlappingCoordinates => "Наложение координат",
            QuestIssueKind::IndexError => "Ошибка индекса",
        }
    }
}

/// Находка валидации книги квестов.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestIssue {
    pub severity: QuestSeverity,
    pub kind: QuestIssueKind,
    pub message: String,
    /// Квест, к которому относится находка (если есть).
    pub quest_id: Option<HexId>,
    /// Глава, к которой относится находка (если есть).
    pub chapter_id: Option<HexId>,
    /// Имя файла главы без `.snbt` (для кликабельности вместе с `chapter_id`).
    pub chapter_filename: Option<String>,
}

/// Валидирует книгу квестов. `index` используется только для проверки ID
/// предметов (задач, наград, иконок); при `None` или недоступном индексе эти
/// проверки пропускаются.
pub fn validate_book(book: &QuestBook, index: Option<&ItemIndexView>) -> Vec<QuestIssue> {
    let mut issues = Vec::new();

    let group_ids: HashSet<&HexId> = book.chapter_groups.iter().map(|group| &group.id).collect();

    let quest_entries = collect_quest_entries(book);
    let quest_count = quest_entries.len();
    let mut quest_index_by_id: HashMap<HexId, usize> = HashMap::with_capacity(quest_count);
    for (index, entry) in quest_entries.iter().enumerate() {
        quest_index_by_id
            .entry(entry.quest.id.clone())
            .or_insert(index);
    }

    validate_duplicate_ids(book, &mut issues);

    validate_chapter_references(book, &group_ids, &quest_index_by_id, &mut issues);

    validate_required_task_reward_fields(&quest_entries, &mut issues);

    // --- Ссылки зависимостей, самоссылки и граф зависимостей ---
    let mut dependency_edges: Vec<Vec<usize>> = vec![Vec::new(); quest_count];
    let mut has_dependency_entries = vec![false; quest_count];
    let mut self_dependency = vec![false; quest_count];
    let mut broken_dependency = vec![false; quest_count];

    for (quest_index, entry) in quest_entries.iter().enumerate() {
        has_dependency_entries[quest_index] = !entry.quest.dependencies.is_empty();
        for dependency in &entry.quest.dependencies {
            let target_id = dependency.target.as_ref();
            if target_id == Some(&entry.quest.id) {
                self_dependency[quest_index] = true;
                continue;
            }
            if let Some(target_id) = target_id {
                if let Some(&target_index) = quest_index_by_id.get(target_id) {
                    if !dependency_edges[quest_index].contains(&target_index) {
                        dependency_edges[quest_index].push(target_index);
                    }
                    continue;
                }
            }
            broken_dependency[quest_index] = true;
            let message = format!(
                "Квест {} зависит от несуществующего квеста {}.",
                quest_label(entry.quest),
                ref_display(dependency)
            );
            push_quest_issue(
                &mut issues,
                QuestSeverity::Error,
                QuestIssueKind::BrokenReference,
                message,
                entry.chapter,
                Some(entry.quest),
            );
        }
        if self_dependency[quest_index] {
            let message = format!("Квест {} зависит сам от себя.", quest_label(entry.quest));
            push_quest_issue(
                &mut issues,
                QuestSeverity::Error,
                QuestIssueKind::SelfDependency,
                message,
                entry.chapter,
                Some(entry.quest),
            );
        }
    }

    // --- Циклы зависимостей (SCC по рёбрам «квест → его зависимости») ---
    let components = strongly_connected_components(&dependency_edges);
    let mut in_cycle = vec![false; quest_count];
    for component in &components {
        if component.len() <= 1 {
            continue;
        }
        let mut members = component.clone();
        members.sort_unstable();
        for &member in &members {
            in_cycle[member] = true;
        }
        let representative = members[0];
        let labels: Vec<String> = members
            .iter()
            .map(|&member| quest_label(quest_entries[member].quest))
            .collect();
        let message = format!("Цикл зависимостей квестов: {}.", labels.join(" → "));
        let entry = &quest_entries[representative];
        push_quest_issue(
            &mut issues,
            QuestSeverity::Error,
            QuestIssueKind::DependencyCycle,
            message,
            entry.chapter,
            Some(entry.quest),
        );
    }

    // Обратный граф: зависимость → зависимые от неё квесты.
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); quest_count];
    for (quest_index, targets) in dependency_edges.iter().enumerate() {
        for &target in targets {
            dependents[target].push(quest_index);
        }
    }

    // --- Заблокированные квесты ---
    validate_blocked_quests(
        &quest_entries,
        &dependents,
        &in_cycle,
        &self_dependency,
        &broken_dependency,
        &mut issues,
    );

    // --- Недостижимые квесты ---
    validate_unreachable_quests(
        book,
        &quest_entries,
        &dependents,
        &has_dependency_entries,
        &quest_index_by_id,
        &mut issues,
    );

    // --- Наличие задач/наград, нулевые количества, описания, предметы, координаты ---
    let index_items: Option<HashSet<&str>> = index
        .filter(|view| view.available)
        .map(|view| view.items.iter().map(|item| item.id.as_str()).collect());

    validate_quest_contents(book, &quest_entries, index_items.as_ref(), &mut issues);

    validate_duplicate_titles(book, &quest_entries, &mut issues);
    validate_overlapping_coordinates(book, &mut issues);

    issues
}

struct QuestEntry<'a> {
    chapter_index: usize,
    chapter: &'a Chapter,
    quest: &'a Quest,
}

fn collect_quest_entries(book: &QuestBook) -> Vec<QuestEntry<'_>> {
    let mut entries = Vec::new();
    for (chapter_index, chapter) in book.chapters.iter().enumerate() {
        for quest in &chapter.quests {
            entries.push(QuestEntry {
                chapter_index,
                chapter,
                quest,
            });
        }
    }
    entries
}

fn push_issue(
    issues: &mut Vec<QuestIssue>,
    severity: QuestSeverity,
    kind: QuestIssueKind,
    message: impl Into<String>,
    chapter: Option<&Chapter>,
    quest: Option<&Quest>,
) {
    issues.push(QuestIssue {
        severity,
        kind,
        message: message.into(),
        quest_id: quest.map(|quest| quest.id.clone()),
        chapter_id: chapter.map(|chapter| chapter.id.clone()),
        chapter_filename: chapter.map(|chapter| chapter.filename.clone()),
    });
}

fn push_quest_issue(
    issues: &mut Vec<QuestIssue>,
    severity: QuestSeverity,
    kind: QuestIssueKind,
    message: impl Into<String>,
    chapter: &Chapter,
    quest: Option<&Quest>,
) {
    push_issue(issues, severity, kind, message, Some(chapter), quest);
}

fn text_display(text: Option<&QuestText>) -> Option<String> {
    match text? {
        QuestText::Inline(lines) => {
            let joined = lines.join("\n");
            let trimmed = joined.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        QuestText::LangKey(key) => {
            let trimmed = key.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
    }
}

fn quest_label(quest: &Quest) -> String {
    match text_display(quest.title.as_ref()) {
        Some(title) => format!("«{title}» ({})", quest.id.canonical()),
        None => format!("({})", quest.id.canonical()),
    }
}

fn ref_display(reference: &QuestRef) -> String {
    match &reference.target {
        Some(id) => format!("({})", id.canonical()),
        None if reference.raw.trim().is_empty() => "«пустая ссылка»".to_string(),
        None => format!("«{}»", reference.raw.trim()),
    }
}

fn item_stack_id(stack: &ItemStackValue) -> &str {
    match stack {
        ItemStackValue::Id(id)
        | ItemStackValue::LegacyCompound { id, .. }
        | ItemStackValue::Components { id, .. } => id,
    }
}

fn item_stack_count(stack: &ItemStackValue) -> Option<i32> {
    match stack {
        ItemStackValue::Id(_) => None,
        ItemStackValue::LegacyCompound { count, .. } | ItemStackValue::Components { count, .. } => {
            *count
        }
    }
}

fn task_label(task: &QuestTask) -> String {
    format!("задача {} ({})", task.id.canonical(), task.kind.label())
}

fn reward_label(reward: &QuestReward) -> String {
    format!(
        "награда {} ({})",
        reward.id.canonical(),
        reward.kind.label()
    )
}

// ---------------------------------------------------------------------------
// Дубли ID
// ---------------------------------------------------------------------------

struct IdLocation {
    description: String,
    quest_id: Option<HexId>,
    chapter_id: Option<HexId>,
    chapter_filename: Option<String>,
}

fn validate_duplicate_ids(book: &QuestBook, issues: &mut Vec<QuestIssue>) {
    let mut locations: HashMap<HexId, Vec<IdLocation>> = HashMap::new();
    let mut record = |id: &HexId, location: IdLocation| {
        locations.entry(id.clone()).or_default().push(location);
    };

    for group in &book.chapter_groups {
        record(
            &group.id,
            IdLocation {
                description: "группа глав".to_string(),
                quest_id: None,
                chapter_id: None,
                chapter_filename: None,
            },
        );
    }
    for chapter in &book.chapters {
        record(
            &chapter.id,
            IdLocation {
                description: format!("глава «{}»", chapter.filename),
                quest_id: None,
                chapter_id: Some(chapter.id.clone()),
                chapter_filename: Some(chapter.filename.clone()),
            },
        );
        for image in &chapter.images {
            if let Some(id) = &image.id {
                record(
                    id,
                    IdLocation {
                        description: format!("изображение главы «{}»", chapter.filename),
                        quest_id: None,
                        chapter_id: Some(chapter.id.clone()),
                        chapter_filename: Some(chapter.filename.clone()),
                    },
                );
            }
        }
        for link in &chapter.quest_links {
            record(
                &link.id,
                IdLocation {
                    description: format!("связь квестов в главе «{}»", chapter.filename),
                    quest_id: None,
                    chapter_id: Some(chapter.id.clone()),
                    chapter_filename: Some(chapter.filename.clone()),
                },
            );
        }
        for quest in &chapter.quests {
            record(
                &quest.id,
                IdLocation {
                    description: format!(
                        "квест {} в главе «{}»",
                        quest_label(quest),
                        chapter.filename
                    ),
                    quest_id: Some(quest.id.clone()),
                    chapter_id: Some(chapter.id.clone()),
                    chapter_filename: Some(chapter.filename.clone()),
                },
            );
            for task in &quest.tasks {
                record(
                    &task.id,
                    IdLocation {
                        description: format!(
                            "{} квеста {} в главе «{}»",
                            task_label(task),
                            quest_label(quest),
                            chapter.filename
                        ),
                        quest_id: Some(quest.id.clone()),
                        chapter_id: Some(chapter.id.clone()),
                        chapter_filename: Some(chapter.filename.clone()),
                    },
                );
            }
            for reward in &quest.rewards {
                record(
                    &reward.id,
                    IdLocation {
                        description: format!(
                            "{} квеста {} в главе «{}»",
                            reward_label(reward),
                            quest_label(quest),
                            chapter.filename
                        ),
                        quest_id: Some(quest.id.clone()),
                        chapter_id: Some(chapter.id.clone()),
                        chapter_filename: Some(chapter.filename.clone()),
                    },
                );
            }
        }
    }
    for table in &book.reward_tables {
        record(
            &table.id,
            IdLocation {
                description: format!("таблица наград «{}»", table.filename),
                quest_id: None,
                chapter_id: None,
                chapter_filename: None,
            },
        );
        for entry in &table.rewards {
            if let Some(id) = &entry.id {
                record(
                    id,
                    IdLocation {
                        description: format!("запись таблицы наград «{}»", table.filename),
                        quest_id: None,
                        chapter_id: None,
                        chapter_filename: None,
                    },
                );
            }
        }
    }

    for duplicate in book.duplicate_ids() {
        let Some(locations) = locations.get(&duplicate) else {
            continue;
        };
        let descriptions: Vec<&str> = locations
            .iter()
            .map(|location| location.description.as_str())
            .collect();
        let message = format!(
            "Дублирующийся id {}: {} (всего {}).",
            duplicate.canonical(),
            descriptions.join("; "),
            locations.len()
        );
        let binding = locations
            .iter()
            .find(|location| location.quest_id.is_some() && location.chapter_id.is_some())
            .or_else(|| {
                locations
                    .iter()
                    .find(|location| location.chapter_id.is_some())
            });
        issues.push(QuestIssue {
            severity: QuestSeverity::Error,
            kind: QuestIssueKind::DuplicateId,
            message,
            quest_id: binding.and_then(|location| location.quest_id.clone()),
            chapter_id: binding.and_then(|location| location.chapter_id.clone()),
            chapter_filename: binding.and_then(|location| location.chapter_filename.clone()),
        });
    }
}

// ---------------------------------------------------------------------------
// Ссылки главы: группа, autofocus, quest_links
// ---------------------------------------------------------------------------

fn validate_chapter_references(
    book: &QuestBook,
    group_ids: &HashSet<&HexId>,
    quest_index_by_id: &HashMap<HexId, usize>,
    issues: &mut Vec<QuestIssue>,
) {
    for chapter in &book.chapters {
        // FTB Chapter.getAutofocus: цель должна быть Movable-объектом этой же главы.
        let chapter_movable_ids: HashSet<&HexId> = chapter
            .quests
            .iter()
            .map(|quest| &quest.id)
            .chain(chapter.quest_links.iter().map(|link| &link.id))
            .chain(chapter.images.iter().filter_map(|image| image.id.as_ref()))
            .collect();
        // group: пустая строка — группа по умолчанию, она всегда существует.
        let group_ok = match &chapter.group.target {
            Some(target) => group_ids.contains(target),
            None => chapter.group.raw.trim().is_empty(),
        };
        if !group_ok {
            let target = match &chapter.group.target {
                Some(target) => format!("({})", target.canonical()),
                None => format!("«{}»", chapter.group.raw.trim()),
            };
            push_issue(
                issues,
                QuestSeverity::Error,
                QuestIssueKind::BrokenReference,
                format!(
                    "Глава «{}» ссылается на несуществующую группу глав {target}.",
                    chapter.filename
                ),
                Some(chapter),
                None,
            );
        }

        if let Some(autofocus) = &chapter.autofocus_id {
            let empty = autofocus.target.is_none() && autofocus.raw.trim().is_empty();
            let valid = autofocus
                .target
                .as_ref()
                .is_some_and(|target| chapter_movable_ids.contains(target));
            if !empty && !valid {
                push_issue(
                    issues,
                    QuestSeverity::Error,
                    QuestIssueKind::BrokenReference,
                    format!(
                        "Глава «{}»: autofocus_id ссылается на отсутствующий в этой главе квест или связь {}.",
                        chapter.filename,
                        ref_display(autofocus)
                    ),
                    Some(chapter),
                    None,
                );
            }
        }

        for link in &chapter.quest_links {
            let target_valid = link
                .linked_quest
                .target
                .as_ref()
                .is_some_and(|target| quest_index_by_id.contains_key(target));
            if !target_valid {
                push_issue(
                    issues,
                    QuestSeverity::Error,
                    QuestIssueKind::BrokenReference,
                    format!(
                        "Связь квестов {} в главе «{}» ссылается на несуществующий квест {}.",
                        link.id.canonical(),
                        chapter.filename,
                        ref_display(&link.linked_quest)
                    ),
                    Some(chapter),
                    None,
                );
            }
        }
    }
}

fn is_blank(value: &Option<String>) -> bool {
    value.as_deref().map(str::trim).unwrap_or("").is_empty()
}

/// Обязательные поля типов задач/наград: в FTB Quests (ветка main, JSON5)
/// читаются через `orElseThrow`, а в 1.20.x/1.21.x эквивалентные поля без
/// значения дают пустые/битые Identifier или неполный объект.
fn missing_required_task_fields(task: &QuestTask) -> Vec<&'static str> {
    let mut missing = Vec::new();
    match &task.kind {
        QuestTaskKind::Xp => {
            if task.value.is_none() {
                missing.push("value");
            }
            if task.points.is_none() {
                missing.push("points");
            }
        }
        QuestTaskKind::Dimension => {
            if is_blank(&task.dimension) {
                missing.push("dimension");
            }
        }
        QuestTaskKind::Stat => {
            if is_blank(&task.stat) {
                missing.push("stat");
            }
            if task.value.is_none() {
                missing.push("value");
            }
        }
        QuestTaskKind::Advancement => {
            if is_blank(&task.advancement) {
                missing.push("advancement");
            }
            if task.criterion.is_none() {
                missing.push("criterion");
            }
        }
        QuestTaskKind::Biome => {
            if task.biome.is_none() {
                missing.push("biome");
            }
        }
        QuestTaskKind::Structure => {
            if task.structure.is_none() {
                missing.push("structure");
            }
        }
        QuestTaskKind::Gamestage => {
            if task.stage.is_none() {
                missing.push("stage");
            }
        }
        _ => {}
    }
    missing
}

fn missing_required_reward_fields(reward: &QuestReward) -> Vec<&'static str> {
    let mut missing = Vec::new();
    match &reward.kind {
        QuestRewardKind::Toast => {
            if reward.description.is_none() {
                missing.push("description");
            }
        }
        QuestRewardKind::Gamestage => {
            if reward.stage.is_none() {
                missing.push("stage");
            }
        }
        QuestRewardKind::Advancement => {
            if is_blank(&reward.advancement) {
                missing.push("advancement");
            }
            if reward.criterion.is_none() {
                missing.push("criterion");
            }
        }
        _ => {}
    }
    missing
}

fn validate_required_task_reward_fields(
    quest_entries: &[QuestEntry<'_>],
    issues: &mut Vec<QuestIssue>,
) {
    for entry in quest_entries {
        for task in &entry.quest.tasks {
            for field in missing_required_task_fields(task) {
                push_quest_issue(
                    issues,
                    QuestSeverity::Error,
                    QuestIssueKind::MissingRequiredField,
                    format!(
                        "{} квеста {} не содержит обязательного поля «{}».",
                        task_label(task),
                        quest_label(entry.quest),
                        field
                    ),
                    entry.chapter,
                    Some(entry.quest),
                );
            }
        }
        for reward in &entry.quest.rewards {
            for field in missing_required_reward_fields(reward) {
                push_quest_issue(
                    issues,
                    QuestSeverity::Error,
                    QuestIssueKind::MissingRequiredField,
                    format!(
                        "{} квеста {} не содержит обязательного поля «{}».",
                        reward_label(reward),
                        quest_label(entry.quest),
                        field
                    ),
                    entry.chapter,
                    Some(entry.quest),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Заблокированные и недостижимые квесты
// ---------------------------------------------------------------------------

fn validate_blocked_quests(
    quest_entries: &[QuestEntry<'_>],
    dependents: &[Vec<usize>],
    in_cycle: &[bool],
    self_dependency: &[bool],
    broken_dependency: &[bool],
    issues: &mut Vec<QuestIssue>,
) {
    let count = quest_entries.len();
    let mut seeds = vec![false; count];
    let mut queue = VecDeque::new();
    let mut blocked_by: Vec<Option<usize>> = vec![None; count];
    for index in 0..count {
        if in_cycle[index] || self_dependency[index] || broken_dependency[index] {
            seeds[index] = true;
            blocked_by[index] = Some(index);
            queue.push_back(index);
        }
    }
    let mut blocked = seeds.clone();
    while let Some(node) = queue.pop_front() {
        let source = blocked_by[node].unwrap_or(node);
        for &dependent in &dependents[node] {
            if !blocked[dependent] {
                blocked[dependent] = true;
                blocked_by[dependent] = Some(source);
                queue.push_back(dependent);
            }
        }
    }
    for index in 0..count {
        if blocked[index] && !seeds[index] {
            let source_index = blocked_by[index].unwrap_or(index);
            let source = &quest_entries[source_index].quest;
            let entry = &quest_entries[index];
            let message = format!(
                "Квест {} заблокирован: он зависит от квеста {} в цикле или с битой ссылкой.",
                quest_label(entry.quest),
                quest_label(source)
            );
            push_quest_issue(
                issues,
                QuestSeverity::Warning,
                QuestIssueKind::BlockedQuest,
                message,
                entry.chapter,
                Some(entry.quest),
            );
        }
    }
}

fn validate_unreachable_quests(
    book: &QuestBook,
    quest_entries: &[QuestEntry<'_>],
    dependents: &[Vec<usize>],
    has_dependency_entries: &[bool],
    quest_index_by_id: &HashMap<HexId, usize>,
    issues: &mut Vec<QuestIssue>,
) {
    let count = quest_entries.len();
    let chapter_count = book.chapters.len();
    let mut chapter_link_targets: Vec<Vec<usize>> = vec![Vec::new(); chapter_count];
    let mut chapter_of_quest = vec![0usize; count];
    for (quest_index, entry) in quest_entries.iter().enumerate() {
        chapter_of_quest[quest_index] = entry.chapter_index;
    }
    for (chapter_index, chapter) in book.chapters.iter().enumerate() {
        for link in &chapter.quest_links {
            if let Some(target_id) = &link.linked_quest.target {
                if let Some(&target_index) = quest_index_by_id.get(target_id) {
                    chapter_link_targets[chapter_index].push(target_index);
                }
            }
        }
    }

    let mut reachable = vec![false; count];
    let mut chapter_reached = vec![false; chapter_count];
    let mut queue = VecDeque::new();
    for index in 0..count {
        if !has_dependency_entries[index] {
            reachable[index] = true;
            queue.push_back(index);
        }
    }
    while let Some(node) = queue.pop_front() {
        let chapter_index = chapter_of_quest[node];
        if !chapter_reached[chapter_index] {
            chapter_reached[chapter_index] = true;
            for &target in &chapter_link_targets[chapter_index] {
                if !reachable[target] {
                    reachable[target] = true;
                    queue.push_back(target);
                }
            }
        }
        for &dependent in &dependents[node] {
            if !reachable[dependent] {
                reachable[dependent] = true;
                queue.push_back(dependent);
            }
        }
    }

    for (index, entry) in quest_entries.iter().enumerate() {
        if !reachable[index] {
            let message = format!(
                "Квест {} недостижим: нет пути от корневого квеста без зависимостей.",
                quest_label(entry.quest)
            );
            push_quest_issue(
                issues,
                QuestSeverity::Warning,
                QuestIssueKind::UnreachableQuest,
                message,
                entry.chapter,
                Some(entry.quest),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Содержимое квестов: задачи, награды, количества, описания, предметы
// ---------------------------------------------------------------------------

fn validate_quest_contents(
    book: &QuestBook,
    quest_entries: &[QuestEntry<'_>],
    index_items: Option<&HashSet<&str>>,
    issues: &mut Vec<QuestIssue>,
) {
    let missing_item = |id: &str| index_items.is_some_and(|items| !items.contains(id));

    for chapter in &book.chapters {
        if let Some(icon) = &chapter.icon {
            let id = item_stack_id(icon);
            if missing_item(id) {
                push_issue(
                    issues,
                    QuestSeverity::Warning,
                    QuestIssueKind::MissingItem,
                    format!(
                        "Иконка главы «{}» использует предмет {id}, отсутствующий в индексе.",
                        chapter.filename
                    ),
                    Some(chapter),
                    None,
                );
            }
        }
    }

    for entry in quest_entries {
        let chapter = entry.chapter;
        let quest = entry.quest;

        if let Some(icon) = &quest.icon {
            let id = item_stack_id(icon);
            if missing_item(id) {
                push_quest_issue(
                    issues,
                    QuestSeverity::Warning,
                    QuestIssueKind::MissingItem,
                    format!(
                        "Иконка квеста {} использует предмет {id}, отсутствующий в индексе.",
                        quest_label(quest)
                    ),
                    chapter,
                    Some(quest),
                );
            }
        }

        if quest.tasks.is_empty() {
            push_quest_issue(
                issues,
                QuestSeverity::Warning,
                QuestIssueKind::MissingTasks,
                format!("У квеста {} нет задач.", quest_label(quest)),
                chapter,
                Some(quest),
            );
        }
        if quest.rewards.is_empty() {
            push_quest_issue(
                issues,
                QuestSeverity::Warning,
                QuestIssueKind::EmptyRewards,
                format!("У квеста {} нет наград.", quest_label(quest)),
                chapter,
                Some(quest),
            );
        }

        for task in &quest.tasks {
            let Some(fields) = task.item.as_ref() else {
                continue;
            };
            if let Some(stack) = &fields.item {
                let id = item_stack_id(stack);
                if missing_item(id) {
                    push_quest_issue(
                        issues,
                        QuestSeverity::Warning,
                        QuestIssueKind::MissingItem,
                        format!(
                            "{} квеста {} использует предмет {id}, отсутствующий в индексе.",
                            task_label(task),
                            quest_label(quest)
                        ),
                        chapter,
                        Some(quest),
                    );
                }
            }
            let zero_count = fields.count == Some(0)
                || fields
                    .item
                    .as_ref()
                    .is_some_and(|stack| item_stack_count(stack) == Some(0));
            if zero_count {
                push_quest_issue(
                    issues,
                    QuestSeverity::Warning,
                    QuestIssueKind::ZeroCount,
                    format!(
                        "{} квеста {} имеет нулевое количество (count = 0).",
                        task_label(task),
                        quest_label(quest)
                    ),
                    chapter,
                    Some(quest),
                );
            }
        }

        for reward in &quest.rewards {
            if let Some(stack) = &reward.item {
                let id = item_stack_id(stack);
                if missing_item(id) {
                    push_quest_issue(
                        issues,
                        QuestSeverity::Warning,
                        QuestIssueKind::MissingItem,
                        format!(
                            "{} квеста {} использует предмет {id}, отсутствующий в индексе.",
                            reward_label(reward),
                            quest_label(quest)
                        ),
                        chapter,
                        Some(quest),
                    );
                }
            }
            let item_reward = matches!(reward.kind, QuestRewardKind::Item) || reward.item.is_some();
            let zero_count = reward.count == Some(0)
                || reward
                    .item
                    .as_ref()
                    .is_some_and(|stack| item_stack_count(stack) == Some(0));
            if item_reward && zero_count {
                push_quest_issue(
                    issues,
                    QuestSeverity::Warning,
                    QuestIssueKind::ZeroCount,
                    format!(
                        "{} квеста {} имеет нулевое количество (count = 0).",
                        reward_label(reward),
                        quest_label(quest)
                    ),
                    chapter,
                    Some(quest),
                );
            }
        }

        if text_display(quest.description.as_ref()).is_none() {
            push_quest_issue(
                issues,
                QuestSeverity::Info,
                QuestIssueKind::MissingDescription,
                format!("У квеста {} нет описания.", quest_label(quest)),
                chapter,
                Some(quest),
            );
        }
    }

    for table in &book.reward_tables {
        for entry in &table.rewards {
            if let Some(stack) = &entry.item {
                let id = item_stack_id(stack);
                if missing_item(id) {
                    push_issue(
                        issues,
                        QuestSeverity::Warning,
                        QuestIssueKind::MissingItem,
                        format!(
                            "Запись {} таблицы наград «{}» использует предмет {id}, отсутствующий в индексе.",
                            entry_label(entry),
                            table.filename
                        ),
                        None,
                        None,
                    );
                }
            }
            let item_entry = matches!(entry.kind, QuestRewardKind::Item) || entry.item.is_some();
            let zero_count = entry.count == Some(0)
                || entry
                    .item
                    .as_ref()
                    .is_some_and(|stack| item_stack_count(stack) == Some(0));
            if item_entry && zero_count {
                push_issue(
                    issues,
                    QuestSeverity::Warning,
                    QuestIssueKind::ZeroCount,
                    format!(
                        "Запись {} таблицы наград «{}» имеет нулевое количество (count = 0).",
                        entry_label(entry),
                        table.filename
                    ),
                    None,
                    None,
                );
            }
        }
    }
}

fn entry_label(entry: &RewardTableEntry) -> String {
    match &entry.id {
        Some(id) => format!("{} ({})", id.canonical(), entry.kind.label()),
        None => format!("({})", entry.kind.label()),
    }
}

// ---------------------------------------------------------------------------
// Дубли заголовков и наложение координат
// ---------------------------------------------------------------------------

fn translated_text(book: &QuestBook, key: &str) -> Option<String> {
    for file in &book.translations {
        if let Some(value) = file.get(key) {
            let text = match value {
                LangValue::String(text) => text.clone(),
                LangValue::List(lines) => lines.join("\n"),
            };
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn resolved_title(book: &QuestBook, quest: &Quest) -> Option<String> {
    match quest.title.as_ref()? {
        QuestText::Inline(_) => text_display(quest.title.as_ref()),
        QuestText::LangKey(key) => translated_text(book, key),
    }
}

fn validate_duplicate_titles(
    book: &QuestBook,
    quest_entries: &[QuestEntry<'_>],
    issues: &mut Vec<QuestIssue>,
) {
    let mut first_by_title: HashMap<String, usize> = HashMap::new();
    for (index, entry) in quest_entries.iter().enumerate() {
        let Some(title) = resolved_title(book, entry.quest) else {
            continue;
        };
        if let Some(&first_index) = first_by_title.get(&title) {
            let first = quest_entries[first_index].quest;
            push_quest_issue(
                issues,
                QuestSeverity::Warning,
                QuestIssueKind::DuplicateTitle,
                format!(
                    "Заголовок «{title}» уже используется квестом {} (повтор у {}).",
                    quest_label(first),
                    quest_label(entry.quest)
                ),
                entry.chapter,
                Some(entry.quest),
            );
        } else {
            first_by_title.insert(title, index);
        }
    }
}

fn validate_overlapping_coordinates(book: &QuestBook, issues: &mut Vec<QuestIssue>) {
    for chapter in &book.chapters {
        let mut first_at: HashMap<(u64, u64), &Quest> = HashMap::new();
        for quest in &chapter.quests {
            let key = (quest.x.to_bits(), quest.y.to_bits());
            if let Some(first) = first_at.get(&key) {
                push_issue(
                    issues,
                    QuestSeverity::Info,
                    QuestIssueKind::OverlappingCoordinates,
                    format!(
                        "Квест {} накладывается на квест {} в главе «{}» (координаты x={}, y={}).",
                        quest_label(quest),
                        quest_label(first),
                        chapter.filename,
                        quest.x,
                        quest.y
                    ),
                    Some(chapter),
                    Some(quest),
                );
            } else {
                first_at.insert(key, quest);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Алгоритм SCC (Косараджу, итеративный)
// ---------------------------------------------------------------------------

fn strongly_connected_components(graph: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let count = graph.len();
    let mut visited = vec![false; count];
    let mut order = Vec::with_capacity(count);

    for start in 0..count {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some((node, next_edge)) = stack.last_mut() {
            if *next_edge < graph[*node].len() {
                let next = graph[*node][*next_edge];
                *next_edge += 1;
                if !visited[next] {
                    visited[next] = true;
                    stack.push((next, 0));
                }
            } else {
                let (node, _) = stack.pop().expect("stack is not empty");
                order.push(node);
            }
        }
    }

    let mut reverse: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (from, targets) in graph.iter().enumerate() {
        for &target in targets {
            reverse[target].push(from);
        }
    }

    let mut component_of = vec![usize::MAX; count];
    let mut components = Vec::new();
    for &start in order.iter().rev() {
        if component_of[start] != usize::MAX {
            continue;
        }
        let component_id = components.len();
        let mut component = Vec::new();
        let mut stack = vec![start];
        component_of[start] = component_id;
        while let Some(node) = stack.pop() {
            component.push(node);
            for &previous in &reverse[node] {
                if component_of[previous] == usize::MAX {
                    component_of[previous] = component_id;
                    stack.push(previous);
                }
            }
        }
        component.sort_unstable();
        components.push(component);
    }
    components
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::items::{analyze_items, ItemEntry, ItemIndex, ItemIndexInput};
    use crate::domain::quest::reward_table::{RewardTable, RewardTableEntry};
    use crate::domain::quest::{
        ChapterGroup, ChapterImage, GroupRef, ItemTaskFields, LangEntry, LangFile, LangValue,
        QuestBookProfile, QuestLink, QuestTaskKind,
    };
    use crate::domain::quest::{QuestDefaults, QuestReward, QuestTask, RawCompound};
    use std::time::{Duration, Instant};

    fn hex(value: u64) -> HexId {
        HexId::from_u64(value)
    }

    fn item_stack(id: &str, count: i32) -> ItemStackValue {
        ItemStackValue::Components {
            id: id.to_string(),
            count: Some(count),
            components: None,
        }
    }

    fn item_task(id: u64, item_id: &str, count: i64) -> QuestTask {
        QuestTask {
            id: hex(id),
            kind: QuestTaskKind::Item,
            optional_task: None,
            item: Some(ItemTaskFields {
                item: Some(item_stack(item_id, 1)),
                count: Some(count),
                consume_items: None,
                only_from_crafting: None,
                match_nbt: None,
                weak_nbt_match: None,
                match_components: None,
                task_screen_only: None,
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
            raw: RawCompound::new(),
        }
    }

    fn blank_task(id: u64, kind: QuestTaskKind) -> QuestTask {
        QuestTask {
            id: hex(id),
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
            raw: RawCompound::new(),
        }
    }

    fn blank_reward(id: u64, kind: QuestRewardKind) -> QuestReward {
        QuestReward {
            id: hex(id),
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
            raw: RawCompound::new(),
        }
    }

    fn item_reward(id: u64, item_id: &str, count: i64) -> QuestReward {
        QuestReward {
            id: hex(id),
            kind: QuestRewardKind::Item,
            item: Some(item_stack(item_id, 1)),
            count: Some(count),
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
            raw: RawCompound::new(),
        }
    }

    fn quest(id: u64, title: &str, x: f64, y: f64) -> Quest {
        Quest {
            id: hex(id),
            x,
            y,
            shape: None,
            title: Some(QuestText::line(title)),
            subtitle: None,
            description: Some(QuestText::line("Описание")),
            icon: None,
            guide_page: None,
            disable_recipe_mod: None,
            hide_dependency_lines: None,
            hide_dependent_lines: None,
            min_required_dependencies: None,
            dependencies: Vec::new(),
            dependency_requirement: None,
            hide_until_deps_visible: None,
            hide_until_deps_complete: None,
            hide_text_until_complete: None,
            size: None,
            icon_scale: None,
            optional: None,
            min_width: None,
            can_repeat: None,
            invisible: None,
            invisible_until_tasks: None,
            ignore_reward_blocking: None,
            progression_mode: None,
            hide_details_until_startable: None,
            require_sequential_tasks: None,
            max_completable_dependents: None,
            hide_lock_icon: None,
            repeat_cooldown: None,
            tasks: vec![item_task(id.wrapping_mul(10) + 1, "minecraft:stone", 1)],
            rewards: vec![item_reward(id.wrapping_mul(10) + 2, "minecraft:diamond", 1)],
            raw: RawCompound::new(),
        }
    }

    fn chapter(id: u64, filename: &str, quests: Vec<Quest>) -> Chapter {
        Chapter {
            id: hex(id),
            filename: filename.to_string(),
            group: GroupRef::default_group(),
            order_index: 0,
            title: Some(QuestText::line("Глава")),
            subtitle: None,
            icon: Some(ItemStackValue::Id("minecraft:book".to_string())),
            always_invisible: None,
            default_quest_shape: None,
            default_quest_size: None,
            default_hide_dependency_lines: None,
            images: Vec::new(),
            default_min_width: None,
            progression_mode: None,
            consume_items: None,
            hide_quest_details_until_startable: None,
            hide_quest_until_deps_visible: None,
            hide_quest_until_deps_complete: None,
            default_repeatable_quest: None,
            require_sequential_tasks: None,
            autofocus_id: None,
            quests,
            quest_links: Vec::new(),
            raw: RawCompound::new(),
        }
    }

    fn book(chapters: Vec<Chapter>) -> QuestBook {
        QuestBook {
            version: 13,
            profile: QuestBookProfile::Legacy,
            defaults: QuestDefaults::default(),
            chapter_groups: Vec::new(),
            chapters,
            reward_tables: Vec::new(),
            translations: Vec::new(),
            raw: RawCompound::new(),
        }
    }

    fn valid_book() -> QuestBook {
        book(vec![chapter(
            0x2000,
            "main",
            vec![quest(0x3001, "Старт", 0.0, 0.0)],
        )])
    }

    fn index_with(ids: &[&str]) -> ItemIndexView {
        let index = ItemIndex {
            format_version: Some(1),
            minecraft_version: Some("1.21.1".to_string()),
            loader: Some("neoforge".to_string()),
            loader_version: Some("21.1.0".to_string()),
            generated_at: None,
            items: ids
                .iter()
                .map(|id| ItemEntry {
                    id: (*id).to_string(),
                    name: (*id).to_string(),
                    mod_id: id.split(':').next().unwrap_or("minecraft").to_string(),
                    tags: Vec::new(),
                    creative_tab: None,
                })
                .collect(),
            recipes: Vec::new(),
        };
        analyze_items(
            ItemIndexInput {
                index: Some(&index),
                ..ItemIndexInput::default()
            },
            &[],
        )
    }

    fn kinds(issues: &[QuestIssue]) -> Vec<QuestIssueKind> {
        issues.iter().map(|issue| issue.kind).collect()
    }

    fn find_issue(issues: &[QuestIssue], kind: QuestIssueKind) -> &QuestIssue {
        issues
            .iter()
            .find(|issue| issue.kind == kind)
            .unwrap_or_else(|| panic!("no {kind:?} in {:?}", kinds(issues)))
    }

    #[test]
    fn valid_book_has_no_issues() {
        let book = valid_book();
        assert!(
            validate_book(&book, None).is_empty(),
            "{:?}",
            validate_book(&book, None)
        );
        let index = index_with(&["minecraft:book", "minecraft:stone", "minecraft:diamond"]);
        assert!(
            validate_book(&book, Some(&index)).is_empty(),
            "{:?}",
            validate_book(&book, Some(&index))
        );

        // Корневой квест и зависимый от него — оба достижимы.
        let mut book = valid_book();
        let mut second = quest(0x3002, "Второй", 2.0, 0.0);
        second.dependencies = vec![QuestRef::from_hex(hex(0x3001))];
        book.chapters[0].quests.push(second);
        assert!(validate_book(&book, None).is_empty());
    }

    #[test]
    fn broken_dependency_reference_has_quest_binding() {
        let mut book = valid_book();
        book.chapters[0].quests[0].dependencies = vec![QuestRef::parse_hex("DEADBEEFDEADBEEF")];
        let issues = validate_book(&book, None);
        let issue = find_issue(&issues, QuestIssueKind::BrokenReference);
        assert_eq!(issue.severity, QuestSeverity::Error);
        assert_eq!(issue.quest_id, Some(hex(0x3001)));
        assert_eq!(issue.chapter_id, Some(hex(0x2000)));
        assert_eq!(issue.chapter_filename.as_deref(), Some("main"));
        assert!(issue.message.contains("DEADBEEFDEADBEEF"));
    }

    #[test]
    fn broken_quest_link_group_and_autofocus_are_errors() {
        let mut book = valid_book();
        let chapter = &mut book.chapters[0];
        chapter.quest_links.push(QuestLink {
            id: hex(0x5001),
            linked_quest: QuestRef::parse_hex("BAD0000000000001"),
            raw: RawCompound::new(),
        });
        chapter.group = GroupRef::parse_hex("BAD0000000000002");
        chapter.autofocus_id = Some(QuestRef::parse_hex("BAD0000000000003"));
        let issues = validate_book(&book, None);
        let broken: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::BrokenReference)
            .collect();
        assert_eq!(broken.len(), 3, "{broken:?}");
        for issue in &broken {
            assert_eq!(issue.severity, QuestSeverity::Error);
            assert_eq!(issue.chapter_id, Some(hex(0x2000)));
            assert_eq!(issue.chapter_filename.as_deref(), Some("main"));
            assert!(issue.quest_id.is_none());
        }
        assert!(broken
            .iter()
            .any(|issue| issue.message.contains("BAD0000000000001")));
        assert!(broken
            .iter()
            .any(|issue| issue.message.contains("BAD0000000000002")));
        assert!(broken
            .iter()
            .any(|issue| issue.message.contains("BAD0000000000003")));

        // Валидные ссылки: существующая группа, autofocus на квест и связь.
        let mut valid = valid_book();
        valid.chapter_groups.push(ChapterGroup {
            id: hex(0x1000),
            title: None,
            raw: RawCompound::new(),
        });
        let chapter = &mut valid.chapters[0];
        chapter.group = GroupRef::from_hex(hex(0x1000));
        chapter.autofocus_id = Some(QuestRef::from_hex(hex(0x3001)));
        chapter.quest_links.push(QuestLink {
            id: hex(0x5001),
            linked_quest: QuestRef::from_hex(hex(0x3001)),
            raw: RawCompound::new(),
        });
        assert!(validate_book(&valid, None).is_empty());
    }

    #[test]
    fn autofocus_to_other_chapter_quest_is_broken_reference() {
        let mut book = valid_book();
        book.chapters.push(chapter(
            0x2001,
            "second",
            vec![quest(0x3101, "Соседняя глава", 0.0, 0.0)],
        ));
        book.chapters[0].autofocus_id = Some(QuestRef::from_hex(hex(0x3101)));

        let issues = validate_book(&book, None);
        let broken: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::BrokenReference)
            .collect();
        assert_eq!(broken.len(), 1, "{broken:?}");
        assert_eq!(broken[0].severity, QuestSeverity::Error);
        assert_eq!(broken[0].chapter_id, Some(hex(0x2000)));
        assert_eq!(broken[0].chapter_filename.as_deref(), Some("main"));
        assert!(broken[0].message.contains("0000000000003101"));

        // autofocus на квест своей главы допустим
        book.chapters[0].autofocus_id = Some(QuestRef::from_hex(hex(0x3001)));
        assert!(validate_book(&book, None).is_empty());
    }

    #[test]
    fn duplicate_ids_are_errors_with_binding() {
        let mut book = valid_book();
        let mut duplicate_quest = quest(0x3001, "Другой", 5.0, 5.0);
        duplicate_quest.tasks.clear();
        duplicate_quest.rewards.clear();
        book.chapters[0].quests.push(duplicate_quest);
        // Дубликат задачи в той же главе/квесте.
        book.chapters[0].quests[0].tasks[0].id = hex(0x3002);
        let mut task = item_task(0x3002, "minecraft:stone", 1);
        task.id = hex(0x3002);
        book.chapters[0].quests[0].tasks.push(task);

        let issues = validate_book(&book, None);
        let duplicate_ids: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::DuplicateId)
            .collect();
        assert_eq!(duplicate_ids.len(), 2, "{duplicate_ids:?}");
        for issue in &duplicate_ids {
            assert_eq!(issue.severity, QuestSeverity::Error);
            assert_eq!(issue.chapter_id, Some(hex(0x2000)));
        }
        assert!(duplicate_ids
            .iter()
            .any(|issue| issue.message.contains("0000000000003001")));
        assert!(duplicate_ids
            .iter()
            .any(|issue| issue.message.contains("0000000000003002")));
    }

    #[test]
    fn duplicate_ids_cover_reward_tables_and_images() {
        let mut book = valid_book();
        book.chapters[0].images.push(ChapterImage {
            id: Some(hex(0x3001)),
            image: None,
            x: None,
            y: None,
            width: None,
            height: None,
            raw: RawCompound::new(),
        });
        book.reward_tables.push(RewardTable {
            id: hex(0x7000),
            filename: "table".to_string(),
            order_index: None,
            empty_weight: None,
            loot_size: None,
            hide_tooltip: None,
            use_title: None,
            rewards: vec![
                RewardTableEntry {
                    id: Some(hex(0x7001)),
                    kind: QuestRewardKind::Item,
                    item: Some(ItemStackValue::Id("minecraft:diamond".to_string())),
                    count: Some(1),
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
                    raw: RawCompound::new(),
                },
                RewardTableEntry {
                    id: Some(hex(0x7001)),
                    kind: QuestRewardKind::Item,
                    item: Some(ItemStackValue::Id("minecraft:apple".to_string())),
                    count: Some(1),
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
                    raw: RawCompound::new(),
                },
            ],
            loot_crate: None,
            loot_table_id: None,
            raw: RawCompound::new(),
        });
        let issues = validate_book(&book, None);
        let duplicate_ids: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::DuplicateId)
            .collect();
        assert_eq!(duplicate_ids.len(), 2, "{duplicate_ids:?}");
        assert!(duplicate_ids
            .iter()
            .any(|issue| issue.message.contains("0000000000007001")));
        assert!(duplicate_ids
            .iter()
            .any(|issue| issue.message.contains("0000000000003001")));
    }

    #[test]
    fn dependency_cycle_and_self_dependency_are_errors() {
        let mut book = valid_book();
        let mut a = quest(0x3001, "A", 0.0, 0.0);
        a.dependencies = vec![QuestRef::from_hex(hex(0x3002))];
        let mut b = quest(0x3002, "B", 2.0, 0.0);
        b.dependencies = vec![QuestRef::from_hex(hex(0x3001))];
        book.chapters[0].quests = vec![a, b];
        let issues = validate_book(&book, None);
        let cycle = find_issue(&issues, QuestIssueKind::DependencyCycle);
        assert_eq!(cycle.severity, QuestSeverity::Error);
        assert_eq!(cycle.chapter_id, Some(hex(0x2000)));
        assert!(cycle.quest_id.is_some());
        assert!(cycle.message.contains("0000000000003001"));
        assert!(cycle.message.contains("0000000000003002"));
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::SelfDependency));

        let mut book = valid_book();
        book.chapters[0].quests[0].dependencies = vec![QuestRef::from_hex(hex(0x3001))];
        let issues = validate_book(&book, None);
        let self_issue = find_issue(&issues, QuestIssueKind::SelfDependency);
        assert_eq!(self_issue.severity, QuestSeverity::Error);
        assert_eq!(self_issue.quest_id, Some(hex(0x3001)));
        assert_eq!(self_issue.chapter_id, Some(hex(0x2000)));
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::DependencyCycle));
    }

    #[test]
    fn unreachable_quests_and_quest_links_as_connections() {
        // Квест без пути от корня: зависит от несуществующего.
        let mut book = valid_book();
        let mut lost = quest(0x3002, "Потерянный", 2.0, 0.0);
        lost.dependencies = vec![QuestRef::parse_hex("DEADBEEFDEADBEEF")];
        book.chapters[0].quests.push(lost);
        let issues = validate_book(&book, None);
        let unreachable = find_issue(&issues, QuestIssueKind::UnreachableQuest);
        assert_eq!(unreachable.severity, QuestSeverity::Warning);
        assert_eq!(unreachable.quest_id, Some(hex(0x3002)));
        assert_eq!(unreachable.chapter_id, Some(hex(0x2000)));
        // Корневой квест достижим и не помечается.
        assert!(!issues.iter().any(|issue| {
            issue.kind == QuestIssueKind::UnreachableQuest && issue.quest_id == Some(hex(0x3001))
        }));

        // Quest-link из главы с достижимым корнем делает целевой квест достижимым.
        let mut book = valid_book();
        let mut linked = quest(0x3010, "Связанный", 2.0, 0.0);
        linked.dependencies = vec![QuestRef::parse_hex("DEADBEEFDEADBEEF")];
        let mut other_chapter = chapter(0x2001, "other", vec![linked]);
        other_chapter.quest_links.clear();
        book.chapters[0].quest_links.push(QuestLink {
            id: hex(0x5001),
            linked_quest: QuestRef::from_hex(hex(0x3010)),
            raw: RawCompound::new(),
        });
        book.chapters.push(other_chapter);
        let issues = validate_book(&book, None);
        assert!(!issues.iter().any(|issue| {
            issue.kind == QuestIssueKind::UnreachableQuest && issue.quest_id == Some(hex(0x3010))
        }));

        // Без ссылки тот же квест недостижим.
        let mut book = valid_book();
        let mut linked = quest(0x3010, "Связанный", 2.0, 0.0);
        linked.dependencies = vec![QuestRef::parse_hex("DEADBEEFDEADBEEF")];
        book.chapters.push(chapter(0x2001, "other", vec![linked]));
        let issues = validate_book(&book, None);
        assert!(issues.iter().any(|issue| {
            issue.kind == QuestIssueKind::UnreachableQuest && issue.quest_id == Some(hex(0x3010))
        }));
    }

    #[test]
    fn blocked_quest_depends_on_cycle_or_broken_reference() {
        // C зависит от A, A и B в цикле.
        let mut book = valid_book();
        let mut a = quest(0x3001, "A", 0.0, 0.0);
        a.dependencies = vec![QuestRef::from_hex(hex(0x3002))];
        let mut b = quest(0x3002, "B", 2.0, 0.0);
        b.dependencies = vec![QuestRef::from_hex(hex(0x3001))];
        let mut c = quest(0x3003, "C", 4.0, 0.0);
        c.dependencies = vec![QuestRef::from_hex(hex(0x3001))];
        book.chapters[0].quests = vec![a, b, c];
        let issues = validate_book(&book, None);
        let blocked: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::BlockedQuest)
            .collect();
        assert_eq!(blocked.len(), 1, "{blocked:?}");
        assert_eq!(blocked[0].severity, QuestSeverity::Warning);
        assert_eq!(blocked[0].quest_id, Some(hex(0x3003)));
        assert_eq!(blocked[0].chapter_id, Some(hex(0x2000)));
        assert!(blocked[0].message.contains("0000000000003001"));

        // B зависит от A с битой ссылкой.
        let mut book = valid_book();
        let mut a = quest(0x3001, "A", 0.0, 0.0);
        a.dependencies = vec![QuestRef::parse_hex("DEADBEEFDEADBEEF")];
        let mut b = quest(0x3002, "B", 2.0, 0.0);
        b.dependencies = vec![QuestRef::from_hex(hex(0x3001))];
        book.chapters[0].quests = vec![a, b];
        let issues = validate_book(&book, None);
        let blocked: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::BlockedQuest)
            .collect();
        assert_eq!(blocked.len(), 1, "{blocked:?}");
        assert_eq!(blocked[0].quest_id, Some(hex(0x3002)));
    }

    #[test]
    fn missing_tasks_and_empty_rewards_are_warnings() {
        let mut book = valid_book();
        book.chapters[0].quests[0].tasks.clear();
        book.chapters[0].quests[0].rewards.clear();
        let issues = validate_book(&book, None);
        let missing_tasks = find_issue(&issues, QuestIssueKind::MissingTasks);
        assert_eq!(missing_tasks.severity, QuestSeverity::Warning);
        assert_eq!(missing_tasks.quest_id, Some(hex(0x3001)));
        let empty_rewards = find_issue(&issues, QuestIssueKind::EmptyRewards);
        assert_eq!(empty_rewards.severity, QuestSeverity::Warning);
        assert_eq!(empty_rewards.quest_id, Some(hex(0x3001)));
    }

    #[test]
    fn zero_counts_are_warnings_and_nonzero_is_clean() {
        let mut book = valid_book();
        book.chapters[0].quests[0].tasks[0]
            .item
            .as_mut()
            .unwrap()
            .count = Some(0);
        let issues = validate_book(&book, None);
        let zero = find_issue(&issues, QuestIssueKind::ZeroCount);
        assert_eq!(zero.severity, QuestSeverity::Warning);
        assert_eq!(zero.quest_id, Some(hex(0x3001)));

        let mut book = valid_book();
        book.chapters[0].quests[0].rewards[0].count = Some(0);
        let issues = validate_book(&book, None);
        let zero = find_issue(&issues, QuestIssueKind::ZeroCount);
        assert_eq!(zero.severity, QuestSeverity::Warning);

        // Нулевой count внутри item stack награды.
        let mut book = valid_book();
        book.chapters[0].quests[0].rewards[0].item = Some(item_stack("minecraft:diamond", 0));
        let issues = validate_book(&book, None);
        assert!(issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::ZeroCount));

        // Ненулевое количество — без предупреждения (valid_book проверен выше).
        let book = valid_book();
        assert!(!validate_book(&book, None)
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::ZeroCount));
    }

    #[test]
    fn missing_items_only_checked_with_available_index() {
        let mut book = valid_book();
        book.chapters[0].quests[0].icon =
            Some(ItemStackValue::Id("minecraft:unknown_icon".to_string()));
        book.chapters[0].quests[0].tasks[0]
            .item
            .as_mut()
            .unwrap()
            .item = Some(ItemStackValue::Id("minecraft:unknown_task".to_string()));
        book.chapters[0].quests[0].rewards[0].item =
            Some(ItemStackValue::Id("minecraft:unknown_reward".to_string()));

        // Без индекса проверки предметов пропускаются.
        let issues = validate_book(&book, None);
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::MissingItem));

        // С индексом: известные предметы проходят, неизвестные дают предупреждение.
        let index = index_with(&[
            "minecraft:book",
            "minecraft:stone",
            "minecraft:diamond",
            "minecraft:unknown_icon",
        ]);
        let issues = validate_book(&book, Some(&index));
        let missing: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::MissingItem)
            .collect();
        assert_eq!(missing.len(), 2, "{missing:?}");
        for issue in &missing {
            assert_eq!(issue.severity, QuestSeverity::Warning);
            assert_eq!(issue.quest_id, Some(hex(0x3001)));
            assert_eq!(issue.chapter_id, Some(hex(0x2000)));
        }
        assert!(missing
            .iter()
            .any(|issue| issue.message.contains("unknown_task")));
        assert!(missing
            .iter()
            .any(|issue| issue.message.contains("unknown_reward")));

        // Все предметы в индексе — ошибок по предметам нет.
        let index = index_with(&[
            "minecraft:book",
            "minecraft:stone",
            "minecraft:diamond",
            "minecraft:unknown_icon",
            "minecraft:unknown_task",
            "minecraft:unknown_reward",
        ]);
        let issues = validate_book(&book, Some(&index));
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::MissingItem));
    }

    #[test]
    fn unavailable_index_skips_item_checks() {
        let mut book = valid_book();
        book.chapters[0].quests[0].icon =
            Some(ItemStackValue::Id("minecraft:unknown_icon".to_string()));
        let unavailable = analyze_items(ItemIndexInput::default(), &[]);
        assert!(!unavailable.available);
        let issues = validate_book(&book, Some(&unavailable));
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::MissingItem));
    }

    #[test]
    fn duplicate_titles_are_warnings_for_each_repeat() {
        let mut book = valid_book();
        let mut second = quest(0x3002, "Старт", 2.0, 0.0);
        second.description = Some(QuestText::line("Описание 2"));
        book.chapters[0].quests.push(second);
        let issues = validate_book(&book, None);
        let duplicates: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::DuplicateTitle)
            .collect();
        assert_eq!(duplicates.len(), 1, "{duplicates:?}");
        assert_eq!(duplicates[0].severity, QuestSeverity::Warning);
        assert_eq!(duplicates[0].quest_id, Some(hex(0x3002)));
        assert!(duplicates[0].message.contains("Старт"));
        assert!(duplicates[0].message.contains("0000000000003001"));

        // Разные заголовки — чисто.
        let mut unique = valid_book();
        let mut second = quest(0x3002, "Финиш", 2.0, 0.0);
        second.description = Some(QuestText::line("Описание 2"));
        unique.chapters[0].quests.push(second);
        assert!(!validate_book(&unique, None)
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::DuplicateTitle));
    }

    #[test]
    fn duplicate_titles_compare_translated_values() {
        let mut book = valid_book();
        let mut second = quest(0x3002, "Другой", 2.0, 0.0);
        second.title = Some(QuestText::lang_key("quest.0000000000003002.title"));
        second.description = Some(QuestText::line("Описание 2"));
        book.chapters[0].quests[0].title =
            Some(QuestText::lang_key("quest.0000000000003001.title"));
        book.chapters[0].quests.push(second);
        let mut lang = LangFile::new("en_us");
        lang.entries.push(LangEntry::Field {
            key: "quest.0000000000003001.title".to_string(),
            value: LangValue::String("Одинаковый заголовок".to_string()),
        });
        lang.entries.push(LangEntry::Field {
            key: "quest.0000000000003002.title".to_string(),
            value: LangValue::String("Одинаковый заголовок".to_string()),
        });
        book.translations.push(lang);
        let issues = validate_book(&book, None);
        let duplicates: Vec<_> = issues
            .iter()
            .filter(|issue| issue.kind == QuestIssueKind::DuplicateTitle)
            .collect();
        assert_eq!(duplicates.len(), 1, "{duplicates:?}");
        assert_eq!(duplicates[0].quest_id, Some(hex(0x3002)));
        assert!(duplicates[0].message.contains("Одинаковый заголовок"));

        // Разные переводы — предупреждения нет.
        book.translations[0].set_string("quest.0000000000003002.title", "Уникальный заголовок");
        let issues = validate_book(&book, None);
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::DuplicateTitle));

        // Отсутствующий перевод — title пропускается, предупреждения нет.
        book.translations[0].entries.clear();
        let issues = validate_book(&book, None);
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::DuplicateTitle));
    }

    #[test]
    fn missing_description_is_info() {
        let mut book = valid_book();
        book.chapters[0].quests[0].description = None;
        let issues = validate_book(&book, None);
        let info = find_issue(&issues, QuestIssueKind::MissingDescription);
        assert_eq!(info.severity, QuestSeverity::Info);
        assert_eq!(info.quest_id, Some(hex(0x3001)));
        assert_eq!(info.chapter_id, Some(hex(0x2000)));

        // Пустой inline-текст тоже считается отсутствием описания.
        book.chapters[0].quests[0].description = Some(QuestText::Inline(vec!["  ".to_string()]));
        let issues = validate_book(&book, None);
        assert!(issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::MissingDescription));

        // LangKey в модели считается наличием описания.
        book.chapters[0].quests[0].description =
            Some(QuestText::lang_key("quest.0000000000003001.quest_desc"));
        let issues = validate_book(&book, None);
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::MissingDescription));
    }

    #[test]
    fn overlapping_coordinates_are_info_within_chapter_only() {
        let mut book = valid_book();
        let second = quest(0x3002, "Второй", 0.0, 0.0);
        book.chapters[0].quests.push(second);
        let issues = validate_book(&book, None);
        let overlap = find_issue(&issues, QuestIssueKind::OverlappingCoordinates);
        assert_eq!(overlap.severity, QuestSeverity::Info);
        assert_eq!(overlap.quest_id, Some(hex(0x3002)));
        assert!(overlap.message.contains("0000000000003001"));
        assert!(overlap.message.contains("x=0"));

        // Тот же (x,y) в другой главе — не наложение.
        let mut other = valid_book();
        other.chapters.push(chapter(
            0x2001,
            "other",
            vec![quest(0x4001, "Другой", 0.0, 0.0)],
        ));
        let issues = validate_book(&other, None);
        assert!(!issues
            .iter()
            .any(|issue| issue.kind == QuestIssueKind::OverlappingCoordinates));
    }

    #[test]
    fn missing_required_task_fields_are_errors() {
        let cases: Vec<(QuestTask, &str)> = vec![
            (blank_task(0x4001, QuestTaskKind::Xp), "value"),
            (
                {
                    let mut task = blank_task(0x4001, QuestTaskKind::Xp);
                    task.value = Some(1);
                    task
                },
                "points",
            ),
            (blank_task(0x4001, QuestTaskKind::Dimension), "dimension"),
            (
                {
                    let mut task = blank_task(0x4001, QuestTaskKind::Dimension);
                    task.dimension = Some("  ".to_string());
                    task
                },
                "dimension",
            ),
            (blank_task(0x4001, QuestTaskKind::Stat), "stat"),
            (
                {
                    let mut task = blank_task(0x4001, QuestTaskKind::Stat);
                    task.stat = Some("minecraft:jump".to_string());
                    task
                },
                "value",
            ),
            (
                blank_task(0x4001, QuestTaskKind::Advancement),
                "advancement",
            ),
            (
                {
                    let mut task = blank_task(0x4001, QuestTaskKind::Advancement);
                    task.advancement = Some("minecraft:story/root".to_string());
                    task
                },
                "criterion",
            ),
            (blank_task(0x4001, QuestTaskKind::Biome), "biome"),
            (blank_task(0x4001, QuestTaskKind::Structure), "structure"),
            (blank_task(0x4001, QuestTaskKind::Gamestage), "stage"),
        ];
        for (task, field) in cases {
            let mut book = valid_book();
            book.chapters[0].quests[0].tasks = vec![task];
            let issues = validate_book(&book, None);
            let issue = issues
                .iter()
                .find(|issue| {
                    issue.kind == QuestIssueKind::MissingRequiredField
                        && issue.message.contains(field)
                })
                .unwrap_or_else(|| panic!("no missing field {field} in {issues:?}"));
            assert_eq!(issue.severity, QuestSeverity::Error);
            assert_eq!(issue.quest_id, Some(hex(0x3001)));
            assert_eq!(issue.chapter_id, Some(hex(0x2000)));
        }
    }

    #[test]
    fn missing_required_reward_fields_are_errors() {
        let cases: Vec<(QuestReward, &str)> = vec![
            (blank_reward(0x4101, QuestRewardKind::Toast), "description"),
            (blank_reward(0x4101, QuestRewardKind::Gamestage), "stage"),
            (
                blank_reward(0x4101, QuestRewardKind::Advancement),
                "advancement",
            ),
            (
                {
                    let mut reward = blank_reward(0x4101, QuestRewardKind::Advancement);
                    reward.advancement = Some(" ".to_string());
                    reward
                },
                "advancement",
            ),
            (
                {
                    let mut reward = blank_reward(0x4101, QuestRewardKind::Advancement);
                    reward.advancement = Some("minecraft:story/root".to_string());
                    reward
                },
                "criterion",
            ),
        ];
        for (reward, field) in cases {
            let mut book = valid_book();
            book.chapters[0].quests[0].rewards = vec![reward];
            let issues = validate_book(&book, None);
            let issue = issues
                .iter()
                .find(|issue| {
                    issue.kind == QuestIssueKind::MissingRequiredField
                        && issue.message.contains(field)
                })
                .unwrap_or_else(|| panic!("no missing field {field} in {issues:?}"));
            assert_eq!(issue.severity, QuestSeverity::Error);
            assert_eq!(issue.quest_id, Some(hex(0x3001)));
            assert_eq!(issue.chapter_id, Some(hex(0x2000)));
        }
    }

    #[test]
    fn required_fields_present_and_optional_fields_are_clean() {
        let mut book = valid_book();
        let mut xp = blank_task(0x4001, QuestTaskKind::Xp);
        xp.value = Some(1);
        xp.points = Some(false);
        let mut dimension = blank_task(0x4002, QuestTaskKind::Dimension);
        dimension.dimension = Some("minecraft:overworld".to_string());
        let mut stat = blank_task(0x4003, QuestTaskKind::Stat);
        stat.stat = Some("minecraft:jump".to_string());
        stat.value = Some(1);
        let mut adv = blank_task(0x4004, QuestTaskKind::Advancement);
        adv.advancement = Some("minecraft:story/root".to_string());
        adv.criterion = Some(String::new());
        let mut biome = blank_task(0x4005, QuestTaskKind::Biome);
        biome.biome = Some("minecraft:plains".to_string());
        let mut structure = blank_task(0x4006, QuestTaskKind::Structure);
        structure.structure = Some("minecraft:mineshaft".to_string());
        let mut gamestage = blank_task(0x4007, QuestTaskKind::Gamestage);
        gamestage.stage = Some(String::new());
        // Не обязательные поля: kill/command/xp_levels/table-награды.
        let kill = blank_task(0x4008, QuestTaskKind::Kill);
        book.chapters[0].quests[0].tasks =
            vec![xp, dimension, stat, adv, biome, structure, gamestage, kill];

        let mut toast = blank_reward(0x4101, QuestRewardKind::Toast);
        toast.description = Some(String::new());
        let mut gamestage_reward = blank_reward(0x4102, QuestRewardKind::Gamestage);
        gamestage_reward.stage = Some(String::new());
        let mut adv_reward = blank_reward(0x4103, QuestRewardKind::Advancement);
        adv_reward.advancement = Some("minecraft:story/root".to_string());
        adv_reward.criterion = Some(String::new());
        let xp_levels = blank_reward(0x4104, QuestRewardKind::XpLevels);
        let command = blank_reward(0x4105, QuestRewardKind::Command);
        let random = blank_reward(0x4106, QuestRewardKind::Random);
        book.chapters[0].quests[0].rewards = vec![
            toast,
            gamestage_reward,
            adv_reward,
            xp_levels,
            command,
            random,
        ];

        let issues = validate_book(&book, None);
        assert!(
            !issues
                .iter()
                .any(|issue| issue.kind == QuestIssueKind::MissingRequiredField),
            "{issues:?}"
        );
    }

    #[test]
    fn unknown_task_and_reward_types_are_not_issue_kinds() {
        let mut book = valid_book();
        let quest = &mut book.chapters[0].quests[0];
        quest.tasks[0].kind = QuestTaskKind::Unknown("mod_task".to_string());
        quest.tasks[0].item = None;
        quest.rewards[0].kind = QuestRewardKind::Unknown("mod_reward".to_string());
        quest.rewards[0].item = None;
        let issues = validate_book(&book, None);
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn validates_one_thousand_quests_under_200ms() {
        let mut quests = Vec::with_capacity(1000);
        let mut rewards = Vec::new();
        for index in 0..1000u64 {
            let id = 0x3000_0000 + index + 1;
            let mut current = quest(id, &format!("Квест {index}"), index as f64, 0.0);
            if index > 0 {
                current.dependencies = vec![QuestRef::from_hex(hex(0x3000_0000 + index))];
            }
            quests.push(current);
            rewards.push(hex(id));
        }
        let mut book = book(vec![chapter(0x2000, "big", quests)]);
        book.chapters[0].quests.truncate(1000);
        let index = index_with(&["minecraft:book", "minecraft:stone", "minecraft:diamond"]);

        let started = Instant::now();
        let issues = validate_book(&book, Some(&index));
        let elapsed = started.elapsed();
        println!("validate_book: 1000 квестов за {elapsed:?}");
        assert!(issues.is_empty(), "{} issues", issues.len());
        assert!(
            elapsed < Duration::from_millis(200),
            "валидация 1000 квестов заняла {elapsed:?} (> 200 мс)"
        );
    }
}
