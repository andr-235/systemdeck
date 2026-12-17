use crate::ipc::wrapper::define_info_command;
use crate::monitoring::system_info::SystemInfoResponse;

define_info_command!(
    handle_system_info,
    system_info,
    "system_info",
    system_info_monitor_arc,
    SystemInfoResponse
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;

    fn sample_response() -> SystemInfoResponse {
        SystemInfoResponse {
            os_name: "Windows 11 Pro".to_owned(),
            os_version: "10.0.22631".to_owned(),
            os_build: "22631".to_owned(),
            hostname: "DESKTOP-1".to_owned(),
            uptime_seconds: 123456,
            arch: "x64".to_owned(),
            manufacturer: Some("Contoso".to_owned()),
            system_model: Some("Model X".to_owned()),
            motherboard_manufacturer: None,
            motherboard_product: None,
            installed_ram_bytes: Some(17_179_869_184),
        }
    }

    #[test]
    fn system_info_response_mirrors_shared_contract_json_with_nulls() {
        let (state, path) = test_support::state_with_system_source(Ok(sample_response()));
        let response = handle_system_info(&state);
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            r#"{"ok":true,"data":{"osName":"Windows 11 Pro","osVersion":"10.0.22631","osBuild":"22631","hostname":"DESKTOP-1","uptimeSeconds":123456,"arch":"x64","manufacturer":"Contoso","systemModel":"Model X","motherboardManufacturer":null,"motherboardProduct":null,"installedRamBytes":17179869184}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn system_info_error_is_safe_and_logs_full_detail() {
        let (state, path) = test_support::state_with_system_source(Err(
            "WMI connection failed: access denied".to_owned(),
        ));
        let response = handle_system_info(&state);
        let json = serde_json::to_string(&response).unwrap();
        test_support::assert_safe_internal_error(&json);
        assert!(!json.contains("WMI"));
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI connection failed: access denied"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
