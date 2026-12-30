import type {
  DependencyKind,
  HotspotSource,
  IssueKind,
  LoaderKind,
  ModShare,
  ModStatus,
  PackFormat,
  PerformanceCategory,
  PerformancePriority,
  SparkPlatformType,
} from "./types";

export const loaderLabels: Record<LoaderKind, string> = {
  fabric: "Fabric",
  forge: "Forge",
  neoforge: "NeoForge",
  unknown: "Загрузчик неизвестен",
};

export const loaderShortLabels: Record<LoaderKind, string> = {
  fabric: "Fabric",
  forge: "Forge",
  neoforge: "NeoForge",
  unknown: "?",
};

export const environmentLabels: Record<string, string> = {
  client: "Клиентский",
  server: "Серверный",
};

export const formatLabels: Record<PackFormat, string> = {
  instance: "Инстанс Prism/MultiMC",
  modsDirectory: "Папка с модами",
  modrinthPack: "Modrinth .mrpack",
  curseForgeZip: "CurseForge",
  unknown: "Неизвестный формат",
};

export const dependencyKindLabels: Record<DependencyKind, string> = {
  required: "обязательная",
  optional: "опциональная",
  incompatible: "несовместимость",
  discouraged: "не рекомендована",
};

export const issueKindLabels: Record<IssueKind, string> = {
  missingDependency: "Нет зависимости",
  versionMismatch: "Версия не подходит",
  incompatible: "Несовместимость",
  discouraged: "Не рекомендовано",
  duplicateModId: "Дубликат мода",
  loaderMismatch: "Другой загрузчик",
  unidentifiedJar: "Неопознанный файл",
  unreadableJar: "Файл не читается",
};

export const modStatusLabels: Record<ModStatus, string> = {
  ok: "Нет проблем",
  warning: "Предупреждение",
  error: "Ошибка",
};

export const overlapConfidenceLabels: Record<string, string> = {
  high: "Высокая",
  medium: "Средняя",
  low: "Низкая",
};

/** Russian plural form for `count`: pick one/few/many according to the last digits. */
export function plural(count: number, one: string, few: string, many: string): string {
  const mod10 = count % 10;
  const mod100 = count % 100;
  if (mod10 === 1 && mod100 !== 11) {
    return one;
  }
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) {
    return few;
  }
  return many;
}


export const performancePriorityLabels: Record<PerformancePriority, string> = {
  high: "Высокий",
  medium: "Средний",
  low: "Низкий",
};

export const performanceCategoryLabels: Record<PerformanceCategory, string> = {
  rendering: "Рендеринг",
  mods: "Моды",
  config: "Конфигурация",
  shaders: "Шейдеры",
};

const graphicsModeLabels: Record<string, string> = {
  fast: "Быстрая",
  fancy: "Красивая",
  fabulous: "Потрясающая",
};

const particlesLabels: Record<string, string> = {
  all: "Все",
  decreased: "Уменьшенные",
  minimal: "Минимальные",
};

const cloudsLabels: Record<string, string> = {
  false: "Выкл",
  fast: "Быстрые",
  true: "Вкл",
  fancy: "Красивые",
};

export function booleanSettingLabel(value: boolean | null | undefined): string {
  if (value === null || value === undefined) {
    return "—";
  }
  return value ? "Вкл" : "Выкл";
}

export function ambientOcclusionLabel(value: number | null | undefined): string {
  if (value === null || value === undefined) {
    return "—";
  }
  if (value === 0) {
    return "Выкл";
  }
  if (value === 1) {
    return "Вкл";
  }
  return String(value);
}

export function graphicsModeLabel(value: string | null | undefined): string {
  if (!value) {
    return "—";
  }
  return graphicsModeLabels[value] ?? value;
}

export function particlesSettingLabel(value: string | null | undefined): string {
  if (!value) {
    return "—";
  }
  return particlesLabels[value] ?? value;
}

export function cloudsSettingLabel(value: string | null | undefined): string {
  if (!value) {
    return "—";
  }
  return cloudsLabels[value] ?? value;
}

export function numberSettingLabel(value: number | null | undefined): string {
  return value === null || value === undefined ? "—" : String(value);
}

const sparkPlatformTypeLabels: Record<SparkPlatformType, string> = {
  server: "Сервер",
  client: "Клиент",
  proxy: "Прокси",
  application: "Приложение",
  unknown: "Неизвестно",
};

const hotspotSourceLabels: Record<
  Exclude<HotspotSource, { mod: { id: string; label: string } }>,
  string
> = {
  vanilla: "Minecraft (ваниль)",
  loader: "Загрузчик",
  system: "Система",
  unknown: "Неизвестно",
};

export function sparkPlatformTypeLabel(value: SparkPlatformType): string {
  return sparkPlatformTypeLabels[value] ?? value;
}

export function hotspotSourceLabel(source: HotspotSource): string {
  if (typeof source === "string") {
    return hotspotSourceLabels[source] ?? source;
  }
  return source.mod.label || source.mod.id;
}

export function isModHotspotSource(
  source: HotspotSource,
): source is { mod: { id: string; label: string } } {
  return typeof source !== "string";
}

export function modShareSourceLabel(share: ModShare): string {
  if (share.sourceId === "minecraft") {
    return hotspotSourceLabels.vanilla;
  }
  return share.name ?? share.sourceId;
}

function formatNumber(value: number, digits = 2): string {
  if (!Number.isFinite(value)) {
    return "—";
  }
  return Number(value.toFixed(digits)).toString();
}

export function formatMs(value: number | null | undefined): string {
  if (value === null || value === undefined) {
    return "—";
  }
  return `${formatNumber(value)} мс`;
}

export function formatPercent(value: number | null | undefined): string {
  if (value === null || value === undefined) {
    return "—";
  }
  return `${formatNumber(value)}%`;
}

export function formatTps(value: number | null | undefined): string {
  if (value === null || value === undefined) {
    return "—";
  }
  return `${formatNumber(value)} TPS`;
}

export function formatDuration(durationMs: number | null | undefined): string {
  if (durationMs === null || durationMs === undefined || !Number.isFinite(durationMs)) {
    return "—";
  }
  if (durationMs < 1000) {
    return `${Math.round(durationMs)} мс`;
  }
  const seconds = durationMs / 1000;
  if (seconds < 60) {
    return `${formatNumber(seconds, 1)} с`;
  }
  const minutes = Math.floor(seconds / 60);
  const rest = Math.round(seconds % 60);
  return `${minutes} мин ${rest} с`;
}

export function formatTimestamp(epochMs: number | null | undefined): string {
  if (epochMs === null || epochMs === undefined) {
    return "—";
  }
  const date = new Date(epochMs);
  return Number.isNaN(date.getTime()) ? "—" : date.toLocaleString("ru-RU");
}

export function formatBytes(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  const gib = 1024 ** 3;
  const mib = 1024 ** 2;
  if (Math.abs(value) >= gib) {
    return `${formatNumber(value / gib)} ГБ`;
  }
  if (Math.abs(value) >= mib) {
    return `${formatNumber(value / mib, 1)} МБ`;
  }
  return `${Math.round(value)} Б`;
}
