//! Hides and shows the demo's window like the tray does, and opens the attach menu:
//! `cargo run --example desktop -- <folder>`. Fails if one of them does not work.
use slint::winit_030::WinitWindowAccessor;
use slint::{
    ComponentHandle, LogicalPosition, Timer, platform::PointerEventButton, platform::WindowEvent,
};
use std::time::Duration;
use walrust::{backend::demo::DemoBackend, ui_bridge, ui_bridge::ui::*};

fn save(w: &AppWindow, path: String) {
    let b = w.window().take_snapshot().expect("snapshot");
    let mut ppm = format!("P6 {} {} 255\n", b.width(), b.height()).into_bytes();
    ppm.extend(b.as_slice().iter().flat_map(|p| [p.r, p.g, p.b]));
    std::fs::write(path, ppm).expect("write screenshot");
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).ok_or("usage: desktop <folder>")?;
    let app = ui_bridge::start(Box::new(DemoBackend::new(50)?), true)?;
    // Printed instead of opening a file dialog.
    let bridge = app.window.global::<Bridge>();
    bridge.on_attach(|photos| println!("attach, photos: {photos}"));
    let (weak, show) = (app.window.as_weak(), app.shower());
    let timer = Timer::default();
    let mut step = 0;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(1200),
        move || {
            let w = weak.unwrap();
            step += 1;
            match step {
                1 => {
                    assert!(w.window().is_visible());
                    w.global::<Bridge>().invoke_open_chat("demo-0".into());
                    w.window().dispatch_event(WindowEvent::CloseRequested);
                }
                2 => {
                    assert!(!w.window().is_visible(), "closing hides the window");
                    show(String::new());
                }
                3 => {
                    assert!(w.window().is_visible(), "shown again");
                    println!(
                        "focused after showing: {:?}",
                        w.window().with_winit_window(|w| w.has_focus())
                    );
                    let height = w
                        .window()
                        .size()
                        .to_logical(w.window().scale_factor())
                        .height;
                    let (position, button) = (
                        LogicalPosition::new(369., height - 30.),
                        PointerEventButton::Left,
                    );
                    for e in [
                        WindowEvent::PointerMoved { position },
                        WindowEvent::PointerPressed { position, button },
                        WindowEvent::PointerReleased { position, button },
                    ] {
                        w.window().dispatch_event(e);
                    }
                }
                4 => save(&w, format!("{dir}/20-attach-menu.ppm")),
                // Time to pick something from the menu by hand or script.
                5..=6 => {}
                _ => slint::quit_event_loop().expect("event loop is running"),
            }
        },
    );
    app.run(false)?;
    Ok(())
}
