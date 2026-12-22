//! The client side of the service connection, as an iced subscription.
//!
//! [`subscription`] keeps one connection to the service alive. It connects,
//! asks for the state, forwards everything the service sends as
//! [`Event::Message`], writes the requests the application sends through its
//! [`Handle`], and reconnects with a short backoff whenever the service is
//! down. The application only ever sees [`Event`]s.
//!
//! [`Tracker`] pairs requests with their responses by id.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::time::Duration;

use futures::SinkExt;
use futures::channel::mpsc as events;
use futures::stream::Stream;
use iced::Subscription;
use overlan_ipc::{Endpoint, IpcError, Reader, Request, RequestKind, ServiceMessage, Writer};
use tokio::sync::mpsc;

/// Id of the state request sent automatically on every connect.
///
/// [`Tracker`] never issues it, so a response with this id is not awaited by
/// anyone in particular: it is simply a state update.
pub(crate) const INITIAL_REQUEST_ID: u64 = 0;

/// First wait before reconnecting.
const BACKOFF_START: Duration = Duration::from_secs(1);
/// Longest wait before reconnecting.
const BACKOFF_MAX: Duration = Duration::from_secs(5);
/// Environment variable that points the app at another endpoint (development).
const ENDPOINT_VARIABLE: &str = "OVERLAN_IPC_ENDPOINT";

/// Why the service cannot be used right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkIssue {
    /// Nothing is listening: the service is not running.
    NotRunning,
    /// The service speaks another protocol version.
    Incompatible,
    /// Anything else (dropped connection, malformed data).
    Failed,
}

impl LinkIssue {
    /// Classifies a connection error.
    pub(crate) fn classify(error: &IpcError) -> Self {
        match error {
            IpcError::Io(io) if matches!(io.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                Self::NotRunning
            }
            IpcError::VersionMismatch { .. } => Self::Incompatible,
            _ => Self::Failed,
        }
    }
}

/// Something that happened on the connection.
#[derive(Debug, Clone)]
pub(crate) enum Event {
    /// The connection is up; requests can be sent through the handle.
    Connected(Handle),
    /// The connection is down, or could not be established.
    Disconnected(LinkIssue),
    /// The service sent a message.
    Message(ServiceMessage),
}

/// Sends requests to the service over the current connection.
#[derive(Debug, Clone)]
pub(crate) struct Handle {
    sender: mpsc::UnboundedSender<Request>,
}

#[cfg(test)]
impl Handle {
    /// A handle whose requests are read by the test instead of a service.
    pub(crate) fn detached() -> (Self, mpsc::UnboundedReceiver<Request>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, receiver)
    }
}

impl Handle {
    /// Queues `request`. Returns `false` when the connection is gone.
    pub(crate) fn send(&self, request: Request) -> bool {
        self.sender.send(request).is_ok()
    }
}

/// The endpoint to use: `OVERLAN_IPC_ENDPOINT` when set (development),
/// otherwise the installed service.
pub(crate) fn endpoint() -> Endpoint {
    resolve_endpoint(std::env::var(ENDPOINT_VARIABLE).ok())
}

fn resolve_endpoint(override_path: Option<String>) -> Endpoint {
    match override_path.filter(|path| !path.trim().is_empty()) {
        Some(path) => Endpoint::at(path),
        None => Endpoint::service(),
    }
}

/// Identity of the subscription: a new endpoint restarts it.
struct EndpointKey(String);

impl Hash for EndpointKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// A subscription that maintains the connection to the service at `endpoint`.
pub(crate) fn subscription(endpoint: &Endpoint) -> Subscription<Event> {
    Subscription::run_with(EndpointKey(endpoint.path().to_owned()), |key| {
        connection(Endpoint::at(key.0.clone()))
    })
}

fn connection(endpoint: Endpoint) -> impl Stream<Item = Event> {
    iced::stream::channel(64, async move |mut output| {
        keep_connected(&endpoint, &mut output).await;
    })
}

/// Wait before the next reconnect attempt: doubles up to [`BACKOFF_MAX`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Backoff(Duration);

impl Backoff {
    const fn new() -> Self {
        Self(BACKOFF_START)
    }

    /// The wait to use now; the following one is longer.
    fn next(&mut self) -> Duration {
        let current = self.0;
        self.0 = (current * 2).min(BACKOFF_MAX);
        current
    }
}

