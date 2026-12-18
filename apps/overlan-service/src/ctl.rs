//! `overlan-service ctl`: drive the running service from a terminal, the
//! same way the GUI does. Useful on machines without a desktop.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use overlan_ipc::{AdminCommand, Endpoint, Request, RequestKind, Response, ServiceMessage, Snapshot};
use overlan_proto::report::Utc;

/// How long to wait for an answer (joining can take a while).
const ANSWER_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Subcommand)]
pub(crate) enum Action {
    /// Print the current state as JSON.
    Status,
    /// Join a network with an invite (or owner) code.
    Join {
        /// The `OVL1-…` code.
        code: String,
        /// Display name.
        #[arg(long)]
        name: String,
        /// Claim the network with its owner (bootstrap) code.
        #[arg(long)]
        owner: bool,
    },
    /// Go online.
    Connect,
    /// Go offline.
    Disconnect,
    /// Leave the network and forget it.
    Leave,
    /// Owner: create an invite and print its code.
    Invite {
        /// Who the invite is for.
        label: String,
    },
    /// Owner: rename the network for everyone.
    Rename {
        /// The new name.
        name: String,
    },
    /// Owner: remove a member (see `status` for node ids).
    Remove {
        /// The member's node id.
        node_id: u32,
    },
    /// Owner: tell every member that the server moved.
    Move {
        /// New server endpoints (`IP:port`).
        #[arg(required = true)]
        endpoints: Vec<std::net::SocketAddr>,
    },
    /// Owner: the diagnostic reports the members sent (default: the list).
    Reports {
        #[command(subcommand)]
        action: Option<ReportsAction>,
    },
    /// Look for a new release now and print it (`null` when up to date).
    CheckUpdate,
    /// Install the downloaded update now (the service restarts).
    Update,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ReportsAction {
    /// List the reports, newest first.
    List,
    /// Print a report's document.
    Get {
        /// The report's id, as `list` shows it.
        id: String,
        /// Also save the document and the crash dump (if any) in this folder.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

pub(crate) fn run(endpoint: &Endpoint, action: Action) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        if let Action::Reports { action } = action {
            return reports(endpoint, action.unwrap_or(ReportsAction::List)).await;
        }
        let command = match action {
            Action::Status => RequestKind::GetState,
            Action::Join { code, name, owner } => RequestKind::Join {
                code,
                name,
                as_owner: owner,
            },
            Action::Connect => RequestKind::Connect,
            Action::Disconnect => RequestKind::Disconnect,
            Action::Leave => RequestKind::Leave,
            Action::Invite { label } => RequestKind::Admin {
                request: AdminCommand::CreateInvite { label },
            },
            Action::Rename { name } => RequestKind::Admin {
                request: AdminCommand::RenameNetwork { name },
            },
            Action::Remove { node_id } => RequestKind::Admin {
                request: AdminCommand::RemoveMember { node_id },
            },
            Action::Move { endpoints } => RequestKind::Admin {
                request: AdminCommand::PublishMove { endpoints },
            },
            Action::Reports { .. } => unreachable!("handled above"),
            Action::CheckUpdate => RequestKind::CheckForUpdates,
            Action::Update => match request(endpoint, RequestKind::GetState).await? {
                Response::State(snapshot) => snapshot
                    .install_request()
                    .context("no update is ready to install")?,
                Response::Error(failure) => bail!("{:?}: {}", failure.code, failure.detail),
                _ => bail!("expected the service state before installing an update"),
            },
        };
        let response = request(endpoint, command).await?;
        print(response)
    })
}

/// The most reports `reports list` shows.
const MAX_LISTED: usize = 500;

async fn reports(endpoint: &Endpoint, action: ReportsAction) -> Result<()> {
    match action {
        ReportsAction::List => {
            let mut shown = 0;
            loop {
                let command = AdminCommand::ListReports {
                    skip: u32::try_from(shown)?,
                };
                let Response::Reports { total, entries } = admin(endpoint, command).await? else {
                    bail!("an unexpected answer");
                };
                for entry in &entries {
                    let at = Utc::from_unix(entry.at);
                    let kind = serde_json::to_value(entry.kind)?;
                    line(&format!(
                        "{}  {at}  {:<8}  {}  {}",
                        entry.id,
                        kind.as_str().unwrap_or(""),
                        entry.member,
                        entry.game
                    ))?;
                }
                shown += entries.len();
                if entries.is_empty() || shown >= usize::try_from(total)? || shown >= MAX_LISTED {
                    if total == 0 {
                        line("no reports")?;
                    }
                    return Ok(());
                }
            }
        }
        ReportsAction::Get { id, out } => {
            let Response::Report { id, json, dump } = admin(endpoint, AdminCommand::GetReport { id }).await?
            else {
                bail!("an unexpected answer");
            };
            let pretty = serde_json::from_str::<serde_json::Value>(&json)
                .and_then(|value| serde_json::to_string_pretty(&value))
                .unwrap_or(json);
            if let Some(dir) = out {
                std::fs::create_dir_all(&dir)?;
                let name = id.replace('/', "_");
                std::fs::write(dir.join(format!("{name}.json")), &pretty)?;
                if !dump.is_empty() {
                    std::fs::write(dir.join(format!("{name}.dmp")), &dump)?;
                }
            }
            line(&pretty)
        }
    }
}

async fn admin(endpoint: &Endpoint, command: AdminCommand) -> Result<Response> {
    match request(endpoint, RequestKind::Admin { request: command }).await? {
        Response::Error(failure) => bail!("{:?}: {}", failure.code, failure.detail),
        response => Ok(response),
    }
}

fn line(text: &str) -> Result<()> {
    match writeln!(std::io::stdout().lock(), "{text}") {
        // The reader went away (`ctl reports list | head`): not an error.
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

async fn request(endpoint: &Endpoint, command: RequestKind) -> Result<Response> {
    let (mut reader, mut writer) = overlan_ipc::connect(endpoint)
        .await
        .context("the Overlan service is not running")?;
    writer.write(&Request { id: 1, command }).await?;
    tokio::time::timeout(ANSWER_TIMEOUT, async {
        loop {
            match reader.read::<ServiceMessage>().await? {
                Some(ServiceMessage::Response { id: 1, response }) => return Ok(response),
                Some(_) => {}
                None => bail!("the service closed the connection"),
            }
        }
    })
    .await
    .context("no answer from the service")?
}

fn print(response: Response) -> Result<()> {
    let text = match response {
        Response::Ok => "ok".to_owned(),
        Response::State(snapshot) => summary(&snapshot)?,
        Response::Invite { code, .. } => code,
        Response::Invites { invites } => serde_json::to_string_pretty(&invites)?,
        Response::Stats(stats) => serde_json::to_string_pretty(&stats)?,
        Response::Update { update } => serde_json::to_string_pretty(&update)?,
        Response::Reports { .. } | Response::Report { .. } => bail!("an unexpected answer"),
        Response::Error(failure) => bail!("{:?}: {}", failure.code, failure.detail),
    };
    match writeln!(std::io::stdout().lock(), "{text}") {
        // The reader went away (`ctl status | head`): not an error.
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

fn summary(snapshot: &Snapshot) -> Result<String> {
    // The chat is noise in a status dump.
    let mut value = serde_json::to_value(snapshot)?;
    if let Some(object) = value.as_object_mut() {
        object.remove("chat");
    }
    Ok(serde_json::to_string_pretty(&value)?)
}
