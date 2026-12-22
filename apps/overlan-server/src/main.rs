//! Overlan coordination and relay server.
//!
//! ```text
//! overlan-server init  --data-dir DIR --name NAME --endpoint IP:PORT [--subnet 10.88.0.0/16]
//! overlan-server run   --data-dir DIR [--listen 0.0.0.0:443] [--no-tcp] [--reports-dir DIR | --no-reports]
//!                      [--report-quota-mib N] [--report-total-mib N] [--report-retention-days N]
//! overlan-server status --data-dir DIR
//! overlan-server bootstrap --data-dir DIR
//! overlan-server set-endpoints --data-dir DIR --endpoint IP:PORT [...]
//! ```
//!
//! Commands that the admin app parses (`init`, `status`, `bootstrap`) print a
//! single JSON object on stdout. Logs go to stderr.

use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use overlan_crypto::token::Token;
use overlan_proto::invite::Invite;
use overlan_proto::ipv4::Ipv4Net;
use overlan_server::net::{self, ListenConfig};
use overlan_server::reports::ReportConfig;
use overlan_server::{ServerCore, State, StateStore};
use serde_json::json;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "overlan-server",
    version,
    about = "Overlan coordination and relay server"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a new network (fails if one already exists).
    Init {
        #[arg(long, default_value = "/var/lib/overlan-server")]
        data_dir: PathBuf,
        /// Human-readable network name.
        #[arg(long)]
        name: String,
        /// Public endpoint advertised in invites (repeatable).
        #[arg(long = "endpoint", required = true)]
        endpoints: Vec<SocketAddr>,
        /// Overlay subnet, inside a private range.
        #[arg(long, default_value = "10.88.0.0/16")]
        subnet: String,
    },
    /// Run the server.
    Run {
        #[arg(long, default_value = "/var/lib/overlan-server")]
        data_dir: PathBuf,
        /// Address for UDP and the TCP fallback.
        #[arg(long, default_value = "0.0.0.0:443")]
        listen: SocketAddr,
        /// Disable the TCP fallback listener.
        #[arg(long)]
        no_tcp: bool,
        /// Where members' diagnostic reports are kept (default: `reports` in
        /// the data directory).
        #[arg(long)]
        reports_dir: Option<PathBuf>,
        /// Do not take diagnostic reports.
        #[arg(long)]
        no_reports: bool,
        /// Most a member may keep, in MiB.
        #[arg(long, default_value_t = 20)]
        report_quota_mib: u64,
        /// Most all members together may keep, in MiB.
        #[arg(long, default_value_t = 1024)]
        report_total_mib: u64,
        /// Days a report is kept.
        #[arg(long, default_value_t = 30)]
        report_retention_days: u64,
    },
    /// Print a JSON summary of the network.
    Status {
        #[arg(long, default_value = "/var/lib/overlan-server")]
        data_dir: PathBuf,
    },
    /// Issue a new bootstrap code (only while no owner has claimed the network).
    Bootstrap {
        #[arg(long, default_value = "/var/lib/overlan-server")]
        data_dir: PathBuf,
    },
    /// Replace the endpoints advertised in new invites (after moving).
    SetEndpoints {
        #[arg(long, default_value = "/var/lib/overlan-server")]
        data_dir: PathBuf,
        #[arg(long = "endpoint", required = true)]
        endpoints: Vec<SocketAddr>,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();

    match Cli::parse().command {
        Command::Init {
            data_dir,
            name,
            endpoints,
            subnet,
        } => init(&data_dir, &name, endpoints, &subnet),
        Command::Run {
            data_dir,
            listen,
            no_tcp,
            reports_dir,
            no_reports,
            report_quota_mib,
            report_total_mib,
            report_retention_days,
        } => {
            let reports = (!no_reports).then(|| ReportConfig {
                dir: reports_dir.unwrap_or_else(|| data_dir.join("reports")),
                member_quota: report_quota_mib.saturating_mul(1024 * 1024),
                total_quota: report_total_mib.saturating_mul(1024 * 1024),
                retention: Duration::from_secs(report_retention_days.saturating_mul(24 * 3600)),
            });
            run(&data_dir, listen, no_tcp, reports)
        }
        Command::Status { data_dir } => status(&data_dir),
        Command::Bootstrap { data_dir } => bootstrap(&data_dir),
        Command::SetEndpoints { data_dir, endpoints } => set_endpoints(&data_dir, endpoints),
    }
}

