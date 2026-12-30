import type {
  Chapter,
  ChapterGroup,
  ChapterImage,
  GroupRef,
  ItemStackValue,
  ItemTaskFields,
  LangEntry,
  LangFile,
  LangRawList,
  LangValue,
  Quest,
  QuestBook,
  QuestBookProfile,
  QuestLink,
  QuestRef,
  QuestReward,
  QuestRewardKind,
  QuestTask,
  QuestTaskKind,
  QuestText,
  TableRef,
} from "./types";

/** Maximum number of undo snapshots kept in memory. */
const HISTORY_LIMIT = 50;

export interface QuestEditorState {
  book: QuestBook | null;
  /** Last loaded/saved book used to detect unsaved changes. */
  saved: QuestBook | null;
  past: QuestBook[];
  future: QuestBook[];
}

export const initialQuestEditorState: QuestEditorState = {
  book: null,
  saved: null,
  past: [],
  future: [],
};

export type QuestEditorAction =
  | { type: "load"; book: QuestBook }
  | { type: "commit"; book: QuestBook }
  | { type: "undo" }
  | { type: "redo" }
  | { type: "saved"; book: QuestBook };

export function questEditorReducer(
  state: QuestEditorState,
  action: QuestEditorAction,
): QuestEditorState {
  switch (action.type) {
    case "load":
    case "saved":
      return {
        book: action.book,
        saved: action.book,
        past: [],
        future: [],
      };
    case "commit": {
      if (!state.book) {
        // commit без загруженной книги не создаёт «чистое» состояние:
        // базовая линия остаётся пустой, поэтому книга считается изменённой.
        return { ...state, book: action.book, saved: null, past: [], future: [] };
      }
      const past = [...state.past, state.book].slice(-HISTORY_LIMIT);
      return {
        ...state,
        book: action.book,
        past,
        future: [],
      };
    }
    case "undo": {
      if (!state.book || state.past.length === 0) {
        return state;
      }
      const previous = state.past[state.past.length - 1];
      return {
        ...state,
        book: previous,
        past: state.past.slice(0, -1),
        future: [state.book, ...state.future],
      };
    }
    case "redo": {
      if (!state.book || state.future.length === 0) {
        return state;
      }
      const [next, ...rest] = state.future;
      return {
        ...state,
        book: next,
        past: [...state.past, state.book].slice(-HISTORY_LIMIT),
        future: rest,
      };
    }
  }
}

export function isQuestEditorDirty(state: QuestEditorState): boolean {
  return state.book !== null && state.book !== state.saved;
}

// ---------------------------------------------------------------------------
// Ids
// ---------------------------------------------------------------------------

const HEX_ID_PATTERN = /^[0-9A-Fa-f]{16}$/;

function isValidHexId(value: string): boolean {
  return HEX_ID_PATTERN.test(value.trim());
}

function addId(used: Set<string>, value: string) {
  used.add(value.toUpperCase());
}

/** Collects every object id in the book (groups, chapters, links, images,
 * quests, tasks, rewards, reward tables and table entries). */
export function collectUsedIds(book: QuestBook): Set<string> {
  const used = new Set<string>();
  for (const group of book.chapterGroups) {
    addId(used, group.id);
  }
  for (const chapter of book.chapters) {
    addId(used, chapter.id);
    for (const image of chapter.images) {
      if (image.id) {
        addId(used, image.id);
      }
    }
    for (const link of chapter.questLinks) {
      addId(used, link.id);
    }
    for (const quest of chapter.quests) {
      addId(used, quest.id);
      for (const task of quest.tasks) {
        addId(used, task.id);
      }
      for (const reward of quest.rewards) {
        addId(used, reward.id);
      }
    }
  }
  for (const table of book.rewardTables) {
    addId(used, table.id);
    for (const entry of table.rewards) {
      if (entry.id) {
        addId(used, entry.id);
      }
    }
  }
  return used;
}

/**
 * Language keys that the core's `effective_translations` rewrites (or removes)
 * on save because the owning object still stores an inline text: editing or
 * deleting such keys in the translations modal is overridden when saving.
 * Mirrors `QuestTextField::lang_key` / chapter/group keys (uppercase hex).
 */
