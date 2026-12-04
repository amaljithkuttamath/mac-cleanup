use macctl_core::{ApiError, Result};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Options {
    #[serde(default = "interval")]
    interval_ms: u64,
    #[serde(default = "details")]
    include_details: bool,
}
fn interval() -> u64 {
    250
}
fn details() -> bool {
    true
}
pub(crate) fn inspect(params: Value) -> Result<Value> {
    let p: Options = macctl_core::decode(params)?;
    if !(100..=2000).contains(&p.interval_ms) {
        return Err(ApiError::invalid("interval_ms must be 100..2000"));
    }
    let before = crate::native::monitors(false)?;
    let start = Instant::now();
    std::thread::sleep(Duration::from_millis(p.interval_ms));
    let mut after = crate::native::monitors(p.include_details)?;
    let elapsed = start.elapsed().as_secs_f64();
    add_rates(&before, &mut after, elapsed);
    after["sample_interval_seconds"] = json!(elapsed);
    after["coverage"] = json!("available_os_observations");
    Ok(after)
}
fn add_rates(before: &Value, after: &mut Value, elapsed: f64) {
    // Mach's 32-bit ticks may wrap. A huge delta indicates reset, not load.
    let cpu = cpu_percent(&before["cpu"]["ticks"], &after["cpu"]["ticks"]);
    after["cpu"]["utilization_percent"] = cpu.map_or(Value::Null, |v| json!(v));
    if let Some(items) = after["network"]["interfaces"].as_array_mut() {
        for item in items {
            let old = before["network"]["interfaces"].as_array().and_then(|v| {
                v.iter()
                    .find(|a| a["id"] == item["id"] && a["name"] == item["name"])
            });
            for (counter, rate) in [
                ("received_bytes", "received_bytes_per_second"),
                ("sent_bytes", "sent_bytes_per_second"),
            ] {
                item[rate] = old
                    .and_then(|o| {
                        counter_rate(o[counter].as_u64()?, item[counter].as_u64()?, elapsed)
                    })
                    .map_or(Value::Null, |v| json!(v));
            }
        }
    }
}
fn counter_rate(a: u64, b: u64, seconds: f64) -> Option<f64> {
    if seconds <= 0.0 || !seconds.is_finite() {
        return None;
    }
    b.checked_sub(a).map(|d| d as f64 / seconds)
}
fn cpu_percent(a: &Value, b: &Value) -> Option<f64> {
    let a = a.as_array()?;
    let b = b.as_array()?;
    if a.len() != 4 || b.len() != 4 {
        return None;
    }
    let mut delta = [0u64; 4];
    for i in 0..4 {
        delta[i] = (u32::try_from(b[i].as_u64()?).ok()?)
            .wrapping_sub(u32::try_from(a[i].as_u64()?).ok()?) as u64;
        if delta[i] > 10_000_000 {
            return None;
        }
    }
    let total: u64 = delta.iter().sum();
    (total > 0).then(|| 100.0 * (total - delta[2]) as f64 / total as f64)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_delta_and_wrap() {
        assert_eq!(
            cpu_percent(&json!([10, 10, 50, 0]), &json!([20, 20, 70, 0])),
            Some(50.0)
        );
        assert_eq!(
            cpu_percent(&json!([u32::MAX - 2, 0, 0, 0]), &json!([2, 0, 5, 0])),
            Some(50.0)
        );
        assert_eq!(
            cpu_percent(&json!([100, 0, 100, 0]), &json!([1, 0, 2, 0])),
            None
        );
        assert_eq!(
            cpu_percent(&json!([1, 2, 3, 4]), &json!([1, 2, 3, 4])),
            None
        );
    }
    #[test]
    fn network_reset_is_not_zero_traffic() {
        assert_eq!(counter_rate(100, 300, 2.0), Some(100.0));
        assert_eq!(counter_rate(300, 100, 2.0), None);
        assert_eq!(counter_rate(0, 0, 0.0), None);
        let a = json!({"network":{"interfaces":[{"id":1,"name":"en0","received_bytes":10,"sent_bytes":40}]}});
        let mut b = json!({"cpu":{},"network":{"interfaces":[{"id":1,"name":"en0","received_bytes":30,"sent_bytes":1},{"id":2,"name":"en1","received_bytes":9,"sent_bytes":9}]}});
        add_rates(&a, &mut b, 2.0);
        assert_eq!(
            b["network"]["interfaces"][0]["received_bytes_per_second"],
            10.0
        );
        assert!(b["network"]["interfaces"][0]["sent_bytes_per_second"].is_null());
        assert!(b["network"]["interfaces"][1]["received_bytes_per_second"].is_null());
    }
}
