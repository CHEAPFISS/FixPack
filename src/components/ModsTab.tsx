import { useMemo, useState } from "react";

import { loaderShortLabels, modStatusLabels } from "../lib/format";
import type { ModNode, ModStatus } from "../lib/types";

type StatusFilter = "all" | ModStatus;

interface ModsTabProps {
  mods: ModNode[];
  selectedKey: string | null;
  onSelect: (key: string) => void;
}

const FILTERS: Array<{ id: StatusFilter; label: string }> = [
  { id: "all", label: "Все" },
  { id: "error", label: "С ошибками" },
  { id: "warning", label: "С предупреждениями" },
  { id: "ok", label: "Без проблем" },
];

/** Lists mods with search and status filter; selects a mod for details. */
export function ModsTab({ mods, selectedKey, onSelect }: ModsTabProps) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<StatusFilter>("all");

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return mods
      .filter((mod) => filter === "all" || mod.status === filter)
      .filter(
        (mod) =>
          needle.length === 0 ||
          mod.name.toLowerCase().includes(needle) ||
          mod.modId.toLowerCase().includes(needle),
      )
      .sort((a, b) => a.name.localeCompare(b.name, "ru"));
  }, [mods, query, filter]);

  return (
    <div className="mods-tab">
      <div className="mods-toolbar">
        <input
          className="search-input"
          type="search"
          placeholder="Поиск по названию или ID мода…"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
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
      </div>
      {filtered.length === 0 ? (
        <div className="empty-state">Ничего не найдено.</div>
      ) : (
        <div className="table-wrap">
          <table className="mods-table">
            <thead>
              <tr>
                <th>Мод</th>
                <th>ID</th>
                <th>Версия</th>
                <th>Загрузчик</th>
                <th>Статус</th>
              </tr>
            </thead>
            <tbody>
              {filtered.map((mod) => (
                <tr
                  key={mod.key}
                  className={selectedKey === mod.key ? "selected" : ""}
                  onClick={() => onSelect(mod.key)}
                >
                  <td>
                    <span className={`status-dot status-${mod.status}`} />
                    {mod.name}
                  </td>
                  <td className="mono">{mod.modId}</td>
                  <td className="mono">{mod.version}</td>
                  <td>{loaderShortLabels[mod.loader]}</td>
                  <td>{modStatusLabels[mod.status]}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