export function collectInlineLangKeys(book: QuestBook): Set<string> {
  const keys = new Set<string>();
  const canonical = (id: string) => id.toUpperCase();
  for (const group of book.chapterGroups) {
    if (group.title && "inline" in group.title) {
      keys.add(`chapter_group.${canonical(group.id)}.title`);
    }
  }
  for (const chapter of book.chapters) {
    const chapterId = canonical(chapter.id);
    if (chapter.title && "inline" in chapter.title) {
      keys.add(`chapter.${chapterId}.title`);
    }
    if (chapter.subtitle && "inline" in chapter.subtitle) {
      keys.add(`chapter.${chapterId}.chapter_subtitle`);
    }
    for (const quest of chapter.quests) {
      const questId = canonical(quest.id);
      if (quest.title && "inline" in quest.title) {
        keys.add(`quest.${questId}.title`);
      }
      if (quest.subtitle && "inline" in quest.subtitle) {
        keys.add(`quest.${questId}.quest_subtitle`);
      }
      if (quest.description && "inline" in quest.description) {
        keys.add(`quest.${questId}.quest_desc`);
      }
    }
  }
  return keys;
}

/**
 * Deterministic FNV-1a id generator matching the domain rule: uppercase 16-hex
 * `%016X`, positive long (top bit unset), reserved 0/1 skipped, collisions avoided.
 */
export function generateHexId(used: Set<string>, seed: string): string {
  let attempt = 0;
  while (true) {
    const bytes = new TextEncoder().encode(`${seed}#${attempt}`);
    let hash = 0xcbf29ce484222325n;
    for (const byte of bytes) {
      hash ^= BigInt(byte);
      hash = BigInt.asUintN(64, hash * 0x100000001b3n);
    }
    let value = hash & 0x7fffffffffffffffn;
    if (value <= 1n) {
      value += 2n;
    }
    const id = value.toString(16).toUpperCase().padStart(16, "0");
    if (!used.has(id)) {
      used.add(id);
      return id;
    }
    attempt += 1;
  }
}

// ---------------------------------------------------------------------------
// Book/quest immutable updates
// ---------------------------------------------------------------------------

export function updateChapter(
  book: QuestBook,
  chapterId: string,
  updater: (chapter: QuestBook["chapters"][number]) => QuestBook["chapters"][number],
): QuestBook {
  return {
    ...book,
    chapters: book.chapters.map((chapter) =>
      chapter.id === chapterId ? updater(chapter) : chapter,
    ),
  };
}

export function updateQuest(
  book: QuestBook,
  chapterId: string,
  questId: string,
  updater: (quest: Quest) => Quest,
): QuestBook {
  return updateChapter(book, chapterId, (chapter) => ({
    ...chapter,
    quests: chapter.quests.map((quest) => (quest.id === questId ? updater(quest) : quest)),
  }));
}

/** Moves a quest (with its id, raw node and dependencies) to another chapter.
 * Chapter-local `questLinks` stay in their chapter. Returns the same book when
 * the move is a no-op or invalid. */
export function moveQuest(
  book: QuestBook,
  questId: string,
  targetChapterId: string,
): QuestBook {
  const source = book.chapters.find((chapter) =>
    chapter.quests.some((quest) => quest.id === questId),
  );
  if (!source || source.id === targetChapterId) {
    return book;
  }
  const target = book.chapters.find((chapter) => chapter.id === targetChapterId);
  if (!target || target.quests.some((quest) => quest.id === questId)) {
    return book;
  }
  const quest = source.quests.find((item) => item.id === questId);
  if (!quest) {
    return book;
  }
  return {
    ...book,
    chapters: book.chapters.map((chapter) => {
      if (chapter.id === source.id) {
        return {
          ...chapter,
          quests: chapter.quests.filter((item) => item.id !== questId),
        };
      }
      if (chapter.id === target.id) {
        return { ...chapter, quests: [...chapter.quests, quest] };
      }
      return chapter;
    }),
  };
}

export function updateTask(quest: Quest, taskId: string, updater: (task: QuestTask) => QuestTask): Quest {
  return {
    ...quest,
    tasks: quest.tasks.map((task) => (task.id === taskId ? updater(task) : task)),
  };
}

export function updateReward(
  quest: Quest,
  rewardId: string,
  updater: (reward: QuestReward) => QuestReward,
): Quest {
  return {
    ...quest,
    rewards: quest.rewards.map((reward) => (reward.id === rewardId ? updater(reward) : reward)),
  };
}

// ---------------------------------------------------------------------------
// Text helpers (QuestText inline <-> lang keys)
// ---------------------------------------------------------------------------

