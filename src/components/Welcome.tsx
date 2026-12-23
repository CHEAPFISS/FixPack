interface WelcomeProps {
  loading: boolean;
  error: string | null;
  onPick: () => void;
}

/** Landing screen shown before a pack is opened. */
export function Welcome({ loading, error, onPick }: WelcomeProps) {
  return (
    <div className="welcome">
      <div className="welcome-card">
        <div className="welcome-logo">FixPack</div>
        <h1>Анализ сборок Minecraft</h1>
        <p>
          Откройте инстанс Prism/MultiMC или папку с модами — FixPack построит граф
          зависимостей и найдёт проблемы до запуска игры.
        </p>
        <button type="button" className="btn primary big" onClick={onPick} disabled={loading}>
          {loading ? "Анализируем…" : "Выбрать сборку"}
        </button>
        {error && <div className="welcome-error">{error}</div>}
        <div className="welcome-hint">
          Поддерживаются инстансы Prism/MultiMC (NeoForge, Fabric) и папки с модами.
          Архивы .mrpack и CurseForge — на следующем этапе.
        </div>
      </div>
    </div>
  );
}
