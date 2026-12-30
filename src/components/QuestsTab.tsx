import { useCallback, useEffect, useMemo, useReducer, useRef, useState } from "react";
import {
  Background,
  BackgroundVariant,
  Controls,
  Handle,
  MarkerType,
  MiniMap,
  Position,
  ReactFlow,
  applyNodeChanges,
  type Connection,
  type Edge,
  type Node,
  type NodeProps,
  type NodeTypes,
  type ReactFlowInstance,
} from "@xyflow/react";

import {
  listQuestBackups,
  loadQuestBook,
  pickPackDirectory,
  previewQuestBookSave,
  restoreQuestBackup,
  saveQuestBook,
  validateQuestBook,
} from "../lib/ipc";
import { plural } from "../lib/format";
import {
  BASIC_REWARD_KINDS,
  BASIC_TASK_KINDS,
  addDependency,
  chapterDisplayTitle,
  chapterFilenameFor,
  collectInlineLangKeys,
  collectUsedIds,
  createChapter,
  createChapterGroup,
  createChapterImage,
  createQuest,
  createQuestLink,
  createReward,
  createTask,
  defaultItemTaskFields,
  duplicateQuest,
  generateHexId,
  groupKeyOf,
  groupRefFromId,
  inlineText,
  isQuestEditorDirty,
  isTableRewardKind,
  isUnknownRewardKind,
  isUnknownTaskKind,
  itemIdOf,
  moveQuest,
  nextChapterOrderIndex,
  parseTableIdInput,
  questDisplayTitle,
  questEditorReducer,
  questRefFromId,
  initialQuestEditorState,
  removeChapter,
  removeChapterGroup,
  setItemId,
  tableRefFromHexId,
  textDisplay,
  updateChapter,
  updateQuest,
  updateReward,
  updateTask,
  type BasicRewardKind,
  type BasicTaskKind,
} from "../lib/questEditor";
import type {
  Chapter,
  ChapterImage,
  LangFile,
  LangValue,
  LoadedQuestBook,
  Quest,
  QuestBackupInfo,
  QuestBook,
  QuestIssue,
  QuestLink,
  QuestReward,
  QuestRewardKind,
  QuestSavePreview,
  QuestSeverity,
  QuestTask,
  QuestTaskKind,
  RawCompound,
  RawTag,
  TableRef,
  UnsupportedBookReason,
} from "../lib/types";

const CELL = 160;

const TASK_KIND_LABELS: Record<string, string> = {
  item: "Предмет",
  custom: "Другое",
  xp: "Опыт",
  dimension: "Измерение",
  stat: "Статистика",
  kill: "Убийство",
  location: "Локация",
  checkmark: "Отметка",
  advancement: "Достижение",
  observation: "Наблюдение",
  biome: "Биом",
  structure: "Структура",
  gamestage: "Стадия игры",
  fluid: "Жидкость",
  interaction: "Взаимодействие",
  forge_energy: "Энергия Forge/NeoForge",
  tech_reborn_energy: "Энергия Tech Reborn",
};

const REWARD_KIND_LABELS: Record<string, string> = {
  item: "Предмет",
  choice: "Выбор",
  all_table: "Вся таблица",
  random: "Случайная награда",
  loot: "Лут",
  command: "Команда",
  custom: "Другое",
  xp: "Опыт",
  xp_levels: "Уровни опыта",
  advancement: "Достижение",
  toast: "Уведомление",
  gamestage: "Стадия игры",
  currency: "Валюта",
};

function taskKindLabel(kind: QuestTaskKind): string {
  if (typeof kind === "object") {
    return `Неизвестный тип (${kind.unknown})`;
  }
  return TASK_KIND_LABELS[kind] ?? kind;
}

function rewardKindLabel(kind: QuestRewardKind): string {
  if (typeof kind === "object") {
    return `Неизвестный тип (${kind.unknown})`;
  }
  return REWARD_KIND_LABELS[kind] ?? kind;
}

function describeError(caught: unknown): string {
  if (typeof caught === "string") {
    return caught;
  }
  if (caught instanceof Error) {
    return caught.message;
  }
  return String(caught);
}

function unsupportedMessage(reason: UnsupportedBookReason | null): string {
  if (!reason) {
    return "";
  }
  return "layout" in reason ? reason.layout : reason.version;
}

function rawNumber(raw: RawCompound, key: string): number | null {
  const value = raw.entries.find(
    (entry): entry is Extract<RawCompound["entries"][number], { field: { key: string } }> =>
      "field" in entry && entry.field.key === key,
  )?.field.value;
  if (!value) {
    return null;
  }
  return rawTagNumber(value);
}

function rawTagNumber(value: RawTag): number | null {
  if (value === "end") {
    return null;
  }
  if ("double" in value) return value.double;
  if ("float" in value) return value.float;
  if ("int" in value) return value.int;
  if ("short" in value) return value.short;
  if ("byte" in value) return value.byte;
  if ("long" in value) {
    const parsed = Number(value.long);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

const clamp = (value: number, min: number, max: number) =>
  Math.min(max, Math.max(min, value));

// ---------------------------------------------------------------------------
// Canvas node view
// ---------------------------------------------------------------------------

interface QuestNodeData extends Record<string, unknown> {
  title: string;
  subtitle: string;
  severity: QuestSeverity | null;
  focused: boolean;
  isLink: boolean;
}

type QuestFlowNode = Node<QuestNodeData, "questNode">;

const nodeTypes: NodeTypes = {
  questNode: QuestNodeView,
};

function QuestNodeView({ data, selected }: NodeProps<QuestFlowNode>) {
  const classes = [
    "quest-node",
    selected ? "selected" : "",
    data.isLink ? "quest-node-link" : "",
    data.severity ? `issue-${data.severity}` : "",
    data.focused ? "focused" : "",
  ]
    .filter(Boolean)
    .join(" ");
  return (
    <div className={classes}>
      <Handle type="source" id="out" position={Position.Left} className="quest-handle" />
      <div className="quest-node-title">{data.title}</div>
      <div className="quest-node-sub">{data.subtitle}</div>
      <Handle type="target" id="in" position={Position.Right} className="quest-handle" />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Small commit-on-blur inputs
// ---------------------------------------------------------------------------

interface CommitInputProps {
  value: string;
  onCommit: (value: string) => void;
  placeholder?: string;
}

function CommitInput({ value, onCommit, placeholder }: CommitInputProps) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  return (
    <input
      type="text"
      value={draft}
      placeholder={placeholder}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={() => {
        if (draft !== value) {
          onCommit(draft);
        }
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter") {
          event.currentTarget.blur();
        } else if (event.key === "Escape") {
          setDraft(value);
          event.currentTarget.blur();
        }
      }}
    />
  );
}

const INTEGER_PATTERN = /^\d+$/;

interface CommitIntegerInputProps {
  value: string;
  onCommit: (value: string | null) => void;
  placeholder?: string;
}

function CommitIntegerInput({ value, onCommit, placeholder }: CommitIntegerInputProps) {
  const [draft, setDraft] = useState(value);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setDraft(value);
    setError(null);
  }, [value]);
  return (
    <>
      <input
        type="text"
        inputMode="numeric"
        value={draft}
        placeholder={placeholder}
        onChange={(event) => {
          setDraft(event.target.value);
          if (error) {
            setError(null);
          }
        }}
        onBlur={() => {
          if (draft === value) {
            return;
          }
          const trimmed = draft.trim();
          if (trimmed.length === 0) {
            setError(null);
            onCommit(null);
          } else if (!INTEGER_PATTERN.test(trimmed)) {
            setError("Введите целое неотрицательное число");
          } else {
            setError(null);
            onCommit(trimmed);
          }
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.currentTarget.blur();
          } else if (event.key === "Escape") {
            setDraft(value);
            setError(null);
            event.currentTarget.blur();
          }
        }}
      />
      {error && <span className="error-text">{error}</span>}
    </>
  );
}

interface CommitTextareaProps {
  value: string;
  onCommit: (value: string) => void;
  rows?: number;
}

function CommitTextarea({ value, onCommit, rows = 3 }: CommitTextareaProps) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  return (
    <textarea
      rows={rows}
      value={draft}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={() => {
        if (draft !== value) {
          onCommit(draft);
        }
      }}
    />
  );
}

interface CommitNumberInputProps {
  value: number;
  onCommit: (value: number) => void;
  step?: number;
}

function CommitNumberInput({ value, onCommit, step = 1 }: CommitNumberInputProps) {
  const [draft, setDraft] = useState(String(value));
  useEffect(() => setDraft(String(value)), [value]);
  return (
    <input
      type="number"
      step={step}
      value={draft}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={() => {
        const parsed = Number(draft);
        if (Number.isFinite(parsed) && parsed !== value) {
          onCommit(parsed);
        } else if (!Number.isFinite(parsed)) {
          setDraft(String(value));
        }
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter") {
          event.currentTarget.blur();
        }
      }}
    />
  );
}

interface CommitOptionalNumberInputProps {
  value: number | null;
  onCommit: (value: number | null) => void;
  placeholder?: string;
  positiveOnly?: boolean;
}

function CommitOptionalNumberInput({
  value,
  onCommit,
  placeholder,
  positiveOnly = false,
}: CommitOptionalNumberInputProps) {
  const propValue = value !== null ? String(value) : "";
  const [draft, setDraft] = useState(propValue);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setDraft(propValue);
    setError(null);
  }, [propValue]);
  return (
    <>
      <input
        type="text"
        inputMode="decimal"
        value={draft}
        placeholder={placeholder}
        onChange={(event) => {
          setDraft(event.target.value);
          if (error) {
            setError(null);
          }
        }}
        onBlur={() => {
          if (draft === propValue) {
            return;
          }
          const trimmed = draft.trim();
          if (trimmed.length === 0) {
            setError(null);
            onCommit(null);
            return;
          }
          const parsed = Number(trimmed);
          if (Number.isFinite(parsed) && (!positiveOnly || parsed > 0)) {
            setError(null);
            onCommit(parsed);
          } else {
            setError(
              positiveOnly ? "Введите положительное число" : "Введите число",
            );
          }
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.currentTarget.blur();
          } else if (event.key === "Escape") {
            setDraft(propValue);
            setError(null);
            event.currentTarget.blur();
          }
        }}
      />
      {error && <span className="error-text">{error}</span>}
    </>
  );
}

interface CommitTableRefInputProps {
  value: TableRef | null;
  onCommit: (value: TableRef | null) => void;
}

function CommitTableRefInput({ value, onCommit }: CommitTableRefInputProps) {
  const propValue = value ? (value.id ?? value.raw) : "";
  const [draft, setDraft] = useState(propValue);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setDraft(propValue);
    setError(null);
  }, [propValue]);
  return (
    <>
      <input
        type="text"
        className="mono"
        value={draft}
        placeholder="5764607523034234881 или 0x5000000000000001"
        onChange={(event) => {
          setDraft(event.target.value);
          if (error) {
            setError(null);
          }
        }}
        onBlur={() => {
          if (draft === propValue) {
            return;
          }
          const parsed = parseTableIdInput(draft);
          if (!parsed.valid) {
            setError("Введите десятичный long или hex (0x… или 16 цифр с a–f)");
            return;
          }
          setError(null);
          onCommit(parsed.value);
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.currentTarget.blur();
          } else if (event.key === "Escape") {
            setDraft(propValue);
            setError(null);
            event.currentTarget.blur();
          }
        }}
      />
      {error && <span className="error-text">{error}</span>}
    </>
  );
}

interface TableRefEditorProps {
  book: QuestBook;
  value: TableRef | null;
  onCommit: (value: TableRef | null) => void;
}

