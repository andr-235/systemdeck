use crate::ipc::wrapper::define_info_command;
use crate::monitoring::cpu_info::CpuInfoResponse;

define_info_command!(
    handle_cpu_info,
    cpu_info,
    "cpu_info",
    cpu_info_monitor_arc,
    CpuInfoResponse
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;

    #[test]
    fn cpu_info_response_mirrors_shared_contract_json() {
        let (state, path) = test_support::state_with_cpu_source(Ok(CpuInfoResponse {
            model: "Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz".to_owned(),
            clock_mhz: 3600,
            logical_cores: 8,
            physical_cores: Some(8),
        }));
        let response = handle_cpu_info(&state);
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            r#"{"ok":true,"data":{"model":"Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz","clockMhz":3600,"logicalCores":8,"physicalCores":8}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn cpu_info_physical_cores_unavailable_serializes_as_null() {
        let (state, path) = test_support::state_with_cpu_source(Ok(CpuInfoResponse {
            model: "CPU".to_owned(),
            clock_mhz: 0,
            logical_cores: 4,
            physical_cores: None,
        }));
        let response = handle_cpu_info(&state);
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            r#"{"ok":true,"data":{"model":"CPU","clockMhz":0,"logicalCores":4,"physicalCores":null}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn cpu_info_error_is_safe_and_logs_full_detail() {
        let (state, path) =
            test_support::state_with_cpu_source(Err("registry read failed: denied".to_owned()));
        let response = handle_cpu_info(&state);
        let json = serde_json::to_string(&response).unwrap();
        test_support::assert_safe_internal_error(&json);
        assert!(!json.contains("registry"));
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("registry read failed: denied"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
