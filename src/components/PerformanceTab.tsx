import { useMemo, useState } from "react";

import {
  ambientOcclusionLabel,
  booleanSettingLabel,
  cloudsSettingLabel,
  graphicsModeLabel,
  numberSettingLabel,
  particlesSettingLabel,
  performanceCategoryLabels,
  performancePriorityLabels,
} from "../lib/format";
import type {
  PerformanceCategory,
  PerformanceFinding,
  PerformancePriority,
  PerformanceReport,
} from "../lib/types";

interface PerformanceTabProps {
  packPath: string;
  report: PerformanceReport | null;
  loading: boolean;
  error: string | null;
  onAnalyze: () => void;
  onSelectMod: (modId: string) => void;
}

type PriorityFilter = "all" | PerformancePriority;
type CategoryFilter = "all" | PerformanceCategory;

const PRIORITY_FILTERS: Array<{ id: PriorityFilter; label: string }> = [
  { id: "all", label: "Все" },
  { id: "high", label: performancePriorityLabels.high },
  { id: "medium", label: performancePriorityLabels.medium },
  { id: "low", label: performancePriorityLabels.low },
];

const CATEGORY_FILTERS: CategoryFilter[] = [
  "all",
  "rendering",
  "mods",
  "config",
  "shaders",
];

const PRIORITY_ORDER: Record<PerformancePriority, number> = {
  high: 0,
  medium: 1,
  low: 2,
};

function priorityClass(priority: PerformancePriority): string {
  return `performance-priority-${priority}`;
}

function configRows(report: PerformanceReport) {
  const config = report.config;
  const shaderPacks = config.shaderPacks.filter((name) => name.trim().length > 0);
  return [
    ["Дистанция прорисовки", numberSettingLabel(config.renderDistance)],
    ["Дистанция симуляции", numberSettingLabel(config.simulationDistance)],
    ["Графика", graphicsModeLabel(config.graphics)],
    ["Частицы", particlesSettingLabel(config.particles)],
    ["Тени сущностей", booleanSettingLabel(config.entityShadows)],
    ["VSync", booleanSettingLabel(config.vsync)],
    ["Лимит FPS", numberSettingLabel(config.maxFps)],
    ["Mipmap", numberSettingLabel(config.mipmapLevels)],
    ["Смешивание биомов", numberSettingLabel(config.biomeBlendRadius)],
    ["Облака", cloudsSettingLabel(config.clouds)],
    ["Сглаженное освещение", ambientOcclusionLabel(config.ambientOcclusion)],
    ["Шейдер-паки", shaderPacks.length > 0 ? shaderPacks.join(", ") : "—"],
  ];
}

