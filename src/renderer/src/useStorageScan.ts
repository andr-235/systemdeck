import { useCallback, useEffect, useRef, useState } from 'react';
import type { ScanProgressEvent, ScanResult } from '@shared/ipc';

export type ScanningProgress = Extract<ScanProgressEvent, { status: 'scanning' }>;

export type StorageScanState =
  | { status: 'idle'; volumeId: string }
  | { status: 'scanning'; volumeId: string; progress: ScanningProgress | null }
  | {
      status: 'complete';
      volumeId: string;
      result: ScanResult;
      progress: ScanningProgress | null;
    }
  | { status: 'cancelled'; volumeId: string }
  | { status: 'failed'; volumeId: string; message: string };

const EMPTY_RESULT_MESSAGE = 'Результат сканирования недоступен';

/**
 * Жизненный цикл сканирования одного тома (ADR 0013): подписка на push-события,
 * чтение закешированного результата, действия start/cancel. Пуш-события — источник
 * истины; getScanResult заполняет состояние сразу после монтирования и при лёгком
 * complete без result (ADR 0019).
 */
export function useStorageScan(volumeId: string): {
  state: StorageScanState;
  startScan: () => void;
  cancelScan: () => void;
} {
  const [state, setState] = useState<StorageScanState>({ status: 'idle', volumeId });
  const requestToken = useRef(0);

  useEffect(() => {
    let disposed = false;
    const isCurrent = (token: number): boolean => !disposed && requestToken.current === token;

    const fetchResult = async (emptyIsFailure: boolean): Promise<void> => {
      const token = ++requestToken.current;
      let result: Awaited<ReturnType<typeof window.api.storage.getScanResult>>;
      try {
        result = await window.api.storage.getScanResult(volumeId);
      } catch (error) {
        if (isCurrent(token)) {
          setState({
            status: 'failed',
            volumeId,
            message: error instanceof Error ? error.message : String(error),
          });
        }
        return;
      }
      if (!isCurrent(token)) return;
      if (!result.ok) {
        setState({ status: 'failed', volumeId, message: result.error.message });
        return;
      }
      if (result.data) {
        setState({ status: 'complete', volumeId, result: result.data, progress: null });
        return;
      }
      if (emptyIsFailure) {
        setState({ status: 'failed', volumeId, message: EMPTY_RESULT_MESSAGE });
        return;
      }
      setState((prev) =>
        prev.status === 'scanning' || prev.status === 'complete'
          ? prev
          : { status: 'idle', volumeId }
      );
    };

    const unsubscribe = window.api.storage.onScanProgress((event) => {
      if (disposed || event.volumeId !== volumeId) return;
      switch (event.status) {
        case 'scanning':
          requestToken.current += 1;
          setState((prev) => {
            if (prev.status === 'scanning') {
              return { ...prev, progress: event };
            }
            return { status: 'scanning', volumeId, progress: event };
          });
          return;
        case 'complete':
          if (event.result !== undefined) {
            requestToken.current += 1;
            setState({
              status: 'complete',
              volumeId,
              result: event.result,
              progress: null,
            });
            return;
          }
          void fetchResult(true);
          return;
        case 'cancelled':
          requestToken.current += 1;
          setState({ status: 'cancelled', volumeId });
          return;
        case 'failed':
          requestToken.current += 1;
          setState({ status: 'failed', volumeId, message: event.message });
          return;
      }
    });

    void fetchResult(false);

    return () => {
      disposed = true;
      requestToken.current += 1;
      unsubscribe();
    };
  }, [volumeId]);

  const startScan = useCallback(() => {
    requestToken.current += 1;
    setState((prev) =>
      prev.status === 'scanning'
        ? prev
        : {
            status: 'scanning',
            volumeId,
            progress: prev.status === 'complete' ? prev.progress : null,
          }
    );
    void window.api.storage.startScan({ volumeId }).then((result) => {
      if (!result.ok) {
        setState((prev) =>
          prev.status === 'scanning'
            ? { status: 'failed', volumeId, message: result.error.message }
            : prev
        );
      }
    });
  }, [volumeId]);

  const cancelScan = useCallback(() => {
    requestToken.current += 1;
    setState({ status: 'cancelled', volumeId });
    void window.api.storage.cancelScan();
  }, [volumeId]);

  return { state, startScan, cancelScan };
}