function TableRefEditor({ book, value, onCommit }: TableRefEditorProps) {
  const entries = book.rewardTables
    .map((table) => ({ table, ref: tableRefFromHexId(table.id) }))
    .filter(
      (item): item is { table: QuestBook["rewardTables"][number]; ref: TableRef } =>
        item.ref !== null,
    );
  const currentId = value?.id ?? null;
  const matched = entries.find((item) => item.ref.id === currentId);
  const selectValue = matched
    ? (matched.ref.id ?? matched.ref.raw)
    : (currentId ?? "");
  return (
    <>
      <label className="quest-field">
        Таблица наград
        <select
          value={selectValue}
          onChange={(event) => {
            const next = event.target.value;
            if (!next) {
              onCommit(null);
              return;
            }
            const found = entries.find((item) => item.ref.id === next);
            onCommit(found ? found.ref : { id: next, raw: next });
          }}
        >
          <option value="">— не выбрана —</option>
          {currentId !== null && !matched && (
            <option value={currentId}>id {currentId} (нет в книге)</option>
          )}
          {entries.map(({ table, ref }) => (
            <option key={table.id} value={ref.id ?? ref.raw}>
              {table.filename} · {table.id}
            </option>
          ))}
        </select>
      </label>
      <label className="quest-field">
        ID таблицы вручную
        <CommitTableRefInput value={value} onCommit={onCommit} />
      </label>
    </>
  );
}

// ---------------------------------------------------------------------------
// Inspector
// ---------------------------------------------------------------------------

interface InspectorProps {
  book: QuestBook;
  chapter: Chapter;
  quest: Quest;
  readOnly: boolean;
  onChange: (nextBook: QuestBook) => void;
  onMoveQuest: (questId: string, targetChapterId: string) => void;
}

