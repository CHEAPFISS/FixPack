use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fixpack_core::domain::quest::{
    Chapter, ChapterGroup, ChapterImage, GroupRef, HexId, ItemStackValue, LangEntry, LangValue,
    Quest, QuestBookProfile, QuestLink, QuestRef, QuestReward, QuestRewardKind, QuestTask,
    QuestTaskKind, QuestText, RawCompound, RawTag, TableRef,
};
use fixpack_core::{
    list_quest_backups, load_quest_book, preview_quest_book_save, restore_quest_backup,
    save_quest_book, ImportError, LangLayout, QuestIssueKind, UnsupportedBookReason,
};

fn make_instance(root: &Path, name: &str, mc_version: &str) -> PathBuf {
    let inst = root.join(name);
    fs::create_dir_all(inst.join("minecraft/mods")).unwrap();
    let mmc = format!(
        r#"{{"components":[{{"uid":"net.minecraft","version":"{mc_version}"}},{{"uid":"net.neoforged","version":"21.1.268"}}]}}"#
    );
    fs::write(inst.join("mmc-pack.json"), mmc).unwrap();
    fs::create_dir_all(quests_dir(&inst)).unwrap();
    inst
}

fn quests_dir(inst: &Path) -> PathBuf {
    inst.join("minecraft/config/ftbquests/quests")
}

fn write_file(base: &Path, relative: &str, content: &str) {
    let path = base.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn read_file(base: &Path, relative: &str) -> String {
    fs::read_to_string(base.join(relative)).unwrap()
}

fn empty_chapter(id: &str, filename: &str, group: &str) -> Chapter {
    Chapter {
        id: HexId::parse(id).unwrap(),
        filename: filename.to_string(),
        group: GroupRef::parse_hex(group),
        order_index: 0,
        title: None,
        subtitle: None,
        icon: None,
        always_invisible: None,
        default_quest_shape: None,
        default_quest_size: None,
        default_hide_dependency_lines: None,
        images: vec![],
        default_min_width: None,
        progression_mode: None,
        consume_items: None,
        hide_quest_details_until_startable: None,
        hide_quest_until_deps_visible: None,
        hide_quest_until_deps_complete: None,
        default_repeatable_quest: None,
        require_sequential_tasks: None,
        autofocus_id: None,
        quests: vec![],
        quest_links: vec![],
        raw: Default::default(),
    }
}

const MOVE_SOURCE_120: &str = r#"{
	id: "2000000000000001"
	group: ""
	order_index: 0
	filename: "source"
	title: "Source Chapter"
	// chapter comment stays
	quests: [
		// before first quest
		{
			id: "3000000000000001"
			x: 0.0d
			y: 0.0d
			title: "Wanderer"
			// wanderer comment
			unknown_wanderer: "keep"
			dependencies: ["3000000000000003"]
			tasks: []
			rewards: []
		}
		// between quests
		{
			id: "3000000000000003"
			x: 1.0d
			y: 0.0d
			title: "Anchor"
			// anchor comment
			tasks: []
			rewards: []
		}
		// after quests
	]
	quest_links: []
}
"#;

const MOVE_TARGET_120: &str = r#"{
	id: "2000000000000002"
	group: ""
	order_index: 1
	filename: "target"
	title: "Target Chapter"
	// target chapter comment
	quests: []
	quest_links: []
}
"#;

fn write_move_fixture(inst: &Path) {
    let dir = quests_dir(inst);
    write_file(&dir, "data.snbt", DATA_120);
    write_file(&dir, "chapters/source.snbt", MOVE_SOURCE_120);
    write_file(&dir, "chapters/target.snbt", MOVE_TARGET_120);
}

fn move_quest_in_book(
    book: &fixpack_core::domain::quest::QuestBook,
    quest_id: &str,
    target_filename: &str,
) -> fixpack_core::domain::quest::QuestBook {
    let mut book = book.clone();
    let quest_id = HexId::parse(quest_id).unwrap();
    let source_index = book
        .chapters
        .iter()
        .position(|chapter| chapter.quests.iter().any(|quest| quest.id == quest_id))
        .expect("source chapter");
    let quest_index = book.chapters[source_index]
        .quests
        .iter()
        .position(|quest| quest.id == quest_id)
        .expect("quest");
    let quest = book.chapters[source_index].quests.remove(quest_index);
    let target_index = book
        .chapters
        .iter()
        .position(|chapter| chapter.filename == target_filename)
        .expect("target chapter");
    book.chapters[target_index].quests.push(quest);
    book
}

const LINKS_CHAPTER_120: &str = r#"{
	id: "2000000000000011"
	group: ""
	order_index: 0
	filename: "links"
	title: "Links Chapter"
	quests: [
		{
			id: "3000000000000011"
			x: 0.0d
			y: 0.0d
			title: "Linked Target"
			tasks: []
			rewards: []
		}
		{
			id: "3000000000000012"
			x: 1.0d
			y: 0.0d
			title: "Second Target"
			tasks: []
			rewards: []
		}
	]
	quest_links: [
		// first link comment
		{
			id: "5000000000000011"
			linked_quest: "3000000000000011"
			x: 0.0d
			y: 1.0d
			// link unknown field
			unknown_link: "keep"
		}
		// between links
		{
			id: "5000000000000012"
			linked_quest: "3000000000000012"
			x: 2.0d
			y: 1.0d
		}
		// after links
	]
}
"#;

const IMAGES_CHAPTER_120: &str = r#"{
	id: "2000000000000021"
	group: ""
	order_index: 0
	filename: "images"
	title: "Images Chapter"
	quests: []
	images: [
		// image comment
		{
			id: "6000000000000011"
			image: "minecraft:textures/block/stone.png"
			x: 1.0d
			y: 2.0d
			width: 3.0d
			height: 4.0d
			rotation: 15.0d
			// unknown image field
			unknown_image: "keep"
		}
	]
	quest_links: []
}
"#;

fn write_links_fixture(inst: &Path) {
    let dir = quests_dir(inst);
    write_file(&dir, "data.snbt", DATA_120);
    write_file(&dir, "chapters/links.snbt", LINKS_CHAPTER_120);
}

fn write_images_fixture(inst: &Path) {
    let dir = quests_dir(inst);
    write_file(&dir, "data.snbt", DATA_120);
    write_file(&dir, "chapters/images.snbt", IMAGES_CHAPTER_120);
}

const SPECIAL_TASKS_REWARDS_120: &str = r#"{
	id: "2000000000000031"
	group: ""
	order_index: 0
	filename: "special"
	title: "Special"
	quests: [
		{
			id: "3000000000000031"
			x: 0.0d
			y: 0.0d
			title: "Special Quest"
			tasks: [
				// task xp comment
				{
					id: "4000000000000031"
					type: "xp"
					value: 5L
					points: false
					// xp unknown
					unknown_xp: "keep"
				}
				{
					id: "4000000000000032"
					type: "kill"
					entity: "minecraft:skeleton"
					value: 50L
					unknown_kill: 1
				}
				{
					id: "4000000000000033"
					type: "dimension"
					dimension: "minecraft:the_nether"
					unknown_dimension: "keep"
				}
				{
					id: "4000000000000034"
					type: "stat"
					stat: "minecraft:walk_one_cm"
					value: 100
					unknown_stat: "keep"
				}
				{
					id: "4000000000000035"
					type: "advancement"
					advancement: "minecraft:story/mine_stone"
					criterion: "has_stone"
					unknown_adv: "keep"
				}
				{
					id: "4000000000000036"
					type: "biome"
					biome: "minecraft:desert"
				}
				{
					id: "4000000000000037"
					type: "structure"
					structure: "minecraft:village_plains"
				}
				{
					id: "4000000000000038"
					type: "gamestage"
					stage: "iron_age"
				}
			]
			rewards: [
				// reward xp_levels comment
				{
					id: "4100000000000031"
					type: "xp_levels"
					xp_levels: 3
					// xp_levels unknown
					unknown_levels: "keep"
				}
				{
					id: "4100000000000032"
					type: "toast"
					description: "Hello toast"
				}
				{
					id: "4100000000000033"
					type: "gamestage"
					stage: "iron_age"
					remove: false
				}
				{
					id: "4100000000000034"
					type: "advancement"
					advancement: "minecraft:story/mine_stone"
					criterion: "has_stone"
				}
				{
					id: "4100000000000035"
					type: "random"
					table_id: 5764607523034234881L
				}
				{
					id: "4100000000000036"
					type: "choice"
					table_id: 5764607523034234881L
				}
				{
					id: "4100000000000037"
					type: "loot"
					table_id: 5764607523034234881L
				}
				{
					id: "4100000000000038"
					type: "all_table"
					table_id: 5764607523034234881L
				}
			]
		}
	]
	quest_links: []
}
"#;

fn write_special_fixture(inst: &Path) {
    let dir = quests_dir(inst);
    write_file(&dir, "data.snbt", DATA_120);
    write_file(&dir, "chapters/special.snbt", SPECIAL_TASKS_REWARDS_120);
}

fn find_task<'a>(quest: &'a Quest, id: &str) -> &'a QuestTask {
    let id = HexId::parse(id).unwrap();
    quest.tasks.iter().find(|task| task.id == id).expect("task")
}

fn find_reward<'a>(quest: &'a Quest, id: &str) -> &'a QuestReward {
    let id = HexId::parse(id).unwrap();
    quest
        .rewards
        .iter()
        .find(|reward| reward.id == id)
        .expect("reward")
}

fn new_task(id: &str, kind: QuestTaskKind) -> QuestTask {
    QuestTask {
        id: HexId::parse(id).unwrap(),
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

fn new_reward(id: &str, kind: QuestRewardKind) -> QuestReward {
    QuestReward {
        id: HexId::parse(id).unwrap(),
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

const DATA_120: &str = r#"{
	version: 13
	default_reward_team: true
	default_consume_items: false
	default_autoclaim_rewards: "disabled"
	default_quest_shape: "square"
	grid_scale: 0.5d
	// global comment
	unknown_global: { flag: 1b }
}
"#;

const CHAPTER_120: &str = r#"{
	id: "2000000000000001"
	group: ""
	order_index: 0
	filename: "getting_started"
	title: "Getting Started"
	subtitle: ["Line one", "Line two"]
	always_invisible: false
	default_quest_shape: "square"
	default_hide_dependency_lines: false
	// chapter comment
	unknown_chapter: "keep"
	quests: [
		{
			id: "3000000000000001"
			x: 1.5d
			y: -2.0d
			shape: "square"
			title: "Original Quest"
			subtitle: "Sub"
			description: ["Desc line"]
			icon: "minecraft:book"
			hide_dependency_lines: false
			invisible_until_tasks: 2
			// quest comment
			unknown_quest_field: "keep"
			tasks: [
				{
					id: "4000000000000001"
					type: "item"
					item: {
						id: "minecraft:stone"
						Count: 1b
						tag: {display: {Name: "Stone"}}
					}
					count: 64L
					consume_items: true
					match_nbt: false
					task_screen_only: false
					// task comment
					unknown_task: 1
				}
			]
			rewards: [
				{
					id: "4100000000000001"
					type: "item"
					item: "minecraft:diamond"
					count: 4
					// reward comment
					unknown_reward: true
				}
			]
		}
	]
	quest_links: []
}
"#;

fn write_minimal_120(inst: &Path) {
    let dir = quests_dir(inst);
    write_file(&dir, "data.snbt", DATA_120);
    write_file(&dir, "chapters/getting_started.snbt", CHAPTER_120);
    write_file(&dir, "extra/notes.txt", "unknown file stays untouched\n");
}

fn write_groups_and_table(inst: &Path) {
    let dir = quests_dir(inst);
    write_minimal_120(inst);
    write_file(
        &dir,
        "chapter_groups.snbt",
        r#"{
	// groups comment
	chapter_groups: [
		{
			id: "1000000000000001"
			title: "Main Group"
			unknown_group: 2
		}
	]
}
"#,
    );
    write_file(
        &dir,
        "chapters/second_chapter.snbt",
        r#"{
	id: "2000000000000002"
	group: "1000000000000001"
	order_index: 0
	filename: "second_chapter"
	title: "Second Chapter"
	unknown_second: true
	quests: []
	quest_links: []
}
"#,
    );
    write_file(
        &dir,
        "reward_tables/starter.snbt",
        r#"{
	id: "5000000000000001"
	order_index: 0
	empty_weight: 2.0f
	loot_size: 2
	hide_tooltip: false
	use_title: true
	rewards: [
		{
			id: "5100000000000001"
			item: "minecraft:iron_ingot"
			count: 8
			weight: 5.0f
			// table entry comment
			unknown_entry: "keep"
		}
		{
			id: "5100000000000002"
			type: "xp"
			xp: 100
			weight: 1.0f
		}
	]
	loot_crate: {
		string_id: "starter"
		item_name: "Starter Crate"
		color: 16755200
		glow: true
		drops: {
			passive: 10
			monster: 100
			boss: 250
		}
		// crate comment
		unknown_crate: 1
	}
	// table comment
	unknown_table: "keep"
}
"#,
    );
}

#[test]
fn minimal_book_roundtrip_without_changes() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Minimal", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let before_data = read_file(&dir, "data.snbt");
    let before_chapter = read_file(&dir, "chapters/getting_started.snbt");
    let before_unknown = read_file(&dir, "extra/notes.txt");

    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(loaded.book.version, 13);
    assert_eq!(loaded.book.profile, QuestBookProfile::Legacy);
    assert_eq!(loaded.metadata.lang_layout, LangLayout::None);
    assert!(loaded.metadata.unsupported.is_none());
    assert!(!loaded.metadata.read_only);
    assert!(loaded.metadata.minecraft_version.as_deref() == Some("1.20.1"));
    assert!(!loaded.metadata.file_snapshots.is_empty());
    let data_snapshot = loaded
        .metadata
        .file_snapshots
        .iter()
        .find(|snapshot| snapshot.relative_path == "data.snbt")
        .expect("data snapshot");
    assert_eq!(data_snapshot.sha1.len(), 40);
    assert!(loaded
        .metadata
        .file_snapshots
        .iter()
        .any(|snapshot| snapshot.relative_path == "extra/notes.txt"));

    let chapter = &loaded.book.chapters[0];
    assert_eq!(chapter.filename, "getting_started");
    assert_eq!(chapter.title, Some(QuestText::line("Getting Started")));
    assert_eq!(
        chapter.subtitle,
        Some(QuestText::Inline(vec![
            "Line one".to_string(),
            "Line two".to_string()
        ]))
    );
    assert_eq!(chapter.quests.len(), 1);
    let quest = &chapter.quests[0];
    assert_eq!(quest.title, Some(QuestText::line("Original Quest")));
    assert_eq!(quest.invisible_until_tasks, Some(2));
    assert_eq!(quest.tasks.len(), 1);
    let task = &quest.tasks[0];
    assert_eq!(task.kind, QuestTaskKind::Item);
    let item = task.item.as_ref().unwrap().item.as_ref().unwrap();
    assert!(matches!(
        item,
        ItemStackValue::LegacyCompound {
            id,
            count: Some(1),
            tag: Some(_)
        } if id == "minecraft:stone"
    ));
    assert_eq!(quest.rewards.len(), 1);
    assert_eq!(
        quest.rewards[0].item,
        Some(ItemStackValue::Id("minecraft:diamond".to_string()))
    );
    assert!(quest.raw.entries.iter().any(|entry| matches!(
        entry,
        fixpack_core::domain::quest::RawEntry::Comment(text) if text == "// quest comment"
    )));
    assert!(loaded.book.raw.entries.iter().any(|entry| matches!(
        entry,
        fixpack_core::domain::quest::RawEntry::Comment(text) if text == "// global comment"
    )));

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &loaded.book, snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    assert!(preview.added_files.is_empty(), "{preview:?}");
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    let saved = save_quest_book(&inst, &loaded.book, snapshots).unwrap();
    assert!(saved.changed_files.is_empty());
    assert!(saved.backup_path.is_none());
    assert_eq!(saved.reimported.book, loaded.book);
    assert_eq!(read_file(&dir, "data.snbt"), before_data);
    assert_eq!(
        read_file(&dir, "chapters/getting_started.snbt"),
        before_chapter
    );
    assert_eq!(read_file(&dir, "extra/notes.txt"), before_unknown);
}

