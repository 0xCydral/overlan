//! Accepts GUI connections and bridges them to the service actor.

use std::time::Duration;

use overlan_ipc::{Listener, Request, ServiceMessage};
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::runtime::{ClientId, Input};

/// Messages queued per GUI before it is considered stuck and dropped.
const CLIENT_QUEUE: usize = 256;

/// Serves clients until the actor goes away.
pub(crate) async fn serve(mut listener: Listener, inputs: mpsc::Sender<Input>) {
    let mut next: ClientId = 0;
    loop {
        match overlan_ipc::accept(&mut listener).await {
            Ok((reader, writer)) => {
                next += 1;
                tokio::spawn(client(next, reader, writer, inputs.clone()));
            }
            Err(e) => {
                warn!("accepting a GUI connection failed: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        if inputs.is_closed() {
            return;
        }
    }
}

async fn client(
    id: ClientId,
    mut reader: overlan_ipc::Reader,
    mut writer: overlan_ipc::Writer,
    inputs: mpsc::Sender<Input>,
) {
    let (tx, mut rx) = mpsc::channel::<ServiceMessage>(CLIENT_QUEUE);
    if inputs.send(Input::Connected(id, tx)).await.is_err() {
        return;
    }
    let writer_task = tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            if writer.write(&message).await.is_err() {
                break;
            }
        }
    });
    loop {
        match reader.read::<Request>().await {
            Ok(Some(request)) => {
                if inputs.send(Input::Request(id, request)).await.is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                debug!(client = id, "closing GUI connection: {e}");
                break;
            }
        }
    }
    let _ = inputs.send(Input::Gone(id)).await;
    writer_task.abort();
}
