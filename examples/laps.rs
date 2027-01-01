//! Does what people do, over and over, to see whether memory keeps growing: opens chats,
//! scrolls back, looks at photos and stickers, searches, opens the settings and calls. Then
//! documents, videos, sounds, status updates, files to send and the pages around a chat.
//! `cargo run --release --example laps -- [laps]`. `bench/laps.ps1` measures it.
//! Videos and sounds are only played if `WALRUST_DEMO_FILM` names a file for them.
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::time::Duration;
use walrust::backend::demo::DemoBackend;
use walrust::ui_bridge::{self, ui::Bridge};

/// The step at which the chats are done, and the one at which everything is closed.
const CHATS: i32 = 48;
const CLOSE: i32 = CHATS + 24;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let laps: u32 = std::env::args().nth(1).map_or(Ok(30), |s| s.parse())?;
    let app = ui_bridge::start(Box::new(DemoBackend::new(700)?), false)?;
    let rest = app.rest_for_test();
    let weak = app.window.as_weak();
    let (mut lap, mut step) = (0, 0);
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(90), move || {
        let w = weak.unwrap();
        let b = w.global::<Bridge>();
        if b.get_chats().row_count() == 0 {
            return;
        }
        let row = |media: i32| b.get_rows().iter().position(|r| r.media == media);
        let chat = step / 6;
        match step % 6 {
            _ if step >= CLOSE => {
                // Everything that is only kept for a while is given back, as after a minute
                // without the window. What is left then must not grow.
                match step - CLOSE {
                    0 => b.invoke_close_chat(),
                    2 => rest(),
                    3 => println!("lap {lap}"),
                    // Time to be measured.
                    12 => {
                        (lap, step) = (lap + 1, 0);
                        if lap > laps {
                            slint::quit_event_loop().expect("the loop runs");
                        }
                        return;
                    }
                    _ => {}
                }
            }
            _ if step >= CHATS => match step - CHATS {
                0 => b.invoke_open_chat("demo-1".into()),
                1 => b.invoke_open_info(),
                2 => {
                    b.invoke_close_info();
                    b.invoke_open_media(row(2).expect("a document") as i32);
                }
                5 => {
                    b.invoke_close_paper();
                    b.invoke_open_media(row(3).expect("a video") as i32);
                }
                9 => {
                    b.invoke_close_film();
                    b.invoke_play(row(4).expect("a voice message") as i32);
                }
                11 => {
                    let lists = [b.get_stories_new(), b.get_stories_seen()];
                    let first = lists.iter().find_map(|l| l.row_data(0));
                    b.invoke_open_story(first.expect("an update").id);
                }
                13 => b.invoke_story_step(1),
                15 => {
                    b.invoke_close_story();
                    ui_bridge::attach_for_test(&w, vec!["assets/logo.png".into()]);
                }
                18 => {
                    b.invoke_detach(-1);
                    b.invoke_peek("demo-3".into());
                }
                20 => {
                    b.invoke_close_peek();
                    b.invoke_open_start();
                }
                22 => b.invoke_close_start(),
                _ => {}
            },
            0 => b.invoke_open_chat(slint::format!("demo-{chat}")),
            1 => w.invoke_scroll_to_top(0),
            2 => {
                if let Some(photo) = row(1) {
                    b.invoke_open_media(photo as i32);
                }
                b.invoke_open_find();
                b.invoke_find("a".into());
            }
            3 => {
                if b.get_viewing() {
                    b.invoke_close_viewer();
                }
                b.invoke_close_find();
                b.set_sticker_tab(true);
                b.set_emoji_open(true);
            }
            4 => {
                b.set_emoji_open(false);
                if let Some(sticker) = row(5) {
                    b.set_sticker_shown(b.get_rows().row_data(sticker).expect("a row"));
                    b.set_sticker_open(true);
                }
                b.invoke_open_settings();
            }
            _ => {
                b.set_sticker_open(false);
                b.invoke_close_settings();
                match b.get_calling() {
                    true => b.invoke_end_call(),
                    false => b.invoke_start_call(b.get_current_id(), true),
                }
            }
        }
        step += 1;
    });
    app.run(false)?;
    Ok(())
}
