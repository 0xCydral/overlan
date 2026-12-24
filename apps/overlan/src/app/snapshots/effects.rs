//! The effects, drawn on the GPU without a window.
//!
//! The usual snapshots use the software renderer, which has no effects. The
//! tests here need a GPU and pass without one. Two of them only run when
//! asked for: they write pictures to `target/ui-effects`, and time what the
//! effects cost.
//!
//! ```text
//! cargo test -p overlan effects_pictures -- --ignored
//! cargo test -p overlan effects_cost -- --ignored --nocapture
//! ```

use std::time::Instant;

use iced::advanced::graphics::{Shell, Viewport};
use iced_runtime::user_interface;
use iced_wgpu::wgpu;
use overlan_ui::fx;

use super::*;

/// Time between two frames, as in the app.
const FRAME: Duration = Duration::from_millis(33);

/// The GPU of this PC.
struct Gpu {
    device: wgpu::Device,
    engine: iced_wgpu::Engine,
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl Gpu {
    fn new() -> Option<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..wgpu::InstanceDescriptor::default()
        });
        futures::executor::block_on(async {
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..wgpu::RequestAdapterOptions::default()
                })
                .await
                .ok()?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor::default())
                .await
                .ok()?;
            let engine = iced_wgpu::Engine::new(
                &adapter,
                device.clone(),
                queue,
                FORMAT,
                Some(iced::advanced::graphics::Antialiasing::MSAAx4),
                Shell::headless(),
            );
            Some(Self { device, engine })
        })
    }

    fn renderer(&self) -> iced::Renderer {
        iced::Renderer::Primary(iced_wgpu::Renderer::new(
            self.engine.clone(),
            theme::font::BODY,
            iced::Pixels(16.0),
        ))
    }
}

/// An open view, whose frames come when the test says.
struct Stage<'a> {
    ui: UserInterface<'a, Message, Theme, iced::Renderer>,
    renderer: iced::Renderer,
    cursor: mouse::Cursor,
    now: Instant,
}

impl<'a> Stage<'a> {
    fn new(gpu: &Gpu, app: &'a App, cursor: Option<Point>) -> Self {
        let mut renderer = gpu.renderer();
        let ui = UserInterface::build(app.view(), app.window, Cache::default(), &mut renderer);
        let mut stage = Self {
            ui,
            renderer,
            cursor: mouse::Cursor::Unavailable,
            now: Instant::now(),
        };
        stage.frame();
        if let Some(at) = cursor {
            stage.point(at);
        }
        stage
    }

