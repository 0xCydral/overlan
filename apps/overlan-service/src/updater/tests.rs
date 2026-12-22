//! The updater end to end with a fake network and a fake operating system.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ed25519_dalek::SigningKey;
use overlan_update::{INSTALLER_NAME, encode_hex, installer_url};
use sha2::{Digest, Sha256};

use super::*;

const CURRENT: Version = Version::new(0, 1, 0);
const NEXT: Version = Version::new(0, 2, 0);
const BODY: &[u8] = b"pretend this is Overlan-Setup.exe";

fn key() -> SigningKey {
    SigningKey::from_bytes(&[21; 32])
}

fn public() -> [u8; 32] {
    key().verifying_key().to_bytes()
}

fn release(version: Version, body: &[u8], author: &SigningKey) -> SignedManifest {
    let mut signed = SignedManifest {
        version: version.to_string(),
        url: installer_url(version, INSTALLER_NAME),
        sha256: encode_hex(&Sha256::digest(body)),
        size: body.len() as u64,
        notes: "What is new".to_owned(),
        signature: String::new(),
    };
    signed.sign(author);
    signed
}

#[derive(Debug)]
enum Published {
    Manifest(SignedManifest),
    Nothing,
    Offline,
}

#[derive(Debug)]
struct FakeSource {
    published: Mutex<Published>,
    served: Mutex<Vec<u8>>,
    downloads: AtomicUsize,
}

impl FakeSource {
    fn new(published: Published, served: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            published: Mutex::new(published),
            served: Mutex::new(served.to_vec()),
            downloads: AtomicUsize::new(0),
        })
    }

    fn publish(&self, published: Published) {
        *self.published.lock().unwrap_or_else(|e| panic!("{e}")) = published;
    }
}

impl Source for FakeSource {
    fn manifest(&self, _channel: UpdateChannel) -> Result<SignedManifest, Error> {
        match &*self.published.lock().unwrap_or_else(|e| panic!("{e}")) {
            Published::Manifest(signed) => Ok(signed.clone()),
            Published::Nothing => Err(Error::NotFound),
            Published::Offline => Err(Error::Transfer("offline".into())),
        }
    }

    fn download(&self, manifest: &VerifiedManifest, out: &mut dyn Write) -> Result<(), Error> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        let body = self.served.lock().unwrap_or_else(|e| panic!("{e}")).clone();
        out.write_all(&body)?;
        if body.len() as u64 == manifest.size() && Sha256::digest(&body).as_slice() == manifest.sha256() {
            Ok(())
        } else {
            Err(Error::Mismatch)
        }
    }
}

#[derive(Debug, Default)]
struct FakeLauncher {
    launched: Mutex<Vec<PathBuf>>,
    opened: AtomicUsize,
    refuse: bool,
}

impl Launcher for FakeLauncher {
    fn launch_installer(&self, installer: &Path) -> io::Result<()> {
        if self.refuse {
            return Err(io::Error::other("refused"));
        }
        self.launched
            .lock()
            .unwrap_or_else(|e| panic!("{e}"))
            .push(installer.to_owned());
        Ok(())
    }

    fn open_app(&self) -> io::Result<()> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct Harness {
    source: Arc<FakeSource>,
    launcher: Arc<FakeLauncher>,
    handle: Handle,
    events: mpsc::Receiver<Event>,
    dir: PathBuf,
}

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("overlan-updater-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn setup(source: &Arc<FakeSource>, launcher: &Arc<FakeLauncher>, first_check: Duration) -> UpdateSetup {
    UpdateSetup {
        current: CURRENT,
        public_key: public(),
        source: Arc::clone(source) as Arc<dyn Source>,
        launcher: Arc::clone(launcher) as Arc<dyn Launcher>,
        first_check,
        check_every: Duration::from_secs(3600),
        retry_after: Duration::from_secs(3600),
        reopen_delay: Duration::from_millis(10),
        installer_limit: Duration::from_secs(3600),
    }
}

impl Harness {
    /// A running updater whose first automatic check is far away, so tests
    /// drive it by hand.
    fn manual(name: &str, published: Published, served: &[u8]) -> Self {
        Self::start(
            name,
            published,
            served,
            Duration::from_secs(3600),
            FakeLauncher::default(),
        )
    }

