import type {
  DependencyKind,
  IssueKind,
  LoaderKind,
  ModStatus,
  PackFormat,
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
