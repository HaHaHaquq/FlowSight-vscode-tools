import React from "react";
import {
  BaseEdge,
  EdgeLabelRenderer,
  EdgeProps,
  getBezierPath,
} from "@xyflow/react";
import { EdgeKind, EdgeRelationType } from "../../types";

export interface RelationEdgeCustomData extends Record<string, unknown> {
  kind: EdgeKind;
  relationType: EdgeRelationType;
  label?: string | null;
  registeredAt?: string | null;
  conditions?: string[];
  isCriticalPath?: boolean;
  isRecursion?: boolean;
}

export const RelationEdge: React.FC<EdgeProps> = ({
  sourceX,
  sourceY,
  targetX,
  targetY,
  sourcePosition,
  targetPosition,
  data,
  selected,
}) => {
  const edgeData = data as RelationEdgeCustomData | undefined;
  const [edgePath, labelX, labelY] = getBezierPath({
    sourceX,
    sourceY,
    sourcePosition,
    targetX,
    targetY,
    targetPosition,
  });

  const kind = edgeData?.kind ?? "DIRECT";
  const isCritical = Boolean(edgeData?.isCriticalPath);
  const isRec = Boolean(edgeData?.isRecursion);

  let stroke = "#64748b";
  let dash: string | undefined;
  let animated = false;

  if (isCritical) {
    stroke = "#ef4444";
  } else if (isRec) {
    stroke = "#d946ef";
    dash = "5 4";
    animated = true;
  } else if (kind === "OPS_TABLE") {
    stroke = "#22d3ee";
    dash = "6 4";
    animated = true;
  } else if (kind === "ASYNC_CALLBACK") {
    stroke = "#f59e0b";
    dash = "5 4";
    animated = true;
  } else if (kind === "WEAK_OVERRIDE") {
    stroke = "#c084fc";
    dash = "4 4";
  } else if (kind === "VIRTUAL_DISPATCH") {
    stroke = "#34d399";
    dash = "6 3";
    animated = true;
  }

  const labelText = edgeData?.label;

  return (
    <>
      <BaseEdge
        path={edgePath}
        style={{
          stroke,
          strokeWidth: isCritical ? 3 : selected ? 2.5 : 1.6,
          strokeDasharray: dash,
          animation: animated ? "dashdraw 0.8s linear infinite" : undefined,
        }}
      />
      {labelText && (
        <EdgeLabelRenderer>
          <div
            style={{
              position: "absolute",
              transform: `translate(-50%, -50%) translate(${labelX}px,${labelY}px)`,
              pointerEvents: "all",
            }}
            title={
              [
                edgeData?.registeredAt ? `溯源: ${edgeData.registeredAt}` : "",
                edgeData?.conditions?.length
                  ? `条件: ${edgeData.conditions.join(" && ")}`
                  : "",
              ]
                .filter(Boolean)
                .join("\n") || labelText
            }
            className="nodrag nopan max-w-[165px] truncate rounded border border-[var(--fs-border)] bg-[var(--fs-panel)]/95 px-1.5 py-0.5 font-mono text-[9px] text-[var(--fs-fg)] shadow"
          >
            {labelText}
          </div>
        </EdgeLabelRenderer>
      )}
    </>
  );
};
