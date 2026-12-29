import {
  dependencyKindLabels,
  environmentLabels,
  issueKindLabels,
  loaderLabels,
  modStatusLabels,
} from "../lib/format";
import type { DependencyView, Issue, ModNode } from "../lib/types";

interface ModDetailsProps {
  mod: ModNode;
  modsByKey: Map<string, ModNode>;
  issues: Issue[];
  onClose: () => void;
  onSelectMod: (key: string) => void;
}

/** Shows one mod with its dependencies, versions and related issues. */
export function ModDetails({
  mod,
  modsByKey,
  issues,
  onClose,
  onSelectMod,
}: ModDetailsProps) {
  const relatedIssues = issues.filter((issue) => issue.modKeys.includes(mod.key));
  const environmentLabel =
    mod.environment && mod.environment !== "*"
      ? (environmentLabels[mod.environment] ?? mod.environment)
      : null;

  return (
    <aside className="details-panel">
      <div className="details-head">
        <div>
          <h2>{mod.name}</h2>
          <div className="details-sub">
            <span className="mono">{mod.modId}</span>
            <span className="mono">{mod.version}</span>
          </div>
        </div>
        <button type="button" className="icon-btn" onClick={onClose} aria-label="Закрыть карточку">
          ×
        </button>
      </div>

      <div className="details-section">
        <div className="detail-row">
          <span>Статус</span>
          <span className={`status-pill status-${mod.status}`}>{modStatusLabels[mod.status]}</span>
        </div>
        <div className="detail-row">
          <span>Загрузчик</span>
          <span>{loaderLabels[mod.loader]}</span>
        </div>
        {environmentLabel && (
          <div className="detail-row">
            <span>Среда</span>
            <span>{environmentLabel}</span>
          </div>
        )}
        <div className="detail-row">
          <span>Файл</span>
          <span className="mono wrap">{mod.fileName}</span>
        </div>
        {mod.authors.length > 0 && (
          <div className="detail-row">
            <span>Авторы</span>
            <span>{mod.authors.join(", ")}</span>
          </div>
        )}
        {mod.provides.length > 0 && (
          <div className="detail-row">
            <span>Предоставляет</span>
            <span className="mono">{mod.provides.join(", ")}</span>
          </div>
        )}
      </div>

      {mod.description && <p className="details-description">{mod.description}</p>}

      {relatedIssues.length > 0 && (
        <div className="details-section">
          <h3>Проблемы мода</h3>
          <ul className="details-issues">
            {relatedIssues.map((issue, index) => (
              <li key={`${issue.kind}:${index}`} className={`severity-${issue.severity}`}>
                <span className="issue-kind">{issueKindLabels[issue.kind]}</span>
                {issue.message}
              </li>
            ))}
          </ul>
        </div>
      )}

      <div className="details-section">
        <h3>Зависимости ({mod.dependencies.length})</h3>
        {mod.dependencies.length === 0 ? (
          <div className="muted">Зависимостей нет.</div>
        ) : (
          <ul className="deps-list">
            {mod.dependencies.map((dep, index) => (
              <DependencyRow
                key={`${dep.modId}:${dep.kind}:${index}`}
                dep={dep}
                modsByKey={modsByKey}
                onSelectMod={onSelectMod}
              />
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

interface DependencyRowProps {
  dep: DependencyView;
  modsByKey: Map<string, ModNode>;
  onSelectMod: (key: string) => void;
}

function DependencyRow({ dep, modsByKey, onSelectMod }: DependencyRowProps) {
  const target = dep.target ? modsByKey.get(dep.target) : undefined;
  const stateClass =
    dep.satisfied === true ? "ok" : dep.satisfied === false ? "bad" : "unknown";
  const stateText =
    dep.satisfied === true
      ? "ок"
      : dep.satisfied === false
        ? "не подходит"
        : dep.builtin || dep.bundled
          ? "не проверено"
          : "не установлен";

  return (
    <li className={`dep-row kind-${dep.kind} dep-${stateClass}`}>
      <div className="dep-main">
        <span className={`kind-badge kind-${dep.kind}`}>{dependencyKindLabels[dep.kind]}</span>
        {target && dep.target && !dep.bundled ? (
          <button
            type="button"
            className="mod-link"
            onClick={() => onSelectMod(dep.target as string)}
          >
            {target.name}
          </button>
        ) : (
          <span className="mono">{dep.modId}</span>
        )}
        <span className="dep-state">{stateText}</span>
      </div>
      <div className="dep-range mono">{dep.versionRange}</div>
      {dep.bundled && (
        <div className="dep-bundled">
          Вложенный мод{" "}
          <span className="mono">
            {dep.bundled.modId} {dep.bundled.version}
          </span>
          {target && dep.target && (
            <>
              {" "}
              · в{" "}
              <button
                type="button"
                className="mod-link"
                onClick={() => onSelectMod(dep.target as string)}
              >
                {target.name}
              </button>
            </>
          )}
        </div>
      )}
    </li>
  );
}