function lookupTranslationLines(book: QuestBook, key: string): string[] | null {
  const fallback = book.defaults.fallbackLocale ?? "en_us";
  const locales: string[] = [];
  for (const locale of [fallback, "en_us"]) {
    if (!locales.includes(locale)) {
      locales.push(locale);
    }
  }
  for (const file of book.translations) {
    if (!locales.includes(file.locale)) {
      locales.push(file.locale);
    }
  }
  for (const locale of locales) {
    const file = book.translations.find((translation) => translation.locale === locale);
    if (!file) {
      continue;
    }
    for (const entry of file.entries) {
      if ("field" in entry && entry.field.key === key) {
        const value = entry.field.value;
        return "string" in value ? [value.string] : value.list;
      }
    }
  }
  return null;
}

export function textDisplay(
  text: QuestText | null | undefined,
  book: QuestBook,
  fallback = "",
): string {
  if (!text) {
    return fallback;
  }
  if ("inline" in text) {
    return text.inline.join("\n");
  }
  const lines = lookupTranslationLines(book, text.langKey);
  return lines ? lines.join("\n") : fallback;
}

export function questDisplayTitle(book: QuestBook, quest: Quest): string {
  return textDisplay(quest.title, book, "Без названия");
}

export function chapterDisplayTitle(book: QuestBook, chapter: QuestBook["chapters"][number]): string {
  return textDisplay(chapter.title, book, chapter.filename || chapter.id);
}

export function inlineText(value: string, asList: boolean): QuestText | null {
  if (!asList) {
    return value.trim().length === 0 ? null : { inline: [value] };
  }
  const lines = value.split("\n");
  return lines.some((line) => line.trim().length > 0) ? { inline: lines } : null;
}

// ---------------------------------------------------------------------------
// Item helpers
// ---------------------------------------------------------------------------

export function itemIdOf(item: ItemStackValue | null | undefined): string {
  if (!item) {
    return "";
  }
  if ("id" in item && typeof item.id === "string") {
    return item.id;
  }
  if ("legacyCompound" in item) {
    return item.legacyCompound.id;
  }
  if ("components" in item) {
    return item.components.id;
  }
  return "";
}

export function setItemId(
  item: ItemStackValue | null,
  id: string,
  profile: QuestBookProfile,
): ItemStackValue | null {
  const trimmed = id.trim();
  if (!trimmed) {
    return null;
  }
  if (item && "legacyCompound" in item) {
    return { legacyCompound: { ...item.legacyCompound, id: trimmed } };
  }
  if (item && "components" in item) {
    return { components: { ...item.components, id: trimmed } };
  }
  if (item && "id" in item) {
    return { id: trimmed };
  }
  return profile === "modern"
    ? { components: { id: trimmed, count: 1, components: null } }
    : { legacyCompound: { id: trimmed, count: 1, tag: null } };
}

// ---------------------------------------------------------------------------
// Constructors for new objects
// ---------------------------------------------------------------------------

export function groupRefFromId(groupId: string): GroupRef {
  const trimmed = groupId.trim();
  return {
    target: isValidHexId(trimmed) ? trimmed : null,
    raw: trimmed,
  };
}

export function groupKeyOf(group: GroupRef): string {
  return (group.target ?? group.raw.trim()).toUpperCase();
}

/** Deterministic safe filename for a new chapter (`chapter_<hex>`), unique
 * against existing chapter filenames. */
export function chapterFilenameFor(
  id: string,
  existingFilenames: Iterable<string>,
): string {
  const taken = new Set(existingFilenames);
  const base = `chapter_${id.toLowerCase()}`;
  // Суффикс _2… — защита от дубля filename (для FTB Quests фатален).
  let candidate = base;
  let suffix = 2;
  while (taken.has(candidate)) {
    candidate = `${base}_${suffix}`;
    suffix += 1;
  }
  return candidate;
}

export function nextChapterOrderIndex(book: QuestBook, groupId: string): number {
  const key = groupId.trim().toUpperCase();
  const siblings = book.chapters.filter(
    (chapter) => groupKeyOf(chapter.group) === key,
  );
  if (siblings.length === 0) {
    return 0;
  }
  return Math.max(...siblings.map((chapter) => chapter.orderIndex)) + 1;
}

