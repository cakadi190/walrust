//! What every click and key of the window does.
use super::actions::Away;
use super::more::Ask;
use super::*;
use crate::lang::t;
use crate::say;

pub(super) fn connect(window: &AppWindow, state: &Rc<RefCell<State>>) {
    let bridge = window.global::<Bridge>();
    macro_rules! on {
        ($register:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {{
            let state = state.clone();
            bridge.$register(move |$($arg),*| { let $s = &mut *state.borrow_mut(); $body });
        }};
    }
    // For what the window tells by itself when a property changes. That can happen in the
    // middle of anything, such as while the small window is made, and then has to wait.
    macro_rules! on_change {
        ($register:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {{
            let state = state.clone();
            bridge.$register(move |$($arg),*| {
                let work = move |$s: &mut State| $body;
                if let Ok(mut state) = state.try_borrow_mut() {
                    return work(&mut state);
                }
                let state = state.clone();
                let later = move || work(&mut state.borrow_mut());
                slint::Timer::single_shot(std::time::Duration::ZERO, later);
            });
        }};
    }
    on!(on_wake, |s| s.drain());
    on!(on_open_chat, |s, id| s.open(id.as_str(), None));
    on!(on_open_result, |s, i| {
        if let Some(m) = s.results.get(i as usize) {
            let (chat, target) = (m.key.chat.clone(), m.cursor);
            s.open(&chat, Some(target));
        }
    });
    on!(on_close_chat, |s| {
        if !s.keeps_unsent(Away::Nowhere) {
            s.close_chat();
        }
    });
    on!(on_stay, |s| s.away = None);
    on!(on_open_settings, |s| s.open_settings());
    on!(on_close_settings, |s| {
        s.bridge(|b| {
            b.set_settings_open(false);
            b.set_changes(ModelRc::default());
        });
        s.focus_back();
    });
    on!(on_look_at_changes, |s| s.show_changes());
    on!(on_change_settings, |s, new| {
        // Transparency is of no use here.
        let accent = new.accent.as_argb_encoded() & 0xff_ffff;
        s.use_settings(model::Settings {
            theme: model::Theme::from_i64(new.theme.into()),
            notify: new.notify,
            preview: new.preview,
            enter_sends: new.enter_sends,
            keep_running: new.keep_running,
            text_size: new.text_size as u32,
            wallpaper: new.wallpaper,
            doodles: new.doodles,
            accent,
            language: new.language,
            shown_in: new.shown_in,
            lock_after: new.lock_after as u32,
            sidebar: new.sidebar.clamp(240, 900) as u32,
            check_updates: new.check_updates,
            own_emoji: new.own_emoji,
            font: new.font,
            tray: new.tray,
            blink: new.blink,
            zoom: new.zoom as u32,
            cards: new.cards,
            quality: new.quality,
            auto_photos: new.auto_photos,
            auto_audio: new.auto_audio,
            auto_videos: new.auto_videos,
            auto_documents: new.auto_documents,
            camera: new.camera,
            location: new.location,
            microphone: new.microphone,
            peek: new.peek,
            private_view: new.private_view,
            sound: new.sound,
            mic: new.mic,
            speaker: new.speaker,
            webcam: new.webcam,
            voice_calls: new.voice_calls,
            video_calls: new.video_calls,
            mini: new.mini,
            less_echo: new.less_echo,
        });
    });
    on!(on_theme_code, |s| crate::look::code(&s.settings).into());
    on!(on_use_theme, |s, text| {
        let found = crate::look::apply(&text, &s.settings);
        match found {
            Some(new) => s.use_settings(new),
            None => s.error("Kode ini tidak dikenal. Contoh: #1DAA61 atau walrust-1DAA61-0-0-1"),
        }
        found.is_some()
    });
    on!(on_pick_wallpaper, |s| {
        s.new_wallpaper = true;
        s.pick_image(|file| Command::Wallpaper(Some(file)));
    });
    on!(on_save_ai_key, |s, key| {
        let key = key.trim();
        if key.is_empty() {
            s.error("Tempel dulu API key-nya.");
        } else {
            s.send(Command::SaveAiKey(model::Secret(key.into())));
        }
    });
    on!(on_forget_ai_key, |s| s
        .send(Command::SaveAiKey(model::Secret(String::new()))));
    on!(on_translate, |s, row| s.ask_ai(row, model::Wish::Translate));
    on!(on_shorten, |s, row| s.ask_ai(row, model::Wish::Shorten));
    on!(on_transcribe, |s, row| s
        .ask_ai(row, model::Wish::Transcribe));
    on!(on_open_digest, |s| s.open_digest());
    on!(on_digest, |s, count| {
        s.digest(count, model::Span::Newest(count as u32));
    });
    on!(on_digest_between, |s, from, at, to, until| {
        s.digest_between([&from, &at, &to, &until]);
    });
    on!(on_digest_selected, |s| {
        let rows: Vec<_> = s.selected().map(|m| m.cursor.row).collect();
        if s.digest(-1, model::Span::Rows(rows)) {
            s.stop_select();
        }
    });
    on!(on_emoji_query, |s, query, tab| {
        let tab = usize::try_from(tab).unwrap_or(0);
        s.show_emoji(&query, tab);
    });
    on!(on_use_emoji, |s, emoji| s.use_emoji(&emoji));
    on!(on_pick_emoji_font, |s| s.pick_emoji_font());
    on!(on_load_stickers, |s| s.send(Command::LoadStickers));
    on!(on_find_sticker, |s, text| {
        s.sticker_query = text.trim().into();
        s.show_shelf();
    });
    on!(on_show_sticker_part, |s, part| {
        s.bridge(|b| b.set_sticker_part(part));
        s.show_shelf();
    });
    on!(on_send_sticker, |s, row| s.send_sticker(row));
    on!(on_keep_sticker, |s, row, on| s.send(Command::KeepSticker {
        row: row.into(),
        on,
    }));
    on!(on_play_sticker, |s, row| s.play_sticker(row.into()));
    on!(on_look_for_pack, |s, row| s.look_for_pack(row.into()));
    on!(on_open_maker, |s| s.open_maker());
    on!(on_close_maker, |s| s.close_maker());
    on!(on_pick_maker_file, |s| s.pick_for_maker(false));
    on!(on_pick_maker_sound, |s| s.pick_for_maker(true));
    on!(on_drop_maker_sound, |s| {
        if let Some(maker) = &mut s.maker {
            maker.sound = None;
        }
        s.show_maker(-1);
    });
    on!(on_cut_maker, |s, cut| s.cut_maker(cut));
    on!(on_finish_maker, |s, send| s.finish_maker(send));
    on!(on_look_for_update, |s| s.look_for_update(true));
    on!(on_install_update, |s| s.install_update());
    on!(on_stars_answered, |s| {
        s.bridge(|b| b.set_asks_stars(false));
        crate::invite::done();
    });
    on!(on_switch_account, |s, id| {
        let id = u32::try_from(id).unwrap_or(0);
        s.change_account(Some(id));
    });
    on!(on_add_account, |s| s.change_account(None));
    on!(on_account_picked, |s, action| {
        if action == "add" {
            s.change_account(None);
        } else if let Some(id) = action.strip_prefix("switch:") {
            s.change_account(Some(id.parse().unwrap_or(0)));
        } else if let Some(w) = s.window.upgrade() {
            let w = w.as_weak();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Some(w) = w.upgrade() {
                    let b = w.global::<Bridge>();
                    b.invoke_open_settings();
                    b.set_settings_page(0);
                }
            });
        }
    });
    on!(on_restart, |s| {
        s.restart.set(true);
        let _ = slint::quit_event_loop();
    });
    on!(on_open_camera, |s| s.with_permission(Ask::Camera));
    on!(on_allow, |s, yes| s.answered(yes));
    on!(on_close_camera, |s| s.close_camera());
    on!(on_take_photo, |s| s.take_photo());
    on!(on_open_place, |s| s.with_permission(Ask::Place));
    on!(on_close_place, |s| s.close_place());
    on!(on_find_place, |s| match s.settings.location {
        true => s.find_place(),
        false => s.with_permission(Ask::Place),
    });
    on!(on_search_place, |s, text| s.search_place(&text));
    on!(on_near_place, |s| s.near_place());
    on!(on_pick_spot, |s, i| s.pick_spot(i as usize));
    on!(on_drag_map, |s, right, down| s.drag_map(right, down));
    on!(on_zoom_map, |s, delta| s.zoom_map(delta));
    on!(on_open_event, |s| s.open_event());
    on!(on_close_event, |s| {
        s.bridge(|b| b.set_making_event(false));
        s.focus_back();
    });
    on!(on_make_event, |s, name, about, place, date, time| {
        let meeting = model::Meeting {
            name: name.trim().into(),
            about: about.trim().into(),
            place: place.trim().into(),
            starts: 0,
        };
        s.make_event(meeting, &date, &time);
    });
    on!(on_viewer_do, |s, action| s.viewer_do(&action));
    on!(on_open_stars, |s, chat| s.open_stars(&chat));
    on!(on_open_members, |s| {
        s.show_members("");
        s.bridge(|b| b.set_members_open(true));
    });
    on!(on_close_members, |s| {
        s.bridge(|b| b.set_members_open(false));
        s.focus_back();
    });
    on!(on_find_member, |s, query| s.show_members(&query));
    on!(on_open_community_sheet, |s, id| s.open_community_sheet(&id));
    on!(on_close_community_sheet, |s| {
        s.bridge(|b| b.set_community_sheet(false));
        s.focus_back();
    });
    on!(on_open_branch, |s| s.open_branch());
    on!(on_send_place, |s, name| s.send_place(&name));
    on!(on_open_community, |s, id| s.open_community(&id));
    on!(on_toggle_community, |s, id| {
        if !s.open_communities.remove(id.as_str()) {
            s.open_communities.insert(id.into());
        }
        s.show_chats();
    });
    on!(on_close_community, |s| {
        s.bridge(|b| b.set_community_open(false));
        s.focus_back();
    });
    on!(on_join_branch, |s, id| {
        let community = s.window.upgrade();
        let community = community.map(|w| w.global::<Bridge>().get_community_id());
        s.send(Command::JoinBranch {
            community: community.unwrap_or_default().into(),
            id: id.into(),
        });
    });
    on!(on_make_community, |s, name, about| {
        if name.trim().is_empty() {
            return s.error("Tulis dulu nama komunitasnya.");
        }
        s.bridge(|b| b.set_making_community(false));
        s.send(Command::CreateCommunity {
            name: name.trim().into(),
            about: about.trim().into(),
        });
        s.focus_back();
    });
    on!(on_start_select, |s, row| {
        s.selecting = true;
        s.toggle_select(row);
    });
    on!(on_toggle_select, |s, row| s.toggle_select(row));
    on!(on_stop_select, |s| {
        s.stop_select();
        s.focus_back();
    });
    on!(on_copy_selected, |s| {
        let name = s
            .window
            .upgrade()
            .map(|w| w.global::<Bridge>().get_me_name());
        let name = name.filter(|n| !n.is_empty());
        let me = name.map_or_else(|| t("Kamu").into(), String::from);
        let chosen: Vec<_> = s.selected().collect();
        let text = view::transcript(&chosen, &me, &chrono::Local::now());
        s.stop_select();
        s.focus_back();
        text.into()
    });
    on!(on_forward_selected, |s| {
        let can = |m: &&Message| m.kind != model::Kind::Poll;
        let sources: Vec<_> = s.selected().filter(can).map(|m| m.key.clone()).collect();
        if sources.is_empty() {
            return s.error("Polling tidak bisa diteruskan.");
        }
        s.stop_select();
        s.start_forward(sources);
    });
    on!(on_star_selected, |s| {
        let targets: Vec<_> = s.selected().map(|m| (m.key.clone(), m.starred)).collect();
        // With some still without a star, all get one.
        let on = targets.iter().any(|t| !t.1);
        for (target, _) in targets.into_iter().filter(|t| t.1 != on) {
            s.send(Command::Star { target, on });
        }
        s.stop_select();
        s.focus_back();
    });
    on!(on_delete_selected, |s| {
        let targets: Vec<_> = s.selected().map(|m| m.key.clone()).collect();
        for target in targets {
            s.send(Command::DeleteForMe { target });
        }
        s.stop_select();
        s.focus_back();
    });
    on!(on_open_find, |s| {
        s.find = Some(String::new());
        s.show_found();
    });
    on!(on_close_find, |s| {
        s.close_find();
        s.focus_back();
    });
    on!(on_find, |s, text| {
        let query = text.trim().to_string();
        s.found.clear();
        s.found_at = 0;
        s.show_found();
        if !query.is_empty() {
            s.send(Command::Search {
                chat: Some(s.current.clone()),
                query: query.clone(),
            });
        }
        s.find = Some(query);
    });
    on!(on_find_step, |s, delta| s.find_step(delta));
    on!(on_open_story, |s, id| s.open_story(&id));
    on!(on_close_story, |s| s.close_story());
    on!(on_story_step, |s, delta| s.step_story(delta));
    on!(on_story_reply, |s, text| s.reply_story(&text));
    on!(on_story_delete, |s| s.delete_story());
    on!(on_story_retry, |s| s.retry_story());
    on!(on_story_outside, |s| s.play_story());
    on!(on_story_start, |s| s.load_film());
    on_change!(on_story_hold, |s, held| s.hold_film(held));
    on!(on_story_mute, |s, muted| s.mute_film(muted));
    on!(on_story_save, |s| s.save_story());
    on!(on_story_tick, |s| s.watch_film());
    on!(on_story_closed, |s| s.focus_back());
    on!(on_post_story, |s, text, paper, font| s
        .post_story(&text, paper, font));
    on!(on_pick_story_files, |s| s.pick_story_files());
    on!(on_story_file_step, |s, delta, caption| s
        .step_story_files(delta, &caption));
    on!(on_drop_story_files, |s| s.drop_story_files());
    on!(on_post_story_files, |s, caption| s
        .post_story_files(&caption));
    bridge.on_join(|text, cursor, added| {
        let mut text = text.to_string();
        let at = usize::try_from(cursor).unwrap_or(0).min(text.len());
        if text.is_char_boundary(at) {
            text.insert_str(at, &added);
        }
        text.into()
    });
    let at = |cursor: i32| usize::try_from(cursor).unwrap_or(0);
    bridge.on_code_offers(move |text, cursor| {
        let code = crate::emoji::code_at(&text, at(cursor)).filter(|c| !c.1);
        let found = code.map_or(vec![], |(range, _)| {
            crate::emoji::for_code(&text[range.start + 1..range.end])
        });
        let found: Vec<slint::SharedString> = found.into_iter().map(Into::into).collect();
        ModelRc::new(VecModel::from(found))
    });
    bridge.on_story_matches(|name, query| {
        let wanted = query.trim().to_lowercase();
        name.to_lowercase().contains(&wanted)
    });
    bridge.on_code_closed(move |text, cursor| {
        crate::emoji::closed_code(&text, at(cursor))
            .unwrap_or_default()
            .into()
    });
    bridge.on_code_put(move |text, cursor, emoji| {
        let mut text = text.to_string();
        if let Some((range, _)) = crate::emoji::code_at(&text, at(cursor)) {
            text.replace_range(range, &emoji);
        }
        text.into()
    });
    bridge.on_code_cursor(move |text, cursor, emoji| {
        let code = crate::emoji::code_at(&text, at(cursor));
        code.map_or(cursor, |(range, _)| (range.start + emoji.len()) as i32)
    });
    bridge.on_list_break(move |text, cursor| {
        let done = view::list_break(&text, at(cursor));
        done.map_or_else(|| text.clone(), |(new, _)| new.into())
    });
    bridge.on_list_cursor(move |text, cursor| {
        let done = view::list_break(&text, at(cursor));
        done.map_or(-1, |(_, cursor)| cursor as i32)
    });
    let own = state.clone();
    bridge.on_highlight(move |text, color| {
        let color = format!(
            "#{:02x}{:02x}{:02x}",
            color.red(),
            color.green(),
            color.blue()
        );
        // While the state is busy the names are left out for this once.
        let state = own.try_borrow();
        let names: Vec<&str> = state.as_ref().map_or_else(
            |_| vec![],
            |s| {
                let members = s.members.iter().flatten();
                let all = s.mentioned.iter().chain(members);
                all.map(|m| m.name.trim_start_matches('~')).collect()
            },
        );
        view::highlight(&text, &names, &color).unwrap_or_default()
    });
    bridge.on_menu_step(|rows, from, delta| {
        let rows: Vec<_> = rows.iter().collect();
        let usable = |i: &i32| !rows[*i as usize].line && !rows[*i as usize].hidden;
        let mut order: Vec<i32> = (0..rows.len() as i32).filter(usable).collect();
        if delta < 0 {
            order.reverse();
        }
        let next = order.iter().copied().find(|i| (i - from) * delta > 0);
        // Round to the other end.
        next.filter(|_| from >= 0)
            .or(order.first().copied())
            .unwrap_or(-1)
    });
    on!(on_change_autostart, |s, on| {
        if let Err(e) = crate::autostart::set(on) {
            s.error(&crate::say!(
                "Pengaturan {platform} tidak bisa diubah: {e}",
                platform = crate::lang::platform(),
                e
            ));
        }
        s.bridge(|b| b.set_autostart(crate::autostart::is_on()));
    });
    on!(on_check_silence, |s| s.check_silence());
    on!(on_try_notification, |s| s.try_notification());
    on!(on_open_notification_settings, |s| {
        if open_notification_settings().is_err() {
            s.error(&crate::say!(
                "Pengaturan {platform} tidak bisa dibuka.",
                platform = crate::lang::platform()
            ));
        }
    });
    on!(on_view_avatar, |s| s.view_avatar());
    on!(on_insert, |s, text, cursor, added| {
        let mut text = text.to_string();
        let at = usize::try_from(cursor).unwrap_or(0).min(text.len());
        if !text.is_char_boundary(at) {
            return;
        }
        text.insert_str(at, &added);
        let cursor = (at + added.len()) as i32;
        if let Some(w) = s.window.upgrade() {
            w.invoke_set_composer_at(text.as_str().into(), cursor);
        }
        s.written(&text, cursor);
    });
    on!(on_paste, |s| {
        let editing = matches!(s.compose, Compose::Edit(_));
        let found = if editing { None } else { media::paste() };
        let any = found.is_some();
        if let Some(files) = found {
            s.picked(files, true);
        }
        any
    });
    on!(on_set_filter, |s, filter| s.choose_filter(filter));
    on!(on_open_folder, |s| s.open_folder(None));
    on!(on_leave_folder_alone, |s| s.leave_folder_alone());
    on!(on_lock_chat, |s, id, on| s.lock_chat(&id, on));
    on!(on_chat_action, |s, id, name| {
        if let Some(action) = chat_action(&name) {
            s.send(Command::Chat {
                chat: id.into(),
                action,
            });
        }
    });
    on!(on_star, |s, row| {
        // With some of an album still without a star, all get one.
        let on = s.all_at(row).iter().any(|m| !m.starred);
        for m in s.all_at(row).iter().filter(|m| m.starred != on) {
            let target = m.key.clone();
            s.send(Command::Star { target, on });
        }
    });
    on!(on_member_action, |s, id, action| {
        use model::ChatAction as A;
        let id = id.to_string();
        let action = match action.as_str() {
            "promote" => A::Admin(id, true),
            "demote" => A::Admin(id, false),
            "remove" => A::Remove(id),
            _ => {
                s.bridge(|b| b.set_info_open(false));
                return s.write_to(&id);
            }
        };
        s.act(action);
    });
    on!(on_open_rules, |s| {
        s.send(Command::LoadRequests {
            chat: s.current.clone(),
        });
        s.bridge(|b| b.set_rules_open(true));
    });
    on!(on_close_rules, |s| {
        s.bridge(|b| b.set_rules_open(false));
        s.focus_back();
    });
    on!(on_set_rule, |s, rule, on| {
        let rule = match rule {
            0 => model::Rule::Locked,
            1 => model::Rule::Quiet,
            2 => model::Rule::Approval,
            _ => model::Rule::Open,
        };
        s.act(model::ChatAction::Rule(rule, on));
    });
    on!(on_admit, |s, id, on| s
        .act(model::ChatAction::Admit(id.into(), on)));
    on!(on_rename, |s, name| {
        let name = name.trim();
        if !name.is_empty() && s.chat().is_some_and(|c| c.name != name) {
            s.act(model::ChatAction::Rename(name.into()));
        }
    });
    on!(on_describe, |s, about| s
        .act(model::ChatAction::Describe(about.trim().into())));
    on!(on_set_timer, |s, seconds| {
        s.bridge(|b| b.set_info_timer(seconds));
        s.act(model::ChatAction::Timer(seconds as u32));
    });
    on!(on_copy_invite, |s| s.send(Command::LoadInvite {
        chat: s.current.clone(),
    }));
    on!(on_leave_group, |s| {
        s.bridge(|b| b.set_info_open(false));
        s.act(model::ChatAction::Leave);
        s.focus_back();
    });
    on!(on_open_shared, |s| s.bridge(|b| b.set_shared_open(true)));
    on!(on_close_shared, |s, back| s.close_shared(back));
    on!(on_open_shared_media, |s, i, in_chat| s
        .open_shared_media(i as usize, in_chat));
    on!(on_open_person, |s, id, name| s.open_person(&id, &name));
    on!(on_story_react, |s, emoji| s.react_story(&emoji));
    on!(on_toggle_favorite, |s, id| s.toggle_favorite(&id));
    on!(on_export_chat, |s, id| s.export_chat(id.into()));
    on!(on_view_photo_of, |s, id, name| s
        .view_photo_of(id.into(), &name));
    on!(on_open_contact_form, |s, id, name| s.bridge(|b| {
        b.set_contact_id(id);
        b.set_contact_name(name);
        b.set_contact_open(true);
    }));
    on!(on_close_contact_form, |s| {
        s.bridge(|b| b.set_contact_open(false));
        s.focus_back();
    });
    on!(on_save_contact, |s, who, first, last, on_phone| {
        s.send(Command::SaveContact {
            who: who.into(),
            first: first.into(),
            last: last.into(),
            on_phone,
        });
    });
    on!(on_forget_contact, |s, id| s
        .send(Command::ForgetContact(id.into())));
    on!(on_open_code, |s, id, name| {
        s.bridge(|b| {
            b.set_code_id(id.clone());
            b.set_code_name(name);
            b.set_code_state(0);
        });
        s.send(Command::SecurityCode(id.into()));
    });
    on!(on_close_code, |s| {
        s.bridge(|b| b.set_code_id(Default::default()));
        s.focus_back();
    });
    on!(on_open_meta, |s| {
        s.start_for = 0;
        s.send(Command::StartMeta);
    });
    on!(on_start_call, |s, id, video| {
        if !s.may_call(video) {
            return;
        }
        if s.is_group_chat(&id) {
            s.start_group_call(&id, video);
        } else {
            s.with_permission(Ask::Call(id.into(), video));
        }
    });
    on!(on_call_many, |s, video| {
        if s.may_call(video) {
            s.start_picking(Purpose::CallMany(video));
        }
    });
    on!(on_call_more, |s| s.call_more());
    on_change!(on_call_watched, |s, on| s.call_watched(on));
    on_change!(on_fit_tiles, |s, count| s.fit_tiles(count));
    on!(on_turn_tiles, |s, by| s.turn_tiles(by));
    on!(on_enlarge, |s, id| s.enlarge(&id));
    on!(on_let_in, |s, id, yes| s.send(Command::Admit {
        who: id.into(),
        yes
    }));
    on!(on_set_approval, |s, on| s.send(Command::Approval(on)));
    on!(on_ring_again, |s, id| s.send(Command::RingAgain(id.into())));
    on!(on_set_volume, |s, id, percent| s.send(Command::Volume {
        who: id.into(),
        percent: u32::try_from(percent).unwrap_or(0),
    }));
    on!(on_raise_hand, |s, on| s.send(Command::RaiseHand(on)));
    on!(on_react_in_call, |s, emoji| s
        .send(Command::ReactInCall(emoji.into())));
    on!(on_look_for_screens, |s| s.send(Command::LookForScreens));
    on!(on_share_screen, |s, index| s.share_screen(index));
    on!(on_make_call_link, |s, video| s.make_call_link(video));
    on!(on_link_into_chat, |s, link| s.link_into_chat(&link));
    on!(on_join_link, |s, link, camera| s.join_link(&link, camera));
    on!(on_look_for_devices, |s| s.look_for_devices());
    on!(on_choose_device, |s, kind, id| s.choose_device(kind, id));
    on!(on_open_mini, |s| s.ask_for_mini());
    on!(on_leave_mini_for, |s, what| {
        s.leave_mini();
        s.bridge(|b| match what {
            0 => b.set_devices_open(true),
            1 => b.set_screens_open(true),
            _ => {}
        });
    });
    let window = state.borrow().window.clone();
    bridge.on_window_drag(move || {
        if let Some(w) = window.upgrade() {
            w.window().with_winit_window(|w| w.drag_window().ok());
            super::mini::let_go(&w);
        }
    });
    let window = state.borrow().window.clone();
    bridge.on_window_resize(move |side| {
        use slint::winit_030::winit::window::ResizeDirection::*;
        let sides = [
            North, NorthEast, East, SouthEast, South, SouthWest, West, NorthWest,
        ];
        if let (Some(w), Some(side)) = (window.upgrade(), sides.get(at(side))) {
            w.window()
                .with_winit_window(|w| w.drag_resize_window(*side).ok());
            super::mini::let_go(&w);
        }
    });
    let window = state.borrow().window.clone();
    bridge.on_window_minimize(move || {
        if let Some(w) = window.upgrade() {
            w.window().set_minimized(true);
        }
    });
    let window = state.borrow().window.clone();
    bridge.on_window_maximize(move || {
        if let Some(w) = window.upgrade() {
            // The window itself is asked: the desktop may have maximised it.
            let large = w.window().with_winit_window(|w| !w.is_maximized());
            let large = large.unwrap_or_else(|| !w.window().is_maximized());
            // Told to both, so that neither keeps what was before.
            w.window().set_maximized(large);
            w.window().with_winit_window(|w| w.set_maximized(large));
            w.global::<Bridge>().set_window_large(large);
        }
    });
    let window = state.borrow().window.clone();
    bridge.on_window_close(move || {
        // As if the desktop had closed it: it may stay in the tray.
        if let Some(w) = window.upgrade() {
            w.window()
                .dispatch_event(slint::platform::WindowEvent::CloseRequested);
        }
    });
    on!(on_answer_call, |s, camera| {
        if let Some((call, _)) = s.rings.last().cloned() {
            s.with_permission(Ask::Answer(call, camera));
        }
    });
    on!(on_film, |s, on| match on {
        true => s.with_permission(Ask::Film(false)),
        false => s.send(Command::Film(false)),
    });
    on!(on_answer_video, |s, how| match how {
        2 => s.with_permission(Ask::Film(true)),
        1 => s.send(Command::AnswerVideo(Some(false))),
        _ => s.send(Command::AnswerVideo(None)),
    });
    on!(on_end_call, |s| s.end_call());
    on!(on_mute_call, |s, on| s.send(Command::MuteCall(on)));
    on!(on_lock, |s| s.lock());
    on!(on_unlock, |s, word| s.try_unlock(&word));
    on!(on_open_lock_form, |s, kind| s.open_lock_form(kind));
    on!(on_close_lock_form, |s| s.close_lock_form());
    on!(on_save_lock, |s, old, new, same| {
        s.save_lock(&old, &new, &same);
    });
    on!(on_open_pick, |s, new_group| {
        s.start_picking(match new_group {
            true => Purpose::NewGroup,
            false => Purpose::AddTo(s.current.clone()),
        });
    });
    on!(on_open_contacts, |s| s
        .start_picking(Purpose::Contacts(s.current.clone())));
    on!(on_pick_query, |s, query| {
        match &s.picking {
            Some(p) if p.purpose.group().is_some() => s.find_member(Some(&query)),
            Some(_) => s.find_people(&query),
            None => {}
        }
    });
    on!(on_pick_toggle, |s, id| s.pick_toggle(&id));
    on!(on_pick_everybody, |s| s.pick_everybody());
    on!(on_pick_done, |s, name| {
        let Some(p) = s.picking.take() else { return };
        s.show_picking();
        s.focus_back();
        let ids = || p.picked.iter().map(|m| m.address.clone()).collect();
        s.send(match p.purpose {
            Purpose::NewGroup => Command::CreateGroup {
                name: name.trim().into(),
                people: ids(),
            },
            Purpose::Branch(community) => Command::AddBranch {
                community,
                name: name.trim().into(),
                people: ids(),
            },
            Purpose::AddTo(chat) => Command::Chat {
                chat,
                action: model::ChatAction::Add(ids()),
            },
            Purpose::Contacts(chat) => Command::SendContacts {
                chat,
                people: p.picked,
            },
            Purpose::CallGroup(chat, video) => {
                return s.with_permission(Ask::CallGroup(Some(chat), ids(), video));
            }
            Purpose::CallMany(video) => {
                return s.with_permission(Ask::CallGroup(None, ids(), video));
            }
            Purpose::CallMore(_) => return s.send(Command::CallMore(ids())),
        });
        s.scroll_to_end = true;
    });
    on!(on_close_pick, |s| {
        s.picking = None;
        s.show_picking();
        s.focus_back();
    });
    on!(on_make_poll, |s, question, options, many| {
        match view::poll_options(&question, &options) {
            Ok(options) => {
                s.send(Command::CreatePoll {
                    chat: s.current.clone(),
                    question: question.trim().into(),
                    options,
                    many,
                });
                s.bridge(|b| b.set_making_poll(false));
                s.scroll_to_end = true;
                s.focus_back();
            }
            Err(problem) => s.error(problem),
        }
    });
    // Told by the page as it appears.
    on_change!(on_reset_poll, |s| s.bridge(|b| {
        let two = vec![slint::SharedString::default(); 2];
        b.set_poll_choices(ModelRc::new(VecModel::from(two)));
    }));
    on!(on_add_poll_choice, |s| s.bridge(|b| {
        with_choices(&b, |c| c.push(slint::SharedString::default()));
    }));
    on!(on_remove_poll_choice, |s, i| s.bridge(|b| {
        with_choices(&b, |c| {
            if let Some(i) = usize::try_from(i).ok().filter(|&i| i < c.row_count()) {
                c.remove(i);
            }
        });
    }));
    on!(on_edit_poll_choice, |s, i, text| s.bridge(|b| {
        with_choices(&b, |c| c.set_row_data(i as usize, text));
    }));
    let window = state.borrow().window.clone();
    bridge.on_poll_text(move || {
        let lines = window.upgrade().map(|w| {
            let choices = w.global::<ui::Bridge>().get_poll_choices();
            choices.iter().collect::<Vec<_>>().join("\n")
        });
        lines.unwrap_or_default().into()
    });
    on!(on_vote, |s, row, option| s.vote(row, option));
    on!(on_open_votes, |s, row| s.open_votes(row));
    on!(on_open_reactions, |s, row| s.open_reactions(row));
    on!(on_unreact, |s| {
        if let Some((target, _)) = s.reactions_of.clone() {
            let emoji = String::new();
            s.send(Command::React { target, emoji });
        }
    });
    on!(on_close_votes, |s| {
        (s.votes_of, s.reactions_of) = (None, None);
        s.show_votes();
        s.focus_back();
    });
    on!(on_open_pinned, |s| {
        let pinned = s.chat().and_then(|c| c.pinned_message.clone());
        if let Some(p) = pinned {
            s.open(&p.key.chat, Some(p.cursor));
        }
    });
    on!(on_open_quote, |s, row| {
        let found = s.at(row).and_then(|m| {
            // A status is not among the messages of the chat.
            let quote = m.quote.as_ref().filter(|q| q.row != 0 && !q.status)?;
            let cursor = model::Cursor {
                timestamp: quote.timestamp,
                row: quote.row,
            };
            Some((m.key.chat.clone(), cursor))
        });
        if let Some((chat, cursor)) = found {
            s.open(&chat, Some(cursor));
        }
    });
    on!(on_unpin, |s| {
        let pinned = s.chat().and_then(|c| c.pinned_message.clone());
        if let Some(p) = pinned {
            s.send(Command::Pin {
                target: p.key,
                on: false,
            });
        }
    });
    on!(on_pin, |s, row| {
        if let Some(target) = s.at(row).map(|m| m.key.clone()) {
            s.send(Command::Pin { target, on: true });
        }
    });
    on!(on_save_name, |s, name| {
        let name = name.trim();
        if name.is_empty() {
            s.error("Nama tidak boleh kosong.");
        } else {
            s.send(Command::SaveName(name.into()));
        }
    });
    on!(on_save_about, |s, about| s
        .send(Command::SaveAbout(about.trim().into())));
    on!(on_pick_photo, |s, group| {
        let group = (!group.is_empty()).then(|| group.to_string());
        s.pick_image(move |file| Command::SavePhoto {
            group,
            file: Some(file),
        });
    });
    on!(on_remove_photo, |s, group| s.send(Command::SavePhoto {
        group: (!group.is_empty()).then(|| group.to_string()),
        file: None,
    }));
    on!(on_view_me, |s| s.view_me());
    on!(on_set_privacy, |s, i, audience| {
        if let Some(item) = s.privacy.get(i as usize) {
            let who = match audience {
                0 => model::Audience::Everyone,
                1 => model::Audience::Contacts,
                2 => return,
                _ => model::Audience::Nobody,
            };
            s.send(Command::SetPrivacy(*item, who));
        }
    });
    on!(on_unblock, |s, id| {
        s.send(Command::Chat {
            chat: id.into(),
            action: model::ChatAction::Block(false),
        });
        s.send(Command::LoadPrivacy);
    });
    bridge.on_is_link(|text| text.contains("whatsapp.com/") || text.contains("wa.me/"));
    on!(on_open_info, |s| s.open_info());
    on!(on_close_info, |s| s.close_info());
    on!(on_open_start, |s| s.open_start(0));
    on!(on_open_start_for, |s, what| s.open_start(what));
    on!(on_find_call, |s, query| {
        s.call_query = query.to_lowercase();
        s.show_calls();
    });
    on!(on_forget_favorite, |s, id| s.send(Command::Favorite {
        chat: id.into(),
        on: false
    }));
    on!(on_reconnect, |s| s.send(Command::Reconnect));
    on!(on_step_zoom, |s, by| s.step_zoom(by));
    on!(on_quick, |s, name| s.quick(&name));
    on!(on_fits, |_s, query, text| {
        let text = text.to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| text.contains(word))
    });
    on!(on_close_start, |s| {
        s.start_first = None;
        // Whoever is written to later must not be called instead.
        s.start_for = 0;
        s.bridge(|b| b.set_start_open(false));
        s.focus_back();
    });
    on!(on_start_query, |s, query| s.find_people(&query));
    on!(on_start_first, |s, text| {
        s.start_first = Some(text.trim().into());
        s.start_if_found();
    });
    on!(on_start_chat, |s, who| {
        if !s.opened_call_link(&who) {
            s.send(Command::StartChat { who: who.into() });
        }
    });
    on!(on_play, |s, row| s.play(row));
    on!(on_seek, |s, part| {
        if let Some((_, player)) = &s.player {
            let _ = player.seek(player.progress().1 * f64::from(part));
        }
        s.show_playing();
    });
    on!(on_next_speed, |s| {
        s.use_speed(match s.speed {
            1. => 1.5,
            1.5 => 2.,
            _ => 1.,
        });
    });
    on!(on_step_speed, |s, faster| {
        s.use_speed(match (s.speed, faster) {
            (1., true) | (2., false) => 1.5,
            (_, true) => 2.,
            (_, false) => 1.,
        });
    });
    on!(on_tick, |s| s.show_playing());
    on!(on_record, |s| s.with_permission(Ask::Record));
    on!(on_record_cancel, |s| {
        s.recorder = None;
        s.show_playing();
        s.focus_back();
        s.go_away();
    });
    on!(on_record_send, |s| s.send_voice());
    on!(on_step_chat, |s, delta| s.step(delta));
    on!(on_query_changed, |s, text| {
        s.query = text.trim().into();
        if s.query.is_empty() {
            s.results.clear();
            if s.filter == view::Filter::Starred {
                let chat = s.starred_in.clone();
                s.send(Command::LoadStarred { chat });
            }
        } else if s.filter != view::Filter::Locked {
            s.send(Command::Search {
                chat: None,
                query: s.query.clone(),
            });
        }
        s.show_chats();
    });
    on!(on_send, |s, text| s.submit(text.as_str()));
    on!(on_drop_card, |s| {
        s.send(Command::DropCard);
        s.bridge(|b| b.set_card_shape(0));
        s.focus_back();
    });
    on!(on_draft_changed, |s, text, cursor| s
        .written(text.as_str(), cursor));
    on!(on_pick_mention, |s, index, text, cursor| {
        s.pick_mention(index as usize, text.as_str(), cursor);
    });
    on!(on_close_mentions, |s| s.offer(vec![]));
    on!(on_next_tag, |s| s.next_tag());
    on_change!(on_tags_seen, |s| {
        s.tags.clear();
        s.show_tags();
    });
    on!(on_retry, |s, row| {
        let failed = |m: &&Message| m.status == model::Status::Failed;
        for m in s.all_at(row).iter().filter(failed) {
            let target = m.key.clone();
            s.send(Command::Retry { target });
        }
    });
    on!(on_forward, |s, row| {
        let sources: Vec<_> = s.all_at(row).iter().map(|m| m.key.clone()).collect();
        if !sources.is_empty() {
            s.start_forward(sources);
        }
    });
    on!(on_forward_query, |s, text| {
        if let Some(f) = &mut s.forward {
            f.query = text.into();
        }
        s.show_forward();
    });
    on!(on_forward_toggle, |s, id| {
        if let Some(f) = &mut s.forward {
            if let Some(i) = f.picked.iter().position(|c| c == id.as_str()) {
                f.picked.remove(i);
            } else if f.picked.len() < FORWARD_LIMIT {
                f.picked.push(id.into());
            } else {
                s.error("Pesan bisa diteruskan ke paling banyak 5 chat sekaligus.");
            }
        }
        s.show_forward();
    });
    on!(on_forward_send, |s| {
        if let Some(f) = s.forward.take() {
            s.send(Command::Forward {
                sources: f.sources,
                chats: f.picked,
            });
        }
        s.show_forward();
    });
    on!(on_forward_cancel, |s| {
        s.forward = None;
        s.show_forward();
    });
    on!(on_new_qr, |s| {
        s.bridge(|b| {
            b.set_qr_expired(false);
            b.set_has_qr(false);
        });
        s.send(Command::NewQr);
    });
    on!(on_link_number, |s, number| s.link_number(&number));
    on!(on_forget_link_code, |s| s.link_code_failed(""));
    on!(on_skip_sync, |s| s.now_ready());
    on!(on_retry_picture, |s, id| {
        s.pictures.borrow_mut().failed.remove(&id);
        s.stickers.borrow_mut().failed.remove(&id);
        s.pictures_changed();
    });
    on!(on_attach, |s, what| s.pick_files(what == 1, what == 2));
    on!(on_attach_files, |s, files| {
        s.picked(files.iter().map(|f| f.as_str().into()).collect(), true);
    });
    on!(on_detach, |s, i| {
        match usize::try_from(i) {
            Ok(i) if i < s.attachments.len() => {
                s.attachments.remove(i);
            }
            Ok(_) => {}
            // All of them.
            Err(_) => s.attachments.clear(),
        }
        s.show_attachments();
        if s.attachments.is_empty() {
            s.focus_back();
            s.go_away();
        }
    });
    on!(on_open_media, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            s.open_item(&m);
        }
    });
    on!(on_open_outside, |s, row| {
        if let Some(row) = s.at(row).map(|m| m.cursor.row) {
            s.send(Command::OpenFile { row });
        }
    });
    on!(on_open_item, |s, id| {
        let known = s.messages.iter().find(|m| m.cursor.row == i64::from(id));
        if let Some(m) = known.cloned() {
            s.open_item(&m);
        }
    });
    on!(on_close_paper, |s| s.close_paper());
    on!(on_save_paper, |s| {
        if let Some(m) = &s.reading {
            s.save_as(m);
        }
    });
    on!(on_paper_outside, |s| {
        if let Some(row) = s.reading.as_ref().map(|m| m.cursor.row) {
            s.send(Command::OpenFile { row });
        }
    });
    on!(on_close_film, |s| s.close_film());
    on!(on_toggle_film, |s| s.toggle_film());
    on!(on_seek_film, |s, part, by| s.seek_film(part, by));
    on!(on_change_film_volume, |s, volume| s.set_film_volume(volume));
    on!(on_show_film_full, |s, full| s.film_full(full));
    on!(on_film_tick, |s| s.tick_film());
    on_change!(on_film_fits, |s| s.fit_film());
    on!(on_save_film, |s| s.save_film());
    on!(on_film_outside, |s| s.film_outside());
    on!(on_unfold, |s, row| s.unfold(row));
    on!(on_save_media, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            s.save_as(&m);
        }
    });
    on!(on_keep_media, |s, row| s.keep_files(s.all_at(row)));
    on!(on_draw_place, |s, id| s
        .send(Command::DrawPlace { row: id.into() }));
    on_change!(on_hover_chat, |s, id, on, y| s.hover_chat(&id, on, y));
    on!(on_peek, |s, id| s.open_peek(&id, true));
    on_change!(on_peek_near_top, |s| s.older_peeked());
    on!(on_peek_mark, |s| s.mark_peeked());
    on!(on_open_peeked, |s| s.open_peeked());
    on!(on_close_peek, |s| s.close_peek());
    on!(on_save_viewed, |s| {
        if let Some(m) = s.viewed().cloned() {
            s.save_as(&m);
        }
    });
    on!(on_close_viewer, |s| s.close_viewer());
    on!(on_viewer_sharpen, |s| s.sharpen_viewer());
    on_change!(on_near_top, |s| {
        if !s.older_blocked
            && let Some(first) = s.messages.first()
        {
            s.older_blocked = true;
            s.send(Command::LoadMessages {
                chat: s.current.clone(),
                before: Some(first.cursor),
            });
        }
    });
    on!(on_copy, |s, row| s.at(row).map_or("".into(), |m| {
        let name = m.media.as_ref().map_or("", |f| &f.name);
        view::caption(&m.body, name).into()
    }));
    on!(on_copy_image, |s, row| {
        if let Some(m) = s.at(row) {
            let row = m.cursor.row;
            s.send(Command::CopyImage { row });
        }
    });
    on!(on_copy_item, |s, id| s
        .send(Command::CopyImage { row: i64::from(id) }));
    on_change!(on_reply, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            s.reply_to(&m);
        }
    });
    on!(on_edit, |s, row| {
        if let Some(m) = s.at(row).cloned() {
            s.edit(&m);
        }
    });
    on!(on_edit_last, |s| {
        let own = |m: &&Message| {
            let sent = m.status >= model::Status::Sent;
            m.key.from_me() && !m.revoked && m.kind == model::Kind::Text && sent
        };
        if let Some(m) = s.messages.iter().rev().find(own).cloned() {
            s.edit(&m);
        }
    });
    on!(on_ask_revoke, |s, row| s.to_revoke =
        s.at(row).map(|m| m.key.clone()));
    on!(on_delete_for_me, |s| {
        if let Some(target) = s.to_revoke.take() {
            s.send(Command::DeleteForMe { target });
        }
    });
    on!(on_revoke, |s| {
        if let Some(target) = s.to_revoke.take() {
            s.send(Command::Revoke { target });
        }
    });
    on!(on_react, |s, row, emoji| {
        if let Some(target) = s.at(row).map(|m| m.key.clone()) {
            s.send(Command::React {
                target,
                emoji: emoji.into(),
            });
        }
    });
    on!(on_cancel_mode, |s| s.leave_mode());
    on!(on_dismiss_error, |s| s.bridge(|b| b.set_error("".into())));
    on!(on_open_link, |s, url| {
        if let Some(id) = url.strip_prefix(view::MEMBER) {
            let mentions = s.messages.iter().flat_map(|m| &m.mentions);
            let name = mentions.clone().find(|m| m.address == id);
            let name = name.map_or(String::new(), |m| m.name.clone());
            return s.open_person(id, &name);
        }
        if s.opened_call_link(&url) {
            return;
        }
        // Message text is untrusted: never hand Windows anything but a web address.
        let web = url.starts_with("https://") || url.starts_with("http://");
        if web && let Err(e) = open::that_detached(url.as_str()) {
            s.error(&say!("Link tidak bisa dibuka: {e}", e));
        }
    });
    on!(on_log_out, |s| s.send(Command::LogOut));
}