#[test]
fn groups_chapters_and_reward_tables_load_and_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Groups", "1.20.1");
    write_groups_and_table(&inst);
    let dir = quests_dir(&inst);

    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(loaded.book.chapter_groups.len(), 1);
    assert_eq!(
        loaded.book.chapter_groups[0].id,
        HexId::parse("1000000000000001").unwrap()
    );
    assert_eq!(
        loaded.book.chapter_groups[0].title,
        Some(QuestText::line("Main Group"))
    );
    assert_eq!(loaded.book.chapters.len(), 2);
    assert_eq!(loaded.book.reward_tables.len(), 1);
    let table = &loaded.book.reward_tables[0];
    assert_eq!(table.id, HexId::from_u64(0x5000_0000_0000_0001));
    assert_eq!(table.filename, "starter");
    assert_eq!(table.rewards.len(), 2);
    assert_eq!(table.rewards[0].weight, Some(5.0));
    assert_eq!(
        table.rewards[0].id,
        Some(HexId::from_u64(0x5100_0000_0000_0001))
    );
    assert_eq!(table.rewards[1].kind.as_str(), "xp");
    assert_eq!(table.rewards[1].xp, Some(100));
    let loot_crate = table.loot_crate.as_ref().expect("crate");
    assert_eq!(loot_crate.string_id.as_deref(), Some("starter"));
    let drops = loot_crate.drops.as_ref().expect("drops");
    assert_eq!(
        (drops.passive, drops.monster, drops.boss),
        (Some(10), Some(100), Some(250))
    );

    let occupied = loaded.book.occupied_ids();
    assert!(occupied.contains(&table.id));
    assert!(occupied.contains(&HexId::from_u64(0x5100_0000_0000_0001)));
    assert!(occupied.contains(&HexId::from_u64(0x5100_0000_0000_0002)));

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &loaded.book, snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");

    let mut edited = loaded.book.clone();
    edited.reward_tables[0].rewards[0].weight = Some(7.5);
    let preview = preview_quest_book_save(&inst, &edited, snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["reward_tables/starter.snbt"]);
    assert!(preview.added_files.is_empty());
    let saved = save_quest_book(&inst, &edited, snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["reward_tables/starter.snbt"]);
    assert!(saved.backup_path.is_some());
    assert_eq!(
        saved.reimported.book.reward_tables[0].rewards[0].weight,
        Some(7.5)
    );

    let updated_table = read_file(&dir, "reward_tables/starter.snbt");
    assert!(updated_table.contains("// table comment"));
    assert!(updated_table.contains("unknown_table: \"keep\""));
    assert!(updated_table.contains("// crate comment"));
    assert!(updated_table.contains("// table entry comment"));
    assert!(updated_table.contains("unknown_entry"));

    // Неизвестный файл и прочие файлы не изменились.
    assert_eq!(
        read_file(&dir, "extra/notes.txt"),
        "unknown file stays untouched\n"
    );
    assert_eq!(read_file(&dir, "data.snbt"), DATA_120);
}

#[test]
fn rename_add_delete_quest_touches_only_chapter_file() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Edits", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let before_data = read_file(&dir, "data.snbt");
    let before_notes = read_file(&dir, "extra/notes.txt");

    // Переименование квеста.
    let loaded = load_quest_book(&inst).unwrap();
    let mut snapshots = loaded.metadata.file_snapshots;
    let mut renamed = loaded.book.clone();
    renamed.chapters[0].quests[0].title = Some(QuestText::line("Renamed Quest"));
    let preview = preview_quest_book_save(&inst, &renamed, &snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["chapters/getting_started.snbt"]);
    assert!(preview.added_files.is_empty());
    assert!(preview.conflicts.is_empty());
    let saved = save_quest_book(&inst, &renamed, &snapshots).unwrap();
    snapshots = saved.reimported.metadata.file_snapshots.clone();
    assert_eq!(saved.changed_files, vec!["chapters/getting_started.snbt"]);
    assert!(saved.backup_path.is_some());
    assert_eq!(
        saved.reimported.book.chapters[0].quests[0].title,
        Some(QuestText::line("Renamed Quest"))
    );
    let chapter_text = read_file(&dir, "chapters/getting_started.snbt");
    assert!(chapter_text.contains("Renamed Quest"));
    assert!(chapter_text.contains("// chapter comment"));
    assert!(chapter_text.contains("// quest comment"));
    assert!(chapter_text.contains("// task comment"));
    assert!(chapter_text.contains("unknown_quest_field"));
    assert!(chapter_text.contains("unknown_task"));
    assert_eq!(read_file(&dir, "data.snbt"), before_data);
    assert_eq!(read_file(&dir, "extra/notes.txt"), before_notes);

    // Добавление квеста в главу.
    let mut added = saved.reimported.book.clone();
    let new_id = HexId::parse("3000000000000099").unwrap();
    added.chapters[0].quests.push(Quest {
        id: new_id.clone(),
        x: 5.0,
        y: 0.0,
        shape: Some("square".to_string()),
        title: Some(QuestText::line("Added Quest")),
        subtitle: None,
        description: None,
        icon: None,
        guide_page: None,
        disable_recipe_mod: None,
        hide_dependency_lines: None,
        hide_dependent_lines: None,
        min_required_dependencies: None,
        dependencies: vec![],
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
        tasks: vec![],
        rewards: vec![],
        raw: Default::default(),
    });
    let saved = save_quest_book(&inst, &added, &snapshots).unwrap();
    snapshots = saved.reimported.metadata.file_snapshots.clone();
    assert_eq!(saved.changed_files, vec!["chapters/getting_started.snbt"]);
    assert_eq!(saved.reimported.book.chapters[0].quests.len(), 2);
    assert_eq!(saved.reimported.book.chapters[0].quests[1].id, new_id);
    assert_eq!(
        saved.reimported.book.chapters[0].quests[1].title,
        Some(QuestText::line("Added Quest"))
    );

    // Удаление квеста.
    let mut removed = saved.reimported.book.clone();
    removed.chapters[0].quests.remove(0);
    let saved = save_quest_book(&inst, &removed, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/getting_started.snbt"]);
    assert_eq!(saved.reimported.book.chapters[0].quests.len(), 1);
    assert_eq!(saved.reimported.book.chapters[0].quests[0].id, new_id);
    assert_eq!(read_file(&dir, "data.snbt"), before_data);
    assert_eq!(read_file(&dir, "extra/notes.txt"), before_notes);
}

#[test]
fn added_chapter_creates_only_new_file() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "AddChapter", "1.20.1");
    write_minimal_120(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let mut book = loaded.book.clone();
    book.chapters.push(Chapter {
        id: HexId::parse("2000000000000002").unwrap(),
        filename: "added".to_string(),
        group: Default::default(),
        order_index: 1,
        title: Some(QuestText::line("Added Chapter")),
        subtitle: None,
        icon: None,
        always_invisible: None,
        default_quest_shape: None,
        default_quest_size: None,
        default_hide_dependency_lines: None,
        images: vec![],
        default_min_width: None,
        progression_mode: None,
        consume_items: None,
        hide_quest_details_until_startable: None,
        hide_quest_until_deps_visible: None,
        hide_quest_until_deps_complete: None,
        default_repeatable_quest: None,
        require_sequential_tasks: None,
        autofocus_id: None,
        quests: vec![],
        quest_links: vec![],
        raw: Default::default(),
    });
    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    assert_eq!(preview.added_files, vec!["chapters/added.snbt"]);
    assert!(preview.removed_files.is_empty(), "{preview:?}");
    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/added.snbt"]);
    assert!(saved.removed_files.is_empty());
    assert_eq!(saved.reimported.book.chapters.len(), 2);
    let added_chapter = saved
        .reimported
        .book
        .chapters
        .iter()
        .find(|chapter| chapter.filename == "added")
        .expect("added chapter");
    assert_eq!(added_chapter.title, Some(QuestText::line("Added Chapter")));
}

#[test]
fn new_chapter_in_group_writes_id_filename_and_group() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "NewChapterGroup", "1.20.1");
    write_groups_and_table(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let before_data = read_file(&dir, "data.snbt");
    let before_groups = read_file(&dir, "chapter_groups.snbt");
    let before_first = read_file(&dir, "chapters/getting_started.snbt");

    let mut book = loaded.book.clone();
    let mut chapter = empty_chapter("2000000000000003", "third_chapter", "1000000000000001");
    chapter.order_index = 5;
    chapter.title = Some(QuestText::line("Third Chapter"));
    book.chapters.push(chapter);

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    assert_eq!(preview.added_files, vec!["chapters/third_chapter.snbt"]);
    assert!(preview.removed_files.is_empty(), "{preview:?}");
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert!(saved.changed_files == vec!["chapters/third_chapter.snbt"]);
    assert!(saved.removed_files.is_empty());
    let added = saved
        .reimported
        .book
        .chapters
        .iter()
        .find(|chapter| chapter.id == HexId::parse("2000000000000003").unwrap())
        .expect("new chapter");
    assert_eq!(added.filename, "third_chapter");
    assert_eq!(added.group, GroupRef::parse_hex("1000000000000001"));
    assert_eq!(added.order_index, 5);
    assert_eq!(added.title, Some(QuestText::line("Third Chapter")));
    let text = read_file(&dir, "chapters/third_chapter.snbt");
    assert!(text.contains("id: \"2000000000000003\""), "{text}");
    assert!(text.contains("filename: \"third_chapter\""), "{text}");
    assert!(text.contains("group: \"1000000000000001\""), "{text}");
    assert!(text.contains("order_index: 5"), "{text}");
    assert!(text.contains("title: \"Third Chapter\""), "{text}");
    assert_eq!(read_file(&dir, "data.snbt"), before_data);
    assert_eq!(read_file(&dir, "chapter_groups.snbt"), before_groups);
    assert_eq!(
        read_file(&dir, "chapters/getting_started.snbt"),
        before_first
    );
}

#[test]
fn new_modern_chapter_writes_title_to_lang() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "ModernChapter", "1.21.1");
    write_modern_121(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(loaded.book.profile, QuestBookProfile::Modern);
    let before_lang = read_file(&dir, "lang/en_us.snbt");

    let mut book = loaded.book.clone();
    let mut chapter = empty_chapter("2000000000000003", "chapter_2000000000000003", "");
    chapter.title = Some(QuestText::line("New Modern Chapter"));
    book.chapters.push(chapter);

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert!(preview.changed_files == vec!["lang/en_us.snbt"]);
    assert_eq!(
        preview.added_files,
        vec!["chapters/chapter_2000000000000003.snbt"]
    );
    assert!(preview.removed_files.is_empty(), "{preview:?}");
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert_eq!(
        saved.changed_files,
        vec!["chapters/chapter_2000000000000003.snbt", "lang/en_us.snbt"]
    );
    assert!(saved.removed_files.is_empty());
    let chapter_text = read_file(&dir, "chapters/chapter_2000000000000003.snbt");
    assert!(
        !chapter_text.contains("New Modern Chapter"),
        "{chapter_text}"
    );
    assert!(
        chapter_text.contains("id: \"2000000000000003\""),
        "{chapter_text}"
    );
    assert!(
        chapter_text.contains("filename: \"chapter_2000000000000003\""),
        "{chapter_text}"
    );
    let lang_text = read_file(&dir, "lang/en_us.snbt");
    assert!(lang_text.contains("New Modern Chapter"), "{lang_text}");
    assert!(
        lang_text.contains("chapter.2000000000000003.title"),
        "{lang_text}"
    );
    assert!(
        lang_text.contains("// комментарий внутри списка строк"),
        "{lang_text}"
    );
    assert_ne!(lang_text, before_lang);
    let added = saved
        .reimported
        .book
        .chapters
        .iter()
        .find(|chapter| chapter.filename == "chapter_2000000000000003")
        .expect("new modern chapter");
    assert_eq!(
        added.title,
        Some(QuestText::LangKey(
            "chapter.2000000000000003.title".to_string()
        ))
    );

    // Новая группа в Modern-книге: заголовок уходит в lang, файл создаётся.
    let mut with_group = saved.reimported.book.clone();
    let group_id = HexId::parse("1000000000000002").unwrap();
    with_group.chapter_groups.push(ChapterGroup {
        id: group_id.clone(),
        title: Some(QuestText::line("Modern Group")),
        raw: Default::default(),
    });
    let snapshots = &saved.reimported.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &with_group, snapshots).unwrap();
    assert_eq!(preview.added_files, vec!["chapter_groups.snbt"]);
    assert_eq!(preview.changed_files, vec!["lang/en_us.snbt"]);
    let saved = save_quest_book(&inst, &with_group, snapshots).unwrap();
    let lang_text = read_file(&dir, "lang/en_us.snbt");
    assert!(lang_text.contains("Modern Group"), "{lang_text}");
    assert!(
        lang_text.contains("chapter_group.1000000000000002.title"),
        "{lang_text}"
    );
    let added_group = saved
        .reimported
        .book
        .chapter_groups
        .iter()
        .find(|group| group.id == group_id)
        .expect("new group");
    assert_eq!(
        added_group.title,
        Some(QuestText::LangKey(
            "chapter_group.1000000000000002.title".to_string()
        ))
    );
}