    fn event(&mut self, event: Event) -> window::RedrawRequest {
        let (state, _) = self.ui.update(
            &[event],
            self.cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        match state {
            user_interface::State::Updated { redraw_request, .. } => redraw_request,
            user_interface::State::Outdated => window::RedrawRequest::NextFrame,
        }
    }

    /// The pointer goes to `at`.
    fn point(&mut self, at: Point) -> window::RedrawRequest {
        self.cursor = mouse::Cursor::Available(at);
        self.event(Event::Mouse(mouse::Event::CursorMoved { position: at }))
    }

    /// The next frame; returns when the view wants another one.
    fn frame(&mut self) -> window::RedrawRequest {
        self.now += FRAME;
        self.event(Event::Window(window::Event::RedrawRequested(self.now)))
    }

    fn run(&mut self, time: Duration) {
        for _ in 0..time.as_millis() / FRAME.as_millis() {
            self.frame();
        }
    }

    fn draw(&mut self) {
        let theme = theme::overlan();
        let text_color = iced::theme::Base::base(&theme).text_color;
        self.ui.draw(
            &mut self.renderer,
            &theme,
            &iced::advanced::renderer::Style { text_color },
            self.cursor,
        );
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn picture(&mut self, size: Size) -> image::RgbaImage {
        let physical = Size::new(size.width as u32, size.height as u32);
        let ground = iced::theme::Base::base(&theme::overlan()).background_color;
        // The renderer reads the covers in the background from the first
        // time they are drawn.
        self.draw();
        let _ = self.renderer.screenshot(physical, 1.0, ground);
        std::thread::sleep(Duration::from_millis(250));
        self.draw();
        let rgba = self.renderer.screenshot(physical, 1.0, ground);
        image::RgbaImage::from_raw(physical.width, physical.height, rgba)
            .expect("the screenshot fills the image")
    }
}

fn at_size(mut app: App, (width, height): (f32, f32)) -> App {
    app.window = Size::new(width, height);
    app
}

/// The scenes with an effect in them.
fn stages() -> Vec<(&'static str, Option<Point>, App)> {
    vec![
        ("members", None, friday(Lang::En)),
        ("pointer", Some(Point::new(1420.0, 270.0)), friday(Lang::En)),
        (
            "hosting",
            None,
            friday_hosting(Lang::En, &["Jean", "Ana", "Bruno"]),
        ),
    ]
}

#[test]
fn only_what_moves_asks_for_frames() {
    load_fonts();
    let Some(gpu) = Gpu::new() else { return };
    let waits = |request| matches!(request, window::RedrawRequest::Wait);
    let app = at_size(friday(Lang::En), SIZES[1]);
    let asks = |app: &App, on: bool, awake: bool| {
        fx::set(on, awake);
        let mut stage = Stage::new(&gpu, app, None);
        stage.run(Duration::from_millis(200));
        !waits(stage.frame())
    };
    assert!(asks(&app, true, true), "someone plays: their face drifts");
    assert!(!asks(&app, false, true), "effects off");
    assert!(!asks(&app, true, false), "the window has no focus");

    let mut quiet = at_size(main_app(Lang::En, 7), SIZES[1]);
    quiet.tab = Tab::Settings;
    assert!(!asks(&quiet, true, true), "nothing moves on this page");

    // The light under the pointer comes, and then rests.
    fx::set(true, true);
    let mut stage = Stage::new(&gpu, &quiet, None);
    let card = Point::new(90.0, 820.0);
    assert!(!waits(stage.point(card)), "over the card of this device");
    stage.run(Duration::from_secs(2));
    assert!(waits(stage.frame()), "a pointer that rests costs nothing");
}

#[test]
fn the_switch_turns_them_off_and_leaves_the_menu_open() {
    let mut app = friday(Lang::En);
    assert!(app.prefs.effects, "on by default");
    let _ = app.update(Message::OpenMenu(iced::Rectangle::default(), MenuTarget::Network));
    let switch = |app: &App| {
        let entries = app.menu_entries(MenuTarget::Network).expect("a menu");
        entries.into_iter().find_map(|entry| match entry {
            overlan_ui::widget::menu::Entry::Item {
                switch: Some(on),
                on_press: Some(message),
                ..
            } => Some((on, message)),
            _ => None,
        })
    };
    let (on, press) = switch(&app).expect("a switch");
    assert!(on);
    let _ = app.update(press);
    assert!(!app.prefs.effects);
    assert!(app.menu.is_some(), "the menu shows the switch in its new place");
    assert!(!switch(&app).expect("a switch").0);
}

#[test]
#[ignore = "writes pictures to look at"]
fn effects_pictures() {
    load_fonts();
    let gpu = Gpu::new().expect("a GPU");
    let dir = out_dir().with_file_name("ui-effects");
    std::fs::create_dir_all(&dir).expect("the folder is created");
    for (name, cursor, app) in stages() {
        let app = at_size(app, SIZES[2]);
        for (state, on, seconds) in [
            ("off", false, 1),
            ("on-2s", true, 2),
            ("on-3s", true, 3),
            ("on-12s", true, 12),
        ] {
            fx::set(on, true);
            let mut stage = Stage::new(&gpu, &app, cursor);
            stage.run(Duration::from_secs(seconds));
            stage
                .picture(app.window)
                .save(dir.join(format!("{name}-{state}.png")))
                .expect("the picture is written");
        }
    }
}

/// The middle one of `times`, in milliseconds.
fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// How many frames a second the view of `app` asks for in a minute when
/// nobody touches it.
fn frames_asked(gpu: &Gpu, app: &App) -> f64 {
    let mut stage = Stage::new(gpu, app, None);
    let start = stage.now;
    let end = start + Duration::from_mins(1);
    let mut frames = 0_u32;
    while let window::RedrawRequest::At(next) =
        stage.event(Event::Window(window::Event::RedrawRequested(stage.now)))
    {
        frames += 1;
        stage.now = next;
        if next >= end {
            break;
        }
    }
    f64::from(frames.saturating_sub(1)) / 60.0
}

/// Draws `frames` frames and returns the middle time of one on the CPU: the
/// widgets, and handing the work to the GPU. The shaders are timed in
/// `overlan-ui`.
fn time_frames(gpu: &Gpu, app: &App, frames: usize) -> f64 {
    let mut stage = Stage::new(gpu, app, Some(Point::new(1420.0, 270.0)));
    stage.run(Duration::from_secs(1));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let physical = Size::new(app.window.width as u32, app.window.height as u32);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: physical.width,
            height: physical.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target = target.create_view(&wgpu::TextureViewDescriptor::default());
    let viewport = Viewport::with_physical_size(physical, 1.0);
    let mut times = Vec::new();
    for index in 0..frames {
        let start = Instant::now();
        stage.frame();
        stage.draw();
        let iced::Renderer::Primary(renderer) = &mut stage.renderer else {
            unreachable!("made with a GPU")
        };
        renderer.present(Some(iced::Color::BLACK), FORMAT, &target, &viewport);
        // The first frames fill caches.
        if index >= 20 {
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU answers");
    }
    median(times)
}

#[test]
#[ignore = "takes time and needs a GPU"]
#[allow(clippy::print_stdout)]
fn effects_cost() {
    load_fonts();
    let gpu = Gpu::new().expect("a GPU");
    println!("scene, size: CPU ms per frame without and with effects");
    for (name, _, app) in stages() {
        let mut app = app;
        let asked = [(false, true), (true, false), (true, true)].map(|(on, awake)| {
            fx::set(on, awake);
            frames_asked(&gpu, &app)
        });
        println!("{name}: frames a second off, without the focus, on: {asked:.1?}");
        for size in [SIZES[2], SIZES[3]] {
            app = at_size(app, size);
            // In turns, so that other work on this PC counts for both.
            let mut runs = [Vec::new(), Vec::new()];
            for _ in 0..5 {
                for (run, on) in runs.iter_mut().zip([false, true]) {
                    fx::set(on, true);
                    run.push(time_frames(&gpu, &app, 80));
                }
            }
            let [off, on] = runs.map(median);
            println!("{name}, {}x{}: {off:.3} {on:.3}", size.0, size.1);
        }
    }
}
