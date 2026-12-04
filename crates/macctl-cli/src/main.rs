mod args;
mod domain;
use args::{Cli, Command, Format};
use clap::Parser;
use macctl_core::*;
use serde_json::json;
use std::{
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

fn default_state() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .ok_or_else(|| ApiError::invalid("HOME is not set; supply --state-dir"))?;
    Ok(PathBuf::from(home).join("Library/Application Support/macctl"))
}
fn read_request(path: &Path) -> Result<Request> {
    let reader: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin())
    } else {
        Box::new(std::fs::File::open(path).map_err(ApiError::io)?)
    };
    let mut bytes = vec![];
    reader
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(ApiError::io)?;
    if bytes.len() > 1_048_576 {
        return Err(ApiError::invalid("Request exceeds 1 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(|e| ApiError::invalid(e.to_string()))
}
fn render(response: &Response, format: Format, sequence: u64) -> io::Result<()> {
    let mut out = io::stdout().lock();
    let text = match format {
        Format::Json => serde_json::to_string(response),
        Format::Ndjson => {
            serde_json::to_string(&json!({"type":"result","sequence":sequence,"result":response}))
        }
        Format::Human => serde_json::to_string_pretty(response),
    }
    .map_err(io::Error::other)?;
    writeln!(out, "{text}")
}
fn run() -> i32 {
    let start = Instant::now();
    let raw: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let default = if io::stdout().is_terminal() {
        Format::Human
    } else {
        Format::Json
    };
    let early_format = raw
        .windows(2)
        .find(|p| p[0] == "--format")
        .and_then(|p| p[1].to_str())
        .or_else(|| {
            raw.iter()
                .filter_map(|a| a.to_str())
                .find_map(|a| a.strip_prefix("--format="))
        })
        .map(|s| match s {
            "ndjson" => Format::Ndjson,
            "human" => Format::Human,
            _ => Format::Json,
        })
        .unwrap_or(default);
    let cli = match Cli::try_parse_from(&raw) {
        Ok(c) => c,
        Err(e) => {
            if matches!(
                e.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) {
                let _ = e.print();
                return 0;
            }
            let r = Response::failure(ApiError::invalid(e.to_string()));
            let _ = render(&r, early_format, 1);
            return 2;
        }
    };
    let format = cli.format.unwrap_or(default);
    let mut request_id = cli.request_id.clone();
    let sequence = Arc::new(AtomicU64::new(0));
    let result = (|| {
        if cli.api_version != 1 {
            return Err(ApiError::new(
                "UNSUPPORTED_API_VERSION",
                "Only API version 1 is available",
                7,
            ));
        }
        let mut request = if let Command::Call { request } = &cli.command {
            read_request(request)?
        } else {
            cli.request()?
        };
        if request.request_id.is_none() {
            request.request_id = request_id.clone();
        }
        request_id = request.request_id.clone();
        let state = match &cli.state_dir {
            Some(p) => p.clone(),
            None => default_state()?,
        };
        let mut engine = macctl_engine::Engine::new(state)
            .offline(cli.offline)
            .with_worker_protocol(true);
        if let Some(ms) = cli.timeout {
            engine = engine.with_deadline(
                start
                    .checked_add(std::time::Duration::from_millis(ms))
                    .ok_or_else(|| ApiError::invalid("Deadline overflow"))?,
            );
        }
        if cli.background {
            request = Request {
                api_version: 1,
                request_id: request.request_id.clone(),
                method: "jobs.start".into(),
                params: json!({"request":request}),
            };
        }
        if matches!(format, Format::Ndjson) {
            let sequence = Arc::clone(&sequence);
            engine = engine.with_event_sink(move |event| {
                let seq = sequence.fetch_add(1, Ordering::Relaxed) + 1;
                let mut out = io::stdout().lock();
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"type":event["type"],"sequence":seq,"event":event})
                );
            });
        }
        Ok(engine.execute(request))
    })();
    let mut response = match result {
        Ok(r) => r,
        Err(e) => Response::failure(e),
    };
    response.request_id = request_id;
    response.meta["duration_ms"] = json!(start.elapsed().as_millis().min(u64::MAX as u128) as u64);
    let code = response.exit_code();
    if !cli.fields.is_empty()
        && let Some(object) = response.data.as_object_mut()
    {
        object.retain(|key, _| cli.fields.contains(key));
    }
    if let Err(e) = render(&response, format, sequence.load(Ordering::Relaxed) + 1) {
        if e.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("Unable to write response: {e}");
        }
        return 8;
    }
    code
}
fn main() {
    std::process::exit(run());
}