#[test]
fn delete_empty_chapter_removes_only_its_file() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "DeleteEmptyChapter", "1.20.1");
    write_groups_and_table(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let before_data = read_file(&dir, "data.snbt");
    let before_groups = read_file(&dir, "chapter_groups.snbt");
    let before_first = read_file(&dir, "chapters/getting_started.snbt");
    let before_table = read_file(&dir, "reward_tables/starter.snbt");

    let mut book = loaded.book.clone();
    let removed_id = HexId::parse("2000000000000002").unwrap();
    book.chapters.retain(|chapter| chapter.id != removed_id);

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    assert!(preview.added_files.is_empty(), "{preview:?}");
    assert_eq!(preview.removed_files, vec!["chapters/second_chapter.snbt"]);
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert!(saved.changed_files.is_empty(), "{saved:?}");
    assert_eq!(saved.removed_files, vec!["chapters/second_chapter.snbt"]);
    assert!(saved.backup_path.is_some());
    assert!(!dir.join("chapters/second_chapter.snbt").exists());
    assert_eq!(saved.reimported.book.chapters.len(), 1);
    assert_eq!(read_file(&dir, "data.snbt"), before_data);
    assert_eq!(read_file(&dir, "chapter_groups.snbt"), before_groups);
    assert_eq!(
        read_file(&dir, "chapters/getting_started.snbt"),
        before_first
    );
    assert_eq!(read_file(&dir, "reward_tables/starter.snbt"), before_table);
}

#[test]
fn delete_chapter_with_quests_removes_file() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "DeleteQuestChapter", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let before_data = read_file(&dir, "data.snbt");

    let mut book = loaded.book.clone();
    assert_eq!(book.chapters[0].quests.len(), 1);
    book.chapters.clear();

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert_eq!(preview.removed_files, vec!["chapters/getting_started.snbt"]);
    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert_eq!(saved.removed_files, vec!["chapters/getting_started.snbt"]);
    assert!(saved.changed_files.is_empty(), "{saved:?}");
    assert!(!dir.join("chapters/getting_started.snbt").exists());
    assert!(saved.reimported.book.chapters.is_empty());
    assert_eq!(read_file(&dir, "data.snbt"), before_data);
}

#[test]
fn externally_modified_deleted_chapter_is_a_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "DeleteConflict", "1.20.1");
    write_groups_and_table(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let mut book = loaded.book.clone();
    book.chapters
        .retain(|chapter| chapter.filename != "second_chapter");

    let external = read_file(&dir, "chapters/second_chapter.snbt")
        .replace("Second Chapter", "External Chapter");
    fs::write(dir.join("chapters/second_chapter.snbt"), &external).unwrap();

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert!(!preview.conflicts.is_empty(), "{preview:?}");
    assert!(preview
        .conflicts
        .iter()
        .any(|message| message.contains("second_chapter.snbt")));
    assert!(preview.removed_files.is_empty(), "{preview:?}");
    assert!(matches!(
        save_quest_book(&inst, &book, snapshots),
        Err(ImportError::QuestBookConflict(_))
    ));
    assert_eq!(read_file(&dir, "chapters/second_chapter.snbt"), external);
    assert!(list_quest_backups(&inst).unwrap().is_empty());
}

#[test]
fn group_create_rename_and_delete_preserve_comments() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "GroupCrud", "1.20.1");
    write_groups_and_table(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let mut snapshots = loaded.metadata.file_snapshots.clone();
    let mut book = loaded.book.clone();

    // Создание новой группы.
    let new_group_id = HexId::parse("1000000000000002").unwrap();
    book.chapter_groups.push(ChapterGroup {
        id: new_group_id.clone(),
        title: Some(QuestText::line("New Group")),
        raw: Default::default(),
    });
    let preview = preview_quest_book_save(&inst, &book, &snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["chapter_groups.snbt"]);
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    snapshots = saved.reimported.metadata.file_snapshots.clone();
    book = saved.reimported.book.clone();
    assert_eq!(book.chapter_groups.len(), 2);
    let text = read_file(&dir, "chapter_groups.snbt");
    assert!(text.contains("// groups comment"), "{text}");
    assert!(text.contains("New Group"), "{text}");
    assert!(text.contains("1000000000000002"), "{text}");
    assert_eq!(
        book.chapter_groups
            .iter()
            .find(|group| group.id == new_group_id)
            .and_then(|group| group.title.clone()),
        Some(QuestText::line("New Group"))
    );

    // Переименование группы.
    book.chapter_groups
        .iter_mut()
        .find(|group| group.id == new_group_id)
        .unwrap()
        .title = Some(QuestText::line("Renamed Group"));
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    snapshots = saved.reimported.metadata.file_snapshots.clone();
    book = saved.reimported.book.clone();
    assert_eq!(saved.changed_files, vec!["chapter_groups.snbt"]);
    let text = read_file(&dir, "chapter_groups.snbt");
    assert!(text.contains("// groups comment"), "{text}");
    assert!(text.contains("Renamed Group"), "{text}");
    assert!(!text.contains("New Group"), "{text}");

    // Удаление группы без глав.
    book.chapter_groups.retain(|group| group.id != new_group_id);
    let preview = preview_quest_book_save(&inst, &book, &snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["chapter_groups.snbt"]);
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    snapshots = saved.reimported.metadata.file_snapshots.clone();
    book = saved.reimported.book.clone();
    assert_eq!(book.chapter_groups.len(), 1);
    let text = read_file(&dir, "chapter_groups.snbt");
    assert!(text.contains("// groups comment"), "{text}");
    assert!(!text.contains("1000000000000002"), "{text}");

    // Удаление последней группы: её глава переходит в «Без группы».
    book.chapter_groups.clear();
    for chapter in &mut book.chapters {
        if chapter.group.target.as_ref() == Some(&HexId::parse("1000000000000001").unwrap()) {
            chapter.group = GroupRef::default_group();
        }
    }
    let preview = preview_quest_book_save(&inst, &book, &snapshots).unwrap();
    assert_eq!(
        preview.changed_files,
        vec!["chapter_groups.snbt", "chapters/second_chapter.snbt"]
    );
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    assert!(saved.reimported.book.chapter_groups.is_empty());
    let moved = saved
        .reimported
        .book
        .chapters
        .iter()
        .find(|chapter| chapter.filename == "second_chapter")
        .expect("second chapter");
    assert_eq!(moved.group, GroupRef::default_group());
    let text = read_file(&dir, "chapter_groups.snbt");
    assert!(text.contains("// groups comment"), "{text}");
    assert!(!text.contains("1000000000000001"), "{text}");
    let chapter_text = read_file(&dir, "chapters/second_chapter.snbt");
    assert!(chapter_text.contains("group: \"\""), "{chapter_text}");
    assert!(
        chapter_text.contains("unknown_second: 1b"),
        "{chapter_text}"
    );
}

#[test]
fn move_quest_between_chapters_updates_both_files() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "MoveQuest", "1.20.1");
    write_move_fixture(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let before_data = read_file(&dir, "data.snbt");
    let before_groups_absent = !dir.join("chapter_groups.snbt").exists();
    let book = move_quest_in_book(&loaded.book, "3000000000000001", "target");

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert_eq!(
        preview.changed_files,
        vec!["chapters/source.snbt", "chapters/target.snbt"]
    );
    assert!(preview.added_files.is_empty(), "{preview:?}");
    assert!(preview.removed_files.is_empty(), "{preview:?}");
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert_eq!(
        saved.changed_files,
        vec!["chapters/source.snbt", "chapters/target.snbt"]
    );
    assert!(saved.removed_files.is_empty());
    assert!(saved.backup_path.is_some());

    let source_text = read_file(&dir, "chapters/source.snbt");
    assert!(!source_text.contains("Wanderer"), "{source_text}");
    assert!(!source_text.contains("unknown_wanderer"), "{source_text}");
    assert!(source_text.contains("Anchor"), "{source_text}");
    assert!(
        source_text.contains("// chapter comment stays"),
        "{source_text}"
    );
    assert!(
        source_text.contains("// before first quest"),
        "{source_text}"
    );
    assert!(source_text.contains("// between quests"), "{source_text}");
    assert!(source_text.contains("// after quests"), "{source_text}");
    assert!(source_text.contains("// anchor comment"), "{source_text}");
    assert!(source_text.contains("quest_links: []"), "{source_text}");

    let target_text = read_file(&dir, "chapters/target.snbt");
    assert!(target_text.contains("Wanderer"), "{target_text}");
    assert!(target_text.contains("// wanderer comment"), "{target_text}");
    assert!(
        target_text.contains("unknown_wanderer: \"keep\""),
        "{target_text}"
    );
    assert!(
        target_text.contains("// target chapter comment"),
        "{target_text}"
    );
    assert_eq!(read_file(&dir, "data.snbt"), before_data);
    assert_eq!(
        !dir.join("chapter_groups.snbt").exists(),
        before_groups_absent
    );

    let reimported = saved.reimported.book;
    let source = reimported
        .chapters
        .iter()
        .find(|chapter| chapter.filename == "source")
        .expect("source chapter");
    assert_eq!(source.quests.len(), 1);
    assert_eq!(
        source.quests[0].id,
        HexId::parse("3000000000000003").unwrap()
    );
    assert_eq!(source.quests[0].title, Some(QuestText::line("Anchor")));
    let target = reimported
        .chapters
        .iter()
        .find(|chapter| chapter.filename == "target")
        .expect("target chapter");
    assert_eq!(target.quests.len(), 1);
    assert_eq!(
        target.quests[0].id,
        HexId::parse("3000000000000001").unwrap()
    );
    assert_eq!(target.quests[0].title, Some(QuestText::line("Wanderer")));
    assert!(target.quests[0].raw.entries.iter().any(|entry| matches!(
        entry,
        fixpack_core::domain::quest::RawEntry::Comment(text) if text == "// wanderer comment"
    )));
}

#[test]
fn moved_quest_keeps_dependency_on_other_chapter_quest() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "MoveQuestDeps", "1.20.1");
    write_move_fixture(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let book = move_quest_in_book(&loaded.book, "3000000000000001", "target");

    let saved = save_quest_book(&inst, &book, &loaded.metadata.file_snapshots).unwrap();
    let target = saved
        .reimported
        .book
        .chapters
        .iter()
        .find(|chapter| chapter.filename == "target")
        .expect("target chapter");
    let moved = &target.quests[0];
    assert_eq!(moved.id, HexId::parse("3000000000000001").unwrap());
    assert_eq!(moved.dependencies.len(), 1);
    assert_eq!(moved.dependencies[0].raw, "3000000000000003");
    assert_eq!(
        moved.dependencies[0].target,
        Some(HexId::parse("3000000000000003").unwrap())
    );
    let target_text = read_file(&dir, "chapters/target.snbt");
    assert!(target_text.contains("dependencies"), "{target_text}");
    assert!(target_text.contains("3000000000000003"), "{target_text}");
    assert!(
        saved
            .issues
            .iter()
            .all(|issue| issue.kind != QuestIssueKind::BrokenReference),
        "{:?}",
        saved.issues
    );
}

#[test]
fn move_quest_conflicts_on_external_chapter_edit() {
    for edited_file in ["source.snbt", "target.snbt"] {
        let temp = tempfile::tempdir().unwrap();
        let inst = make_instance(temp.path(), "MoveConflict", "1.20.1");
        write_move_fixture(&inst);
        let dir = quests_dir(&inst);
        let loaded = load_quest_book(&inst).unwrap();
        let book = move_quest_in_book(&loaded.book, "3000000000000001", "target");

        let original = read_file(&dir, &format!("chapters/{edited_file}"));
        let external = original.replace("Chapter", "External Chapter");
        assert_ne!(external, original);
        fs::write(dir.join("chapters").join(edited_file), &external).unwrap();

        let snapshots = &loaded.metadata.file_snapshots;
        let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
        assert!(!preview.conflicts.is_empty(), "{preview:?}");
        assert!(
            preview
                .conflicts
                .iter()
                .any(|message| message.contains(edited_file)),
            "{preview:?}"
        );
        assert!(matches!(
            save_quest_book(&inst, &book, snapshots),
            Err(ImportError::QuestBookConflict(_))
        ));
        assert_eq!(
            read_file(&dir, &format!("chapters/{edited_file}")),
            external
        );
        let other_file = if edited_file == "source.snbt" {
            "target.snbt"
        } else {
            "source.snbt"
        };
        let other_original = if other_file == "source.snbt" {
            MOVE_SOURCE_120
        } else {
            MOVE_TARGET_120
        };
        assert_eq!(
            read_file(&dir, &format!("chapters/{other_file}")),
            other_original
        );
        assert!(list_quest_backups(&inst).unwrap().is_empty());
    }
}

