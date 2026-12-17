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
  const isFiniteNumber = (value) => typeof value === 'number' && Number.isFinite(value);
  const isNullableNumber = (value) => value === null || isFiniteNumber(value);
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
      Array.isArray(snapshot.network) &&
      Array.isArray(snapshot.gpu) &&
      Array.isArray(snapshot.temperatures)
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
          systemOk: false,
          cpuOk: false,
          liveOk: false,
        });
      }
      return;
    }
    clearInterval(timer);
    const storageOk = hasStorageShape(api);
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
    const liveOk = await checkLive(api);
    finish({
      hasApi: true,
      pingOk: pingOk,
      storageOk: storageOk,
      systemOk: systemOk,
      cpuOk: cpuOk,
      liveOk: liveOk,
    });
  }, 50);
})();
