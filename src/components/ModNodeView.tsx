import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";

import { loaderShortLabels } from "../lib/format";
import type { ModNode } from "../lib/types";

export type ModFlowNode = Node<{ mod: ModNode; selected: boolean }, "mod">;

export function ModNodeView({ data }: NodeProps<ModFlowNode>) {
  const { mod, selected } = data;
  // Source handle on the left/target on the right matches layout columns:
  // dependencies are placed left of dependants.
  return (
    <div
      className={`mod-node status-${mod.status}${selected ? " selected" : ""}`}
      title={`${mod.name} ${mod.version}${mod.description ? `\n${mod.description}` : ""}`}
    >
      <Handle type="source" id="out" position={Position.Left} className="mod-handle" />
      <div className="mod-node-name">{mod.name}</div>
      <div className="mod-node-meta">
        <span>{mod.version}</span>
        <span>{loaderShortLabels[mod.loader]}</span>
      </div>
      <Handle type="target" id="in" position={Position.Right} className="mod-handle" />
    </div>
  );
}