#[test]
fn quest_links_add_change_target_and_remove_preserve_comments() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "QuestLinks", "1.20.1");
    write_links_fixture(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(loaded.book.chapters.len(), 1);
    let chapter = &loaded.book.chapters[0];
    assert_eq!(chapter.quest_links.len(), 2);
    assert_eq!(
        chapter.quest_links[0].id,
        HexId::parse("5000000000000011").unwrap()
    );
    assert_eq!(
        chapter.quest_links[0].linked_quest.target,
        Some(HexId::parse("3000000000000011").unwrap())
    );
    assert_eq!(
        chapter.quest_links[1].linked_quest.target,
        Some(HexId::parse("3000000000000012").unwrap())
    );

    let mut book = loaded.book.clone();
    // Удаляем первую ссылку, меняем цель второй и добавляем новую в конец.
    book.chapters[0].quest_links.remove(0);
    book.chapters[0].quest_links[0].linked_quest = QuestRef::parse_hex("3000000000000011");
    book.chapters[0].quest_links.push(QuestLink {
        id: HexId::parse("5000000000000013").unwrap(),
        linked_quest: QuestRef::parse_hex("3000000000000012"),
        raw: RawCompound::new()
            .with_field("x", RawTag::Double(3.0))
            .with_field("y", RawTag::Double(1.0)),
    });

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["chapters/links.snbt"]);
    assert!(preview.added_files.is_empty(), "{preview:?}");
    assert!(preview.removed_files.is_empty(), "{preview:?}");
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/links.snbt"]);
    assert!(saved.removed_files.is_empty());
    let text = read_file(&dir, "chapters/links.snbt");
    assert!(text.contains("// first link comment"), "{text}");
    assert!(text.contains("// between links"), "{text}");
    assert!(text.contains("// after links"), "{text}");
    assert!(!text.contains("5000000000000011"), "{text}");
    assert!(!text.contains("unknown_link"), "{text}");
    assert!(text.contains("5000000000000012"), "{text}");
    assert!(text.contains("5000000000000013"), "{text}");
    assert!(
        text.contains("linked_quest: \"3000000000000011\""),
        "{text}"
    );
    assert!(
        text.contains("linked_quest: \"3000000000000012\""),
        "{text}"
    );
    let after_comments = text.find("// after links").unwrap();
    let new_link_pos = text.find("5000000000000013").unwrap();
    assert!(new_link_pos > after_comments, "{text}");

    let mut snapshots = saved.reimported.metadata.file_snapshots.clone();
    let reimported_links = &saved.reimported.book.chapters[0].quest_links;
    assert_eq!(reimported_links.len(), 2);
    assert_eq!(
        reimported_links[0].id,
        HexId::parse("5000000000000012").unwrap()
    );
    assert_eq!(
        reimported_links[0].linked_quest.target,
        Some(HexId::parse("3000000000000011").unwrap())
    );
    assert_eq!(
        reimported_links[1].id,
        HexId::parse("5000000000000013").unwrap()
    );
    assert_eq!(
        reimported_links[1].linked_quest.target,
        Some(HexId::parse("3000000000000012").unwrap())
    );
    assert_eq!(reimported_links[1].raw.get("x"), Some(&RawTag::Double(3.0)));
    assert_eq!(reimported_links[1].raw.get("y"), Some(&RawTag::Double(1.0)));

    // Повторное сохранение перечитанной книги ничего не меняет.
    let noop = preview_quest_book_save(
        &inst,
        &saved.reimported.book,
        &saved.reimported.metadata.file_snapshots,
    )
    .unwrap();
    assert!(noop.changed_files.is_empty(), "{noop:?}");
    assert!(noop.conflicts.is_empty(), "{noop:?}");

    // Битая цель сохраняется без ошибки, валидация даёт BrokenReference.
    let mut broken = saved.reimported.book.clone();
    broken.chapters[0].quest_links[0].linked_quest = QuestRef::parse_hex("FFFFFFFFFFFFFFFE");
    let broken_saved = save_quest_book(&inst, &broken, &snapshots).unwrap();
    assert_eq!(broken_saved.changed_files, vec!["chapters/links.snbt"]);
    assert!(
        broken_saved.issues.iter().any(|issue| {
            issue.kind == QuestIssueKind::BrokenReference
                && issue.message.contains("FFFFFFFFFFFFFFFE")
        }),
        "{:?}",
        broken_saved.issues
    );
    let broken_link = &broken_saved.reimported.book.chapters[0].quest_links[0];
    assert_eq!(broken_link.linked_quest.raw, "FFFFFFFFFFFFFFFE");
    assert_eq!(
        broken_link.linked_quest.target,
        Some(HexId::parse("FFFFFFFFFFFFFFFE").unwrap())
    );
    let broken_text = read_file(&dir, "chapters/links.snbt");
    assert!(broken_text.contains("FFFFFFFFFFFFFFFE"), "{broken_text}");
    snapshots = broken_saved.reimported.metadata.file_snapshots;
    let noop = preview_quest_book_save(&inst, &broken_saved.reimported.book, &snapshots).unwrap();
    assert!(noop.changed_files.is_empty(), "{noop:?}");
}

#[test]
fn images_add_edit_remove_keep_unknown_fields() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "ChapterImages", "1.20.1");
    write_images_fixture(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let image = &loaded.book.chapters[0].images[0];
    assert_eq!(image.id, Some(HexId::parse("6000000000000011").unwrap()));
    assert_eq!(
        image.image.as_deref(),
        Some("minecraft:textures/block/stone.png")
    );
    assert_eq!(image.x, Some(1.0));
    assert_eq!(image.y, Some(2.0));
    assert_eq!(image.width, Some(3.0));
    assert_eq!(image.height, Some(4.0));
    assert_eq!(image.raw.get("rotation"), Some(&RawTag::Double(15.0)));

    let mut book = loaded.book.clone();
    let first = &mut book.chapters[0].images[0];
    first.image = Some("minecraft:textures/block/oak_planks.png".to_string());
    first.x = Some(5.5);
    first.y = Some(-1.5);
    first.width = Some(2.5);
    first.height = None;
    book.chapters[0].images.push(ChapterImage {
        id: Some(HexId::parse("6000000000000012").unwrap()),
        image: Some(String::new()),
        x: Some(0.0),
        y: Some(0.0),
        width: Some(1.0),
        height: Some(1.0),
        raw: RawCompound::new().with_field("rotation", RawTag::Double(0.0)),
    });

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["chapters/images.snbt"]);
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/images.snbt"]);
    let text = read_file(&dir, "chapters/images.snbt");
    assert!(text.contains("// image comment"), "{text}");
    assert!(text.contains("unknown_image: \"keep\""), "{text}");
    assert!(text.contains("rotation: 15.0d"), "{text}");
    assert!(
        text.contains("minecraft:textures/block/oak_planks.png"),
        "{text}"
    );
    assert!(text.contains("6000000000000012"), "{text}");
    assert!(text.contains("width: 2.5d"), "{text}");
    assert!(text.contains("rotation: 0.0d"), "{text}");

    let mut images = saved.reimported.book.chapters[0].images.clone();
    assert_eq!(images.len(), 2);
    let edited = images.remove(0);
    assert_eq!(edited.id, Some(HexId::parse("6000000000000011").unwrap()));
    assert_eq!(
        edited.image.as_deref(),
        Some("minecraft:textures/block/oak_planks.png")
    );
    assert_eq!(edited.x, Some(5.5));
    assert_eq!(edited.y, Some(-1.5));
    assert_eq!(edited.width, Some(2.5));
    assert_eq!(edited.height, None);
    assert_eq!(edited.raw.get("rotation"), Some(&RawTag::Double(15.0)));
    assert_eq!(
        edited.raw.get("unknown_image"),
        Some(&RawTag::String("keep".to_string()))
    );
    assert!(edited.raw.entries.iter().any(|entry| matches!(
        entry,
        fixpack_core::domain::quest::RawEntry::Comment(text) if text == "// unknown image field"
    )));
    let added = &images[0];
    assert_eq!(added.id, Some(HexId::parse("6000000000000012").unwrap()));
    assert_eq!(added.image.as_deref(), Some(""));
    assert_eq!(added.x, Some(0.0));
    assert_eq!(added.y, Some(0.0));
    assert_eq!(added.width, Some(1.0));
    assert_eq!(added.height, Some(1.0));
    assert_eq!(added.raw.get("rotation"), Some(&RawTag::Double(0.0)));

    let noop = preview_quest_book_save(
        &inst,
        &saved.reimported.book,
        &saved.reimported.metadata.file_snapshots,
    )
    .unwrap();
    assert!(noop.changed_files.is_empty(), "{noop:?}");
    assert!(noop.conflicts.is_empty(), "{noop:?}");

    // Удаление изображения: из списка выпадает только оно.
    let mut removed_book = saved.reimported.book.clone();
    removed_book.chapters[0]
        .images
        .retain(|image| image.id != Some(HexId::parse("6000000000000011").unwrap()));
    let removed_saved = save_quest_book(
        &inst,
        &removed_book,
        &saved.reimported.metadata.file_snapshots,
    )
    .unwrap();
    assert_eq!(removed_saved.changed_files, vec!["chapters/images.snbt"]);
    let removed_text = read_file(&dir, "chapters/images.snbt");
    assert!(!removed_text.contains("6000000000000011"), "{removed_text}");
    assert!(!removed_text.contains("unknown_image"), "{removed_text}");
    assert!(removed_text.contains("6000000000000012"), "{removed_text}");
    assert_eq!(removed_saved.reimported.book.chapters[0].images.len(), 1);
    assert_eq!(
        removed_saved.reimported.book.chapters[0].images[0].id,
        Some(HexId::parse("6000000000000012").unwrap())
    );
}

#[test]
fn link_and_image_edits_conflict_on_external_chapter_edit() {
    for scenario in ["links", "images"] {
        let temp = tempfile::tempdir().unwrap();
        let inst = make_instance(temp.path(), "LinkImageConflict", "1.20.1");
        let (relative, fixture) = if scenario == "links" {
            write_links_fixture(&inst);
            ("chapters/links.snbt", LINKS_CHAPTER_120)
        } else {
            write_images_fixture(&inst);
            ("chapters/images.snbt", IMAGES_CHAPTER_120)
        };
        let dir = quests_dir(&inst);
        let loaded = load_quest_book(&inst).unwrap();
        let mut book = loaded.book.clone();
        if scenario == "links" {
            book.chapters[0].quest_links[0].linked_quest = QuestRef::parse_hex("3000000000000012");
        } else {
            book.chapters[0].images[0].width = Some(9.0);
        }

        let external = fixture.replace("Chapter", "External Chapter");
        assert_ne!(external, fixture);
        fs::write(dir.join(relative), &external).unwrap();

        let snapshots = &loaded.metadata.file_snapshots;
        let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
        assert!(!preview.conflicts.is_empty(), "{scenario}: {preview:?}");
        assert!(
            preview
                .conflicts
                .iter()
                .any(|message| message.contains(relative)),
            "{scenario}: {preview:?}"
        );
        assert!(matches!(
            save_quest_book(&inst, &book, snapshots),
            Err(ImportError::QuestBookConflict(_))
        ));
        assert_eq!(read_file(&dir, relative), external);
        assert!(list_quest_backups(&inst).unwrap().is_empty());
    }
}

#[test]
fn edit_specialized_task_and_reward_fields_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "SpecialFields", "1.20.1");
    write_special_fixture(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let quest = &loaded.book.chapters[0].quests[0];

    let xp = find_task(quest, "4000000000000031");
    assert_eq!(xp.kind, QuestTaskKind::Xp);
    assert_eq!(xp.value, Some(5));
    assert_eq!(xp.points, Some(false));
    let kill = find_task(quest, "4000000000000032");
    assert_eq!(kill.entity.as_deref(), Some("minecraft:skeleton"));
    assert_eq!(kill.value, Some(50));
    let dimension = find_task(quest, "4000000000000033");
    assert_eq!(dimension.dimension.as_deref(), Some("minecraft:the_nether"));
    let stat = find_task(quest, "4000000000000034");
    assert_eq!(stat.stat.as_deref(), Some("minecraft:walk_one_cm"));
    assert_eq!(stat.value, Some(100));
    let adv = find_task(quest, "4000000000000035");
    assert_eq!(
        adv.advancement.as_deref(),
        Some("minecraft:story/mine_stone")
    );
    assert_eq!(adv.criterion.as_deref(), Some("has_stone"));
    assert_eq!(
        find_task(quest, "4000000000000036").biome.as_deref(),
        Some("minecraft:desert")
    );
    assert_eq!(
        find_task(quest, "4000000000000037").structure.as_deref(),
        Some("minecraft:village_plains")
    );
    assert_eq!(
        find_task(quest, "4000000000000038").stage.as_deref(),
        Some("iron_age")
    );
    let xp_levels = find_reward(quest, "4100000000000031");
    assert_eq!(xp_levels.kind, QuestRewardKind::XpLevels);
    assert_eq!(xp_levels.xp_levels, Some(3));
    assert_eq!(
        find_reward(quest, "4100000000000032")
            .description
            .as_deref(),
        Some("Hello toast")
    );
    let stage_reward = find_reward(quest, "4100000000000033");
    assert_eq!(stage_reward.stage.as_deref(), Some("iron_age"));
    assert_eq!(stage_reward.stage_remove, Some(false));
    let adv_reward = find_reward(quest, "4100000000000034");
    assert_eq!(
        adv_reward.advancement.as_deref(),
        Some("minecraft:story/mine_stone")
    );
    assert_eq!(adv_reward.criterion.as_deref(), Some("has_stone"));
    for id in [
        "4100000000000035",
        "4100000000000036",
        "4100000000000037",
        "4100000000000038",
    ] {
        let reward = find_reward(quest, id);
        assert_eq!(
            reward.table_id.as_ref().and_then(|table| table.id),
            Some(5_764_607_523_034_234_881)
        );
    }

    let mut book = loaded.book.clone();
    let quest_mut = &mut book.chapters[0].quests[0];
    {
        let xp = quest_mut
            .tasks
            .iter_mut()
            .find(|task| task.id == HexId::parse("4000000000000031").unwrap())
            .unwrap();
        xp.value = Some(7);
        xp.points = Some(true);
    }
    {
        let kill = quest_mut
            .tasks
            .iter_mut()
            .find(|task| task.id == HexId::parse("4000000000000032").unwrap())
            .unwrap();
        kill.entity = Some("minecraft:zombie".to_string());
        kill.value = Some(150);
    }
    quest_mut
        .tasks
        .iter_mut()
        .find(|task| task.id == HexId::parse("4000000000000033").unwrap())
        .unwrap()
        .dimension = Some("minecraft:overworld".to_string());
    {
        let stat = quest_mut
            .tasks
            .iter_mut()
            .find(|task| task.id == HexId::parse("4000000000000034").unwrap())
            .unwrap();
        stat.stat = Some("minecraft:jump".to_string());
        stat.value = Some(25);
    }
    {
        let adv = quest_mut
            .tasks
            .iter_mut()
            .find(|task| task.id == HexId::parse("4000000000000035").unwrap())
            .unwrap();
        adv.advancement = Some("minecraft:story/root".to_string());
        adv.criterion = Some("crafted".to_string());
    }
    quest_mut
        .tasks
        .iter_mut()
        .find(|task| task.id == HexId::parse("4000000000000036").unwrap())
        .unwrap()
        .biome = Some("minecraft:plains".to_string());
    quest_mut
        .tasks
        .iter_mut()
        .find(|task| task.id == HexId::parse("4000000000000037").unwrap())
        .unwrap()
        .structure = Some("minecraft:mineshaft".to_string());
    quest_mut
        .tasks
        .iter_mut()
        .find(|task| task.id == HexId::parse("4000000000000038").unwrap())
        .unwrap()
        .stage = Some("diamond_age".to_string());

    quest_mut
        .rewards
        .iter_mut()
        .find(|reward| reward.id == HexId::parse("4100000000000031").unwrap())
        .unwrap()
        .xp_levels = Some(4);
    quest_mut
        .rewards
        .iter_mut()
        .find(|reward| reward.id == HexId::parse("4100000000000032").unwrap())
        .unwrap()
        .description = Some("Updated toast".to_string());
    {
        let stage = quest_mut
            .rewards
            .iter_mut()
            .find(|reward| reward.id == HexId::parse("4100000000000033").unwrap())
            .unwrap();
        stage.stage = Some("diamond_age".to_string());
        stage.stage_remove = Some(true);
    }
    {
        let adv = quest_mut
            .rewards
            .iter_mut()
            .find(|reward| reward.id == HexId::parse("4100000000000034").unwrap())
            .unwrap();
        adv.advancement = Some("minecraft:story/root".to_string());
        adv.criterion = Some("updated".to_string());
    }
    quest_mut
        .rewards
        .iter_mut()
        .find(|reward| reward.id == HexId::parse("4100000000000035").unwrap())
        .unwrap()
        .table_id = Some(TableRef {
        id: Some(1_234_567_890_123_456_789),
        raw: "1234567890123456789".to_string(),
    });

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["chapters/special.snbt"]);
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    let saved = save_quest_book(&inst, &book, snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/special.snbt"]);

    let text = read_file(&dir, "chapters/special.snbt");
    assert!(text.contains("// task xp comment"), "{text}");
    assert!(text.contains("// xp unknown"), "{text}");
    assert!(text.contains("unknown_xp: \"keep\""), "{text}");
    assert!(text.contains("unknown_kill"), "{text}");
    assert!(text.contains("// reward xp_levels comment"), "{text}");
    assert!(text.contains("unknown_levels: \"keep\""), "{text}");
    assert!(text.contains("value: 7L"), "{text}");
    assert!(text.contains("points: 1b"), "{text}");
    assert!(text.contains("entity: \"minecraft:zombie\""), "{text}");
    assert!(text.contains("value: 150L"), "{text}");
    assert!(
        text.contains("dimension: \"minecraft:overworld\""),
        "{text}"
    );
    assert!(text.contains("stat: \"minecraft:jump\""), "{text}");
    assert!(text.contains("value: 25"), "{text}");
    assert!(
        text.contains("advancement: \"minecraft:story/root\""),
        "{text}"
    );
    assert!(text.contains("criterion: \"crafted\""), "{text}");
    assert!(text.contains("biome: \"minecraft:plains\""), "{text}");
    assert!(
        text.contains("structure: \"minecraft:mineshaft\""),
        "{text}"
    );
    assert!(text.contains("stage: \"diamond_age\""), "{text}");
    assert!(text.contains("xp_levels: 4"), "{text}");
    assert!(text.contains("description: \"Updated toast\""), "{text}");
    assert!(text.contains("remove: 1b"), "{text}");
    assert!(text.contains("criterion: \"updated\""), "{text}");
    assert!(text.contains("table_id: 1234567890123456789L"), "{text}");
    assert_eq!(
        text.matches("table_id: 5764607523034234881L").count(),
        3,
        "{text}"
    );

    let reimported_quest = &saved.reimported.book.chapters[0].quests[0];
    let xp = find_task(reimported_quest, "4000000000000031");
    assert_eq!(xp.value, Some(7));
    assert_eq!(xp.points, Some(true));
    assert_eq!(
        xp.raw.get("unknown_xp"),
        Some(&RawTag::String("keep".to_string()))
    );
    assert!(xp.raw.entries.iter().any(|entry| matches!(
        entry,
        fixpack_core::domain::quest::RawEntry::Comment(text) if text == "// xp unknown"
    )));
    let kill = find_task(reimported_quest, "4000000000000032");
    assert_eq!(kill.entity.as_deref(), Some("minecraft:zombie"));
    assert_eq!(kill.value, Some(150));
    assert_eq!(
        find_task(reimported_quest, "4000000000000033")
            .dimension
            .as_deref(),
        Some("minecraft:overworld")
    );
    let stat = find_task(reimported_quest, "4000000000000034");
    assert_eq!(stat.stat.as_deref(), Some("minecraft:jump"));
    assert_eq!(stat.value, Some(25));
    let adv = find_task(reimported_quest, "4000000000000035");
    assert_eq!(adv.advancement.as_deref(), Some("minecraft:story/root"));
    assert_eq!(adv.criterion.as_deref(), Some("crafted"));
    assert_eq!(
        find_task(reimported_quest, "4000000000000036")
            .biome
            .as_deref(),
        Some("minecraft:plains")
    );
    assert_eq!(
        find_task(reimported_quest, "4000000000000037")
            .structure
            .as_deref(),
        Some("minecraft:mineshaft")
    );
    assert_eq!(
        find_task(reimported_quest, "4000000000000038")
            .stage
            .as_deref(),
        Some("diamond_age")
    );
    assert_eq!(
        find_reward(reimported_quest, "4100000000000031").xp_levels,
        Some(4)
    );
    assert_eq!(
        find_reward(reimported_quest, "4100000000000032")
            .description
            .as_deref(),
        Some("Updated toast")
    );
    let stage = find_reward(reimported_quest, "4100000000000033");
    assert_eq!(stage.stage.as_deref(), Some("diamond_age"));
    assert_eq!(stage.stage_remove, Some(true));
    let adv_reward = find_reward(reimported_quest, "4100000000000034");
    assert_eq!(
        adv_reward.advancement.as_deref(),
        Some("minecraft:story/root")
    );
    assert_eq!(adv_reward.criterion.as_deref(), Some("updated"));
    let random = find_reward(reimported_quest, "4100000000000035");
    assert_eq!(
        random.table_id.as_ref().and_then(|table| table.id),
        Some(1_234_567_890_123_456_789)
    );
    for id in ["4100000000000036", "4100000000000037", "4100000000000038"] {
        assert_eq!(
            find_reward(reimported_quest, id)
                .table_id
                .as_ref()
                .and_then(|table| table.id),
            Some(5_764_607_523_034_234_881)
        );
    }
    let noop = preview_quest_book_save(
        &inst,
        &saved.reimported.book,
        &saved.reimported.metadata.file_snapshots,
    )
    .unwrap();
    assert!(noop.changed_files.is_empty(), "{noop:?}");
    assert!(noop.conflicts.is_empty(), "{noop:?}");
}

