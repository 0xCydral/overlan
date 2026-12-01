//! The window and the frame loop.
//!
//! Frames run on a fixed clock at the core's rate (stretched a little while
//! this game is ahead of the other player's), independent of the display's
//! refresh rate. The picture is redrawn after every frame that produced one.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Icon, Window, WindowId};

use crate::audio::Audio;
use crate::gl::GlPresenter;
use crate::input::Input;
use crate::libretro::hw;
use crate::libretro::{Core, SystemAvInfo, host};
use crate::save;
use crate::session::{Session, Status};
use crate::video::Presenter;

/// How the picture reaches the window.
#[derive(Debug)]
enum Screen {
    /// Software pictures, scaled on the CPU.
    Soft(Presenter),
    /// The core draws with OpenGL.
    Gl(Box<GlPresenter>),
}

/// The Overlan icon, 64 px straight RGBA.
const ICON: &[u8] = include_bytes!("../../../assets/icon/overlan-64.rgba");
/// Falling this many frames behind (a stall, a dragged window) resets the
/// clock instead of fast-forwarding to catch up.
const MAX_BEHIND: u32 = 5;
/// Initial window scale of the game's native resolution.
const INITIAL_SCALE: f64 = 3.0;
/// The first window fits common screens (logical pixels).
const MAX_INITIAL_WIDTH: f64 = 1280.0;
const MAX_INITIAL_HEIGHT: f64 = 900.0;