export function createChapter(
  id: string,
  filename: string,
  groupId: string,
  orderIndex: number,
): Chapter {
  return {
    id,
    filename,
    group: groupRefFromId(groupId),
    orderIndex,
    title: { inline: ["Новая глава"] },
    subtitle: null,
    icon: null,
    alwaysInvisible: null,
    defaultQuestShape: null,
    defaultQuestSize: null,
    defaultHideDependencyLines: null,
    images: [],
    defaultMinWidth: null,
    progressionMode: null,
    consumeItems: null,
    hideQuestDetailsUntilStartable: null,
    hideQuestUntilDepsVisible: null,
    hideQuestUntilDepsComplete: null,
    defaultRepeatableQuest: null,
    requireSequentialTasks: null,
    autofocusId: null,
    quests: [],
    questLinks: [],
    raw: { entries: [] },
  };
}

export function createChapterGroup(id: string): ChapterGroup {
  return {
    id,
    title: { inline: ["Новая группа"] },
    raw: { entries: [] },
  };
}

export function removeChapter(book: QuestBook, chapterId: string): QuestBook {
  return {
    ...book,
    chapters: book.chapters.filter((chapter) => chapter.id !== chapterId),
  };
}

/** Removes a group and moves its chapters to the default (empty) group. */
export function removeChapterGroup(book: QuestBook, groupId: string): QuestBook {
  const key = groupId.trim().toUpperCase();
  return {
    ...book,
    chapterGroups: book.chapterGroups.filter(
      (group) => group.id.toUpperCase() !== key,
    ),
    chapters: book.chapters.map((chapter) =>
      groupKeyOf(chapter.group) === key
        ? { ...chapter, group: groupRefFromId("") }
        : chapter,
    ),
  };
}

export function createQuest(id: string, x: number, y: number): Quest {
  return {
    id,
    x,
    y,
    shape: null,
    title: { inline: ["Новый квест"] },
    subtitle: null,
    description: null,
    icon: null,
    guidePage: null,
    disableRecipeMod: null,
    hideDependencyLines: null,
    hideDependentLines: null,
    minRequiredDependencies: null,
    dependencies: [],
    dependencyRequirement: null,
    hideUntilDepsVisible: null,
    hideUntilDepsComplete: null,
    hideTextUntilComplete: null,
    size: null,
    iconScale: null,
    optional: null,
    minWidth: null,
    canRepeat: null,
    invisible: null,
    invisibleUntilTasks: null,
    ignoreRewardBlocking: null,
    progressionMode: null,
    hideDetailsUntilStartable: null,
    requireSequentialTasks: null,
    maxCompletableDependents: null,
    hideLockIcon: null,
    repeatCooldown: null,
    tasks: [],
    rewards: [],
    raw: { entries: [] },
  };
}

export const BASIC_TASK_KINDS = [
  "item",
  "checkmark",
  "xp",
  "kill",
  "dimension",
  "stat",
  "advancement",
  "biome",
  "structure",
  "gamestage",
] as const;

export type BasicTaskKind = (typeof BASIC_TASK_KINDS)[number];

export const BASIC_REWARD_KINDS = [
  "item",
  "xp",
  "command",
  "xp_levels",
  "toast",
  "gamestage",
  "advancement",
  "choice",
  "loot",
  "random",
  "all_table",
] as const;

export type BasicRewardKind = (typeof BASIC_REWARD_KINDS)[number];

export function isTableRewardKind(kind: QuestRewardKind): boolean {
  return (
    kind === "choice" ||
    kind === "all_table" ||
    kind === "random" ||
    kind === "loot"
  );
}

/** Parses a table id input: signed decimal long or 16 hex digits (`0x` optional). */
export function parseTableIdInput(
  input: string,
): { value: TableRef | null; valid: boolean } {
  const trimmed = input.trim();
  if (trimmed.length === 0) {
    return { value: null, valid: true };
  }
  const prefixedHex = /^0x[0-9a-fA-F]{1,16}$/i.test(trimmed);
  const bareHex =
    /^[0-9a-fA-F]{16}$/.test(trimmed) && /[a-fA-F]/.test(trimmed);
  if (prefixedHex || bareHex) {
    let value = BigInt(
      trimmed.toLowerCase().startsWith("0x") ? trimmed : `0x${trimmed}`,
    );
    if (value >= 0x8000000000000000n) {
      value -= 0x10000000000000000n;
    }
    const decimal = value.toString(10);
    return { value: { id: decimal, raw: decimal }, valid: true };
  }
  if (/^-?\d{1,19}$/.test(trimmed)) {
    const value = BigInt(trimmed);
    if (
      value >= -9223372036854775808n &&
      value <= 9223372036854775807n
    ) {
      const decimal = value.toString(10);
      return { value: { id: decimal, raw: decimal }, valid: true };
    }
  }
  return { value: null, valid: false };
}