    fn start(
        name: &str,
        published: Published,
        served: &[u8],
        first: Duration,
        launcher: FakeLauncher,
    ) -> Self {
        let source = FakeSource::new(published, served);
        let launcher = Arc::new(launcher);
        let dir = dir(name);
        let (tx, events) = mpsc::channel(32);
        let handle = spawn(setup(&source, &launcher, first), dir.clone(), || false, tx);
        Self {
            source,
            launcher,
            handle,
            events,
            dir,
        }
    }

    async fn next(&mut self) -> Event {
        tokio::time::timeout(Duration::from_secs(5), self.events.recv())
            .await
            .unwrap_or_else(|_| panic!("no event within 5 s"))
            .unwrap_or_else(|| panic!("the updater stopped"))
    }

    /// The next status, skipping nothing: tests assert the exact order.
    async fn next_status(&mut self) -> Status {
        match self.next().await {
            Event::Status(status) => status,
            other => panic!("expected a status, got {other:?}"),
        }
    }

    async fn check(&mut self) -> Result<Option<UpdateInfo>, String> {
        assert!(self.handle.check(Some((1, 7))));
        loop {
            match self.next().await {
                Event::Checked { reply_to, result } => {
                    assert_eq!(reply_to, (1, 7));
                    return result;
                }
                Event::Status(_) => {}
                other @ (Event::Applied { .. } | Event::Selected { .. }) => panic!("unexpected {other:?}"),
            }
        }
    }

