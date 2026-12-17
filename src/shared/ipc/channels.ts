export const IPC_CHANNELS = {
  ping: 'ping',
  reportRendererError: 'report_renderer_error',
  cpuInfo: 'cpu_info',
  systemInfo: 'system_info',
  gpuInfo: 'gpu_info',
  liveSubscribe: 'live_subscribe',
  liveUnsubscribe: 'live_unsubscribe',
  processTerminate: 'process_terminate',
  storageScanStart: 'storage_scan_start',
  storageScanGet: 'storage_scan_get',
  storageScanCancel: 'storage_scan_cancel',
  cleanerPreview: 'cleaner_preview',
  cleanerDelete: 'cleaner_delete',
  cleanerCancel: 'cleaner_cancel',
} as const;

export type IpcChannel = (typeof IPC_CHANNELS)[keyof typeof IPC_CHANNELS];

/**
 * Push-каналы Main → Renderer (Tauri events / legacy Electron webContents.send).
 * Отделены от IPC_CHANNELS, т.к. это не request/response-каналы,
 * а однонаправленные события с батчами Live/Process Snapshot (ADR 0008).
 */
export const IPC_PUSH_CHANNELS = {
  liveSnapshot: 'systemdeck:push:live:snapshot',
  processSnapshot: 'systemdeck:push:process:snapshot',
  storageScanProgress: 'systemdeck:push:storage:scan:progress',
  cleanerProgress: 'systemdeck:push:cleaner:progress',
} as const;

export type IpcPushChannel = (typeof IPC_PUSH_CHANNELS)[keyof typeof IPC_PUSH_CHANNELS];
