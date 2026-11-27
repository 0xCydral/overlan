//! Real local transport: pipe or Unix socket.

use std::sync::atomic::{AtomicU32, Ordering};

use overlan_ipc::{
    Endpoint, IpcError, Listener, Request, RequestKind, Response, ServiceMessage, accept, connect,
};

fn unique_endpoint() -> Endpoint {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let tag = format!(
        "overlan-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    #[cfg(windows)]
    {
        Endpoint::at(format!(r"\\.\pipe\{tag}"))
    }
    #[cfg(not(windows))]
    {
        Endpoint::at(
            std::env::temp_dir()
                .join(format!("{tag}.sock"))
                .to_string_lossy()
                .into_owned(),
        )
    }
}

fn ok<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|e| panic!("{e}"))
}

/// Echo service: answers every request with `Ok` until the client leaves.
async fn serve(mut listener: Listener, clients: usize) {
    for _ in 0..clients {
        let (mut reader, mut writer) = ok(accept(&mut listener).await);
        tokio::spawn(async move {
            while let Some(request) = ok(reader.read::<Request>().await) {
                let message = ServiceMessage::Response {
                    id: request.id,
                    response: Response::Ok,
                };
                ok(writer.write(&message).await);
            }
        });
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_and_response_over_the_local_transport() {
    let endpoint = unique_endpoint();
    let listener = ok(Listener::bind(&endpoint));
    let server = tokio::spawn(serve(listener, 1));

    let (mut reader, mut writer) = ok(connect(&endpoint).await);
    ok(writer
        .write(&Request {
            id: 7,
            command: RequestKind::GetState,
        })
        .await);
    let reply = ok(reader.read::<ServiceMessage>().await);
    assert_eq!(
        reply,
        Some(ServiceMessage::Response {
            id: 7,
            response: Response::Ok
        })
    );
    ok(server.await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_clients_are_served_concurrently() {
    let endpoint = unique_endpoint();
    let listener = ok(Listener::bind(&endpoint));
    let server = tokio::spawn(serve(listener, 3));

    let mut clients = Vec::new();
    for _ in 0..3 {
        clients.push(ok(connect(&endpoint).await));
    }
    for (index, (reader, writer)) in clients.iter_mut().enumerate() {
        let id = u64::try_from(index).unwrap_or(u64::MAX);
        ok(writer
            .write(&Request {
                id,
                command: RequestKind::Connect,
            })
            .await);
        let reply = ok(reader.read::<ServiceMessage>().await);
        assert!(matches!(reply, Some(ServiceMessage::Response { id: got, .. }) if got == id));
    }
    ok(server.await);
}

#[tokio::test]
async fn binding_twice_fails() {
    let endpoint = unique_endpoint();
    let _first = ok(Listener::bind(&endpoint));
    assert!(Listener::bind(&endpoint).is_err());
}

#[tokio::test]
async fn connecting_without_a_service_reports_not_found() {
    let endpoint = unique_endpoint();
    match connect(&endpoint).await {
        Err(IpcError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
        other => panic!("unexpected: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn version_mismatch_is_detected() {
    let endpoint = unique_endpoint();
    let mut listener = ok(Listener::bind(&endpoint));
    let server = tokio::spawn(async move {
        let (_reader, mut writer) = ok(listener.accept().await).into_messages();
        ok(writer.write(&ServiceMessage::Hello { version: 999 }).await);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    });
    let result = connect(&endpoint).await;
    assert!(matches!(result, Err(IpcError::VersionMismatch { service: 999 })));
    ok(server.await);
}
