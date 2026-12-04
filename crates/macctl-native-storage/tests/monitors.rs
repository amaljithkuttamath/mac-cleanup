use serde_json::json;
#[test]
fn monitor_request_schema_and_bounds() {
    assert!(macctl_native_storage::schema("performance.monitors").is_some());
    let result = macctl_native_storage::inspect("performance.monitors", json!({"interval_ms":0}));
    assert!(result.is_some());
    assert!(result.unwrap().is_err());
}

#[test]
#[ignore = "Read-only host monitor acceptance; requires real macOS outside sandbox"]
fn live_monitors_include_the_primary_network_interface() {
    let value = macctl_native_storage::inspect("performance.monitors", json!({"interval_ms":100}))
        .unwrap()
        .unwrap();
    assert!(
        value["cpu"]["utilization_percent"]
            .as_f64()
            .is_some_and(|n| (0.0..=100.0).contains(&n))
    );
    assert!(
        value["memory"]["total_bytes"]
            .as_u64()
            .is_some_and(|n| n > 0)
    );
    if let Some(name) = value["network"]["primary_interface"].as_str() {
        assert!(
            value["network"]["interfaces"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["name"] == name)
        );
    }
    assert!(value["low_power_mode"].is_boolean());
    assert!(
        ["nominal", "fair", "serious", "critical", "unknown"]
            .contains(&value["thermal"]["state"].as_str().unwrap())
    );
    assert!(value["thermal"]["temperature_celsius"].is_null());
    for interface in value["network"]["interfaces"].as_array().unwrap() {
        assert!(
            interface["up"].is_boolean(),
            "Interface state must be a JSON boolean for native clients"
        );
    }
}