/// The list of the choices of a new poll, to change it in place: the fields that stay keep
/// what is typed in them.
fn with_choices(b: &ui::Bridge, change: impl FnOnce(&VecModel<slint::SharedString>)) {
    let model = b.get_poll_choices();
    if let Some(choices) = model.as_any().downcast_ref() {
        change(choices);
    }
}

pub(super) fn person_row(p: Mention) -> ui::PersonRow {
    ui::PersonRow {
        initials: view::face(&p.name).into(),
        tint: view::tint(&p.address),
        number: view::number(&p.address).into(),
        name: p.name.into(),
        id: p.address.into(),
    }
}

pub(super) fn chat_action(name: &str) -> Option<model::ChatAction> {
    use model::ChatAction as A;
    let later = |hours: i64| chrono::Utc::now().timestamp() + hours * 3600;
    Some(match name {
        "pin" => A::Pin(true),
        "unpin" => A::Pin(false),
        "archive" => A::Archive(true),
        "unarchive" => A::Archive(false),
        "mute-hours" => A::Mute(later(8)),
        "mute-week" => A::Mute(later(24 * 7)),
        "mute-always" => A::Mute(i64::MAX),
        "unmute" => A::Mute(0),
        "unread" => A::Unread(true),
        "read" => A::Unread(false),
        "block" => A::Block(true),
        "unblock" => A::Block(false),
        "delete" => A::Delete,
        "clear" => A::Clear,
        _ => return None,
    })
}

#[cfg(windows)]
fn open_notification_settings() -> std::io::Result<()> {
    open::that_detached("ms-settings:notifications")
}

/// Only GNOME has a known way there. COSMIC can only be sent to its settings as a whole.
#[cfg(target_os = "linux")]
fn open_notification_settings() -> std::io::Result<()> {
    let (program, page): (_, &[&str]) = if crate::tool::desktop_is("COSMIC") {
        ("cosmic-settings", &[])
    } else {
        ("gnome-control-center", &["notifications"])
    };
    std::process::Command::new(program)
        .args(page)
        .spawn()
        .map(drop)
}