fn print_json(value: &serde_json::Value) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, value)?;
    writeln!(stdout)?;
    Ok(())
}

fn parse_subnet(text: &str) -> Result<Ipv4Net> {
    let (addr, prefix) = text
        .split_once('/')
        .context("subnet must look like 10.88.0.0/16")?;
    let addr: Ipv4Addr = addr.parse().context("invalid subnet address")?;
    let prefix: u8 = prefix.parse().context("invalid prefix length")?;
    Ipv4Net::new(addr, prefix).context("invalid prefix length")
}

fn bootstrap_code(state: &State, token: &Token) -> Result<String> {
    let invite = Invite {
        server_key: state.server_key().public().0,
        token: token.0,
        endpoints: state.endpoints.clone(),
        network_name: state.network_name.clone(),
    };
    invite.to_code().context("invalid invite parameters")
}

fn init(data_dir: &Path, name: &str, endpoints: Vec<SocketAddr>, subnet: &str) -> Result<()> {
    let store = StateStore::new(data_dir);
    if store.exists() {
        bail!("a network already exists in {}", data_dir.display());
    }
    let token = Token::generate();
    let state = State::create(name, parse_subnet(subnet)?, endpoints, token.hash())?;
    store.save(&state)?;
    print_json(&json!({
        "server_key": state.server_key().public().fingerprint(),
        "network": state.network_name,
        "bootstrap_code": bootstrap_code(&state, &token)?,
    }))
}

fn bootstrap(data_dir: &Path) -> Result<()> {
    let store = StateStore::new(data_dir);
    let mut state = store.load()?;
    if state.owner_key.is_some() {
        bail!("the network already has an owner");
    }
    let token = Token::generate();
    state.bootstrap = Some(token.hash());
    store.save(&state)?;
    print_json(&json!({ "bootstrap_code": bootstrap_code(&state, &token)? }))
}

fn status(data_dir: &Path) -> Result<()> {
    let state = StateStore::new(data_dir).load()?;
    print_json(&json!({
        "version": env!("CARGO_PKG_VERSION"),
        "network": state.network_name,
        "server_key": state.server_key().public().fingerprint(),
        "subnet": format!("{}/{}", state.subnet, state.prefix_len),
        "endpoints": state.endpoints,
        "members": state.members.len(),
        "pending_invites": state.invites.len(),
        "owner_claimed": state.owner_key.is_some(),
    }))
}

fn set_endpoints(data_dir: &Path, endpoints: Vec<SocketAddr>) -> Result<()> {
    if endpoints.len() > overlan_proto::limits::MAX_SERVER_ENDPOINTS {
        bail!(
            "at most {} endpoints",
            overlan_proto::limits::MAX_SERVER_ENDPOINTS
        );
    }
    let store = StateStore::new(data_dir);
    let mut state = store.load()?;
    state.endpoints = endpoints;
    store.save(&state)?;
    print_json(&json!({ "endpoints": state.endpoints }))
}

fn run(data_dir: &Path, listen: SocketAddr, no_tcp: bool, reports: Option<ReportConfig>) -> Result<()> {
    let store = StateStore::new(data_dir);
    let state = store
        .load()
        .with_context(|| format!("no network in {}; run `init` first", data_dir.display()))?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async move {
        let mut core = ServerCore::new(state, Instant::now());
        // Reports are announced only when their folder can be written: a
        // server that cannot keep them must not tell members it does.
        if let Some(config) = reports {
            match std::fs::create_dir_all(&config.dir) {
                Ok(()) => {
                    tracing::info!(dir = %config.dir.display(), "taking diagnostic reports");
                    core.enable_reports(config);
                }
                Err(err) => {
                    tracing::warn!(dir = %config.dir.display(), %err, "not taking diagnostic reports");
                }
            }
        }
        // NAT probes arrive on the next port up, on the same address.
        let probe = listen
            .port()
            .checked_add(1)
            .map(|port| std::net::SocketAddr::new(listen.ip(), port));
        let config = ListenConfig {
            udp: listen,
            tcp: (!no_tcp).then_some(listen),
            probe,
        };
        net::run(core, store, config, shutdown_signal()).await
    })
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