/** Table reference from a book reward-table hex id (converted to signed long). */
export function tableRefFromHexId(hexId: string): TableRef | null {
  const trimmed = hexId.trim();
  if (!/^[0-9a-fA-F]{16}$/.test(trimmed)) {
    return null;
  }
  let value = BigInt(`0x${trimmed}`);
  if (value >= 0x8000000000000000n) {
    value -= 0x10000000000000000n;
  }
  const decimal = value.toString(10);
  return { id: decimal, raw: decimal };
}

export function defaultItemTaskFields(profile: QuestBookProfile): ItemTaskFields {
  return {
    item: setItemId(null, "minecraft:stone", profile),
    count: "1",
    consumeItems: false,
    onlyFromCrafting: false,
    matchNbt: false,
    weakNbtMatch: false,
    matchComponents: null,
    taskScreenOnly: false,
  };
}

export function createTask(
  id: string,
  kind: BasicTaskKind,
  profile: QuestBookProfile,
): QuestTask {
  const task: QuestTask = {
    id,
    kind,
    optionalTask: null,
    item: kind === "item" ? defaultItemTaskFields(profile) : null,
    value: null,
    points: null,
    entity: null,
    dimension: null,
    stat: null,
    advancement: null,
    criterion: null,
    biome: null,
    structure: null,
    stage: null,
    raw: { entries: [] },
  };
  switch (kind) {
    case "xp":
      task.value = "1";
      task.points = false;
      break;
    case "kill":
      task.entity = "minecraft:zombie";
      task.value = "100";
      break;
    case "dimension":
      task.dimension = "minecraft:overworld";
      break;
    case "stat":
      task.stat = "minecraft:jump";
      task.value = "1";
      break;
    case "advancement":
      task.advancement = "minecraft:story/root";
      task.criterion = "";
      break;
    case "biome":
      task.biome = "minecraft:plains";
      break;
    case "structure":
      task.structure = "minecraft:mineshaft";
      break;
    case "gamestage":
      task.stage = "";
      break;
  }
  return task;
}

export function createReward(
  id: string,
  kind: BasicRewardKind,
  profile: QuestBookProfile,
): QuestReward {
  const reward: QuestReward = {
    id,
    kind,
    item: kind === "item" ? setItemId(null, "minecraft:diamond", profile) : null,
    count: kind === "item" ? "1" : null,
    randomBonus: null,
    xp: kind === "xp" ? "10" : null,
    tableId: null,
    command: null,
    weight: null,
    teamReward: null,
    auto: null,
    excludeFromClaimAll: null,
    ignoreRewardBlocking: null,
    disableRewardScreenBlur: null,
    xpLevels: null,
    description: null,
    stage: null,
    stageRemove: null,
    advancement: null,
    criterion: null,
    raw: { entries: [] },
  };
  switch (kind) {
    case "xp_levels":
      reward.xpLevels = "1";
      break;
    case "toast":
      reward.description = "";
      break;
    case "gamestage":
      reward.stage = "";
      break;
    case "advancement":
      reward.advancement = "minecraft:story/root";
      reward.criterion = "";
      break;
  }
  return reward;
}

export function questRefFromId(id: string): QuestRef {
  const trimmed = id.trim();
  return {
    target: isValidHexId(trimmed) ? trimmed : null,
    raw: trimmed,
  };
}

/** Creates a chapter quest link pointing at `targetQuestId`; the ghost node
 * gets default coordinates (kept in raw like FTB stores x/y on links). */
export function createQuestLink(
  id: string,
  targetQuestId: string,
  x: number,
  y: number,
): QuestLink {
  return {
    id,
    linkedQuest: questRefFromId(targetQuestId),
    raw: {
      entries: [
        { field: { key: "x", value: { double: x } } },
        { field: { key: "y", value: { double: y } } },
      ],
    },
  };
}

/** Creates a chapter image with neutral defaults; unknown image fields stay in raw.
 * `rotation: 0.0d` is written into raw explicitly (FTB always writes rotation on images). */
