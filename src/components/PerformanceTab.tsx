import { useMemo, useState } from "react";

import {
  ambientOcclusionLabel,
  booleanSettingLabel,
  cloudsSettingLabel,
  formatBytes,
  formatDuration,
  formatMs,
  formatPercent,
  formatTimestamp,
  formatTps,
  graphicsModeLabel,
  hotspotSourceLabel,
  isModHotspotSource,
  modShareSourceLabel,
  numberSettingLabel,
  particlesSettingLabel,
  performanceCategoryLabels,
  performancePriorityLabels,
  sparkPlatformTypeLabel,
} from "../lib/format";
import type {
  Hotspot,
  ModShare,
  PerformanceCategory,
  PerformanceFinding,
  PerformancePriority,
  PerformanceReport,
  SparkMsptStats,
  SparkProfileSummary,
} from "../lib/types";

interface PerformanceTabProps {
  packPath: string;
  report: PerformanceReport | null;
  loading: boolean;
  error: string | null;
  onAnalyze: () => void;
  onSelectMod: (modId: string) => void;
  sparkSummary: SparkProfileSummary | null;
  sparkLoading: boolean;
  sparkError: string | null;
  onPickSparkProfile: () => void;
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
  sparkSummary,
  sparkLoading,
  sparkError,
  onPickSparkProfile,
}: PerformanceTabProps) {
  const [priorityFilter, setPriorityFilter] = useState<PriorityFilter>("all");
  const [categoryFilter, setCategoryFilter] = useState<CategoryFilter>("all");
  const sparkCorrelated = useMemo(
    () =>
      new Set(
        (sparkSummary?.correlatedMods ?? []).map((modId) => modId.toLowerCase()),
      ),
    [sparkSummary],
  );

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
                  sparkCorrelated={sparkCorrelated}
                  onSelectMod={onSelectMod}
                />
              ))}
            </div>
          )}
        </>
      )}

      <SparkSection
        summary={sparkSummary}
        loading={sparkLoading}
        error={sparkError}
        onPick={onPickSparkProfile}
        onSelectMod={onSelectMod}
      />
    </div>
  );
}

