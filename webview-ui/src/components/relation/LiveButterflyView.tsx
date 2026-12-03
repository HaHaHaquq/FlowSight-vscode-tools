import React, { useMemo, useState } from "react";
import dagre from "@dagrejs/dagre";
import {
  Background,
  Controls,
  Edge,
  Node,
  ReactFlow,
  ReactFlowProvider,
} from "@xyflow/react";
import {
  ArrowLeft,
  ArrowRight,
  Compass,
  CornerUpLeft,
  Lock,
  PanelBottom,
  PanelRight,
  ScanSearch,
  Unlock,
} from "lucide-react";
import { HostStatePayload, LspHintItem, SymbolNodeDto } from "../../types";
import { postToHost } from "../../vscodeApi";
import { useChainStore } from "../../chain/store/useChainStore";
import { ButterflyNode, ButterflyNodeData } from "../shared/ButterflyNode";
import { RelationEdge, RelationEdgeCustomData } from "../shared/RelationEdge";
import { FunctionXRayDrawer } from "../studio/FunctionXRayDrawer";

const nodeTypes = { butterflyNode: ButterflyNode };
const edgeTypes = { relationEdge: RelationEdge };

interface Props {
  state: HostStatePayload;
  lspHints: LspHintItem[];
}

function layoutButterfly(
  state: HostStatePayload,
  showStack: boolean
): { nodes: Node<ButterflyNodeData>[]; edges: Edge<RelationEdgeCustomData>[] } {
  const slice = state.butterfly;
  if (!slice) return { nodes: [], edges: [] };

  const g = new dagre.graphlib.Graph();
  g.setGraph({ rankdir: "LR", nodesep: 28, ranksep: 110, marginx: 24, marginy: 24 });
  g.setDefaultEdgeLabel(() => ({}));

  const allSymbols: Array<{ sym: SymbolNodeDto; role: "UPSTREAM" | "CENTER" | "DOWNSTREAM" }> = [
    ...slice.upstreamNodes.map((sym) => ({ sym, role: "UPSTREAM" as const })),
    { sym: slice.center, role: "CENTER" as const },
    ...slice.downstreamNodes.map((sym) => ({ sym, role: "DOWNSTREAM" as const })),
  ];

  const seenIds = new Set<string>();
  const uniqueSymbols = allSymbols.filter(({ sym }) => {
    if (seenIds.has(sym.id)) return false;
    seenIds.add(sym.id);
    return true;
  });

  for (const { sym, role } of uniqueSymbols) {
    g.setNode(sym.id, {
      width: role === "CENTER" ? 280 : 240,
      height: 66,
    });
  }

  for (const e of slice.edges) {
    if (seenIds.has(e.source) && seenIds.has(e.target)) {
      g.setEdge(e.source, e.target);
    }
  }

  dagre.layout(g);

  const nodes: Node<ButterflyNodeData>[] = uniqueSymbols.map(({ sym, role }) => {
    const pos = g.node(sym.id) ?? { x: 0, y: 0 };
    const w = role === "CENTER" ? 280 : 240;
    return {
      id: sym.id,
      type: "butterflyNode",
      position: { x: pos.x - w / 2, y: pos.y - 33 },
      data: {
        symbol: sym,
        role,
        showStack,
        onExpandDirection: (dir) => postToHost({ type: "EXPAND_DIRECTION", direction: dir }),
        onSwitchCandidate: (id) => postToHost({ type: "FOCUS_SYMBOL", symbolId: id }),
      },
    };
  });

  const edges: Edge<RelationEdgeCustomData>[] = slice.edges
    .filter((e) => seenIds.has(e.source) && seenIds.has(e.target))
    .map((e) => ({
      id: e.id,
      source: e.source,
      target: e.target,
      type: "relationEdge",
      data: {
        kind: e.kind,
        relationType: e.relationType,
        label: e.label,
        registeredAt: e.registeredAt,
        conditions: e.conditions,
      },
    }));

  return { nodes, edges };
}

