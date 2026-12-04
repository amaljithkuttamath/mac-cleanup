use macctl_core::*;
use macctl_store::Store;
use serde_json::json;
use std::path::Path;

fn scan_response(scan: &Scan, cached: bool) -> Result<Response> {
    let mut r = Response::success(to_value(&scan.summary)?);
    annotate_scan(&mut r, scan, cached);
    Ok(r)
}
fn annotate_scan(r: &mut Response, scan: &Scan, cached: bool) {
    r.meta["observed_at"] = json!(scan.summary.observed_at);
    r.meta["freshness"] = json!(if cached { "cached" } else { "fresh" });
    if !scan.summary.complete {
        r.status = "partial".into();
        r.meta["coverage"] = json!("partial");
    }
    r.warnings = scan
        .summary
        .issues
        .iter()
        .map(|i| json!({"code":i.code,"path":i.path}))
        .collect();
}
pub fn dispatch(request: Request, state: &Path) -> Result<Response> {
    if request.api_version != 1 {
        return Err(ApiError::new(
            "UNSUPPORTED_API_VERSION",
            "Only API version 1 is available",
            7,
        ));
    }
    let params = request.params;
    let response = match request.method.as_str() {
        "version" => {
            let _: Empty = decode(params)?;
            Response::success(
                json!({"version":env!("CARGO_PKG_VERSION"),"api_version":1,"milestone":"inspection_and_preview_plans"}),
            )
        }
        "capabilities" => {
            let _: Empty = decode(params)?;
            Response::success(capabilities())
        }
        "schema" => {
            let p: SchemaParams = decode(params)?;
            Response::success(schema(&p.method)?)
        }
        "system.info" => {
            let _: Empty = decode(params)?;
            Response::success(macctl_macos::system_info()?)
        }
        "overview" => {
            let p: OverviewOptions = decode(params)?;
            let storage = if state.exists() || state.is_symlink() {
                Store::open(state)?.latest_summary()?
            } else {
                None
            };
            let data = match &storage {
                Some(s) => {
                    json!({"status":if age_ms(&s.observed_at).is_some_and(|age|age<=p.max_age_ms){"cached"}else{"stale"},"scan":s})
                }
                None => json!({"status":"not_scanned","scan":null}),
            };
            let mut response =
                Response::success(json!({"system":macctl_macos::system_info()?,"storage":data}));
            if let Some(summary) = storage
                && !summary.complete
            {
                response.status = "partial".into();
                response.meta["coverage"] = json!("partial");
                response.warnings = summary
                    .issues
                    .iter()
                    .map(|i| json!({"code":i.code,"path":i.path}))
                    .collect();
            }
            response
        }
        "scan" | "storage.usage" => {
            let options: ScanOptions = decode(params)?;
            options.validate()?;
            // Validate store permissions before spending time on a scan.
            let mut store = if request.method == "scan" {
                Some(Store::open(state)?)
            } else {
                None
            };
            let scan = macctl_macos::scan(options)?;
            if let Some(store) = &mut store {
                store.save_scan(&scan)?;
            }
            scan_response(&scan, false)?
        }
        "scans.inspect" => {
            let p: IdParams = decode(params)?;
            scan_response(&Store::open(state)?.load_scan(&p.id)?, true)?
        }
        "candidates.list" => {
            let p: ListOptions = decode(params)?;
            let mut scan = Store::open(state)?.load_scan(&p.scan_id)?;
            scan.candidates.retain(|c| {
                p.category.as_ref().is_none_or(|v| v == &c.category)
                    && p.risk.as_ref().is_none_or(|v| v == &c.risk)
                    && p.min_bytes.is_none_or(|n| c.logical_bytes >= n)
                    && p.automatic_eligible
                        .is_none_or(|v| c.automatic_eligible == v)
            });
            let original_id = scan.summary.id.clone();
            if p.category.is_some()
                || p.risk.is_some()
                || p.min_bytes.is_some()
                || p.automatic_eligible.is_some()
            {
                scan.summary.id = format!(
                    "{}:{}",
                    original_id,
                    json!([p.category, p.risk, p.min_bytes, p.automatic_eligible])
                );
            }
            let (items, next) = page(&scan, p.limit, p.cursor.as_deref())?;
            scan.summary.id = original_id;
            let mut r = Response::success(json!({"items":items,"total":scan.candidates.len()}));
            annotate_scan(&mut r, &scan, true);
            r.meta["next_cursor"] = json!(next);
            r
        }
        "candidates.inspect" => {
            let p: IdParams = decode(params)?;
            let store = Store::open(state)?;
            let c = store.candidate(&p.id)?;
            let scan = store.load_scan(&c.scan_id)?;
            let mut r = Response::success(to_value(c)?);
            annotate_scan(&mut r, &scan, true);
            r
        }
        "plan.create" => {
            let p: PlanOptions = decode(params)?;
            let store = Store::open(state)?;
            let scan = store.load_scan(&p.scan_id)?;
            let plan = Plan::create(&scan, p)?;
            macctl_macos::validate_plan(&plan)?;
            store.save_plan(&plan)?;
            Response::success(to_value(plan)?)
        }
        "plan.inspect" => {
            let p: IdParams = decode(params)?;
            Response::success(to_value(Store::open(state)?.load_plan(&p.id)?)?)
        }
        "plan.validate" => {
            let p: IdParams = decode(params)?;
            let plan = Store::open(state)?.load_plan(&p.id)?;
            Response::success(macctl_macos::validate_plan(&plan)?)
        }
        method => return Err(ApiError::unsupported(method)),
    };
    Ok(response)
}
