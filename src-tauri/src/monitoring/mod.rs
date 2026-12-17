macro_rules! modules {
    ($($name:ident),* $(,)?) => {
        $(pub mod $name;)*
    };
}

modules!(
    cache,
    collector,
    cpu,
    cpu_info,
    disk,
    gpu,
    gpu_info,
    live_scheduler,
    memory,
    network,
    pdh_worker,
    process,
    process_monitor,
    snapshot,
    system_info,
    temperature,
    wmi_worker,
    worker,
);