function Inspector({
  book,
  chapter,
  quest,
  readOnly,
  onChange,
  onMoveQuest,
}: InspectorProps) {
  const [taskKind, setTaskKind] = useState<BasicTaskKind>("item");
  const [rewardKind, setRewardKind] = useState<BasicRewardKind>("item");
  const [depQuery, setDepQuery] = useState("");
  const [depChoice, setDepChoice] = useState("");
  const [moveTargetId, setMoveTargetId] = useState("");
  const moveTargets = book.chapters.filter((item) => item.id !== chapter.id);
  const selectedMoveTarget = moveTargets.some((item) => item.id === moveTargetId)
    ? moveTargetId
    : (moveTargets[0]?.id ?? "");

  const update = (updater: (current: Quest) => Quest) =>
    onChange(updateQuest(book, chapter.id, quest.id, updater));

  const questsById = useMemo(() => {
    const map = new Map<string, Quest>();
    for (const chapterItem of book.chapters) {
      for (const item of chapterItem.quests) {
        map.set(item.id, item);
      }
    }
    return map;
  }, [book]);

  const dependencyChoices = useMemo(() => {
    const needle = depQuery.trim().toLowerCase();
    return [...questsById.values()]
      .filter((item) => item.id !== quest.id)
      .map((item) => ({
        quest: item,
        title: questDisplayTitle(book, item),
      }))
      .filter(
        (item) =>
          needle.length === 0 ||
          item.title.toLowerCase().includes(needle) ||
          item.quest.id.toLowerCase().includes(needle),
      )
      .sort((a, b) => a.title.localeCompare(b.title, "ru"))
      .slice(0, 80);
  }, [questsById, quest.id, depQuery, book]);

  const flags: Array<{ key: keyof Quest; label: string }> = [
    { key: "optional", label: "Необязательный" },
    { key: "invisible", label: "Скрытый" },
    { key: "canRepeat", label: "Повторяемый" },
    { key: "ignoreRewardBlocking", label: "Игнорировать блокировку наград" },
    { key: "hideDependencyLines", label: "Скрыть линии зависимостей" },
    { key: "hideDependentLines", label: "Скрыть линии зависимых" },
    { key: "hideUntilDepsVisible", label: "Скрыт до видимости зависимостей" },
    { key: "hideUntilDepsComplete", label: "Скрыт до выполнения зависимостей" },
    { key: "hideTextUntilComplete", label: "Скрыть текст до выполнения" },
    { key: "hideDetailsUntilStartable", label: "Скрыть детали до старта" },
    { key: "requireSequentialTasks", label: "Последовательные задачи" },
    { key: "hideLockIcon", label: "Скрыть значок замка" },
    { key: "disableRecipeMod", label: "Отключить показ рецептов" },
  ];

  function toggleFlag(key: keyof Quest, checked: boolean) {
    update((current) => ({ ...current, [key]: checked ? true : null }));
  }

  function handleAddTask() {
    const used = collectUsedIds(book);
    const id = generateHexId(used, `task-new:${quest.id}:${Date.now()}:${Math.random()}`);
    const task = createTask(id, taskKind, book.profile);
    update((current) => ({ ...current, tasks: [...current.tasks, task] }));
  }

  function handleRemoveTask(taskId: string) {
    update((current) => ({
      ...current,
      tasks: current.tasks.filter((task) => task.id !== taskId),
    }));
  }

  function handleAddReward() {
    const used = collectUsedIds(book);
    const id = generateHexId(used, `reward-new:${quest.id}:${Date.now()}:${Math.random()}`);
    const reward = createReward(id, rewardKind, book.profile);
    const withTable =
      isTableRewardKind(reward.kind) && book.rewardTables.length > 0
        ? {
            ...reward,
            tableId: tableRefFromHexId(book.rewardTables[0].id),
          }
        : reward;
    update((current) => ({ ...current, rewards: [...current.rewards, withTable] }));
  }

  function handleRemoveReward(rewardId: string) {
    update((current) => ({
      ...current,
      rewards: current.rewards.filter((reward) => reward.id !== rewardId),
    }));
  }

  function handleAddDependency() {
    if (!depChoice) {
      return;
    }
    update((current) => addDependency(current, depChoice));
    setDepChoice("");
    setDepQuery("");
  }

  function handleRemoveDependency(index: number) {
    update((current) => ({
      ...current,
      dependencies: current.dependencies.filter((_, depIndex) => depIndex !== index),
    }));
  }

  const titleValue = textDisplay(quest.title, book);
  const subtitleValue = textDisplay(quest.subtitle, book);
  const descriptionValue = textDisplay(quest.description, book);

  return (
    <aside className="quest-inspector">
      <div className="quest-inspector-header">
        <div>
          <h3>{questDisplayTitle(book, quest)}</h3>
          <div className="mono muted">{quest.id}</div>
        </div>
        <span className="chip">Квест</span>
      </div>
      <fieldset className="quest-inspector-body" disabled={readOnly}>
        <section className="quest-section">
          <h4>Основное</h4>
          <label className="quest-field">
            Заголовок
            <CommitInput
              value={titleValue}
              onCommit={(value) => update((current) => ({ ...current, title: inlineText(value, false) }))}
            />
          </label>
          <label className="quest-field">
            Подзаголовок
            <CommitInput
              value={subtitleValue}
              onCommit={(value) => update((current) => ({ ...current, subtitle: inlineText(value, false) }))}
            />
          </label>
          <label className="quest-field">
            Описание
            <CommitTextarea
              value={descriptionValue}
              onCommit={(value) => update((current) => ({ ...current, description: inlineText(value, true) }))}
            />
          </label>
          <label className="quest-field">
            Иконка (ID предмета)
            <CommitInput
              value={itemIdOf(quest.icon)}
              placeholder="minecraft:book"
              onCommit={(value) =>
                update((current) => ({
                  ...current,
                  icon: setItemId(current.icon, value, book.profile),
                }))
              }
            />
          </label>
        </section>

        {moveTargets.length > 0 && (
          <section className="quest-section">
            <h4>Перемещение в другую главу</h4>
            <label className="quest-field">
              Целевая глава
              <select
                value={selectedMoveTarget}
                onChange={(event) => setMoveTargetId(event.target.value)}
              >
                {moveTargets.map((item) => (
                  <option key={item.id} value={item.id}>
                    {chapterDisplayTitle(book, item)}
                  </option>
                ))}
              </select>
            </label>
            <div className="quest-add-row">
              <button
                type="button"
                className="btn"
                disabled={!selectedMoveTarget}
                onClick={() => onMoveQuest(quest.id, selectedMoveTarget)}
              >
                Переместить в главу
              </button>
            </div>
          </section>
        )}

        <section className="quest-section">
          <h4>Координаты и размер</h4>
          <div className="quest-field-row">
            <label className="quest-field">
              X
              <CommitNumberInput
                value={quest.x}
                step={0.5}
                onCommit={(value) => update((current) => ({ ...current, x: value }))}
              />
            </label>
            <label className="quest-field">
              Y
              <CommitNumberInput
                value={quest.y}
                step={0.5}
                onCommit={(value) => update((current) => ({ ...current, y: value }))}
              />
            </label>
          </div>
          <div className="quest-field-row">
            <label className="quest-field">
              Размер
              <CommitNumberInput
                value={quest.size ?? 1}
                step={0.25}
                onCommit={(value) => update((current) => ({ ...current, size: value }))}
              />
            </label>
            <label className="quest-field">
              Форма
              <CommitInput
                value={quest.shape ?? ""}
                placeholder="square"
                onCommit={(value) =>
                  update((current) => ({ ...current, shape: value.trim() ? value : null }))
                }
              />
            </label>
          </div>
        </section>

        <section className="quest-section">
          <h4>Флаги</h4>
          <div className="quest-flags">
            {flags.map((flag) => (
              <label className="quest-flag" key={String(flag.key)}>
                <input
                  type="checkbox"
                  checked={Boolean(quest[flag.key])}
                  onChange={(event) => toggleFlag(flag.key, event.target.checked)}
                />
                {flag.label}
              </label>
            ))}
          </div>
        </section>

        <section className="quest-section">
          <h4>Задачи ({quest.tasks.length})</h4>
          {quest.tasks.map((task) => (
            <TaskEditor
              key={task.id}
              book={book}
              task={task}
              onUpdate={(updater) => update((current) => updateTask(current, task.id, updater))}
              onRemove={() => handleRemoveTask(task.id)}
            />
          ))}
          <div className="quest-add-row">
            <select
              className="select-input"
              value={taskKind}
              onChange={(event) => setTaskKind(event.target.value as BasicTaskKind)}
            >
              {BASIC_TASK_KINDS.map((kind) => (
                <option key={kind} value={kind}>
                  {TASK_KIND_LABELS[kind] ?? kind}
                </option>
              ))}
            </select>
            <button type="button" className="btn" onClick={handleAddTask}>
              Добавить задачу
            </button>
          </div>
        </section>

        <section className="quest-section">
          <h4>Награды ({quest.rewards.length})</h4>
          {quest.rewards.map((reward) => (
            <RewardEditor
              key={reward.id}
              book={book}
              reward={reward}
              onUpdate={(updater) => update((current) => updateReward(current, reward.id, updater))}
              onRemove={() => handleRemoveReward(reward.id)}
            />
          ))}
          <div className="quest-add-row">
            <select
              className="select-input"
              value={rewardKind}
              onChange={(event) => setRewardKind(event.target.value as BasicRewardKind)}
            >
              {BASIC_REWARD_KINDS.map((kind) => (
                <option key={kind} value={kind}>
                  {REWARD_KIND_LABELS[kind] ?? kind}
                </option>
              ))}
            </select>
            <button type="button" className="btn" onClick={handleAddReward}>
              Добавить награду
            </button>
          </div>
        </section>

        <section className="quest-section">
          <h4>Зависимости ({quest.dependencies.length})</h4>
          {quest.dependencies.length === 0 ? (
            <div className="muted">Зависимостей нет.</div>
          ) : (
            quest.dependencies.map((dependency, index) => {
              const target = dependency.target ? questsById.get(dependency.target) : undefined;
              const label = target
                ? questDisplayTitle(book, target)
                : dependency.raw || "неизвестный квест";
              return (
                <div className="quest-dependency-row" key={`${dependency.raw}:${index}`}>
                  <span className="wrap">
                    {label}
                    {dependency.target && (
                      <span className="mono muted"> · {dependency.target}</span>
                    )}
                  </span>
                  <button
                    type="button"
                    className="icon-button"
                    onClick={() => handleRemoveDependency(index)}
                    aria-label="Удалить зависимость"
                  >
                    ×
                  </button>
                </div>
              );
            })
          )}
          <label className="quest-field">
            Поиск квеста
            <input
              type="search"
              value={depQuery}
              placeholder="Название или hex-ID…"
              onChange={(event) => setDepQuery(event.target.value)}
            />
          </label>
          <div className="quest-add-row">
            <select
              className="select-input"
              value={depChoice}
              onChange={(event) => setDepChoice(event.target.value)}
            >
              <option value="">Выберите квест</option>
              {dependencyChoices.map((item) => (
                <option key={item.quest.id} value={item.quest.id}>
                  {item.title} · {item.quest.id}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="btn"
              onClick={handleAddDependency}
              disabled={!depChoice}
            >
              Добавить
            </button>
          </div>
        </section>
      </fieldset>
    </aside>
  );
}

interface ChapterInspectorProps {
  book: QuestBook;
  chapter: Chapter;
  readOnly: boolean;
  onChange: (nextBook: QuestBook) => void;
}

function ChapterInspector({
  book,
  chapter,
  readOnly,
  onChange,
}: ChapterInspectorProps) {
  const update = (updater: (current: Chapter) => Chapter) =>
    onChange(updateChapter(book, chapter.id, updater));
  const [linkQuery, setLinkQuery] = useState("");
  const [linkTarget, setLinkTarget] = useState("");
  const allQuests = useMemo(() => {
    const items: Array<{ id: string; title: string; chapter: string }> = [];
    for (const item of book.chapters) {
      const chapterTitle = chapterDisplayTitle(book, item);
      for (const quest of item.quests) {
        items.push({
          id: quest.id,
          title: questDisplayTitle(book, quest),
          chapter: chapterTitle,
        });
      }
    }
    return items;
  }, [book]);
  const knownQuestIds = useMemo(
    () => new Set(allQuests.map((item) => item.id.toUpperCase())),
    [allQuests],
  );
  const filteredQuests = useMemo(() => {
    const needle = linkQuery.trim().toLowerCase();
    return allQuests
      .filter(
        (item) =>
          needle.length === 0 ||
          item.title.toLowerCase().includes(needle) ||
          item.id.toLowerCase().includes(needle) ||
          item.chapter.toLowerCase().includes(needle),
      )
      .sort((a, b) => a.title.localeCompare(b.title, "ru"))
      .slice(0, 80);
  }, [allQuests, linkQuery]);
  const currentGroup = groupKeyOf(chapter.group);
  const groups: Array<{ id: string; title: string }> = [
    { id: "", title: "Без группы" },
    ...book.chapterGroups.map((group) => ({
      id: group.id.toUpperCase(),
      title: textDisplay(group.title, book, group.id),
    })),
  ];
  if (currentGroup && !groups.some((group) => group.id === currentGroup)) {
    groups.push({ id: currentGroup, title: `${currentGroup} (нет в книге)` });
  }

  function handleAddQuestLink() {
    if (!linkTarget) {
      return;
    }
    const used = collectUsedIds(book);
    const id = generateHexId(
      used,
      `quest-link-new:${chapter.id}:${Date.now()}:${Math.random()}`,
    );
    const maxX = chapter.questLinks.length
      ? Math.max(
          ...chapter.questLinks.map((link) => rawNumber(link.raw, "x") ?? 0),
        )
      : -1;
    const link = createQuestLink(id, linkTarget, maxX + 1, 0);
    update((current) => ({
      ...current,
      questLinks: [...current.questLinks, link],
    }));
    setLinkTarget("");
  }

  function updateLink(index: number, updater: (link: QuestLink) => QuestLink) {
    update((current) => ({
      ...current,
      questLinks: current.questLinks.map((link, itemIndex) =>
        itemIndex === index ? updater(link) : link,
      ),
    }));
  }

  function removeLink(index: number) {
    update((current) => ({
      ...current,
      questLinks: current.questLinks.filter(
        (_, itemIndex) => itemIndex !== index,
      ),
    }));
  }

  function handleAddImage() {
    const used = collectUsedIds(book);
    const id = generateHexId(
      used,
      `image-new:${chapter.id}:${Date.now()}:${Math.random()}`,
    );
    const image = createChapterImage(id);
    update((current) => ({ ...current, images: [...current.images, image] }));
  }

  function updateImage(
    index: number,
    updater: (image: ChapterImage) => ChapterImage,
  ) {
    update((current) => ({
      ...current,
      images: current.images.map((image, itemIndex) =>
        itemIndex === index ? updater(image) : image,
      ),
    }));
  }

  function removeImage(index: number) {
    update((current) => ({
      ...current,
      images: current.images.filter((_, itemIndex) => itemIndex !== index),
    }));
  }

  return (
    <aside className="quest-inspector">
      <div className="quest-inspector-header">
        <div>
          <h3>{chapterDisplayTitle(book, chapter)}</h3>
          <div className="mono muted">{chapter.id}</div>
        </div>
        <span className="chip">Глава</span>
      </div>
      <fieldset className="quest-inspector-body" disabled={readOnly}>
        <section className="quest-section">
          <h4>Глава</h4>
          <label className="quest-field">
            Заголовок
            <CommitInput
              value={textDisplay(chapter.title, book)}
              onCommit={(value) =>
                update((current) => ({ ...current, title: inlineText(value, false) }))
              }
            />
          </label>
          <label className="quest-field">
            Подзаголовок
            <CommitTextarea
              rows={2}
              value={textDisplay(chapter.subtitle, book)}
              onCommit={(value) =>
                update((current) => ({ ...current, subtitle: inlineText(value, true) }))
              }
            />
          </label>
          <label className="quest-field">
            Группа
            <select
              value={currentGroup}
              onChange={(event) =>
                update((current) => ({
                  ...current,
                  group: groupRefFromId(event.target.value),
                }))
              }
            >
              {groups.map((group) => (
                <option key={group.id || "__default"} value={group.id}>
                  {group.title}
                </option>
              ))}
            </select>
          </label>
          <div className="quest-field-row">
            <label className="quest-field">
              Порядок
              <CommitNumberInput
                value={chapter.orderIndex}
                step={1}
                onCommit={(value) =>
                  update((current) => ({ ...current, orderIndex: Math.trunc(value) }))
                }
              />
            </label>
            <label className="quest-field">
              Файл
              <input
                type="text"
                className="mono"
                value={`${chapter.filename}.snbt`}
                readOnly
                disabled
              />
            </label>
          </div>
          <div className="quest-field-row">
            <label className="quest-field">
              Форма квестов по умолчанию
              <CommitInput
                value={chapter.defaultQuestShape ?? ""}
                placeholder="square"
                onCommit={(value) =>
                  update((current) => ({
                    ...current,
                    defaultQuestShape: value.trim() ? value.trim() : null,
                  }))
                }
              />
            </label>
            <label className="quest-field">
              Размер квестов по умолчанию
              <CommitOptionalNumberInput
                value={chapter.defaultQuestSize}
                placeholder="1.0"
                positiveOnly
                onCommit={(value) =>
                  update((current) => ({ ...current, defaultQuestSize: value }))
                }
              />
            </label>
          </div>
          <div className="muted quest-chapter-hint">
            Имя файла задаётся при создании главы; переименование файла главы пока не
            поддерживается.
          </div>
        </section>

        <section className="quest-section">
          <h4>Ссылки на квесты ({chapter.questLinks.length})</h4>
          {chapter.questLinks.length === 0 ? (
            <div className="muted">Ссылок на квесты нет.</div>
          ) : (
            chapter.questLinks.map((link, index) => {
              const targetId = link.linkedQuest.target;
              const valid =
                targetId !== null && knownQuestIds.has(targetId.toUpperCase());
              const currentValue = (
                targetId ?? link.linkedQuest.raw
              ).toUpperCase();
              const currentItem = allQuests.find(
                (item) => item.id.toUpperCase() === currentValue,
              );
              const currentInFiltered = filteredQuests.some(
                (item) => item.id.toUpperCase() === currentValue,
              );
              return (
                <div className="quest-link-card" key={link.id}>
                  <div className="quest-link-head">
                    <span className="mono">{link.id}</span>
                    {!valid && (
                      <span className="quest-broken-badge">битая ссылка</span>
                    )}
                    <button
                      type="button"
                      className="icon-button quest-icon-small"
                      title="Удалить ссылку"
                      aria-label={`Удалить ссылку ${link.id}`}
                      onClick={() => removeLink(index)}
                    >
                      ×
                    </button>
                  </div>
                  <label className="quest-field">
                    Целевой квест
                    <select
                      value={currentValue}
                      onChange={(event) =>
                        updateLink(index, (current) => ({
                          ...current,
                          linkedQuest: questRefFromId(event.target.value),
                        }))
                      }
                    >
                      {currentValue === "" && (
                        <option value="">— не выбрано —</option>
                      )}
                      {currentValue !== "" && !currentInFiltered && (
                        <option value={currentValue}>
                          {currentItem
                            ? `${currentItem.title} · ${currentItem.chapter} · ${currentItem.id}`
                            : `${link.linkedQuest.raw || currentValue} — нет в книге`}
                        </option>
                      )}
                      {filteredQuests.map((item) => (
                        <option key={item.id} value={item.id.toUpperCase()}>
                          {item.title} · {item.chapter} · {item.id}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
              );
            })
          )}
          <label className="quest-field">
            Поиск квеста
            <input
              type="search"
              value={linkQuery}
              placeholder="Название, глава или hex-ID…"
              onChange={(event) => setLinkQuery(event.target.value)}
            />
          </label>
          <div className="quest-add-row">
            <select
              className="select-input"
              value={linkTarget}
              onChange={(event) => setLinkTarget(event.target.value)}
            >
              <option value="">Выберите квест</option>
              {filteredQuests.map((item) => (
                <option key={item.id} value={item.id.toUpperCase()}>
                  {item.title} · {item.chapter} · {item.id}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="btn"
              disabled={!linkTarget}
              onClick={handleAddQuestLink}
            >
              Добавить ссылку
            </button>
          </div>
        </section>

        <section className="quest-section">
          <h4>Изображения ({chapter.images.length})</h4>
          {chapter.images.length === 0 ? (
            <div className="muted">Изображений нет.</div>
          ) : (
            chapter.images.map((image, index) => (
              <div
                className="quest-image-card"
                key={image.id ?? `image-${index}`}
              >
                <div className="quest-link-head">
                  <span className="mono">{image.id ?? "без id"}</span>
                  <button
                    type="button"
                    className="icon-button quest-icon-small"
                    title="Удалить изображение"
                    aria-label="Удалить изображение"
                    onClick={() => removeImage(index)}
                  >
                    ×
                  </button>
                </div>
                <label className="quest-field">
                  Изображение
                  <CommitInput
                    value={image.image ?? ""}
                    placeholder="minecraft:textures/block/stone.png"
                    onCommit={(value) =>
                      updateImage(index, (current) => ({
                        ...current,
                        image: value.trim().length > 0 ? value.trim() : null,
                      }))
                    }
                  />
                </label>
                <div className="quest-field-row">
                  <label className="quest-field">
                    X
                    <CommitOptionalNumberInput
                      value={image.x}
                      placeholder="0"
                      onCommit={(value) =>
                        updateImage(index, (current) => ({ ...current, x: value }))
                      }
                    />
                  </label>
                  <label className="quest-field">
                    Y
                    <CommitOptionalNumberInput
                      value={image.y}
                      placeholder="0"
                      onCommit={(value) =>
                        updateImage(index, (current) => ({ ...current, y: value }))
                      }
                    />
                  </label>
                </div>
                <div className="quest-field-row">
                  <label className="quest-field">
                    Ширина
                    <CommitOptionalNumberInput
                      value={image.width}
                      placeholder="1"
                      positiveOnly
                      onCommit={(value) =>
                        updateImage(index, (current) => ({
                          ...current,
                          width: value,
                        }))
                      }
                    />
                  </label>
                  <label className="quest-field">
                    Высота
                    <CommitOptionalNumberInput
                      value={image.height}
                      placeholder="1"
                      positiveOnly
                      onCommit={(value) =>
                        updateImage(index, (current) => ({
                          ...current,
                          height: value,
                        }))
                      }
                    />
                  </label>
                </div>
              </div>
            ))
          )}
          <div className="quest-add-row">
            <button type="button" className="btn" onClick={handleAddImage}>
              Добавить изображение
            </button>
          </div>
          <div className="muted quest-chapter-hint">
            Поворот и прочие поля изображения сохраняются в raw и здесь не редактируются.
          </div>
        </section>
      </fieldset>
    </aside>
  );
}

interface TaskEditorProps {
  book: QuestBook;
  task: QuestTask;
  onUpdate: (updater: (task: QuestTask) => QuestTask) => void;
  onRemove: () => void;
}

function TaskEditor({ book, task, onUpdate, onRemove }: TaskEditorProps) {
  const unknown = isUnknownTaskKind(task.kind);
  const fields = task.item ?? defaultItemTaskFields(book.profile);
  return (
    <div className="quest-item-card">
      <div className="quest-item-head">
        <span className="quest-item-kind">{taskKindLabel(task.kind)}</span>
        <span className="mono">{task.id}</span>
        <button
          type="button"
          className="icon-button"
          onClick={onRemove}
          disabled={unknown}
          aria-label="Удалить задачу"
        >
          ×
        </button>
      </div>
      {unknown ? (
        <pre className="quest-raw">{JSON.stringify(task.raw, null, 2)}</pre>
      ) : (
        <>
          {task.kind === "item" && (
            <div className="quest-field-row">
              <label className="quest-field">
                Предмет
                <CommitInput
                  value={itemIdOf(fields.item)}
                  placeholder="minecraft:stone"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      item: {
                        ...(current.item ?? defaultItemTaskFields(book.profile)),
                        item: setItemId(current.item?.item ?? null, value, book.profile),
                      },
                    }))
                  }
                />
              </label>
              <label className="quest-field">
                Количество
                <CommitIntegerInput
                  value={fields.count ?? ""}
                  placeholder="1"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      item: {
                        ...(current.item ?? defaultItemTaskFields(book.profile)),
                        count: value,
                      },
                    }))
                  }
                />
              </label>
            </div>
          )}
          {task.kind === "xp" && (
            <>
              <label className="quest-field">
                Значение опыта
                <CommitIntegerInput
                  value={task.value ?? ""}
                  placeholder="1"
                  onCommit={(value) =>
                    onUpdate((current) => ({ ...current, value }))
                  }
                />
              </label>
              <label className="quest-flag">
                <input
                  type="checkbox"
                  checked={Boolean(task.points)}
                  onChange={(event) =>
                    onUpdate((current) => ({
                      ...current,
                      points: event.target.checked,
                    }))
                  }
                />
                Начислять очки опыта (points)
              </label>
            </>
          )}
          {task.kind === "kill" && (
            <div className="quest-field-row">
              <label className="quest-field">
                Сущность
                <CommitInput
                  value={task.entity ?? ""}
                  placeholder="minecraft:zombie"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      entity: value.trim() ? value.trim() : null,
                    }))
                  }
                />
              </label>
              <label className="quest-field">
                Количество убийств
                <CommitIntegerInput
                  value={task.value ?? ""}
                  placeholder="100"
                  onCommit={(value) =>
                    onUpdate((current) => ({ ...current, value }))
                  }
                />
              </label>
            </div>
          )}
          {task.kind === "dimension" && (
            <label className="quest-field">
              Измерение
              <CommitInput
                value={task.dimension ?? ""}
                placeholder="minecraft:overworld"
                onCommit={(value) =>
                  onUpdate((current) => ({
                    ...current,
                    dimension: value.trim() ? value.trim() : null,
                  }))
                }
              />
            </label>
          )}
          {task.kind === "stat" && (
            <div className="quest-field-row">
              <label className="quest-field">
                Статистика
                <CommitInput
                  value={task.stat ?? ""}
                  placeholder="minecraft:jump"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      stat: value.trim() ? value.trim() : null,
                    }))
                  }
                />
              </label>
              <label className="quest-field">
                Значение
                <CommitIntegerInput
                  value={task.value ?? ""}
                  placeholder="1"
                  onCommit={(value) =>
                    onUpdate((current) => ({ ...current, value }))
                  }
                />
              </label>
            </div>
          )}
          {task.kind === "advancement" && (
            <div className="quest-field-row">
              <label className="quest-field">
                Достижение
                <CommitInput
                  value={task.advancement ?? ""}
                  placeholder="minecraft:story/root"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      advancement: value.trim() ? value.trim() : null,
                    }))
                  }
                />
              </label>
              <label className="quest-field">
                Критерий
                <CommitInput
                  value={task.criterion ?? ""}
                  placeholder="пусто — любой"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      criterion: value.trim() ? value.trim() : null,
                    }))
                  }
                />
              </label>
            </div>
          )}
          {task.kind === "biome" && (
            <label className="quest-field">
              Биом
              <CommitInput
                value={task.biome ?? ""}
                placeholder="minecraft:plains"
                onCommit={(value) =>
                  onUpdate((current) => ({
                    ...current,
                    biome: value.trim() ? value.trim() : null,
                  }))
                }
              />
            </label>
          )}
          {task.kind === "structure" && (
            <label className="quest-field">
              Структура
              <CommitInput
                value={task.structure ?? ""}
                placeholder="minecraft:mineshaft"
                onCommit={(value) =>
                  onUpdate((current) => ({
                    ...current,
                    structure: value.trim() ? value.trim() : null,
                  }))
                }
              />
            </label>
          )}
          {task.kind === "gamestage" && (
            <label className="quest-field">
              Стадия
              <CommitInput
                value={task.stage ?? ""}
                onCommit={(value) =>
                  onUpdate((current) => ({
                    ...current,
                    stage: value.trim() ? value : null,
                  }))
                }
              />
            </label>
          )}
          <label className="quest-flag">
            <input
              type="checkbox"
              checked={Boolean(task.optionalTask)}
              onChange={(event) =>
                onUpdate((current) => ({
                  ...current,
                  optionalTask: event.target.checked ? true : null,
                }))
              }
            />
            Необязательная задача
          </label>
          {task.kind === "item" && (
            <label className="quest-flag">
              <input
                type="checkbox"
                checked={Boolean(fields.consumeItems)}
                onChange={(event) =>
                  onUpdate((current) => ({
                    ...current,
                    item: {
                      ...(current.item ?? defaultItemTaskFields(book.profile)),
                      consumeItems: event.target.checked ? true : null,
                    },
                  }))
                }
              />
              Расходовать предметы
            </label>
          )}
        </>
      )}
    </div>
  );
}