#[test]
fn create_specialized_tasks_and_rewards_with_required_fields() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "SpecialCreate", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let mut book = loaded.book.clone();

    let mut xp = new_task("4000000000000101", QuestTaskKind::Xp);
    xp.value = Some(1);
    xp.points = Some(false);
    let mut kill = new_task("4000000000000102", QuestTaskKind::Kill);
    kill.entity = Some("minecraft:zombie".to_string());
    kill.value = Some(100);
    let mut dimension = new_task("4000000000000103", QuestTaskKind::Dimension);
    dimension.dimension = Some("minecraft:overworld".to_string());
    let mut stat = new_task("4000000000000104", QuestTaskKind::Stat);
    stat.stat = Some("minecraft:jump".to_string());
    stat.value = Some(1);
    let mut adv = new_task("4000000000000105", QuestTaskKind::Advancement);
    adv.advancement = Some("minecraft:story/root".to_string());
    adv.criterion = Some(String::new());
    let mut biome = new_task("4000000000000106", QuestTaskKind::Biome);
    biome.biome = Some("minecraft:plains".to_string());
    let mut structure = new_task("4000000000000107", QuestTaskKind::Structure);
    structure.structure = Some("minecraft:mineshaft".to_string());
    let mut stage_task = new_task("4000000000000108", QuestTaskKind::Gamestage);
    stage_task.stage = Some(String::new());

    let mut xp_levels = new_reward("4100000000000101", QuestRewardKind::XpLevels);
    xp_levels.xp_levels = Some(1);
    let mut toast = new_reward("4100000000000102", QuestRewardKind::Toast);
    toast.description = Some(String::new());
    let mut stage_reward = new_reward("4100000000000103", QuestRewardKind::Gamestage);
    stage_reward.stage = Some(String::new());
    let mut adv_reward = new_reward("4100000000000104", QuestRewardKind::Advancement);
    adv_reward.advancement = Some("minecraft:story/root".to_string());
    adv_reward.criterion = Some(String::new());
    let table_ref = TableRef {
        id: Some(5_764_607_523_034_234_881),
        raw: "5764607523034234881".to_string(),
    };
    let table_kinds = [
        ("4100000000000105", QuestRewardKind::Choice),
        ("4100000000000106", QuestRewardKind::AllTable),
        ("4100000000000107", QuestRewardKind::Random),
        ("4100000000000108", QuestRewardKind::Loot),
    ];
    let mut rewards = vec![xp_levels, toast, stage_reward, adv_reward];
    for (id, kind) in table_kinds {
        let mut reward = new_reward(id, kind);
        reward.table_id = Some(table_ref.clone());
        rewards.push(reward);
    }

    let quest = &mut book.chapters[0].quests[0];
    quest.tasks = vec![xp, kill, dimension, stat, adv, biome, structure, stage_task];
    quest.rewards = rewards;

    let saved = save_quest_book(&inst, &book, &loaded.metadata.file_snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/getting_started.snbt"]);
    let text = read_file(&dir, "chapters/getting_started.snbt");
    assert!(text.contains("type: \"xp\""), "{text}");
    assert!(text.contains("value: 1L"), "{text}");
    assert!(text.contains("points: 0b"), "{text}");
    assert!(text.contains("entity: \"minecraft:zombie\""), "{text}");
    assert!(text.contains("value: 100L"), "{text}");
    assert!(
        text.contains("dimension: \"minecraft:overworld\""),
        "{text}"
    );
    assert!(text.contains("stat: \"minecraft:jump\""), "{text}");
    assert!(
        text.contains("advancement: \"minecraft:story/root\""),
        "{text}"
    );
    assert!(text.contains("criterion: \"\""), "{text}");
    assert!(text.contains("biome: \"minecraft:plains\""), "{text}");
    assert!(
        text.contains("structure: \"minecraft:mineshaft\""),
        "{text}"
    );
    assert!(text.contains("stage: \"\""), "{text}");
    assert!(text.contains("xp_levels: 1"), "{text}");
    assert!(text.contains("description: \"\""), "{text}");
    assert_eq!(
        text.matches("table_id: 5764607523034234881L").count(),
        4,
        "{text}"
    );

    let reimported = &saved.reimported.book.chapters[0].quests[0];
    let reimported_xp = find_task(reimported, "4000000000000101");
    assert_eq!(reimported_xp.value, Some(1));
    assert_eq!(reimported_xp.points, Some(false));
    assert_eq!(
        find_task(reimported, "4000000000000102").entity.as_deref(),
        Some("minecraft:zombie")
    );
    assert_eq!(
        find_task(reimported, "4000000000000103")
            .dimension
            .as_deref(),
        Some("minecraft:overworld")
    );
    let stat = find_task(reimported, "4000000000000104");
    assert_eq!(stat.stat.as_deref(), Some("minecraft:jump"));
    assert_eq!(stat.value, Some(1));
    let adv = find_task(reimported, "4000000000000105");
    assert_eq!(adv.advancement.as_deref(), Some("minecraft:story/root"));
    assert_eq!(adv.criterion.as_deref(), Some(""));
    assert_eq!(
        find_task(reimported, "4000000000000106").biome.as_deref(),
        Some("minecraft:plains")
    );
    assert_eq!(
        find_task(reimported, "4000000000000107")
            .structure
            .as_deref(),
        Some("minecraft:mineshaft")
    );
    assert_eq!(
        find_task(reimported, "4000000000000108").stage.as_deref(),
        Some("")
    );
    assert_eq!(
        find_reward(reimported, "4100000000000101").xp_levels,
        Some(1)
    );
    assert_eq!(
        find_reward(reimported, "4100000000000102")
            .description
            .as_deref(),
        Some("")
    );
    assert_eq!(
        find_reward(reimported, "4100000000000103").stage.as_deref(),
        Some("")
    );
    let adv_reward = find_reward(reimported, "4100000000000104");
    assert_eq!(
        adv_reward.advancement.as_deref(),
        Some("minecraft:story/root")
    );
    assert_eq!(adv_reward.criterion.as_deref(), Some(""));
    for id in [
        "4100000000000105",
        "4100000000000106",
        "4100000000000107",
        "4100000000000108",
    ] {
        let reward = find_reward(reimported, id);
        assert_eq!(
            reward.table_id.as_ref().and_then(|table| table.id),
            Some(5_764_607_523_034_234_881)
        );
    }
}

#[test]
fn conflict_blocks_save_and_keeps_external_changes() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Conflict", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let mut book = loaded.book.clone();
    book.chapters[0].quests[0].title = Some(QuestText::line("Book Edit"));

    let external =
        read_file(&dir, "chapters/getting_started.snbt").replace("Original Quest", "External Edit");
    fs::write(dir.join("chapters/getting_started.snbt"), &external).unwrap();

    let snapshots = &loaded.metadata.file_snapshots;
    let preview = preview_quest_book_save(&inst, &book, snapshots).unwrap();
    assert!(!preview.conflicts.is_empty());
    assert!(preview
        .conflicts
        .iter()
        .any(|message| message.contains("getting_started.snbt")));

    let error = save_quest_book(&inst, &book, snapshots).unwrap_err();
    match error {
        ImportError::QuestBookConflict(message) => {
            assert!(message.contains("Перечитайте книгу"), "{message}");
        }
        other => panic!("expected QuestBookConflict, got {other:?}"),
    }
    assert!(read_file(&dir, "chapters/getting_started.snbt").contains("External Edit"));
    assert!(list_quest_backups(&inst).unwrap().is_empty());

    let reloaded = load_quest_book(&inst).unwrap();
    assert_eq!(
        reloaded.book.chapters[0].quests[0].title,
        Some(QuestText::line("External Edit"))
    );
}

#[test]
fn backup_limit_and_restore() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Backups", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let original_chapter = read_file(&dir, "chapters/getting_started.snbt");

    let loaded = load_quest_book(&inst).unwrap();
    let mut snapshots = loaded.metadata.file_snapshots;
    let mut book = loaded.book;
    for index in 0..12 {
        book.chapters[0].quests[0].title = Some(QuestText::line(format!("Iteration {index}")));
        let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
        assert!(saved.backup_path.is_some());
        book = saved.reimported.book;
        snapshots = saved.reimported.metadata.file_snapshots;
    }
    let backups = list_quest_backups(&inst).unwrap();
    assert_eq!(backups.len(), 10);
    let backup_root = dir.join(".fixpack-backups");
    assert!(backup_root.is_dir());
    assert_eq!(
        fs::read_dir(&backup_root).unwrap().count(),
        10,
        "старые бэкапы удалены"
    );
    for backup in &backups {
        let path = Path::new(&backup.path);
        assert!(
            !path.join(".fixpack-backups").exists(),
            "бэкап в бэкапе не создаётся"
        );
        assert!(path.join("extra/notes.txt").is_file());
    }

    // Восстановление полной копии: откатываем к самому старому из оставшихся.
    let oldest = &backups[0];
    let restored = restore_quest_backup(&inst, &oldest.id).unwrap();
    let title = restored.book.chapters[0].quests[0].title.clone().unwrap();
    let line = match title {
        QuestText::Inline(lines) => lines[0].clone(),
        other => panic!("unexpected title {other:?}"),
    };
    assert!(line.starts_with("Iteration "), "{line}");
    assert!(read_file(&dir, "extra/notes.txt").ends_with("untouched\n"));

    // Отдельная проверка отката к исходной книге первого бэкапа.
    let temp2 = tempfile::tempdir().unwrap();
    let inst2 = make_instance(temp2.path(), "Restore", "1.20.1");
    write_minimal_120(&inst2);
    let dir2 = quests_dir(&inst2);
    let loaded = load_quest_book(&inst2).unwrap();
    let mut edited = loaded.book.clone();
    edited.chapters[0].quests[0].title = Some(QuestText::line("Changed"));
    let saved = save_quest_book(&inst2, &edited, &loaded.metadata.file_snapshots).unwrap();
    let first_backup = Path::new(saved.backup_path.as_ref().unwrap())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let restored = restore_quest_backup(&inst2, &first_backup).unwrap();
    assert_eq!(
        restored.book.chapters[0].quests[0].title,
        Some(QuestText::line("Original Quest"))
    );
    assert_eq!(
        read_file(&dir2, "chapters/getting_started.snbt"),
        original_chapter
    );
    assert!(matches!(
        restore_quest_backup(&inst2, "../escape"),
        Err(ImportError::QuestBook(_))
    ));
}

