import { useMemo, useState } from "react";

import { overlapConfidenceLabels, plural } from "../lib/format";
import { McpPanel } from "./McpPanel";
import type {
  AiVerdict,
  FunctionalOverlap,
  IndexSimilarity,
  OverlapConfidence,
  ReviewVerdict,
  SuggestedOverlap,
} from "../lib/types";

interface OverlapsTabProps {
  packPath: string;
  indexPath: string | null;
  overlaps: FunctionalOverlap[];
  indexSimilarities: IndexSimilarity[];
  suggestedOverlaps: SuggestedOverlap[];
  reviewWarnings: string[];
  onSelectMod: (key: string) => void;
  onDecideOverlap: (candidateId: string, verdict: ReviewVerdict | null) => Promise<void>;
}

type ConfidenceFilter = "all" | OverlapConfidence;
type SortMode = "confidence" | "name" | "decision";
type DecisionFilter = "all" | "unresolved" | "resolved" | "manual";

const CONFIDENCE_ORDER: Record<OverlapConfidence, number> = {
  high: 0,
  medium: 1,
  low: 2,
};

const FILTERS: Array<{ id: ConfidenceFilter; label: string }> = [
  { id: "all", label: "Все" },
  { id: "high", label: "Высокая" },
  { id: "medium", label: "Средняя" },
  { id: "low", label: "Низкая" },
];

function matchesDecision(ai: AiVerdict | null, decision: DecisionFilter): boolean {
  if (decision === "all") {
    return true;
  }
  if (decision === "unresolved") {
    return ai === null;
  }
  if (decision === "resolved") {
    return ai !== null;
  }
  return ai?.source === "user";
}

function modNames(mods: Array<{ name: string }>): string {
  return mods.map((mod) => mod.name).join(" и ");
}

const VERDICT_LABELS: Record<ReviewVerdict, string> = {
  same_function: "одно и то же",
  different: "не одно и то же",
  compatible_addition: "совместимое дополнение",
};

const VERDICT_OPTIONS: Array<{ id: ReviewVerdict; label: string }> = [
  { id: "same_function", label: "Одно и то же" },
  { id: "different", label: "Не одно и то же" },
  { id: "compatible_addition", label: "Совместимое дополнение" },
];

function verdictLabel(verdict: ReviewVerdict, source: "ai" | "user"): string {
  return `${source === "user" ? "Вы" : "ИИ"}: ${VERDICT_LABELS[verdict] ?? verdict}`;
}

function similarityCandidateId(similarity: IndexSimilarity): string | null {
  const ids = similarity.mods.map((mod) => mod.modId);
  if (ids.length !== 2) {
    return null;
  }
  return `index:${[...ids].sort().join(":")}`;
}

function isRejected(ai: AiVerdict | null): boolean {
  return ai?.source === "ai" && ai.verdict === "different";
}