interface RewardEditorProps {
  book: QuestBook;
  reward: QuestReward;
  onUpdate: (updater: (reward: QuestReward) => QuestReward) => void;
  onRemove: () => void;
}

function RewardEditor({ book, reward, onUpdate, onRemove }: RewardEditorProps) {
  const unknown = isUnknownRewardKind(reward.kind);
  return (
    <div className="quest-item-card">
      <div className="quest-item-head">
        <span className="quest-item-kind">{rewardKindLabel(reward.kind)}</span>
        <span className="mono">{reward.id}</span>
        <button
          type="button"
          className="icon-button"
          onClick={onRemove}
          disabled={unknown}
          aria-label="Удалить награду"
        >
          ×
        </button>
      </div>
      {unknown ? (
        <pre className="quest-raw">{JSON.stringify(reward.raw, null, 2)}</pre>
      ) : (
        <>
          {reward.kind === "item" && (
            <div className="quest-field-row">
              <label className="quest-field">
                Предмет
                <CommitInput
                  value={itemIdOf(reward.item)}
                  placeholder="minecraft:diamond"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      item: setItemId(current.item, value, book.profile),
                    }))
                  }
                />
              </label>
              <label className="quest-field">
                Количество
                <CommitIntegerInput
                  value={reward.count ?? ""}
                  placeholder="1"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      count: value,
                    }))
                  }
                />
              </label>
            </div>
          )}
          {reward.kind === "xp" && (
            <label className="quest-field">
              Опыт
              <CommitIntegerInput
                value={reward.xp ?? ""}
                placeholder="10"
                onCommit={(value) =>
                  onUpdate((current) => ({
                    ...current,
                    xp: value,
                  }))
                }
              />
            </label>
          )}
          {reward.kind === "command" && (
            <label className="quest-field">
              Команда
              <CommitInput
                value={reward.command ?? ""}
                placeholder="/give {p} minecraft:diamond 1"
                onCommit={(value) =>
                  onUpdate((current) => ({
                    ...current,
                    command: value.trim() ? value : null,
                  }))
                }
              />
            </label>
          )}
          {reward.kind === "xp_levels" && (
            <label className="quest-field">
              Уровни опыта
              <CommitIntegerInput
                value={reward.xpLevels ?? ""}
                placeholder="1"
                onCommit={(value) =>
                  onUpdate((current) => ({ ...current, xpLevels: value }))
                }
              />
            </label>
          )}
          {reward.kind === "toast" && (
            <label className="quest-field">
              Текст уведомления
              <CommitInput
                value={reward.description ?? ""}
                placeholder="Текст всплывающего уведомления"
                onCommit={(value) =>
                  onUpdate((current) => ({
                    ...current,
                    description: value.trim() ? value : null,
                  }))
                }
              />
            </label>
          )}
          {reward.kind === "gamestage" && (
            <>
              <label className="quest-field">
                Стадия
                <CommitInput
                  value={reward.stage ?? ""}
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      stage: value.trim() ? value : null,
                    }))
                  }
                />
              </label>
              <label className="quest-flag">
                <input
                  type="checkbox"
                  checked={Boolean(reward.stageRemove)}
                  onChange={(event) =>
                    onUpdate((current) => ({
                      ...current,
                      stageRemove: event.target.checked ? true : null,
                    }))
                  }
                />
                Удалить стадию
              </label>
            </>
          )}
          {reward.kind === "advancement" && (
            <div className="quest-field-row">
              <label className="quest-field">
                Достижение
                <CommitInput
                  value={reward.advancement ?? ""}
                  placeholder="minecraft:story/root"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      advancement: value.trim() ? value.trim() : null,
                    }))
                  }
                />
              </label>
              <label className="quest-field">
                Критерий
                <CommitInput
                  value={reward.criterion ?? ""}
                  placeholder="пусто — любой"
                  onCommit={(value) =>
                    onUpdate((current) => ({
                      ...current,
                      criterion: value.trim() ? value.trim() : null,
                    }))
                  }
                />
              </label>
            </div>
          )}
          {isTableRewardKind(reward.kind) && (
            <TableRefEditor
              book={book}
              value={reward.tableId}
              onCommit={(tableId) =>
                onUpdate((current) => ({ ...current, tableId }))
              }
            />
          )}
        </>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Main tab
// ---------------------------------------------------------------------------

interface QuestsTabProps {
  packPath: string;
  indexPath: string | null;
  onDirtyChange: (dirty: boolean) => void;
}

interface ChapterSearchHit {
  chapter: Chapter;
  title: string;
  matchingQuests: Quest[];
}

interface ChapterGroupView {
  id: string;
  title: string;
  chapters: ChapterSearchHit[];
}

interface TranslationsModalProps {
  book: QuestBook;
  readOnly: boolean;
  onChange: (nextBook: QuestBook) => void;
  onClose: () => void;
}

