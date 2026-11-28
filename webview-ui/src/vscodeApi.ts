interface VsCodeApi {
  postMessage: (msg: unknown) => void;
  getState: () => unknown;
  setState: (state: unknown) => void;
}

declare function acquireVsCodeApi(): VsCodeApi;

let cachedApi: VsCodeApi | null = null;

export function getVsCodeApi(): VsCodeApi {
  if (cachedApi) return cachedApi;
  if (typeof acquireVsCodeApi === "function") {
    cachedApi = acquireVsCodeApi();
    return cachedApi;
  }
  cachedApi = {
    postMessage: (msg) => console.log("[FlowSight webview postMessage]", msg),
    getState: () => ({}),
    setState: () => {},
  };
  return cachedApi;
}

export function postToHost(msg: Record<string, unknown>): void {
  getVsCodeApi().postMessage(msg);
}
