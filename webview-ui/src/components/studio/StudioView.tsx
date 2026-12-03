import React, { useEffect, useMemo, useState } from "react";
import {
  Activity,
  BookOpen,
  ClipboardCopy,
  FileCode2,
  Flame,
  FolderOutput,
  GitBranch,
  Layers,
  Network,
  ScanSearch,
  Wrench,
  Zap,
} from "lucide-react";
import { HostStatePayload } from "../../types";
import { postToHost } from "../../vscodeApi";
import { adaptFlowSightToChainProject } from "../../chain/adapter";
import { useChainStore } from "../../chain/store/useChainStore";
import { computeStackMetrics } from "../../chain/utils/graphMetrics";
import { ChainCanvas } from "../../chain/components/canvas/ChainCanvas";
import { StoryGuideView } from "../../chain/components/canvas/StoryGuideView";
import { SequenceTimelineView } from "../../chain/components/canvas/SequenceTimelineView";
import { FunctionXRayDrawer } from "./FunctionXRayDrawer";
import { StackMetricsResult, ViewMode } from "../../chain/types/analysis";

const EMPTY_STACK_METRICS: StackMetricsResult = {
  maxStackBytes: 0,
  maxDepth: 0,
  criticalPathNodeIds: [],
  criticalPathEdgeIds: [],
  largeStackNodeIds: [],
  recursionNodeIds: [],
  recursionEdgeIds: [],
  hasRecursion: false,
  runtimeReq: "BARE_METAL_READY",
  osApisUsed: [],
  stackKind: "MSP_BARE_METAL",
  budgetStackBytes: 1024,
  budgetSourceLabel: "MSP",
  budgetUsagePercent: 0,
  rtosOverflowRisk: "SAFE",
};