async fn keep_connected(endpoint: &Endpoint, output: &mut events::Sender<Event>) {
    let mut backoff = Backoff::new();
    let mut announced = None;
    loop {
        let issue = match overlan_ipc::connect(endpoint).await {
            Ok((reader, writer)) => {
                backoff = Backoff::new();
                // A working connection makes the next problem news again.
                announced = None;
                match serve(reader, writer, output).await {
                    Session::Detached => return,
                    Session::Ended(issue) => issue,
                }
            }
            Err(error) => LinkIssue::classify(&error),
        };
        // Report a problem once, not on every retry.
        if announced != Some(issue) {
            announced = Some(issue);
            if output.send(Event::Disconnected(issue)).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(backoff.next()).await;
    }
}

/// How a connected session ended.
enum Session {
    /// The connection broke or the service closed it.
    Ended(LinkIssue),
    /// The application stopped listening: stop the whole subscription.
    Detached,
}

async fn serve(mut reader: Reader, mut writer: Writer, output: &mut events::Sender<Event>) -> Session {
    let (sender, mut requests) = mpsc::unbounded_channel();

    let first = Request {
        id: INITIAL_REQUEST_ID,
        command: RequestKind::GetState,
    };
    if writer.write(&first).await.is_err() {
        return Session::Ended(LinkIssue::Failed);
    }
    if output.send(Event::Connected(Handle { sender })).await.is_err() {
        return Session::Detached;
    }

    loop {
        tokio::select! {
            incoming = reader.read::<ServiceMessage>() => match incoming {
                Ok(Some(message)) => {
                    if output.send(Event::Message(message)).await.is_err() {
                        return Session::Detached;
                    }
                }
                Ok(None) => return Session::Ended(LinkIssue::NotRunning),
                Err(_) => return Session::Ended(LinkIssue::Failed),
            },
            outgoing = requests.recv() => match outgoing {
                Some(request) => {
                    if writer.write(&request).await.is_err() {
                        return Session::Ended(LinkIssue::Failed);
                    }
                }
                // Every handle was dropped; reconnect to get a fresh one.
                None => return Session::Ended(LinkIssue::Failed),
            },
        }
    }
}

/// Issues request ids and pairs responses with what they were for.
///
/// `T` describes the purpose of a request, so that a response can be routed
/// without the service echoing anything but the id.
#[derive(Debug)]
pub(crate) struct Tracker<T> {
    next_id: u64,
    pending: HashMap<u64, T>,
}

impl<T> Tracker<T> {
    pub(crate) fn new() -> Self {
        Self {
            next_id: INITIAL_REQUEST_ID + 1,
            pending: HashMap::new(),
        }
    }

    /// Builds the request for `command` and remembers its `purpose`.
    pub(crate) fn issue(&mut self, command: RequestKind, purpose: T) -> Request {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, purpose);
        Request { id, command }
    }

    /// The purpose of the request answered by `id`, if it is awaited.
    /// Each request is answered once: resolving forgets it.
    pub(crate) fn resolve(&mut self, id: u64) -> Option<T> {
        self.pending.remove(&id)
    }

    /// Forgets every request, returning their purposes (the connection that
    /// would have answered them is gone).
    pub(crate) fn drain(&mut self) -> Vec<T> {
        self.pending.drain().map(|(_, purpose)| purpose).collect()
    }

    /// Whether a request matching `predicate` is waiting for its response.
    pub(crate) fn any(&self, predicate: impl Fn(&T) -> bool) -> bool {
        self.pending.values().any(predicate)
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use futures::StreamExt;
    use overlan_ipc::Listener;

    use super::*;

    #[test]
    fn backoff_doubles_up_to_the_limit_and_restarts() {
        let mut backoff = Backoff::new();
        let waits: Vec<_> = (0..5).map(|_| backoff.next().as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 5, 5]);
        backoff = Backoff::new();
        assert_eq!(backoff.next(), BACKOFF_START);
    }

    #[test]
    fn endpoint_override_wins_but_blank_is_ignored() {
        assert_eq!(
            resolve_endpoint(Some("/tmp/mock.sock".into())),
            Endpoint::at("/tmp/mock.sock")
        );
        assert_eq!(resolve_endpoint(Some("  ".into())), Endpoint::service());
        assert_eq!(resolve_endpoint(None), Endpoint::service());
    }

    #[test]
    fn errors_are_classified_for_the_user() {
        let io = |kind| IpcError::Io(io::Error::from(kind));
        assert_eq!(
            LinkIssue::classify(&io(ErrorKind::NotFound)),
            LinkIssue::NotRunning
        );
        assert_eq!(
            LinkIssue::classify(&io(ErrorKind::ConnectionRefused)),
            LinkIssue::NotRunning
        );
        assert_eq!(
            LinkIssue::classify(&io(ErrorKind::PermissionDenied)),
            LinkIssue::Failed
        );
        assert_eq!(
            LinkIssue::classify(&IpcError::VersionMismatch { service: 9 }),
            LinkIssue::Incompatible
        );
        assert_eq!(LinkIssue::classify(&IpcError::Closed), LinkIssue::Failed);
    }

    /// A unique endpoint for one test.
    fn test_endpoint(name: &str) -> Endpoint {
        let unique = format!("overlan-gui-test-{}-{name}", std::process::id());
        if cfg!(windows) {
            Endpoint::at(format!(r"\\.\pipe\{unique}"))
        } else {
            Endpoint::at(
                std::env::temp_dir()
                    .join(format!("{unique}.sock"))
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    /// The client stream, driven on its own task as iced does.
    struct Events(mpsc::UnboundedReceiver<Event>);

    impl Events {
        fn start(endpoint: Endpoint) -> Self {
            let (sender, receiver) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                let mut stream = Box::pin(connection(endpoint));
                while let Some(event) = stream.next().await {
                    if sender.send(event).is_err() {
                        break;
                    }
                }
            });
            Self(receiver)
        }

        async fn next(&mut self) -> Event {
            match tokio::time::timeout(Duration::from_secs(5), self.0.recv()).await {
                Ok(Some(event)) => event,
                other => panic!("no event: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn client_asks_for_the_state_and_relays_requests_and_responses() {
        let endpoint = test_endpoint("relay");
        let mut listener = Listener::bind(&endpoint).unwrap_or_else(|e| panic!("{e}"));
        let mut events = Events::start(endpoint);

        let (mut reader, mut writer) = overlan_ipc::accept(&mut listener)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let first: Option<Request> = reader.read().await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            first,
            Some(Request {
                id: INITIAL_REQUEST_ID,
                command: RequestKind::GetState
            })
        );

        let Event::Connected(handle) = events.next().await else {
            panic!("expected the connection to be announced");
        };
        let connect = Request {
            id: 7,
            command: RequestKind::Connect,
        };
        assert!(handle.send(connect.clone()));
        let received: Option<Request> = reader.read().await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(received, Some(connect));

        let answer = ServiceMessage::Response {
            id: 7,
            response: overlan_ipc::Response::Ok,
        };
        writer.write(&answer).await.unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(events.next().await, Event::Message(message) if message == answer));
    }

    #[tokio::test]
    async fn client_reports_a_missing_service_once_and_connects_when_it_appears() {
        let endpoint = test_endpoint("late");
        let mut events = Events::start(endpoint.clone());
        assert!(matches!(
            events.next().await,
            Event::Disconnected(LinkIssue::NotRunning)
        ));

        let mut listener = Listener::bind(&endpoint).unwrap_or_else(|e| panic!("{e}"));
        let _client = overlan_ipc::accept(&mut listener).await;
        assert!(matches!(events.next().await, Event::Connected(_)));
    }

    #[tokio::test]
    async fn client_reconnects_after_the_service_drops_the_connection() {
        let endpoint = test_endpoint("drop");
        let mut listener = Listener::bind(&endpoint).unwrap_or_else(|e| panic!("{e}"));
        let mut events = Events::start(endpoint);

        let first = overlan_ipc::accept(&mut listener)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(events.next().await, Event::Connected(_)));
        drop(first);
        assert!(matches!(events.next().await, Event::Disconnected(_)));

        let second = overlan_ipc::accept(&mut listener)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(events.next().await, Event::Connected(_)));

        // The same problem after a working connection is news again.
        drop(second);
        assert!(matches!(events.next().await, Event::Disconnected(_)));
    }

    #[test]
    fn tracker_never_issues_the_initial_id() {
        let mut tracker = Tracker::new();
        let first = tracker.issue(RequestKind::Connect, "connect");
        assert_ne!(first.id, INITIAL_REQUEST_ID);
        assert_eq!(tracker.resolve(INITIAL_REQUEST_ID), None);
    }

    #[test]
    fn tracker_pairs_responses_by_id_out_of_order() {
        let mut tracker = Tracker::new();
        let a = tracker.issue(RequestKind::Connect, "a");
        let b = tracker.issue(RequestKind::Disconnect, "b");
        assert_ne!(a.id, b.id);
        assert_eq!(tracker.resolve(b.id), Some("b"));
        assert_eq!(tracker.resolve(a.id), Some("a"));
    }

    #[test]
    fn tracker_answers_each_request_once() {
        let mut tracker = Tracker::new();
        let request = tracker.issue(RequestKind::GetState, 1);
        assert_eq!(tracker.resolve(request.id), Some(1));
        assert_eq!(tracker.resolve(request.id), None);
        assert_eq!(tracker.resolve(999), None);
    }

    #[test]
    fn tracker_drains_what_a_lost_connection_never_answered() {
        let mut tracker = Tracker::new();
        tracker.issue(RequestKind::Connect, 1);
        tracker.issue(RequestKind::Disconnect, 2);
        assert!(tracker.any(|&purpose| purpose == 2));
        let mut lost = tracker.drain();
        lost.sort_unstable();
        assert_eq!(lost, [1, 2]);
        assert!(!tracker.any(|_| true));
    }
}
