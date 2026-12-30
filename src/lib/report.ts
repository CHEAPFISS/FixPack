import {
  ambientOcclusionLabel,
  booleanSettingLabel,
  cloudsSettingLabel,
  formatBytes,
  formatDuration,
  formatLabels,
  formatMs,
  formatPercent,
  formatTimestamp,
  formatTps,
  graphicsModeLabel,
  hotspotSourceLabel,
  issueKindLabels,
  loaderLabels,
  modShareSourceLabel,
  numberSettingLabel,
  overlapConfidenceLabels,
  particlesSettingLabel,
  performanceCategoryLabels,
  performancePriorityLabels,
  sparkPlatformTypeLabel,
} from "./format";
import type {
  ClientConfigSnapshot,
  Hotspot,
  OverlapConfidence,
  PackAnalysis,
  PerformanceReport,
  SparkMsptStats,
  SparkProfileSummary,
} from "./types";

const confidenceOrder: Record<OverlapConfidence, number> = {
  high: 0,
  medium: 1,
  low: 2,
};

export interface Report {
  markdown: string;
  json: string;
}

/**
 * Builds the downloadable report from the current analysis. Large lists are
 * capped in Markdown, and JSON omits full `items`/`recipes` arrays (they can
 * be megabytes); the summary and heuristic sections stay complete.
 */
