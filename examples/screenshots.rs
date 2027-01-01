//! Drives the demo UI and saves screenshots: `cargo run --example screenshots -- <folder>`.
use slint::{
    ComponentHandle, LogicalPosition, LogicalSize, Model, Timer, TimerMode,
    language::ColorScheme,
    platform::{PointerEventButton, WindowEvent},
};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use walrust::backend::demo::{DemoBackend, portrait};
use walrust::faces::Faces;
use walrust::model::{Call, Caller, HistoryPart, Presence, Release, Stage, UiUpdate, Update};
use walrust::{ui_bridge, ui_bridge::ui::*};

fn save(w: &AppWindow, path: PathBuf) {
    save_picture(&w.window().take_snapshot().expect("snapshot"), path);
}

fn save_picture(b: &ui_bridge::Shot, path: PathBuf) {
    let mut ppm = format!("P6 {} {} 255\n", b.width(), b.height()).into_bytes();
    ppm.extend(b.as_slice().iter().flat_map(|p| [p.r, p.g, p.b]));
    std::fs::write(path, ppm).expect("write screenshot");
}

fn last(b: &Bridge) -> String {
    let row = b.get_rows().iter().last().expect("rows");
    row.spoken.into()
}

fn type_text(w: &AppWindow, text: &str) {
    for c in text.chars() {
        let text: slint::SharedString = c.into();
        let press = WindowEvent::KeyPressed { text: text.clone() };
        w.window().dispatch_event(press);
        w.window().dispatch_event(WindowEvent::KeyReleased { text });
    }
}

fn click(w: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        w.window().dispatch_event(event);
    }
}

/// Like a person: the pointer moves there, and the window tells where it was let go.
fn right_click(w: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Right;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        w.window().dispatch_event(event);
    }
    ui_bridge::right_click(&w.global::<Bridge>(), position);
}

const NAMES: [&str; 31] = [
    "Rani",
    "Bagas",
    "Dina",
    "Yoga",
    "Ayu",
    "Bima",
    "Citra",
    "Dewi",
    "Eko",
    "Fajar",
    "Gita",
    "Hendra",
    "Indah",
    "Joko",
    "Kartika",
    "Lukman",
    "Maya",
    "Nanda",
    "Oki",
    "Putri",
    "Raka",
    "Sinta",
    "Tono",
    "Umar",
    "Vina",
    "Wahyu",
    "Yanti",
    "Zaki",
    "Bu Ratna Wulandari",
    "Pak Darto",
    "Mbak Lestari",
];
const WALLS: [[u8; 3]; 5] = [
    [196, 160, 120],
    [120, 168, 150],
    [150, 140, 190],
    [196, 130, 130],
    [130, 160, 196],
];

/// A call with so many others. Some have no camera, and the last two are not there.
fn crowd(count: usize, video: bool) -> Call {
    let presence = |i: usize| match i {
        _ if count > 3 && i + 1 == count => Presence::Away,
        _ if count > 3 && i + 2 == count => Presence::Ringing,
        _ => Presence::Here,
    };
    let one = |i: usize| Caller {
        id: format!("{i}@lid"),
        person: format!("{i}@lid"),
        name: NAMES[i].into(),
        presence: presence(i),
        muted: i % 4 == 3,
        hand: i == 2,
        sees: video && i % 5 != 3 && matches!(presence(i), Presence::Here),
        reaction: if i == 0 { "👍".into() } else { String::new() },
        volume: 100,
        ..Caller::default()
    };
    Call {
        chat: "demo-0".into(),
        name: "Keluarga".into(),
        stage: Stage::Active,
        group: true,
        apart: true,
        video,
        camera: video,
        people: (0..count).map(one).collect(),
        ..Call::default()
    }
}

