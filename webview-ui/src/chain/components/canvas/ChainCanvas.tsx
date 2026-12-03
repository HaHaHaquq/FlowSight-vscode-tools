import React, { useEffect, useMemo, useCallback } from "react";
import {
  Background,
  BackgroundVariant,
  Controls,
  MiniMap,
  Node,
  ReactFlow,
  useEdgesState,
  useNodesState,
  useReactFlow,
  ReactFlowProvider,
} from "@xyflow/react";
import { SmartFunctionNode } from "./SmartFunctionNode";
import { SwimlaneBandNode } from "./SwimlaneBandNode";
import { InteractiveCallEdge } from "./InteractiveCallEdge";
import { useChainStore } from "../../store/useChainStore";
import {
  buildReactFlowGraph,
  detectLayerFromY,
  SWIMLANE_META,
} from "../../utils/layoutEngine";
import { StackMetricsResult } from "../../types/analysis";

const nodeTypes = {
  smartFunction: SmartFunctionNode,
  swimlaneBand: SwimlaneBandNode,
};

const edgeTypes = {
  interactiveCall: InteractiveCallEdge,
};

interface ChainCanvasInnerProps {
  stackMetrics: StackMetricsResult;
}

const ChainCanvasInner: React.FC<ChainCanvasInnerProps> = ({ stackMetrics }) => {
  const project = useChainStore((s) => s.project);
  const activeEntryId = useChainStore((s) => s.activeEntryId);
  const viewMode = useChainStore((s) => s.viewMode);
  const heatmapEnabled = useChainStore((s) => s.heatmapEnabled);
  const showBindEdges = useChainStore((s) => s.showBindEdges);
  const toggleShowBindEdges = useChainStore((s) => s.toggleShowBindEdges);
  const selectedNodeId = useChainStore((s) => s.selectedNodeId);
  const selectedEdgeId = useChainStore((s) => s.selectedEdgeId);
  const selectNode = useChainStore((s) => s.selectNode);
  const selectEdge = useChainStore((s) => s.selectEdge);
  const expandedSnippetIds = useChainStore((s) => s.expandedSnippetIds);
  const collapsedSubtreeIds = useChainStore((s) => s.collapsedSubtreeIds);
  const layerOverrides = useChainStore((s) => s.layerOverrides);
  const setNodeLayerOverride = useChainStore((s) => s.setNodeLayerOverride);

  const { fitView } = useReactFlow();

  const activeEntry = useMemo(
    () => project.entries.find((e) => e.id === activeEntryId) ?? project.entries[0],
    [project.entries, activeEntryId]
  );

  const computed = useMemo(
    () =>
      buildReactFlowGraph({
        entry: activeEntry,
        allNodes: project.nodes,
        allEdges: project.edges,
        viewMode,
        heatmapEnabled,
        showBindEdges,
        selectedNodeId,
        selectedEdgeId,
        expandedSnippetIds,
        collapsedSubtreeIds,
        layerOverrides,
        stackMetrics,
      }),
    [
      activeEntry,
      project.nodes,
      project.edges,
      viewMode,
      heatmapEnabled,
      showBindEdges,
      selectedNodeId,
      selectedEdgeId,
      expandedSnippetIds,
      collapsedSubtreeIds,
      layerOverrides,
      stackMetrics,
    ]
  );

  const [nodes, setNodes, onNodesChange] = useNodesState(computed.nodes);
  const [edges, setEdges, onEdgesChange] = useEdgesState(computed.edges);

  useEffect(() => {
    setNodes(computed.nodes);
    setEdges(computed.edges);
  }, [computed.nodes, computed.edges, setNodes, setEdges]);

  // Smooth fitView when switching entry or viewMode
  useEffect(() => {
    const timer = setTimeout(() => {
      fitView({ padding: 0.16, duration: 420 });
    }, 60);
    return () => clearTimeout(timer);
  }, [activeEntryId, viewMode, fitView]);

  // In SWIMLANE mode, dragging a function card vertically snaps it to the target architectural layer!
  const handleNodeDragStop = useCallback(
    (_event: React.MouseEvent | MouseEvent | TouchEvent, draggedNode: Node) => {
      if (viewMode !== "SWIMLANE") return;
      if (draggedNode.type !== "smartFunction") return;
      const newLayer = detectLayerFromY(draggedNode.position.y + 60);
      const currentLayer =
        layerOverrides[draggedNode.id] ?? project.nodes[draggedNode.id]?.layer;
      if (newLayer !== currentLayer) {
        setNodeLayerOverride(draggedNode.id, newLayer);
      }
    },
    [viewMode, layerOverrides, project.nodes, setNodeLayerOverride]
  );

  return (
    <div className="flex h-full w-full flex-col bg-[#0e131a]">
      <div className="relative flex-1 min-h-0 w-full">
        <ReactFlow
        nodes={nodes}
        edges={edges}
        onNodesChange={onNodesChange}
        onEdgesChange={onEdgesChange}
        onNodeDragStop={handleNodeDragStop}
        onPaneClick={() => {
          selectEdge(null, false);
          selectNode(null, false);
        }}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        minZoom={0.22}
        maxZoom={1.75}
        fitView
        proOptions={{ hideAttribution: true }}
      >
        <Background
          variant={BackgroundVariant.Dots}
          gap={24}
          size={1.1}
          color="#1d2736"
        />
        <Controls position="bottom-left" className="!mb-3 !ml-3" />
        <MiniMap
          position="bottom-left"
          className="!mb-3 !ml-14 !h-24 !w-40"
          maskColor="rgba(14, 19, 26, 0.72)"
          nodeColor={(n) => {
            if (n.type === "swimlaneBand") return "transparent";
            const layer =
              layerOverrides[n.id] ?? project.nodes[n.id]?.layer ?? "CORE";
            return SWIMLANE_META[layer].accentColor;
          }}
        />
        </ReactFlow>
      </div>

      {/* Bottom Compact Text Legend & Status Bar */}
      <div className="shrink-0 flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-t border-slate-300/12 bg-[#111722] px-3 py-1 text-[11px] leading-tight text-[#8d9cb0]">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5">
          <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
            <span className="h-0.5 w-3.5 bg-[#62748c]" /> 直接调用
          </span>
          <span className="inline-flex items-center gap-1.5 whitespace-nowrap text-[#9ed0dc]">
            <span className="h-0.5 w-3.5 border-t-2 border-dashed border-[#68a8b8]" /> 指针绑定
          </span>
          <span className="inline-flex items-center gap-1.5 whitespace-nowrap text-[#e6c494]">
            <span className="h-0.5 w-3.5 border-t-2 border-dashed border-[#d2a266]" /> 异步回调
          </span>
          <span className="inline-flex items-center gap-1.5 whitespace-nowrap text-[#d2c6ed]">
            <span className="h-0.5 w-3.5 border-t-2 border-dashed border-[#a58cc9]" /> __weak
          </span>
          <span className="whitespace-nowrap text-[#6f7e92]">
            · 单击连线查看分支条件与调用现场源码
          </span>
        </div>

        <div className="flex items-center gap-3 whitespace-nowrap">
          {selectedNodeId && project.nodes[selectedNodeId] && (
            <button
              type="button"
              onClick={() => selectNode(null, false)}
              className="whitespace-nowrap text-[#9fd4ff] hover:text-white transition-colors cursor-pointer"
              title="点击取消链路聚焦高亮（或单击画布空白处）"
            >
              ✦ 聚焦 {project.nodes[selectedNodeId].name}() 全链路 ×
            </button>
          )}
          <button
            type="button"
            onClick={toggleShowBindEdges}
            className={`whitespace-nowrap transition-colors cursor-pointer ${
              showBindEdges
                ? "text-[#9ed0dc] hover:text-[#cceaf2]"
                : "text-[#6f7e92] hover:text-[#cbd5e1]"
            }`}
            title="切换显示/隐藏仅赋值绑定函数指针的边，让主干执行流更清爽"
          >
            {showBindEdges ? "✓ 显示指针绑定边" : "○ 已隐藏指针绑定边"}
          </button>
        </div>
      </div>
    </div>
  );
};

export const ChainCanvas: React.FC<ChainCanvasInnerProps> = (props) => (
  <ReactFlowProvider>
    <ChainCanvasInner {...props} />
  </ReactFlowProvider>
);