export function createChapterImage(id: string): ChapterImage {
  return {
    id,
    image: "",
    x: 0,
    y: 0,
    width: 1,
    height: 1,
    raw: {
      entries: [{ field: { key: "rotation", value: { double: 0 } } }],
    },
  };
}

export function addDependency(quest: Quest, dependencyId: string): Quest {
  if (!dependencyId || quest.id === dependencyId) {
    return quest;
  }
  const exists = quest.dependencies.some(
    (dependency) => (dependency.target ?? dependency.raw) === dependencyId,
  );
  if (exists) {
    return quest;
  }
  return {
    ...quest,
    dependencies: [...quest.dependencies, questRefFromId(dependencyId)],
  };
}

function deepClone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

function cloneLangList(list: LangRawList): LangRawList {
  return deepClone(list);
}

function duplicateModernTranslations(book: QuestBook, copy: Quest): QuestBook {
  if (book.profile !== "modern") {
    return book;
  }
  const fields = [
    ["title", "title"],
    ["subtitle", "quest_subtitle"],
    ["description", "quest_desc"],
  ] as const;
  let translations = book.translations;
  let changed = false;
  for (const [field, suffix] of fields) {
    const text = copy[field];
    if (!text || !("langKey" in text)) {
      continue;
    }
    const oldKey = text.langKey;
    const newKey = `quest.${copy.id}.${suffix}`;
    copy[field] = { langKey: newKey };
    translations = translations.map((file) => {
      let entryChanged = false;
      const entries: LangEntry[] = [];
      for (const entry of file.entries) {
        entries.push(entry);
        if ("field" in entry && entry.field.key === oldKey) {
          const clonedValue = deepClone<LangValue>(entry.field.value);
          entries.push({
            field: { key: newKey, value: clonedValue },
          });
          entryChanged = true;
        }
      }
      let rawLists = file.rawLists;
      if (rawLists) {
        const clonedRaw: LangRawList[] = [];
        for (const list of rawLists) {
          clonedRaw.push(list);
          if (list.key === oldKey) {
            const cloned = cloneLangList(list);
            cloned.key = newKey;
            clonedRaw.push(cloned);
            entryChanged = true;
          }
        }
        rawLists = clonedRaw;
      }
      if (!entryChanged) {
        return file;
      }
      changed = true;
      const updated: LangFile = {
        ...file,
        entries,
      };
      if (rawLists) {
        updated.rawLists = rawLists;
      }
      return updated;
    });
  }
  if (!changed) {
    return book;
  }
  return { ...book, translations };
}

function questLangKeys(questId: string): string[] {
  return [
    `quest.${questId}.title`,
    `quest.${questId}.quest_subtitle`,
    `quest.${questId}.quest_desc`,
  ];
}

function hasQuestLangKeys(book: QuestBook, questId: string): boolean {
  const keys = questLangKeys(questId);
  return book.translations.some((file) => {
    const hasField = file.entries.some(
      (entry) => "field" in entry && keys.includes(entry.field.key),
    );
    const hasRaw = (file.rawLists ?? []).some((list) => keys.includes(list.key));
    return hasField || hasRaw;
  });
}

export function duplicateQuest(
  book: QuestBook,
  quest: Quest,
  used: Set<string>,
): { book: QuestBook; quest: Quest } {
  const copy = JSON.parse(JSON.stringify(quest)) as Quest;
  const seed = `quest-duplicate:${quest.id}`;
  let newQuestId = generateHexId(used, seed);
  while (hasQuestLangKeys(book, newQuestId)) {
    newQuestId = generateHexId(used, seed);
  }
  copy.id = newQuestId;
  copy.x = quest.x + 1;
  copy.y = quest.y + 1;
  copy.tasks = copy.tasks.map((task) => ({
    ...task,
    id: generateHexId(used, `task-duplicate:${task.id}`),
  }));
  copy.rewards = copy.rewards.map((reward) => ({
    ...reward,
    id: generateHexId(used, `reward-duplicate:${reward.id}`),
  }));
  // Raw nodes stay attached; typed fields (id/title/etc.) are written over them.
  const nextBook = duplicateModernTranslations(book, copy);
  return { book: nextBook, quest: copy };
}

export function isUnknownTaskKind(kind: QuestTaskKind): boolean {
  return typeof kind === "object";
}

export function isUnknownRewardKind(kind: QuestRewardKind): boolean {
  return typeof kind === "object";
}