function TranslationsModal({
  book,
  readOnly,
  onChange,
  onClose,
}: TranslationsModalProps) {
  const locales = book.translations.map((file) => file.locale);
  const [localeChoice, setLocaleChoice] = useState(locales[0] ?? "");
  const [query, setQuery] = useState("");
  const [newKey, setNewKey] = useState("");
  const [newValue, setNewValue] = useState("");
  const [newKeyError, setNewKeyError] = useState<string | null>(null);
  const activeLocale = locales.includes(localeChoice)
    ? localeChoice
    : (locales[0] ?? "");
  const file =
    book.translations.find((item) => item.locale === activeLocale) ?? null;
  const inlineKeys = collectInlineLangKeys(book);
  const allFields = (file?.entries ?? []).flatMap((entry, index) =>
    "field" in entry ? [{ entry, index }] : [],
  );
  const needle = query.trim().toLowerCase();
  const visibleFields = allFields.filter(({ entry }) => {
    if (needle.length === 0) {
      return true;
    }
    const value = entry.field.value;
    const text = "string" in value ? value.string : value.list.join("\n");
    return (
      entry.field.key.toLowerCase().includes(needle) ||
      text.toLowerCase().includes(needle)
    );
  });

  function updateFile(updater: (current: LangFile) => LangFile) {
    if (!file) {
      return;
    }
    onChange({
      ...book,
      translations: book.translations.map((item) =>
        item.locale === activeLocale ? updater(item) : item,
      ),
    });
  }

  function updateValue(entryIndex: number, value: LangValue) {
    updateFile((current) => ({
      ...current,
      entries: current.entries.map((entry, index) =>
        index === entryIndex && "field" in entry
          ? { field: { key: entry.field.key, value } }
          : entry,
      ),
    }));
  }

  function handleAddKey() {
    if (!file || readOnly) {
      return;
    }
    const key = newKey.trim();
    if (key.length === 0) {
      setNewKeyError("Введите ключ");
      return;
    }
    const duplicate = file.entries.some(
      (entry) => "field" in entry && entry.field.key === key,
    );
    if (duplicate) {
      setNewKeyError("Ключ уже есть в этой локали");
      return;
    }
    setNewKeyError(null);
    updateFile((current) => ({
      ...current,
      entries: [
        ...current.entries,
        { field: { key, value: { string: newValue } } },
      ],
    }));
    setNewKey("");
    setNewValue("");
  }

  function handleDeleteKey(entryIndex: number, key: string) {
    if (!file || readOnly) {
      return;
    }
    const objectHint = inlineKeys.has(key)
      ? " Ключ используется объектом с inline-текстом и будет пересоздан при сохранении. Удалите inline-текст объекта или отмените."
      : /^(quest|chapter|chapter_group)\./.test(key)
        ? " Ключ относится к объекту книги — объект останется без перевода."
        : "";
    if (
      !window.confirm(
        `Удалить ключ «${key}» из локали ${activeLocale}?${objectHint}`,
      )
    ) {
      return;
    }
    updateFile((current) => {
      const updated: LangFile = {
        ...current,
        entries: current.entries.filter((_, index) => index !== entryIndex),
      };
      if (current.rawLists) {
        updated.rawLists = current.rawLists.filter((list) => list.key !== key);
      }
      return updated;
    });
  }

  return (
    <div className="modal-backdrop" role="presentation">
      <div
        className="modal-card quest-translations-modal"
        role="dialog"
        aria-modal="true"
      >
        <h3>Переводы</h3>
        {!file || locales.length === 0 ? (
          <p className="muted">В книге нет файлов локализации.</p>
        ) : (
          <>
            <div className="quest-lang-toolbar">
              <select
                className="select-input"
                aria-label="Локаль"
                value={activeLocale}
                onChange={(event) => {
                  setLocaleChoice(event.target.value);
                  setNewKeyError(null);
                }}
              >
                {book.translations.map((item) => (
                  <option key={item.locale} value={item.locale}>
                    {item.locale}
                  </option>
                ))}
              </select>
              <input
                className="search-input"
                type="search"
                placeholder="Поиск по ключу и значению…"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
              />
              <span className="graph-count">
                Ключей: {visibleFields.length} из {allFields.length}
              </span>
            </div>

            {allFields.length === 0 ? (
              <p className="muted">В этой локали нет ключей.</p>
            ) : visibleFields.length === 0 ? (
              <p className="muted">По запросу ничего не найдено.</p>
            ) : (
              <div className="quest-lang-list">
                {visibleFields.map(({ entry, index }) => {
                  const key = entry.field.key;
                  const value = entry.field.value;
                  const inlineOverridden = inlineKeys.has(key);
                  return (
                    <div className="quest-lang-row" key={`${activeLocale}:${index}`}>
                      <div className="quest-lang-head">
                        <span className="mono quest-lang-key">{key}</span>
                        {inlineOverridden && (
                          <span
                            className="quest-inline-badge"
                            title="Объект содержит inline-текст: при сохранении это значение перезапишет перевод, а удалённый ключ будет создан заново"
                          >
                            текст объекта перезапишет этот ключ при сохранении
                          </span>
                        )}
                        <button
                          type="button"
                          className="icon-button quest-icon-small"
                          title="Удалить ключ"
                          aria-label={`Удалить ключ ${key}`}
                          disabled={readOnly}
                          onClick={() => handleDeleteKey(index, key)}
                        >
                          ×
                        </button>
                      </div>
                      <fieldset className="quest-lang-editor" disabled={readOnly}>
                        {"string" in value ? (
                          <CommitInput
                            value={value.string}
                            onCommit={(next) =>
                              updateValue(index, { string: next })
                            }
                          />
                        ) : (
                          <CommitTextarea
                            rows={Math.min(6, Math.max(2, value.list.length))}
                            value={value.list.join("\n")}
                            onCommit={(next) =>
                              updateValue(index, { list: next.split("\n") })
                            }
                          />
                        )}
                      </fieldset>
                    </div>
                  );
                })}
              </div>
            )}

            <fieldset className="quest-lang-add" disabled={readOnly}>
              <strong>Новый ключ</strong>
              <div className="quest-lang-add-row">
                <label className="quest-field">
                  Ключ
                  <input
                    type="text"
                    className="mono"
                    value={newKey}
                    placeholder="например, quest.0000000000000001.title"
                    onChange={(event) => {
                      setNewKey(event.target.value);
                      if (newKeyError) {
                        setNewKeyError(null);
                      }
                    }}
                  />
                </label>
                <label className="quest-field">
                  Значение
                  <input
                    type="text"
                    value={newValue}
                    onChange={(event) => setNewValue(event.target.value)}
                  />
                </label>
                <button
                  type="button"
                  className="btn"
                  disabled={newKey.trim().length === 0}
                  onClick={handleAddKey}
                >
                  Добавить
                </button>
              </div>
              {newKeyError && <span className="error-text">{newKeyError}</span>}
              <div className="muted quest-chapter-hint">
                Произвольный ключ допустим; дубли в этой локали отклоняются.
                Значения-списки редактируются построчно.
              </div>
            </fieldset>
          </>
        )}
        <div className="modal-actions">
          <button type="button" className="btn" onClick={onClose}>
            Закрыть
          </button>
        </div>
      </div>
    </div>
  );
}

