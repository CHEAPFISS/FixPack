import { useEffect, useState } from "react";

import { formatBytes } from "../lib/format";
import {
  cancelInstall,
  deleteCurseForgeApiKey,
  hasCurseForgeApiKey,
  installPack,
  pickInstallTargetDirectory,
  pickPackArchiveFile,
  saveCurseForgeApiKey,
} from "../lib/ipc";
import type {
  DownloadProgress,
  InstalledPackReport,
} from "../lib/types";

interface ImportPackProps {
  loading: boolean;
  error: string | null;
  onBack: () => void;
  onOpenInstalled: (instancePath: string) => void;
}

type Stage = "setup" | "progress" | "report";

const MAX_FAILED_FILES = 25;

const DOWNLOAD_KIND_LABELS: Record<DownloadProgress["kind"], string> = {
  started: "Скачивание",
  cached: "Из кэша",
  downloaded: "Скачано",
  failed: "Ошибка",
  cancelled: "Отменено",
};

function describeError(caught: unknown): string {
  if (typeof caught === "string") {
    return caught;
  }
  if (caught instanceof Error) {
    return caught.message;
  }
  return String(caught);
}

/** Import flow: pick archive + target, download with progress, show report. */
export function ImportPack({
  loading,
  error: externalError,
  onBack,
  onOpenInstalled,
}: ImportPackProps) {
  const [stage, setStage] = useState<Stage>("setup");
  const [archivePath, setArchivePath] = useState<string | null>(null);
  const [targetDir, setTargetDir] = useState<string | null>(null);
  const [apiKey, setApiKey] = useState("");
  const [saveKey, setSaveKey] = useState(true);
  const [keyState, setKeyState] = useState<"loading" | "present" | "absent">(
    "loading",
  );
  const [keyError, setKeyError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState<DownloadProgress | null>(null);
  const [counters, setCounters] = useState({
    downloaded: 0,
    cached: 0,
    failed: 0,
    cancelled: 0,
  });
  const [report, setReport] = useState<InstalledPackReport | null>(null);

  useEffect(() => {
    let active = true;
    hasCurseForgeApiKey()
      .then((value) => {
        if (!active) {
          return;
        }
        setKeyState(value ? "present" : "absent");
        setKeyError(null);
      })
      .catch((caught) => {
        if (!active) {
          return;
        }
        setKeyState("absent");
        setKeyError(describeError(caught));
      });
    return () => {
      active = false;
    };
  }, []);

  async function handlePickArchive() {
    setError(null);
    try {
      const selected = await pickPackArchiveFile();
      if (selected) {
        setArchivePath(selected);
      }
    } catch (caught) {
      setError(describeError(caught));
    }
  }

  async function handlePickTarget() {
    setError(null);
    try {
      const selected = await pickInstallTargetDirectory();
      if (selected) {
        setTargetDir(selected);
      }
    } catch (caught) {
      setError(describeError(caught));
    }
  }

  async function handleDeleteKey() {
    setKeyError(null);
    try {
      await deleteCurseForgeApiKey();
      setKeyState("absent");
    } catch (caught) {
      setKeyError(describeError(caught));
    }
  }

  async function handleInstall() {
    if (!archivePath || !targetDir || installing) {
      return;
    }
    setError(null);
    let sessionKey = apiKey.trim() || null;
    if (sessionKey && saveKey) {
      try {
        await saveCurseForgeApiKey(sessionKey);
        setKeyState("present");
        setApiKey("");
        sessionKey = null;
      } catch (caught) {
        setError(describeError(caught));
        return;
      }
    }
    setInstalling(true);
    setCancelling(false);
    setProgress(null);
    setCounters({ downloaded: 0, cached: 0, failed: 0, cancelled: 0 });
    setReport(null);
    setStage("progress");
    try {
      const result = await installPack(
        archivePath,
        targetDir,
        sessionKey,
        (event) => {
          setProgress(event);
          if (event.kind !== "started") {
            setCounters((previous) => {
              if (event.kind === "downloaded") {
                return { ...previous, downloaded: previous.downloaded + 1 };
              }
              if (event.kind === "cached") {
                return { ...previous, cached: previous.cached + 1 };
              }
              if (event.kind === "failed") {
                return { ...previous, failed: previous.failed + 1 };
              }
              return { ...previous, cancelled: previous.cancelled + 1 };
            });
          }
        },
      );
      setReport(result);
      setStage("report");
    } catch (caught) {
      setError(describeError(caught));
      setStage("setup");
    } finally {
      setInstalling(false);
      setCancelling(false);
    }
  }

  async function handleCancel() {
    if (cancelling) {
      return;
    }
    setCancelling(true);
    try {
      await cancelInstall();
    } catch (caught) {
      setError(describeError(caught));
      setCancelling(false);
    }
  }

  const displayedError = error ?? externalError;

  if (stage === "progress") {
    const totalFiles = progress?.totalFiles ?? 0;
    const completedFiles = progress?.completedFiles ?? 0;
    const percent =
      totalFiles > 0
        ? Math.min(100, Math.round((completedFiles / totalFiles) * 100))
        : 0;
    return (
      <div className="welcome">
        <div className="welcome-card import-card">
          <div className="welcome-logo">FixPack</div>
          <h1>Установка сборки</h1>
          <div className="import-progress-file">
            <span className="import-label">
              {progress ? DOWNLOAD_KIND_LABELS[progress.kind] : "Подготовка…"}
            </span>
            <span className="mono wrap muted">
              {progress?.path ?? "Чтение манифеста сборки…"}
            </span>
          </div>
          <div
            className="import-progress-track"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent}
          >
            <div
              className="import-progress-fill"
              style={{ width: `${percent}%` }}
            />
          </div>
          <div className="import-stats">
            <span className="chip">
              Файлов: {completedFiles} / {totalFiles}
            </span>
            <span className="chip">
              Байт: {formatBytes(progress?.downloadedBytes ?? 0)}
              {progress?.totalBytes != null
                ? ` / ${formatBytes(progress.totalBytes)}`
                : ""}
            </span>
            <span className="chip">Скачано: {counters.downloaded}</span>
            <span className="chip">Из кэша: {counters.cached}</span>
            <span className="chip">Ошибки: {counters.failed}</span>
            <span className="chip">Отменено: {counters.cancelled}</span>
          </div>
          {progress?.error && (
            <div className="import-error-text wrap">{progress.error}</div>
          )}
          {error && <div className="welcome-error">{error}</div>}
          <div className="import-actions">
            <button
              type="button"
              className="btn"
              disabled={cancelling}
              onClick={() => void handleCancel()}
            >
              {cancelling ? "Отмена…" : "Отменить установку"}
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (stage === "report" && report) {
    const failedFiles = report.files.flatMap((file) => {
      if ("projectId" in file) {
        return file.status === "failed"
          ? [{ path: file.path, reason: file.reason ?? "причина не указана" }]
          : [];
      }
      return file.status === "failed"
        ? [{ path: file.path, reason: file.reason }]
        : [];
    });
    const noModsInstalled =
      report.total > 0 &&
      report.failed + report.skippedUnsupported === report.total;
    const shownFailedFiles = failedFiles.slice(0, MAX_FAILED_FILES);
    return (
      <div className="welcome">
        <div className="welcome-card import-card">
          <div className="welcome-logo">FixPack</div>
          <h1>Установка завершена</h1>
          {noModsInstalled && (
            <div className="import-warning">
              {report.failed === 0
                ? "Ни один мод не установлен: все файлы сборки пропущены как неподдерживаемые (например, серверные моды)."
                : "Ни один мод не установлен — проверьте ключ/сеть."}
            </div>
          )}
          <div className="import-report-meta">
            <div className="import-report-line">
              <span className="import-label">Сборка</span>
              <span>
                {report.packName} {report.packVersion}
              </span>
            </div>
            <div className="import-report-line">
              <span className="import-label">Инстанс</span>
              <span className="mono wrap">{report.instancePath}</span>
            </div>
          </div>
          <div className="import-stats">
            <span className="chip">Всего: {report.total}</span>
            <span className="chip">Скачано: {report.downloaded}</span>
            <span className="chip">Из кэша: {report.cached}</span>
            {report.skippedUnsupported > 0 && (
              <span className="chip">
                Пропущено: {report.skippedUnsupported}
              </span>
            )}
            <span className="chip">Ошибки: {report.failed}</span>
            <span className="chip">Отменено: {report.cancelled}</span>
            {report.optional > 0 && (
              <span className="chip">Опциональных: {report.optional}</span>
            )}
            <span className="chip">
              Overrides: {report.overridesFiles} ·{" "}
              {formatBytes(report.overridesBytes)}
            </span>
          </div>
          {failedFiles.length > 0 && (
            <div className="import-failed">
              <strong>Не удалось установить файлы ({failedFiles.length})</strong>
              <ul>
                {shownFailedFiles.map((file, index) => (
                  <li key={`${file.path}:${index}`}>
                    <span className="mono wrap">{file.path}</span>
                    <span className="reason wrap">{file.reason}</span>
                  </li>
                ))}
                {failedFiles.length > MAX_FAILED_FILES && (
                  <li className="import-failed-more muted">
                    …и ещё {failedFiles.length - MAX_FAILED_FILES}
                  </li>
                )}
              </ul>
            </div>
          )}
          {displayedError && (
            <div className="welcome-error">{displayedError}</div>
          )}
          <div className="import-actions">
            <button
              type="button"
              className="btn"
              disabled={loading}
              onClick={onBack}
            >
              Назад
            </button>
            <button
              type="button"
              className="btn primary big"
              disabled={loading}
              onClick={() => onOpenInstalled(report.instancePath)}
            >
              {loading ? "Открываем…" : "Открыть сборку"}
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="welcome">
      <div className="welcome-card import-card">
        <div className="welcome-logo">FixPack</div>
        <h1>Импорт сборки</h1>
        <p>
          Установите сборку Modrinth (.mrpack) или CurseForge (.zip) в новый или
          пустой инстанс: FixPack скачает моды, распакует overrides и создаст
          mmc-pack.json.
        </p>
        <div className="import-field">
          <span className="import-label">Архив сборки</span>
          <div className="import-picker">
            <span className="mono wrap">
              {archivePath ?? "Архив не выбран"}
            </span>
            <button
              type="button"
              className="btn"
              disabled={installing}
              onClick={() => void handlePickArchive()}
            >
              Выбрать архив…
            </button>
          </div>
        </div>
        <div className="import-field">
          <span className="import-label">Папка установки</span>
          <div className="import-picker">
            <span className="mono wrap">{targetDir ?? "Папка не выбрана"}</span>
            <button
              type="button"
              className="btn"
              disabled={installing}
              onClick={() => void handlePickTarget()}
            >
              Выбрать папку…
            </button>
          </div>
          <div className="welcome-hint import-hint-inline">
            Папка должна быть новой или пустой: в неё будут записаны mmc-pack.json,
            instance.cfg и minecraft/ (моды, конфиги, overrides).
          </div>
        </div>
        <div className="import-field">
          <span className="import-label">Ключ CurseForge API (необязательно)</span>
          {keyState === "loading" ? (
            <span className="muted">Проверка ключа…</span>
          ) : keyState === "present" ? (
            <div className="import-picker">
              <span className="muted">
                Ключ сохранён в системном хранилище.
              </span>
              <button
                type="button"
                className="btn"
                disabled={installing}
                onClick={() => void handleDeleteKey()}
              >
                Удалить ключ
              </button>
            </div>
          ) : (
            <>
              <input
                type="password"
                className="import-key-input"
                value={apiKey}
                onChange={(event) => setApiKey(event.target.value)}
                placeholder="Ключ CurseForge for Studios"
                autoComplete="off"
                disabled={installing}
              />
              <label className="import-check">
                <input
                  type="checkbox"
                  checked={saveKey}
                  onChange={(event) => setSaveKey(event.target.checked)}
                  disabled={installing}
                />
                Сохранить в системное хранилище ключей (keyring)
              </label>
            </>
          )}
          {keyError && <div className="error-text wrap">{keyError}</div>}
          <div className="welcome-hint import-hint-inline">
            Ключ нужен только для архивов CurseForge (скачивание модов через API
            CurseForge). Для .mrpack поле можно оставить пустым. Ключ не
            записывается в файлы.
          </div>
        </div>
        {displayedError && <div className="welcome-error">{displayedError}</div>}
        <div className="import-actions">
          <button
            type="button"
            className="btn"
            disabled={installing}
            onClick={onBack}
          >
            Назад
          </button>
          <button
            type="button"
            className="btn primary big"
            disabled={!archivePath || !targetDir || installing}
            onClick={() => void handleInstall()}
          >
            Установить
          </button>
        </div>
      </div>
    </div>
  );
}
