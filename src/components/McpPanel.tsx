import { useCallback, useEffect, useRef, useState } from "react";

import { getMcpServerStatus, startMcpServer, stopMcpServer } from "../lib/ipc";
import type { McpServerStatus } from "../lib/types";

interface McpPanelProps {
  packPath: string;
  indexPath: string | null;
}

const POLL_INTERVAL_MS = 2000;

export function McpPanel({ packPath, indexPath }: McpPanelProps) {
  const [status, setStatus] = useState<McpServerStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [pollError, setPollError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const copiedTimer = useRef<number | null>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await getMcpServerStatus();
      setStatus(next);
      setPollError(null);
    } catch (caught) {
      setPollError(describeError(caught));
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    async function poll() {
      try {
        const next = await getMcpServerStatus();
        if (!cancelled) {
          setStatus(next);
          setPollError(null);
        }
      } catch (caught) {
        if (!cancelled) {
          setPollError(describeError(caught));
        }
      }
    }
    void poll();
    const timer = window.setInterval(() => void poll(), POLL_INTERVAL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(
    () => () => {
      if (copiedTimer.current !== null) {
        window.clearTimeout(copiedTimer.current);
      }
    },
    [],
  );

  async function handleStart() {
    if (busy) {
      return;
    }
    setBusy(true);
    setActionError(null);
    setCopied(false);
    try {
      setStatus(await startMcpServer(packPath, indexPath));
    } catch (caught) {
      setActionError(describeError(caught));
      await refresh();
    } finally {
      setBusy(false);
    }
  }

  async function handleStop() {
    if (busy) {
      return;
    }
    setBusy(true);
    setActionError(null);
    try {
      setStatus(await stopMcpServer());
    } catch (caught) {
      setActionError(describeError(caught));
      await refresh();
    } finally {
      setBusy(false);
    }
  }

  async function handleCopy() {
    const config = buildStdioConfig(
      status?.binaryPath ?? null,
      status?.cacheDir ?? null,
      packPath,
      indexPath,
    );
    if (!config) {
      setActionError("Не найден бинарник fixpack-mcp — соберите его перед копированием конфигурации");
      return;
    }
    const ok = await copyText(config);
    if (ok) {
      setActionError(null);
      setCopied(true);
      if (copiedTimer.current !== null) {
        window.clearTimeout(copiedTimer.current);
      }
      copiedTimer.current = window.setTimeout(() => setCopied(false), 2000);
    } else {
      setActionError("Не удалось скопировать конфигурацию в буфер обмена");
    }
  }

  const loading = status === null;
  const running = status?.running ?? false;
  const starting = status?.starting ?? false;
  const mismatch =
    running &&
    (status?.packPath !== packPath || (status?.indexPath ?? null) !== (indexPath ?? null));
  const canCopy = Boolean(status?.binaryPath);
  const statusError = actionError ?? pollError ?? status?.error ?? null;

  return (
    <section className="mcp-panel" aria-label="MCP-сервер">
      <div className="mcp-panel-head">
        <div>
          <strong>MCP-сервер для ИИ-агента</strong>
          <div className="mcp-status-line muted">
            <span
              className={`mcp-dot ${running ? "running" : starting ? "starting" : ""}`}
            />
            {loading ? (
              "Проверка статуса…"
            ) : starting ? (
              "Запускается…"
            ) : running ? (
              <>
                Работает: <span className="mono">{status?.address}</span>
                <span>(только локально)</span>
              </>
            ) : (
              "Остановлен"
            )}
          </div>
        </div>
        <div className="mcp-actions">
          {running ? (
            <button type="button" className="btn" disabled={busy} onClick={handleStop}>
              {busy ? "Остановка…" : "Остановить"}
            </button>
          ) : (
            <button
              type="button"
              className="btn primary"
              disabled={busy || loading || starting}
              onClick={handleStart}
            >
              {busy ? "Запуск…" : "Запустить MCP"}
            </button>
          )}
          {mismatch && (
            <button
              type="button"
              className="btn"
              disabled={busy || loading || starting}
              onClick={handleStart}
            >
              Перезапустить
            </button>
          )}
          <button
            type="button"
            className="btn"
            disabled={!canCopy || busy || loading}
            title={
              canCopy
                ? "Скопировать готовую конфигурацию MCP-клиента для подключения по stdio"
                : "Бинарник fixpack-mcp ещё не найден"
            }
            onClick={() => void handleCopy()}
          >
            {copied ? "Скопировано" : "Скопировать stdio-конфиг"}
          </button>
        </div>
      </div>
      {mismatch && (
        <div className="mcp-warning" role="status">
          Сервер запущен для другой сборки или индекса. Перезапустите его, чтобы агент работал
          с текущей сборкой.
        </div>
      )}
      {statusError && (
        <div className="mcp-error" role="alert">
          {statusError}
        </div>
      )}
    </section>
  );
}

function buildStdioConfig(
  binaryPath: string | null,
  cacheDir: string | null,
  packPath: string,
  indexPath: string | null,
): string | null {
  if (!binaryPath) {
    return null;
  }
  const args = ["--pack", packPath];
  if (indexPath) {
    args.push("--index", indexPath);
  }
  if (cacheDir) {
    args.push("--cache-dir", cacheDir);
  }
  return JSON.stringify(
    {
      mcpServers: {
        fixpack: {
          command: binaryPath,
          args,
        },
      },
    },
    null,
    2,
  );
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback below for webviews without clipboard API permissions.
  }
  let textarea: HTMLTextAreaElement | null = null;
  try {
    textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.select();
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    if (textarea?.parentNode) {
      textarea.parentNode.removeChild(textarea);
    }
  }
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