export function buildReport(
  analysis: PackAnalysis,
  performance: PerformanceReport | null = null,
  spark: SparkProfileSummary | null = null,
): Report {
  const { pack, mods, issues, summary, items } = analysis;
  const MAX_REPORT_GROUPS = 50;
  const lines: string[] = [];
  lines.push(`# Отчёт FixPack: ${pack.name}`);
  lines.push("");
  lines.push(`- Формат: ${formatLabels[pack.format]}`);
  lines.push(`- Загрузчик: ${loaderLabels[pack.loader]}${pack.loaderVersion ? ` ${pack.loaderVersion}` : ""}`);
  lines.push(`- Minecraft: ${pack.minecraftVersion ?? "неизвестно"}`);
  lines.push(`- Модов: ${summary.modsCount}, связей: ${summary.edgesCount}`);
  lines.push(`- Ошибок: ${summary.errorsCount}, предупреждений: ${summary.warningsCount}`);
  lines.push("");

  lines.push("## Проблемы");
  lines.push("");
  if (issues.length === 0) {
    lines.push("Проблем не найдено.");
  } else {
    for (const issue of issues) {
      const severity = issue.severity === "error" ? "ОШИБКА" : "ПРЕДУПРЕЖДЕНИЕ";
      lines.push(`- **${severity}** [${issueKindLabels[issue.kind]}] ${issue.message}`);
    }
  }
  lines.push("");

  if (performance) {
    lines.push("## Производительность");
    lines.push("");
    lines.push(`- Конфигурация: ${configSummary(performance.config)}`);
    if (performance.configWarnings?.length) {
      lines.push(
        `- Предупреждения: ${performance.configWarnings.join("; ")}`,
      );
    }
    if (performance.findings.length === 0) {
      lines.push("Рекомендаций нет.");
    } else {
      for (const finding of performance.findings) {
        const priority =
          performancePriorityLabels[finding.priority] ?? finding.priority;
        const category =
          performanceCategoryLabels[finding.category] ?? finding.category;
        const change =
          finding.currentValue !== null || finding.suggestedValue !== null
            ? ` (${finding.currentValue ?? "—"} → ${finding.suggestedValue ?? "—"})`
            : "";
        const mods =
          finding.modIds.length > 0
            ? `; моды: ${finding.modIds.map((id) => `\`${id}\``).join(", ")}`
            : "";
        lines.push(
          `- **${priority} · ${category}** \`${finding.ruleId}\`: ${finding.message}${change}${mods}`,
        );
      }
    }
    lines.push("");
  }

  if (spark) {
    lines.push("## Горячие точки");
    lines.push("");
    const platform = spark.platform;
    const platformMeta = [platform.name, platform.version, platform.brand]
      .filter((value): value is string => Boolean(value && value.trim().length > 0))
      .join(" · ");
    lines.push(
      `- Профиль: ${sparkPlatformTypeLabel(platform.platformType)}${platformMeta ? ` (${platformMeta})` : ""}, Minecraft ${platform.minecraftVersion ?? "неизвестно"}, Spark ${platform.sparkVersion !== null ? `v${platform.sparkVersion}` : "неизвестно"}`,
    );
    lines.push(
      `- Период: ${formatTimestamp(spark.startTime)} — ${formatTimestamp(spark.endTime)}, длительность ${formatDuration(spark.durationMs)}, интервал ${formatMs(spark.interval)}, тиков: ${numberSettingLabel(spark.numberOfTicks)}`,
    );
    if (!spark.tps && !spark.mspt && !spark.memory) {
      lines.push("- Метрики сервера (TPS/MSPT/память) в профиле отсутствуют.");
    } else {
      if (spark.tps) {
        lines.push(
          `- TPS: 1 мин ${formatTps(spark.tps.last1m)}, 5 мин ${formatTps(spark.tps.last5m)}, 15 мин ${formatTps(spark.tps.last15m)}`,
        );
      }
      if (spark.mspt) {
        lines.push(
          `- MSPT (1 мин): ${msptStatsSummary(spark.mspt.last1m)}; MSPT (5 мин): ${msptStatsSummary(spark.mspt.last5m)}`,
        );
      }
      if (spark.memory) {
        lines.push(
          `- Память (heap): ${formatBytes(spark.memory.heapUsed)} из ${formatBytes(spark.memory.heapMax)}`,
        );
      }
    }
    if (spark.correlatedMods.length > 0) {
      lines.push(
        `- Связанные моды сборки: ${spark.correlatedMods.map((id) => `\`${id}\``).join(", ")}`,
      );
    }
    if (spark.hotspots.length === 0) {
      lines.push("Горячих точек нет.");
    } else {
      lines.push("");
      lines.push("### Топ горячих точек (до 20)");
      lines.push("");
      for (const hotspot of spark.hotspots.slice(0, 20)) {
        lines.push(`- ${hotspotSummary(hotspot)}`);
      }
      if (spark.hotspots.length > 20) {
        lines.push(`- …и ещё ${spark.hotspots.length - 20} точек в профиле.`);
      }
    }
    if (spark.modShare.length > 0) {
      lines.push("");
      lines.push("### Доли по модам");
      lines.push("");
      for (const share of spark.modShare) {
        const label = modShareSourceLabel(share);
        lines.push(
          `- ${label} (\`${share.sourceId}\`): ${formatPercent(share.percent)}, ${formatMs(share.totalSelfMs)} self`,
        );
      }
    }
    lines.push("");
  }

  lines.push("## Моды");
  lines.push("");
  const sorted = [...mods].sort((a, b) => a.name.localeCompare(b.name, "ru"));
  for (const mod of sorted) {
    lines.push(`- ${mod.name} ${mod.version} (\`${mod.modId}\`, ${mod.fileName})`);
  }
  lines.push("");

  lines.push("## Повторы функционала");
  lines.push("");
  if (items.functionalOverlaps.length === 0) {
    lines.push("Явных пересечений функционала не найдено.");
  } else {
    const overlaps = [...items.functionalOverlaps].sort(
      (a, b) =>
        confidenceOrder[a.confidence] - confidenceOrder[b.confidence] ||
        a.label.localeCompare(b.label, "ru") ||
        a.category.localeCompare(b.category),
    );
    for (const overlap of overlaps) {
      const confidence = overlapConfidenceLabels[overlap.confidence] ?? overlap.confidence;
      const modNames = overlap.mods.map((mod) => `${mod.name} (\`${mod.modId}\`)`).join(", ");
      const ai = overlap.ai
        ? ` [${verdictLabel(overlap.ai.verdict, overlap.ai.source)}${overlap.ai.reason ? `: ${overlap.ai.reason}` : ""}]`
        : "";
      lines.push(
        `- **${overlap.label}** [${confidence}]: ${modNames} — ${overlap.reason}${ai}; рекомендация: ${overlap.recommendation}`,
      );
    }
  }
  lines.push("");

  lines.push("## Пересечения по данным индекса");
  lines.push("");
  if (!items.available) {
    lines.push("Индекс предметов не загружен.");
  } else if (items.indexSimilarities.length === 0) {
    lines.push("Пересечений по данным индекса не найдено.");
  } else {
    const similarities = [...items.indexSimilarities].sort(
      (a, b) =>
        confidenceOrder[a.confidence] - confidenceOrder[b.confidence] ||
        b.score - a.score ||
        a.mods[0].modId.localeCompare(b.mods[0].modId),
    );
    for (const similarity of similarities.slice(0, MAX_REPORT_GROUPS)) {
      const confidence = overlapConfidenceLabels[similarity.confidence] ?? similarity.confidence;
      const modNames = similarity.mods
        .map((mod) => `${mod.name} (\`${mod.modId}\`)`)
        .join(", ");
      const score = Math.round(similarity.score * 100);
      const ai = similarity.ai
        ? ` [${verdictLabel(similarity.ai.verdict, similarity.ai.source)}${similarity.ai.reason ? `: ${similarity.ai.reason}` : ""}]`
        : "";
      lines.push(
        `- [${confidence}, ${score}%] ${modNames} — ${similarity.reason}${ai}; рекомендация: ${similarity.recommendation}`,
      );
    }
    if (items.indexSimilarities.length > MAX_REPORT_GROUPS) {
      lines.push(
        `- …и ещё ${items.indexSimilarities.length - MAX_REPORT_GROUPS} пар.`,
      );
    }
  }
  lines.push("");

  lines.push("## Предложенные ИИ повторы");
  lines.push("");
  if (items.suggestedOverlaps.length === 0) {
    lines.push("Предложений ИИ нет.");
  } else {
    const suggestedPairs = [...items.suggestedOverlaps].sort(
      (a, b) =>
        confidenceOrder[a.confidence] - confidenceOrder[b.confidence] ||
        a.mods[0].modId.localeCompare(b.mods[0].modId) ||
        (a.mods[1]?.modId ?? "").localeCompare(b.mods[1]?.modId ?? ""),
    );
    for (const suggested of suggestedPairs.slice(0, MAX_REPORT_GROUPS)) {
      const modNames = suggested.mods
        .map((mod) => `${mod.name} (\`${mod.modId}\`)`)
        .join(", ");
      const confidence =
        overlapConfidenceLabels[suggested.confidence] ?? suggested.confidence;
      lines.push(
        `- [${verdictLabel(suggested.verdict, "ai")}, ${confidence}] ${modNames} — ${suggested.reason || "без обоснования"}; рекомендация: ${suggested.recommendation}`,
      );
    }
    if (items.suggestedOverlaps.length > MAX_REPORT_GROUPS) {
      lines.push(
        `- …и ещё ${items.suggestedOverlaps.length - MAX_REPORT_GROUPS} предложений.`,
      );
    }
  }
  lines.push("");

  lines.push("## Индекс предметов");
  lines.push("");
  if (!items.available) {
    lines.push(
      items.error
        ? `Индекс не загружен: ${items.error}`
        : "Индекс предметов не найден. Установите export-мод FixPack и выполните `/fixpack export`.",
    );
  } else {
    lines.push(
      `- Предметов: ${items.itemsCount}, рецептов: ${items.recipesCount}, модов: ${items.modsCount}`,
    );
    if (items.sourcePath) {
      lines.push(`- Файл: \`${items.sourcePath}\``);
    }
    if (items.generatedAt) {
      lines.push(`- Сгенерирован: ${items.generatedAt}`);
    }
    if (items.versionWarning) {
      lines.push(`- **Внимание:** ${items.versionWarning}`);
    }
    lines.push(`- Дубли предметов по названию: ${items.duplicateItems.length}`);
    lines.push(`- Дубли рецептов: ${items.duplicateRecipes.length}`);
    for (const group of items.duplicateItems.slice(0, MAX_REPORT_GROUPS)) {
      const refs = group.items.map((item) => `\`${item.id}\` (${item.modId})`).join(", ");
      lines.push(`  - «${group.name}»: ${refs}`);
    }
    if (items.duplicateItems.length > MAX_REPORT_GROUPS) {
      lines.push(`  - …и ещё ${items.duplicateItems.length - MAX_REPORT_GROUPS} групп.`);
    }
    for (const group of items.duplicateRecipes.slice(0, MAX_REPORT_GROUPS)) {
      const outputs = group.outputs.map((stack) => `\`${stack.item}\` ×${stack.count}`).join(", ");
      const mods = group.modIds.map((modId) => `\`${modId}\``).join(", ");
      lines.push(
        `  - ${outputs} [${mods}]: ${group.recipeIds.map((id) => `\`${id}\``).join(", ")} (ингредиенты: ${group.ingredients.join(", ")})`,
      );
    }
    if (items.duplicateRecipes.length > MAX_REPORT_GROUPS) {
      lines.push(`  - …и ещё ${items.duplicateRecipes.length - MAX_REPORT_GROUPS} групп.`);
    }
  }
  lines.push("");

  // Full item/recipe lists can be megabytes; keep only summary data in reports.
  const reportJson = {
    ...analysis,
    items: {
      ...items,
      items: [],
      recipes: [],
    },
    ...(performance ? { performance } : {}),
    ...(spark ? { spark } : {}),
  };

  return {
    markdown: lines.join("\n"),
    json: JSON.stringify(reportJson, null, 2),
  };
}

function verdictLabel(
  verdict: "same_function" | "different" | "compatible_addition",
  source: "ai" | "user",
): string {
  const prefix = source === "user" ? "Вы" : "ИИ";
  switch (verdict) {
    case "same_function":
      return `${prefix}: одно и то же`;
    case "different":
      return `${prefix}: не одно и то же`;
    case "compatible_addition":
      return `${prefix}: совместимое дополнение`;
  }
}

function configSummary(config: ClientConfigSnapshot): string {
  const shaderPacks = config.shaderPacks.filter((name) => name.trim().length > 0);
  return [
    `дистанция прорисовки ${numberSettingLabel(config.renderDistance)}`,
    `дистанция симуляции ${numberSettingLabel(config.simulationDistance)}`,
    `графика ${graphicsModeLabel(config.graphics)}`,
    `частицы ${particlesSettingLabel(config.particles)}`,
    `тени сущностей ${booleanSettingLabel(config.entityShadows)}`,
    `VSync ${booleanSettingLabel(config.vsync)}`,
    `лимит FPS ${numberSettingLabel(config.maxFps)}`,
    `mipmap ${numberSettingLabel(config.mipmapLevels)}`,
    `смешивание биомов ${numberSettingLabel(config.biomeBlendRadius)}`,
    `облака ${cloudsSettingLabel(config.clouds)}`,
    `сглаженное освещение ${ambientOcclusionLabel(config.ambientOcclusion)}`,
    `шейдер-паки ${shaderPacks.length > 0 ? shaderPacks.join(", ") : "—"}`,
  ].join(", ");
}

function msptStatsSummary(stats: SparkMsptStats | null): string {
  if (!stats) {
    return "—";
  }
  return [
    `среднее ${formatMs(stats.mean)}`,
    `медиана ${formatMs(stats.median)}`,
    `95% ${formatMs(stats.percentile95)}`,
    `макс ${formatMs(stats.max)}`,
    `мин ${formatMs(stats.min)}`,
  ].join(", ");
}

function hotspotSummary(hotspot: Hotspot): string {
  const location = `${hotspot.className}#${hotspot.methodName}${
    hotspot.lineNumber !== null ? `:${hotspot.lineNumber}` : ""
  }`;
  return `\`${location}\` — ${formatPercent(hotspot.percent)} self, ${formatMs(hotspot.selfMs)} self / ${formatMs(hotspot.totalMs)} total, источник: ${hotspotSourceLabel(hotspot.source)}`;
}