export const StudioView: React.FC<{ state: HostStatePayload }> = ({ state }) => {
  const [suInputOpen, setSuInputOpen] = useState(false);
  const [suText, setSuText] = useState("");
  const [portDrawerOpen, setPortDrawerOpen] = useState(false);

  const chain = state.studio;

  const project = useChainStore((s) => s.project);
  const viewMode = useChainStore((s) => s.viewMode);
  const setViewMode = useChainStore((s) => s.setViewMode);
  const heatmapEnabled = useChainStore((s) => s.heatmapEnabled);
  const toggleHeatmap = useChainStore((s) => s.toggleHeatmap);
  const layerOverrides = useChainStore((s) => s.layerOverrides);
  const selectedNodeId = useChainStore((s) => s.selectedNodeId);
  const selectedEdgeId = useChainStore((s) => s.selectedEdgeId);
  const selectEdge = useChainStore((s) => s.selectEdge);
  const nodeAbsPaths = useChainStore((s) => s.nodeAbsPaths);
  const syncFromFlowSight = useChainStore((s) => s.syncFromFlowSight);
  const xraySymbolId = useChainStore((s) => s.xraySymbolId);
  const openFunctionXRay = useChainStore((s) => s.openFunctionXRay);
  const closeFunctionXRay = useChainStore((s) => s.closeFunctionXRay);

  // Sync flowsightd FeatureChainPayload into Studio workbench store
  useEffect(() => {
    if (!chain) return;
    const adapted = adaptFlowSightToChainProject(chain, state.readyInfo);
    syncFromFlowSight(adapted.project, adapted.nodeAbsPaths, adapted.fileAbsPaths);
  }, [chain, state.readyInfo, syncFromFlowSight]);

  const activeEntry = project.entries[0];

  const stackMetrics = useMemo<StackMetricsResult>(() => {
    if (!activeEntry) {
      return EMPTY_STACK_METRICS;
    }
    return computeStackMetrics(
      activeEntry,
      project.nodes,
      project.edges,
      project.detectedMspStackBytes,
      project.mspStackSource
    );
  }, [activeEntry, project]);

  const selectedEdgeObj = useMemo(
    () => (selectedEdgeId ? project.edges.find((e) => e.id === selectedEdgeId) ?? null : null),
    [selectedEdgeId, project.edges]
  );

  if (!chain || !activeEntry) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 bg-[#0e131a] p-6 text-xs text-slate-400">
        <p>请先在左侧「FlowSight 功能入口」树中选择一个入口函数进入全景工作台。</p>
        <button
          type="button"
          onClick={() => postToHost({ type: "SET_UI_MODE", mode: "LIVE_BUTTERFLY" })}
          className="rounded-lg border border-sky-400/40 bg-sky-500/15 px-3 py-1.5 text-sky-200 hover:bg-sky-500/25 cursor-pointer"
        >
          返回实时双向蝴蝶图
        </button>
      </div>
    );
  }

  const sm = chain.stackMetrics;
  const pb = chain.portingBoundary;

  return (
    <div className="flex h-full w-full flex-col bg-[#0e131a] text-[#e6edf3]">
      {/* Studio Top Telemetry & View Switcher Bar */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-300/12 bg-[#141b26]/95 px-3 py-2 text-xs backdrop-blur-xl">
        <div className="flex items-center gap-2 min-w-0">
          <button
            type="button"
            onClick={() => postToHost({ type: "SET_UI_MODE", mode: "LIVE_BUTTERFLY" })}
            className="flex items-center gap-1 rounded-lg border border-[#7cc4fa]/40 bg-[#7cc4fa]/12 px-2 py-1 text-[11px] font-semibold text-[#b8e1ff] hover:bg-[#7cc4fa]/22 cursor-pointer"
            title="切换回 Source Insight 风格的光标跟随实时双向蝴蝶图"
          >
            <Zap className="h-3.5 w-3.5" /> 实时蝴蝶图
          </button>

          <span className="truncate font-mono text-sm font-bold text-slate-100">
            {chain.entryName}()
          </span>

          <span
            className={`rounded-full px-2 py-0.5 text-[10px] font-semibold ${
              sm.runtimeReq === "BARE_METAL_READY"
                ? "bg-[#69ad99]/20 text-[#9cd4c4] border border-[#69ad99]/35"
                : sm.runtimeReq === "LINUX_KERNEL_CONTEXT"
                ? "bg-[#d2a266]/20 text-[#ecc89a] border border-[#d2a266]/35"
                : "bg-[#859ce0]/20 text-[#b4c4f4] border border-[#859ce0]/35"
            }`}
          >
            {sm.runtimeReq === "BARE_METAL_READY"
              ? "🟢 裸机可用 (0 OS)"
              : sm.runtimeReq === "LINUX_KERNEL_CONTEXT"
              ? "🐧 Linux 内核"
              : "🔵 需 RTOS/OSAL"}
          </span>

          <span
            className={`rounded px-2 py-0.5 font-mono text-[10px] font-semibold ${
              sm.overflowRisk === "CRITICAL"
                ? "bg-[#c9858d]/22 text-[#f0b4bc] border border-[#c9858d]/45"
                : sm.overflowRisk === "WARNING"
                ? "bg-[#d2a266]/20 text-[#ecc89a] border border-[#d2a266]/40"
                : "bg-[#69ad99]/16 text-[#9cd4c4] border border-[#69ad99]/30"
            }`}
            title={sm.budgetSourceLabel}
          >
            WCS {sm.maxStackBytes}B / {sm.budgetStackBytes}B ({sm.budgetUsagePercent}%)
          </span>

          {sm.hasRecursion && (
            <span className="rounded bg-[#a58cc9]/22 px-2 py-0.5 text-[10px] font-bold text-[#d8c4f5] border border-[#a58cc9]/45">
              🔄 递归环
            </span>
          )}
        </div>

        {/* 4 Studio Views + Tools */}
        <div className="flex flex-wrap items-center gap-1.5">
          {(
            [
              ["STORY", "功能导览", BookOpen],
              ["CANVAS", "无界画布", Network],
              ["SWIMLANE", "四层泳道(移植)", Layers],
              ["SEQUENCE", "时序生命线", Activity],
            ] as Array<[ViewMode, string, React.FC<{ className?: string }>]>
          ).map(([id, label, Icon]) => (
            <button
              key={id}
              type="button"
              onClick={() => setViewMode(id)}
              className={`flex items-center gap-1 rounded-lg border px-2.5 py-1 text-[11px] transition-colors cursor-pointer ${
                viewMode === id
                  ? "border-[#7cc4fa]/70 bg-[#7cc4fa]/18 text-[#d4ecff] font-semibold"
                  : "border-slate-300/12 bg-[#101620] text-[#9aa7b8] hover:text-slate-100"
              }`}
            >
              <Icon className="h-3.5 w-3.5" /> {label}
            </button>
          ))}

          <button
            type="button"
            onClick={toggleHeatmap}
            className={`flex items-center gap-1 rounded-lg border px-2 py-1 text-[11px] cursor-pointer ${
              heatmapEnabled
                ? "border-[#c9858d]/70 bg-[#c9858d]/20 text-[#f0b4bc]"
                : "border-slate-300/12 bg-[#101620] text-[#9aa7b8] hover:text-slate-100"
            }`}
            title="高亮最坏情况最大栈深 (WCS) 路径"
          >
            <Flame className="h-3.5 w-3.5" /> 热力图
          </button>

          <button
            type="button"
            onClick={() => setSuInputOpen((v) => !v)}
            className="rounded-lg border border-slate-300/12 bg-[#101620] px-2 py-1 text-[11px] text-[#9aa7b8] hover:border-[#7cc4fa]/50 hover:text-slate-100 cursor-pointer"
          >
            .su 校准{sm.suCalibratedCount > 0 ? ` (${sm.suCalibratedCount})` : ""}
          </button>

          <button
            type="button"
            onClick={() => {
              const targetId = selectedNodeId || activeEntry.entryNodeId;
              if (xraySymbolId && xraySymbolId === targetId) {
                closeFunctionXRay();
              } else if (targetId) {
                setPortDrawerOpen(false);
                selectEdge(null, false);
                openFunctionXRay(targetId);
              }
            }}
            className={`flex items-center gap-1 rounded-lg border px-2.5 py-1 text-[11px] font-medium cursor-pointer ${
              xraySymbolId
                ? "border-[#7cc4fa]/70 bg-[#7cc4fa]/20 text-[#d4ecff]"
                : "border-slate-300/12 bg-[#101620] text-[#9aa7b8] hover:border-[#7cc4fa]/50 hover:text-slate-100"
            }`}
            title="打开独立函数逻辑透视面板（有状态机画 FSM 流转图，普通函数画执行步骤流）"
          >
            <ScanSearch className="h-3.5 w-3.5" /> 逻辑透视
          </button>

          <button
            type="button"
            onClick={() => {
              if (!portDrawerOpen) closeFunctionXRay();
              setPortDrawerOpen((v) => !v);
            }}
            className={`rounded-lg border px-2.5 py-1 text-[11px] font-medium cursor-pointer ${
              portDrawerOpen
                ? "border-[#69ad99]/60 bg-[#69ad99]/18 text-[#a6decb]"
                : "border-slate-300/12 bg-[#101620] text-[#9aa7b8] hover:text-slate-100"
            }`}
          >
            移植边界 ({pb.coreFilesToCopy.length})
          </button>
        </div>
      </div>

      {/* Optional .su Calibration Bar */}
      {suInputOpen && (
        <div className="flex items-center gap-2 border-b border-slate-300/12 bg-[#101620] px-3 py-2 text-xs">
          <textarea
            value={suText}
            onChange={(e) => setSuText(e.target.value)}
            placeholder="粘贴 GCC -fstack-usage (.su) 输出行，例如: core/app.c:120:6:process_pkt 144 static"
            className="h-12 flex-1 rounded-lg border border-slate-300/15 bg-[#0e131a] p-1.5 font-mono text-[11px] text-slate-200"
          />
          <button
            type="button"
            onClick={() => {
              postToHost({ type: "APPLY_SU_TEXT", suText });
              setSuInputOpen(false);
            }}
            className="rounded-lg bg-[#2563eb] px-3 py-1.5 text-white font-semibold hover:bg-[#1d4ed8] cursor-pointer"
          >
            应用校准
          </button>
        </div>
      )}

      {/* Main Content Area: Studio Views + Collapsible Porting/Edge Inspector */}
      <div className="flex flex-1 min-h-0 overflow-hidden relative">
        <div className="relative flex-1 min-w-0 h-full overflow-hidden">
          {viewMode === "STORY" ? (
            <StoryGuideView activeEntry={activeEntry} />
          ) : viewMode === "SEQUENCE" ? (
            <SequenceTimelineView activeEntry={activeEntry} stackMetrics={stackMetrics} />
          ) : (
            <ChainCanvas stackMetrics={stackMetrics} />
          )}
        </div>

        {/* Standalone Function X-Ray Drawer (mutually exclusive with Porting drawer) */}
        {xraySymbolId && <FunctionXRayDrawer />}

        {/* Right Porting & Edge Condition Inspector Drawer (no Monaco needed: VS Code IS the editor!) */}
        {!xraySymbolId && (portDrawerOpen || selectedEdgeObj) && (
          <div className="w-[330px] shrink-0 overflow-y-auto border-l border-slate-300/12 bg-[#141b26]/98 p-3 text-xs space-y-3">
            {selectedEdgeObj && (
              <div className="rounded-xl border border-[#7cc4fa]/40 bg-[#0e131a]/90 p-3 space-y-2">
                <div className="flex items-center justify-between">
                  <span className="flex items-center gap-1.5 font-semibold text-[#9fd4ff]">
                    <GitBranch className="h-3.5 w-3.5" /> 连线详情与分支条件
                  </span>
                  <button
                    type="button"
                    onClick={() => selectEdge(null, false)}
                    className="text-[10px] text-slate-400 hover:text-white cursor-pointer"
                  >
                    关闭 ×
                  </button>
                </div>
                <div className="font-mono text-[11px] text-slate-200">
                  {project.nodes[selectedEdgeObj.source]?.name ?? selectedEdgeObj.source}()
                  <span className="mx-1 text-[#d2a266]">→</span>
                  {project.nodes[selectedEdgeObj.target]?.name ?? selectedEdgeObj.target}()
                </div>
                {selectedEdgeObj.callSiteExpr && (
                  <pre className="overflow-auto rounded bg-black/40 p-2 font-mono text-[10px] text-cyan-100">
                    {selectedEdgeObj.callSiteExpr}
                  </pre>
                )}
                {selectedEdgeObj.registeredAt && (
                  <div className="rounded border border-[#d2a266]/35 bg-[#d2a266]/10 px-2 py-1 text-[10px] text-[#ecc89a]">
                    ⚡ 回调注册溯源: {selectedEdgeObj.registeredAt}
                  </div>
                )}
                {selectedEdgeObj.conditions && selectedEdgeObj.conditions.length > 0 && (
                  <div className="space-y-1">
                    <div className="text-[10px] text-slate-400">触发前置分支条件:</div>
                    {selectedEdgeObj.conditions.map((c, idx) => (
                      <div
                        key={idx}
                        className="rounded border border-slate-300/10 bg-[#141b26] px-2 py-1 font-mono text-[10px] text-sky-200"
                      >
                        {c}
                      </div>
                    ))}
                  </div>
                )}
                <div className="flex gap-1.5 pt-1">
                  <button
                    type="button"
                    onClick={() => {
                      const abs = nodeAbsPaths[selectedEdgeObj.source];
                      if (abs) {
                        postToHost({
                          type: "JUMP_TO_SOURCE",
                          absPath: abs,
                          line:
                            selectedEdgeObj.callSiteLine ||
                            project.nodes[selectedEdgeObj.source]?.lineStart ||
                            1,
                        });
                      }
                    }}
                    className="flex-1 rounded border border-[#7cc4fa]/40 bg-[#7cc4fa]/12 py-1 text-[10px] text-[#b8e1ff] hover:bg-[#7cc4fa]/22 cursor-pointer"
                  >
                    跳转调用现场
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      const abs = nodeAbsPaths[selectedEdgeObj.target];
                      if (abs) {
                        postToHost({
                          type: "JUMP_TO_SOURCE",
                          absPath: abs,
                          line: project.nodes[selectedEdgeObj.target]?.lineStart || 1,
                        });
                      }
                    }}
                    className="flex-1 rounded border border-[#69ad99]/40 bg-[#69ad99]/12 py-1 text-[10px] text-[#a6decb] hover:bg-[#69ad99]/22 cursor-pointer"
                  >
                    跳转目标实现
                  </button>
                </div>
              </div>
            )}

            <div className="space-y-2">
              <div className="flex items-center justify-between">
                <h4 className="font-bold text-[#9cd4c4] flex items-center gap-1.5">
                  <Wrench className="h-3.5 w-3.5" /> 移植依赖边界清单
                </h4>
                <span className="text-[10px] text-slate-400">
                  静态 RAM ~{pb.totalStaticRamBytes}B
                </span>
              </div>

              <div className="grid grid-cols-1 gap-1.5">
                <button
                  type="button"
                  onClick={() => postToHost({ type: "OPEN_ADAPTER_IN_EDITOR" })}
                  className="flex items-center justify-center gap-1.5 rounded-lg border border-[#69ad99]/45 bg-[#69ad99]/14 px-2.5 py-1.5 text-[11px] font-semibold text-[#a6decb] hover:bg-[#69ad99]/24 cursor-pointer"
                >
                  <FileCode2 className="h-3.5 w-3.5" /> 在编辑器打开 port_adapter.c 骨架
                </button>
                <button
                  type="button"
                  onClick={() => postToHost({ type: "EXPORT_PORTING_BUNDLE" })}
                  className="flex items-center justify-center gap-1.5 rounded-lg border border-[#7cc4fa]/45 bg-[#7cc4fa]/14 px-2.5 py-1.5 text-[11px] font-semibold text-[#b8e1ff] hover:bg-[#7cc4fa]/24 cursor-pointer"
                >
                  <FolderOutput className="h-3.5 w-3.5" /> 一键导出独立移植源码包
                </button>
                <button
                  type="button"
                  onClick={() => postToHost({ type: "COPY_AI_PROMPT" })}
                  className="flex items-center justify-center gap-1.5 rounded-lg border border-[#a58cc9]/45 bg-[#a58cc9]/14 px-2.5 py-1.5 text-[11px] font-semibold text-[#d8c4f5] hover:bg-[#a58cc9]/24 cursor-pointer"
                >
                  <ClipboardCopy className="h-3.5 w-3.5" /> 复制 AI 深度移植 Prompt
                </button>
              </div>
            </div>

            <div>
              <div className="mb-1 font-semibold text-slate-200">
                📁 必拷文件闭包 ({pb.coreFilesToCopy.length})
              </div>
              <div className="max-h-36 space-y-1 overflow-auto rounded-lg border border-slate-300/10 bg-[#0e131a] p-2 font-mono text-[10px]">
                {pb.coreFilesToCopy.map((f) => (
                  <div
                    key={f.file}
                    className="flex items-center justify-between gap-2 text-slate-300"
                    title={f.absPath || f.file}
                  >
                    <span className="truncate">{f.file}</span>
                    <span className="shrink-0 text-[9px] text-slate-500">
                      {f.functionCount} fn
                    </span>
                  </div>
                ))}
              </div>
            </div>

            <div>
              <div className="mb-1 font-semibold text-[#e6b3ba]">
                🔌 需替换底层接口 ({pb.halInterfacesToReplace.length})
              </div>
              <div className="max-h-40 space-y-1 overflow-auto rounded-lg border border-slate-300/10 bg-[#0e131a] p-2 font-mono text-[10px]">
                {pb.halInterfacesToReplace.length === 0 ? (
                  <div className="text-slate-500">无外部 HAL 接口依赖</div>
                ) : (
                  pb.halInterfacesToReplace.map((h) => (
                    <div key={h.node.id} className="flex items-center justify-between gap-2">
                      <span className="truncate text-[#f0b4bc]">{h.node.name}()</span>
                      <span className="shrink-0 text-[9px] text-slate-500">
                        {h.node.isWeak ? "__weak" : h.node.file}
                      </span>
                    </div>
                  ))
                )}
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