export function QuestsTab({ packPath, indexPath, onDirtyChange }: QuestsTabProps) {
  const [loaded, setLoaded] = useState<LoadedQuestBook | null>(null);
  const [bookPath, setBookPath] = useState(packPath);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [editor, dispatch] = useReducer(questEditorReducer, initialQuestEditorState);
  const [selectedChapterId, setSelectedChapterId] = useState<string | null>(null);
  const [selectedQuestIds, setSelectedQuestIds] = useState<string[]>([]);
  const [focusedQuestId, setFocusedQuestId] = useState<string | null>(null);
  const [flowNodes, setFlowNodes] = useState<QuestFlowNode[]>([]);
  const [sidebarQuery, setSidebarQuery] = useState("");
  const [issues, setIssues] = useState<QuestIssue[]>([]);
  const [validated, setValidated] = useState(false);
  const [validating, setValidating] = useState(false);
  const [validationFilter, setValidationFilter] = useState<"all" | QuestSeverity>("all");
  const [saving, setSaving] = useState(false);
  const [saveDialog, setSaveDialog] = useState<QuestSavePreview | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [conflictError, setConflictError] = useState<string | null>(null);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [lastSave, setLastSave] = useState<{
    backupPath: string | null;
    changedFiles: string[];
    removedFiles: string[];
  } | null>(null);
  const [backupsOpen, setBackupsOpen] = useState(false);
  const [backups, setBackups] = useState<QuestBackupInfo[]>([]);
  const [backupsError, setBackupsError] = useState<string | null>(null);
  const [backupsLoading, setBackupsLoading] = useState(false);
  const [restoringId, setRestoringId] = useState<string | null>(null);
  const [translationsOpen, setTranslationsOpen] = useState(false);
  const initialPathRef = useRef<string | null>(null);
  const flowRef = useRef<ReactFlowInstance<QuestFlowNode, Edge> | null>(null);

  const book = editor.book;
  const dirty = isQuestEditorDirty(editor);
  const readOnly = loaded
    ? loaded.metadata.readOnly || loaded.metadata.unsupported !== null
    : false;

  const resetSelection = useCallback((loadedBook: QuestBook) => {
    const firstChapter = loadedBook.chapters[0]?.id ?? null;
    setSelectedChapterId(firstChapter);
    setSelectedQuestIds([]);
    setFocusedQuestId(null);
  }, []);

  const loadBook = useCallback(
    async (targetPath: string, confirmDirty: boolean) => {
      if (
        confirmDirty &&
        dirty &&
        !window.confirm(
          "В книге квестов есть несохранённые изменения. Перечитать и потерять их?",
        )
      ) {
        return;
      }
      setBookPath(targetPath);
      setLoading(true);
      setLoadError(null);
      setStatusMessage(null);
      try {
        const result = await loadQuestBook(targetPath);
        dispatch({ type: "load", book: result.book });
        setLoaded(result);
        resetSelection(result.book);
        setIssues([]);
        setValidated(false);
        setValidationFilter("all");
        setSaveDialog(null);
        setConflictError(null);
        setSaveError(null);
        setLastSave(null);
        setTranslationsOpen(false);
      } catch (caught) {
        setLoaded(null);
        setLoadError(describeError(caught));
      } finally {
        setLoading(false);
      }
    },
    [dirty, resetSelection],
  );

  useEffect(() => {
    if (initialPathRef.current === packPath) {
      return;
    }
    initialPathRef.current = packPath;
    setBookPath(packPath);
    void loadBook(packPath, false);
  }, [packPath, loadBook]);

  useEffect(() => {
    onDirtyChange(dirty);
  }, [dirty, onDirtyChange]);

  useEffect(
    () => () => {
      onDirtyChange(false);
    },
    [onDirtyChange],
  );

  useEffect(() => {
    if (!dirty) {
      return;
    }
    const handler = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", handler);
    return () => window.removeEventListener("beforeunload", handler);
  }, [dirty]);

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey)) {
        return;
      }
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable)
      ) {
        return;
      }
      const key = event.key.toLowerCase();
      if (key === "z" && !event.shiftKey) {
        event.preventDefault();
        invalidateValidation();
        dispatch({ type: "undo" });
      } else if ((key === "z" && event.shiftKey) || key === "y") {
        event.preventDefault();
        invalidateValidation();
        dispatch({ type: "redo" });
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);

  const chapter = useMemo(() => {
    if (!book || !selectedChapterId) {
      return null;
    }
    return book.chapters.find((item) => item.id === selectedChapterId) ?? null;
  }, [book, selectedChapterId]);

  useEffect(() => {
    if (!book) {
      return;
    }
    if (!selectedChapterId || !book.chapters.some((item) => item.id === selectedChapterId)) {
      setSelectedChapterId(book.chapters[0]?.id ?? null);
      setSelectedQuestIds([]);
    }
  }, [book, selectedChapterId]);

  useEffect(() => {
    if (!chapter) {
      if (selectedQuestIds.length > 0) {
        setSelectedQuestIds([]);
      }
      return;
    }
    const existing = new Set(chapter.quests.map((quest) => quest.id));
    if (selectedQuestIds.some((id) => !existing.has(id))) {
      setSelectedQuestIds((previous) => previous.filter((id) => existing.has(id)));
    }
  }, [chapter, selectedQuestIds]);

  const selectedQuest = useMemo(() => {
    if (!chapter || selectedQuestIds.length !== 1) {
      return null;
    }
    return chapter.quests.find((quest) => quest.id === selectedQuestIds[0]) ?? null;
  }, [chapter, selectedQuestIds]);

  const sidebarGroups = useMemo<ChapterGroupView[]>(() => {
    if (!book) {
      return [];
    }
    const needle = sidebarQuery.trim().toLowerCase();
    const groupDefinitions = [
      { id: "", title: "Без группы" },
      ...book.chapterGroups.map((group) => ({
        id: group.id.toUpperCase(),
        title: textDisplay(group.title, book, group.id),
      })),
    ];
    const chapterHits: ChapterSearchHit[] = [];
    for (const chapterItem of book.chapters) {
      const title = chapterDisplayTitle(book, chapterItem);
      const matchingQuests = needle
        ? chapterItem.quests.filter((quest) => {
            if (
              questDisplayTitle(book, quest).toLowerCase().includes(needle) ||
              quest.id.toLowerCase().includes(needle)
            ) {
              return true;
            }
            const items = [
              quest.icon,
              ...quest.tasks.map((task) => task.item?.item ?? null),
              ...quest.rewards.map((reward) => reward.item),
            ];
            return items.some((item) => itemIdOf(item).toLowerCase().includes(needle));
          })
        : [];
      const chapterMatches =
        needle.length === 0 ||
        title.toLowerCase().includes(needle) ||
        chapterItem.filename.toLowerCase().includes(needle) ||
        chapterItem.id.toLowerCase().includes(needle) ||
        matchingQuests.length > 0;
      if (chapterMatches) {
        chapterHits.push({ chapter: chapterItem, title, matchingQuests });
      }
    }
    const groups: ChapterGroupView[] = [];
    for (const definition of groupDefinitions) {
      const chapters = chapterHits
        .filter((hit) => groupKeyOf(hit.chapter.group) === definition.id)
        .sort(
          (a, b) =>
            a.chapter.orderIndex - b.chapter.orderIndex ||
            a.title.localeCompare(b.title, "ru"),
        );
      const namedEmptyMatch =
        definition.id !== "" &&
        (needle.length === 0 || definition.title.toLowerCase().includes(needle));
      if (chapters.length > 0 || namedEmptyMatch) {
        groups.push({ id: definition.id, title: definition.title, chapters });
      }
    }
    const knownGroupIds = new Set(groupDefinitions.map((group) => group.id));
    const unknownGroupIds = new Set(
      chapterHits.map((hit) => groupKeyOf(hit.chapter.group)).filter((id) => !knownGroupIds.has(id)),
    );
    for (const groupId of unknownGroupIds) {
      const chapters = chapterHits.filter((hit) => groupKeyOf(hit.chapter.group) === groupId);
      if (chapters.length > 0) {
        groups.push({ id: groupId, title: groupId || "Без группы", chapters });
      }
    }
    return groups;
  }, [book, sidebarQuery]);

  const severityByQuest = useMemo(() => {
    const map = new Map<string, QuestSeverity>();
    const rank: Record<QuestSeverity, number> = { info: 0, warning: 1, error: 2 };
    for (const issue of issues) {
      if (!issue.questId) {
        continue;
      }
      const previous = map.get(issue.questId);
      if (!previous || rank[issue.severity] > rank[previous]) {
        map.set(issue.questId, issue.severity);
      }
    }
    return map;
  }, [issues]);

  const canvas = useMemo(() => {
    if (!book || !chapter) {
      return { nodes: [] as QuestFlowNode[], edges: [] as Edge[] };
    }
    const selectedSet = new Set(selectedQuestIds);
    const chapterQuestIds = new Set(chapter.quests.map((quest) => quest.id));
    const nodes: QuestFlowNode[] = [];
    for (const quest of chapter.quests) {
      const size = clamp(quest.size ?? chapter.defaultQuestSize ?? 1, 0.55, 2.4);
      nodes.push({
        id: quest.id,
        type: "questNode",
        position: { x: quest.x * CELL, y: quest.y * CELL },
        data: {
          title: questDisplayTitle(book, quest),
          subtitle: itemIdOf(quest.icon) || quest.id.slice(-6),
          severity: severityByQuest.get(quest.id) ?? null,
          focused: focusedQuestId === quest.id,
          isLink: false,
        },
        style: { width: Math.round(168 * size) },
        selected: selectedSet.has(quest.id),
        draggable: !readOnly,
      });
    }
    const linkNodes: QuestFlowNode[] = [];
    for (const link of chapter.questLinks) {
      const linkNodeId = `link:${link.id}`;
      linkNodes.push({
        id: linkNodeId,
        type: "questNode",
        position: {
          x: (rawNumber(link.raw, "x") ?? 0) * CELL,
          y: (rawNumber(link.raw, "y") ?? 0) * CELL,
        },
        data: {
          title: "Связь квеста",
          subtitle: link.linkedQuest.raw,
          severity: null,
          focused: false,
          isLink: true,
        },
        style: { width: 140 },
        draggable: false,
        selectable: false,
      });
    }
    nodes.push(...linkNodes);

    const edges: Edge[] = [];
    const dependencyKeys = new Set<string>();
    for (const quest of chapter.quests) {
      for (const dependency of quest.dependencies) {
        const target = dependency.target;
        if (!target || !chapterQuestIds.has(target) || target === quest.id) {
          continue;
        }
        const key = `${target}->${quest.id}`;
        if (dependencyKeys.has(key)) {
          continue;
        }
        dependencyKeys.add(key);
        edges.push({
          id: `dep:${key}`,
          source: target,
          target: quest.id,
          type: "default",
          style: { stroke: "#64748b", strokeWidth: 1.6 },
          markerEnd: { type: MarkerType.ArrowClosed, width: 14, height: 14, color: "#64748b" },
        });
      }
    }
    for (const link of chapter.questLinks) {
      const target = link.linkedQuest.target;
      if (!target || !chapterQuestIds.has(target)) {
        continue;
      }
      edges.push({
        id: `link-edge:${link.id}`,
        source: `link:${link.id}`,
        target,
        type: "default",
        style: { stroke: "#a78bfa", strokeWidth: 1.4, strokeDasharray: "6 4" },
        markerEnd: { type: MarkerType.ArrowClosed, width: 14, height: 14, color: "#a78bfa" },
      });
    }
    return { nodes, edges };
  }, [
    book,
    chapter,
    selectedQuestIds,
    focusedQuestId,
    severityByQuest,
    readOnly,
  ]);

  useEffect(() => {
    setFlowNodes(canvas.nodes);
  }, [canvas.nodes]);

  useEffect(() => {
    if (!focusedQuestId || !chapter?.quests.some((quest) => quest.id === focusedQuestId)) {
      return;
    }
    const timer = window.setTimeout(() => {
      const instance = flowRef.current;
      if (!instance) {
        return;
      }
      void instance.fitView({
        nodes: [{ id: focusedQuestId }],
        padding: 0.4,
        duration: 250,
        maxZoom: 1.4,
      });
    }, 60);
    return () => window.clearTimeout(timer);
  }, [focusedQuestId, selectedChapterId, chapter]);

  const issueSeverityMap = severityByQuest;

  function invalidateValidation() {
    setIssues([]);
    setValidated(false);
  }

  function commit(nextBook: QuestBook) {
    if (readOnly) {
      return;
    }
    invalidateValidation();
    dispatch({ type: "commit", book: nextBook });
  }

  function handleSelectChapter(chapterId: string, questId?: string | null) {
    setSelectedChapterId(chapterId);
    if (questId) {
      setSelectedQuestIds([questId]);
      setFocusedQuestId(questId);
    } else {
      setSelectedQuestIds([]);
      setFocusedQuestId(null);
    }
  }

  function handleAddChapter() {
    if (!book) {
      return;
    }
    const used = collectUsedIds(book);
    const id = generateHexId(
      used,
      `chapter-new:${Date.now()}:${Math.random()}`,
    );
    const filename = chapterFilenameFor(
      id,
      book.chapters.map((item) => item.filename),
    );
    const orderIndex = nextChapterOrderIndex(book, "");
    const created = createChapter(id, filename, "", orderIndex);
    commit({ ...book, chapters: [...book.chapters, created] });
    setSelectedChapterId(id);
    setSelectedQuestIds([]);
    setFocusedQuestId(null);
  }

  function handleAddGroup() {
    if (!book) {
      return;
    }
    const used = collectUsedIds(book);
    const id = generateHexId(
      used,
      `chapter-group-new:${Date.now()}:${Math.random()}`,
    );
    const created = createChapterGroup(id);
    commit({ ...book, chapterGroups: [...book.chapterGroups, created] });
  }

  function handleRenameGroup(groupId: string) {
    if (!book) {
      return;
    }
    const group = book.chapterGroups.find(
      (item) => item.id.toUpperCase() === groupId.toUpperCase(),
    );
    if (!group) {
      return;
    }
    const current = textDisplay(group.title, book, group.id);
    const entered = window.prompt("Название группы", current);
    if (entered === null) {
      return;
    }
    const trimmed = entered.trim();
    if (trimmed.length === 0) {
      return;
    }
    const title = inlineText(trimmed, false);
    commit({
      ...book,
      chapterGroups: book.chapterGroups.map((item) =>
        item.id === group.id ? { ...item, title } : item,
      ),
    });
  }

  function handleDeleteGroup(groupId: string) {
    if (!book) {
      return;
    }
    const group = book.chapterGroups.find(
      (item) => item.id.toUpperCase() === groupId.toUpperCase(),
    );
    if (!group) {
      return;
    }
    const title = textDisplay(group.title, book, group.id);
    const key = groupKeyOf({ target: group.id, raw: group.id });
    const count = book.chapters.filter(
      (item) => groupKeyOf(item.group) === key,
    ).length;
    const message =
      count > 0
        ? `Удалить группу «${title}»? Главы этой группы (${count}) перейдут в «Без группы».`
        : `Удалить группу «${title}»?`;
    if (!window.confirm(message)) {
      return;
    }
    commit(removeChapterGroup(book, group.id));
  }

  function handleDeleteChapter(chapterId: string) {
    if (!book) {
      return;
    }
    const target = book.chapters.find((item) => item.id === chapterId);
    if (!target) {
      return;
    }
    const title = chapterDisplayTitle(book, target);
    const count = target.quests.length;
    const message =
      count > 0
        ? `Глава «${title}» содержит ${count} ${plural(count, "квест", "квеста", "квестов")} — они будут удалены. Удалить главу?`
        : `Удалить главу «${title}»?`;
    if (!window.confirm(message)) {
      return;
    }
    const next = removeChapter(book, target.id);
    commit(next);
    if (selectedChapterId === target.id) {
      setSelectedChapterId(next.chapters[0]?.id ?? null);
      setSelectedQuestIds([]);
      setFocusedQuestId(null);
    }
  }

  function handleMoveQuest(questId: string, targetChapterId: string) {
    if (!book) {
      return;
    }
    const next = moveQuest(book, questId, targetChapterId);
    if (next === book) {
      return;
    }
    commit(next);
    handleSelectChapter(targetChapterId, questId);
  }

  function handleAddQuest() {
    if (!book || !chapter) {
      return;
    }
    const used = collectUsedIds(book);
    const id = generateHexId(
      used,
      `quest-new:${chapter.id}:${Date.now()}:${Math.random()}`,
    );
    const maxX = chapter.quests.length
      ? Math.max(...chapter.quests.map((quest) => quest.x))
      : -1;
    const minY = chapter.quests.length
      ? Math.min(...chapter.quests.map((quest) => quest.y))
      : 0;
    const quest = createQuest(id, maxX + 1, minY);
    commit(
      updateChapter(book, chapter.id, (current) => ({
        ...current,
        quests: [...current.quests, quest],
      })),
    );
    setSelectedQuestIds([id]);
    setFocusedQuestId(id);
  }

  function handleDuplicateQuest() {
    if (!book || !chapter || !selectedQuest) {
      return;
    }
    const used = collectUsedIds(book);
    const duplicated = duplicateQuest(book, selectedQuest, used);
    const copy = duplicated.quest;
    commit(
      updateChapter(duplicated.book, chapter.id, (current) => ({
        ...current,
        quests: [...current.quests, copy],
      })),
    );
    setSelectedQuestIds([copy.id]);
    setFocusedQuestId(copy.id);
  }

  function handleDeleteQuests() {
    if (!book || !chapter || selectedQuestIds.length === 0) {
      return;
    }
    const removing = new Set(selectedQuestIds);
    commit(
      updateChapter(book, chapter.id, (current) => ({
        ...current,
        quests: current.quests.filter((quest) => !removing.has(quest.id)),
      })),
    );
    setSelectedQuestIds([]);
    setFocusedQuestId(null);
  }

  function handleLinkSelected() {
    if (!book || !chapter || selectedQuestIds.length !== 2) {
      return;
    }
    const [dependencyId, dependentId] = selectedQuestIds;
    if (!chapter.quests.some((quest) => quest.id === dependencyId)) {
      return;
    }
    commit(
      updateQuest(book, chapter.id, dependentId, (quest) => addDependency(quest, dependencyId)),
    );
  }

  function handleConnect(connection: Connection) {
    if (!book || !chapter || readOnly) {
      return;
    }
    const source = connection.source;
    const target = connection.target;
    if (!source || !target || source === target || source.startsWith("link:")) {
      return;
    }
    if (!chapter.quests.some((quest) => quest.id === target)) {
      return;
    }
    commit(updateQuest(book, chapter.id, target, (quest) => addDependency(quest, source)));
  }

  async function handleRunValidation() {
    if (!book) {
      return [];
    }
    setValidating(true);
    try {
      const result = await validateQuestBook(book, indexPath);
      setIssues(result);
      setValidated(true);
      return result;
    } catch (caught) {
      setSaveError(describeError(caught));
      return [];
    } finally {
      setValidating(false);
    }
  }

  function handleIssueClick(issue: QuestIssue) {
    if (!book) {
      return;
    }
    setFocusedQuestId(issue.questId);
    const targetChapter =
      book.chapters.find(
        (item) =>
          (issue.chapterId !== null && item.id === issue.chapterId) ||
          (issue.chapterFilename !== null && item.filename === issue.chapterFilename),
      ) ?? null;
    if (!targetChapter) {
      return;
    }
    const hasQuest =
      issue.questId !== null &&
      targetChapter.quests.some((quest) => quest.id === issue.questId);
    setSelectedChapterId(targetChapter.id);
    setSelectedQuestIds(hasQuest && issue.questId ? [issue.questId] : []);
  }

  async function handleRequestSave() {
    if (!book || !loaded || readOnly) {
      return;
    }
    setSaving(true);
    setSaveError(null);
    setConflictError(null);
    setStatusMessage(null);
    try {
      await handleRunValidation();
      const preview = await previewQuestBookSave(
        bookPath,
        book,
        loaded.metadata.fileSnapshots,
      );
      if (preview.conflicts.length > 0) {
        setConflictError(preview.conflicts.join("\n"));
        return;
      }
      setSaveDialog(preview);
    } catch (caught) {
      const message = describeError(caught);
      if (message.includes("Конфликт") || message.includes("изменён")) {
        setConflictError(message);
      } else {
        setSaveError(message);
      }
    } finally {
      setSaving(false);
    }
  }

  async function handleConfirmSave() {
    if (!book || !loaded) {
      return;
    }
    setSaving(true);
    setSaveError(null);
    try {
      const result = await saveQuestBook(bookPath, book, loaded.metadata.fileSnapshots);
      dispatch({ type: "saved", book: result.reimported.book });
      setLoaded(result.reimported);
      setIssues(result.issues);
      setValidated(true);
      setSaveDialog(null);
      setLastSave({
        backupPath: result.backupPath,
        changedFiles: result.changedFiles,
        removedFiles: result.removedFiles,
      });
      setStatusMessage(
        result.changedFiles.length > 0 || result.removedFiles.length > 0
          ? `Книга сохранена: файлов изменено ${result.changedFiles.length}${
              result.removedFiles.length > 0
                ? `, удалено ${result.removedFiles.length}`
                : ""
            }.`
          : "Изменений нет — файлы не записывались.",
      );
    } catch (caught) {
      const message = describeError(caught);
      setSaveDialog(null);
      if (message.includes("Конфликт") || message.includes("изменён")) {
        setConflictError(message);
      } else {
        setSaveError(message);
      }
    } finally {
      setSaving(false);
    }
  }

  async function handleOpenBackups() {
    setBackupsOpen(true);
    setBackupsError(null);
    setBackupsLoading(true);
    try {
      setBackups(await listQuestBackups(bookPath));
    } catch (caught) {
      setBackupsError(describeError(caught));
    } finally {
      setBackupsLoading(false);
    }
  }

  async function handleRestoreBackup(backup: QuestBackupInfo) {
    if (
      !window.confirm(
        `Восстановить книгу из бэкапа ${backup.id}? Текущие файлы книги будут заменены.`,
      )
    ) {
      return;
    }
    setRestoringId(backup.id);
    setBackupsError(null);
    try {
      const result = await restoreQuestBackup(bookPath, backup.id);
      dispatch({ type: "load", book: result.book });
      setLoaded(result);
      resetSelection(result.book);
      setIssues([]);
      setValidated(false);
      setBackupsOpen(false);
      setLastSave(null);
      setStatusMessage(`Книга восстановлена из бэкапа ${backup.id}.`);
    } catch (caught) {
      setBackupsError(describeError(caught));
    } finally {
      setRestoringId(null);
    }
  }

  async function handleChooseBookFolder() {
    try {
      const selected = await pickPackDirectory();
      if (selected) {
        await loadBook(selected, true);
      }
    } catch (caught) {
      setLoadError(describeError(caught));
    }
  }

  const filteredIssues = useMemo(
    () =>
      validationFilter === "all"
        ? issues
        : issues.filter((issue) => issue.severity === validationFilter),
    [issues, validationFilter],
  );

  if (!book || !loaded) {
    return (
      <div className="quests-tab">
        <div className="quests-header">
          <span className="quests-header-title">Книга квестов</span>
          <span className="quest-reminder-chip">Перед сохранением закройте игру</span>
        </div>
        {loading ? (
          <div className="empty-state">Загрузка книги квестов…</div>
        ) : (
          <div className="empty-panel">
            <h3>Книга квестов не загружена</h3>
            {loadError ? (
              <p className="error-text">{loadError}</p>
            ) : (
              <p>
                В выбранном инстансе не найдена книга FTB Quests
                (<code>config/ftbquests/quests/</code>). Убедитесь, что в инстанс
                установлен мод FTB Quests и открыта нужная сборка, либо выберите папку
                книги вручную.
              </p>
            )}
            <div className="modal-actions">
              <button
                type="button"
                className="btn primary"
                onClick={() => void loadBook(bookPath, false)}
              >
                Открыть книгу квестов
              </button>
              <button type="button" className="btn" onClick={() => void handleChooseBookFolder()}>
                Выбрать папку книги…
              </button>
            </div>
          </div>
        )}
      </div>
    );
  }

  const unsupported = unsupportedMessage(loaded.metadata.unsupported);
  const profileLabel = book.profile === "modern" ? "1.21.x (Modern)" : "1.20.x (Legacy)";
  const expectedBackupPath = `${loaded.metadata.questsDir}/.fixpack-backups/<новый бэкап>`;
  const canSave = !readOnly && !saving && !loading;

  return (
    <div className="quests-tab">
      <div className="quests-header">
        <span className="quests-header-title">Книга квестов</span>
        <span className="quests-header-meta">
          <span className="chip">{profileLabel}</span>
          <span className="chip">
            Глав: {book.chapters.length} · Квестов:{" "}
            {book.chapters.reduce((sum, item) => sum + item.quests.length, 0)}
          </span>
          <span className="mono muted wrap">{bookPath}</span>
          {book.translations.length === 0 && (
            <span className="muted quest-legacy-hint">
              Тексты этой книги хранятся в объектах
            </span>
          )}
        </span>
        <span className="quest-reminder-chip">Перед сохранением закройте игру</span>
        {dirty && <span className="quest-dirty-chip">Есть несохранённые изменения</span>}
        {readOnly && <span className="chip chip-warning">Только чтение</span>}
        <div className="quests-header-actions">
          <button
            type="button"
            className="btn"
            disabled={readOnly || editor.past.length === 0}
            onClick={() => {
              invalidateValidation();
              dispatch({ type: "undo" });
            }}
          >
            Отменить
          </button>
          <button
            type="button"
            className="btn"
            disabled={readOnly || editor.future.length === 0}
            onClick={() => {
              invalidateValidation();
              dispatch({ type: "redo" });
            }}
          >
            Повторить
          </button>
          <button
            type="button"
            className="btn"
            disabled={validating}
            onClick={() => void handleRunValidation()}
          >
            {validating ? "Проверка…" : "Проверить"}
          </button>
          {book.translations.length > 0 && (
            <button
              type="button"
              className="btn"
              disabled={readOnly}
              onClick={() => setTranslationsOpen(true)}
            >
              Переводы…
            </button>
          )}
          <button
            type="button"
            className="btn primary"
            disabled={!canSave}
            onClick={() => void handleRequestSave()}
          >
            {saving ? "Сохранение…" : "Сохранить"}
          </button>
          <button type="button" className="btn" onClick={() => void handleOpenBackups()}>
            Бэкапы
          </button>
          <button
            type="button"
            className="btn"
            disabled={loading}
            onClick={() => void loadBook(bookPath, true)}
          >
            Перечитать книгу
          </button>
        </div>
      </div>

      {unsupported && (
        <div className="quests-banner quest-readonly-banner">
          Книга открыта только для чтения: {unsupported}
        </div>
      )}
      {statusMessage && (
        <div className="quests-banner quest-status-banner" role="status">
          {statusMessage}
        </div>
      )}
      {lastSave && (
        <div className="quests-banner quest-status-banner">
          Сохранено: {lastSave.changedFiles.length > 0 ? lastSave.changedFiles.join(", ") : "без изменений"}
          {lastSave.removedFiles.length > 0
            ? ` · удалено: ${lastSave.removedFiles.join(", ")}`
            : ""}
          {lastSave.backupPath ? ` · бэкап: ${lastSave.backupPath}` : ""}
          <button
            type="button"
            className="icon-button"
            onClick={() => setLastSave(null)}
            aria-label="Скрыть"
          >
            ×
          </button>
        </div>
      )}
      {saveError && (
        <div className="quests-banner quest-error-banner">
          <span>{saveError}</span>
          <button type="button" className="icon-button" onClick={() => setSaveError(null)}>
            ×
          </button>
        </div>
      )}

      <div className="quests-layout">
        <aside className="quests-sidebar">
          <div className="quest-sidebar-actions">
            <button
              type="button"
              className="btn"
              disabled={readOnly}
              onClick={handleAddChapter}
            >
              Добавить главу
            </button>
            <button
              type="button"
              className="btn"
              disabled={readOnly}
              onClick={handleAddGroup}
            >
              Добавить группу
            </button>
          </div>
          <input
            className="search-input"
            type="search"
            placeholder="Поиск по главам и квестам…"
            value={sidebarQuery}
            onChange={(event) => setSidebarQuery(event.target.value)}
          />
          {sidebarGroups.length === 0 ? (
            <div className="quests-empty-hint">Ничего не найдено.</div>
          ) : (
            sidebarGroups.map((group) => {
              const groupExists = book.chapterGroups.some(
                (item) => item.id.toUpperCase() === group.id,
              );
              return (
                <div className="quest-group" key={group.id || "__default"}>
                  <div className="quest-group-head">
                    <div className="quest-group-title">{group.title}</div>
                    {group.id !== "" && groupExists && (
                      <div className="quest-group-actions">
                        <button
                          type="button"
                          className="icon-button quest-icon-small"
                          title="Переименовать группу"
                          aria-label={`Переименовать группу ${group.title}`}
                          disabled={readOnly}
                          onClick={() => handleRenameGroup(group.id)}
                        >
                          ✎
                        </button>
                        <button
                          type="button"
                          className="icon-button quest-icon-small"
                          title="Удалить группу"
                          aria-label={`Удалить группу ${group.title}`}
                          disabled={readOnly}
                          onClick={() => handleDeleteGroup(group.id)}
                        >
                          ×
                        </button>
                      </div>
                    )}
                  </div>
                  {group.chapters.map((hit) => (
                    <div key={hit.chapter.id}>
                      <div className="quest-chapter-row">
                        <button
                          type="button"
                          className={`quest-chapter-btn ${
                            hit.chapter.id === selectedChapterId ? "active" : ""
                          }`}
                          onClick={() => handleSelectChapter(hit.chapter.id)}
                        >
                          <span className="wrap">{hit.title}</span>
                          <span className="quest-chapter-count">
                            {hit.chapter.quests.length}
                          </span>
                        </button>
                        {!readOnly && (
                          <button
                            type="button"
                            className="icon-button quest-icon-small"
                            title="Удалить главу"
                            aria-label={`Удалить главу ${hit.title}`}
                            onClick={() => handleDeleteChapter(hit.chapter.id)}
                          >
                            ×
                          </button>
                        )}
                      </div>
                      {sidebarQuery.trim().length > 0 && hit.matchingQuests.length > 0 && (
                        <div className="quest-chapter-quests">
                          {hit.matchingQuests.slice(0, 12).map((memoryQuest) => (
                            <button
                              key={memoryQuest.id}
                              type="button"
                              className="quest-chapter-quest"
                              onClick={() => handleSelectChapter(hit.chapter.id, memoryQuest.id)}
                            >
                              {questDisplayTitle(book, memoryQuest)}
                            </button>
                          ))}
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              );
            })
          )}
        </aside>

        <section className="quest-center">
          <div className="quest-canvas-toolbar">
            <span className="quest-canvas-title">
              {chapter ? chapterDisplayTitle(book, chapter) : "Глава не выбрана"}
            </span>
            <button
              type="button"
              className="btn"
              disabled={readOnly || !chapter}
              onClick={handleAddQuest}
            >
              Добавить квест
            </button>
            <button
              type="button"
              className="btn"
              disabled={readOnly || !selectedQuest}
              onClick={handleDuplicateQuest}
            >
              Дублировать
            </button>
            <button
              type="button"
              className="btn"
              disabled={readOnly || selectedQuestIds.length === 0}
              onClick={handleDeleteQuests}
            >
              Удалить ({selectedQuestIds.length})
            </button>
            <button
              type="button"
              className="btn"
              disabled={readOnly || selectedQuestIds.length !== 2}
              title="Первый выбранный квест станет зависимостью второго"
              onClick={handleLinkSelected}
            >
              Связать
            </button>
            <span className="graph-count">
              {chapter ? `Квестов в главе: ${chapter.quests.length}` : ""}
              {selectedQuestIds.length > 0 ? ` · выбрано: ${selectedQuestIds.length}` : ""}
            </span>
            <span className="quest-canvas-hint">
              Зависимость: тяните от узла-зависимости к зависимому
            </span>
          </div>
          {!chapter ? (
            <div className="graph-empty">Выберите главу слева.</div>
          ) : (
            <div className="quest-canvas-wrap">
              {chapter.quests.length === 0 && chapter.questLinks.length === 0 ? (
                <div className="graph-empty">
                  В главе пока нет квестов. Добавьте первый квест на панели сверху.
                </div>
              ) : (
                <ReactFlow
                  key={chapter.id}
                  className="quest-flow"
                  nodes={flowNodes}
                  edges={canvas.edges}
                  nodeTypes={nodeTypes}
                  fitView
                  fitViewOptions={{ padding: 0.2, maxZoom: 1 }}
                  minZoom={0.05}
                  maxZoom={2}
                  nodesDraggable={!readOnly}
                  nodesConnectable={!readOnly}
                  elementsSelectable
                  proOptions={{ hideAttribution: true }}
                  onInit={(instance) => {
                    flowRef.current = instance;
                  }}
                  onNodesChange={(changes) =>
                    setFlowNodes((nodes) => applyNodeChanges(changes, nodes))
                  }
                  onSelectionChange={({ nodes }) => {
                    const ids = nodes
                      .map((node) => node.id)
                      .filter((nodeId) => !nodeId.startsWith("link:"));
                    setSelectedQuestIds((previous) =>
                      previous.length === ids.length &&
                      previous.every((id, index) => id === ids[index])
                        ? previous
                        : ids,
                    );
                  }}
                  onNodeClick={(_, node) => {
                    if (!node.id.startsWith("link:")) {
                      return;
                    }
                    const linkId = node.id.slice("link:".length);
                    const link = chapter.questLinks.find((item) => item.id === linkId);
                    const targetId = link?.linkedQuest.target;
                    if (!targetId) {
                      return;
                    }
                    const targetChapter = book.chapters.find((item) =>
                      item.quests.some((quest) => quest.id === targetId),
                    );
                    if (targetChapter) {
                      handleSelectChapter(targetChapter.id, targetId);
                    }
                  }}
                  onNodeDragStop={(_, __, draggedNodes) => {
                    if (!book || readOnly) {
                      return;
                    }
                    let next = book;
                    let changed = false;
                    for (const node of draggedNodes) {
                      if (node.id.startsWith("link:")) {
                        continue;
                      }
                      const quest = chapter.quests.find((item) => item.id === node.id);
                      if (!quest) {
                        continue;
                      }
                      const x = Math.round((node.position.x / CELL) * 100) / 100;
                      const y = Math.round((node.position.y / CELL) * 100) / 100;
                      if (quest.x === x && quest.y === y) {
                        continue;
                      }
                      next = updateQuest(next, chapter.id, node.id, (current) => ({
                        ...current,
                        x,
                        y,
                      }));
                      changed = true;
                    }
                    if (changed) {
                      commit(next);
                    }
                  }}
                  onConnect={handleConnect}
                >
                  <Background
                    variant={BackgroundVariant.Dots}
                    gap={24}
                    size={1}
                    color="#334155"
                  />
                  <Controls />
                  <MiniMap
                    pannable
                    zoomable
                    nodeColor={(node) => {
                      if (node.id.startsWith("link:")) {
                        return "#a78bfa";
                      }
                      const severity = (node.data as QuestNodeData | undefined)?.severity;
                      if (severity === "error") return "#ef4444";
                      if (severity === "warning") return "#f59e0b";
                      return "#38bdf8";
                    }}
                  />
                </ReactFlow>
              )}
            </div>
          )}

          <div className="quest-validation">
            <div className="quest-validation-head">
              <strong>Проверка книги</strong>
              <div className="filter-group">
                {(
                  [
                    ["all", "Все"],
                    ["error", "Ошибки"],
                    ["warning", "Предупреждения"],
                    ["info", "Информация"],
                  ] as Array<["all" | QuestSeverity, string]>
                ).map(([value, label]) => (
                  <button
                    key={value}
                    type="button"
                    className={`filter-chip ${validationFilter === value ? "active" : ""}`}
                    onClick={() => setValidationFilter(value)}
                  >
                    {label}
                  </button>
                ))}
              </div>
              <span className="graph-count">
                {validated
                  ? `Найдено: ${issues.length}`
                  : "Нажмите «Проверить» или сохраните книгу"}
              </span>
            </div>
            {issues.length > 0 && (
              <div className="quest-validation-list">
                {filteredIssues.map((issue, index) => (
                  <button
                    key={`${issue.kind}:${issue.questId ?? issue.chapterId ?? "x"}:${index}`}
                    type="button"
                    className={`quest-issue severity-${issue.severity}`}
                    onClick={() => handleIssueClick(issue)}
                  >
                    <span className={`quest-severity-badge ${issue.severity}`}>
                      {issue.severity === "error"
                        ? "Ошибка"
                        : issue.severity === "warning"
                          ? "Предупреждение"
                          : "Инфо"}
                    </span>
                    <span className="wrap">
                      {issue.message}
                      {issue.chapterFilename && (
                        <span className="mono muted"> · {issue.chapterFilename}</span>
                      )}
                    </span>
                  </button>
                ))}
              </div>
            )}
          </div>
        </section>

        {selectedQuest && chapter ? (
          <Inspector
            book={book}
            chapter={chapter}
            quest={selectedQuest}
            readOnly={readOnly}
            onChange={commit}
            onMoveQuest={handleMoveQuest}
          />
        ) : chapter && selectedQuestIds.length === 0 ? (
          <ChapterInspector
            book={book}
            chapter={chapter}
            readOnly={readOnly}
            onChange={commit}
          />
        ) : (
          <aside className="quest-inspector">
            <div className="quest-empty-hint">
              {selectedQuestIds.length > 1
                ? `Выбрано квестов: ${selectedQuestIds.length}. Для редактирования выберите один квест.`
                : "Выберите квест на канвасе или главу слева, чтобы открыть инспектор."}
            </div>
            <div className="quest-empty-hint">
              {issueSeverityMap.size > 0
                ? `Квестов с замечаниями: ${issueSeverityMap.size}`
                : "Замечаний валидации нет (если книга ещё не проверялась — нажмите «Проверить»)."}
            </div>
          </aside>
        )}
      </div>

      {saveDialog && (
        <div className="modal-backdrop" role="presentation">
          <div className="modal-card" role="dialog" aria-modal="true">
            <h3>Сохранение книги квестов</h3>
            <div className="quest-reminder-chip">Перед сохранением закройте игру</div>
            <p className="muted">
              Будут записаны только изменённые/добавленные файлы, удалены — только
              удалённые главы. Перед записью будет создана полная копия папки квестов.
            </p>
            <div className="quest-save-section">
              <strong>Изменяемые файлы</strong>
              {saveDialog.changedFiles.length === 0 ? (
                <div className="muted">Нет</div>
              ) : (
                <ul className="modal-list">
                  {saveDialog.changedFiles.map((file) => (
                    <li key={file} className="mono">
                      {file}
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <div className="quest-save-section">
              <strong>Добавляемые файлы</strong>
              {saveDialog.addedFiles.length === 0 ? (
                <div className="muted">Нет</div>
              ) : (
                <ul className="modal-list">
                  {saveDialog.addedFiles.map((file) => (
                    <li key={file} className="mono">
                      {file}
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <div className="quest-save-section">
              <strong>Удаляемые файлы</strong>
              {saveDialog.removedFiles.length === 0 ? (
                <div className="muted">Нет</div>
              ) : (
                <ul className="modal-list">
                  {saveDialog.removedFiles.map((file) => (
                    <li key={file} className="mono">
                      {file}
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <div className="quest-save-section">
              <strong>Бэкап</strong>
              <div className="mono wrap muted">{expectedBackupPath}</div>
            </div>
            <div className="modal-actions">
              <button
                type="button"
                className="btn"
                disabled={saving}
                onClick={() => setSaveDialog(null)}
              >
                Отмена
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={saving}
                onClick={() => void handleConfirmSave()}
              >
                {saving ? "Сохранение…" : "Сохранить книгу"}
              </button>
            </div>
          </div>
        </div>
      )}

      {conflictError && (
        <div className="modal-backdrop" role="presentation">
          <div className="modal-card" role="dialog" aria-modal="true">
            <h3>Конфликт изменений</h3>
            <p className="error-text wrap">{conflictError}</p>
            <p className="muted">
              Файлы книги изменились вне FixPack после импорта. Запись отменена, чтобы не
              перезаписать внешние правки. Перечитайте книгу с диска.
            </p>
            <div className="modal-actions">
              <button
                type="button"
                className="btn"
                onClick={() => setConflictError(null)}
              >
                Закрыть
              </button>
              <button
                type="button"
                className="btn primary"
                onClick={() => {
                  setConflictError(null);
                  void loadBook(bookPath, false);
                }}
              >
                Перечитать книгу
              </button>
            </div>
          </div>
        </div>
      )}

      {translationsOpen && (
        <TranslationsModal
          book={book}
          readOnly={readOnly}
          onChange={commit}
          onClose={() => setTranslationsOpen(false)}
        />
      )}

      {backupsOpen && (
        <div className="modal-backdrop" role="presentation">
          <div className="modal-card" role="dialog" aria-modal="true">
            <h3>Бэкапы книги квестов</h3>
            {backupsLoading ? (
              <div className="muted">Загрузка списка бэкапов…</div>
            ) : backupsError ? (
              <p className="error-text wrap">{backupsError}</p>
            ) : backups.length === 0 ? (
              <p className="muted">Бэкапов пока нет — они создаются перед сохранением.</p>
            ) : (
              <div className="quest-backup-list">
                {backups.map((backup) => (
                  <div className="quest-backup-item" key={backup.id}>
                    <div>
                      <div className="mono">{backup.id}</div>
                      <div className="muted wrap">{backup.path}</div>
                      <div className="muted">Файлов: {backup.filesCount}</div>
                    </div>
                    <button
                      type="button"
                      className="btn"
                      disabled={restoringId !== null}
                      onClick={() => void handleRestoreBackup(backup)}
                    >
                      {restoringId === backup.id ? "Восстановление…" : "Восстановить"}
                    </button>
                  </div>
                ))}
              </div>
            )}
            <div className="modal-actions">
              <button
                type="button"
                className="btn"
                disabled={restoringId !== null}
                onClick={() => setBackupsOpen(false)}
              >
                Закрыть
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
