import { formatLabels, loaderLabels, plural } from "../lib/format";
import type { PackAnalysis } from "../lib/types";

interface PackHeaderProps {
  analysis: PackAnalysis;
  loading: boolean;
  statusMessage: string | null;
  onOpenPack: () => void;
  onRefresh: () => void;
  onExport: () => void;
}

/** Header with pack summary and actions: open another pack, refresh, export report. */
export function PackHeader({
  analysis,
  loading,
  statusMessage,
  onOpenPack,
  onRefresh,
  onExport,
}: PackHeaderProps) {
  const { pack, summary } = analysis;
  return (
    <header className="pack-header">
      <div className="pack-title">
        <div className="brand">FixPack</div>
        <div className="pack-title-text">
          <h1 title={pack.sourcePath}>{pack.name}</h1>
          <div className="pack-meta">
            <span className="chip">{formatLabels[pack.format]}</span>
            <span className="chip">
              {loaderLabels[pack.loader]}
              {pack.loaderVersion ? ` ${pack.loaderVersion}` : ""}
            </span>
            {pack.minecraftVersion && <span className="chip">Minecraft {pack.minecraftVersion}</span>}
            <span className="chip">
              {summary.modsCount} {plural(summary.modsCount, "мод", "мода", "модов")}
            </span>
            <span className="chip">
              {summary.edgesCount} {plural(summary.edgesCount, "связь", "связи", "связей")}
            </span>
            {summary.errorsCount > 0 && (
              <span className="chip chip-error">
                {summary.errorsCount} {plural(summary.errorsCount, "ошибка", "ошибки", "ошибок")}
              </span>
            )}
            {summary.warningsCount > 0 && (
              <span className="chip chip-warning">
                {summary.warningsCount}{" "}
                {plural(summary.warningsCount, "предупреждение", "предупреждения", "предупреждений")}
              </span>
            )}
          </div>
        </div>
      </div>
      <div className="pack-actions">
        {statusMessage && <span className="status-note">{statusMessage}</span>}
        <button
          type="button"
          className="btn"
          onClick={onRefresh}
          disabled={loading}
          title="Перечитать сборку и вердикты (например, после работы ИИ через MCP)"
        >
          {loading ? "Обновление…" : "Обновить"}
        </button>
        <button type="button" className="btn" onClick={onExport}>
          Экспорт отчёта
        </button>
        <button type="button" className="btn primary" onClick={onOpenPack} disabled={loading}>
          {loading ? "Загрузка…" : "Открыть сборку"}
        </button>
      </div>
    </header>
  );
}
