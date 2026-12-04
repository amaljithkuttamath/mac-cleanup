use clap::{Args, Parser, Subcommand, ValueEnum};
use macctl_core::{ApiError, Request, Result};
use serde_json::{Value, json};
use std::path::PathBuf;
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    Human,
    Json,
    Ndjson,
}
#[derive(Parser)]
#[command(
    name = "macctl",
    version,
    about = "Agent-friendly Mac maintenance engine"
)]
pub struct Cli {
    #[arg(long, global = true, value_enum)]
    pub format: Option<Format>,
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    #[arg(long, global = true, default_value_t = 1)]
    pub api_version: u32,
    #[arg(long, global = true)]
    pub request_id: Option<String>,
    #[arg(long, global = true)]
    pub no_input: bool,
    #[arg(long, global = true)]
    pub offline: bool,
    /// Cooperative deadline; native calls finish at their next safe boundary.
    #[arg(long,global=true,value_parser=parse_duration)]
    pub timeout: Option<u64>,
    #[arg(long, global = true)]
    pub background: bool,
    /// Retain selected top-level data fields; response envelope is always preserved.
    #[arg(long, global = true, value_delimiter = ',')]
    pub fields: Vec<String>,
    #[command(subcommand)]
    pub command: Command,
}
#[derive(Subcommand)]
pub enum Command {
    History(crate::domain::DomainArgs),
    Cleanup(crate::domain::DomainArgs),
    Cloud(crate::domain::DomainArgs),
    Snapshots(crate::domain::DomainArgs),
    Developer(crate::domain::DomainArgs),
    Apps(crate::domain::DomainArgs),
    Updates(crate::domain::DomainArgs),
    Disk(crate::domain::DomainArgs),
    Duplicates(crate::domain::DomainArgs),
    Trash(crate::domain::DomainArgs),
    Startup(crate::domain::DomainArgs),
    Performance(crate::domain::DomainArgs),
    Processes(crate::domain::DomainArgs),
    Privacy(crate::domain::DomainArgs),
    Security(crate::domain::DomainArgs),
    Maintenance(crate::domain::DomainArgs),
    Diagnostics(crate::domain::DomainArgs),
    Policies(crate::domain::DomainArgs),
    Schedules(crate::domain::DomainArgs),
    Jobs(crate::domain::DomainArgs),
    Operations(crate::domain::DomainArgs),
    Doctor,
    Version,
    Capabilities,
    Schema {
        #[arg(long)]
        method: String,
    },
    System {
        #[command(subcommand)]
        command: SystemCommand,
    },
    Overview {
        #[arg(long,default_value="60s",value_parser=parse_duration)]
        max_age: u64,
    },
    Storage {
        #[command(subcommand)]
        command: StorageCommand,
    },
    Scan(ScanArgs),
    Scans {
        #[command(subcommand)]
        command: InspectCommand,
    },
    Candidates {
        #[command(subcommand)]
        command: CandidateCommand,
    },
    Plan {
        #[command(subcommand)]
        command: PlanCommand,
    },
    Call {
        #[arg(long, default_value = "-")]
        request: PathBuf,
    },
}
#[derive(Subcommand)]
pub enum SystemCommand {
    Info,
    Health,
    Permissions,
}
#[derive(Subcommand)]
pub enum StorageCommand {
    Usage(ScanArgs),
    Volumes,
    #[command(flatten)]
    More(StorageMore),
}
#[derive(Subcommand)]
pub enum StorageMore {
    Large(InspectFiles),
    Old(InspectFiles),
    Cloud(InspectFiles),
    Snapshots(InspectFiles),
}
#[derive(Args)]
pub struct InspectFiles {
    #[arg(long)]
    root: Option<String>,
    #[arg(long)]
    path: Option<String>,
    #[arg(long)]
    volume: Option<String>,
    #[arg(long)]
    min_bytes: Option<u64>,
    #[arg(long)]
    older_than_days: Option<u64>,
    #[arg(long)]
    limit: Option<u64>,
}
impl InspectFiles {
    fn params(&self) -> Value {
        let mut p = json!({});
        if let Some(v) = &self.volume {
            p["volume"] = json!(v);
        }
        if let Some(r) = &self.root {
            p["roots"] = json!([r]);
        }
        if let Some(v) = &self.path {
            p["path"] = json!(v);
        }
        if let Some(v) = self.min_bytes {
            p["min_bytes"] = json!(v);
        }
        if let Some(v) = self.older_than_days {
            p["older_than_days"] = json!(v);
        }
        if let Some(v) = self.limit {
            p["limit"] = json!(v);
        }
        p
    }
}
#[derive(Subcommand)]
pub enum InspectCommand {
    List {
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
    },
    Inspect {
        id: String,
    },
}
#[derive(Subcommand)]
pub enum CandidateCommand {
    List {
        #[arg(long)]
        scan: String,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        risk: Option<String>,
        #[arg(long)]
        min_bytes: Option<u64>,
        #[arg(long)]
        automatic_eligible: Option<bool>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
    },
    Inspect {
        id: String,
    },
}
#[derive(Subcommand)]
pub enum PlanCommand {
    Create {
        #[arg(long)]
        scan: Option<String>,
        #[arg(long, value_delimiter = ',')]
        select: Vec<String>,
        #[arg(long,value_parser=["trash","delete"])]
        mode: Option<String>,
        #[arg(long)]
        action: Option<String>,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        options_file: Option<PathBuf>,
    },
    Inspect {
        id: String,
    },
    Validate {
        id: String,
    },
    Apply {
        id: String,
        #[arg(long)]
        accept_digest: Option<String>,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        allow_irreversible: bool,
    },
}
#[derive(Args)]
pub struct ScanArgs {
    #[arg(long)]
    root: Option<String>,
    #[arg(long)]
    home: Option<String>,
    #[arg(long,default_value="10s",value_parser=parse_duration)]
    budget: u64,
    #[arg(long, default_value_t = 100_000)]
    max_entries: usize,
    #[arg(long, default_value = "storage", value_delimiter = ',')]
    modules: Vec<String>,
}
impl ScanArgs {
    fn params(&self) -> Value {
        json!({"root":self.root,"home":self.home,"budget_ms":self.budget,"max_entries":self.max_entries,"modules":self.modules})
    }
}
pub fn parse_duration(input: &str) -> std::result::Result<u64, String> {
    let (number, multiplier) = if let Some(n) = input.strip_suffix("ms") {
        (n, 1)
    } else if let Some(n) = input.strip_suffix('s') {
        (n, 1000)
    } else if let Some(n) = input.strip_suffix('m') {
        (n, 60_000)
    } else {
        return Err("Use an integer duration such as 250ms, 10s, or 1m".into());
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|v| v.checked_mul(multiplier))
        .ok_or_else(|| "Invalid or overflowing duration".into())
}
impl Cli {
    pub fn request(&self) -> Result<Request> {
        let domain = match &self.command {
            Command::History(a) => Some(("history", a)),
            Command::Cloud(a) => Some(("cloud", a)),
            Command::Snapshots(a) => Some(("snapshots", a)),
            Command::Cleanup(a) => Some(("cleanup", a)),
            Command::Developer(a) => Some(("developer", a)),
            Command::Apps(a) => Some(("apps", a)),
            Command::Updates(a) => Some(("updates", a)),
            Command::Disk(a) => Some(("disk", a)),
            Command::Duplicates(a) => Some(("duplicates", a)),
            Command::Trash(a) => Some(("trash", a)),
            Command::Startup(a) => Some(("startup", a)),
            Command::Performance(a) => Some(("performance", a)),
            Command::Processes(a) => Some(("processes", a)),
            Command::Privacy(a) => Some(("privacy", a)),
            Command::Security(a) => Some(("security", a)),
            Command::Maintenance(a) => Some(("maintenance", a)),
            Command::Diagnostics(a) => Some(("diagnostics", a)),
            Command::Policies(a) => Some(("policies", a)),
            Command::Schedules(a) => Some(("schedules", a)),
            Command::Jobs(a) => Some(("jobs", a)),
            Command::Operations(a) => Some(("operations", a)),
            _ => None,
        };
        if let Some((domain, args)) = domain {
            let (method, params) = args.request(domain)?;
            return Ok(Request {
                api_version: self.api_version,
                request_id: self.request_id.clone(),
                method,
                params,
            });
        }
        let (method, params) = match &self.command {
            Command::Doctor => ("system.health", json!({})),
            Command::System {
                command: SystemCommand::Health,
            } => ("system.health", json!({})),
            Command::System {
                command: SystemCommand::Permissions,
            } => ("system.permissions", json!({})),
            Command::Storage {
                command: StorageCommand::Volumes,
            } => ("storage.volumes", json!({})),
            Command::Storage {
                command: StorageCommand::More(m),
            } => match m {
                StorageMore::Large(a) => ("storage.large", a.params()),
                StorageMore::Old(a) => ("storage.old", a.params()),
                StorageMore::Cloud(a) => ("storage.cloud", a.params()),
                StorageMore::Snapshots(a) => ("storage.snapshots", a.params()),
            },
            Command::Version => ("version", json!({})),
            Command::Capabilities => ("capabilities", json!({})),
            Command::Schema { method } => ("schema", json!({"method":method})),
            Command::System {
                command: SystemCommand::Info,
            } => ("system.info", json!({})),
            Command::Overview { max_age } => ("overview", json!({"max_age_ms":max_age})),
            Command::Storage {
                command: StorageCommand::Usage(a),
            } => ("storage.usage", a.params()),
            Command::Scan(a) => ("scan", a.params()),
            Command::Scans {
                command: InspectCommand::List { limit, cursor },
            } => ("scans.list", json!({"limit":limit,"cursor":cursor})),
            Command::Scans {
                command: InspectCommand::Inspect { id },
            } => ("scans.inspect", json!({"id":id})),
            Command::Candidates {
                command:
                    CandidateCommand::List {
                        scan,
                        category,
                        risk,
                        min_bytes,
                        automatic_eligible,
                        limit,
                        cursor,
                    },
            } => (
                "candidates.list",
                json!({"scan_id":scan,"limit":limit,"cursor":cursor,"category":category,"risk":risk,"min_bytes":min_bytes,"automatic_eligible":automatic_eligible}),
            ),
            Command::Candidates {
                command: CandidateCommand::Inspect { id },
            } => ("candidates.inspect", json!({"id":id})),
            Command::Plan {
                command:
                    PlanCommand::Create {
                        scan,
                        select,
                        mode,
                        action,
                        target,
                        options_file,
                    },
            } => (
                "plan.create",
                json!({"scan_id":scan,"candidate_ids":select,"mode":mode,"action":action,"target":target,"options":if let Some(path)=options_file {read_options(path)?} else {json!({})}}),
            ),
            Command::Plan {
                command: PlanCommand::Inspect { id },
            } => ("plan.inspect", json!({"id":id})),
            Command::Plan {
                command: PlanCommand::Validate { id },
            } => ("plan.validate", json!({"id":id})),
            Command::Plan {
                command:
                    PlanCommand::Apply {
                        id,
                        accept_digest,
                        idempotency_key,
                        allow_irreversible,
                    },
            } => (
                "plan.apply",
                json!({"plan_id":id,"accept_digest":accept_digest,"idempotency_key":idempotency_key,"allow_irreversible":allow_irreversible}),
            ),
            Command::Call { .. } => return Err(ApiError::invalid("call requires a JSON request")),
            _ => unreachable!("domain commands handled above"),
        };
        Ok(Request {
            api_version: self.api_version,
            request_id: self.request_id.clone(),
            method: method.into(),
            params,
        })
    }
}

fn read_options(path: &std::path::Path) -> Result<Value> {
    use std::io::Read;
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(ApiError::io)?
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(ApiError::io)?;
    if bytes.len() > 1_048_576 {
        return Err(ApiError::invalid("Options exceed 1 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(|e| ApiError::invalid(e.to_string()))
}
