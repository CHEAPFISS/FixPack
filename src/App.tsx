import { useMemo, useState } from "react";

import {
  analyzePack,
  exportReport,
  pickIndexFile,
  pickPackDirectory,
  saveOverlapDecision,
} from "./lib/ipc";
import { buildReport } from "./lib/report";
import type { PackAnalysis, ReviewVerdict } from "./lib/types";
import { IssuesTab } from "./components/IssuesTab";
import { ItemsTab } from "./components/ItemsTab";
import { ModDetails } from "./components/ModDetails";
import { ModGraph } from "./components/ModGraph";
import { ModsTab } from "./components/ModsTab";
import { OverlapsTab } from "./components/OverlapsTab";
import { PackHeader } from "./components/PackHeader";
import { QuestsTab } from "./components/QuestsTab";
import { Welcome } from "./components/Welcome";

type Tab = "graph" | "mods" | "items" | "overlaps" | "quests" | "issues";

const TABS: Array<{ id: Tab; label: string }> = [
  { id: "graph", label: "Граф" },
  { id: "mods", label: "Моды" },
  { id: "items", label: "Предметы" },
  { id: "overlaps", label: "Повторы" },
  { id: "quests", label: "Квесты" },
  { id: "issues", label: "Проблемы" },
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
      setLoading(true);
      setError(null);
      setIndexOverride(null);
      const result = await analyzePack(directory);
      setAnalysis(result);
      setTab("graph");
      setSelectedKey(null);
    } catch (caught) {
      setError(describeError(caught));
    } finally {
      setLoading(false);
    }
  }

  async function handleExport() {
    if (!analysis) {
      return;
    }
    setStatusMessage(null);
    try {
      const report = buildReport(analysis);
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
      setStatusMessage("Сборка обновлена");
    } catch (caught) {
      setError(describeError(caught));
    } finally {
      setLoading(false);
    }
  }

  if (!analysis) {
    return <Welcome loading={loading} error={error} onPick={handlePick} />;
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
        </section>
        {selectedMod && tab !== "quests" && (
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
