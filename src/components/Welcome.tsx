import { useState } from "react";

import { ImportPack } from "./ImportPack";

interface WelcomeProps {
  loading: boolean;
  error: string | null;
  onPick: () => void;
  onOpenInstalled: (instancePath: string) => void;
}

/** Landing screen shown before a pack is opened. */
export function Welcome({
  loading,
  error,
  onPick,
  onOpenInstalled,
}: WelcomeProps) {
  const [importing, setImporting] = useState(false);
  if (importing) {
    return (
      <ImportPack
        loading={loading}
        error={error}
        onBack={() => setImporting(false)}
        onOpenInstalled={onOpenInstalled}
      />
    );
  }
  return (
    <div className="welcome">
      <div className="welcome-card">
        <div className="welcome-logo">FixPack</div>
        <h1>Анализ сборок Minecraft</h1>
        <p>
          Откройте инстанс Prism/MultiMC или папку с модами — FixPack построит граф
          зависимостей и найдёт проблемы до запуска игры.
        </p>
        <div className="welcome-actions">
          <button
            type="button"
            className="btn primary big"
            onClick={onPick}
            disabled={loading}
          >
            {loading ? "Анализируем…" : "Выбрать сборку"}
          </button>
          <button
            type="button"
            className="btn big"
            onClick={() => setImporting(true)}
            disabled={loading}
          >
            Импортировать сборку…
          </button>
        </div>
        {error && <div className="welcome-error">{error}</div>}
        <div className="welcome-hint">
          Поддерживаются инстансы Prism/MultiMC (NeoForge, Forge, Fabric) и папки с
          модами. Сборки Modrinth (.mrpack) и CurseForge (.zip) можно установить
          в новый или пустой инстанс.
        </div>
      </div>
    </div>
  );
}