function FindingCard({
  finding,
  sparkCorrelated,
  onSelectMod,
}: {
  finding: PerformanceFinding;
  sparkCorrelated: Set<string>;
  onSelectMod: (modId: string) => void;
}) {
  const hasChange =
    finding.currentValue !== null || finding.suggestedValue !== null;
  const sparkLinked = finding.modIds.some((modId) =>
    sparkCorrelated.has(modId.toLowerCase()),
  );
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
        {sparkLinked && (
          <span
            className="spark-linked"
            title="Мод из этого правила есть в загруженном Spark-профиле"
          >
            есть в Spark-профиле
          </span>
        )}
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

const SHARE_SPECIAL_SOURCES = new Set(["minecraft", "loader", "system", "unknown"]);

function clampPercent(value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.max(0, Math.min(100, value));
}

function msptStatsText(stats: SparkMsptStats | null | undefined): string {
  if (!stats) {
    return "—";
  }
  return [
    `среднее ${formatMs(stats.mean)}`,
    `медиана ${formatMs(stats.median)}`,
    `95% ${formatMs(stats.percentile95)}`,
    `макс ${formatMs(stats.max)}`,
    `мин ${formatMs(stats.min)}`,
  ].join(", ");
}

function SparkSection({
  summary,
  loading,
  error,
  onPick,
  onSelectMod,
}: {
  summary: SparkProfileSummary | null;
  loading: boolean;
  error: string | null;
  onPick: () => void;
  onSelectMod: (modId: string) => void;
}) {
  return (
    <section className="performance-spark">
      <div className="spark-head">
        <div>
          <h4>Spark-профиль</h4>
          <p className="muted">
            Полный JSON-экспорт из{" "}
            <code>spark.lucko.me/&lt;код&gt;?raw=1&amp;full=1</code>. Файл обрабатывается
            локально и не изменяется. Spark не измеряет FPS: клиентский профиль показывает
            горячие точки потоков клиента, включая рендер-поток.
          </p>
        </div>
        <button type="button" className="btn" disabled={loading} onClick={onPick}>
          {loading ? "Разбор…" : summary ? "Другой профиль…" : "Выбрать профиль Spark…"}
        </button>
      </div>

      {error && (
        <div className="spark-error error-text" role="alert">
          {error}
        </div>
      )}

      {!summary && !loading && !error && (
        <p className="muted spark-empty">
          Профиль не загружен. Экспортируйте JSON:{" "}
          <code>spark.lucko.me/&lt;код&gt;?raw=1&amp;full=1</code>.
        </p>
      )}

      {summary && <SparkSummaryView summary={summary} onSelectMod={onSelectMod} />}
    </section>
  );
}

function SparkSummaryView({
  summary,
  onSelectMod,
}: {
  summary: SparkProfileSummary;
  onSelectMod: (modId: string) => void;
}) {
  const { platform } = summary;
  const platformMeta = [platform.name, platform.version, platform.brand].filter(
    (value): value is string => Boolean(value && value.trim().length > 0),
  );
  const summaryRows: Array<[string, string]> = [
    ["Платформа", sparkPlatformTypeLabel(platform.platformType)],
    ["Имя / версия", platformMeta.length > 0 ? platformMeta.join(" · ") : "—"],
    ["Minecraft", platform.minecraftVersion ?? "—"],
    ["Spark", platform.sparkVersion !== null ? `v${platform.sparkVersion}` : "—"],
    ["Начало", formatTimestamp(summary.startTime)],
    ["Конец", formatTimestamp(summary.endTime)],
    ["Длительность", formatDuration(summary.durationMs)],
    ["Интервал", formatMs(summary.interval)],
    ["Тиков", numberSettingLabel(summary.numberOfTicks)],
  ];
  const hasServerMetrics = Boolean(summary.tps || summary.mspt || summary.memory);

  return (
    <>
      <div className="performance-config-grid spark-summary-grid">
        {summaryRows.map(([label, value]) => (
          <div className="performance-config-item" key={label}>
            <span className="performance-config-label">{label}</span>
            <span className="performance-config-value">{value}</span>
          </div>
        ))}
      </div>

      <div className="spark-block">
        <h5>Метрики сервера</h5>
        <p className="muted spark-note">
          TPS и MSPT — метрики серверного тика; в клиентском профиле они относятся к
          встроенному серверу и могут отсутствовать.
        </p>
        {!hasServerMetrics ? (
          <p className="muted">TPS/MSPT/память в профиле отсутствуют.</p>
        ) : (
          <div className="spark-metrics">
            {summary.tps && (
              <div className="spark-metric-row">
                <span className="performance-config-label">TPS</span>
                <span>
                  1 мин: {formatTps(summary.tps.last1m)} · 5 мин:{" "}
                  {formatTps(summary.tps.last5m)} · 15 мин: {formatTps(summary.tps.last15m)}
                </span>
              </div>
            )}
            {summary.mspt && (
              <>
                <div className="spark-metric-row">
                  <span className="performance-config-label">MSPT, 1 мин</span>
                  <span>{msptStatsText(summary.mspt.last1m)}</span>
                </div>
                <div className="spark-metric-row">
                  <span className="performance-config-label">MSPT, 5 мин</span>
                  <span>{msptStatsText(summary.mspt.last5m)}</span>
                </div>
              </>
            )}
            {summary.memory && (
              <div className="spark-metric-row">
                <span className="performance-config-label">Память (heap)</span>
                <span>
                  {formatBytes(summary.memory.heapUsed)} из{" "}
                  {formatBytes(summary.memory.heapMax)}
                </span>
              </div>
            )}
          </div>
        )}
      </div>

      <div className="spark-block">
        <h5>Горячие точки</h5>
        {summary.hotspots.length === 0 ? (
          <p className="muted">Горячих точек нет: профиль не содержит рабочих кадров.</p>
        ) : (
          <div className="spark-table-wrap">
            <table className="spark-table">
              <thead>
                <tr>
                  <th>#</th>
                  <th>Класс#метод:строка</th>
                  <th>Источник</th>
                  <th className="num">Self, мс</th>
                  <th className="num">Total, мс</th>
                  <th>Доля</th>
                </tr>
              </thead>
              <tbody>
                {summary.hotspots.map((hotspot, index) => (
                  <HotspotRow
                    key={`${hotspot.className}:${hotspot.methodName}:${hotspot.lineNumber ?? ""}`}
                    index={index}
                    hotspot={hotspot}
                    onSelectMod={onSelectMod}
                  />
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>

      {summary.modShare.length > 0 && (
        <div className="spark-block">
          <h5>Доля по модам</h5>
          <div className="spark-shares">
            {summary.modShare.map((share) => (
              <ModShareRow
                key={share.sourceId}
                share={share}
                onSelectMod={onSelectMod}
              />
            ))}
          </div>
        </div>
      )}

      {summary.correlatedMods.length > 0 && (
        <div className="spark-block">
          <h5>Связанные моды сборки</h5>
          <div className="performance-mods">
            {summary.correlatedMods.map((modId) => (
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
        </div>
      )}

      {summary.windows.length > 0 && (
        <div className="spark-block">
          <h5>Окна времени</h5>
          <div className="spark-table-wrap">
            <table className="spark-table spark-windows">
              <thead>
                <tr>
                  <th>Окно</th>
                  <th className="num">Тики</th>
                  <th className="num">TPS</th>
                  <th className="num">MSPT медиана</th>
                  <th className="num">MSPT макс</th>
                  <th className="num">CPU процесс</th>
                  <th className="num">CPU система</th>
                  <th className="num">Длительность</th>
                </tr>
              </thead>
              <tbody>
                {summary.windows.map((window) => (
                  <tr key={window.window}>
                    <td className="mono">{window.window}</td>
                    <td className="num">{numberSettingLabel(window.ticks)}</td>
                    <td className="num">{formatTps(window.tps)}</td>
                    <td className="num">{formatMs(window.msptMedian)}</td>
                    <td className="num">{formatMs(window.msptMax)}</td>
                    <td className="num">{window.cpuProcess === null ? "—" : `${window.cpuProcess.toFixed(2)}`}</td>
                    <td className="num">{window.cpuSystem === null ? "—" : `${window.cpuSystem.toFixed(2)}`}</td>
                    <td className="num">{formatDuration(window.durationMs)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </>
  );
}

function HotspotRow({
  index,
  hotspot,
  onSelectMod,
}: {
  index: number;
  hotspot: Hotspot;
  onSelectMod: (modId: string) => void;
}) {
  const location = `${hotspot.className}#${hotspot.methodName}${
    hotspot.lineNumber !== null ? `:${hotspot.lineNumber}` : ""
  }`;
  const modSource = isModHotspotSource(hotspot.source) ? hotspot.source.mod : null;
  return (
    <tr>
      <td className="num">{index + 1}</td>
      <td className="mono spark-location">{location}</td>
      <td>
        {modSource ? (
          <button
            type="button"
            className="mod-link"
            title={modSource.id}
            onClick={() => onSelectMod(modSource.id)}
          >
            {modSource.label || modSource.id}
          </button>
        ) : (
          hotspotSourceLabel(hotspot.source)
        )}
      </td>
      <td className="num">{formatMs(hotspot.selfMs)}</td>
      <td className="num">{formatMs(hotspot.totalMs)}</td>
      <td>
        <PercentBar percent={hotspot.percent} />
      </td>
    </tr>
  );
}

function ModShareRow({
  share,
  onSelectMod,
}: {
  share: ModShare;
  onSelectMod: (modId: string) => void;
}) {
  const isMod = !SHARE_SPECIAL_SOURCES.has(share.sourceId);
  const label = modShareSourceLabel(share);
  return (
    <div className="spark-share-row">
      <div className="spark-share-head">
        {isMod ? (
          <button
            type="button"
            className="mod-link"
            title={share.sourceId}
            onClick={() => onSelectMod(share.sourceId)}
          >
            {label}
          </button>
        ) : (
          <span>{label}</span>
        )}
        <span className="muted">
          {formatMs(share.totalSelfMs)} · {formatPercent(share.percent)}
        </span>
      </div>
      <div className="hotspot-bar-track">
        <div
          className="hotspot-bar-fill"
          style={{ width: `${clampPercent(share.percent)}%` }}
        />
      </div>
    </div>
  );
}

function PercentBar({ percent }: { percent: number }) {
  return (
    <div className="hotspot-percent">
      <div className="hotspot-bar-track">
        <div
          className="hotspot-bar-fill"
          style={{ width: `${clampPercent(percent)}%` }}
        />
      </div>
      <span className="num">{formatPercent(percent)}</span>
    </div>
  );
}