export function PerformanceTab({
  packPath,
  report,
  loading,
  error,
  onAnalyze,
  onSelectMod,
}: PerformanceTabProps) {
  const [priorityFilter, setPriorityFilter] = useState<PriorityFilter>("all");
  const [categoryFilter, setCategoryFilter] = useState<CategoryFilter>("all");

  const filtered = useMemo(() => {
    if (!report) {
      return [];
    }
    return report.findings
      .filter(
        (finding) =>
          (priorityFilter === "all" || finding.priority === priorityFilter) &&
          (categoryFilter === "all" || finding.category === categoryFilter),
      )
      .sort(
        (a, b) =>
          PRIORITY_ORDER[a.priority] - PRIORITY_ORDER[b.priority] ||
          a.ruleId.localeCompare(b.ruleId) ||
          a.message.localeCompare(b.message, "ru"),
      );
  }, [report, priorityFilter, categoryFilter]);

  if (!packPath) {
    return (
      <div className="performance-tab">
        <div className="empty-state">Откройте сборку, чтобы выполнить анализ производительности.</div>
      </div>
    );
  }

  const configWarnings = report?.configWarnings ?? [];

  return (
    <div className="performance-tab">
      <div className="performance-header">
        <div>
          <h3>Производительность</h3>
          <p className="muted">
            Статические рекомендации по модам и клиентским настройкам. Файлы не изменяются —
            только чтение.
          </p>
        </div>
        <button type="button" className="btn primary" disabled={loading} onClick={onAnalyze}>
          {loading ? "Анализ…" : "Анализировать"}
        </button>
      </div>

      {error && (
        <div className="performance-error error-text" role="alert">
          {error}
        </div>
      )}

      {!report && !loading && !error && (
        <div className="empty-panel">
          <h3>Анализ ещё не выполнялся</h3>
          <p>
            Нажмите «Анализировать», чтобы проверить установленные моды,{" "}
            <code>options.txt</code> и папку <code>shaderpacks</code>. Это только чтение:
            файлы сборки не изменяются.
          </p>
          <button type="button" className="btn primary" onClick={onAnalyze}>
            Анализировать
          </button>
        </div>
      )}

      {report && (
        <>
          {configWarnings.length > 0 && (
            <div className="performance-warnings" role="status">
              <strong>Предупреждения конфигурации</strong>
              <ul>
                {configWarnings.map((warning, index) => (
                  <li key={`${warning}:${index}`}>{warning}</li>
                ))}
              </ul>
            </div>
          )}

          <section className="performance-section">
            <h4>Сводка конфигурации</h4>
            <div className="performance-config-grid">
              {configRows(report).map(([label, value]) => (
                <div className="performance-config-item" key={label}>
                  <span className="performance-config-label">{label}</span>
                  <span className="performance-config-value">{value}</span>
                </div>
              ))}
            </div>
          </section>

          <div className="mods-toolbar">
            <div className="filter-group">
              {PRIORITY_FILTERS.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className={`filter-chip ${priorityFilter === item.id ? "active" : ""}`}
                  onClick={() => setPriorityFilter(item.id)}
                >
                  {item.label}
                </button>
              ))}
            </div>
            <select
              className="select-input"
              aria-label="Фильтр по категории"
              value={categoryFilter}
              onChange={(event) => setCategoryFilter(event.target.value as CategoryFilter)}
            >
              {CATEGORY_FILTERS.map((category) => (
                <option key={category} value={category}>
                  {category === "all"
                    ? "Все категории"
                    : performanceCategoryLabels[category]}
                </option>
              ))}
            </select>
            <span className="graph-count">
              Показано {filtered.length} из {report.findings.length}
            </span>
          </div>

          {report.findings.length === 0 ? (
            <div className="empty-state">
              Рекомендаций нет: явных проблем в модах и прочитанных настройках не найдено.
            </div>
          ) : filtered.length === 0 ? (
            <div className="empty-state">По выбранным фильтрам рекомендаций нет.</div>
          ) : (
            <div className="performance-list">
              {filtered.map((finding, index) => (
                <FindingCard
                  key={`${finding.ruleId}:${index}`}
                  finding={finding}
                  onSelectMod={onSelectMod}
                />
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}

function FindingCard({
  finding,
  onSelectMod,
}: {
  finding: PerformanceFinding;
  onSelectMod: (modId: string) => void;
}) {
  const hasChange =
    finding.currentValue !== null || finding.suggestedValue !== null;
  return (
    <article
      className={`performance-card ${priorityClass(finding.priority)}`}
    >
      <div className="performance-card-head">
        <span className={`performance-priority-badge ${finding.priority}`}>
          {performancePriorityLabels[finding.priority]}
        </span>
        <span className="performance-category">
          {performanceCategoryLabels[finding.category]}
        </span>
        <span className="performance-rule-id mono">{finding.ruleId}</span>
      </div>
      <p className="performance-message">{finding.message}</p>
      {hasChange && (
        <div className="performance-change">
          <span>Текущее: {finding.currentValue ?? "—"}</span>
          <span className="performance-arrow">→</span>
          <span>Рекомендуемое: {finding.suggestedValue ?? "—"}</span>
        </div>
      )}
      {finding.modIds.length > 0 && (
        <div className="performance-mods">
          {finding.modIds.map((modId) => (
            <button
              key={modId}
              type="button"
              className="mod-link"
              onClick={() => onSelectMod(modId)}
            >
              {modId}
            </button>
          ))}
        </div>
      )}
    </article>
  );
}
