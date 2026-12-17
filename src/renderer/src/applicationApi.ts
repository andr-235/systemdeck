/**
 * Application API Adapter — единственное место импорта @tauri-apps/api.
 * Feature-detect Tauri runtime: вне Tauri window.api выставляет legacy Preload.
 */
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  AppAPI,
  CleanerApi,
  CpuInfoApi,
  GpuInfoApi,
  LiveApi,
  StorageApi,
  SystemInfoApi,
  Unsubscribe,
} from '@shared/api';
import {
  IPC_CHANNELS,
  IPC_PUSH_CHANNELS,
  type IpcChannel,
  type IpcPushChannel,
} from '@shared/ipc/channels';
import { IPC_ERROR_CODES } from '@shared/ipc/errors';
import type {
  CleanerCancelRequest,
  CleanerDeleteRequest,
  CleanerDeleteResponse,
  CleanerPreviewRequest,
  CleanerPreviewResponse,
  CleanupProgressEvent,
  CpuInfoResponse,
  GpuInfoResponse,
  IpcResult,
  LiveSnapshot,
  LiveSubscribeRequest,
  LiveSubscribeResponse,
  PingRequest,
  PingResponse,
  ProcessSnapshot,
  ReportRendererErrorRequest,
  ScanProgressEvent,
  ScanResult,
  StorageScanStartRequest,
  SystemInfoResponse,
} from '@shared/ipc';

function errorDetails(error: unknown): { message: string; stack?: string } {
  if (error instanceof Error) {
    const details: { message: string; stack?: string } = { message: error.message };
    if (typeof error.stack === 'string') details.stack = error.stack;
    return details;
  }
  return { message: String(error) };
}

function reportAdapterFailure(message: string, error: unknown): void {
  const details = errorDetails(error);
  const request: ReportRendererErrorRequest = {
    scope: 'renderer',
    message: `${message}: ${details.message}`,
  };
  if (details.stack !== undefined) {
    request.stack = `${message}\n${details.stack}`;
  }
  // Raw invoke avoids recursion through invokeCommand; a failed report is ignored.
  void invoke<void>(IPC_CHANNELS.reportRendererError, { request }).catch(() => {});
}

async function invokeCommand<T>(
  command: IpcChannel,
  args?: Record<string, unknown>
): Promise<IpcResult<T>> {
  try {
    if (args === undefined) {
      return await invoke<IpcResult<T>>(command);
    }
    return await invoke<IpcResult<T>>(command, args);
  } catch (error) {
    console.error(`[applicationApi] invoke failed: ${command}`, error);
    reportAdapterFailure(`invoke failed: ${command}`, error);
    return {
      ok: false,
      error: { code: IPC_ERROR_CODES.INTERNAL, message: 'Internal error' },
    };
  }
}

function subscribePush<TPayload>(
  channel: IpcPushChannel,
  callback: (payload: TPayload) => void
): Unsubscribe {
  let disposed = false;
  let unlisten: (() => void) | null = null;
  void listen<TPayload>(channel, (event) => {
    if (!disposed) callback(event.payload);
  })
    .then((stop) => {
      if (disposed) {
        stop();
      } else {
        unlisten = stop;
      }
    })
    .catch((error: unknown) => {
      console.error(`[applicationApi] listen failed: ${channel}`, error);
      reportAdapterFailure(`listen failed: ${channel}`, error);
    });
  return () => {
    if (disposed) return;
    disposed = true;
    if (unlisten !== null) {
      unlisten();
      unlisten = null;
    }
  };
}

const cpu: CpuInfoApi = {
  getInfo: (): Promise<IpcResult<CpuInfoResponse>> =>
    invokeCommand<CpuInfoResponse>(IPC_CHANNELS.cpuInfo),
};

const system: SystemInfoApi = {
  getInfo: (): Promise<IpcResult<SystemInfoResponse>> =>
    invokeCommand<SystemInfoResponse>(IPC_CHANNELS.systemInfo),
};

const gpu: GpuInfoApi = {
  getInfo: (): Promise<IpcResult<GpuInfoResponse>> =>
    invokeCommand<GpuInfoResponse>(IPC_CHANNELS.gpuInfo),
};

const live: LiveApi = {
  subscribe: (request: LiveSubscribeRequest): Promise<IpcResult<LiveSubscribeResponse>> =>
    invokeCommand<LiveSubscribeResponse>(IPC_CHANNELS.liveSubscribe, { request }),
  unsubscribe: (): Promise<IpcResult<void>> => invokeCommand<void>(IPC_CHANNELS.liveUnsubscribe),
};

const storage: StorageApi = {
  startScan: (request: StorageScanStartRequest): Promise<IpcResult<void>> =>
    invokeCommand<void>(IPC_CHANNELS.storageScanStart, { request }),
  getScanResult: (volumeId: string): Promise<IpcResult<ScanResult | null>> =>
    invokeCommand<ScanResult | null>(IPC_CHANNELS.storageScanGet, { request: { volumeId } }),
  cancelScan: (): Promise<IpcResult<void>> => invokeCommand<void>(IPC_CHANNELS.storageScanCancel),
  onScanProgress: (callback: (event: ScanProgressEvent) => void): Unsubscribe =>
    subscribePush<ScanProgressEvent>(IPC_PUSH_CHANNELS.storageScanProgress, callback),
};

const cleaner: CleanerApi = {
  preview: (request: CleanerPreviewRequest): Promise<IpcResult<CleanerPreviewResponse>> =>
    invokeCommand<CleanerPreviewResponse>(IPC_CHANNELS.cleanerPreview, { request }),
  delete: (request: CleanerDeleteRequest): Promise<IpcResult<CleanerDeleteResponse>> =>
    invokeCommand<CleanerDeleteResponse>(IPC_CHANNELS.cleanerDelete, { request }),
  cancel: (request: CleanerCancelRequest): Promise<IpcResult<void>> =>
    invokeCommand<void>(IPC_CHANNELS.cleanerCancel, { request }),
  onProgress: (callback: (event: CleanupProgressEvent) => void): Unsubscribe =>
    subscribePush<CleanupProgressEvent>(IPC_PUSH_CHANNELS.cleanerProgress, callback),
};

const api: AppAPI = {
  ping: (request: PingRequest): Promise<IpcResult<PingResponse>> =>
    invokeCommand<PingResponse>(IPC_CHANNELS.ping, { request }),
  reportRendererError: (request: ReportRendererErrorRequest): Promise<IpcResult<void>> =>
    invokeCommand<void>(IPC_CHANNELS.reportRendererError, { request }),
  cpu,
  system,
  gpu,
  live,
  terminateProcess: (pid: number): Promise<IpcResult<void>> =>
    invokeCommand<void>(IPC_CHANNELS.processTerminate, { request: { pid } }),
  onLiveSnapshot: (callback: (snapshot: LiveSnapshot) => void): Unsubscribe =>
    subscribePush<LiveSnapshot>(IPC_PUSH_CHANNELS.liveSnapshot, callback),
  onProcessSnapshot: (callback: (snapshot: ProcessSnapshot) => void): Unsubscribe =>
    subscribePush<ProcessSnapshot>(IPC_PUSH_CHANNELS.processSnapshot, callback),
  storage,
  cleaner,
};

const isTauriRuntime = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

if (isTauriRuntime) {
  window.api = api;
}