export const LiveButterflyView: React.FC<Props> = ({ state, lspHints }) => {
  const [showStack, setShowStack] = useState(true);
  const [selectedEdgeInfo, setSelectedEdgeInfo] = useState<string | null>(null);
  const xraySymbolId = useChainStore((s) => s.xraySymbolId);
  const openFunctionXRay = useChainStore((s) => s.openFunctionXRay);
  const closeFunctionXRay = useChainStore((s) => s.closeFunctionXRay);

  const { nodes, edges } = useMemo(
    () => layoutButterfly(state, showStack),
    [state, showStack]
  );

  const slice = state.butterfly;

  return (
    <div className="flex h-full w-full flex-col bg-[var(--fs-bg)] text-[var(--fs-fg)]">
      {/* Top SI-Style Live Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--fs-border)] bg-[var(--fs-panel)] px-3 py-1.5 text-xs">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            disabled={!state.canGoBack}
            onClick={() => postToHost({ type: "HISTORY_BACK" })}
            className="rounded border border-[var(--fs-border)] p-1 disabled:opacity-35 hover:border-cyan-400"
            title="后退焦点历史"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            disabled={!state.canGoForward}
            onClick={() => postToHost({ type: "HISTORY_FORWARD" })}
            className="rounded border border-[var(--fs-border)] p-1 disabled:opacity-35 hover:border-cyan-400"
            title="前进焦点历史"
          >
            <ArrowRight className="h-3.5 w-3.5" />
          </button>

          <button
            type="button"
            onClick={() => postToHost({ type: "TOGGLE_LOCK" })}
            className={`flex items-center gap-1 rounded border px-2 py-1 text-[11px] font-medium transition ${
              state.locked
                ? "border-amber-400 bg-amber-500/20 text-amber-300"
                : "border-[var(--fs-border)] hover:border-cyan-400"
            }`}
            title="锁定后可点击图节点跨文件跳转代码而不改变当前关系图"
          >
            {state.locked ? <Lock className="h-3 w-3" /> : <Unlock className="h-3 w-3" />}
            {state.locked ? "已锁定焦点" : "光标实时跟随"}
          </button>

          {state.enclosingSymbolId && (
            <button
              type="button"
              onClick={() => postToHost({ type: "SWITCH_TO_ENCLOSING" })}
              className="flex items-center gap-1 rounded border border-cyan-400/40 bg-cyan-500/15 px-2 py-1 text-[11px] text-cyan-300 hover:bg-cyan-500/25"
              title="当前聚焦在调用行目标函数，点击切回外层宿主函数"
            >
              <CornerUpLeft className="h-3 w-3" />
              切回宿主函数
            </button>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => postToHost({ type: "TOGGLE_BIND_EDGES" })}
            className={`rounded border px-2 py-1 text-[11px] ${
              state.includeBindEdges
                ? "border-amber-400/50 bg-amber-500/15 text-amber-200"
                : "border-[var(--fs-border)] text-[var(--fs-muted)]"
            }`}
          >
            注册绑定边
          </button>
          <button
            type="button"
            onClick={() => setShowStack((v) => !v)}
            className={`rounded border px-2 py-1 text-[11px] ${
              showStack
                ? "border-emerald-400/50 bg-emerald-500/15 text-emerald-200"
                : "border-[var(--fs-border)] text-[var(--fs-muted)]"
            }`}
          >
            栈帧角标
          </button>
          <button
            type="button"
            onClick={() =>
              postToHost({
                type: "DOCK_LOCATION",
                location: state.isBottomDocked ? "beside" : "bottom",
              })
            }
            className="flex items-center gap-1 rounded border border-[var(--fs-border)] px-2 py-1 text-[11px] hover:border-cyan-400"
            title="切换右侧分屏 / 底部面板停靠"
          >
            {state.isBottomDocked ? (
              <>
                <PanelRight className="h-3 w-3" /> 移至右侧
              </>
            ) : (
              <>
                <PanelBottom className="h-3 w-3" /> 停靠底部
              </>
            )}
          </button>
          {slice && !slice.center.isExternal && (
            <button
              type="button"
              onClick={() => {
                if (xraySymbolId === slice.center.id) {
                  closeFunctionXRay();
                } else {
                  openFunctionXRay(slice.center.id);
                }
              }}
              className={`flex items-center gap-1 rounded border px-2 py-1 text-[11px] font-medium ${
                xraySymbolId
                  ? "border-sky-400/70 bg-sky-500/20 text-sky-200"
                  : "border-[var(--fs-border)] text-[var(--fs-muted)] hover:border-cyan-400 hover:text-[var(--fs-fg)]"
              }`}
              title="透视当前焦点函数的内部状态机 / 控制流、前置守卫与核心变量"
            >
              <ScanSearch className="h-3.5 w-3.5" />
              逻辑透视
            </button>
          )}
          <button
            type="button"
            onClick={() => postToHost({ type: "SET_UI_MODE", mode: "STUDIO" })}
            className="flex items-center gap-1 rounded bg-[var(--fs-btn-bg)] px-2.5 py-1 text-[11px] font-semibold text-[var(--fs-btn-fg)] hover:opacity-90"
          >
            <Compass className="h-3.5 w-3.5" />
            升维全景/移植台
          </button>
        </div>
      </div>

      {/* Subheader summary */}
      {slice && (
        <div className="flex items-center justify-between border-b border-[var(--fs-border)] px-3 py-1 text-[11px] text-[var(--fs-muted)]">
          <div className="truncate">
            焦点: <span className="font-mono font-semibold text-cyan-300">{slice.center.name}()</span>
            <span className="mx-2">·</span>
            <span>上游 {slice.totalIncoming}</span>
            <span className="mx-1">/</span>
            <span>下游 {slice.totalOutgoing}</span>
            {selectedEdgeInfo && <span className="ml-3 text-amber-300">{selectedEdgeInfo}</span>}
          </div>
          {state.readyInfo && (
            <span className="shrink-0 font-mono text-[10px]">
              {state.readyInfo.domainProfile} · {state.readyInfo.sourceKind}
            </span>
          )}
        </div>
      )}

      {/* Optional LSP active call hints */}
      {lspHints.length > 0 && (
        <div className="flex items-center gap-1.5 overflow-x-auto border-b border-[var(--fs-border)] bg-emerald-500/10 px-3 py-1 text-[10px] text-emerald-200">
          <span className="shrink-0 font-semibold">LSP 语义补充:</span>
          {lspHints.slice(0, 6).map((h, i) => (
            <button
              key={i}
              type="button"
              onClick={() =>
                postToHost({
                  type: "JUMP_TO_SOURCE",
                  absPath: h.filePath,
                  line: h.line1Based,
                })
              }
              className="shrink-0 rounded border border-emerald-400/40 px-1.5 py-0.5 font-mono hover:bg-emerald-500/20"
            >
              {h.name}()
            </button>
          ))}
        </div>
      )}

      {/* Canvas + Optional Function X-Ray Drawer */}
      <div className="relative flex flex-1 min-h-0 overflow-hidden">
        <div className="relative flex-1 min-w-0 h-full">
        {!slice ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 p-6 text-center text-xs text-[var(--fs-muted)]">
            <p className="text-sm font-semibold text-[var(--fs-fg)]">FlowSight — 光标即焦点实时关系图</p>
            <p>在左侧 C / C++ 编辑器中点击任意函数定义或调用行，此处将毫秒级实时展示：</p>
            <p className="font-mono text-[11px] text-cyan-300">
              上游触发/Ops绑定 ➔ [★ 当前焦点函数] ➔ 下游调用/异步回调
            </p>
          </div>
        ) : (
          <ReactFlowProvider>
            <ReactFlow
              nodes={nodes}
              edges={edges}
              nodeTypes={nodeTypes}
              edgeTypes={edgeTypes}
              fitView
              fitViewOptions={{ padding: 0.2 }}
              minZoom={0.25}
              maxZoom={2}
              onNodeClick={(_, node) => {
                const sym = (node.data as ButterflyNodeData).symbol;
                if (sym.absPath) {
                  postToHost({
                    type: "JUMP_TO_SOURCE",
                    absPath: sym.absPath,
                    line: sym.lineStart,
                  });
                }
              }}
              onNodeDoubleClick={(_, node) => {
                postToHost({ type: "FOCUS_SYMBOL", symbolId: node.id });
              }}
              onEdgeClick={(_, edge) => {
                const ed = edge.data as RelationEdgeCustomData | undefined;
                const found = slice.edges.find((x) => x.id === edge.id);
                const msgParts = [
                  ed?.registeredAt ? `溯源: ${ed.registeredAt}` : "",
                  ed?.conditions?.length ? `条件: ${ed.conditions.join(" && ")}` : "",
                ].filter(Boolean);
                setSelectedEdgeInfo(msgParts.join(" | ") || null);

                const srcNode =
                  slice.center.id === edge.source
                    ? slice.center
                    : [...slice.upstreamNodes, ...slice.downstreamNodes].find(
                        (n) => n.id === edge.source
                      );
                if (srcNode?.absPath && found?.callSiteLine) {
                  postToHost({
                    type: "JUMP_TO_SOURCE",
                    absPath: srcNode.absPath,
                    line: found.callSiteLine,
                    conditionHint: msgParts.join(" · "),
                  });
                }
              }}
            >
              <Background gap={20} size={1} color="rgba(148,163,184,0.14)" />
              <Controls showInteractive={false} />
            </ReactFlow>
          </ReactFlowProvider>
        )}
        </div>
        {xraySymbolId && <FunctionXRayDrawer />}
      </div>

      {/* Legend */}
      <div className="flex flex-wrap items-center gap-3 border-t border-[var(--fs-border)] bg-[var(--fs-panel)] px-3 py-1 text-[10px] text-[var(--fs-muted)]">
        <span>单击节点/连线: 跳转源码</span>
        <span>双击节点: 设为中心</span>
        <span className="text-slate-300">━━ 直接调用</span>
        <span className="text-cyan-300">╌╌ .ops操作表</span>
        <span className="text-amber-300">╌╌ 异步回调/IRQ/Workqueue</span>
        <span className="text-purple-300">╌╌ __weak钩子</span>
        <span className="text-emerald-300">╌╌ C++虚函数派发</span>
      </div>
    </div>
  );
};
