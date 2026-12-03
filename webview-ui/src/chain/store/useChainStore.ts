import { create } from "zustand";
import { postToHost } from "../../vscodeApi";
import { FunctionXRayResponse } from "../../types";
import {
  ArchLayer,
  ProjectAnalysis,
  ViewMode,
} from "../types/analysis";

const EMPTY_PROJECT: ProjectAnalysis = {
  projectName: "FlowSight",
  archBits: 32,
  targetMcuHint: "VS Code Workspace",
  sourceKind: "LOCAL_WORKSPACE",
  files: {},
  nodes: {},
  edges: [],
  globals: [],
  entries: [],
};

interface ChainWebviewStore {
  project: ProjectAnalysis;
  nodeAbsPaths: Record<string, string>;
  fileAbsPaths: Record<string, string>;
  activeEntryId: string;
  viewMode: ViewMode;
  heatmapEnabled: boolean;
  showBindEdges: boolean;
  selectedNodeId: string | null;
  selectedEdgeId: string | null;
  expandedSnippetIds: Record<string, boolean>;
  collapsedSubtreeIds: Record<string, boolean>;
  layerOverrides: Record<string, ArchLayer>;
  leftHudOpen: boolean;

  // Standalone Function X-Ray drawer state
  xraySymbolId: string | null;
  xrayData: FunctionXRayResponse | null;
  xrayLoading: boolean;
  xrayError: string | null;

  syncFromFlowSight: (
    project: ProjectAnalysis,
    nodeAbsPaths: Record<string, string>,
    fileAbsPaths: Record<string, string>
  ) => void;
  setActiveEntry: (entryId: string) => void;
  setViewMode: (mode: ViewMode) => void;
  toggleHeatmap: () => void;
  toggleShowBindEdges: () => void;
  selectNode: (nodeId: string | null, jumpToSource?: boolean) => void;
  selectEdge: (edgeId: string | null, openInspector?: boolean) => void;
  openFileInEditor: (filePath: string, line?: number) => void;
  toggleSnippet: (nodeId: string) => void;
  toggleCollapseSubtree: (nodeId: string) => void;
  setNodeLayerOverride: (nodeId: string, layer: ArchLayer) => void;
  resetLayerOverrides: () => void;
  openFunctionXRay: (symbolId: string) => void;
  setFunctionXRayResult: (
    data: FunctionXRayResponse | null,
    error: string | null,
    requestedSymbolId?: string
  ) => void;
  closeFunctionXRay: () => void;
}

export const useChainStore = create<ChainWebviewStore>((set, get) => ({
  project: EMPTY_PROJECT,
  nodeAbsPaths: {},
  fileAbsPaths: {},
  activeEntryId: "",
  viewMode: "CANVAS",
  heatmapEnabled: false,
  showBindEdges: true,
  selectedNodeId: null,
  selectedEdgeId: null,
  expandedSnippetIds: {},
  collapsedSubtreeIds: {},
  layerOverrides: {},
  leftHudOpen: false,
  xraySymbolId: null,
  xrayData: null,
  xrayLoading: false,
  xrayError: null,

  syncFromFlowSight: (project, nodeAbsPaths, fileAbsPaths) =>
    set((state) => {
      const nextEntryId = project.entries[0]?.id ?? "";
      const isNewEntry = nextEntryId !== state.activeEntryId;
      return {
        project,
        nodeAbsPaths,
        fileAbsPaths,
        activeEntryId: nextEntryId,
        // Keep current selection if same entry refreshed (e.g. after layer override), else reset cleanly
        selectedNodeId: isNewEntry ? null : state.selectedNodeId,
        selectedEdgeId: isNewEntry ? null : state.selectedEdgeId,
        collapsedSubtreeIds: isNewEntry ? {} : state.collapsedSubtreeIds,
        layerOverrides: isNewEntry ? {} : state.layerOverrides,
      };
    }),

  setActiveEntry: (entryId) =>
    set({ activeEntryId: entryId, selectedNodeId: null, selectedEdgeId: null }),

  setViewMode: (mode) => set({ viewMode: mode }),

  toggleHeatmap: () => set((s) => ({ heatmapEnabled: !s.heatmapEnabled })),

  toggleShowBindEdges: () => set((s) => ({ showBindEdges: !s.showBindEdges })),

  selectNode: (nodeId, jumpToSource = false) => {
    const { project, nodeAbsPaths } = get();
    set({ selectedNodeId: nodeId, selectedEdgeId: null });
    if (nodeId && jumpToSource) {
      const fn = project.nodes[nodeId];
      const absPath = nodeAbsPaths[nodeId];
      if (fn && absPath) {
        postToHost({
          type: "JUMP_TO_SOURCE",
          absPath,
          line: fn.lineStart || 1,
        });
      }
    }
  },

  selectEdge: (edgeId, openInspector = false) => {
    const { project, nodeAbsPaths } = get();
    set({ selectedEdgeId: edgeId, selectedNodeId: null });
    if (edgeId && openInspector) {
      const edge = project.edges.find((e) => e.id === edgeId);
      if (edge) {
        const srcAbs = nodeAbsPaths[edge.source];
        const srcNode = project.nodes[edge.source];
        if (srcAbs) {
          postToHost({
            type: "JUMP_TO_SOURCE",
            absPath: srcAbs,
            line: edge.callSiteLine || srcNode?.lineStart || 1,
          });
        }
      }
    }
  },

  openFileInEditor: (filePath, line = 1) => {
    const { fileAbsPaths } = get();
    const absPath = fileAbsPaths[filePath] || filePath;
    if (absPath) {
      postToHost({
        type: "JUMP_TO_SOURCE",
        absPath,
        line,
      });
    }
  },

  toggleSnippet: (nodeId) =>
    set((s) => ({
      expandedSnippetIds: {
        ...s.expandedSnippetIds,
        [nodeId]: !s.expandedSnippetIds[nodeId],
      },
    })),

  toggleCollapseSubtree: (nodeId) =>
    set((s) => ({
      collapsedSubtreeIds: {
        ...s.collapsedSubtreeIds,
        [nodeId]: !s.collapsedSubtreeIds[nodeId],
      },
    })),

  setNodeLayerOverride: (nodeId, layer) => {
    set((s) => ({
      layerOverrides: { ...s.layerOverrides, [nodeId]: layer },
    }));
    postToHost({ type: "SET_LAYER_OVERRIDE", nodeId, layer });
  },

  resetLayerOverrides: () => {
    set({ layerOverrides: {} });
    postToHost({ type: "RESET_LAYER_OVERRIDES" });
  },

  openFunctionXRay: (symbolId) => {
    set({
      xraySymbolId: symbolId,
      xrayLoading: true,
      xrayError: null,
    });
    postToHost({ type: "LOAD_FUNCTION_XRAY", symbolId });
  },

  setFunctionXRayResult: (data, error, requestedSymbolId) =>
    set((s) => {
      if (!s.xraySymbolId) return s;
      const respId = requestedSymbolId || data?.symbolId;
      if (respId && respId !== s.xraySymbolId) return s;
      return {
        xrayData: data,
        xrayLoading: false,
        xrayError: error,
      };
    }),

  closeFunctionXRay: () =>
    set({
      xraySymbolId: null,
      xrayData: null,
      xrayLoading: false,
      xrayError: null,
    }),
}));
