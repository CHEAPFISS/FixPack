import type { ModEdge, ModNode } from "./types";

export interface Positions {
  [key: string]: { x: number; y: number };
}

export interface LayoutResult {
  positions: Positions;
  visibleNodeKeys: string[];
  visibleEdges: ModEdge[];
}

const COLUMN_WIDTH = 320;
const ROW_HEIGHT = 96;

/**
 * Simple layered layout: dependency targets go to the left (higher depth),
 * dependants to the right. `depth` is the longest dependency chain; a cycle
 * stops recursion and is treated as depth 0, so layout never hangs.
 * Incompatible/discouraged edges are shown only when they mark an actual
 * conflict (`satisfied === false`).
 */
export function computeLayout(
  mods: ModNode[],
  edges: ModEdge[],
  showIsolated: boolean,
): LayoutResult {
  const nodeKeys = new Set(mods.map((mod) => mod.key));
  const relevantEdges = edges.filter((edge) => {
    if (!nodeKeys.has(edge.from) || !nodeKeys.has(edge.to)) {
      return false;
    }
    if (edge.kind === "incompatible" || edge.kind === "discouraged") {
      return edge.satisfied === false;
    }
    return true;
  });

  const connected = new Set<string>();
  const dependencyTargets = new Map<string, string[]>();
  for (const edge of relevantEdges) {
    connected.add(edge.from);
    connected.add(edge.to);
    if (edge.kind === "required" || edge.kind === "optional") {
      const targets = dependencyTargets.get(edge.from) ?? [];
      targets.push(edge.to);
      dependencyTargets.set(edge.from, targets);
    }
  }

  const visibleMods = showIsolated
    ? mods
    : mods.filter((mod) => connected.has(mod.key));
  const visibleSet = new Set(visibleMods.map((mod) => mod.key));
  const visibleEdges = relevantEdges.filter(
    (edge) => visibleSet.has(edge.from) && visibleSet.has(edge.to),
  );

  const depthCache = new Map<string, number>();
  const visiting = new Set<string>();
  const depth = (key: string): number => {
    const cached = depthCache.get(key);
    if (cached !== undefined) {
      return cached;
    }
    if (visiting.has(key)) {
      return 0;
    }
    visiting.add(key);
    let result = 0;
    for (const target of dependencyTargets.get(key) ?? []) {
      if (!visibleSet.has(target)) {
        continue;
      }
      result = Math.max(result, depth(target) + 1);
    }
    visiting.delete(key);
    depthCache.set(key, result);
    return result;
  };

  const columns = new Map<number, ModNode[]>();
  for (const mod of visibleMods) {
    const column = depth(mod.key);
    const list = columns.get(column) ?? [];
    list.push(mod);
    columns.set(column, list);
  }

  const positions: Positions = {};
  for (const [column, list] of columns) {
    list.sort(
      (a, b) => a.name.localeCompare(b.name, "ru") || a.modId.localeCompare(b.modId),
    );
    list.forEach((mod, index) => {
      positions[mod.key] = { x: column * COLUMN_WIDTH, y: index * ROW_HEIGHT };
    });
  }

  return { positions, visibleNodeKeys: visibleMods.map((mod) => mod.key), visibleEdges };
}
