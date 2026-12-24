//! What the effects do when they are off, and when the GPU refuses them.
#![allow(clippy::expect_used)]

use iced::Pixels;
use iced::advanced::renderer::Headless;

use super::*;

fn renderer(backend: &str) -> Option<iced::Renderer> {
    futures::executor::block_on(<iced::Renderer as Headless>::new(
        crate::theme::font::BODY,
        Pixels(16.0),
        Some(backend),
    ))
}

#[test]
fn nothing_is_drawn_until_wanted_nor_without_a_gpu() {
    let software = renderer("tiny-skia").expect("the software renderer is always available");
    assert!(!shown(&software));
    set(true, true);
    assert!(!shown(&software), "the software renderer draws no shaders");
    if let Some(gpu) = renderer("wgpu") {
        assert!(shown(&gpu) && moving(&gpu));
        set(true, false);
        assert!(shown(&gpu) && !moving(&gpu), "still without the focus");
        set(false, true);
        assert!(!shown(&gpu));
        set(true, true);
        health().fail("a test");
        assert!(!shown(&gpu), "a failure turns them off");
    }
}

#[test]
fn a_clock_never_jumps_after_a_pause() {
    let start = Instant::now();
    let mut beat = Beat::default();
    assert!(beat.step(start).abs() < f32::EPSILON);
    assert!((beat.step(start + FRAME) - 0.033).abs() < 1e-4);
    let late = beat.step(start + Duration::from_mins(1));
    assert!((late - LONGEST_STEP).abs() < f32::EPSILON);
}

#[test]
fn the_ambient_light_turns_and_then_asks_for_nothing() {
    let mut now = Instant::now();
    let mut ambient = Ambient::default();
    assert!(ambient.turn(Color::WHITE, now).is_none(), "at rest");
    let red = Color::from_rgb(1.0, 0.4, 0.4);
    let mut frames = 0;
    while let Some(next) = ambient.turn(red, now) {
        now = next;
        frames += 1;
        assert!(frames < 1000, "it arrives");
    }
    assert_eq!(ambient.color, Some(red));
    assert!((60..400).contains(&frames), "slowly: {frames} frames");
}

#[test]
fn the_light_under_the_pointer_comes_goes_and_rests() {
    let bounds = Rectangle::new(Point::new(10.0, 10.0), iced::Size::new(100.0, 50.0));
    let over = mouse::Cursor::Available(Point::new(30.0, 30.0));
    let mut edge = Edge::default();
    let mut now = Instant::now();
    let mut run = |edge: &mut Edge, cursor| {
        for _ in 0..200 {
            let event = Event::Window(window::Event::RedrawRequested(now));
            match edge.follow(&event, cursor, bounds, Some(bounds)) {
                Some(next) => now = next,
                None => return,
            }
        }
        panic!("it never rests");
    };
    run(&mut edge, over);
    assert!((edge.strength - 1.0).abs() < f32::EPSILON);
    assert_eq!(edge.at, Point::new(20.0, 20.0));
    run(&mut edge, mouse::Cursor::Unavailable);
    assert!(edge.strength.abs() < f32::EPSILON);
    let moved = Event::Mouse(mouse::Event::CursorMoved {
        position: Point::ORIGIN,
    });
    assert!(
        edge.follow(&moved, mouse::Cursor::Unavailable, bounds, Some(bounds))
            .is_none(),
        "a pointer elsewhere costs nothing"
    );
}