const DATA_121: &str = r#"{
	version: 13
	default_reward_team: false
	default_consume_items: false
	default_autoclaim_rewards: "disabled"
	default_quest_shape: "circle"
	emergency_items_cooldown: 300
	default_reward_team_by_type: {
		"ftbquests:item": true
		"ftbquests:xp": false
	}
	fallback_locale: "en_us"
	verify_on_load: true
	suppress_all_autoclaiming: false
	// modern data comment
	unknown_modern: "keep"
}
"#;

const CHAPTER_121: &str = r#"{
	id: "2000000000000002"
	group: ""
	order_index: 0
	filename: "modern"
	icon: {
		id: "minecraft:book"
		count: 1
		components: {}
	}
	quests: [
		{
			id: "3000000000000002"
			x: 0.0d
			y: 0.0d
			// modern quest comment
			unknown_quest: 3
			tasks: [
				{
					id: "4000000000000002"
					type: "item"
					item: {
						id: "minecraft:stone"
						count: 1
						components: { "minecraft:custom_name": "Stone" }
					}
					count: 2L
					match_components: "strict"
					unknown_task: "keep"
				}
			]
			rewards: [
				{
					id: "4100000000000002"
					type: "item"
					item: { id: "minecraft:diamond", count: 1 }
					count: 2
				}
			]
		}
	]
	quest_links: []
}
"#;

const LANG_121: &str = r#"{
	"chapter.2000000000000002.title": "Modern Chapter"
	"quest.3000000000000002.title": "Modern Quest"
	"quest.3000000000000002.quest_subtitle": "Modern Sub"
	"quest.3000000000000002.quest_desc": [
		// комментарий внутри списка строк
		"Modern line 1"
		"Modern line 2"
	]
}
"#;

fn write_modern_121(inst: &Path) {
    let dir = quests_dir(inst);
    write_file(&dir, "data.snbt", DATA_121);
    write_file(&dir, "chapters/modern.snbt", CHAPTER_121);
    write_file(&dir, "lang/en_us.snbt", LANG_121);
}

#[test]
fn profiles_120_and_121_and_lang_flat() {
    let temp = tempfile::tempdir().unwrap();
    let legacy_inst = make_instance(temp.path(), "Legacy", "1.20.1");
    write_minimal_120(&legacy_inst);
    let legacy = load_quest_book(&legacy_inst).unwrap();
    assert_eq!(legacy.book.profile, QuestBookProfile::Legacy);
    assert_eq!(legacy.metadata.lang_layout, LangLayout::None);
    assert!(legacy.metadata.unsupported.is_none());

    let modern_inst = make_instance(temp.path(), "Modern", "1.21.1");
    write_modern_121(&modern_inst);
    let modern = load_quest_book(&modern_inst).unwrap();
    assert_eq!(modern.book.profile, QuestBookProfile::Modern);
    assert_eq!(modern.metadata.lang_layout, LangLayout::Flat);
    assert!(
        modern.metadata.unsupported.is_none(),
        "{:?}",
        modern.metadata.unsupported
    );
    assert!(!modern.metadata.read_only);

    let chapter = &modern.book.chapters[0];
    assert_eq!(
        chapter.title,
        Some(QuestText::LangKey(
            "chapter.2000000000000002.title".to_string()
        ))
    );
    assert!(matches!(
        chapter.icon,
        Some(ItemStackValue::Components { .. })
    ));
    let quest = &chapter.quests[0];
    assert_eq!(
        quest.title,
        Some(QuestText::LangKey(
            "quest.3000000000000002.title".to_string()
        ))
    );
    assert_eq!(
        quest.subtitle,
        Some(QuestText::LangKey(
            "quest.3000000000000002.quest_subtitle".to_string()
        ))
    );
    assert_eq!(
        quest.description,
        Some(QuestText::LangKey(
            "quest.3000000000000002.quest_desc".to_string()
        ))
    );
    let task_item = quest.tasks[0].item.as_ref().unwrap().item.as_ref().unwrap();
    assert!(matches!(
        task_item,
        ItemStackValue::Components { id, .. } if id == "minecraft:stone"
    ));
    assert_eq!(
        quest.rewards[0].item,
        Some(ItemStackValue::Components {
            id: "minecraft:diamond".to_string(),
            count: Some(1),
            components: None
        })
    );
    let team_by_type = modern
        .book
        .defaults
        .default_reward_team_by_type
        .as_ref()
        .unwrap();
    assert_eq!(team_by_type.len(), 2);
    assert_eq!(team_by_type[0].reward_type, "ftbquests:item");
    assert!(team_by_type[0].team_reward);
    assert_eq!(team_by_type[1].reward_type, "ftbquests:xp");
    assert!(!team_by_type[1].team_reward);

    let snapshots = &modern.metadata.file_snapshots;
    let preview = preview_quest_book_save(&modern_inst, &modern.book, snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    assert!(preview.added_files.is_empty());
    assert!(preview.conflicts.is_empty());
    let saved = save_quest_book(&modern_inst, &modern.book, snapshots).unwrap();
    assert!(saved.changed_files.is_empty());
    assert_eq!(saved.reimported.book, modern.book);
}

#[test]
fn unsupported_json5_split_lang_and_versions_are_read_only() {
    let temp = tempfile::tempdir().unwrap();

    // JSON5/main-раскладка (файл .json5).
    let json_inst = make_instance(temp.path(), "Json5", "1.20.1");
    write_minimal_120(&json_inst);
    write_file(&quests_dir(&json_inst), "main.json5", "{ version: 13 }");
    let json_book = load_quest_book(&json_inst).unwrap();
    assert!(json_book.metadata.read_only);
    assert!(matches!(
        json_book.metadata.unsupported,
        Some(UnsupportedBookReason::Layout(_))
    ));
    assert!(matches!(
        save_quest_book(
            &json_inst,
            &json_book.book,
            &json_book.metadata.file_snapshots
        ),
        Err(ImportError::QuestBookUnsupported(_))
    ));
    assert!(matches!(
        preview_quest_book_save(
            &json_inst,
            &json_book.book,
            &json_book.metadata.file_snapshots
        ),
        Err(ImportError::QuestBookUnsupported(_))
    ));

    // Split-lang (каталог внутри lang/) — признак main 26.1+, а не 1.21.x.
    let split_inst = make_instance(temp.path(), "SplitLang", "1.21.1");
    write_modern_121(&split_inst);
    fs::remove_file(quests_dir(&split_inst).join("lang/en_us.snbt")).unwrap();
    write_file(&quests_dir(&split_inst), "lang/en_us/core.snbt", LANG_121);
    let split_book = load_quest_book(&split_inst).unwrap();
    assert_eq!(split_book.metadata.lang_layout, LangLayout::Split);
    assert!(split_book.metadata.read_only);
    assert!(matches!(
        split_book.metadata.unsupported,
        Some(UnsupportedBookReason::Layout(_))
    ));
    assert!(matches!(
        save_quest_book(
            &split_inst,
            &split_book.book,
            &split_book.metadata.file_snapshots
        ),
        Err(ImportError::QuestBookUnsupported(_))
    ));

    // Неизвестная версия version != 13.
    let version_inst = make_instance(temp.path(), "BadVersion", "1.20.1");
    write_minimal_120(&version_inst);
    write_file(
        &quests_dir(&version_inst),
        "data.snbt",
        "{\n\tversion: 14\n\t// unknown version\n}\n",
    );
    let version_book = load_quest_book(&version_inst).unwrap();
    assert!(version_book.metadata.read_only);
    assert!(matches!(
        version_book.metadata.unsupported,
        Some(UnsupportedBookReason::Version(_))
    ));
    assert!(matches!(
        save_quest_book(
            &version_inst,
            &version_book.book,
            &version_book.metadata.file_snapshots
        ),
        Err(ImportError::QuestBookUnsupported(_))
    ));

    // Обычная папка с модами — книги нет, честная ошибка.
    let mods_inst = temp.path().join("ModsOnly");
    fs::create_dir_all(mods_inst.join("mods")).unwrap();
    assert!(matches!(
        load_quest_book(&mods_inst),
        Err(ImportError::QuestBookNotFound(_))
    ));
}

#[test]
fn hundred_quests_save_under_one_second() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Perf", "1.20.1");
    let dir = quests_dir(&inst);
    write_file(&dir, "data.snbt", DATA_120);
    let mut chapter = String::from(
        "{\n\tid: \"2000000000000001\"\n\tgroup: \"\"\n\torder_index: 0\n\tfilename: \"perf\"\n\ttitle: \"Perf\"\n\tquests: [\n",
    );
    for index in 0..1000u64 {
        let quest_id = format!("{:016X}", 0x1000_0000_0000_0000u64 + index);
        let task_id = format!("{:016X}", 0x2000_0000_0000_0000u64 + index);
        chapter.push_str(&format!(
            "\t\t{{ id: \"{quest_id}\" x: {index}d y: 0.0d title: \"Quest {index}\" tasks: [ {{ id: \"{task_id}\" type: \"checkmark\" }} ] }}\n"
        ));
    }
    chapter.push_str("\t]\n\tquest_links: []\n}\n");
    write_file(&dir, "chapters/perf.snbt", &chapter);

    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(loaded.book.chapters[0].quests.len(), 1000);
    let snapshots = loaded.metadata.file_snapshots;
    let mut book = loaded.book;
    book.chapters[0].quests[500].title = Some(QuestText::line("Quest changed"));
    let started = Instant::now();
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    let elapsed = started.elapsed();
    eprintln!("save 1000 quests: {elapsed:?}");
    assert_eq!(saved.changed_files, vec!["chapters/perf.snbt"]);
    assert_eq!(saved.reimported.book.chapters[0].quests.len(), 1000);
    assert!(
        elapsed <= Duration::from_secs(1),
        "сохранение 1000 квестов заняло {elapsed:?} (> 1 с)"
    );
}

#[test]
fn path_traversal_filename_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Traversal", "1.20.1");
    let dir = quests_dir(&inst);
    write_file(&dir, "data.snbt", DATA_120);
    let bad_chapter = CHAPTER_120.replace(
        "filename: \"getting_started\"",
        "filename: \"../../outside\"",
    );
    write_file(&dir, "chapters/bad.snbt", &bad_chapter);
    let error = load_quest_book(&inst).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("некорректное имя файла"), "{message}");

    // Defense in depth: правка имени файла в книге из фронтенда тоже отклоняется.
    let temp2 = tempfile::tempdir().unwrap();
    let inst2 = make_instance(temp2.path(), "TraversalWrite", "1.20.1");
    write_minimal_120(&inst2);
    let loaded = load_quest_book(&inst2).unwrap();
    let snapshots = loaded.metadata.file_snapshots;
    let mut book = loaded.book;
    book.chapters[0].filename = "../../escape".to_string();
    let error = preview_quest_book_save(&inst2, &book, &snapshots).unwrap_err();
    assert!(
        error.to_string().contains("некорректное имя файла"),
        "{error}"
    );
    assert!(matches!(
        save_quest_book(&inst2, &book, &snapshots),
        Err(ImportError::QuestBook(_))
    ));
    let outside = inst2.join("minecraft/config/escape.snbt");
    assert!(!outside.exists());

    let loaded_table = load_quest_book(&inst2).unwrap();
    let table_snapshots = loaded_table.metadata.file_snapshots;
    let mut table_book = loaded_table.book;
    table_book
        .reward_tables
        .push(fixpack_core::domain::quest::reward_table::RewardTable {
            id: HexId::from_u64(0x7000),
            filename: "/tmp/evil".to_string(),
            order_index: None,
            empty_weight: None,
            loot_size: None,
            hide_tooltip: None,
            use_title: None,
            rewards: vec![],
            loot_crate: None,
            loot_table_id: None,
            raw: Default::default(),
        });
    assert!(preview_quest_book_save(&inst2, &table_book, &table_snapshots).is_err());
}

#[cfg(unix)]
#[test]
fn symlinks_in_quests_are_rejected() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.snbt"), "{}\n").unwrap();

    // Каталог chapters — символическая ссылка наружу.
    let inst = make_instance(temp.path(), "SymlinkDir", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let chapters = dir.join("chapters");
    fs::remove_dir_all(&chapters).unwrap();
    symlink(&outside, &chapters).unwrap();
    assert!(load_quest_book(&inst).is_err());
    // Запись в книгу с symlink-каталогом тоже отклоняется.
    let ok_inst = make_instance(temp.path(), "SymlinkOk", "1.20.1");
    write_minimal_120(&ok_inst);
    let ok_loaded = load_quest_book(&ok_inst).unwrap();
    let ok_snapshots = ok_loaded.metadata.file_snapshots;
    let book = ok_loaded.book;
    let write_inst = make_instance(temp.path(), "SymlinkWrite", "1.20.1");
    write_file(&quests_dir(&write_inst), "data.snbt", DATA_120);
    symlink(&outside, &quests_dir(&write_inst).join("chapters")).unwrap();
    let mut edited = book;
    edited.chapters[0].quests[0].title = Some(QuestText::line("Nope"));
    assert!(preview_quest_book_save(&write_inst, &edited, &ok_snapshots).is_err());
    assert!(save_quest_book(&write_inst, &edited, &ok_snapshots).is_err());
    assert!(!outside.join("getting_started.snbt").exists());

    // Файл data.snbt — ссылка наружу.
    let file_inst = make_instance(temp.path(), "SymlinkFile", "1.20.1");
    write_minimal_120(&file_inst);
    let data = quests_dir(&file_inst).join("data.snbt");
    fs::remove_file(&data).unwrap();
    symlink(outside.join("secret.snbt"), &data).unwrap();
    assert!(load_quest_book(&file_inst).is_err());
}

const CHAPTER_COMMENTS: &str = r#"{
	id: "2000000000000001"
	group: ""
	order_index: 0
	filename: "comments"
	title: "Comments"
	quests: [
		// перед первым квестом
		{
			id: "3000000000000001"
			x: 0.0d
			y: 0.0d
			title: "First"
			description: ["Desc"]
			dependencies: [
				// комментарий в dependencies
				"3000000000000002"
			]
			tasks: [
				// комментарий в tasks
				{ id: "4000000000000001" type: "checkmark" }
			]
			rewards: [
				# комментарий в rewards
				{ id: "4100000000000001" type: "xp" xp: 10 }
			]
		}
		// между квестами
		{
			id: "3000000000000002"
			x: 2.0d
			y: 0.0d
			title: "Second"
			description: ["Desc"]
			tasks: [{ id: "4000000000000002" type: "checkmark" }]
			rewards: [{ id: "4100000000000002" type: "xp" xp: 5 }]
		}
		// после последнего квеста
	]
	quest_links: []
}
"#;