    /// Waits until the update is downloaded and verified.
    async fn until_ready(&mut self) -> Status {
        loop {
            let status = self.next_status().await;
            if status.update.as_ref().is_some_and(|u| u.ready) {
                return status;
            }
        }
    }
}

fn offered(version: &str, ready: bool) -> UpdateInfo {
    UpdateInfo {
        version: version.to_owned(),
        notes: "What is new".to_owned(),
        ready,
    }
}

#[tokio::test]
async fn a_new_release_is_downloaded_then_installed() {
    let mut h = Harness::manual("flow", Published::Manifest(release(NEXT, BODY, &key())), BODY);
    // The check is answered as soon as the manifest is read...
    let answer = h.check().await;
    assert_eq!(answer, Ok(Some(offered("0.2.0", false))));
    // ...and the download finishes afterwards.
    let status = h.until_ready().await;
    assert_eq!(status.update, Some(offered("0.2.0", true)));
    assert!(!status.found_at_startup);
    assert_eq!(status.attempts, 0);
    assert_eq!(h.source.downloads.load(Ordering::SeqCst), 1);

    assert!(h.handle.apply(Some((1, 8)), true, "0.2.0"));
    // The attempt is counted before the answer.
    let status = h.next_status().await;
    assert_eq!(status.attempts, 1);
    match h.next().await {
        Event::Applied { reply_to, result } => {
            assert_eq!(reply_to, Some((1, 8)));
            assert_eq!(result, Ok(()));
        }
        other => panic!("expected the apply result, got {other:?}"),
    }
    let launched = h
        .launcher
        .launched
        .lock()
        .unwrap_or_else(|e| panic!("{e}"))
        .clone();
    assert_eq!(launched, vec![h.dir.join("Overlan-Setup-0.2.0.exe")]);
    assert_eq!(std::fs::read(&launched[0]).unwrap_or_default(), BODY);
    assert!(
        h.dir.join("relaunch-gui").exists(),
        "a GUI was open: reopen it afterwards"
    );
}

#[tokio::test]
async fn switching_during_a_download_discards_the_old_offer_and_queued_apply() {
    let mut h = Harness::manual("switch", Published::Manifest(release(NEXT, BODY, &key())), BODY);
    assert_eq!(h.check().await, Ok(Some(offered("0.2.0", false))));
    assert!(h.handle.select(UpdateChannel::Nightly, (1, 10)));
    assert!(h.handle.apply(None, false, "0.2.0"));
    // The prior check may complete, but no ready state crosses the switch.
    h.until_ready().await;
    assert!(matches!(
        h.next().await,
        Event::Selected {
            result: Ok(UpdateChannel::Nightly),
            ..
        }
    ));
    assert!(h.next_status().await.update.is_none());
    assert!(matches!(
        h.next().await,
        Event::Applied {
            result: Err(ApplyFailure::NothingReady),
            ..
        }
    ));
    assert!(h.check().await.is_err(), "Stable signature in the Nightly feed");
    assert!(!h.dir.join("Overlan-Setup-0.2.0.exe").exists());
    assert!(
        h.launcher
            .launched
            .lock()
            .unwrap_or_else(|e| panic!("{e}"))
            .is_empty()
    );
}

#[tokio::test]
async fn failed_selection_keeps_the_previous_feed_and_offer() {
    let mut h = Harness::manual(
        "switch-failure",
        Published::Manifest(release(NEXT, BODY, &key())),
        BODY,
    );
    h.check().await.unwrap_or_else(|e| panic!("{e}"));
    h.until_ready().await;
    std::fs::create_dir(h.dir.join("channel.tmp")).unwrap_or_else(|e| panic!("{e}"));
    assert!(h.handle.select(UpdateChannel::Nightly, (1, 11)));
    assert!(matches!(h.next().await, Event::Selected { result: Err(_), .. }));
    assert_eq!(h.check().await, Ok(Some(offered("0.2.0", true))));
}

#[tokio::test]
async fn the_app_is_only_reopened_when_it_was_open() {
    let mut h = Harness::manual("no-gui", Published::Manifest(release(NEXT, BODY, &key())), BODY);
    h.check().await.unwrap_or_else(|e| panic!("{e}"));
    h.until_ready().await;
    assert!(h.handle.apply(None, false, "0.2.0"));
    let _ = h.next_status().await;
    assert!(matches!(h.next().await, Event::Applied { result: Ok(()), .. }));
    assert!(!h.dir.join("relaunch-gui").exists());
}

#[tokio::test]
async fn the_same_or_an_older_release_is_not_an_update() {
    for version in [CURRENT, Version::new(0, 0, 9)] {
        let mut h = Harness::manual("same", Published::Manifest(release(version, BODY, &key())), BODY);
        assert_eq!(h.check().await, Ok(None), "{version}");
        assert_eq!(h.source.downloads.load(Ordering::SeqCst), 0);
        assert!(!h.dir.join(format!("Overlan-Setup-{version}.exe")).exists());
    }
}

#[tokio::test]
async fn nothing_published_yet_is_not_an_error() {
    let mut h = Harness::manual("nothing", Published::Nothing, BODY);
    assert_eq!(h.check().await, Ok(None));
}

#[tokio::test]
async fn an_unreachable_network_is_reported() {
    let mut h = Harness::manual("offline", Published::Offline, BODY);
    let Err(error) = h.check().await else {
        panic!("an unreachable network must be an error");
    };
    assert!(error.contains("offline"), "{error}");
}

#[tokio::test]
async fn a_manifest_signed_with_another_key_is_refused_and_nothing_is_downloaded() {
    let stranger = SigningKey::from_bytes(&[99; 32]);
    let mut h = Harness::manual(
        "stranger",
        Published::Manifest(release(NEXT, BODY, &stranger)),
        BODY,
    );
    assert!(h.check().await.is_err());
    assert_eq!(h.source.downloads.load(Ordering::SeqCst), 0);
    // And nothing can be applied.
    assert!(h.handle.apply(Some((1, 9)), false, "0.2.0"));
    assert!(matches!(
        h.next().await,
        Event::Status(Status { update: None, .. })
    ));
    assert!(matches!(
        h.next().await,
        Event::Applied {
            result: Err(ApplyFailure::NothingReady),
            ..
        }
    ));
}

#[tokio::test]
async fn a_download_that_is_not_the_signed_installer_is_discarded() {
    let mut h = Harness::manual(
        "corrupt",
        Published::Manifest(release(NEXT, BODY, &key())),
        b"pretend this is Overlan-Setup.exe, but changed",
    );
    assert_eq!(h.check().await, Ok(Some(offered("0.2.0", false))));
    // Give the failed download time to finish, then look at the folder.
    for _ in 0..100 {
        if h.source.downloads.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let leftovers: Vec<_> = std::fs::read_dir(&h.dir)
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
    assert!(h.handle.apply(None, false, "0.2.0"));
    loop {
        match h.next().await {
            Event::Applied { result, .. } => {
                assert_eq!(result, Err(ApplyFailure::NothingReady));
                break;
            }
            Event::Status(status) => assert!(status.update.is_none_or(|u| !u.ready)),
            other @ (Event::Checked { .. } | Event::Selected { .. }) => panic!("unexpected {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_release_that_was_pulled_is_forgotten() {
    let mut h = Harness::manual("pulled", Published::Manifest(release(NEXT, BODY, &key())), BODY);
    h.check().await.unwrap_or_else(|e| panic!("{e}"));
    h.until_ready().await;
    // The maintainers withdraw 0.2.0: the latest is the installed version.
    h.source
        .publish(Published::Manifest(release(CURRENT, BODY, &key())));
    assert_eq!(h.check().await, Ok(None));
    assert!(!h.dir.join("Overlan-Setup-0.2.0.exe").exists());
}

#[tokio::test]
async fn the_first_check_happens_by_itself() {
    let mut h = Harness::start(
        "auto",
        Published::Manifest(release(NEXT, BODY, &key())),
        BODY,
        Duration::from_millis(20),
        FakeLauncher::default(),
    );
    let status = h.until_ready().await;
    assert_eq!(status.update, Some(offered("0.2.0", true)));
}

#[tokio::test]
async fn an_installer_downloaded_before_a_restart_is_ready_at_once() {
    let first = Harness::manual(
        "restart-a",
        Published::Manifest(release(NEXT, BODY, &key())),
        BODY,
    );
    let mut first = first;
    first.check().await.unwrap_or_else(|e| panic!("{e}"));
    first.until_ready().await;
    let dir = first.dir.clone();
    drop(first);

    // A new service run over the same folder; the network is down.
    let source = FakeSource::new(Published::Offline, BODY);
    let launcher = Arc::new(FakeLauncher::default());
    let (tx, mut events) = mpsc::channel(8);
    let handle = spawn(
        setup(&source, &launcher, Duration::from_secs(3600)),
        dir,
        || false,
        tx,
    );
    let Some(Event::Status(status)) = events.recv().await else {
        panic!("expected a status");
    };
    assert_eq!(status.update, Some(offered("0.2.0", true)));
    assert!(status.found_at_startup);
    assert!(handle.apply(None, false, "0.2.0"));
}

#[tokio::test]
async fn a_tampered_installer_is_not_started() {
    let mut h = Harness::manual("tamper", Published::Manifest(release(NEXT, BODY, &key())), BODY);
    h.check().await.unwrap_or_else(|e| panic!("{e}"));
    h.until_ready().await;
    std::fs::write(h.dir.join("Overlan-Setup-0.2.0.exe"), b"something else")
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(h.handle.apply(Some((1, 8)), true, "0.2.0"));
    let _ = h.next_status().await;
    match h.next().await {
        Event::Applied { result, .. } => {
            assert!(matches!(result, Err(ApplyFailure::Failed(_))), "{result:?}");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        h.launcher
            .launched
            .lock()
            .unwrap_or_else(|e| panic!("{e}"))
            .is_empty()
    );
    assert!(!h.dir.join("relaunch-gui").exists());
}

#[tokio::test]
async fn a_failed_start_counts_and_does_not_leave_the_marker() {
    let mut h = Harness::start(
        "refused",
        Published::Manifest(release(NEXT, BODY, &key())),
        BODY,
        Duration::from_secs(3600),
        FakeLauncher {
            refuse: true,
            ..FakeLauncher::default()
        },
    );
    h.check().await.unwrap_or_else(|e| panic!("{e}"));
    h.until_ready().await;
    assert!(h.handle.apply(None, true, "0.2.0"));
    let status = h.next_status().await;
    assert_eq!(status.attempts, 1);
    assert!(matches!(
        h.next().await,
        Event::Applied {
            result: Err(ApplyFailure::Failed(_)),
            ..
        }
    ));
    assert!(!h.dir.join("relaunch-gui").exists());
}

#[tokio::test]
async fn the_app_is_reopened_after_an_update() {
    let dir = dir("reopen");
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(dir.join("relaunch-gui"), b"1").unwrap_or_else(|e| panic!("{e}"));
    let source = FakeSource::new(Published::Nothing, BODY);
    let launcher = Arc::new(FakeLauncher::default());
    let (tx, _events) = mpsc::channel(8);
    let _handle = spawn(
        setup(&source, &launcher, Duration::from_secs(3600)),
        dir.clone(),
        || false,
        tx,
    );
    for _ in 0..100 {
        if launcher.opened.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(launcher.opened.load(Ordering::SeqCst), 1);
    assert!(!dir.join("relaunch-gui").exists(), "the marker is consumed");
}

#[tokio::test]
async fn a_timed_check_does_not_download_during_a_game() {
    static GAME: AtomicBool = AtomicBool::new(true);
    let source = FakeSource::new(Published::Manifest(release(NEXT, BODY, &key())), BODY);
    let launcher = Arc::new(FakeLauncher::default());
    let (tx, mut events) = mpsc::channel(32);
    let mut setup = setup(&source, &launcher, Duration::from_millis(10));
    setup.retry_after = Duration::from_millis(50);
    let _handle = spawn(setup, dir("game"), || GAME.load(Ordering::SeqCst), tx);
    // The release is offered, twice, and still not downloaded.
    for _ in 0..2 {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
            Ok(Some(Event::Status(status))) => assert_eq!(status.update, Some(offered("0.2.0", false))),
            other => panic!("expected an offer, got {other:?}"),
        }
    }
    assert_eq!(source.downloads.load(Ordering::SeqCst), 0);
    // The game ends: the next look downloads it.
    GAME.store(false, Ordering::SeqCst);
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
            Ok(Some(Event::Status(status))) if status.update == Some(offered("0.2.0", true)) => break,
            Ok(Some(_)) => {}
            other => panic!("the update was not downloaded: {other:?}"),
        }
    }
    assert_eq!(source.downloads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_check_the_member_asked_for_downloads_during_a_game() {
    let source = FakeSource::new(Published::Manifest(release(NEXT, BODY, &key())), BODY);
    let launcher = Arc::new(FakeLauncher::default());
    let (tx, mut events) = mpsc::channel(32);
    let setup = setup(&source, &launcher, Duration::from_secs(3600));
    let handle = spawn(setup, dir("game-asked"), || true, tx);
    assert!(handle.check(Some((1, 7))));
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
            Ok(Some(Event::Status(status))) if status.update == Some(offered("0.2.0", true)) => break,
            Ok(Some(_)) => {}
            other => panic!("the update was not downloaded: {other:?}"),
        }
    }
}

#[tokio::test]
async fn an_installer_that_failed_leaves_the_app_open_again() {
    for (reopen, opened) in [(true, 1), (false, 0)] {
        let mut h = Harness::manual("gave-up", Published::Manifest(release(NEXT, BODY, &key())), BODY);
        h.check().await.unwrap_or_else(|e| panic!("{e}"));
        h.until_ready().await;
        assert!(h.handle.apply(None, true, "0.2.0"));
        let _ = h.next_status().await;
        assert!(matches!(h.next().await, Event::Applied { result: Ok(()), .. }));

        assert!(h.handle.installer_failed(reopen));
        let status = h.next_status().await;
        assert_eq!((status.attempts, status.found_at_startup), (1, false));
        assert_eq!(status.update, Some(offered("0.2.0", true)));
        assert_eq!(h.launcher.opened.load(Ordering::SeqCst), opened);
        assert!(!h.dir.join("relaunch-gui").exists());
    }
}
