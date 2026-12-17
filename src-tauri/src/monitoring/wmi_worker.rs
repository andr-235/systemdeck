use std::sync::Arc;

use wmi::WMIConnection;

use crate::monitoring::cache::MonitorSource;
use crate::monitoring::worker::{Worker, WorkerError, ensure_open, map_worker_error};
use crate::util::logger::Logger;

#[derive(Default)]
pub struct WmiConnections {
    cimv2: Option<WMIConnection>,
    root_wmi: Option<WMIConnection>,
}

impl WmiConnections {
    pub fn cimv2(&mut self) -> Result<&WMIConnection, String> {
        ensure_open(&mut self.cimv2, || {
            WMIConnection::new().map_err(connection_error)
        })
    }

    pub fn root_wmi(&mut self) -> Result<&WMIConnection, String> {
        ensure_open(&mut self.root_wmi, || {
            WMIConnection::with_namespace_path("ROOT\\WMI").map_err(connection_error)
        })
    }
}

fn connection_error(error: wmi::WMIError) -> String {
    format!("WMI connection failed: {error}")
}

pub type WmiWorker = Worker<WmiConnections>;

impl Worker<WmiConnections> {
    pub fn new() -> Self {
        Self::with_name("WMI")
    }
}

impl Default for Worker<WmiConnections> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct WmiClient {
    worker: Arc<WmiWorker>,
    logger: Arc<Logger>,
}

impl WmiClient {
    pub fn new(worker: Arc<WmiWorker>, logger: Arc<Logger>) -> Self {
        Self { worker, logger }
    }

    pub fn query<T, F>(&self, namespace: WmiNamespace, job: F) -> Result<T, WorkerError>
    where
        T: Send + 'static,
        F: FnOnce(&WMIConnection) -> Result<T, String> + Send + 'static,
    {
        self.worker.query(move |connections| {
            let connection = match namespace {
                WmiNamespace::Cimv2 => connections.cimv2()?,
                WmiNamespace::RootWmi => connections.root_wmi()?,
            };
            job(connection)
        })
    }
}

#[derive(Clone, Copy)]
pub enum WmiNamespace {
    Cimv2,
    RootWmi,
}

pub struct WmiQuerySource<T> {
    client: WmiClient,
    namespace: WmiNamespace,
    query: fn(&WMIConnection) -> Result<T, String>,
    timeout_fallback: Option<fn() -> T>,
    timeout_message: &'static str,
    failure_message: &'static str,
}

impl<T> WmiQuerySource<T> {
    pub fn new(
        worker: Arc<WmiWorker>,
        logger: Arc<Logger>,
        namespace: WmiNamespace,
        query: fn(&WMIConnection) -> Result<T, String>,
        timeout_fallback: Option<fn() -> T>,
        timeout_message: &'static str,
        failure_message: &'static str,
    ) -> Self {
        Self {
            client: WmiClient::new(worker, logger),
            namespace,
            query,
            timeout_fallback,
            timeout_message,
            failure_message,
        }
    }
}

impl<T: Send + 'static> MonitorSource<T> for WmiQuerySource<T> {
    fn fetch(&self) -> Result<T, String> {
        let result = self.client.query(self.namespace, self.query);
        match result {
            Ok(value) => Ok(value),
            Err(error) => map_worker_error(
                &self.client.logger,
                "wmi",
                self.timeout_message,
                self.failure_message,
                error,
                self.timeout_fallback,
            ),
        }
    }
}
