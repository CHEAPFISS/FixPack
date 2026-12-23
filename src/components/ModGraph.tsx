import { useMemo } from "react";
import {
  Background,
  BackgroundVariant,
  Controls,
  MarkerType,
  ReactFlow,
  type Edge,
  type NodeTypes,
} from "@xyflow/react";

import { computeLayout } from "../lib/layout";
import { plural } from "../lib/format";
import type { ModEdge, PackAnalysis } from "../lib/types";
import { ModNodeView, type ModFlowNode } from "./ModNodeView";

const nodeTypes: NodeTypes = { mod: ModNodeView };

interface EdgeLook {
  color: string;
  width: number;
  dash?: string;
  problem: boolean;
}

/** Red = conflict/unsatisfied edge, blue dashed = optional, gray = normal. */
function edgeLook(edge: ModEdge): EdgeLook {
  if (edge.kind === "incompatible") {
    return { color: "#ef4444", width: 2.4, problem: true };
  }
  if (edge.kind === "discouraged") {
    return { color: "#f59e0b", width: 2, dash: "6 4", problem: true };
  }
  if (edge.satisfied === false) {
    return {
      color: "#ef4444",
      width: 2,
      dash: edge.kind === "optional" ? "5 4" : undefined,
      problem: true,
    };
  }
  if (edge.kind === "optional") {
    return { color: "#60a5fa", width: 1.4, dash: "5 4", problem: false };
  }
  return { color: "#64748b", width: 1.4, problem: false };
}

interface ModGraphProps {
  analysis: PackAnalysis;
  showIsolated: boolean;
  selectedKey: string | null;
  onToggleIsolated: () => void;
  onSelect: (key: string | null) => void;
}

export function ModGraph({
  analysis,
  showIsolated,
  selectedKey,
  onToggleIsolated,
  onSelect,
}: ModGraphProps) {
  const layout = useMemo(
    () => computeLayout(analysis.mods, analysis.edges, showIsolated),
    [analysis, showIsolated],
  );

  const modsByKey = useMemo(
    () => new Map(analysis.mods.map((mod) => [mod.key, mod])),
    [analysis.mods],
  );

  const nodes = useMemo<ModFlowNode[]>(
    () =>
      layout.visibleNodeKeys.flatMap((key) => {
        const mod = modsByKey.get(key);
        if (!mod) {
          return [];
        }
        return [
          {
            id: key,
            type: "mod" as const,
            position: layout.positions[key],
            data: { mod, selected: key === selectedKey },
            draggable: false,
          },
        ];
      }),
    [layout, modsByKey, selectedKey],
  );

  const edges = useMemo<Edge[]>(
    () =>
      layout.visibleEdges.map((edge, index) => {
        const look = edgeLook(edge);
        return {
          id: `${edge.from}->${edge.to}:${edge.kind}:${index}`,
          source: edge.from,
          target: edge.to,
          sourceHandle: "out",
          targetHandle: "in",
          type: "default",
          style: {
            stroke: look.color,
            strokeWidth: look.width,
            strokeDasharray: look.dash,
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            width: 16,
            height: 16,
            color: look.color,
          },
          zIndex: look.problem ? 10 : 0,
        };
      }),
    [layout],
  );

  const hiddenCount = analysis.mods.length - layout.visibleNodeKeys.length;

  return (
    <div className="graph-wrap">
      <div className="graph-toolbar">
        <label className="toggle">
          <input type="checkbox" checked={showIsolated} onChange={onToggleIsolated} />
          <span>Показывать моды без связей</span>
        </label>
        <span className="graph-count">
          На графе {layout.visibleNodeKeys.length} из {analysis.mods.length}{" "}
          {plural(analysis.mods.length, "мода", "модов", "модов")}
          {hiddenCount > 0 ? ` (скрыто ${hiddenCount})` : ""}
        </span>
        <span className="graph-legend">
          <i className="legend-line" /> зависимость
          <i className="legend-line optional" /> опциональная
          <i className="legend-line problem" /> проблема
        </span>
      </div>
      {layout.visibleNodeKeys.length === 0 ? (
        <div className="graph-empty">
          Между модами нет связей. Включите «Показывать моды без связей», чтобы увидеть
          все моды.
        </div>
      ) : (
        <ReactFlow
          key={`${analysis.pack.sourcePath}:${analysis.mods.length}:${showIsolated}`}
          nodes={nodes}
          edges={edges}
          nodeTypes={nodeTypes}
          fitView
          fitViewOptions={{ padding: 0.15, maxZoom: 1 }}
          minZoom={0.05}
          maxZoom={2}
          nodesDraggable={false}
          nodesConnectable={false}
          elementsSelectable={false}
          proOptions={{ hideAttribution: true }}
          onNodeClick={(_, node) => onSelect(node.id)}
          onPaneClick={() => onSelect(null)}
        >
          <Background variant={BackgroundVariant.Dots} gap={24} size={1} color="#334155" />
          <Controls showInteractive={false} />
        </ReactFlow>
      )}
    </div>
  );
}