#[test]
fn list_comments_roundtrip_and_survive_edit() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "Comments", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    write_file(&dir, "chapters/comments.snbt", CHAPTER_COMMENTS);
    // Убираем старую главу, чтобы книга состояла из одной главы с комментариями.
    fs::remove_file(dir.join("chapters/getting_started.snbt")).unwrap();

    let loaded = load_quest_book(&inst).unwrap();
    let chapter = &loaded.book.chapters[0];
    assert_eq!(chapter.quests.len(), 2);
    assert_eq!(chapter.quests[0].dependencies.len(), 1);

    let mut snapshots = loaded.metadata.file_snapshots.clone();
    let preview = preview_quest_book_save(&inst, &loaded.book, &snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");

    let mut edited = loaded.book.clone();
    edited.chapters[0].quests[0].title = Some(QuestText::line("First changed"));
    let saved = save_quest_book(&inst, &edited, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/comments.snbt"]);
    let text = read_file(&dir, "chapters/comments.snbt");
    for comment in [
        "// перед первым квестом",
        "// комментарий в dependencies",
        "// комментарий в tasks",
        "# комментарий в rewards",
        "// между квестами",
        "// после последнего квеста",
    ] {
        assert!(
            text.contains(comment),
            "пропал комментарий {comment}:\n{text}"
        );
    }
    assert!(
        text.find("// перед первым квестом").unwrap() < text.find("// между квестами").unwrap()
    );

    // Добавление квеста сохраняет комментарии соседей, новый квест в конце.
    let mut added = saved.reimported.book.clone();
    let mut new_quest = added.chapters[0].quests[1].clone();
    new_quest.id = HexId::parse("3000000000000099").unwrap();
    new_quest.title = Some(QuestText::line("Added"));
    new_quest.x = 5.0;
    new_quest.tasks[0].id = HexId::parse("4000000000000099").unwrap();
    new_quest.rewards[0].id = HexId::parse("4100000000000099").unwrap();
    added.chapters[0].quests.push(new_quest);
    snapshots = saved.reimported.metadata.file_snapshots.clone();
    let saved = save_quest_book(&inst, &added, &snapshots).unwrap();
    snapshots = saved.reimported.metadata.file_snapshots.clone();
    assert_eq!(saved.reimported.book.chapters[0].quests.len(), 3);
    let text = read_file(&dir, "chapters/comments.snbt");
    assert!(text.contains("// между квестами"));
    assert!(text.contains("Added"));
    assert!(
        text.find("Added").unwrap()
            < text
                .find("// после последнего квеста")
                .unwrap()
                .max(text.rfind("Added").unwrap() + 1)
    );

    // Удаление первого квеста сохраняет комментарии соседей.
    let mut removed = saved.reimported.book.clone();
    removed.chapters[0].quests.remove(0);
    save_quest_book(&inst, &removed, &snapshots).unwrap();
    let text = read_file(&dir, "chapters/comments.snbt");
    assert!(text.contains("// перед первым квестом"));
    assert!(text.contains("// между квестами"));
    assert!(text.contains("// после последнего квеста"));
    assert!(!text.contains("First changed"));
}

const LANG_COMMENTS_121: &str = r#"{
	// заголовок языка
	"chapter.2000000000000002.title": "Modern Chapter"
	# подзаголовок квеста
	"quest.3000000000000002.title": "Modern Quest"
	"quest.3000000000000002.quest_subtitle": "Modern Sub"
	"quest.3000000000000002.quest_desc": [
		// комментарий внутри списка строк
		"Modern line 1"
		"Modern line 2"
	]
	"unknown.lang.key": "keep me"
}
"#;

#[test]
fn lang_roundtrip_and_quest_title_edit_updates_lang_file() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "LangEdit", "1.21.1");
    write_modern_121(&inst);
    let dir = quests_dir(&inst);
    write_file(&dir, "lang/en_us.snbt", LANG_COMMENTS_121);
    let before_chapter = read_file(&dir, "chapters/modern.snbt");

    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(loaded.book.translations.len(), 1);
    assert_eq!(loaded.book.translations[0].locale, "en_us");
    assert_eq!(
        loaded.book.translations[0].get_string("quest.3000000000000002.title"),
        Some("Modern Quest")
    );
    assert!(loaded.book.translations[0]
        .entries
        .iter()
        .any(|entry| matches!(entry, fixpack_core::domain::quest::LangEntry::Comment(text) if text == "// заголовок языка")));

    // Без правок lang-файл не меняется (порядок/комментарии/все ключи).
    let snapshots = loaded.metadata.file_snapshots.clone();
    let preview = preview_quest_book_save(&inst, &loaded.book, &snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    let saved = save_quest_book(&inst, &loaded.book, &snapshots).unwrap();
    assert!(saved.changed_files.is_empty());
    assert_eq!(
        read_file(&dir, "lang/en_us.snbt"),
        read_file(&dir, "lang/en_us.snbt")
    );
    let lang_after_noop = read_file(&dir, "lang/en_us.snbt");
    assert_eq!(lang_after_noop, LANG_COMMENTS_121);

    // Правка заголовка Modern-квеста меняет только значение в lang.
    let mut edited = loaded.book.clone();
    edited.chapters[0].quests[0].title = Some(QuestText::line("New Modern Quest"));
    let preview = preview_quest_book_save(&inst, &edited, &snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["lang/en_us.snbt"]);
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    let saved = save_quest_book(&inst, &edited, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    assert_eq!(read_file(&dir, "chapters/modern.snbt"), before_chapter);
    let lang_text = read_file(&dir, "lang/en_us.snbt");
    assert!(lang_text.contains("// заголовок языка"));
    assert!(lang_text.contains("# подзаголовок квеста"));
    assert!(lang_text.contains("// комментарий внутри списка строк"));
    assert!(lang_text.contains("unknown.lang.key"));
    assert!(lang_text.contains("\"keep me\""));
    assert!(lang_text.contains("quest.3000000000000002.title: \"New Modern Quest\""));
    assert!(lang_text.contains("chapter.2000000000000002.title: \"Modern Chapter\""));
    assert_eq!(
        saved.reimported.book.translations[0].get_string("quest.3000000000000002.title"),
        Some("New Modern Quest")
    );
    assert_eq!(
        saved.reimported.book.chapters[0].quests[0].title,
        Some(QuestText::LangKey(
            "quest.3000000000000002.title".to_string()
        ))
    );
}

#[test]
fn editing_lang_list_line_preserves_comments() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "LangListEdit", "1.21.1");
    write_modern_121(&inst);
    let dir = quests_dir(&inst);
    write_file(&dir, "lang/en_us.snbt", LANG_COMMENTS_121);
    let loaded = load_quest_book(&inst).unwrap();
    let snapshots = loaded.metadata.file_snapshots.clone();
    let mut book = loaded.book.clone();
    book.chapters[0].quests[0].description = Some(QuestText::lines(vec![
        "Изменённая строка".to_string(),
        "Modern line 2".to_string(),
    ]));
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    let lang_text = read_file(&dir, "lang/en_us.snbt");
    assert!(
        lang_text.contains("// комментарий внутри списка строк"),
        "{lang_text}"
    );
    assert!(lang_text.contains("\"Изменённая строка\""), "{lang_text}");
    assert!(lang_text.contains("\"Modern line 2\""), "{lang_text}");
    let comment_pos = lang_text
        .find("// комментарий внутри списка строк")
        .unwrap();
    let line_pos = lang_text.find("\"Изменённая строка\"").unwrap();
    assert!(comment_pos < line_pos, "{lang_text}");
}

#[test]
fn direct_translation_edit_add_and_delete_keys_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "LangDirectEdit", "1.21.1");
    write_modern_121(&inst);
    let dir = quests_dir(&inst);
    write_file(&dir, "lang/en_us.snbt", LANG_COMMENTS_121);
    let before_chapter = read_file(&dir, "chapters/modern.snbt");

    let loaded = load_quest_book(&inst).unwrap();
    let snapshots = loaded.metadata.file_snapshots.clone();

    // No-op: без правок файл не меняется байт-в-байт.
    let preview = preview_quest_book_save(&inst, &loaded.book, &snapshots).unwrap();
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    let noop = save_quest_book(&inst, &loaded.book, &snapshots).unwrap();
    assert!(noop.changed_files.is_empty(), "{noop:?}");
    assert_eq!(read_file(&dir, "lang/en_us.snbt"), LANG_COMMENTS_121);

    // Прямая правка строкового и списочного значений в translations.
    let mut book = loaded.book.clone();
    {
        let lang = &mut book.translations[0];
        let title = lang
            .entries
            .iter_mut()
            .find_map(|entry| match entry {
                LangEntry::Field { key, value } if key == "quest.3000000000000002.title" => {
                    Some(value)
                }
                _ => None,
            })
            .expect("title lang entry");
        *title = LangValue::String("Edited Direct".to_string());
        let desc = lang
            .entries
            .iter_mut()
            .find_map(|entry| match entry {
                LangEntry::Field { key, value } if key == "quest.3000000000000002.quest_desc" => {
                    Some(value)
                }
                _ => None,
            })
            .expect("desc lang entry");
        *desc = LangValue::List(vec![
            "Direct changed".to_string(),
            "Modern line 2".to_string(),
        ]);
        // Новый произвольный ключ (unknown-ключ сохраняется как есть).
        lang.entries.push(LangEntry::Field {
            key: "custom.extra.key".to_string(),
            value: LangValue::String("Custom value".to_string()),
        });
    }
    let preview = preview_quest_book_save(&inst, &book, &snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["lang/en_us.snbt"]);
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    assert_eq!(read_file(&dir, "chapters/modern.snbt"), before_chapter);
    let text = read_file(&dir, "lang/en_us.snbt");
    assert!(text.contains("Edited Direct"), "{text}");
    assert!(text.contains("Direct changed"), "{text}");
    assert!(text.contains("Modern line 2"), "{text}");
    assert!(
        text.contains("// комментарий внутри списка строк"),
        "{text}"
    );
    assert!(text.contains("custom.extra.key"), "{text}");
    assert!(text.contains("\"Custom value\""), "{text}");
    assert!(text.contains("unknown.lang.key"), "{text}");
    assert!(
        text.find("// комментарий внутри списка строк").unwrap()
            < text.find("\"Direct changed\"").unwrap(),
        "{text}"
    );
    assert_eq!(
        saved.reimported.book.translations[0].get_string("quest.3000000000000002.title"),
        Some("Edited Direct")
    );
    assert_eq!(
        saved.reimported.book.translations[0].get_string("custom.extra.key"),
        Some("Custom value")
    );
    assert_eq!(
        saved.reimported.book.translations[0].get_list("quest.3000000000000002.quest_desc"),
        Some(&["Direct changed".to_string(), "Modern line 2".to_string()][..])
    );

    // Удаление ключей: произвольного, обычного и списочного (с raw-списком).
    let mut snapshots = saved.reimported.metadata.file_snapshots.clone();
    let mut removed = saved.reimported.book.clone();
    {
        let lang = &mut removed.translations[0];
        lang.entries.retain(|entry| match entry {
            LangEntry::Field { key, .. } => {
                key != "custom.extra.key"
                    && key != "quest.3000000000000002.quest_subtitle"
                    && key != "quest.3000000000000002.quest_desc"
            }
            LangEntry::Comment(_) => true,
        });
        lang.raw_lists
            .retain(|list| list.key != "quest.3000000000000002.quest_desc");
    }
    let preview = preview_quest_book_save(&inst, &removed, &snapshots).unwrap();
    assert_eq!(preview.changed_files, vec!["lang/en_us.snbt"]);
    let saved = save_quest_book(&inst, &removed, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    let text = read_file(&dir, "lang/en_us.snbt");
    assert!(!text.contains("custom.extra.key"), "{text}");
    assert!(
        !text.contains("quest.3000000000000002.quest_subtitle"),
        "{text}"
    );
    assert!(
        !text.contains("quest.3000000000000002.quest_desc"),
        "{text}"
    );
    assert!(
        !text.contains("// комментарий внутри списка строк"),
        "{text}"
    );
    assert!(text.contains("Edited Direct"), "{text}");
    assert!(text.contains("unknown.lang.key"), "{text}");
    assert!(text.contains("// заголовок языка"), "{text}");
    let reimported = &saved.reimported.book.translations[0];
    assert!(reimported.get("custom.extra.key").is_none());
    assert!(reimported
        .get("quest.3000000000000002.quest_subtitle")
        .is_none());
    assert!(reimported
        .get("quest.3000000000000002.quest_desc")
        .is_none());
    assert_eq!(
        reimported.get_string("quest.3000000000000002.title"),
        Some("Edited Direct")
    );
    assert!(reimported
        .raw_lists
        .iter()
        .all(|list| { list.key != "quest.3000000000000002.quest_desc" }));
    snapshots = saved.reimported.metadata.file_snapshots;
    let noop = preview_quest_book_save(&inst, &saved.reimported.book, &snapshots).unwrap();
    assert!(noop.changed_files.is_empty(), "{noop:?}");
    assert!(noop.conflicts.is_empty(), "{noop:?}");
}

const LANG_LIST_RESIZE_121: &str = r#"{
	"chapter.2000000000000002.title": "Modern Chapter"
	"quest.3000000000000002.title": "Modern Quest"
	"quest.3000000000000002.quest_subtitle": "Modern Sub"
	"quest.3000000000000002.quest_desc": [
		// перед первой
		"Line 1"
		// между первой и второй
		"Line 2"
		// после второй
	]
}
"#;