/// Everybody who is looked at gets a picture.
fn film(faces: &Faces) {
    for i in 0..NAMES.len() {
        if let Some(place) = faces.crowd.place(&format!("{i}@lid")) {
            place.put(portrait((640, 480), WALLS[i % WALLS.len()]));
        }
    }
    faces.mine.put(portrait((480, 360), [110, 150, 190]));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A failed step ends the run at once instead of leaving the window open.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        std::process::exit(101);
    }));
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: screenshots <folder>")?,
    );
    // Two accounts, one of them without a photo. The demo itself has none.
    let accounts = walrust::accounts::start(dir.join("accounts"));
    for (folder, name, number) in [
        (accounts.clone(), "Kamu", "+62 812-0000-0000"),
        (accounts.join("account-1"), "Toko Kue", "+62 813-0000-0000"),
    ] {
        std::fs::create_dir_all(&folder)?;
        walrust::accounts::remember(&folder, |card| {
            (card.name, card.number) = (name.into(), number.into());
        });
    }
    let app = ui_bridge::start(Box::new(DemoBackend::new(700)?), false)?;
    let make_sticker = app.sticker_for_test();
    let rest = app.rest_for_test();
    let lost_escape = app.escape_for_test();
    let mini = app.mini_for_test();
    let tell = app.tell_for_test();
    let rings = move |call: &str| {
        tell(UiUpdate::Ringing {
            can_answer: true,
            video: false,
            call: call.into(),
            chat: format!("demo-{call}"),
            name: call.into(),
            what: "Menelepon".into(),
        });
    };
    let tell = app.tell_for_test();
    let window = &app.window;
    window.window().set_size(LogicalSize::new(1080., 720.));
    window
        .global::<Palette>()
        .set_color_scheme(ColorScheme::Light);
    let weak = window.as_weak();
    // Another first step, and the one to stop before: parts can run side by side.
    let number = |at| std::env::args().nth(at).map(|s| s.parse().expect("a step"));
    let mut step: i32 = number(2).map_or(0, |s: i32| s - 1);
    let end: Option<i32> = number(3);
    let mut midway = step > 0;
    let mut rows = 0;
    let mut patience = 20;
    let faces = Faces::default();
    let mut next = Instant::now();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let w = weak.unwrap();
        let b = w.global::<Bridge>();
        // Counted from the end of the last step: a slow PC must not shorten the time
        // the app has to answer.
        if Instant::now() < next {
            return;
        }
        if (midway || step == 0) && b.get_chats().row_count() == 0 {
            return;
        }
        if std::mem::take(&mut midway) {
            // What step 1 does, after the app has loaded its own settings.
            let mut new = b.get_settings();
            new.shown_in = 1;
            // Allowed on the way there.
            new.microphone = true;
            b.invoke_change_settings(new);
            b.invoke_open_chat("demo-0".into());
            next = Instant::now() + Duration::from_millis(1500);
            return;
        }
        step += 1;
        if Some(step) == end {
            println!("stopped before step {step}");
            std::process::exit(0);
        }
        let began = Instant::now();
        match step {
            1 => {
                // Not the language of this PC: the texts are compared below.
                let mut new = b.get_settings();
                new.shown_in = 1;
                b.invoke_change_settings(new);
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                save(&w, dir.join("0-empty.ppm"));
                b.invoke_open_chat("demo-0".into());
            }
            2 => {
                save(&w, dir.join("1-light.ppm"));
                b.invoke_send(
                    "Oke, aku bawa *kabel* sama _spidol_ ya\nSampai ketemu besok!".into(),
                );
                w.global::<Palette>().set_color_scheme(ColorScheme::Dark);
            }
            3 => {
                save(&w, dir.join("2-dark.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                b.invoke_query_changed("stasiun".into());
            }
            4 => b.invoke_open_result(3),
            5 => {
                save(&w, dir.join("3-search.ppm"));
                // The jump must end at the message found, not at the newest one.
                assert!(!w.get_at_bottom());
                assert_eq!(b.get_rows().iter().filter(|r| r.focused).count(), 1);
                // Older messages load above; the view must not move.
                b.invoke_near_top();
            }
            6 => {
                save(&w, dir.join("4-after-older.ppm"));
                rows = b.get_rows().row_count();
                let position = LogicalPosition::new(700., 400.);
                for _ in 0..40 {
                    w.window().dispatch_event(WindowEvent::PointerScrolled {
                        position,
                        delta_x: 0.,
                        delta_y: 400.,
                    });
                }
            }
            7 => {
                let now = b.get_rows().row_count();
                // They come from the database in their own time.
                if now == rows && patience > 0 {
                    patience -= 1;
                    step -= 1;
                    w.window().dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(700., 400.),
                        delta_x: 0.,
                        delta_y: 400.,
                    });
                    next = Instant::now() + Duration::from_millis(500);
                    return;
                }
                assert!(
                    now > rows,
                    "scrolling up should load older messages: {rows} -> {now}"
                );
                println!("wheel scroll loaded older messages: {rows} -> {now} rows");
                b.invoke_query_changed("".into());
                b.invoke_edit_last();
                w.window().set_size(LogicalSize::new(480., 720.));
            }
            8 => {
                save(&w, dir.join("5-narrow.ppm"));
                b.invoke_cancel_mode();
                w.window().set_size(LogicalSize::new(1080., 720.));
                for i in 0..5 {
                    b.invoke_send(format!("cepat {i}").into());
                }
            }
            9 => {
                assert!(w.get_at_bottom(), "own messages must be in view");
                assert!(last(&b).contains("cepat 4"));
                // Real key presses from here on.
                w.invoke_focus_composer();
                type_text(&w, "Hai @");
            }
            10 => {
                let people = b.get_mentions().iter().filter(|m| m.id != "all").count();
                assert_eq!(people, 4, "offered without another key");
                assert!(b.get_typing());
                assert!(
                    w.get_at_bottom(),
                    "the mention list must not hide new messages"
                );
                save(&w, dir.join("8-mention.ppm"));
                type_text(&w, "d");
                let offered: Vec<_> = b.get_mentions().iter().map(|p| p.name).collect();
                assert_eq!(offered, ["Dina"]);
                type_text(&w, "\n");
                assert_eq!(b.get_mentions().row_count(), 0);
                type_text(&w, "siap?\n");
            }
            11 => {
                assert!(last(&b).contains("Hai @Dina siap?"), "{}", last(&b));
                assert!(w.get_at_bottom());
                b.invoke_forward(b.get_rows().row_count() as i32 - 1);
            }
            12 => {
                // Rows of the dialog, then its button.
                for y in [264., 318.] {
                    click(&w, 496., y);
                }
                assert_eq!(b.get_forward_picked(), 2, "clicks pick chats");
                save(&w, dir.join("9-forward.ppm"));
            }
            13 => {
                click(&w, 660., 606.);
                assert!(!b.get_forwarding(), "the button forwards");
            }
            14 => {
                // Below the pinned one. A community only folds its groups in and out.
                let chats = b.get_chats();
                let second = chats.iter().filter(|c| !c.roof).nth(1).unwrap();
                b.invoke_open_chat(second.id);
            }
            15 => {
                assert!(last(&b).contains("Hai @Dina siap?"));
                assert!(b.get_rows().iter().last().unwrap().forwarded);
                save(&w, dir.join("11-label.ppm"));
                b.invoke_open_chat("demo-2".into());
                step = 49;
            }
            16 => {
                b.invoke_ask_revoke(b.get_rows().row_count() as i32 - 1);
                b.invoke_revoke();
                b.invoke_open_chat("demo-0".into());
                save(&w, dir.join("10-forwarded.ppm"));
                b.invoke_log_out();
                w.window().set_size(LogicalSize::new(480., 720.));
            }
            17 => {
                save(&w, dir.join("6-login-narrow.ppm"));
                w.window().set_size(LogicalSize::new(1080., 720.));
            }
            18 => save(&w, dir.join("7-login.ppm")),
            // The rest is reached before logging out.
            50 => {
                let photo = b.get_rows().iter().position(|r| r.media == 1).unwrap();
                b.invoke_open_media(photo as i32);
            }
            51 => {
                assert!(b.get_viewing());
                assert_eq!(b.get_viewer_image().size().width, w.window().size().width);
                b.invoke_viewer_do("star".into());
                save(&w, dir.join("12-viewer.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_viewing(), "Escape closes the viewer");
                // The profile photo in the header.
                click(&w, 485., 30.);
                assert!(b.get_viewing() && !b.get_viewer_can_save());
                step = 59;
            }
            60 => {
                save(&w, dir.join("15-avatar.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_viewing());
                assert_eq!(b.get_current_id(), "demo-2", "only the photo closes");
                // A mark next to the words, then Escape leaves the chat.
                type_text(&w, "satu dua");
                b.invoke_insert("satu dua".into(), 4, "😀".into());
                type_text(&w, "!\n");
            }
            61 => {
                assert!(last(&b).contains("satu😀! dua"), "{}", last(&b));
                type_text(&w, "\u{1b}");
                assert_eq!(b.get_current_id(), "", "Escape closes the chat");
                type_text(&w, "x\n");
                assert_eq!(b.get_error(), "", "keys go nowhere now");
                b.invoke_open_settings();
            }
            62 => {
                save(&w, dir.join("16-settings.ppm"));
                let mut new = b.get_settings();
                new.theme = 2;
                new.enter_sends = false;
                b.invoke_change_settings(new);
            }
            63 => {
                save(&w, dir.join("17-settings-dark.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_settings_open());
                let mut new = b.get_settings();
                new.theme = 1;
                b.invoke_change_settings(new.clone());
                // Enter only starts a new line now.
                b.invoke_open_chat("demo-0".into());
                let before = b.get_rows().row_count();
                type_text(&w, "\n");
                assert_eq!(b.get_rows().row_count(), before);
                new.enter_sends = true;
                b.invoke_change_settings(new);
                w.invoke_set_composer("".into());
                b.invoke_draft_changed("".into(), 0);
                step = 69;
            }
            70 => {
                b.invoke_open_chat("demo-1".into());
                walrust::ui_bridge::attach_for_test(&w, vec!["assets/logo.png".into()]);
            }
            71 => {
                assert_eq!(b.get_attachments().row_count(), 1);
                save(&w, dir.join("13-attach.ppm"));
                // Going elsewhere would throw the file away, so that is asked first.
                for leave in [0, 1, 2] {
                    match leave {
                        0 => b.invoke_open_chat("demo-2".into()),
                        1 => b.invoke_close_chat(),
                        _ => b.invoke_set_filter(6),
                    }
                    assert_eq!(b.get_doubt(), Doubt::Files);
                    assert_eq!((b.get_current_id().as_str(), b.get_filter()), ("demo-1", 0));
                    b.set_doubt(Doubt::None);
                    b.invoke_stay();
                    assert_eq!(b.get_attachments().row_count(), 1);
                }
                // Once it is clear, it goes on to where it was to go.
                b.invoke_open_chat("demo-2".into());
                b.set_doubt(Doubt::None);
                b.invoke_detach(-1);
                assert_eq!(b.get_current_id(), "demo-2");
                assert_eq!(b.get_attachments().row_count(), 0);
                b.invoke_open_chat("demo-1".into());
                walrust::ui_bridge::attach_for_test(&w, vec!["assets/logo.png".into()]);
                w.invoke_focus_composer();
                type_text(&w, "logo baru\n");
            }
            72 => {
                let row = b.get_rows().iter().last().unwrap();
                assert!(row.media == 1 && row.mine && row.spoken.contains("logo baru"));
                assert_eq!(b.get_attachments().row_count(), 0);
                assert!(w.get_at_bottom());
                save(&w, dir.join("14-sent-photo.ppm"));
                let song = dir.join("lagu.mp3");
                std::fs::write(&song, [0xff, 0xfb, 0x90, 0x64]).unwrap();
                walrust::ui_bridge::attach_for_test(&w, vec![song]);
                w.invoke_focus_composer();
                type_text(&w, "dengar ini\n");
            }
            73 => {
                // A sound has no room for words, so they go before it.
                let rows: Vec<_> = b.get_rows().iter().collect();
                let [.., words, song] = &rows[..] else {
                    panic!("nothing was sent");
                };
                assert!(words.media == 0 && words.mine && words.spoken.contains("dengar ini"));
                assert!(song.media == 4 && song.mine, "{}", song.media);
                assert_eq!(b.get_attachments().row_count(), 0);
                b.invoke_open_chat("demo-2".into());
                step = 79;
            }
            80 => {
                let video = b.get_rows().iter().position(|r| r.media == 3).unwrap();
                w.invoke_scroll_to_top(video as i32);
            }
            81 => {
                save(&w, dir.join("18-media.ppm"));
                let voice = b.get_rows().iter().position(|r| r.media == 4).unwrap();
                b.invoke_star(voice as i32);
                b.invoke_chat_action("demo-1".into(), "unread".into());
                b.invoke_open_info();
            }
            82 => {
                assert_eq!(b.get_info_members().row_count(), 10);
                save(&w, dir.join("19-info.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_info_open() && b.get_current_id() == "demo-2");
                b.invoke_set_filter(4);
            }
            83 => {
                // One star and three from before, and the photo of step 51 if that ran.
                assert!((4..=5).contains(&b.get_results().row_count()));
                save(&w, dir.join("20-starred.ppm"));
                b.invoke_set_filter(3);
                assert_eq!(b.get_chats().row_count(), 1, "one archived chat");
                b.invoke_set_filter(1);
                assert!(b.get_chats().iter().any(|c| c.marked && c.id == "demo-1"));
                b.invoke_set_filter(0);
                b.invoke_open_start();
            }
            84 => {
                save(&w, dir.join("21-start.ppm"));
                // Whoever is not in the address book is reached by number.
                type_text(&w, "0812345678\n");
            }
            85 => {
                assert!(!b.get_start_open());
                let listed: Vec<_> = b.get_chats().iter().map(|c| c.id).collect();
                assert_eq!(
                    b.get_current_id(),
                    "0812345678@s.whatsapp.net",
                    "{listed:?} {}",
                    b.get_error()
                );
                assert_eq!(b.get_error(), "");
                // Only how it looks: tests must not listen to the microphone.
                b.set_recording(true);
                b.set_recorded_time("0.07".into());
            }
            86 => {
                save(&w, dir.join("22-recording.ppm"));
                b.set_recording(false);
                b.invoke_open_chat("demo-2".into());
            }
            87 => {
                assert_eq!(b.get_pinned_text(), "Dokumen: Susunan acara.pdf");
                let poll = b.get_rows().iter().position(|r| r.poll).unwrap();
                b.invoke_vote(poll as i32, 2);
                b.invoke_vote(poll as i32, 0);
                w.invoke_scroll_to_top(poll as i32);
            }
            88 => {
                let poll = b.get_rows().iter().position(|r| r.poll).unwrap();
                let options = b.get_rows().row_data(poll).unwrap().poll_options;
                let picked: Vec<_> = options.iter().map(|o| o.mine).collect();
                assert_eq!(picked, [true, false, false], "only one can be chosen");
                save(&w, dir.join("23-poll.ppm"));
                b.invoke_open_votes(poll as i32);
            }
            89 => {
                assert!(b.get_votes_open());
                assert!(b.get_votes().iter().any(|v| v.name == "Kamu"));
                save(&w, dir.join("24-votes.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_votes_open());
                b.set_making_poll(true);
            }
            90 => {
                save(&w, dir.join("25-new-poll.ppm"));
                b.invoke_make_poll("Kapan?".into(), "Senin".into(), false);
                assert!(
                    b.get_making_poll() && b.get_error() != "",
                    "one option is no poll"
                );
                b.set_error("".into());
                b.invoke_make_poll("Kapan?".into(), "Senin\nSelasa".into(), true);
            }
            91 => {
                let rows = b.get_rows();
                let last = rows.iter().last().unwrap();
                assert!(last.poll && last.mine && !b.get_making_poll());
                b.invoke_unpin();
                b.invoke_open_info();
            }
            92 => {
                // Its members come a moment after the rest.
                if !b.get_info_admin() && patience > 0 {
                    patience -= 1;
                    step -= 1;
                    return;
                }
                assert!(b.get_info_admin() && b.get_pinned_text() == "");
                save(&w, dir.join("26-group.ppm"));
                b.invoke_set_timer(86_400);
                b.invoke_copy_invite();
                b.invoke_rename("Panitia Baru".into());
                b.invoke_open_shared();
            }
            93 => {
                assert_eq!(b.get_current_name(), "Panitia Baru");
                assert!(b.get_shared_open() && b.get_shared_media_count() == 2);
                assert_eq!(b.get_shared_documents().row_count(), 1);
                assert!(b.get_shared_links().row_count() > 3);
                b.set_error("".into());
                save(&w, dir.join("27-shared.ppm"));
                b.set_shared_tab(2);
            }
            94 => {
                save(&w, dir.join("28-links.ppm"));
                b.set_shared_tab(0);
                // One step back, not out of everything.
                type_text(&w, "\u{1b}");
                assert!(!b.get_shared_open() && b.get_info_open());
                b.invoke_open_person("demo-person-1".into(), "".into());
                assert!(b.get_info_from_group());
                step = 119;
            }
            120 => {
                assert_eq!(b.get_info_name(), "Bagas");
                assert_eq!(b.get_info_members().row_count(), 0);
                assert!(b.get_info_common().row_count() > 1, "groups we share");
                assert!(b.get_info_photo().size().width > 400, "a large photo");
                save(&w, dir.join("41-member.ppm"));
                b.invoke_view_photo_of(b.get_info_id(), b.get_info_name());
            }
            121 => {
                assert!(b.get_viewing() && !b.get_viewer_loading());
                assert!(b.get_viewer_image().size().width > 400);
                save(&w, dir.join("42-member-photo.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_viewing() && b.get_info_open());
                // The page of a member closes like any other; the group is opened again.
                type_text(&w, "\u{1b}");
                assert!(!b.get_info_open());
                b.invoke_open_info();
            }
            122 => {
                assert_eq!(b.get_info_members().row_count(), 10, "the group again");
                b.invoke_open_contact_form("".into(), "".into());
            }
            123 => {
                save(&w, dir.join("43-contact.ppm"));
                b.invoke_save_contact("628123".into(), "Wati".into(), "".into(), true);
            }
            124 => {
                assert!(!b.get_contact_open() && b.get_info_open());
                b.set_error("".into());
                b.invoke_close_info();
                // The menu of the newest message, and one of a chat.
                right_click(&w, 500., 560.);
            }
            125 => {
                save(&w, dir.join("44-message-menu.ppm"));
                type_text(&w, "\u{1b}");
                right_click(&w, 200., 250.);
            }
            126 => {
                save(&w, dir.join("45-chat-menu.ppm"));
                type_text(&w, "\u{1b}");
                b.invoke_set_filter(5);
                assert_eq!(b.get_chats().row_count(), 1);
                b.invoke_open_chat("demo@newsletter".into());
                step = 94;
            }
            95 => {
                assert!(b.get_read_only());
                save(&w, dir.join("29-channel.ppm"));
                b.invoke_set_filter(0);
                b.invoke_open_pick(true);
            }
            96 => {
                // With the one saved before.
                assert_eq!(b.get_pick_people().row_count(), 4);
                b.invoke_pick_toggle(b.get_pick_people().row_data(1).unwrap().id);
                b.invoke_pick_query("a".into());
                assert_eq!(b.get_pick_count(), 1);
            }
            97 => {
                // Typed into the name, which has the focus.
                type_text(&w, "Arisan");
                save(&w, dir.join("30-new-group.ppm"));
                b.invoke_pick_done("Arisan".into());
            }
            98 => {
                assert!(!b.get_pick_open() && b.get_current_name() == "Arisan");
                b.invoke_set_filter(6);
                step = 99;
            }
            100 => {
                assert_eq!(b.get_current_id(), "", "the chat makes room");
                assert_eq!(b.get_stories_new().row_count(), 2);
                assert_eq!(b.get_stories_seen().row_count(), 1);
                assert!(b.get_has_story());
                save(&w, dir.join("31-status-list.ppm"));
                let first = b.get_stories_new().row_data(0).unwrap();
                b.invoke_open_story(first.id);
                step = 129;
            }
            130 => {
                assert_eq!(b.get_story().name, "Bagas");
                save(&w, dir.join("46-status-words.ppm"));
                b.invoke_story_step(1);
                // The first of Rani was seen before.
                assert_eq!(
                    (b.get_story().name.as_str(), b.get_story().index),
                    ("Rani", 1)
                );
            }
            131 => {
                save(&w, dir.join("47-status-photo.ppm"));
                b.invoke_story_step(1);
                assert!(!b.get_story_open(), "over after the last one");
            }
            132 => {
                assert_eq!(b.get_stories_new().row_count(), 0);
                assert_eq!(b.get_stories_seen().row_count(), 3);
                b.invoke_open_story("".into());
            }
            133 => {
                assert!(b.get_story().mine);
                assert_eq!(b.get_story_views().row_count(), 2);
                save(&w, dir.join("48-status-mine.ppm"));
                b.invoke_close_story();
                assert!(b.invoke_post_story("Tes status".into(), 5, 1));
            }
            134 => {
                b.invoke_open_story("".into());
                assert_eq!(b.get_story().count, 2);
                b.invoke_close_story();
                b.invoke_open_story("demo-person-2".into());
                step = 169;
            }
            // Windows needs a moment for its player.
            170 | 171 => {}
            172 => {
                assert_eq!(b.get_story().kind, 3);
                if std::env::var_os("WALRUST_DEMO_FILM").is_some() {
                    assert_eq!(b.get_story_film(), 1);
                    assert!(b.get_story_part() > 0. && b.get_viewer_image().size().width > 100);
                } else {
                    assert_eq!(b.get_story_film(), 2);
                }
                save(&w, dir.join("69-status-video.ppm"));
                b.invoke_close_story();
                b.invoke_dismiss_error();
                let mut new = b.get_settings();
                new.zoom = 80;
                b.invoke_change_settings(new);
            }
            173 => {
                let shown = w.window();
                let (scale, size) = (shown.scale_factor(), shown.size());
                save(&w, dir.join("70-small.ppm"));
                let mut new = b.get_settings();
                new.zoom = 100;
                b.invoke_change_settings(new);
                assert!((shown.scale_factor() * 0.8 - scale).abs() < 0.01);
                assert_eq!(shown.size(), size, "the window itself stays");
                w.global::<Palette>().set_color_scheme(ColorScheme::Dark);
                step = 134;
            }
            135 => {
                save(&w, dir.join("49-status-dark.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                b.invoke_set_filter(0);
                b.invoke_open_chat("demo-0".into());
                step = 101;
            }
            102 => {
                b.invoke_open_find();
                b.invoke_find("stasiun".into());
            }
            103 => {
                assert!(b.get_found_count() > 1 && b.get_found_at() == 0);
                assert_eq!(b.get_rows().iter().filter(|r| r.focused).count(), 1);
                b.invoke_find_step(1);
            }
            104 => {
                assert_eq!(b.get_found_at(), 1);
                save(&w, dir.join("32-find.ppm"));
                b.invoke_close_find();
                b.invoke_open_chat("demo-1".into());
                b.set_emoji_open(true);
            }
            105 => {
                assert!(b.get_emoji().row_count() > 10);
                save(&w, dir.join("33-emoji.ppm"));
                b.invoke_load_stickers();
                type_text(&w, "\u{1b}");
                assert!(!b.get_emoji_open() && b.get_current_id() == "demo-1");
                let long = b.get_rows().iter().position(|r| r.has_text && !r.mine);
                b.invoke_translate(long.unwrap() as i32);
                b.invoke_digest(100);
            }
            106 => {
                assert_eq!(b.get_stickers().row_count(), 3);
                let answered = |r: &MessageRow| r.answer.contains("terjemahan");
                let row = b.get_rows().iter().position(|r| answered(&r)).unwrap();
                assert!(b.get_digest_open() && b.get_digest_text().contains("Jumat"));
                save(&w, dir.join("34-digest.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_digest_open());
                w.invoke_scroll_to_top(row as i32);
            }
            107 => {
                save(&w, dir.join("35-translated.ppm"));
                let last = b.get_rows().row_count() as i32 - 1;
                b.invoke_start_select(last);
                b.invoke_toggle_select(last - 1);
                w.invoke_scroll_to_end();
            }
            108 => {
                assert_eq!(b.get_selected_count(), 2);
                assert_eq!(b.get_error(), "");
                save(&w, dir.join("36-select.ppm"));
                assert!(b.invoke_copy_selected().lines().count() >= 2);
                assert!(!b.get_selecting());
                let mut new = b.get_settings();
                new.accent = slint::Color::from_rgb_u8(0x8b, 0x5c, 0xf6);
                new.theme = 1;
                b.invoke_change_settings(new);
                assert_eq!(b.invoke_theme_code(), "walrust-8B5CF6-1-0-1");
                assert!(b.invoke_use_theme("walrust-2F7DE1-2-3-1".into()));
                b.invoke_open_settings();
                b.set_settings_page(1);
            }
            109 => {
                save(&w, dir.join("37-look.ppm"));
                b.set_settings_page(5);
            }
            110 => {
                save(&w, dir.join("38-ai.ppm"));
                assert!(!b.invoke_use_theme("salah".into()));
                b.set_error("".into());
                w.window().set_size(LogicalSize::new(480., 720.));
            }
            111 => {
                save(&w, dir.join("39-settings-narrow.ppm"));
                type_text(&w, "\u{1b}");
                assert!(b.get_settings_open() && b.get_settings_page() == -1);
            }
            112 => {
                save(&w, dir.join("40-settings-list-narrow.ppm"));
                b.invoke_close_settings();
                w.window().set_size(LogicalSize::new(1080., 720.));
                assert!(b.invoke_use_theme("walrust-1DAA61-1-0-1".into()));
                b.invoke_open_chat("demo-1".into());
                b.invoke_open_contacts();
            }
            113 => {
                b.invoke_pick_toggle(b.get_pick_people().row_data(0).unwrap().id);
                b.invoke_pick_done("".into());
            }
            114 => {
                assert!(last(&b).contains("Kontak: Ayu"), "{}", last(&b));
                b.invoke_open_settings();
                b.set_settings_page(3);
                b.invoke_open_lock_form(1);
                b.invoke_save_lock("".into(), "abc".into(), "abc".into());
                assert!(b.get_lock_form() == 1 && b.get_lock_form_problem() != "");
                save(&w, dir.join("50-lock-form.ppm"));
                b.invoke_save_lock("".into(), "rahasia".into(), "rahasia".into());
            }
            115 => {
                assert!(
                    b.get_has_lock() && !b.get_locked() && b.get_lock_form() == 0,
                    "{} {}",
                    b.get_has_lock(),
                    b.get_error()
                );
                save(&w, dir.join("50-lock-settings.ppm"));
                b.invoke_close_settings();
                b.invoke_lock();
                assert!(b.get_locked());
            }
            116 => {
                save(&w, dir.join("51-locked.ppm"));
                type_text(&w, "salah\n");
            }
            117 => {
                assert!(b.get_locked() && b.get_lock_problem() != "");
                type_text(&w, "rahasia\n");
            }
            118 => {
                assert!(!b.get_locked(), "{}", b.get_lock_problem());
                b.invoke_open_chat("demo-0".into());
                let mut new = b.get_settings();
                (new.microphone, new.camera) = (true, false);
                b.invoke_change_settings(new);
                b.invoke_start_call("demo-1".into(), false);
                step = 139;
            }
            140 => {
                assert!(
                    b.get_calling() && b.get_call().stage == 4,
                    "{} {}",
                    b.get_error(),
                    b.get_asking()
                );
                b.invoke_mute_call(true);
            }
            141 => {
                assert!(b.get_call().muted);
                save(&w, dir.join("52-call.ppm"));
                b.invoke_end_call();
                step = 299;
            }
            300 => {
                assert!(!b.get_calling());
                b.invoke_start_call("demo-1".into(), true);
                assert!(b.get_asking() == 4 && !b.get_calling());
                b.invoke_allow(true);
            }
            301 => {
                let call = b.get_call();
                assert!(call.video && call.camera && call.sees);
                assert_eq!(b.get_call_theirs().size().width, 640);
                assert_eq!(b.get_call_mine().size().width, 480);
                save(&w, dir.join("52-video-call.ppm"));
                // Escape makes it small, and does not end it.
                type_text(&w, "\u{1b}");
                assert!(b.get_call_small() && b.get_calling());
            }
            302 => {
                save(&w, dir.join("52-video-small.ppm"));
                b.invoke_film(false);
                let mut call = b.get_call();
                call.asks = true;
                b.set_call(call);
            }
            303 => {
                assert!(!b.get_call().camera);
                assert_eq!(b.get_call_mine().size().width, 0, "nothing stays behind");
                b.set_call_small(false);
                let mut call = b.get_call();
                (call.sees, call.asks) = (false, true);
                b.set_call(call);
            }
            304 => {
                save(&w, dir.join("52-video-asked.ppm"));
                let mut new = b.get_settings();
                new.camera = false;
                b.invoke_change_settings(new);
                b.invoke_answer_video(2);
                step = 308;
            }
            309 => {
                // The question is not hidden by the page of the call.
                assert_eq!(b.get_asking(), 4);
                save(&w, dir.join("52-video-may-i.ppm"));
                b.invoke_allow(false);
                assert!(b.get_asking() == 0 && !b.get_call().camera);
            }
            310 => {
                // Keys are for the call again, not for the chat behind it.
                assert!(!b.get_call().muted);
                type_text(&w, "m");
            }
            311 => {
                assert!(b.get_call().muted);
                // Two others call meanwhile.
                rings("3");
                rings("4");
            }
            312 => {
                assert_eq!(b.get_call().chat, "demo-1");
                b.invoke_end_call();
            }
            313 => {
                assert_eq!(b.get_call().chat, "demo-4", "the last one is shown");
                tell(UiUpdate::RingingOver("4".into()));
            }
            314 => {
                assert_eq!(b.get_call().chat, "demo-3", "this one rings still");
                b.invoke_end_call();
                step = 304;
            }
            305 => {
                assert!(!b.get_calling() && !b.get_call_small());
                w.invoke_focus_composer();
                type_text(&w, "satu");
                let shift: slint::SharedString = slint::platform::Key::Shift.into();
                let press = WindowEvent::KeyPressed {
                    text: shift.clone(),
                };
                w.window().dispatch_event(press);
                type_text(&w, "\n\ndua");
                w.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: shift });
            }
            306 => {
                save(&w, dir.join("52-lines.ppm"));
                type_text(&w, "\n");
            }
            307 => {
                let last = b.get_rows().iter().last().unwrap();
                assert!(last.mine && !last.single_line);
                save(&w, dir.join("52-lines-sent.ppm"));
                step = 141;
            }
            142 => {
                assert!(!b.get_calling());
                let mut new = b.get_settings();
                new.shown_in = 2;
                b.invoke_change_settings(new);
                b.invoke_open_chat("demo-2".into());
                b.invoke_open_info();
            }
            143 => {
                assert_eq!(b.get_presets().row_data(0).unwrap().name, "Green");
                save(&w, dir.join("53-english-info.ppm"));
                b.invoke_close_info();
                b.invoke_open_settings();
                b.set_settings_page(6);
            }
            144 => {
                save(&w, dir.join("54-english-settings.ppm"));
                let mut new = b.get_settings();
                new.shown_in = 3;
                b.invoke_change_settings(new);
                b.set_settings_page(3);
            }
            145 => {
                assert_eq!(b.get_privacy().row_data(0).unwrap().title, "Última vez");
                save(&w, dir.join("55-spanish-settings.ppm"));
                let mut new = b.get_settings();
                new.shown_in = 1;
                b.invoke_change_settings(new);
                b.invoke_close_settings();
                step = 148;
            }
            149 => b.invoke_open_chat("demo-2".into()),
            150 => {
                b.set_sticker_tab(true);
                b.set_emoji_open(true);
                let sticker = b.get_rows().iter().position(|r| r.media == 5).unwrap();
                w.invoke_scroll_to_top(sticker as i32);
            }
            151 => {
                // Asked for again while it moves, never by itself when nothing does.
                if b.get_sticker_beat() <= 2 && patience > 0 {
                    patience -= 1;
                    step -= 1;
                    return;
                }
                assert!(b.get_sticker_beat() > 2, "{}", b.get_sticker_beat());
                save(&w, dir.join("56-stickers.ppm"));
                let id = b.get_stickers().row_data(0).unwrap().id;
                b.invoke_send_sticker(id);
            }
            152 => {
                let row = b.get_rows().iter().last().unwrap();
                assert!(row.mine && row.media == 5 && row.kept, "{}", row.spoken);
                // Taken away from the saved ones, it is still among those sent last.
                b.invoke_keep_sticker(row.media_id, false);
            }
            153 => {
                assert_eq!(b.get_stickers().row_count(), 2);
                assert!(!b.get_rows().iter().last().unwrap().kept);
                save(&w, dir.join("57-sticker-sent.ppm"));
                b.set_sticker_tab(false);
                b.invoke_use_emoji("🎉".into());
                b.set_emoji_tab(0);
                b.set_emoji_open(true);
            }
            154 => {
                let first = b.get_emoji().row_data(0).unwrap().items;
                assert_eq!(first.row_data(0).unwrap(), "🎉");
                save(&w, dir.join("58-emoji-used.ppm"));
                b.set_emoji_open(false);
                b.invoke_open_place();
                // Windows is asked only after the user was.
                assert_eq!((b.get_asking(), b.get_place_state()), (2, 0));
                save(&w, dir.join("69-may-locate.ppm"));
                type_text(&w, "\u{1b}");
                assert_eq!((b.get_asking(), b.get_place_state()), (0, 0));
                assert!(b.get_placing(), "a place can still be searched for");
                b.invoke_search_place("https://maps.google.com/?q=-6.175,106.827".into());
                b.invoke_near_place();
            }
            155 => {
                assert_eq!(b.get_place_state(), 2, "{}", b.get_place_words());
                assert!(b.get_map_image().size().width > 0 && b.get_spots().row_count() > 0);
                save(&w, dir.join("59-place.ppm"));
                b.invoke_send_place("Monas".into());
            }
            156 => {
                let row = b.get_rows().iter().last().unwrap();
                assert!(row.media == 6 && row.place.starts_with("https://"));
                save(&w, dir.join("60-place-sent.ppm"));
                // Only how it looks: tests must not turn on the camera.
                b.set_camera_open(true);
                b.set_camera_state(2);
                save(&w, dir.join("68-camera.ppm"));
                b.set_camera_open(false);
                b.invoke_set_filter(7);
            }
            157 => {
                let first = b.get_chats().row_data(0).unwrap();
                assert!(first.roof && first.folded && b.get_chats().row_count() == 1);
                b.invoke_toggle_community(first.id.clone());
                assert_eq!(b.get_chats().row_count(), 3, "its groups are under it");
                save(&w, dir.join("60-community-tree.ppm"));
                b.invoke_open_community(first.id);
            }
            158 => {
                assert!(b.get_community_open() && b.get_community_groups().row_count() == 1);
                let groups = b.get_community_chats();
                assert_eq!(groups.row_count(), 2);
                // From one group to the next: the list of them stays.
                for group in groups.iter() {
                    b.invoke_open_chat(group.id.clone());
                    assert!(b.get_community_open() && b.get_current_id() == group.id);
                }
                save(&w, dir.join("61-community.ppm"));
                b.invoke_close_chat();
                assert!(b.get_community_open());
                type_text(&w, "\u{1b}");
                assert!(!b.get_community_open());
                b.invoke_set_filter(0);
                make_sticker("assets/logo.png".into());
            }
            159 => {
                assert_eq!(b.get_maker_state(), 2);
                save(&w, dir.join("62-sticker-maker.ppm"));
                b.invoke_cut_maker(2);
            }
            160 => {
                save(&w, dir.join("63-sticker-round.ppm"));
                b.invoke_finish_maker(false);
                b.invoke_look_for_update();
            }
            161 => {
                assert!(!b.get_making_sticker());
                assert_eq!(
                    (b.get_update_state(), b.get_update_version().as_str()),
                    (3, "9.9.9")
                );
                save(&w, dir.join("64-update-told.ppm"));
                // The chat list is made wider by its edge.
                let at = |x| LogicalPosition::new(x, 400.);
                let button = PointerEventButton::Left;
                let edge = 64. + b.get_settings().sidebar as f32;
                for event in [
                    WindowEvent::PointerMoved { position: at(edge) },
                    WindowEvent::PointerPressed {
                        position: at(edge),
                        button,
                    },
                    WindowEvent::PointerMoved {
                        position: at(edge + 60.),
                    },
                    WindowEvent::PointerReleased {
                        position: at(edge + 60.),
                        button,
                    },
                ] {
                    w.window().dispatch_event(event);
                }
            }
            162 => {
                let wide = b.get_settings().sidebar;
                assert!((435..=445).contains(&wide), "{wide}");
                save(&w, dir.join("65-wide.ppm"));
                b.invoke_open_settings();
                b.set_settings_page(8);
            }
            163 => {
                save(&w, dir.join("66-update.ppm"));
                b.set_settings_page(1);
                let mut new = b.get_settings();
                new.font = 4;
                new.sidebar = 380;
                b.invoke_change_settings(new);
            }
            164 => {
                save(&w, dir.join("67-font.ppm"));
                let mut new = b.get_settings();
                new.font = 0;
                b.invoke_change_settings(new);
                b.invoke_close_settings();
                b.invoke_open_chat("demo-2".into());
                step = 199;
            }
            200 => {
                assert_ne!(b.get_current_community(), "");
                b.invoke_open_community_sheet(b.get_current_community());
            }
            201 => {
                assert!(b.get_community_sheet() && b.get_community_chats().row_count() == 2);
                save(&w, dir.join("70-community-sheet.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_community_sheet() && b.get_current_id() == "demo-2");
                b.invoke_open_info();
            }
            202 => {
                save(&w, dir.join("71-group-info.ppm"));
                assert_eq!(b.get_info_members().row_count(), 10);
                assert!(b.get_info_member_count() > 10);
                b.invoke_open_members();
            }
            203 => {
                let all = b.get_member_list();
                assert_eq!(all.row_count() as i32, b.get_info_member_count());
                save(&w, dir.join("72-members.ppm"));
                b.invoke_find_member("zzz".into());
                assert_eq!(b.get_member_list().row_count(), 0);
                b.invoke_close_members();
                b.invoke_close_info();
                b.invoke_close_chat();
                b.invoke_set_filter(8);
            }
            204 => {
                assert!(b.get_calls().row_count() > 0);
                save(&w, dir.join("73-calls.ppm"));
                // Somebody who called, and with whom there is no chat yet, gets one.
                let chats = b.get_chats();
                let called = b.get_calls();
                let new = |c: &CallRow| c.kind == 0 && !chats.iter().any(|o| o.id == c.chat);
                let who = called.iter().find(new).expect("a stranger").chat;
                b.invoke_open_chat("demo-1".into());
                // Nor does it become a favourite, for which the list was opened before.
                b.invoke_open_start_for(2);
                b.invoke_close_start();
                b.invoke_open_chat(who);
                assert_eq!(b.get_current_id(), "demo-1", "until the other is there");
                b.invoke_set_filter(4);
            }
            205 => {
                let open = b.get_current_id();
                assert!(open.contains("person"), "{open}");
                assert!(b.get_chats().iter().any(|c| c.id == open) || b.get_filter() == 4);
                b.invoke_close_chat();
                assert!(b.get_results().row_count() > 0);
                save(&w, dir.join("74-starred.ppm"));
                b.invoke_set_filter(0);
                b.invoke_query_changed("warga".into());
            }
            206 => {
                save(&w, dir.join("75-search.ppm"));
                b.invoke_query_changed("".into());
                b.invoke_open_chat("demo-1".into());
                b.invoke_open_event();
            }
            207 => {
                assert!(b.get_making_event());
                save(&w, dir.join("76-event.ppm"));
                let [name, about, place] = ["Rapat warga", "Bawa catatan", "Balai RW"];
                b.invoke_make_event(
                    name.into(),
                    about.into(),
                    place.into(),
                    "31/12/2026".into(),
                    "19.30".into(),
                );
            }
            208 => {
                assert!(!b.get_making_event(), "{}", b.get_error());
                assert!(last(&b).contains("Rapat warga"), "{}", last(&b));
                save(&w, dir.join("77-event-sent.ppm"));
                b.invoke_save_ai_key("contoh".into());
            }
            209 => {
                b.invoke_open_digest();
                assert!(
                    b.get_digest_open() && !b.get_digesting(),
                    "nothing sent yet"
                );
                let (from, to) = (b.get_digest_from(), b.get_digest_to());
                b.invoke_digest_between(to.clone(), "10.00".into(), from.clone(), "10.00".into());
                assert!(b.get_error() != "" && !b.get_digesting());
                b.set_error("".into());
                b.invoke_digest_between(from, "00.00".into(), to, "23.59".into());
            }
            210 => {
                assert_ne!(b.get_digest_text(), "");
                save(&w, dir.join("78-digest.ppm"));
                b.set_digest_open(false);
                b.invoke_open_chat("demo-2".into());
            }
            211 => {
                let voice = b.get_rows().iter().position(|r| r.media == 4).unwrap();
                w.invoke_scroll_to_top(voice as i32);
                b.invoke_transcribe(voice as i32);
            }
            212 => {
                let voice = b.get_rows().iter().find(|r| r.media == 4).unwrap();
                assert!(voice.answer.contains("transkrip"), "{}", voice.answer);
                save(&w, dir.join("79-transcript.ppm"));
                b.invoke_open_camera();
                assert!(b.get_asking() == 1 && !b.get_camera_open());
                save(&w, dir.join("80-may-photograph.ppm"));
                b.invoke_allow(false);
                assert!(b.get_asking() == 0 && !b.get_camera_open());
                b.set_sticker_tab(true);
                b.set_emoji_open(true);
            }
            213 => {
                save(&w, dir.join("81-stickers.ppm"));
                b.set_emoji_open(false);
                b.invoke_open_chat("demo-0".into());
                w.invoke_focus_composer();
                type_text(&w, "cek https://example.com/abc ya");
            }
            214 => {
                assert_eq!(b.get_card_title(), "Peta kegiatan warga");
                save(&w, dir.join("82-card-writing.ppm"));
                w.invoke_focus_composer();
                type_text(&w, "\n");
            }
            215 => {
                assert_eq!(b.get_card_shape(), 0);
                let row = b.get_rows().iter().last().unwrap();
                assert!(
                    row.link_shape > 1 && row.link_site == "example.com",
                    "{}",
                    row.link_shape
                );
                save(&w, dir.join("83-card-sent.ppm"));
                w.invoke_focus_composer();
                type_text(&w, "lagi https://example.com/abcd ");
            }
            216 => {
                assert!(b.get_card_shape() > 0);
                b.invoke_drop_card();
                w.invoke_focus_composer();
                type_text(&w, "\n");
            }
            217 => {
                assert_eq!(b.get_rows().iter().last().unwrap().link_shape, 0);
                b.invoke_open_settings();
                b.set_settings_page(9);
            }
            218 => {
                save(&w, dir.join("84-media-settings.ppm"));
                b.set_settings_query("persen".into());
                b.set_settings_page(1);
            }
            219 => {
                save(&w, dir.join("85-settings-search.ppm"));
                b.set_settings_query("".into());
                b.set_shortcuts_open(true);
                b.invoke_step_zoom(5);
            }
            220 => {
                assert_eq!(b.get_settings().zoom, 110);
                save(&w, dir.join("86-shortcuts.ppm"));
                b.invoke_step_zoom(0);
                b.set_shortcuts_open(false);
                b.invoke_close_settings();
                b.set_connection(walrust::ui_bridge::ui::Connection::Offline);
            }
            221 => {
                assert_eq!(b.get_settings().zoom, 100);
                save(&w, dir.join("87-offline.ppm"));
                b.set_connection(walrust::ui_bridge::ui::Connection::Online);
                b.invoke_set_filter(8);
                b.invoke_find_call("rani".into());
            }
            222 => {
                assert_eq!(b.get_calls().row_count(), 1);
                b.invoke_find_call("".into());
                b.invoke_quick("mute".into());
            }
            223 => {
                save(&w, dir.join("88-calls.ppm"));
                b.invoke_open_start_for(2);
            }
            224 => {
                save(&w, dir.join("89-favourite.ppm"));
                b.invoke_close_start();
                b.invoke_set_filter(0);
                b.invoke_open_chat("demo-5".into());
            }
            225 => {
                let rows = b.get_rows();
                let at = rows.iter().position(|r| r.media == 7).expect("an album");
                assert_eq!(rows.row_data(at).unwrap().album_more, 4);
                w.invoke_scroll_to_top(at as i32);
            }
            226 => {
                save(&w, dir.join("90-album.ppm"));
                let rows = b.get_rows();
                let at = rows.iter().position(|r| r.media == 7).unwrap();
                b.invoke_unfold(at as i32);
                let rows = b.get_rows();
                assert_eq!(rows.iter().filter(|r| r.media == 1).count(), 8);
                let paper = rows.iter().position(|r| r.media == 2).unwrap();
                b.invoke_open_media(paper as i32);
                assert!(b.get_paper_open());
            }
            227 => {
                if b.get_paper_state() == 0 && patience > 0 {
                    patience -= 1;
                    step -= 1;
                    return;
                }
                // Older Windows cannot draw them, and the page offers another program.
                let wanted = match cfg!(feature = "pretend-old") {
                    true => (2, 0),
                    false => (1, 5),
                };
                let found = (b.get_paper_state(), b.get_paper_pages().row_count());
                assert_eq!(found, wanted);
            }
            228 => {
                save(&w, dir.join("91-paper.ppm"));
                b.invoke_close_paper();
                assert!(!b.get_paper_open());
                b.invoke_open_chat("demo-2".into());
            }
            229 => {
                let film = b.get_rows().iter().position(|r| r.media == 3).unwrap();
                b.invoke_open_media(film as i32);
                assert!(b.get_film_open() && b.get_film_width() >= 0.);
            }
            230 => {}
            231 => {
                // Without a real video there is nothing to play.
                if std::env::var_os("WALRUST_DEMO_FILM").is_some() {
                    // Windows takes a moment to start it.
                    if b.get_film_part() == 0. && patience > 0 {
                        patience -= 1;
                        step -= 1;
                        return;
                    }
                    assert_eq!(b.get_film_state(), 1);
                    assert!(b.get_film_part() > 0. && b.get_film_width() > 600.);
                    b.invoke_seek_film(0.5, 0.);
                    b.invoke_toggle_film();
                }
            }
            232 => {
                save(&w, dir.join("92-film.ppm"));
                b.invoke_close_film();
                assert!(!b.get_film_open());
                b.invoke_hover_chat("demo-3".into(), true, 150.);
            }
            233 => {}
            234 => {
                assert!(b.get_peek_open() && !b.get_peek_pinned(), "a small look");
                assert_eq!(b.get_peek_id(), "demo-3");
                assert!((1..=6).contains(&b.get_peek_rows().row_count()));
                save(&w, dir.join("93-hint.ppm"));
                // One that left already must not close the look at another chat.
                b.invoke_hover_chat("demo-1".into(), false, 0.);
                assert!(b.get_peek_open());
                b.invoke_hover_chat("demo-3".into(), false, 0.);
                assert!(!b.get_peek_open());
                // Alt and a click on a chat in the list, below the community.
                let alt: slint::SharedString = slint::platform::Key::Alt.into();
                let press = WindowEvent::KeyPressed { text: alt.clone() };
                w.window().dispatch_event(press);
                click(&w, 250., 470.);
                w.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: alt });
                assert!(b.get_peek_pinned(), "opened to stay");
                assert_eq!(b.get_current_id(), "demo-2", "the open chat stays");
                b.invoke_peek("demo-3".into());
            }
            235 => {}
            236 => {
                save(&w, dir.join("94-peek.ppm"));
                rows = b.get_peek_rows().row_count();
                let chats = b.get_chats();
                let chat = chats.iter().find(|c| c.id == "demo-3").unwrap();
                assert!(chat.unread > 0 && b.get_peek_unread(), "still unread");
                assert!(b.get_peek_rows().iter().any(|r| r.unread));
                b.invoke_peek_near_top();
            }
            237 => {
                println!("peek: {rows} rows, then {}", b.get_peek_rows().row_count());
                assert!(b.get_peek_rows().row_count() >= rows);
                save(&w, dir.join("95-peek-older.ppm"));
                b.invoke_peek_mark();
            }
            238 => {
                assert!(!b.get_peek_unread(), "marked because it was asked for");
                type_text(&w, "\u{1b}");
                assert!(!b.get_peek_open(), "Escape closes it");
                assert_eq!(b.get_current_id(), "demo-2");
                b.invoke_open_info();
            }
            239 => {
                assert!(b.get_info_open());
                lost_escape();
            }
            240 => {
                assert!(!b.get_info_open(), "Escape works without the focus");
                let rows = b.get_rows();
                let paper = rows.iter().position(|r| r.media == 2).unwrap();
                w.invoke_scroll_to_top(paper as i32);
            }
            241 => {
                save(&w, dir.join("96-document.ppm"));
                let rows = b.get_rows();
                let place = rows.iter().find(|r| r.media == 6).unwrap();
                let at = rows.iter().position(|r| r.media == 6).unwrap();
                b.invoke_draw_place(place.media_id);
                w.invoke_scroll_to_top(at as i32);
            }
            242 => {
                save(&w, dir.join("97-map.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Dark);
                b.invoke_peek("demo-0".into());
            }
            243 => {}
            244 => {
                save(&w, dir.join("98-peek-dark.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                b.invoke_close_peek();
                b.invoke_open_chat("demo-6".into());
            }
            245 => {
                let rows = b.get_rows();
                let at = rows.iter().position(|r| r.media == 7).expect("two");
                assert_eq!(rows.row_data(at).unwrap().album.row_count(), 2);
                w.invoke_scroll_to_top(at as i32);
            }
            246 => {
                save(&w, dir.join("99-two.ppm"));
                b.invoke_open_chat("demo-7".into());
            }
            247 => {
                let rows = b.get_rows();
                let at = rows.iter().position(|r| r.media == 7).expect("three");
                assert_eq!(rows.row_data(at).unwrap().album.row_count(), 3);
                w.invoke_scroll_to_top(at as i32);
            }
            248 => {
                save(&w, dir.join("99-three.ppm"));
            }
            249 => {}
            250 => {
                println!("resting");
                rest();
            }
            251 => {}
            252 => {
                // Whatever was let go is loaded again when it is needed.
                b.invoke_open_chat("demo-6".into());
            }
            253 => {}
            254 => {
                let rows = b.get_rows();
                let album = rows.iter().find(|r| r.media == 7).expect("two");
                let photo = album.album.row_data(0).unwrap().id;
                assert!(b.invoke_picture(photo, 0).image.size().width > 0);
                step = 15;
            }
            // What came with 0.7.2, in any look:
            // `-- <folder> 400 440 <language> <theme> <width> <height>`.
            400 => {
                let mut new = b.get_settings();
                (new.shown_in, new.theme) = (number(4).unwrap_or(1), number(5).unwrap_or(1));
                b.invoke_change_settings(new);
                let side = |at, usual| number(at).unwrap_or(usual) as f32;
                w.window()
                    .set_size(LogicalSize::new(side(6, 1080), side(7, 720)));
                b.invoke_open_chat("demo-4".into());
            }
            401 => {
                assert!(b.get_silent(), "only admins write there");
                save(&w, dir.join("400-silent.ppm"));
                b.invoke_open_chat("demo-2".into());
                b.invoke_draft_changed("@".into(), 1);
            }
            402 => {
                assert!(b.get_mentions().iter().any(|m| m.id == "all"));
                save(&w, dir.join("401-mentions.ppm"));
                b.invoke_draft_changed("".into(), 0);
                b.invoke_open_info();
            }
            403 => {
                assert_eq!(b.get_info_requests().row_count(), 2);
                save(&w, dir.join("402-group.ppm"));
                b.invoke_open_rules();
            }
            404 => {
                save(&w, dir.join("403-rules.ppm"));
                b.invoke_set_rule(1, true);
            }
            405 => {
                assert!(b.get_info_rules().quiet, "{}", b.get_error());
                b.invoke_close_rules();
                b.invoke_close_info();
                b.invoke_lock_chat("demo-3".into(), true);
                assert_eq!(b.get_lock_form(), 1, "there is no password yet");
                save(&w, dir.join("404-make-password.ppm"));
                type_text(&w, "rahasia\nrahasi\n");
            }
            406 => {
                assert!(b.get_lock_form() == 1 && b.get_lock_form_problem() != "");
                save(&w, dir.join("405-password-differs.ppm"));
                type_text(&w, "a\n");
            }
            407 => {
                assert!(b.get_has_lock() && b.get_lock_form() == 0);
                assert_eq!(b.get_locked_chats(), 1);
                assert!(b.get_chats().iter().all(|c| c.id != "demo-3"));
                save(&w, dir.join("406-folder.ppm"));
                b.invoke_lock();
            }
            408 => {
                save(&w, dir.join("407-locked.ppm"));
                type_text(&w, "salah\n");
            }
            409 => {
                assert!(b.get_locked() && b.get_lock_problem() != "");
                save(&w, dir.join("408-wrong.ppm"));
                type_text(&w, "rahasia");
                // The button does what Enter does.
                let size = w.window().size().to_logical(w.window().scale_factor());
                for at in (0..size.height as i32).step_by(12) {
                    click(&w, size.width / 2., at as f32);
                }
            }
            410 => {
                assert!(!b.get_locked(), "{}", b.get_lock_problem());
                assert_eq!(b.get_filter(), 0);
                b.invoke_open_folder();
                assert!(b.get_folder_asks());
                save(&w, dir.join("409-folder-asks.ppm"));
                type_text(&w, "rahasia\n");
            }
            411 => {
                assert!(!b.get_folder_asks() && b.get_filter() == 9);
                assert!(b.get_chats().iter().any(|c| c.id == "demo-3"));
                save(&w, dir.join("410-inside-folder.ppm"));
                b.invoke_set_filter(0);
                b.invoke_open_settings();
                b.set_settings_page(3);
                // Tall, so that all of the page is seen.
                let size = w.window().size().to_logical(w.window().scale_factor());
                w.window()
                    .set_size(LogicalSize::new(size.width, size.height + 900.));
            }
            412 => {
                save(&w, dir.join("411-privacy.ppm"));
                let size = w.window().size().to_logical(w.window().scale_factor());
                w.window()
                    .set_size(LogicalSize::new(size.width, size.height - 900.));
                b.invoke_open_lock_form(3);
                b.invoke_save_lock("rahasia".into(), "".into(), "".into());
            }
            413 => {
                assert!(b.get_has_lock(), "a chat is still behind it");
                assert!(b.get_lock_form() == 3 && b.get_lock_form_problem() != "");
                save(&w, dir.join("412-still-needed.ppm"));
                b.invoke_open_lock_form(2);
            }
            414 => {
                save(&w, dir.join("413-change-password.ppm"));
                b.invoke_close_lock_form();
                b.set_settings_page(10);
            }
            415 => {
                save(&w, dir.join("414-calls.ppm"));
                let mut new = b.get_settings();
                (new.voice_calls, new.mic) = (false, 12345);
                b.invoke_change_settings(new);
                b.invoke_look_for_devices();
            }
            416 => {
                let gone = b.get_mics().iter().last().unwrap();
                assert_eq!(gone.id, 12345, "still the choice while it is unplugged");
                save(&w, dir.join("415-calls-off.ppm"));
                b.invoke_close_settings();
                b.invoke_open_chat("demo-1".into());
                b.invoke_start_call("demo-1".into(), false);
                assert!(b.get_asking() == 0 && !b.get_calling(), "turned off");
                b.set_error("".into());
            }
            417 => {
                // Nobody in the demo has a number to call.
                b.set_can_call(true);
                save(&w, dir.join("416-no-voice-button.ppm"));
                let mut new = b.get_settings();
                (new.microphone, new.camera) = (true, true);
                b.invoke_change_settings(new);
                b.invoke_start_call("demo-1".into(), true);
            }
            418 => {
                save(&w, dir.join("417-video.ppm"));
                b.set_devices_open(true);
            }
            419 => {
                save(&w, dir.join("418-devices.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_devices_open() && b.get_calling());
                assert!(mini().is_none());
                b.invoke_open_mini();
            }
            420 => {
                save_picture(&mini().expect("small window"), dir.join("419-mini.ppm"));
                save(&w, dir.join("420-beside-mini.ppm"));
                b.invoke_lock();
                assert!(mini().is_none(), "nobody is seen behind the password");
                type_text(&w, "rahasia\n");
            }
            421 => {
                assert!(!b.get_locked());
                b.invoke_end_call();
            }
            422 => {
                assert!(mini().is_none() && !b.get_calling());
                b.invoke_open_chat("demo-7".into());
            }
            423 => {
                // Only drawn: nothing is recorded here.
                b.set_recording(true);
                b.set_recorded_time("0.07".into());
                let level = |i: i32| ((i as f32 * 0.7).sin() * (i as f32 * 0.23).cos()).abs();
                let levels: Vec<f32> = (0..60).map(level).collect();
                b.set_recorded_levels(levels.as_slice().into());
                save(&w, dir.join("421-recording.ppm"));
                b.set_recorded_levels([0f32; 60].as_slice().into());
                b.set_recorded_nothing(true);
                save(&w, dir.join("422-nothing-heard.ppm"));
                b.set_recording(false);
                b.set_ready(false);
            }
            426 => {
                save(&w, dir.join("423-loading.ppm"));
                b.set_syncing(true);
                b.set_sync_long(true);
                b.set_sync_percent(42);
            }
            428 => {
                save(&w, dir.join("424-syncing.ppm"));
                b.set_not_started("Data chat tidak bisa dibuka.".into());
            }
            429 => {
                save(&w, dir.join("425-not-started.ppm"));
                b.set_not_started("".into());
                b.set_connection(walrust::ui_bridge::ui::Connection::LoggedOut);
                b.set_has_qr(false);
                b.set_qr_trouble("WhatsApp tidak bisa dihubungi.".into());
            }
            430 => {
                save(&w, dir.join("426-no-code.ppm"));
                b.set_connection(walrust::ui_bridge::ui::Connection::Offline);
                b.set_trouble("WhatsApp tidak bisa dihubungi. Cek internet PC ini.".into());
                b.set_ready(true);
            }
            431 => {
                save(&w, dir.join("427-offline.ppm"));
                b.set_connection(walrust::ui_bridge::ui::Connection::Online);
                // The last one of an album.
                let rows = b.get_rows();
                let album = rows.iter().find(|r| r.media == 7).expect("an album");
                let tile = album.album.iter().last().unwrap();
                b.invoke_open_item(tile.id);
            }
            433 => {
                assert!(b.get_viewing());
                println!(
                    "older {} newer {}",
                    b.get_viewer_older(),
                    b.get_viewer_newer()
                );
                save(&w, dir.join("428-viewer.ppm"));
                type_text(&w, "\u{f702}");
            }
            434 => {
                save(&w, dir.join("429-viewer-older.ppm"));
                type_text(&w, "\u{1b}");
                b.invoke_start_call("demo-1".into(), true);
            }
            435 => {
                assert!(b.get_calling() && mini().is_none());
                w.window().set_minimized(true);
            }
            437 => {
                assert!(mini().is_some(), "the call stays in sight");
                w.window().set_minimized(false);
            }
            439 => {
                assert!(mini().is_none(), "the large window is back");
                b.invoke_end_call();
            }
            440 => {
                let height = w.window().size().height as f32 / w.window().scale_factor();
                click(&w, 32., height - 30.);
            }
            441 => {
                let rows = b.get_account_menu();
                let offered: Vec<_> = rows.iter().map(|r| r.action).collect();
                assert_eq!(offered, ["profile", "", "switch:1", "add"]);
                save(&w, dir.join("430-accounts.ppm"));
                type_text(&w, "\u{1b}");
                b.invoke_open_settings();
                b.set_settings_page(0);
            }
            442 => {
                save(&w, dir.join("431-profile.ppm"));
                b.set_settings_page(8);
            }
            443 => {
                save(&w, dir.join("432-about.ppm"));
                b.set_settings_page(4);
            }
            444 => {
                save(&w, dir.join("433-notifications.ppm"));
                b.invoke_close_settings();
                b.invoke_open_chat("demo-1".into());
            }
            445 => {
                // Over the whole height: next to a bubble it replies, on its words it does not.
                let size = w.window().size().to_logical(w.window().scale_factor());
                let replies = |x: f32| {
                    let mut found = 0;
                    for y in (100..size.height as i32 - 90).step_by(6) {
                        ui_bridge::double_click(&b, LogicalPosition::new(x, y as f32));
                        slint::platform::update_timers_and_animations();
                        found += i32::from(b.get_mode() == ComposerMode::Reply);
                        b.invoke_cancel_mode();
                    }
                    found
                };
                println!(
                    "double click: {} beside, {} on the left",
                    replies(size.width - 8.),
                    replies(430.)
                );
            }
            446 => b.set_connection(walrust::ui_bridge::ui::Connection::LoggedOut),
            447 => {
                save(&w, dir.join("434-login-accounts.ppm"));
                tell(UiUpdate::Linked);
                b.set_connection(walrust::ui_bridge::ui::Connection::Connecting);
            }
            448 => {
                assert!(b.get_syncing() && !b.get_ready());
                save(&w, dir.join("435-history-waits.ppm"));
                tell(UiUpdate::History(HistoryPart {
                    chats: 48,
                    ..Default::default()
                }));
            }
            449 => {
                save(&w, dir.join("436-history-chats.ppm"));
                tell(UiUpdate::History(HistoryPart {
                    chats: 120,
                    percent: Some(62),
                    last: false,
                }));
            }
            451 => {
                save(&w, dir.join("437-history-percent.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                tell(UiUpdate::History(HistoryPart {
                    chats: 163,
                    percent: Some(100),
                    last: true,
                }));
                // It is full for less than a step.
                let (w, dir) = (w.as_weak(), dir.clone());
                Timer::single_shot(Duration::from_millis(600), move || {
                    save(&w.unwrap(), dir.join("438-history-full.ppm"));
                });
            }
            454 => {
                assert!(b.get_ready() && !b.get_syncing(), "all is there");
                b.set_moving_name("Toko Kue Bu Sri".into());
                b.set_moving_photo(b.get_accounts().iter().next().expect("account").photo);
                b.set_moving(true);
            }
            455 => {
                save(&w, dir.join("439-moving.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Dark);
                w.window().set_size(LogicalSize::new(400., 640.));
                b.set_moving_name("".into());
                b.set_moving_photo(Default::default());
            }
            456 => {
                save(&w, dir.join("440-moving-new.ppm"));
                slint::select_bundled_translation("en").expect("English");
            }
            457 => {
                save(&w, dir.join("441-moving-english.ppm"));
                slint::select_bundled_translation("es").expect("Spanish");
                b.set_moving(false);
                tell(UiUpdate::Linked);
            }
            459 => save(&w, dir.join("442-history-spanish.ppm")),
            // Calls with several people.
            600 => {
                let mut new = b.get_settings();
                (new.microphone, new.camera) = (true, true);
                b.invoke_change_settings(new);
                b.invoke_open_chat("demo-0".into());
                assert!(b.get_can_call(), "a group can be called");
                b.invoke_start_call("demo-0".into(), true);
            }
            601 => {
                assert!(b.get_pick_open() && !b.get_calling(), "first it asks whom");
                assert!(b.get_pick_people().row_count() > 2 && b.get_pick_count() == 0);
                assert_eq!(b.get_pick_all(), 1);
                b.invoke_pick_everybody();
                assert_eq!(b.get_pick_all(), 2);
                assert_eq!(b.get_pick_count(), b.get_pick_people().row_count() as i32);
                save(&w, dir.join("600-whom.ppm"));
                b.invoke_pick_done("".into());
            }
            602 => {
                let call = b.get_call();
                assert!(b.get_calling() && call.group && call.video && call.stage == 4);
                let faces = b.get_tile_faces();
                assert!(faces.iter().any(|f| f.size().width == 640), "they are seen");
                save(&w, dir.join("601-from-the-demo.ppm"));
                b.invoke_end_call();
            }
            603 => {
                assert!(!b.get_calling() && b.get_tiles().row_count() == 0);
                assert_eq!(b.get_tile_faces().row_count(), 0, "nothing stays behind");
                tell(UiUpdate::Faces(faces.clone()));
                tell(UiUpdate::Call(Some(crowd(1, true))));
            }
            604 | 607 | 610 | 613 => {
                film(&faces);
                tell(UiUpdate::Seen);
                tell(UiUpdate::Speaking(vec!["1@lid".into(), "0@lid".into()]));
            }
            605 => {
                save(&w, dir.join("602-two.ppm"));
                tell(UiUpdate::Call(Some(crowd(3, true))));
            }
            608 => {
                save(&w, dir.join("603-four.ppm"));
                tell(UiUpdate::Call(Some(crowd(8, true))));
            }
            611 => {
                assert_eq!((b.get_tiles().row_count(), b.get_tile_pages()), (8, 1));
                save(&w, dir.join("604-nine.ppm"));
                tell(UiUpdate::Call(Some(crowd(31, true))));
            }
            614 => {
                assert_eq!((b.get_tiles().row_count(), b.get_tile_pages()), (8, 4));
                assert_eq!(b.get_callers().row_count(), 31);
                save(&w, dir.join("605-thirty-two.ppm"));
                // Only those on the page are drawn.
                assert!(faces.crowd.place("0@lid").is_some());
                assert!(faces.crowd.place("9@lid").is_none());
                type_text(&w, "\u{f703}");
                assert_eq!(b.get_tile_page(), 1);
                assert!(faces.crowd.place("0@lid").is_none());
                assert!(faces.crowd.place("9@lid").is_some());
                b.invoke_enlarge("9@lid".into());
            }
            615 => {
                film(&faces);
                tell(UiUpdate::Seen);
            }
            616 => {
                assert!(b.get_tile_large());
                save(&w, dir.join("606-one-large.ppm"));
                // Escape goes back a step at a time.
                type_text(&w, "\u{1b}");
                assert!(!b.get_tile_large() && !b.get_call_small());
                type_text(&w, "p");
                assert!(b.get_callers_open());
                b.set_call_small(false);
                let mut call = crowd(6, true);
                call.link = "https://call.whatsapp.com/video/contoh".into();
                call.approval = Some(true);
                call.waiting = vec![("90@lid".into(), "Tamu".into())];
                tell(UiUpdate::Call(Some(call)));
            }
            617 => {
                film(&faces);
                tell(UiUpdate::Seen);
            }
            618 => {
                save(&w, dir.join("607-people.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Dark);
            }
            619 => {
                save(&w, dir.join("608-people-dark.ppm"));
                w.global::<Palette>().set_color_scheme(ColorScheme::Light);
                type_text(&w, "\u{1b}");
                assert!(!b.get_callers_open());
                b.set_screens_open(true);
            }
            620 => {
                assert_eq!(b.get_screens().row_count(), 4);
                save(&w, dir.join("609-which-screen.ppm"));
                b.set_screens_open(false);
                let mut call = crowd(5, true);
                (call.shares, call.camera, call.hand) = (true, false, true);
                call.people[1].shares = true;
                tell(UiUpdate::Call(Some(call)));
            }
            621 => {
                assert!(b.get_tile_large(), "what somebody shows is large");
                film(&faces);
                tell(UiUpdate::Seen);
            }
            622 => {
                save(&w, dir.join("610-sharing.ppm"));
                b.set_call_small(true);
            }
            623 => {
                assert!(faces.crowd.place("1@lid").is_none(), "nobody looks");
                save(&w, dir.join("611-sharing-small.ppm"));
                b.set_call_small(false);
                w.window().set_size(LogicalSize::new(380., 640.));
                tell(UiUpdate::Call(Some(crowd(8, true))));
            }
            624 => {
                film(&faces);
                tell(UiUpdate::Seen);
            }
            625 => {
                save(&w, dir.join("612-narrow.ppm"));
                b.set_callers_open(true);
            }
            626 => {
                save(&w, dir.join("613-narrow-people.ppm"));
                b.set_callers_open(false);
                slint::select_bundled_translation("en").expect("English");
                tell(UiUpdate::Call(Some(crowd(4, false))));
            }
            627 => {
                save(&w, dir.join("614-voice-narrow-english.ppm"));
                w.window().set_size(LogicalSize::new(1080., 720.));
                slint::select_bundled_translation("es").expect("Spanish");
            }
            628 => {
                save(&w, dir.join("615-voice-spanish.ppm"));
                b.set_call_small(true);
            }
            629 => {
                save(&w, dir.join("616-voice-small.ppm"));
                slint::select_bundled_translation("").expect("Indonesian");
                tell(UiUpdate::Call(None));
                b.invoke_set_filter(8);
                b.invoke_open_start_for(1);
            }
            630 => {
                assert!(!b.get_calling());
                save(&w, dir.join("617-start.ppm"));
                b.invoke_close_start();
                b.set_link_sheet(1);
                b.invoke_make_call_link(true);
            }
            631 => {
                assert_eq!(b.get_link_sheet(), 3);
                save(&w, dir.join("618-link.ppm"));
                b.invoke_link_into_chat(b.get_call_link());
                assert!(w.get_draft().ends_with("call.whatsapp.com/video/contoh"));
                // A click on it asks, and does not join.
                b.invoke_open_link(b.get_call_link());
            }
            632 => {
                assert!(!b.get_linked_url().is_empty() && !b.get_calling());
                save(&w, dir.join("619-join.ppm"));
                b.invoke_join_link(b.get_linked_url(), false);
            }
            633 => {
                let call = b.get_call();
                assert!(b.get_calling() && call.stage == 3 && !call.link.is_empty());
                assert!(b.get_linked_url().is_empty());
                save(&w, dir.join("620-nobody-yet.ppm"));
                b.invoke_end_call();
            }
            634 => {
                // The demo had pictures of its own for the call before.
                tell(UiUpdate::Faces(faces.clone()));
                tell(UiUpdate::Call(Some(crowd(5, true))));
            }
            635 => {
                b.invoke_open_mini();
                assert!(mini().is_some());
            }
            636 => tell(UiUpdate::Speaking(vec!["2@lid".into()])),
            637 => {
                film(&faces);
                tell(UiUpdate::Seen);
            }
            638 => {
                assert!(faces.crowd.place("2@lid").is_some(), "who speaks is shown");
                assert!(faces.crowd.place("0@lid").is_none());
                save_picture(&mini().expect("small window"), dir.join("621-mini.ppm"));
                tell(UiUpdate::Call(None));
            }
            639 => {
                assert!(mini().is_none() && !b.get_calling());
                b.invoke_open_chat("demo-2".into());
            }
            // Who reacted, and the pack of a sticker.
            640 => {
                let rows = b.get_rows();
                let row = rows.iter().position(|r| !r.reactions.is_empty());
                let row = row.expect("a reaction") as i32;
                b.invoke_react(row, "❤️".into());
                b.invoke_open_reactions(row);
            }
            641 => {
                assert!(b.get_votes_open() && b.get_votes_reactions());
                let rows: Vec<_> = b.get_votes().iter().collect();
                assert_eq!(rows.iter().filter(|r| r.id.is_empty()).count(), 2);
                assert!(rows.iter().any(|r| r.own && r.name == "Kamu"));
                save(&w, dir.join("640-reactions.ppm"));
                b.invoke_unreact();
            }
            642 => {
                // The list follows.
                assert!(b.get_votes_open() && !b.get_votes().iter().any(|r| r.own));
                type_text(&w, "\u{1b}");
                assert!(!b.get_votes_open());
                let sticker = b.get_rows().iter().find(|r| r.media == 5).unwrap();
                b.set_sticker_shown(sticker);
                b.set_sticker_open(true);
            }
            643 => {
                assert_eq!(b.get_pack_state(), 1);
                assert!(!b.get_pack_name().is_empty() && b.get_pack().row_count() > 1);
                save(&w, dir.join("641-sticker-pack.ppm"));
                w.window().set_size(LogicalSize::new(400., 480.));
            }
            644 => {
                save(&w, dir.join("642-sticker-pack-small.ppm"));
                type_text(&w, "\u{1b}");
                assert!(!b.get_sticker_open());
                w.window().set_size(LogicalSize::new(1080., 720.));
                b.set_in_front(false);
                b.set_error("Tersimpan: C:\\Users\\Kamu\\Downloads\\WhatsApp Image.jpeg".into());
            }
            645 => save(&w, dir.join("643-message.ppm")),
            // Nobody has seen it yet.
            651 => {
                assert_ne!(b.get_error(), "");
                b.set_in_front(true);
            }
            653 => assert_ne!(b.get_error(), "", "a few seconds"),
            659 => {
                assert_eq!(b.get_error(), "", "it goes by itself");
                b.set_connection(walrust::ui_bridge::ui::Connection::LoggedOut);
                // As long as a real one.
                tell(UiUpdate::PairingQr(format!("2@{}", "Walrus7/".repeat(28))));
            }
            660 => {
                save(&w, dir.join("644-code.ppm"));
                w.window().set_size(LogicalSize::new(400., 560.));
            }
            661 => {
                save(&w, dir.join("645-code-small.ppm"));
                w.window().set_size(LogicalSize::new(1080., 720.));
                b.set_connection(walrust::ui_bridge::ui::Connection::Online);
                b.invoke_open_chat("demo-5".into());
            }
            // A call that was missed, on a card that calls back.
            662 => {
                let rows = b.get_rows();
                let at = rows.iter().position(|r| r.media == 8).expect("a call");
                let row = rows.row_data(at).unwrap();
                assert!(row.sounds && !row.has_text, "it was one with video");
                w.invoke_scroll_to_top(at.saturating_sub(2) as i32);
            }
            663 => {
                save(&w, dir.join("650-missed-call.ppm"));
                // The question is above the chats, not above the calls.
                b.invoke_set_filter(0);
                b.invoke_open_chat("demo-2".into());
                assert!(!b.get_asks_stars(), "the demo is not asked");
                b.set_asks_stars(true);
            }
            664 => {
                b.invoke_send("> Besok jadi?\nJadi. Tolong bawa:\n- air minum\n- kabel\n\n1. Kumpul jam 7\n2. Berangkat".into());
                let went_on = b.invoke_list_break("- air".into(), 5);
                assert_eq!((went_on.as_str(), b.invoke_list_cursor("- air".into(), 5)), ("- air\n- ", 8));
                assert_eq!(b.invoke_list_cursor("air".into(), 3), -1);
            }
            665 => {
                save(&w, dir.join("650-stars.ppm"));
                let names = vec!["Rani".into(), "Bagas".into()];
                tell(UiUpdate::Typing { chat: "demo-2".into(), names });
            }
            666 => {
                assert_eq!(b.get_typists().row_count(), 2);
                save(&w, dir.join("651-lists-and-typing.ppm"));
                tell(UiUpdate::Typing { chat: "demo-2".into(), names: vec![] });
                assert_eq!(b.get_changes().row_count(), 0, "not read before it is looked at");
                b.invoke_open_settings();
                b.set_settings_page(8);
            }
            667 => {
                assert!(b.get_changes().row_count() > 10);
                save(&w, dir.join("652-about.ppm"));
                b.set_settings_page(10);
            }
            668 => {
                save(&w, dir.join("653-call-settings.ppm"));
                let mut new = b.get_settings();
                assert!(!new.less_echo);
                (new.less_echo, new.shown_in) = (true, 5);
                b.invoke_change_settings(new);
                b.set_settings_page(6);
            }
            669 => {
                assert!(b.get_settings().less_echo);
                save(&w, dir.join("654-chinese.ppm"));
                let mut new = b.get_settings();
                (new.less_echo, new.shown_in) = (false, 1);
                b.invoke_change_settings(new);
                b.invoke_close_settings();
                assert_eq!(b.get_changes().row_count(), 0);
                // The daily look finds a newer version, while somebody writes.
                let id = b.get_current_id();
                assert!(!id.is_empty());
                w.invoke_set_composer("Sebentar".into());
                assert!(!b.get_update_popup());
                tell(UiUpdate::Update(Update::Found(Release {
                    version: "9.9.9".into(),
                    notes: "- Telepon grup lebih lancar\n- Foto tidak muncul dua kali lagi".into(),
                    ..Release::default()
                })));
            }
            670 => {
                assert!(b.get_update_popup());
                save(&w, dir.join("655-update-waits.ppm"));
                w.invoke_set_composer("".into());
            }
            671 => {
                save(&w, dir.join("656-update.ppm"));
                w.window().set_size(LogicalSize::new(420., 700.));
            }
            672 => {
                save(&w, dir.join("657-update-small.ppm"));
                b.invoke_install_update();
            }
            673 => {
                assert_eq!(b.get_update_state(), 5);
                save(&w, dir.join("658-update-ready.ppm"));
                w.window().set_size(LogicalSize::new(1080., 720.));
                b.set_update_popup(false);
            }
            674 => {
                // The question for stars is still there, and has to wait.
                assert!(b.get_asks_stars());
                save(&w, dir.join("659-update-bar.ppm"));
                b.invoke_stars_answered();
                assert!(!b.get_asks_stars());
                b.invoke_open_chat("demo-7".into());
                b.invoke_open_info();
            }
            675 => {
                assert!(b.get_info_business() && b.get_info_facts().row_count() == 5);
                assert!(b.get_info_catalog().starts_with("https://wa.me/c/"));
                save(&w, dir.join("660-business.ppm"));
                let mut new = b.get_settings();
                new.shown_in = 2;
                b.invoke_change_settings(new);
                b.invoke_open_chat("demo-1".into());
                b.invoke_open_info();
            }
            676 => {
                assert!(!b.get_info_business() && b.get_info_facts().row_count() == 0);
                save(&w, dir.join("661-no-business.ppm"));
                b.invoke_open_chat("demo-7".into());
                b.invoke_open_info();
                w.window().set_size(LogicalSize::new(420., 700.));
            }
            677 => save(&w, dir.join("662-business-small.ppm")),
            606 | 609 | 612 | 646..=650 | 652 | 654..=658 => {}
            424 | 425 | 427 | 432 | 436 | 438 | 450 | 452 | 453 | 458 => {}
            _ => slint::quit_event_loop().expect("event loop is running"),
        }
        if began.elapsed() > Duration::from_millis(900) {
            println!("step {step} took {:?}", began.elapsed());
        }
        next = Instant::now() + Duration::from_millis(600);
    });
    app.run(false)?;
    Ok(())
}
