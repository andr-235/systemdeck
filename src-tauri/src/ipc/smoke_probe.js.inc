(() => {
  const finish = (result) => {
    try {
      const internals = window.__TAURI_INTERNALS__;
      const done =
        internals && typeof internals.invoke === 'function'
          ? internals.invoke('smoke_report', { result })
          : null;
      if (done && typeof done.catch === 'function') done.catch(() => {});
    } catch (_) {}
  };
  const hasStorageShape = (api) => {
    const storage = api && api.storage;
    return (
      !!storage &&
      typeof storage.startScan === 'function' &&
      typeof storage.getScanResult === 'function' &&
      typeof storage.cancelScan === 'function' &&
      typeof storage.onScanProgress === 'function'
    );
  };
  const nullableString = (value) => value === null || typeof value === 'string';
  const nullableNumber = (value) => value === null || typeof value === 'number';
  const hasSystemInfoShape = (info) =>
    !!info &&
    typeof info === 'object' &&
    typeof info.osName === 'string' &&
    typeof info.osVersion === 'string' &&
    typeof info.osBuild === 'string' &&
    typeof info.hostname === 'string' &&
    typeof info.uptimeSeconds === 'number' &&
    typeof info.arch === 'string' &&
    nullableString(info.manufacturer) &&
    nullableString(info.systemModel) &&
    nullableString(info.motherboardManufacturer) &&
    nullableString(info.motherboardProduct) &&
    nullableNumber(info.installedRamBytes);
  const hasCpuInfoShape = (info) =>
    !!info &&
    typeof info === 'object' &&
    typeof info.model === 'string' &&
    typeof info.clockMhz === 'number' &&
    typeof info.logicalCores === 'number' &&
    nullableNumber(info.physicalCores);
  const hasGpuAdapterShape = (adapter) =>
    !!adapter &&
    typeof adapter === 'object' &&
    typeof adapter.name === 'string' &&
    nullableString(adapter.vendor) &&
    nullableNumber(adapter.dedicatedMemoryBytes) &&
    nullableNumber(adapter.sharedMemoryBytes) &&
    nullableString(adapter.driverVersion);
  const hasGpuInfoShape = (info) =>
    !!info &&
    typeof info === 'object' &&
    Array.isArray(info.adapters) &&
    info.adapters.every(hasGpuAdapterShape);
  const isFiniteNumber = (value) => typeof value === 'number' && Number.isFinite(value);
  const isNullableNumber = (value) => value === null || isFiniteNumber(value);
  const hasDiskShape = (disk) =>
    !!disk &&
    typeof disk === 'object' &&
    typeof disk.id === 'string' &&
    nullableString(disk.name) &&
    nullableString(disk.fileSystem) &&
    isFiniteNumber(disk.total) &&
    isNullableNumber(disk.used) &&
    isNullableNumber(disk.free) &&
    isNullableNumber(disk.percent);
  const hasNetworkShape = (nic) =>
    !!nic &&
    typeof nic === 'object' &&
    typeof nic.id === 'string' &&
    typeof nic.name === 'string' &&
    isFiniteNumber(nic.rxBytesPerSec) &&
    isFiniteNumber(nic.txBytesPerSec);
  const hasGpuUtilShape = (entry) =>
    !!entry && typeof entry === 'object' && isNullableNumber(entry.utilization);
  const hasTemperatureShape = (entry) =>
    !!entry &&
    typeof entry === 'object' &&
    typeof entry.sensor === 'string' &&
    isFiniteNumber(entry.valueC);
  const hasProcessEntryShape = (entry) =>
    !!entry &&
    typeof entry === 'object' &&
    typeof entry.pid === 'number' &&
    typeof entry.name === 'string' &&
    isNullableNumber(entry.cpuPercent) &&
    typeof entry.workingSetBytes === 'number' &&
    nullableString(entry.execPath) &&
    typeof entry.protected === 'boolean' &&
    nullableString(entry.commandLine) &&
    typeof entry.threadCount === 'number' &&
    isNullableNumber(entry.creationTime) &&
    nullableNumber(entry.parentPid);
  const isValidProcessSnapshot = (snapshot) =>
    !!snapshot &&
    typeof snapshot === 'object' &&
    isFiniteNumber(snapshot.timestamp) &&
    Array.isArray(snapshot.processes) &&
    snapshot.processes.every(hasProcessEntryShape);
  const fileTypeCategories = [
    'Documents',
    'Images',
    'Video',
    'Audio',
    'Archives',
    'Installers',
    'Code',
    'System',
    'Other',
  ];
  const isFileTypeCategory = (value) =>
    typeof value === 'string' && fileTypeCategories.includes(value);
  const hasLargestFileShape = (entry) =>
    !!entry &&
    typeof entry === 'object' &&
    typeof entry.path === 'string' &&
    typeof entry.name === 'string' &&
    isFiniteNumber(entry.sizeBytes) &&
    isFileTypeCategory(entry.category);
  const hasFileTypeTotalShape = (entry) =>
    !!entry &&
    typeof entry === 'object' &&
    isFileTypeCategory(entry.category) &&
    isFiniteNumber(entry.sizeBytes) &&
    isFiniteNumber(entry.fileCount);
  const hasDirectoryNodeShape = (node, depth = 0) => {
    if (!node || typeof node !== 'object' || depth > 64) return false;
    return (
      typeof node.name === 'string' &&
      typeof node.path === 'string' &&
      isFiniteNumber(node.sizeBytes) &&
      isFiniteNumber(node.filesBytes) &&
      isFiniteNumber(node.fileCount) &&
      typeof node.inaccessible === 'boolean' &&
      Array.isArray(node.children) &&
      node.children.every((child) => hasDirectoryNodeShape(child, depth + 1))
    );
  };
  const isValidScanResult = (result) =>
    !!result &&
    typeof result === 'object' &&
    typeof result.volumeId === 'string' &&
    isFiniteNumber(result.timestamp) &&
    isFiniteNumber(result.durationMs) &&
    isFiniteNumber(result.totalBytes) &&
    isFiniteNumber(result.fileCount) &&
    isFiniteNumber(result.inaccessibleDirectories) &&
    hasDirectoryNodeShape(result.tree) &&
    Array.isArray(result.largestFiles) &&
    result.largestFiles.every(hasLargestFileShape) &&
    Array.isArray(result.typeTotals) &&
    result.typeTotals.every(hasFileTypeTotalShape);
  const isFailureCode = (result, code) =>
    !!result &&
    result.ok === false &&
    !!result.error &&
    result.error.code === code &&
    !('stack' in result.error);
  const checkStorageGet = async (api) => {
    if (!api || !api.storage || typeof api.storage.getScanResult !== 'function') {
      return false;
    }
    try {
      const result = await api.storage.getScanResult('C:');
      return (
        !!result &&
        result.ok === true &&
        (result.data === null || isValidScanResult(result.data))
      );
    } catch (_) {
      return false;
    }
  };
  const checkStorageValidation = async (api) => {
    if (
      !api ||
      !api.storage ||
      typeof api.storage.getScanResult !== 'function' ||
      typeof api.storage.startScan !== 'function'
    ) {
      return false;
    }
    try {
      const getInvalid = await api.storage.getScanResult('invalid');
      const startInvalid = await api.storage.startScan({ volumeId: 'invalid' });
      return (
        isFailureCode(getInvalid, 'VALIDATION_FAILED') &&
        isFailureCode(startInvalid, 'VALIDATION_FAILED')
      );
    } catch (_) {
      return false;
    }
  };
  const checkStorageCancel = async (api) => {
    if (!api || !api.storage || typeof api.storage.cancelScan !== 'function') {
      return false;
    }
    try {
      const result = await api.storage.cancelScan();
      return isFailureCode(result, 'SCAN_NOT_ACTIVE');
    } catch (_) {
      return false;
    }
  };
  const isValidLiveSnapshot = (snapshot) => {
    if (!snapshot || typeof snapshot !== 'object') return false;
    if (!isFiniteNumber(snapshot.timestamp)) return false;
    const cpu = snapshot.cpu;
    if (!cpu || typeof cpu !== 'object') return false;
    if (!isNullableNumber(cpu.overall)) return false;
    if (!Array.isArray(cpu.perCore) || !cpu.perCore.every(isNullableNumber)) return false;
    const memory = snapshot.memory;
    if (!memory || typeof memory !== 'object') return false;
    if (
      !isNullableNumber(memory.total) ||
      !isNullableNumber(memory.used) ||
      !isNullableNumber(memory.available) ||
      !isNullableNumber(memory.percent)
    )
      return false;
    const swap = memory.swap;
    if (swap !== null) {
      if (!swap || typeof swap !== 'object') return false;
      if (
        !isFiniteNumber(swap.total) ||
        !isFiniteNumber(swap.used) ||
        !isFiniteNumber(swap.percent)
      )
        return false;
    }
    return (
      Array.isArray(snapshot.disks) &&
      snapshot.disks.every(hasDiskShape) &&
      Array.isArray(snapshot.network) &&
      snapshot.network.every(hasNetworkShape) &&
      Array.isArray(snapshot.gpu) &&
      snapshot.gpu.every(hasGpuUtilShape) &&
      Array.isArray(snapshot.temperatures) &&
      snapshot.temperatures.every(hasTemperatureShape)
    );
  };
  const checkLive = async (api) => {
    if (
      !api ||
      !api.live ||
      typeof api.live.subscribe !== 'function' ||
      typeof api.live.unsubscribe !== 'function' ||
      typeof api.onLiveSnapshot !== 'function'
    ) {
      return false;
    }
    let resolveSnapshot = null;
    const snapshotPromise = new Promise((resolve) => {
      resolveSnapshot = resolve;
    });
    let listenerUnsubscribe = null;
    let timeoutId = null;
    try {
      listenerUnsubscribe = api.onLiveSnapshot((snapshot) => {
        if (resolveSnapshot) {
          const resolve = resolveSnapshot;
          resolveSnapshot = null;
          resolve(snapshot);
        }
      });
      await new Promise((resolve) => setTimeout(resolve, 100));
      const result = await api.live.subscribe({ intervalMs: 500 });
      if (!result || result.ok !== true || !result.data || result.data.intervalMs !== 500) {
        return false;
      }
      const snapshot = await Promise.race([
        snapshotPromise,
        new Promise((resolve) => {
          timeoutId = setTimeout(() => resolve(null), 5000);
        }),
      ]);
      return isValidLiveSnapshot(snapshot);
    } catch (_) {
      return false;
    } finally {
      if (timeoutId !== null) clearTimeout(timeoutId);
      if (typeof listenerUnsubscribe === 'function') {
        try {
          listenerUnsubscribe();
        } catch (_) {}
      }
      try {
        await api.live.unsubscribe();
      } catch (_) {}
    }
  };
  const checkProcessSnapshot = async (api) => {
    if (
      !api ||
      typeof api.onProcessSnapshot !== 'function' ||
      !api.live ||
      typeof api.live.subscribe !== 'function' ||
      typeof api.live.unsubscribe !== 'function'
    ) {
      return false;
    }
    let resolveSnapshot = null;
    const snapshotPromise = new Promise((resolve) => {
      resolveSnapshot = resolve;
    });
    let listenerUnsubscribe = null;
    let timeoutId = null;
    try {
      listenerUnsubscribe = api.onProcessSnapshot((snapshot) => {
        if (resolveSnapshot) {
          const resolve = resolveSnapshot;
          resolveSnapshot = null;
          resolve(snapshot);
        }
      });
      await new Promise((resolve) => setTimeout(resolve, 100));
      const result = await api.live.subscribe({ intervalMs: 500 });
      if (!result || result.ok !== true) {
        return false;
      }
      const snapshot = await Promise.race([
        snapshotPromise,
        new Promise((resolve) => {
          timeoutId = setTimeout(() => resolve(null), 5000);
        }),
      ]);
      return isValidProcessSnapshot(snapshot);
    } catch (_) {
      return false;
    } finally {
      if (timeoutId !== null) clearTimeout(timeoutId);
      if (typeof listenerUnsubscribe === 'function') {
        try {
          listenerUnsubscribe();
        } catch (_) {}
      }
      try {
        await api.live.unsubscribe();
      } catch (_) {}
    }
  };
  const checkCleaner = async (api) => {
    if (
      !api ||
      !api.cleaner ||
      typeof api.cleaner.preview !== 'function' ||
      typeof api.cleaner.delete !== 'function' ||
      typeof api.cleaner.cancel !== 'function'
    ) {
      return false;
    }
    try {
      const emptyPreview = await api.cleaner.preview({ categories: [] });
      const invalidPreview = await api.cleaner.preview({ categories: ['unknown-category'] });
      const invalidDelete = await api.cleaner.delete({});
      const unknownSession = await api.cleaner.delete({
        sessionId: 'smoke-missing-session',
        candidateIds: ['smoke-candidate'],
      });
      const cancel = await api.cleaner.cancel({ operationId: 'smoke-missing-operation' });
      return (
        isFailureCode(emptyPreview, 'VALIDATION_FAILED') &&
        isFailureCode(invalidPreview, 'VALIDATION_FAILED') &&
        isFailureCode(invalidDelete, 'VALIDATION_FAILED') &&
        isFailureCode(unknownSession, 'CLEAN_SESSION_NOT_FOUND') &&
        !!cancel &&
        cancel.ok === true &&
        cancel.data === null
      );
    } catch (_) {
      return false;
    }
  };
  const checkProcessTerminate = async (api) => {
    if (!api || typeof api.terminateProcess !== 'function') {
      return false;
    }
    const rejected = (result) =>
      !!result &&
      result.ok === false &&
      !!result.error &&
      result.error.code === 'VALIDATION_FAILED' &&
      !('stack' in result.error);
    try {
      const zero = await api.terminateProcess(0);
      const negative = await api.terminateProcess(-1);
      return rejected(zero) && rejected(negative);
    } catch (_) {
      return false;
    }
  };
  const startedAt = Date.now();
  const timer = setInterval(async () => {
    const api = window.api;
    if (!api) {
      if (Date.now() - startedAt > 15000) {
        clearInterval(timer);
        finish({
          hasApi: false,
          pingOk: false,
          storageOk: false,
          storageGetOk: false,
          storageValidationOk: false,
          storageCancelOk: false,
          systemOk: false,
          cpuOk: false,
          gpuOk: false,
          liveOk: false,
          processOk: false,
          terminateOk: false,
          cleanerOk: false,
        });
      }
      return;
    }
    clearInterval(timer);
    const storageOk = hasStorageShape(api);
    const storageGetOk = await checkStorageGet(api);
    const storageValidationOk = await checkStorageValidation(api);
    const storageCancelOk = await checkStorageCancel(api);
    let pingOk = false;
    try {
      if (typeof api.ping === 'function') {
        const ping = await api.ping({ version: '__CONTRACT_VERSION__' });
        pingOk = !!(ping && ping.ok === true && ping.data && ping.data.matched === true);
      }
    } catch (_) {}
    let systemOk = false;
    try {
      if (api.system && typeof api.system.getInfo === 'function') {
        const system = await api.system.getInfo();
        systemOk = !!(system && system.ok === true && hasSystemInfoShape(system.data));
      }
    } catch (_) {}
    let cpuOk = false;
    try {
      if (api.cpu && typeof api.cpu.getInfo === 'function') {
        const cpu = await api.cpu.getInfo();
        cpuOk = !!(cpu && cpu.ok === true && hasCpuInfoShape(cpu.data));
      }
    } catch (_) {}
    let gpuOk = false;
    try {
      if (api.gpu && typeof api.gpu.getInfo === 'function') {
        const gpuInfo = await api.gpu.getInfo();
        gpuOk = !!(gpuInfo && gpuInfo.ok === true && hasGpuInfoShape(gpuInfo.data));
      }
    } catch (_) {}
    const liveOk = await checkLive(api);
    const processOk = await checkProcessSnapshot(api);
    const terminateOk = await checkProcessTerminate(api);
    const cleanerOk = await checkCleaner(api);
    finish({
      hasApi: true,
      pingOk: pingOk,
      storageOk: storageOk,
      storageGetOk: storageGetOk,
      storageValidationOk: storageValidationOk,
      storageCancelOk: storageCancelOk,
      systemOk: systemOk,
      cpuOk: cpuOk,
      gpuOk: gpuOk,
      liveOk: liveOk,
      processOk: processOk,
      terminateOk: terminateOk,
      cleanerOk: cleanerOk,
    });
  }, 50);
})();
