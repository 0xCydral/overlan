//! `overlan-service ctl`: drive the running service from a terminal, the
//! same way the GUI does. Useful on machines without a desktop.

use std::io::Write as _;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use overlan_ipc::{AdminCommand, Endpoint, Request, RequestKind, Response, ServiceMessage, Snapshot};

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
    /// Look for a new release now and print it (`null` when up to date).
    CheckUpdate,
    /// Install the downloaded update now (the service restarts).
    Update,
}

pub(crate) fn run(endpoint: &Endpoint, action: Action) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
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
