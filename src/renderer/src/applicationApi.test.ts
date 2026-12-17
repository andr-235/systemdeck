import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppAPI } from '@shared/api';
import { IPC_CHANNELS, IPC_PUSH_CHANNELS } from '@shared/ipc/channels';
import type { CleanupProgressEvent, ScanProgressEvent } from '@shared/ipc';

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }));

function setTauriRuntime(present: boolean): void {
  if (present) {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      value: {},
      configurable: true,
      writable: true,
    });
  } else {
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  }
}

function listenCallback<T>(index: number): (event: { payload: T }) => void {
  return mocks.listen.mock.calls[index][1];
}

async function loadAdapter(): Promise<AppAPI> {
  vi.resetModules();
  await import('./applicationApi');
  return window.api;
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.invoke.mockResolvedValue({ ok: true, data: undefined });
  mocks.listen.mockResolvedValue(() => {});
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  Reflect.deleteProperty(window, 'api');
});

afterEach(() => {
  vi.restoreAllMocks();
  Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
  Reflect.deleteProperty(window, 'api');
});

describe('Application API Adapter', () => {
  it('maps the full AppAPI surface to snake_case Tauri commands and payloads', async () => {
    setTauriRuntime(true);
    const api = await loadAdapter();

    const pingRequest = { version: 'sd-026' };
    const reportRequest = { scope: 'renderer' as const, message: 'boom' };
    const liveRequest = { intervalMs: 1000 };
    const scanStart = { volumeId: 'C:' };
    const cleanerPreview = { categories: ['user-temp' as const] };
    const cleanerDelete = { sessionId: 's', candidateIds: ['c'] };
    const cleanerCancel = { operationId: 'op' };

    await api.ping(pingRequest);
    await api.reportRendererError(reportRequest);
    await api.cpu.getInfo();
    await api.system.getInfo();
    await api.gpu.getInfo();
    await api.live.subscribe(liveRequest);
    await api.live.unsubscribe();
    await api.terminateProcess(42);
    await api.storage.startScan(scanStart);
    await api.storage.getScanResult('C:');
    await api.storage.cancelScan();
    await api.cleaner.preview(cleanerPreview);
    await api.cleaner.delete(cleanerDelete);
    await api.cleaner.cancel(cleanerCancel);

    expect(mocks.invoke.mock.calls).toEqual([
      [IPC_CHANNELS.ping, { request: pingRequest }],
      [IPC_CHANNELS.reportRendererError, { request: reportRequest }],
      [IPC_CHANNELS.cpuInfo],
      [IPC_CHANNELS.systemInfo],
      [IPC_CHANNELS.gpuInfo],
      [IPC_CHANNELS.liveSubscribe, { request: liveRequest }],
      [IPC_CHANNELS.liveUnsubscribe],
      [IPC_CHANNELS.processTerminate, { request: { pid: 42 } }],
      [IPC_CHANNELS.storageScanStart, { request: scanStart }],
      [IPC_CHANNELS.storageScanGet, { request: { volumeId: 'C:' } }],
      [IPC_CHANNELS.storageScanCancel],
      [IPC_CHANNELS.cleanerPreview, { request: cleanerPreview }],
      [IPC_CHANNELS.cleanerDelete, { request: cleanerDelete }],
      [IPC_CHANNELS.cleanerCancel, { request: cleanerCancel }],
    ]);
    expect(mocks.invoke.mock.calls.map(([command]) => command)).toEqual([
      'ping',
      'report_renderer_error',
      'cpu_info',
      'system_info',
      'gpu_info',
      'live_subscribe',
      'live_unsubscribe',
      'process_terminate',
      'storage_scan_start',
      'storage_scan_get',
      'storage_scan_cancel',
      'cleaner_preview',
      'cleaner_delete',
      'cleaner_cancel',
    ]);
  });

  it('passes successful IPC envelopes through unchanged', async () => {
    const envelope = { ok: true, data: { version: 'sd-026', matched: true } };
    mocks.invoke.mockResolvedValueOnce(envelope);
    setTauriRuntime(true);
    const api = await loadAdapter();

    await expect(api.ping({ version: 'sd-026' })).resolves.toEqual(envelope);
  });

  it('normalizes unexpected invoke rejections to INTERNAL and reports to Application Log', async () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
    mocks.invoke.mockRejectedValueOnce('secret reject stack');
    setTauriRuntime(true);
    const api = await loadAdapter();

    const result = await api.ping({ version: 'sd-026' });

    expect(result).toEqual({
      ok: false,
      error: { code: 'INTERNAL', message: 'Internal error' },
    });
    expect(JSON.stringify(result)).not.toContain('secret');
    expect(consoleError).toHaveBeenCalled();
    const reportCall = mocks.invoke.mock.calls.find(
      ([command]) => command === IPC_CHANNELS.reportRendererError
    );
    if (reportCall === undefined) throw new Error('reportRendererError was not invoked');
    expect(reportCall[1].request.scope).toBe('renderer');
    expect(reportCall[1].request.message).toContain('invoke failed: ping');
  });

  it('reports listen rejections to Application Log', async () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => {});
    mocks.listen.mockRejectedValueOnce(new Error('listen failed detail'));
    setTauriRuntime(true);
    const api = await loadAdapter();

    const unsubscribe = api.onLiveSnapshot(() => {});
    await Promise.resolve();
    await Promise.resolve();

    expect(consoleError).toHaveBeenCalled();
    const reportCall = mocks.invoke.mock.calls.find(
      ([command]) => command === IPC_CHANNELS.reportRendererError
    );
    if (reportCall === undefined) throw new Error('reportRendererError was not invoked');
    expect(reportCall[1].request.message).toContain('listen failed');
    unsubscribe();
  });

  it('subscribes all push channels through Tauri listen', async () => {
    setTauriRuntime(true);
    const api = await loadAdapter();

    api.onLiveSnapshot(() => {});
    api.onProcessSnapshot(() => {});
    api.storage.onScanProgress(() => {});
    api.cleaner.onProgress(() => {});

    expect(mocks.listen.mock.calls.map(([channel]) => channel)).toEqual([
      IPC_PUSH_CHANNELS.liveSnapshot,
      IPC_PUSH_CHANNELS.processSnapshot,
      IPC_PUSH_CHANNELS.storageScanProgress,
      IPC_PUSH_CHANNELS.cleanerProgress,
    ]);
  });

  it('delivers push payloads and unlistens on unsubscribe', async () => {
    const unlisten = vi.fn();
    mocks.listen.mockResolvedValue(unlisten);
    setTauriRuntime(true);
    const api = await loadAdapter();

    const received: ScanProgressEvent[] = [];
    const unsubscribe = api.storage.onScanProgress((event) => received.push(event));
    const handler = listenCallback<ScanProgressEvent>(0);
    const progress: ScanProgressEvent = { status: 'cancelled', volumeId: 'C:' };

    await Promise.resolve();
    handler({ payload: progress });
    expect(received).toEqual([progress]);

    unsubscribe();
    expect(unlisten).toHaveBeenCalledTimes(1);
    handler({ payload: progress });
    expect(received).toEqual([progress]);
    unsubscribe();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it('unlistens immediately when unsubscribed before listen resolves', async () => {
    let resolveListen: ((stop: () => void) => void) | undefined;
    mocks.listen.mockReturnValue(
      new Promise<() => void>((resolve) => {
        resolveListen = resolve;
      })
    );
    setTauriRuntime(true);
    const api = await loadAdapter();

    const received: CleanupProgressEvent[] = [];
    const unsubscribe = api.cleaner.onProgress((event) => received.push(event));
    const handler = listenCallback<CleanupProgressEvent>(0);
    const unlisten = vi.fn();

    unsubscribe();
    handler({
      payload: {
        operationId: 'op',
        sessionId: 's',
        status: 'cancelled',
        timestamp: 1,
        report: { items: [], total: 0, deleted: 0, skipped: 0, failed: 0, freedBytes: 0 },
      },
    });
    resolveListen?.(unlisten);
    await Promise.resolve();
    await Promise.resolve();

    expect(unlisten).toHaveBeenCalledTimes(1);
    expect(received).toEqual([]);
  });

  it('keeps existing window.api when Tauri runtime is absent', async () => {
    const existing = { marker: 'legacy-preload' };
    Object.defineProperty(window, 'api', {
      value: existing,
      configurable: true,
      writable: true,
    });

    vi.resetModules();
    await import('./applicationApi');

    expect(Reflect.get(window, 'api')).toBe(existing);
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it('does not expose window.api when Tauri runtime is absent and no preload ran', async () => {
    vi.resetModules();
    await import('./applicationApi');

    expect(Reflect.get(window, 'api')).toBeUndefined();
  });
});
