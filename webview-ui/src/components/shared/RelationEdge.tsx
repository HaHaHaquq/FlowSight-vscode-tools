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
  isHighlightedChain?: boolean;
  dimmed?: boolean;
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
  const isHighlighted = Boolean(edgeData?.isHighlightedChain);
  const dimmed = Boolean(edgeData?.dimmed);

  let stroke = "#64748b";
  let dash: string | undefined;
  let animated = false;

  if (isHighlighted) {
    if (kind === "ASYNC_CALLBACK") {
      stroke = "#f0ba75";
      dash = "5 4";
    } else if (kind === "OPS_TABLE") {
      stroke = "#78c8db";
      dash = "6 4";
    } else if (kind === "WEAK_OVERRIDE") {
      stroke = "#bfa3e6";
      dash = "4 4";
    } else {
      stroke = "#7cc4fa";
    }
    animated = true;
  } else if (isCritical) {
    stroke = "#c9858d";
  } else if (isRec) {
    stroke = "#a58cc9";
    dash = "5 4";
    animated = true;
  } else if (kind === "OPS_TABLE") {
    stroke = "#68a8b8";
    dash = "6 4";
    animated = true;
  } else if (kind === "ASYNC_CALLBACK") {
    stroke = "#d2a266";
    dash = "5 4";
    animated = true;
  } else if (kind === "WEAK_OVERRIDE") {
    stroke = "#a58cc9";
    dash = "4 4";
  } else if (kind === "VIRTUAL_DISPATCH") {
    stroke = "#69ad99";
    dash = "6 3";
    animated = true;
  }

  if (dimmed) {
    animated = false;
  }

  const labelText = edgeData?.label;

  return (
    <>
      <BaseEdge
        path={edgePath}
        style={{
          stroke,
          strokeWidth: isHighlighted ? 2.6 : isCritical ? 3 : selected ? 2.5 : 1.6,
          strokeDasharray: dash,
          opacity: dimmed ? 0.14 : 1,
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
              opacity: dimmed ? 0.2 : 1,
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
