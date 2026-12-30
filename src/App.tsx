import { useMemo, useState } from "react";

import {
  analyzeFps,
  analyzePack,
  analyzeSpark,
  exportReport,
  pickIndexFile,
  pickPackDirectory,
  pickSparkProfileFile,
  saveOverlapDecision,
} from "./lib/ipc";
import { buildReport } from "./lib/report";
import type {
  PackAnalysis,
  PerformanceReport,
  ReviewVerdict,
  SparkProfileSummary,
} from "./lib/types";
import { IssuesTab } from "./components/IssuesTab";
import { ItemsTab } from "./components/ItemsTab";
import { ModDetails } from "./components/ModDetails";
import { ModGraph } from "./components/ModGraph";
import { ModsTab } from "./components/ModsTab";
import { OverlapsTab } from "./components/OverlapsTab";
import { PackHeader } from "./components/PackHeader";
import { PerformanceTab } from "./components/PerformanceTab";
import { QuestsTab } from "./components/QuestsTab";
import { Welcome } from "./components/Welcome";

type Tab =
  | "graph"
  | "mods"
  | "items"
  | "overlaps"
  | "quests"
  | "issues"
  | "performance";

const TABS: Array<{ id: Tab; label: string }> = [
  { id: "graph", label: "Граф" },
  { id: "mods", label: "Моды" },
  { id: "items", label: "Предметы" },
  { id: "overlaps", label: "Повторы" },
  { id: "quests", label: "Квесты" },
  { id: "issues", label: "Проблемы" },
  { id: "performance", label: "Производительность" },
];

/**
 * App shell: picks a pack, runs analysis through IPC, switches tabs and
 * keeps the selected mod. All pack data comes from the Rust `PackAnalysis`.
 */