/// The running player. Fields drop in order: the session (which may still
/// talk to the core) goes before the core.
pub(crate) struct App {
    session: Session,
    /// The emulator; a viewer of a shared screen has none.
    core: Option<Core>,
    /// Timing and picture shape: the core's, or the shared screen's.
    av: SystemAvInfo,
    input: Input,
    audio: Audio,
    game: String,
    save: Option<PathBuf>,
    /// Drops before the window: an OpenGL context needs its window.
    screen: Option<Screen>,
    window: Option<Arc<Window>>,
    frame_time: Duration,
    next_frame: Instant,
    title: String,
    error: Option<anyhow::Error>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("game", &self.game)
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl App {
    pub(crate) fn new(
        session: Session,
        mut core: Option<Core>,
        av: SystemAvInfo,
        game: String,
        save: Option<PathBuf>,
    ) -> Self {
        if let Some(path) = &save
            && let Some(core) = &mut core
            && let Err(error) = save::load(core, path)
        {
            tracing::warn!(%error, "playing without the save");
        }
        let fps = av.timing.fps;
        let audio = Audio::new(av.timing.sample_rate, fps);
        Self {
            session,
            core,
            av,
            input: Input::new(),
            audio,
            game,
            save,
            screen: None,
            window: None,
            frame_time: frame_time(fps),
            next_frame: Instant::now(),
            title: String::new(),
            error: None,
        }
    }

    /// The error that ended the session early, if any.
    pub(crate) fn into_error(mut self) -> Option<anyhow::Error> {
        self.finish();
        self.error.take()
    }

    fn finish(&mut self) {
        if matches!(self.screen, Some(Screen::Gl(_))) {
            hw::context_destroy();
        }
        if let Some(path) = self.save.take()
            && let Some(core) = &mut self.core
            && let Err(error) = save::store(core, &path)
        {
            tracing::error!(%error, "the save could not be written");
        }
    }

    fn open_window(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let geometry = self.av.geometry;
        let (width, height) = (
            f64::from(geometry.base_width.max(160)),
            f64::from(geometry.base_height.max(144)),
        );
        let scale = INITIAL_SCALE
            .min(MAX_INITIAL_WIDTH / width)
            .min(MAX_INITIAL_HEIGHT / height)
            .max(1.0);
        let attributes = Window::default_attributes()
            .with_title(title(&self.game, &self.session.status()))
            .with_inner_size(LogicalSize::new(width * scale, height * scale))
            .with_min_inner_size(LogicalSize::new(width, height))
            .with_window_icon(Icon::from_rgba(ICON.to_vec(), 64, 64).ok());
        if let Some(request) = hw::request() {
            let max = (
                geometry.max_width.max(geometry.base_width),
                geometry.max_height.max(geometry.base_height),
            );
            let (window, presenter) = GlPresenter::open(event_loop, attributes, &request, max)?;
            presenter.hand_over();
            self.screen = Some(Screen::Gl(Box::new(presenter)));
            self.window = Some(window);
            // The context exists: the core may set up its graphics now.
            hw::context_reset();
        } else {
            let window = Arc::new(event_loop.create_window(attributes)?);
            self.screen = Some(Screen::Soft(Presenter::new(&window)?));
            self.window = Some(window);
        }
        self.next_frame = Instant::now();
        Ok(())
    }

    /// Runs every frame that is due.
    fn tick(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut ran = false;
        let mut frames = 0;
        while now >= self.next_frame && frames < MAX_BEHIND {
            let buttons = self.input.poll();
            if let Err(error) = self.session.step(self.core.as_mut(), buttons) {
                tracing::error!(%error, "the session stopped");
                self.error = Some(error);
                event_loop.exit();
                return;
            }
            self.after_frame();
            if let Err(error) = self.share_frame() {
                tracing::warn!(%error, "sharing the picture failed");
            }
            self.next_frame += self.frame_time.mul_f64(self.session.pace());
            frames += 1;
            ran = true;
        }
        if now >= self.next_frame {
            self.next_frame = now + self.frame_time; // too far behind: resync
        }
        if host::with(|h| h.shutdown) {
            event_loop.exit();
            return;
        }
        if let Some(window) = &self.window {
            if ran && host::with(|h| h.frame_ready) {
                window.request_redraw();
            }
            let title = title(&self.game, &self.session.status());
            if title != self.title {
                window.set_title(&title);
                self.title = title;
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }

    /// Picks up what the core produced during a frame.
    fn after_frame(&mut self) {
        let (audio, av_info, geometry) =
            host::with(|h| (std::mem::take(&mut h.audio), h.av_info.take(), h.geometry.take()));
        if let Some(info) = av_info {
            tracing::debug!(?info, "the core changed its timing or picture");
            self.av = info;
            if let Some(core) = &mut self.core {
                core.av = info;
            }
            self.frame_time = frame_time(info.timing.fps);
            self.audio.set_input_rate(info.timing.sample_rate);
        }
        if let Some(geometry) = geometry {
            self.av.geometry = geometry;
            if let Some(core) = &mut self.core {
                core.av.geometry = geometry;
            }
        }
        self.audio.push(&audio);
    }

    /// Sends the frame to the viewers when sharing; an OpenGL picture is
    /// read back from the graphics card first.
    fn share_frame(&mut self) -> Result<()> {
        if !self.session.shares() {
            return Ok(());
        }
        if let Some(Screen::Gl(presenter)) = &mut self.screen {
            host::with(|h| presenter.read_back(&mut h.frame));
        }
        self.session.send_shared(self.core.as_ref())
    }

    fn redraw(&mut self) {
        let (Some(window), Some(screen)) = (&self.window, &mut self.screen) else {
            return;
        };
        let geometry = self.av.geometry;
        let result = host::with(|h| {
            h.frame_ready = false;
            let aspect = if geometry.aspect_ratio > 0.0 {
                geometry.aspect_ratio
            } else {
                #[allow(clippy::cast_precision_loss)] // picture sizes are small
                let ratio = h.frame.width as f32 / h.frame.height.max(1) as f32;
                ratio
            };
            match screen {
                Screen::Soft(presenter) => presenter.draw(window, &h.frame, aspect),
                Screen::Gl(presenter) => presenter.present(window, &h.frame, aspect),
            }
        });
        if let Err(error) = result {
            tracing::warn!(%error, "drawing failed");
        }
    }

    fn key(&mut self, event: &KeyEvent) {
        let PhysicalKey::Code(code) = event.physical_key else {
            return;
        };
        let pressed = event.state == ElementState::Pressed;
        if code == KeyCode::F11 && pressed && !event.repeat {
            if let Some(window) = &self.window {
                let fullscreen = window
                    .fullscreen()
                    .is_none()
                    .then_some(Fullscreen::Borderless(None));
                window.set_fullscreen(fullscreen);
            }
            return;
        }
        self.input.key(code, pressed);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(error) = self.open_window(event_loop)
        {
            tracing::error!(%error, "cannot open the window");
            self.error = Some(error);
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::Resized(size) => {
                if let Some(Screen::Gl(presenter)) = &self.screen {
                    presenter.resize(size.width, size.height);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Focused(false) => self.input.release_keys(),
            WindowEvent::KeyboardInput { event, .. } => self.key(&event),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            self.tick(event_loop);
        }
    }
}

fn frame_time(fps: f64) -> Duration {
    let fps = if fps.is_finite() && fps >= 1.0 { fps } else { 60.0 };
    Duration::from_secs_f64(1.0 / fps)
}

/// The window title: the game and how the session is going.
fn title(game: &str, status: &Status) -> String {
    match status {
        Status::Solo => format!("{game} · Overlan Play"),
        Status::Connecting { peer, done, total } if *total > 0 => {
            format!("Conectando con {}… ({done}/{total}) · {game}", peer.ip())
        }
        Status::Connecting { peer, .. } => format!("Conectando con {}… · {game}", peer.ip()),
        Status::Waiting => format!("Esperando a tu amigo · {game}"),
        Status::Playing { ping_ms: Some(ms) } => format!("{game} · Jugando juntos · {ms} ms"),
        Status::Playing { ping_ms: None } => format!("{game} · Jugando juntos"),
        Status::Sharing { viewers: 1 } => format!("{game} · Compartiendo con 1 amigo"),
        Status::Sharing { viewers } => format!("{game} · Compartiendo con {viewers} amigos"),
        Status::Watching => format!("{game} · Pantalla compartida"),
        Status::Unstable => format!("{game} · Conexión inestable…"),
        Status::Left => format!("{game} · Tu amigo salió de la partida"),
        Status::Desynced => format!("{game} · Las partidas dejaron de coincidir: vuelvan a empezar"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_says_what_is_happening() {
        let peer = "10.88.0.7:7310".parse().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(title("Mario", &Status::Solo), "Mario · Overlan Play");
        assert_eq!(
            title(
                "Mario",
                &Status::Connecting {
                    peer,
                    done: 2,
                    total: 5
                }
            ),
            "Conectando con 10.88.0.7… (2/5) · Mario"
        );
        assert_eq!(
            title("Mario", &Status::Playing { ping_ms: Some(46) }),
            "Mario · Jugando juntos · 46 ms"
        );
    }

    #[test]
    fn a_broken_frame_rate_falls_back_to_sixty() {
        assert_eq!(frame_time(0.0), Duration::from_secs_f64(1.0 / 60.0));
        assert_eq!(frame_time(f64::NAN), Duration::from_secs_f64(1.0 / 60.0));
    }
}