export function OverlapsTab({
  packPath,
  indexPath,
  overlaps,
  indexSimilarities,
  suggestedOverlaps,
  reviewWarnings,
  onSelectMod,
  onDecideOverlap,
}: OverlapsTabProps) {
  const [filter, setFilter] = useState<ConfidenceFilter>("all");
  const [category, setCategory] = useState("");
  const [decision, setDecision] = useState<DecisionFilter>("all");
  const [sort, setSort] = useState<SortMode>("confidence");
  const [showRejected, setShowRejected] = useState(false);
  const [pendingCandidate, setPendingCandidate] = useState<string | null>(null);

  async function handleDecide(candidateId: string, verdict: ReviewVerdict | null) {
    if (pendingCandidate !== null) {
      return;
    }
    setPendingCandidate(candidateId);
    try {
      await onDecideOverlap(candidateId, verdict);
    } finally {
      setPendingCandidate(null);
    }
  }

  const categories = useMemo(() => {
    const map = new Map<string, string>();
    for (const overlap of overlaps) {
      map.set(overlap.category, overlap.label);
    }
    return [...map.entries()].sort((a, b) => a[1].localeCompare(b[1], "ru"));
  }, [overlaps]);

  const rejectedCount = useMemo(
    () =>
      overlaps.filter((overlap) => isRejected(overlap.ai)).length +
      indexSimilarities.filter((similarity) => isRejected(similarity.ai)).length,
    [overlaps, indexSimilarities],
  );

  const filtered = useMemo(
    () =>
      overlaps
        .filter(
          (overlap) =>
            (filter === "all" || overlap.confidence === filter) &&
            (category === "" || overlap.category === category) &&
            matchesDecision(overlap.ai, decision) &&
            (showRejected || !isRejected(overlap.ai)),
        )
        .sort((a, b) => {
          if (sort === "name") {
            return (
              a.label.localeCompare(b.label, "ru") ||
              a.category.localeCompare(b.category)
            );
          }
          if (sort === "decision") {
            const unresolved = Number(a.ai !== null) - Number(b.ai !== null);
            if (unresolved !== 0) {
              return unresolved;
            }
          }
          return (
            CONFIDENCE_ORDER[a.confidence] - CONFIDENCE_ORDER[b.confidence] ||
            a.label.localeCompare(b.label, "ru") ||
            a.category.localeCompare(b.category)
          );
        }),
    [overlaps, filter, category, decision, sort, showRejected],
  );

  const filteredSimilarities = useMemo(
    () =>
      indexSimilarities
        .filter(
          (similarity) =>
            (filter === "all" || similarity.confidence === filter) &&
            matchesDecision(similarity.ai, decision) &&
            (showRejected || !isRejected(similarity.ai)),
        )
        .sort((a, b) => {
          const names = modNames(a.mods).localeCompare(modNames(b.mods), "ru");
          if (sort === "name") {
            return names;
          }
          if (sort === "decision") {
            const unresolved = Number(a.ai !== null) - Number(b.ai !== null);
            if (unresolved !== 0) {
              return unresolved;
            }
          }
          return (
            CONFIDENCE_ORDER[a.confidence] - CONFIDENCE_ORDER[b.confidence] ||
            b.score - a.score ||
            names
          );
        }),
    [indexSimilarities, filter, decision, sort, showRejected],
  );

  const filteredSuggested = useMemo(
    () =>
      suggestedOverlaps
        .filter(
          (item) =>
            (filter === "all" || item.confidence === filter) &&
            (decision === "all" || decision === "unresolved"),
        )
        .sort((a, b) => {
          const names = modNames(a.mods).localeCompare(modNames(b.mods), "ru");
          if (sort === "name") {
            return names;
          }
          return CONFIDENCE_ORDER[a.confidence] - CONFIDENCE_ORDER[b.confidence] || names;
        }),
    [suggestedOverlaps, filter, decision, sort],
  );

  const showSimilarities = category === "" && filteredSimilarities.length > 0;
  const showSuggested = category === "" && filteredSuggested.length > 0;
  const total = overlaps.length + indexSimilarities.length + suggestedOverlaps.length;

  return (
    <div className="items-tab">
      <McpPanel packPath={packPath} indexPath={indexPath} />
      <div className="mods-toolbar">
        <span className="muted">
          {total === 0
            ? "Кандидатов в повторы нет"
            : `Найдено ${overlaps.length} ${plural(overlaps.length, "группа", "группы", "групп")} пересечений` +
              (indexSimilarities.length > 0
                ? `, ${indexSimilarities.length} ${plural(indexSimilarities.length, "пара", "пары", "пар")} по индексу`
                : "") +
              (suggestedOverlaps.length > 0
                ? `, ${suggestedOverlaps.length} ${plural(suggestedOverlaps.length, "предложение", "предложения", "предложений")} ИИ`
                : "")}
        </span>
        <div className="filter-group">
          {FILTERS.map((item) => (
            <button
              key={item.id}
              type="button"
              className={`filter-chip ${filter === item.id ? "active" : ""}`}
              onClick={() => setFilter(item.id)}
            >
              {item.label}
            </button>
          ))}
          {rejectedCount > 0 && (
            <button
              type="button"
              className={`filter-chip ${showRejected ? "active" : ""}`}
              onClick={() => setShowRejected((value) => !value)}
            >
              {showRejected
                ? "Скрыть отклонённые ИИ"
                : `Показать отклонённые ИИ (${rejectedCount})`}
            </button>
          )}
        </div>
        {overlaps.length > 0 && (
          <select
            className="select-input"
            aria-label="Фильтр по категории"
            value={category}
            onChange={(event) => setCategory(event.target.value)}
          >
            <option value="">Все категории</option>
            {categories.map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        )}
        <select
          className="select-input"
          aria-label="Фильтр по решению"
          value={decision}
          onChange={(event) => setDecision(event.target.value as DecisionFilter)}
        >
          <option value="all">Все решения</option>
          <option value="unresolved">Без решения</option>
          <option value="resolved">С решением</option>
          <option value="manual">Решение пользователя</option>
        </select>
        <select
          className="select-input"
          aria-label="Сортировка повторов"
          value={sort}
          onChange={(event) => setSort(event.target.value as SortMode)}
        >
          <option value="confidence">Сначала уверенные</option>
          <option value="name">По названию</option>
          <option value="decision">Сначала без решения</option>
        </select>
      </div>
      <div className="muted overlap-section-note overlap-mcp-hint">
        Вердикты ИИ приходят через MCP-сервер <span className="mono">fixpack-mcp</span>: запустите
        его в панели выше или скопируйте stdio-конфиг для внешнего агента. После работы агента
        нажмите «Обновить». Ручные решения на карточках имеют приоритет.
      </div>
      {reviewWarnings.length > 0 && (
        <div className="items-warning" role="status">
          {reviewWarnings.join(" ")}
        </div>
      )}
      {total === 0 ? (
        <div className="empty-panel">
          <h3>Повторы функционала не найдены</h3>
          <p>
            Правила проверяют курируемые пары модов (мини-карты, рендерер, JEI/REI/EMI,
            хранение, рюкзаки и т.д.) и ключевые слова в ID и названии модов. Если
            загружен индекс предметов, дополнительно сравниваются теги, токены предметов
            и шаблоны рецептов. Подключите MCP-сервер fixpack-mcp к ИИ-агенту, чтобы он
            проверил кандидатов и сохранил вердикты, либо примите решения вручную.
          </p>
        </div>
      ) : filtered.length === 0 && !showSimilarities && !showSuggested ? (
        <div className="empty-state">
          {rejectedCount > 0 && !showRejected
            ? "Все кандидаты отклонены ИИ — включите «Показать отклонённые ИИ»."
            : "Нет групп с выбранными фильтрами."}
        </div>
      ) : (
        <div className="overlap-list">
          {filtered.map((overlap) => {
            const candidateId = `rule:${overlap.category}`;
            return (
              <article key={overlap.category} className="overlap-card">
                <div className="overlap-header">
                  <div>
                    <h3>{overlap.label}</h3>
                    <div className="mono muted">{overlap.category}</div>
                  </div>
                  <span className={`chip confidence-${overlap.confidence}`}>
                    {overlapConfidenceLabels[overlap.confidence] ?? overlap.confidence}
                  </span>
                </div>
                <p className="overlap-reason">{overlap.reason}</p>
                <p className="overlap-reason">
                  <strong>Рекомендация:</strong> {overlap.recommendation}
                </p>
                <AiVerdictRow ai={overlap.ai} />
                <DecisionControls
                  candidateId={candidateId}
                  current={overlap.ai}
                  pendingCandidate={pendingCandidate}
                  onDecide={handleDecide}
                />
                <div className="overlap-mods">
                  {overlap.mods.map((mod) => (
                    <button
                      key={mod.key}
                      type="button"
                      className="mod-link"
                      onClick={() => onSelectMod(mod.key)}
                    >
                      {mod.name} <span className="mono muted">{mod.modId}</span>
                    </button>
                  ))}
                </div>
              </article>
            );
          })}
          {showSuggested && (
            <>
              <h3 className="overlap-section-title">Предложено ИИ</h3>
              <p className="muted overlap-section-note">
                Пары, которых не было в правилах и Jaccard. Требуют проверки пользователем.
              </p>
              {filteredSuggested.map((item) => (
                <article
                  key={`ai:${item.mods.map((mod) => mod.modId).join(":")}`}
                  className="overlap-card"
                >
                  <div className="overlap-header">
                    <div>
                      <h3>{item.mods.map((mod) => mod.name).join(" и ")}</h3>
                      <div className="mono muted">
                        {item.mods.map((mod) => mod.modId).join(" / ")}
                      </div>
                    </div>
                    <div className="overlap-badges">
                      <span className="chip">{verdictLabel(item.verdict, "ai")}</span>
                      <span className={`chip confidence-${item.confidence}`}>
                        {overlapConfidenceLabels[item.confidence] ?? item.confidence}
                      </span>
                    </div>
                  </div>
                  <p className="overlap-reason">{item.reason || "Обоснование не указано."}</p>
                  <p className="overlap-reason">
                    <strong>Рекомендация:</strong> {item.recommendation}
                  </p>
                  {item.category && <div className="muted">Категория: {item.category}</div>}
                  <div className="overlap-mods">
                    {item.mods.map((mod) => (
                      <button
                        key={mod.key}
                        type="button"
                        className="mod-link"
                        onClick={() => onSelectMod(mod.key)}
                      >
                        {mod.name} <span className="mono muted">{mod.modId}</span>
                      </button>
                    ))}
                  </div>
                </article>
              ))}
            </>
          )}
          {showSimilarities && (
            <>
              <h3 className="overlap-section-title">Пересечения по данным индекса</h3>
              <p className="muted overlap-section-note">
                Пары модов с похожими тегами, названиями предметов или шаблонами рецептов.
                Сильное совпадение одного сигнала — средняя уверенность, пересечение двух и
                более слабых сигналов — низкая. Это эвристика по снимку индекса, а не ошибка
                сборки.
              </p>
              {filteredSimilarities.map((similarity) => {
                const candidateId = similarityCandidateId(similarity);
                return (
                  <article
                    key={similarity.mods.map((mod) => mod.modId).join(":")}
                    className="overlap-card"
                  >
                    <div className="overlap-header">
                      <div>
                        <h3>{similarity.mods.map((mod) => mod.name).join(" и ")}</h3>
                        <div className="mono muted">
                          {similarity.mods.map((mod) => mod.modId).join(" / ")}
                        </div>
                      </div>
                      <div className="overlap-badges">
                        <span className="chip">
                          Сходство {Math.round(similarity.score * 100)}%
                        </span>
                        <span className={`chip confidence-${similarity.confidence}`}>
                          {overlapConfidenceLabels[similarity.confidence] ??
                            similarity.confidence}
                        </span>
                      </div>
                    </div>
                    <p className="overlap-reason">{similarity.reason}</p>
                    <p className="overlap-reason">
                      <strong>Рекомендация:</strong> {similarity.recommendation}
                    </p>
                    <AiVerdictRow ai={similarity.ai} />
                    {candidateId && (
                      <DecisionControls
                        candidateId={candidateId}
                        current={similarity.ai}
                        pendingCandidate={pendingCandidate}
                        onDecide={handleDecide}
                      />
                    )}
                    <div className="overlap-mods">
                      {similarity.mods.map((mod) => (
                        <button
                          key={mod.key}
                          type="button"
                          className="mod-link"
                          onClick={() => onSelectMod(mod.key)}
                        >
                          {mod.name} <span className="mono muted">{mod.modId}</span>
                        </button>
                      ))}
                    </div>
                  </article>
                );
              })}
            </>
          )}
        </div>
      )}
    </div>
  );
}

function AiVerdictRow({ ai }: { ai: AiVerdict | null }) {
  if (!ai) {
    return null;
  }
  // `different` verdicts stay hidden by default; the parent toggles them.
  return (
    <div
      className={`overlap-ai ${isRejected(ai) ? "rejected" : ""} ${
        ai.source === "user" ? "manual" : ""
      }`}
    >
      <span className="chip">{verdictLabel(ai.verdict, ai.source)}</span>
      {ai.reason && <span className="overlap-reason">{ai.reason}</span>}
      {ai.category && <span className="muted">Категория: {ai.category}</span>}
    </div>
  );
}

function DecisionControls({
  candidateId,
  current,
  pendingCandidate,
  onDecide,
}: {
  candidateId: string;
  current: AiVerdict | null;
  pendingCandidate: string | null;
  onDecide: (candidateId: string, verdict: ReviewVerdict | null) => Promise<void>;
}) {
  const busy = pendingCandidate !== null;
  const isPending = pendingCandidate === candidateId;
  return (
    <div className="overlap-decision" role="group" aria-label="Решение пользователя">
      <span className="muted">{isPending ? "Сохранение…" : "Ваше решение:"}</span>
      {VERDICT_OPTIONS.map((option) => {
        const active = current?.source === "user" && current.verdict === option.id;
        return (
          <button
            key={option.id}
            type="button"
            className={`btn ${active ? "active" : ""}`}
            disabled={busy}
            onClick={() => onDecide(candidateId, option.id)}
          >
            {option.label}
          </button>
        );
      })}
      {current?.source === "user" && (
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={() => onDecide(candidateId, null)}
        >
          Сбросить
        </button>
      )}
    </div>
  );
}