export default function App() {
  const [analysis, setAnalysis] = useState<PackAnalysis | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("graph");
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [showIsolated, setShowIsolated] = useState(false);
  const [indexOverride, setIndexOverride] = useState<string | null>(null);
  const [questsDirty, setQuestsDirty] = useState(false);
  const [performanceReport, setPerformanceReport] = useState<PerformanceReport | null>(null);
  const [performanceLoading, setPerformanceLoading] = useState(false);
  const [performanceError, setPerformanceError] = useState<string | null>(null);
  const [sparkSummary, setSparkSummary] = useState<SparkProfileSummary | null>(null);
  const [sparkLoading, setSparkLoading] = useState(false);
  const [sparkError, setSparkError] = useState<string | null>(null);

  const modsByKey = useMemo(
    () => new Map((analysis?.mods ?? []).map((mod) => [mod.key, mod])),
    [analysis],
  );
  const modKeysById = useMemo(() => {
    const map = new Map<string, string>();
    for (const mod of analysis?.mods ?? []) {
      if (!map.has(mod.modId)) {
        map.set(mod.modId, mod.key);
      }
    }
    return map;
  }, [analysis]);

  async function openPackDirectory(directory: string) {
    setLoading(true);
    setError(null);
    setIndexOverride(null);
    try {
      const result = await analyzePack(directory);
      setAnalysis(result);
      setPerformanceReport(null);
      setPerformanceError(null);
      setSparkSummary(null);
      setSparkError(null);
      setTab("graph");
      setSelectedKey(null);
    } catch (caught) {
      setError(describeError(caught));
    } finally {
      setLoading(false);
    }
  }

  async function handlePick() {
    if (
      questsDirty &&
      !window.confirm(
        "В книге квестов есть несохранённые изменения. Открыть другую сборку без сохранения?",
      )
    ) {
      return;
    }
    setStatusMessage(null);
    try {
      const directory = await pickPackDirectory();
      if (!directory) {
        return;
      }
      await openPackDirectory(directory);
    } catch (caught) {
      setError(describeError(caught));
    }
  }

  async function handleOpenInstalled(instancePath: string) {
    setStatusMessage(null);
    await openPackDirectory(instancePath);
  }

  async function handleExport() {
    if (!analysis) {
      return;
    }
    setStatusMessage(null);
    try {
      const report = buildReport(analysis, performanceReport, sparkSummary);
      const safeName = analysis.pack.name.replace(/[^\p{L}\p{N}_-]+/gu, "_") || "pack";
      const saved = await exportReport(
        `${safeName}-fixpack-report.md`,
        report.markdown,
        report.json,
      );
      if (saved) {
        setStatusMessage("Отчёт сохранён");
      }
    } catch (caught) {
      setError(describeError(caught));
    }
  }

  async function handleRefresh() {
    if (!analysis) {
      return;
    }
    setStatusMessage(null);
    try {
      setLoading(true);
      setError(null);
      const result = await analyzePack(analysis.pack.sourcePath, indexOverride);
      setAnalysis(result);
      setPerformanceReport(null);
      setPerformanceError(null);
      setSparkSummary(null);
      setSparkError(null);
      setStatusMessage("Сборка обновлена");
    } catch (caught) {
      setError(describeError(caught));
    } finally {
      setLoading(false);
    }
  }

  if (!analysis) {
    return (
      <Welcome
        loading={loading}
        error={error}
        onPick={handlePick}
        onOpenInstalled={(instancePath) => void handleOpenInstalled(instancePath)}
      />
    );
  }

  async function handleDecideOverlap(candidateId: string, verdict: ReviewVerdict | null) {
    if (!analysis) {
      return;
    }
    setStatusMessage(null);
    try {
      const result = await saveOverlapDecision(
        analysis.pack.sourcePath,
        indexOverride,
        candidateId,
        verdict,
      );
      setAnalysis(result);
      setStatusMessage(
        verdict === null ? "Ручное решение сброшено" : "Ручное решение сохранено",
      );
    } catch (caught) {
      setError(describeError(caught));
    }
  }

  async function handlePickIndex() {
    if (!analysis) {
      return;
    }
    setStatusMessage(null);
    try {
      const selected = await pickIndexFile();
      if (!selected) {
        return;
      }
      setLoading(true);
      setError(null);
      const result = await analyzePack(analysis.pack.sourcePath, selected);
      setIndexOverride(selected);
      setAnalysis(result);
    } catch (caught) {
      setError(describeError(caught));
    } finally {
      setLoading(false);
    }
  }

  const selectedMod = selectedKey ? (modsByKey.get(selectedKey) ?? null) : null;

  async function handleAnalyzePerformance() {
    if (!analysis) {
      return;
    }
    setPerformanceLoading(true);
    setPerformanceError(null);
    try {
      const result = await analyzeFps(analysis.pack.sourcePath);
      setPerformanceReport(result);
    } catch (caught) {
      setPerformanceError(describeError(caught));
    } finally {
      setPerformanceLoading(false);
    }
  }

  async function handlePickSparkProfile() {
    if (!analysis) {
      return;
    }
    setStatusMessage(null);
    try {
      const selected = await pickSparkProfileFile();
      if (!selected) {
        return;
      }
      setSparkLoading(true);
      setSparkError(null);
      setSparkSummary(null);
      try {
        const summary = await analyzeSpark(selected, analysis.pack.sourcePath);
        setSparkSummary(summary);
      } catch (caught) {
        setSparkError(describeError(caught));
      } finally {
        setSparkLoading(false);
      }
    } catch (caught) {
      setSparkError(describeError(caught));
    }
  }

  function handleSelectPerformanceMod(modId: string) {
    if (!analysis) {
      return;
    }
    const key =
      modKeysById.get(modId) ??
      analysis.mods.find(
        (mod) => mod.modId.toLowerCase() === modId.toLowerCase(),
      )?.key;
    if (!key) {
      return;
    }
    setSelectedKey(key);
    setTab("mods");
  }

  function handleSelectTab(nextTab: Tab) {
    if (tab === "quests" && nextTab !== "quests" && questsDirty) {
      if (
        !window.confirm(
          "В книге квестов есть несохранённые изменения. Перейти без сохранения?",
        )
      ) {
        return;
      }
    }
    setTab(nextTab);
  }

  return (
    <div className="app">
      <PackHeader
        analysis={analysis}
        loading={loading}
        statusMessage={statusMessage}
        onOpenPack={handlePick}
        onRefresh={handleRefresh}
        onExport={handleExport}
      />
      {error && (
        <div className="banner error">
          <span>{error}</span>
          <button type="button" onClick={() => setError(null)} aria-label="Закрыть">
            ×
          </button>
        </div>
      )}
      <nav className="tabbar">
        {TABS.map((item) => (
          <button
            key={item.id}
            type="button"
            className={`tab ${tab === item.id ? "active" : ""}`}
            onClick={() => handleSelectTab(item.id)}
          >
            {item.label}
            {item.id === "quests" && questsDirty && (
              <span className="tab-count">!</span>
            )}
            {item.id === "issues" && analysis.issues.length > 0 && (
              <span className={`tab-count ${analysis.summary.errorsCount > 0 ? "has-errors" : ""}`}>
                {analysis.issues.length}
              </span>
            )}
          </button>
        ))}
      </nav>
      <main className="content">
        <section className="main-pane">
          {tab === "graph" && (
            <ModGraph
              analysis={analysis}
              showIsolated={showIsolated}
              selectedKey={selectedKey}
              onToggleIsolated={() => setShowIsolated((value) => !value)}
              onSelect={setSelectedKey}
            />
          )}
          {tab === "mods" && (
            <ModsTab
              mods={analysis.mods}
              selectedKey={selectedKey}
              onSelect={setSelectedKey}
            />
          )}
          {tab === "items" && (
            <ItemsTab
              items={analysis.items}
              modKeysById={modKeysById}
              onSelectMod={setSelectedKey}
              onPickIndex={handlePickIndex}
            />
          )}
          {tab === "overlaps" && (
            <OverlapsTab
              packPath={analysis.pack.sourcePath}
              indexPath={indexOverride}
              overlaps={analysis.items.functionalOverlaps}
              indexSimilarities={analysis.items.indexSimilarities}
              suggestedOverlaps={analysis.items.suggestedOverlaps}
              reviewWarnings={analysis.items.reviewWarnings}
              onSelectMod={setSelectedKey}
              onDecideOverlap={handleDecideOverlap}
            />
          )}
          {tab === "quests" && (
            <QuestsTab
              packPath={analysis.pack.sourcePath}
              indexPath={indexOverride}
              onDirtyChange={setQuestsDirty}
            />
          )}
          {tab === "issues" && (
            <IssuesTab
              issues={analysis.issues}
              modsByKey={modsByKey}
              onSelectMod={setSelectedKey}
            />
          )}
          {tab === "performance" && (
            <PerformanceTab
              packPath={analysis.pack.sourcePath}
              report={performanceReport}
              loading={performanceLoading}
              error={performanceError}
              onAnalyze={() => void handleAnalyzePerformance()}
              onSelectMod={handleSelectPerformanceMod}
              sparkSummary={sparkSummary}
              sparkLoading={sparkLoading}
              sparkError={sparkError}
              onPickSparkProfile={() => void handlePickSparkProfile()}
            />
          )}
        </section>
        {selectedMod && tab !== "quests" && tab !== "performance" && (
          <ModDetails
            mod={selectedMod}
            modsByKey={modsByKey}
            issues={analysis.issues}
            onClose={() => setSelectedKey(null)}
            onSelectMod={setSelectedKey}
          />
        )}
      </main>
    </div>
  );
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
