import { useMemo, useState } from "react";

import { issueKindLabels } from "../lib/format";
import type { Issue, ModNode, Severity } from "../lib/types";

type SeverityFilter = "all" | Severity;

interface IssuesTabProps {
  issues: Issue[];
  modsByKey: Map<string, ModNode>;
  onSelectMod: (key: string) => void;
}

const FILTERS: Array<{ id: SeverityFilter; label: string }> = [
  { id: "all", label: "Все" },
  { id: "error", label: "Ошибки" },
  { id: "warning", label: "Предупреждения" },
];

/** Lists issues by severity and lets the user jump to the affected mod. */
export function IssuesTab({ issues, modsByKey, onSelectMod }: IssuesTabProps) {
  const [filter, setFilter] = useState<SeverityFilter>("all");

  const filtered = useMemo(
    () => issues.filter((issue) => filter === "all" || issue.severity === filter),
    [issues, filter],
  );

  if (issues.length === 0) {
    return <div className="empty-state">Проблем не найдено — зависимости и версии в порядке.</div>;
  }

  return (
    <div className="issues-tab">
      <div className="mods-toolbar">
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
        </div>
        <span className="graph-count">Показано {filtered.length} из {issues.length}</span>
      </div>
      <div className="issues-list">
        {filtered.map((issue, index) => (
          <article key={`${issue.kind}:${index}`} className={`issue-card severity-${issue.severity}`}>
            <div className="issue-head">
              <span className={`severity-badge ${issue.severity}`}>
                {issue.severity === "error" ? "Ошибка" : "Предупреждение"}
              </span>
              <span className="issue-kind">{issueKindLabels[issue.kind]}</span>
            </div>
            <p className="issue-message">{issue.message}</p>
            {issue.modKeys.length > 0 && (
              <div className="issue-mods">
                {issue.modKeys.map((key) => {
                  const mod = modsByKey.get(key);
                  if (!mod) {
                    return null;
                  }
                  return (
                    <button
                      key={key}
                      type="button"
                      className="mod-link"
                      onClick={() => onSelectMod(key)}
                    >
                      {mod.name}
                    </button>
                  );
                })}
              </div>
            )}
          </article>
        ))}
      </div>
    </div>
  );
}