#[test]
fn translation_list_resize_2_to_3_and_3_to_1_preserves_comments() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "LangListResize", "1.21.1");
    write_modern_121(&inst);
    let dir = quests_dir(&inst);
    write_file(&dir, "lang/en_us.snbt", LANG_LIST_RESIZE_121);
    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(
        loaded.book.translations[0].get_list("quest.3000000000000002.quest_desc"),
        Some(&["Line 1".to_string(), "Line 2".to_string()][..])
    );

    // 2 -> 3 строки: новая строка дописывается в конец, комментарии на месте.
    let mut book = loaded.book.clone();
    let desc = book.translations[0]
        .entries
        .iter_mut()
        .find_map(|entry| match entry {
            LangEntry::Field { key, value } if key == "quest.3000000000000002.quest_desc" => {
                Some(value)
            }
            _ => None,
        })
        .expect("quest_desc entry");
    *desc = LangValue::List(vec![
        "Line 1".to_string(),
        "Line 2".to_string(),
        "Line 3".to_string(),
    ]);
    let saved = save_quest_book(&inst, &book, &loaded.metadata.file_snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    let text = read_file(&dir, "lang/en_us.snbt");
    for comment in [
        "// перед первой",
        "// между первой и второй",
        "// после второй",
    ] {
        assert!(text.contains(comment), "{text}");
    }
    let c1 = text.find("// перед первой").unwrap();
    let l1 = text.find("\"Line 1\"").unwrap();
    let c2 = text.find("// между первой и второй").unwrap();
    let l2 = text.find("\"Line 2\"").unwrap();
    let c3 = text.find("// после второй").unwrap();
    let l3 = text.find("\"Line 3\"").unwrap();
    assert!(
        c1 < l1 && l1 < c2 && c2 < l2 && l2 < c3 && c3 < l3,
        "{text}"
    );
    assert_eq!(
        saved.reimported.book.translations[0].get_list("quest.3000000000000002.quest_desc"),
        Some(
            &[
                "Line 1".to_string(),
                "Line 2".to_string(),
                "Line 3".to_string()
            ][..]
        )
    );

    // 3 -> 1 строка: лишние строки пропадают, комментарии остаются.
    let mut shortened = saved.reimported.book.clone();
    let desc = shortened.translations[0]
        .entries
        .iter_mut()
        .find_map(|entry| match entry {
            LangEntry::Field { key, value } if key == "quest.3000000000000002.quest_desc" => {
                Some(value)
            }
            _ => None,
        })
        .expect("quest_desc entry");
    *desc = LangValue::List(vec!["Only line".to_string()]);
    let saved =
        save_quest_book(&inst, &shortened, &saved.reimported.metadata.file_snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    let text = read_file(&dir, "lang/en_us.snbt");
    assert!(text.contains("\"Only line\""), "{text}");
    assert!(!text.contains("Line 1"), "{text}");
    assert!(!text.contains("Line 2"), "{text}");
    assert!(!text.contains("Line 3"), "{text}");
    for comment in [
        "// перед первой",
        "// между первой и второй",
        "// после второй",
    ] {
        assert!(text.contains(comment), "{text}");
    }
    assert_eq!(
        saved.reimported.book.translations[0].get_list("quest.3000000000000002.quest_desc"),
        Some(&["Only line".to_string()][..])
    );
}

#[test]
fn remove_then_set_lang_key_drops_stale_raw_list_comments() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "LangRemoveSet", "1.21.1");
    write_modern_121(&inst);
    let dir = quests_dir(&inst);
    write_file(&dir, "lang/en_us.snbt", LANG_COMMENTS_121);
    let loaded = load_quest_book(&inst).unwrap();
    let snapshots = loaded.metadata.file_snapshots;
    let mut book = loaded.book.clone();
    let key = "quest.3000000000000002.quest_desc";
    let lang = &mut book.translations[0];
    assert!(lang.remove(key));
    lang.set_list(key, vec!["Новая строка".to_string()]);
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    let lang_text = read_file(&dir, "lang/en_us.snbt");
    assert!(
        lang_text.contains("quest.3000000000000002.quest_desc"),
        "{lang_text}"
    );
    assert!(lang_text.contains("\"Новая строка\""), "{lang_text}");
    assert!(
        !lang_text.contains("// комментарий внутри списка строк"),
        "{lang_text}"
    );
    assert!(!lang_text.contains("Modern line 1"), "{lang_text}");
    assert!(!lang_text.contains("Modern line 2"), "{lang_text}");
}

#[test]
fn stale_second_instance_gets_conflict_instead_of_overwriting() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "ABScenario", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);

    let loaded_a = load_quest_book(&inst).unwrap();
    let loaded_b = load_quest_book(&inst).unwrap();
    let snapshots_a = loaded_a.metadata.file_snapshots.clone();
    let snapshots_b = loaded_b.metadata.file_snapshots.clone();

    let mut book_a = loaded_a.book.clone();
    book_a.chapters[0].quests[0].title = Some(QuestText::line("Instance A"));
    let saved_a = save_quest_book(&inst, &book_a, &snapshots_a).unwrap();
    assert_eq!(saved_a.changed_files, vec!["chapters/getting_started.snbt"]);
    let disk_after_a = read_file(&dir, "chapters/getting_started.snbt");
    assert!(disk_after_a.contains("Instance A"));

    // Второй экземпляр загружен до сохранения A — его снимки v1, диск уже v2.
    let mut book_b = loaded_b.book.clone();
    book_b.chapters[0].quests[0].title = Some(QuestText::line("Instance B"));
    let preview = preview_quest_book_save(&inst, &book_b, &snapshots_b).unwrap();
    assert!(!preview.conflicts.is_empty(), "{preview:?}");
    assert!(matches!(
        save_quest_book(&inst, &book_b, &snapshots_b),
        Err(ImportError::QuestBookConflict(_))
    ));
    assert_eq!(
        read_file(&dir, "chapters/getting_started.snbt"),
        disk_after_a
    );
}

#[test]
fn conflict_detection_is_strict_about_content_and_numeric_types() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "StrictConflict", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let snapshots = loaded.metadata.file_snapshots;
    let mut book = loaded.book.clone();
    book.chapters[0].quests[0].title = Some(QuestText::line("Book edit"));

    // Touch без изменения содержимого — не конфликт.
    let original = read_file(&dir, "chapters/getting_started.snbt");
    fs::write(dir.join("chapters/getting_started.snbt"), &original).unwrap();
    let preview = preview_quest_book_save(&inst, &book, &snapshots).unwrap();
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["chapters/getting_started.snbt"]);

    // Изменение содержимого — конфликт.
    let inst2 = make_instance(temp.path(), "ConflictChanged", "1.20.1");
    write_minimal_120(&inst2);
    let dir2 = quests_dir(&inst2);
    let loaded2 = load_quest_book(&inst2).unwrap();
    let snapshots2 = loaded2.metadata.file_snapshots.clone();
    let mut book2 = loaded2.book.clone();
    book2.chapters[0].quests[0].title = Some(QuestText::line("Book edit 2"));
    let changed = read_file(&dir2, "chapters/getting_started.snbt")
        .replace("Original Quest", "External Change");
    fs::write(dir2.join("chapters/getting_started.snbt"), changed).unwrap();
    let preview = preview_quest_book_save(&inst2, &book2, &snapshots2).unwrap();
    assert!(!preview.conflicts.is_empty());
    assert!(matches!(
        save_quest_book(&inst2, &book2, &snapshots2),
        Err(ImportError::QuestBookConflict(_))
    ));

    // Смена числового типа 2 -> 2b (значение то же, тип другой) — конфликт.
    let inst3 = make_instance(temp.path(), "ConflictType", "1.20.1");
    write_minimal_120(&inst3);
    let dir3 = quests_dir(&inst3);
    let loaded3 = load_quest_book(&inst3).unwrap();
    let snapshots3 = loaded3.metadata.file_snapshots.clone();
    let mut book3 = loaded3.book.clone();
    book3.chapters[0].quests[0].title = Some(QuestText::line("Book edit 3"));
    let retyped = read_file(&dir3, "chapters/getting_started.snbt")
        .replace("invisible_until_tasks: 2", "invisible_until_tasks: 2b");
    assert_ne!(retyped, read_file(&dir3, "chapters/getting_started.snbt"));
    fs::write(dir3.join("chapters/getting_started.snbt"), retyped).unwrap();
    let preview = preview_quest_book_save(&inst3, &book3, &snapshots3).unwrap();
    assert!(
        !preview.conflicts.is_empty(),
        "смена типа Int->Byte должна быть конфликтом: {preview:?}"
    );
    assert!(matches!(
        save_quest_book(&inst3, &book3, &snapshots3),
        Err(ImportError::QuestBookConflict(_))
    ));

    // Внешнее изменение lang-файла тоже конфликт.
    let inst4 = make_instance(temp.path(), "ConflictLang", "1.21.1");
    write_modern_121(&inst4);
    let dir4 = quests_dir(&inst4);
    let loaded4 = load_quest_book(&inst4).unwrap();
    let snapshots4 = loaded4.metadata.file_snapshots.clone();
    let mut book4 = loaded4.book.clone();
    book4.chapters[0].title = Some(QuestText::line("Edited Chapter"));
    let lang = read_file(&dir4, "lang/en_us.snbt").replace("Modern Quest", "External");
    fs::write(dir4.join("lang/en_us.snbt"), lang).unwrap();
    let preview = preview_quest_book_save(&inst4, &book4, &snapshots4).unwrap();
    assert!(!preview.conflicts.is_empty(), "{preview:?}");
}

#[test]
fn save_result_contains_validation_issues() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "SaveIssues", "1.20.1");
    write_minimal_120(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    assert!(loaded.book.chapters[0].quests[0].tasks.len() == 1);
    let mut book = loaded.book.clone();
    book.chapters[0].quests[0].tasks.clear();
    let saved = save_quest_book(&inst, &book, &loaded.metadata.file_snapshots).unwrap();
    assert!(saved
        .issues
        .iter()
        .any(|issue| issue.kind == QuestIssueKind::MissingTasks));
}

#[cfg(unix)]
#[test]
fn failed_restore_keeps_book_intact_and_partial_backup_is_cleaned() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let inst = make_instance(temp.path(), "RestoreFail", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);

    // Создаём бэкап, затем портим его symlink-ом внутри.
    let loaded = load_quest_book(&inst).unwrap();
    let snapshots = loaded.metadata.file_snapshots;
    let mut book = loaded.book;
    book.chapters[0].quests[0].title = Some(QuestText::line("Before Restore"));
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    let backup_path = PathBuf::from(saved.backup_path.unwrap());
    symlink(&outside, backup_path.join("evil-link")).unwrap();
    let before = read_file(&dir, "chapters/getting_started.snbt");
    let error = restore_quest_backup(&inst, backup_path.file_name().unwrap().to_str().unwrap());
    assert!(error.is_err());
    assert_eq!(read_file(&dir, "chapters/getting_started.snbt"), before);
    assert!(list_quest_backups(&inst).is_err());

    // Сбой создания бэкапа из-за symlink в папке книги не оставляет частичный бэкап.
    let inst2 = make_instance(temp.path(), "BackupFail", "1.20.1");
    write_minimal_120(&inst2);
    let loaded2 = load_quest_book(&inst2).unwrap();
    let dir2 = quests_dir(&inst2);
    symlink(&outside, dir2.join("extra-link")).unwrap();
    let mut book2 = loaded2.book.clone();
    book2.chapters[0].quests[0].title = Some(QuestText::line("Changed"));
    let error = save_quest_book(&inst2, &book2, &loaded2.metadata.file_snapshots);
    assert!(error.is_err());
    let backups_root = dir2.join(".fixpack-backups");
    if backups_root.exists() {
        assert_eq!(fs::read_dir(&backups_root).unwrap().count(), 0);
    }
}

#[test]
fn chapter_groups_comments_and_wrapper_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "GroupsComments", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let groups = r#"{
	// комментарий в обёртке
	unknown_wrapper: "keep"
	chapter_groups: [
		// перед первой группой
		{ id: "1000000000000001" title: "Main" }
		// между группами
		{ id: "1000000000000002" title: "Second" }
		// после последней группы
	]
}
"#;
    write_file(&dir, "chapter_groups.snbt", groups);

    let loaded = load_quest_book(&inst).unwrap();
    assert_eq!(loaded.book.chapter_groups.len(), 2);
    let snapshots = loaded.metadata.file_snapshots.clone();
    let preview = preview_quest_book_save(&inst, &loaded.book, &snapshots).unwrap();
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    assert!(preview.changed_files.is_empty(), "{preview:?}");
    let saved = save_quest_book(&inst, &loaded.book, &snapshots).unwrap();
    assert!(saved.changed_files.is_empty());
    assert_eq!(read_file(&dir, "chapter_groups.snbt"), groups);

    // Внешняя правка неизвестного поля в корневой обёртке — конфликт.
    fs::write(
        dir.join("chapter_groups.snbt"),
        groups.replace("unknown_wrapper: \"keep\"", "unknown_wrapper: \"external\""),
    )
    .unwrap();
    let preview = preview_quest_book_save(&inst, &loaded.book, &snapshots).unwrap();
    assert!(!preview.conflicts.is_empty(), "{preview:?}");
    let mut edited = loaded.book.clone();
    edited.chapter_groups[0].title = Some(QuestText::line("Changed"));
    assert!(matches!(
        save_quest_book(&inst, &edited, &snapshots),
        Err(ImportError::QuestBookConflict(_))
    ));
}

#[test]
fn removing_modern_title_removes_lang_key() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "RemoveLang", "1.21.1");
    write_modern_121(&inst);
    let dir = quests_dir(&inst);
    write_file(&dir, "lang/en_us.snbt", LANG_COMMENTS_121);
    let before_chapter = read_file(&dir, "chapters/modern.snbt");

    let loaded = load_quest_book(&inst).unwrap();
    let mut book = loaded.book.clone();
    book.chapters[0].quests[0].title = None;
    let saved = save_quest_book(&inst, &book, &loaded.metadata.file_snapshots).unwrap();
    assert_eq!(saved.changed_files, vec!["lang/en_us.snbt"]);
    let lang_text = read_file(&dir, "lang/en_us.snbt");
    assert!(
        !lang_text.contains("quest.3000000000000002.title"),
        "{lang_text}"
    );
    assert!(lang_text.contains("// заголовок языка"));
    assert!(lang_text.contains("// комментарий внутри списка строк"));
    assert!(lang_text.contains("quest.3000000000000002.quest_subtitle"));
    assert_eq!(read_file(&dir, "chapters/modern.snbt"), before_chapter);
    assert_eq!(saved.reimported.book.chapters[0].quests[0].title, None);
}

#[test]
fn restore_rejects_corrupted_backup_without_touching_book() {
    let temp = tempfile::tempdir().unwrap();
    let inst = make_instance(temp.path(), "CorruptBackup", "1.20.1");
    write_minimal_120(&inst);
    let dir = quests_dir(&inst);
    let loaded = load_quest_book(&inst).unwrap();
    let snapshots = loaded.metadata.file_snapshots;
    let mut book = loaded.book;
    book.chapters[0].quests[0].title = Some(QuestText::line("Current Book"));
    let saved = save_quest_book(&inst, &book, &snapshots).unwrap();
    let backup_path = PathBuf::from(saved.backup_path.unwrap());
    let backup_id = backup_path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let before_current = read_file(&dir, "chapters/getting_started.snbt");

    // Портим резервную копию: битый SNBT.
    fs::write(backup_path.join("data.snbt"), "{ broken: [ }\n").unwrap();
    let error = restore_quest_backup(&inst, &backup_id);
    assert!(error.is_err());
    assert_eq!(
        read_file(&dir, "chapters/getting_started.snbt"),
        before_current
    );
    let reloaded = load_quest_book(&inst).unwrap();
    assert_eq!(
        reloaded.book.chapters[0].quests[0].title,
        Some(QuestText::line("Current Book"))
    );
    let parent = dir.parent().unwrap();
    let leftovers: Vec<_> = fs::read_dir(parent)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            name.starts_with(".fixpack-old-") || name.starts_with(".fixpack-restore-")
        })
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}
