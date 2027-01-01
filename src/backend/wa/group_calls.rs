//! What a call with several people has more than one with a single person: who is there, links
//! to join with, raised hands, and showing the own screen.
use super::calls::{Ends, Sights, Talk, answer};
use super::{Engine, From, Result, Server, UiUpdate, ingest};
use crate::chorus::{Chorus, FORMAT, Packets};
use crate::faces::View;
use crate::lang::t;
use crate::model::{Caller, LinkedCall, MOST_CALLERS, Presence, Stage, Target};
use crate::say;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use whatsapp_rust::Jid;
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::voip::{CallEvent, CallHandle, CallLinkMedia, GroupCallUpdate, VideoState};

/// How long it rings for somebody.
const RINGING: Duration = Duration::from_secs(60);
/// How long an emoji is shown.
const REACTION: Duration = Duration::from_secs(6);
/// Links that something is remembered of.
const LINKS: usize = 16;

/// Of a link: whether we may let people in, and whether they have to wait for that.
#[derive(Clone, Copy, Default)]
pub struct Link {
    ours: bool,
    waits: bool,
}

/// Everybody in a call, by the ids that the call knows them by.
#[derive(Default)]
pub(super) struct Party {
    /// The sound of each on its own. Not if the call began with one person.
    pub(super) chorus: Option<Chorus>,
    muted: HashSet<String>,
    /// Their camera is off.
    dark: HashSet<String>,
    reactions: HashMap<String, (String, Instant)>,
    /// Our own, and when we chose it.
    reaction: Option<Instant>,
    volumes: HashMap<String, u32>,
    /// Since when it rings for them.
    rung: HashMap<String, Instant>,
    /// They were in the call, even if they left.
    came: HashSet<String>,
    /// In which order they were first seen, so that nobody jumps around.
    order: Vec<String>,
    /// We made the link of this call.
    ours: bool,
    /// Waits for somebody to join the call of a link; that can take any time.
    pub(super) joining: Option<Joining>,
}

/// Work that is given up once nobody waits for it any more.
pub(super) struct Joining(tokio::task::AbortHandle);

impl Drop for Joining {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Whether anybody else is in a call with several people; `None` if it has only two.
pub(super) fn others(handle: &CallHandle) -> Option<bool> {
    let state = handle.group_state()?;
    let people = &state.snapshot()?.participants;
    // We are one of them.
    Some(people.iter().filter(|p| p.is_connected()).count() > 1)
}

/// Whether an offer is for a call with several people, bound to a group or not.
pub(super) fn is_group(call: &IncomingCall) -> bool {
    let bound = matches!(&call.action, CallAction::Offer { group_jid, .. } if group_jid.is_some());
    bound || call.group.is_some()
}

/// Names in a row, for a call that has none itself.
fn together(names: &[String]) -> String {
    match names {
        [] => t("Panggilan grup").into(),
        [one] => one.clone(),
        [one, two] => say!("{one} dan {two}", one, two),
        [one, two, rest @ ..] => {
            let more = rest.len();
            say!("{one}, {two}, dan {more} lainnya", one, two, more)
        }
    }
}

impl Engine<'_> {
    /// The sound of everybody on its own, between this PC and the call.
    fn gather(&mut self, (heard, said): Ends) -> Option<Packets> {
        let updates = self.updates.clone();
        let tell = move |who| updates(UiUpdate::Speaking(who));
        let (chorus, packets) = Chorus::open(heard, said, tell);
        let talk = self.talk.as_mut()?;
        talk.shown.group = true;
        talk.shown.apart = true;
        talk.party.chorus = Some(chorus);
        Some(packets)
    }

    /// `chat` is the group the call belongs to, if there is one.
    pub fn start_group_call(
        &mut self,
        chat: Option<String>,
        people: Vec<String>,
        video: bool,
    ) -> Result<()> {
        let mut chosen: Vec<(String, Jid)> = vec![];
        for id in people {
            let id = self.store.canonical(&id)?;
            let known = chosen.iter().any(|(other, _)| *other == id);
            if let (false, false, Ok(jid)) = (known, self.is_me(&id)?, id.parse::<Jid>())
                && matches!(jid.server, Server::Pn | Server::Lid)
            {
                chosen.push((id, jid));
            }
        }
        let group = match &chat {
            Some(chat) => match chat.parse::<Jid>() {
                Ok(jid) if jid.server == Server::Group => Some(jid),
                _ => return Ok(()),
            },
            None => None,
        };
        // Two people without a group are a call like any other.
        if let (None, [(one, _)]) = (&group, chosen.as_slice()) {
            return self.start_call(&one.clone(), video);
        }
        if chosen.is_empty() {
            return Ok(());
        }
        if chosen.len() >= MOST_CALLERS {
            self.error("Paling banyak 31 orang dalam satu panggilan.");
            return Ok(());
        }
        let mut names = vec![];
        for (id, _) in &chosen {
            names.push(self.store.person_name(id)?);
        }
        let (place, title) = match &chat {
            Some(chat) => (chat.clone(), self.store.chat_name(chat)?),
            None => (chosen[0].0.clone(), together(&names)),
        };
        let Some((number, ends)) = self.pick_up(place, Stage::Calling, video)? else {
            return Ok(());
        };
        let Some((sent, sink)) = self.gather(ends) else {
            return Ok(());
        };
        if let Some(talk) = &mut self.talk {
            talk.shown.name = title;
            // Until WhatsApp says who is there, those we chose.
            let one = |((id, _), name): (&(String, Jid), String)| Caller {
                id: id.clone(),
                person: id.clone(),
                name,
                sees: video,
                volume: 100,
                ..Caller::default()
            };
            talk.shown.people = chosen.iter().zip(names).map(one).collect();
        }
        let sights = match video {
            true => self.look_with_camera(true),
            false => None,
        };
        self.tell_call();
        self.ask(move |client| async move {
            let voip = client.voip();
            let targets: Vec<Jid> = chosen.into_iter().map(|(_, jid)| jid).collect();
            let mut call = voip.group_call(&targets);
            if let Some(group) = group {
                call = call.group(group);
            }
            let mut call = call.encoded_audio(FORMAT, sent, sink);
            if let Some((source, sink)) = sights {
                call = call.video(source, sink);
            }
            Some(From::CallUp(number, answer(call.start().await)))
        });
        Ok(())
    }

    /// Answers a call that somebody made with several people.
    pub(super) fn answer_group(
        &mut self,
        number: u64,
        offer: Box<IncomingCall>,
        ends: Ends,
        sights: Option<Sights>,
    ) -> Result<()> {
        let Some((sent, sink)) = self.gather(ends) else {
            return Ok(());
        };
        if let Some(call) = &offer.group {
            self.list_people(call)?;
        }
        self.tell_call();
        self.ask(move |client| async move {
            let voip = client.voip();
            let mut call = voip.accept(&offer).encoded_audio(FORMAT, sent, sink);
            if let Some((source, sink)) = sights {
                call = call.video(source, sink);
            }
            Some(From::CallUp(number, answer(call.start().await)))
        });
        Ok(())
    }

    pub fn make_call_link(&mut self, video: bool) {
        if !self.connected_or_error() {
            return;
        }
        self.ask(move |client| async move {
            let link = client.voip().create_call_link(media(video)).await;
            Some(From::CallLinked(link.ok().map(|link| link.url())))
        });
    }

    /// Our own link is there.
    pub(super) fn call_linked(&mut self, url: Option<String>) {
        let Some(url) = url else {
            return self.error("Link panggilan belum bisa dibuat. Coba lagi.");
        };
        let ours = Link {
            ours: true,
            waits: false,
        };
        self.remember_link(url.clone(), ours);
        (self.updates)(UiUpdate::CallLink(url));
    }

    fn remember_link(&mut self, url: String, link: Link) {
        if self.links.len() >= LINKS {
            self.links.clear();
        }
        self.links.insert(url, link);
    }

    pub fn look_at_call_link(&mut self, url: String) {
        if !self.connected_or_error() {
            return;
        }
        let Some(video) = link_media(&url) else {
            return self.error("Link panggilan ini tidak dikenal.");
        };
        self.ask(move |client| async move {
            let seen = client.voip().preview_call_link(&url, media(video)).await;
            Some(match seen {
                Ok(seen) => From::LinkSeen {
                    url,
                    video,
                    creator: seen.creator_pn.unwrap_or(seen.creator),
                    link: Link {
                        ours: seen.is_admin,
                        waits: seen.waiting_room_enabled,
                    },
                },
                Err(_) => From::Problem(t("Link panggilan ini tidak bisa dipakai.").into()),
            })
        });
    }

    pub(super) fn link_seen(
        &mut self,
        url: String,
        video: bool,
        creator: &Jid,
        link: Link,
    ) -> Result<()> {
        let creator = ingest::id(creator);
        let name = match self.is_me(&creator)? {
            true => t("Kamu").into(),
            false => self.store.person_name(&creator)?,
        };
        let waits = link.waits && !link.ours;
        self.remember_link(url.clone(), link);
        (self.updates)(UiUpdate::LinkedCall(LinkedCall {
            url,
            video,
            name,
            waits,
        }));
        Ok(())
    }

    pub fn join_call_link(&mut self, url: String, camera: bool) -> Result<()> {
        let Some(video) = link_media(&url) else {
            self.error("Link panggilan ini tidak dikenal.");
            return Ok(());
        };
        let link = self.links.get(&url).copied().unwrap_or_default();
        // It belongs to no chat, so it is not among the calls that are over either.
        let Some((number, ends)) = self.pick_up(String::new(), Stage::Connecting, video)? else {
            return Ok(());
        };
        let Some((sent, sink)) = self.gather(ends) else {
            return Ok(());
        };
        if let Some(talk) = &mut self.talk {
            talk.mine = true;
            talk.party.ours = link.ours;
            talk.shown.name = t("Panggilan lewat link").into();
            talk.shown.link.clone_from(&url);
            talk.shown.lobby = link.waits && !link.ours;
        }
        let sights = match video {
            true => self.look_with_camera(camera),
            false => None,
        };
        self.tell_call();
        let (Some(network), Some(talk)) = (&self.network, &mut self.talk) else {
            return Ok(());
        };
        let (client, inbox) = (network.client.clone(), network.inbox.clone());
        // Until somebody else comes, which can take any time, so it has to end with the call.
        let work = tokio::spawn(async move {
            let voip = client.voip();
            let call = voip.call_link(&url, media(video));
            let mut call = call.encoded_audio(FORMAT, sent, sink);
            if let Some((source, sink)) = sights {
                call = call.video(source, sink);
            }
            let _ = inbox.send(From::CallUp(number, answer(call.start().await)));
        });
        talk.party.joining = Some(Joining(work.abort_handle()));
        Ok(())
    }

    /// Everybody in the call as WhatsApp has them now.
    pub(super) fn show_people(&mut self, number: u64) -> Result<()> {
        let talk = self.talk.as_ref().filter(|t| t.number == number);
        let Some(handle) = talk.and_then(|t| t.handle.clone()) else {
            return Ok(());
        };
        let Some(state) = handle.group_state() else {
            return Ok(());
        };
        let Some(call) = state.snapshot() else {
            return Ok(());
        };
        self.list_people(call)?;
        let mut waiting = vec![];
        let room = state.waiting_room();
        for user in room.iter().flat_map(|room| &room.users) {
            let person = ingest::id(user.pn.as_ref().unwrap_or(&user.jid));
            waiting.push((ingest::id(&user.jid), self.store.person_name(&person)?));
        }
        let hands: HashSet<String> = state.raised_hands().iter().map(ingest::id).collect();
        let screens: HashSet<String> = state.screen_shares().keys().map(ingest::id).collect();
        let Some(talk) = &mut self.talk else {
            return Ok(());
        };
        for p in &mut talk.shown.people {
            p.hand = hands.contains(&p.id);
            p.shares = screens.contains(&p.id);
        }
        talk.shown.approval = match room {
            Some(room) if room.is_admin => Some(room.enabled),
            _ => talk.party.ours.then_some(false),
        };
        talk.shown.waiting = waiting;
        self.tell_call();
        Ok(())
    }

    fn list_people(&mut self, call: &GroupCallUpdate) -> Result<()> {
        let mut people = vec![];
        for p in &call.participants {
            if let Some(number) = &p.pn {
                self.ingest(|i| i.link(&p.jid, number))?;
            }
            let id = ingest::id(&p.jid);
            if self.is_me(&id)? {
                continue;
            }
            let person = self.store.canonical(&id)?;
            let name = self.store.person_name(&person)?;
            people.push((id, person, name, p.is_connected(), p.error.is_some()));
        }
        let mut chat = None;
        if let Some(group) = &call.group_jid {
            let id = ingest::id(group);
            chat = Some((self.store.chat_name(&id)?, id));
        }
        let Some(Talk { party, shown, .. }) = &mut self.talk else {
            return Ok(());
        };
        let now = Instant::now();
        let shows_for = |since: Instant, long| now.duration_since(since) < long;
        party
            .reactions
            .retain(|_, (_, at)| shows_for(*at, REACTION));
        if party.reaction.is_some_and(|at| !shows_for(at, REACTION)) {
            party.reaction = None;
            shown.reaction.clear();
        }
        let mut list = vec![];
        for (id, person, name, there, refused) in people {
            if !party.order.contains(&id) {
                party.order.push(id.clone());
            }
            let since = *party.rung.entry(id.clone()).or_insert(now);
            let presence = if there {
                party.came.insert(id.clone());
                Presence::Here
            } else if shows_for(since, RINGING) && !refused && !party.came.contains(&id) {
                Presence::Ringing
            } else {
                Presence::Away
            };
            let reaction = party.reactions.get(&id).map(|(emoji, _)| emoji.clone());
            list.push(Caller {
                person,
                name,
                presence,
                muted: there && party.muted.contains(&id),
                sees: there && !party.dark.contains(&id),
                reaction: reaction.unwrap_or_default(),
                volume: party.volumes.get(&id).copied().unwrap_or(100),
                id,
                ..Caller::default()
            });
        }
        let place = |id: &String| party.order.iter().position(|o| o == id);
        list.sort_by_cached_key(|p| (p.presence, place(&p.id)));
        shown.group = true;
        shown.video = call.media == "video";
        // It began with one person, and somebody was added.
        if let Some((name, id)) = chat {
            (shown.name, shown.chat) = (name, id);
        } else if shown.link.is_empty() {
            let names: Vec<_> = list.iter().map(|p| p.name.clone()).collect();
            shown.name = together(&names);
        }
        shown.people = list;
        Ok(())
    }

    /// Looks again later, when something that is shown for a while is over.
    fn look_again(&self, number: u64, after: Duration) {
        self.ask(move |_| async move {
            tokio::time::sleep(after + Duration::from_millis(200)).await;
            Some(From::CallPeople(number))
        });
    }

    /// Whether it was about the people in the call, and is dealt with.
    pub(super) fn party_told(&mut self, number: u64, event: &CallEvent) -> Result<bool> {
        let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) else {
            return Ok(true);
        };
        let party = &mut talk.party;
        let set = |set: &mut HashSet<String>, who: &Jid, on: bool| match on {
            true => set.insert(ingest::id(who)),
            false => set.remove(&ingest::id(who)),
        };
        match event {
            CallEvent::GroupUpdated(_)
            | CallEvent::WaitingRoomUpdated(_)
            | CallEvent::HandRaised { .. }
            | CallEvent::ScreenShareChanged { .. } => {}
            CallEvent::PeerMuteChanged { participant, muted } => {
                set(&mut party.muted, participant, *muted);
            }
            CallEvent::PeerVideoStateChanged { source, state, .. } if talk.shown.group => {
                use VideoState::{Disabled, Enabled, Paused, Stopped};
                match state {
                    Enabled => set(&mut party.dark, source, false),
                    Disabled | Paused | Stopped => set(&mut party.dark, source, true),
                    _ => return Ok(true),
                };
            }
            CallEvent::Reaction {
                participant, emoji, ..
            } => {
                let who = ingest::id(participant);
                match emoji {
                    // Whatever is sent there, there is room for an emoji only.
                    Some(emoji) if emoji.chars().count() <= 12 => {
                        let new = (emoji.clone(), Instant::now());
                        party.reactions.insert(who, new);
                        self.look_again(number, REACTION);
                    }
                    _ => drop(party.reactions.remove(&who)),
                }
            }
            CallEvent::GroupControlRejected { .. } => {
                self.error("WhatsApp menolak permintaan itu. Panggilannya tetap jalan.");
            }
            _ => return Ok(false),
        }
        let rings = matches!(event, CallEvent::GroupUpdated(_))
            && self.talk.as_ref().is_some_and(|t| {
                let mut people = t.shown.people.iter();
                people.any(|p| p.presence == Presence::Ringing)
            });
        self.show_people(number)?;
        if rings {
            self.look_again(number, RINGING);
        }
        Ok(true)
    }

    /// Calls more people. A call with one person becomes one with several.
    pub fn call_more(&mut self, people: Vec<String>) -> Result<()> {
        let mut targets = vec![];
        for id in people {
            let id = self.store.canonical(&id)?;
            if let (false, Ok(jid)) = (self.is_me(&id)?, id.parse::<Jid>()) {
                targets.push((id, jid));
            }
        }
        let Some(talk) = &mut self.talk else {
            return Ok(());
        };
        let Some(handle) = talk.handle.clone() else {
            return Ok(());
        };
        let known = &talk.shown.people;
        let already = known.len().max(1);
        let new = targets
            .iter()
            .filter(|(id, _)| known.iter().all(|p| p.person != *id));
        if already + new.count() >= MOST_CALLERS {
            self.error("Paling banyak 31 orang dalam satu panggilan.");
            return Ok(());
        }
        // Those who are in the list already did not answer, or left.
        let mut calls = vec![];
        for (id, jid) in targets {
            let old = talk.shown.people.iter().find(|p| p.person == id);
            if let Some(old) = old {
                talk.party.rung.insert(old.id.clone(), Instant::now());
                talk.party.came.remove(&old.id);
            }
            let there = old.is_some_and(|p| p.presence == Presence::Here);
            let jid = old.and_then(|p| p.id.parse().ok()).unwrap_or(jid);
            if !there {
                calls.push((jid, old.is_some()));
            }
        }
        let number = talk.number;
        self.show_people(number)?;
        self.look_again(number, RINGING);
        self.ask(move |_| async move {
            let mut failed = false;
            // One after the other: each changes who is in the call.
            for (jid, again) in calls {
                let called = match again {
                    true => handle.ring_participant(&jid).await,
                    false => handle.invite_participant(&jid).await,
                };
                failed |= called.is_err();
            }
            let why = t("Tidak semua orang bisa ditelepon. Coba lagi.");
            failed.then(|| From::Problem(why.into()))
        });
        Ok(())
    }

    pub fn ring_again(&mut self, who: &str) -> Result<()> {
        let people = self.talk.iter().flat_map(|t| &t.shown.people);
        let person = people.filter(|p| p.id == who).map(|p| p.person.clone());
        let person: Vec<_> = person.collect();
        self.call_more(person)
    }

    pub fn raise_hand(&mut self, up: bool) {
        let Some(talk) = &mut self.talk else { return };
        let Some(handle) = talk.handle.clone() else {
            return;
        };
        talk.shown.hand = up;
        self.tell_call();
        self.ask(move |_| async move {
            let failed = handle.set_hand_raised(up).await.is_err();
            let why = t("Tangan belum bisa diangkat. Coba lagi.");
            failed.then(|| From::Problem(why.into()))
        });
    }

    pub fn react_in_call(&mut self, emoji: String) {
        let Some(talk) = &mut self.talk else { return };
        let Some(handle) = &talk.handle else { return };
        if handle.send_reaction(emoji.as_str()).is_err() {
            return self.error("Reaksi belum terkirim. Coba lagi.");
        }
        let number = talk.number;
        talk.party.reaction = (!emoji.is_empty()).then(Instant::now);
        talk.shown.reaction = emoji;
        self.tell_call();
        self.look_again(number, REACTION);
    }

    pub fn set_volume(&mut self, who: &str, percent: u32) {
        let Some(talk) = &mut self.talk else { return };
        let Some(chorus) = &talk.party.chorus else {
            return;
        };
        let percent = percent.min(crate::chorus::LOUDEST);
        chorus.set_volume(who, percent);
        talk.party.volumes.insert(who.into(), percent);
        for p in talk.shown.people.iter_mut().filter(|p| p.id == who) {
            p.volume = percent;
        }
        self.tell_call();
    }

    /// Lets somebody in who waits, or not.
    pub fn admit(&mut self, who: &str, yes: bool) {
        let handle = self.talk.as_ref().and_then(|t| t.handle.clone());
        let (Some(handle), Ok(jid)) = (handle, who.parse::<Jid>()) else {
            return;
        };
        if let Some(talk) = &mut self.talk {
            talk.shown.waiting.retain(|(id, _)| id != who);
        }
        self.tell_call();
        self.ask(move |_| async move {
            let done = match yes {
                true => handle.admit_waiting_user(&jid).await,
                false => handle.deny_waiting_user(&jid).await,
            };
            let why = t("Yang menunggu belum bisa dijawab. Coba lagi.");
            done.is_err().then(|| From::Problem(why.into()))
        });
    }

    pub fn set_approval(&mut self, on: bool) {
        let handle = self.talk.as_ref().and_then(|t| t.handle.clone());
        let Some(handle) = handle else { return };
        self.ask(move |_| async move {
            let failed = handle.set_approval_required(on).await.is_err();
            let why = t("Ruang tunggu belum bisa diubah. Coba lagi.");
            failed.then(|| From::Problem(why.into()))
        });
    }

    /// The answer comes as an update.
    pub fn look_for_screens(&self) {
        let updates = self.updates.clone();
        let look = move || updates(UiUpdate::Screens(crate::screen::sources()));
        // Without a thread there is only nothing to choose from.
        let thread = std::thread::Builder::new().name("screens".into());
        drop(thread.spawn(look));
    }

    /// Shows a screen or window in the place of our camera, or the camera again.
    pub fn share_screen(&mut self, target: Option<Target>) {
        let Some(talk) = &mut self.talk else { return };
        let Some(handle) = talk.handle.clone() else {
            return;
        };
        let number = talk.number;
        let shared = std::mem::replace(&mut talk.shown.shares, target.is_some());
        // With one person the screen goes out as the picture, without WhatsApp being told.
        let group = talk.shown.group;
        let webcam = View::Webcam(talk.devices[2]);
        let Some(target) = target else {
            if !shared {
                return;
            }
            // Nothing of the screen is sent from here on, whatever happens to the message.
            match (talk.shown.camera, &talk.sight.eye) {
                (true, Some(eye)) => eye.see_with(webcam),
                _ => talk.sight.eye = None,
            }
            let camera = talk.shown.camera;
            self.tell_call();
            tokio::spawn(async move {
                if group {
                    let _ = handle.stop_screen_share().await;
                }
                if !camera {
                    let _ = handle.stop_video().await;
                }
            });
            return;
        };
        let view = View::Screen(target);
        let failed = From::ShareOver(number, t("Layar belum bisa dibagikan. Coba lagi."));
        // What is sent goes on, and only shows something else.
        if let Some(eye) = &talk.sight.eye {
            eye.see_with(view);
            self.tell_call();
            if !shared && group {
                self.ask(move |_| async move {
                    let shown = handle.start_screen_share(None).await;
                    shown.is_err().then_some(failed)
                });
            }
            return;
        }
        let running = std::mem::replace(&mut talk.shown.video, true);
        let Some((source, sink)) = self.look(Some(view)) else {
            return;
        };
        self.tell_call();
        self.ask(move |_| async move {
            let on = match group {
                true => {
                    handle.resume_video(source, sink).await.is_ok()
                        && handle.start_screen_share(None).await.is_ok()
                }
                false if running => handle.resume_video(source, sink).await.is_ok(),
                false => handle.start_video(source, sink).await.is_ok(),
            };
            (!on).then_some(failed)
        });
    }

    /// It ended by itself: the window was closed, or WhatsApp does not want it.
    pub(super) fn share_over(&mut self, number: u64, why: &str) {
        let shares = |t: &Talk| t.number == number && t.shown.shares;
        if self.talk.as_ref().is_some_and(shares) {
            self.share_screen(None);
            self.error(why);
        }
    }
}

fn media(video: bool) -> CallLinkMedia {
    match video {
        true => CallLinkMedia::Video,
        false => CallLinkMedia::Audio,
    }
}

/// Whether the call of a link has video; `None` if it is not such a link.
pub(super) fn link_media(url: &str) -> Option<bool> {
    crate::view::call_link(url).map(|(_, video)| video)
}

#[cfg(test)]
mod tests {
    use super::super::{Event, Network, net};
    use super::*;
    use crate::backend::Updates;
    use crate::model::{Call, Command};
    use crate::store::Store;
    use std::sync::Arc;
    use std::sync::mpsc::Receiver;
    use tokio::sync::{Semaphore, mpsc};
    use whatsapp_rust::bytes::Bytes;
    use whatsapp_rust::test_support::CallFixture;
    use whatsapp_rust::voip::{
        RelayEndpointParams, RelayResult, RelayTransport, RelayTransportEvent,
        RelayTransportFactory, RelayTransportProvider,
    };
    use whatsapp_rust::wacore_binary::{Node, builder::NodeBuilder};
    use whatsapp_rust::{async_channel, async_trait};

    type Events = async_channel::Receiver<RelayTransportEvent>;

    const ME: &str = "111111111111111@lid";
    const RANI: &str = "333333333333333@lid";
    const DINA: &str = "444444444444444@lid";
    const GROUP: &str = "99@g.us";

    /// Takes every sound, and never answers.
    struct Nowhere(async_channel::Sender<RelayTransportEvent>);

    #[async_trait]
    impl RelayTransport for Nowhere {
        async fn send(&self, _: Bytes) -> RelayResult<()> {
            Ok(())
        }
        async fn disconnect(&self) {
            self.0.close();
        }
    }

    struct ToNowhere;

    #[async_trait]
    impl RelayTransportFactory for ToNowhere {
        async fn connect(&self) -> RelayResult<(Arc<dyn RelayTransport>, Events)> {
            let (tell, events) = async_channel::bounded(4);
            let _ = tell.try_send(RelayTransportEvent::Connected);
            Ok((Arc::new(Nowhere(tell)), events))
        }
    }

    #[async_trait]
    impl RelayTransportProvider for ToNowhere {
        async fn factory(
            &self,
            _: &RelayEndpointParams,
        ) -> RelayResult<Arc<dyn RelayTransportFactory>> {
            Ok(Arc::new(Self))
        }
    }

    /// An engine that talks to a WhatsApp made up in this process.
    struct Bench {
        fixture: CallFixture,
        network: Network,
        answers: mpsc::UnboundedReceiver<From>,
    }

    async fn bench() -> Bench {
        let fixture = CallFixture::new().await.expect("a made-up WhatsApp");
        let client = fixture.client();
        client.set_relay_transport_provider(Arc::new(ToNowhere));
        let (inbox, answers) = mpsc::unbounded_channel();
        let network = Network {
            client: client.clone(),
            jobs: mpsc::unbounded_channel().0,
            avatars: mpsc::unbounded_channel().0,
            inbox,
            history: std::sync::mpsc::channel().0,
            way: Arc::new(net::Way::default()),
            decoding: Arc::new(Semaphore::new(1)),
            unrolling: Arc::new(Semaphore::new(1)),
        };
        Bench {
            fixture,
            network,
            answers,
        }
    }

    /// Someone of the call: their id, and whether they are in it.
    fn user((who, there): (&str, bool)) -> Node {
        let jid: Jid = who.parse().unwrap();
        let device = NodeBuilder::new("device")
            .attr("jid", jid.with_device(u16::from(who == ME)))
            .attr("pid", who[..1].to_string());
        let user = NodeBuilder::new("user").attr("jid", who.parse::<Jid>().unwrap());
        let user = match there {
            true => user.attr("state", "connected"),
            false => user.attr("state", "ringing"),
        };
        user.children([device.build()]).build()
    }

    fn info(call: &str, creator: &Jid, step: u32, people: &[(&str, bool)]) -> Node {
        let info = NodeBuilder::new("group_info");
        // The call of a link is bound to no group.
        let info = match call {
            "L1" => info,
            _ => info.attr("group-jid", GROUP.parse::<Jid>().unwrap()),
        };
        info.attr("call-id", call.to_string())
            .attr("call-creator", creator)
            .attr("transaction-id", step.to_string())
            .attr("connected-limit", "32")
            .attr("media", "audio")
            .attr("joinable", "1")
            .attr("rekey", "0")
            .children(people.iter().copied().map(user))
            .build()
    }

    /// Where the sound would go. Nothing connects to it here.
    fn relay() -> Node {
        let bytes = |tag, bytes: &[u8]| NodeBuilder::new(tag).bytes(bytes.to_vec());
        let at = NodeBuilder::new("te2")
            .attr("relay_id", "3")
            .attr("token_id", "0")
            .attr("auth_token_id", "0")
            .attr("relay_name", "nowhere")
            .bytes(vec![127, 0, 0, 1, 0, 9]);
        NodeBuilder::new("relay")
            .attr("transaction-id", "8")
            .attr("self_pid", "1")
            .attr("uuid", "relay")
            .attr("participant_uuid", "participant")
            .attr("warp_mi_tag_len", "8")
            .children([
                bytes("key", b"key").build(),
                bytes("hbh_key", &[7; 30]).build(),
                bytes("token", b"token").attr("id", "0").build(),
                bytes("auth_token", b"auth").attr("id", "0").build(),
                at.build(),
            ])
            .build()
    }

    fn told(name: &'static str, id: &str, creator: &Jid, children: Vec<Node>) -> Node {
        let inner = NodeBuilder::new(name)
            .attr("call-id", id.to_string())
            .attr("call-creator", creator);
        NodeBuilder::new("call")
            .attr("from", RANI.parse::<Jid>().unwrap())
            .attr("id", format!("{name}-{}", children.len()))
            .attr("t", chrono::Utc::now().timestamp().to_string())
            .children([inner.children(children).build()])
            .build()
    }

    fn offer(call: &str, people: &[(&str, bool)]) -> Node {
        let creator = RANI.parse().unwrap();
        let audio = NodeBuilder::new("audio")
            .attr("enc", "opus")
            .attr("rate", "16000");
        let net = NodeBuilder::new("net").attr("medium", "2");
        let children = vec![audio.build(), net.build(), info(call, &creator, 7, people)];
        told("offer", call, &creator, children)
    }

    /// The call as the window has it now.
    fn shown(updates: &Receiver<UiUpdate>, last: &mut Option<Call>) {
        for update in updates.try_iter() {
            if let UiUpdate::Call(call) = update {
                *last = call;
            }
        }
    }

    /// Goes on until the call looks like this.
    async fn until(
        e: &mut Engine<'_>,
        answers: &mut mpsc::UnboundedReceiver<From>,
        updates: &Receiver<UiUpdate>,
        last: &mut Option<Call>,
        done: impl Fn(&Option<Call>) -> bool,
    ) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(last) {
            assert!(Instant::now() < end, "{last:?}");
            let wait = Duration::from_millis(100);
            if let Ok(Some(answer)) = tokio::time::timeout(wait, answers.recv()).await {
                e.input(answer).unwrap();
            }
            shown(updates, last);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_call_of_a_link_is_given_up_while_nobody_is_there() {
        let Bench {
            fixture,
            network,
            mut answers,
        } = bench().await;
        let (out, updates) = std::sync::mpsc::channel();
        let send: Updates = Arc::new(move |u| drop(out.send(u)));
        let mut store = store();
        let mut e = Engine::new(&mut store, &send);
        (e.me, e.online, e.network) = (vec![ME.into()], true, Some(network));
        let url = "https://call.whatsapp.com/voice/AbCdEfGhIjKlMnOpQrStUv";
        // Somebody else made it, and lets people in themselves.
        let waits = Link {
            ours: false,
            waits: true,
        };
        let rani = RANI.parse().unwrap();
        e.link_seen(url.into(), false, &rani, waits).unwrap();
        let seen = updates.try_iter().find_map(|u| match u {
            UiUpdate::LinkedCall(seen) => Some((seen.name, seen.waits)),
            _ => None,
        });
        assert_eq!(seen, Some(("~Rani".into(), true)));
        let join = Command::JoinCallLink {
            url: url.into(),
            camera: false,
        };
        e.command(join).unwrap();
        let mut last = None;
        shown(&updates, &mut last);
        let call = last.clone().expect("it is shown");
        assert!(call.lobby && call.group && call.chat.is_empty() && call.link == url);
        e.command(Command::HangUp).unwrap();
        shown(&updates, &mut last);
        assert!(last.is_none() && e.talk.is_none());
        // Whoever gave up does not hear of it any more, and it is no call that was.
        let late = tokio::time::timeout(Duration::from_millis(500), answers.recv()).await;
        assert!(late.is_err(), "nothing goes on");
        assert!(e.store.calls().unwrap().is_empty());
        // Of links that were looked at only a few are kept.
        for i in 0..100 {
            e.remember_link(format!("{i}"), Link::default());
        }
        assert!(e.links.len() <= LINKS);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_microphone_can_be_off_before_whatsapp_takes_the_call_on() {
        let Bench {
            fixture,
            network,
            answers: _later,
        } = bench().await;
        let (out, updates) = std::sync::mpsc::channel();
        let send: Updates = Arc::new(move |u| drop(out.send(u)));
        let mut store = store();
        let mut e = Engine::new(&mut store, &send);
        (e.me, e.online, e.network) = (vec![ME.into()], true, Some(network));
        e.start_call(RANI, false).unwrap();
        for on in [true, false, true] {
            e.command(Command::MuteCall(on)).unwrap();
            let mut last = None;
            shown(&updates, &mut last);
            assert_eq!(last.map(|c| c.muted), Some(on));
            assert!(e.talk.as_ref().unwrap().handle.is_none());
        }
        e.command(Command::HangUp).unwrap();
        fixture.shutdown().await.unwrap();
    }

    /// What was sent to WhatsApp and holds `tag`, once it is.
    async fn sent(fixture: &CallFixture, tag: &str) -> Node {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let stanzas = fixture.outgoing_stanzas().unwrap();
            let holds = |n: &Node| n.children().is_some_and(|c| c.iter().any(|n| n.tag == tag));
            if let Some(found) = stanzas.into_iter().find(holds) {
                return found;
            }
            assert!(Instant::now() < end, "no {tag}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn whoever_made_the_link_lets_people_in() {
        let Bench {
            fixture,
            network,
            mut answers,
        } = bench().await;
        let (out, updates) = std::sync::mpsc::channel();
        let send: Updates = Arc::new(move |u| drop(out.send(u)));
        let mut store = store();
        let mut e = Engine::new(&mut store, &send);
        (e.me, e.online, e.network) = (vec![ME.into()], true, Some(network));
        let token = "AbCdEfGhIjKlMnOpQrStUv";
        let url = format!("https://call.whatsapp.com/voice/{token}");
        e.call_linked(Some(url.clone()));
        e.command(Command::JoinCallLink { url, camera: false })
            .unwrap();
        let join = sent(&fixture, "link_join").await;
        let id = join.attrs().optional_string("id").unwrap().to_string();
        let me: Jid = ME.parse().unwrap();
        let guest = NodeBuilder::new("user")
            .attr("jid", DINA.parse::<Jid>().unwrap())
            .attr("state", "waiting");
        let room = NodeBuilder::new("waiting_room")
            .attr("call-id", "L1")
            .attr("call-creator", &me)
            .attr("link-token", token)
            .attr("media", "audio")
            .attr("enabled", "1")
            .attr("is_admin", "1")
            .children([guest.build()]);
        let people = [(ME, true), (RANI, true)];
        let joined = NodeBuilder::new("ack")
            .attr("class", "call")
            .attr("type", "link_join")
            .attr("id", id)
            .children([room.build(), info("L1", &me, 3, &people), relay()]);
        fixture.inject(joined.build()).await.unwrap();
        let mut last = None;
        until(&mut e, &mut answers, &updates, &mut last, |c| {
            c.as_ref().is_some_and(|c| !c.waiting.is_empty())
        })
        .await;
        let call = last.clone().unwrap();
        assert_eq!(call.waiting, [(DINA.into(), "~Dina".into())]);
        assert_eq!((call.approval, call.lobby), (Some(true), false));
        let admit = Command::Admit {
            who: DINA.into(),
            yes: true,
        };
        e.command(admit).unwrap();
        shown(&updates, &mut last);
        assert!(last.clone().unwrap().waiting.is_empty());
        sent(&fixture, "waiting_room_admit").await;
        e.command(Command::HangUp).unwrap();
        // It belongs to no chat.
        assert!(e.store.calls().unwrap().is_empty());
        fixture.shutdown().await.unwrap();
    }

    /// Only what is about calls: the rest would write down whose account this is.
    fn hear_calls(e: &mut Engine<'_>, fixture: &CallFixture) {
        for event in fixture.events().unwrap() {
            if matches!(*event, Event::IncomingCall(_) | Event::MissedCall(_)) {
                e.input(From::Event(event)).unwrap();
            }
        }
    }

    fn store() -> Store {
        let store = Store::in_memory().unwrap();
        store.upsert_chat(GROUP, "Keluarga", true).unwrap();
        store.set_push_name(RANI, "Rani").unwrap();
        store.set_push_name(DINA, "Dina").unwrap();
        store
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn somebody_calls_the_group_and_we_answer() {
        let Bench {
            fixture,
            network,
            mut answers,
        } = bench().await;
        let (out, updates) = std::sync::mpsc::channel();
        let send: Updates = Arc::new(move |u| drop(out.send(u)));
        let mut store = store();
        let mut e = Engine::new(&mut store, &send);
        (e.me, e.online, e.network) = (vec![ME.into()], true, Some(network));

        let people = [(RANI, true), (ME, false), (DINA, false)];
        fixture.inject(offer("C1", &people)).await.unwrap();
        hear_calls(&mut e, &fixture);
        let ring = updates.try_iter().find_map(|u| match u {
            UiUpdate::Ringing {
                chat,
                can_answer,
                video,
                name,
                ..
            } => Some((chat, can_answer, video, name)),
            _ => None,
        });
        assert_eq!(ring, Some((GROUP.into(), true, false, "Keluarga".into())));

        let (call, camera) = ("C1".into(), false);
        e.command(Command::AnswerCall { call, camera }).unwrap();
        let mut last = None;
        shown(&updates, &mut last);
        let call = last.clone().expect("it is shown at once");
        assert!(call.group && call.apart && !call.video);
        assert_eq!(
            (call.chat.as_str(), call.name.as_str()),
            (GROUP, "Keluarga")
        );
        let names = |c: &Call| -> Vec<(String, Presence)> {
            let people = c.people.iter();
            people.map(|p| (p.name.clone(), p.presence)).collect()
        };
        let here = |name: &str| (name.to_string(), Presence::Here);
        let rings = |name: &str| (name.to_string(), Presence::Ringing);
        assert_eq!(names(&call), [here("~Rani"), rings("~Dina")]);

        // WhatsApp took it on, and Dina answers too.
        let creator: Jid = RANI.parse().unwrap();
        let people = [(RANI, true), (ME, true), (DINA, true)];
        let news = vec![info("C1", &creator, 8, &people), relay()];
        let news = told("group_update", "C1", &creator, news);
        fixture.inject(news).await.unwrap();
        until(&mut e, &mut answers, &updates, &mut last, |c| {
            let mut people = c.iter().flat_map(|c| &c.people);
            let here = people.all(|p| p.presence == Presence::Here);
            here && c.as_ref().is_some_and(|c| c.stage == Stage::Active)
        })
        .await;
        assert!(e.talk.as_ref().unwrap().handle.is_some());
        let call = last.clone().unwrap();
        assert_eq!(names(&call), [here("~Rani"), here("~Dina")]);

        // What everybody does, as the call tells it.
        let number = e.talk.as_ref().unwrap().number;
        let dina: Jid = DINA.parse().unwrap();
        let mute = CallEvent::PeerMuteChanged {
            participant: dina.with_device(3),
            muted: true,
        };
        e.input(From::CallTold(number, mute)).unwrap();
        e.command(Command::Volume {
            who: DINA.into(),
            percent: 900,
        })
        .unwrap();
        shown(&updates, &mut last);
        let call = last.clone().unwrap();
        let dina = call.people.iter().find(|p| p.id == DINA).unwrap();
        assert!(dina.muted && dina.sees);
        assert_eq!(dina.volume, crate::chorus::LOUDEST);

        // Somebody leaves and one is refused: neither rings.
        let people = [(RANI, true), (ME, true), (DINA, false)];
        let news = info("C1", &creator, 9, &people);
        let news = told("group_update", "C1", &creator, vec![news]);
        fixture.inject(news).await.unwrap();
        until(&mut e, &mut answers, &updates, &mut last, |c| {
            let mut people = c.iter().flat_map(|c| &c.people);
            people.any(|p| p.id == DINA && p.presence == Presence::Away)
        })
        .await;

        // The one who called ends it for everybody.
        let over = told("terminate", "C1", &creator, vec![]);
        fixture.inject(over).await.unwrap();
        until(&mut e, &mut answers, &updates, &mut last, Option::is_none).await;
        assert!(e.talk.is_none(), "the microphone is off");
        let calls = e.store.calls().unwrap();
        assert_eq!(calls[0].chat, GROUP);
        assert!(!calls[0].mine);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_group_call_that_nobody_answered_is_kept_in_the_group() {
        let Bench {
            fixture, network, ..
        } = bench().await;
        let (out, updates) = std::sync::mpsc::channel();
        let send: Updates = Arc::new(move |u| drop(out.send(u)));
        let mut store = store();
        let mut e = Engine::new(&mut store, &send);
        (e.me, e.online, e.network) = (vec![ME.into()], true, Some(network));
        let people = [(RANI, true), (ME, false), (DINA, false)];
        fixture.inject(offer("C2", &people)).await.unwrap();
        let creator = RANI.parse().unwrap();
        let over = told("terminate", "C2", &creator, vec![]);
        fixture.inject(over).await.unwrap();
        hear_calls(&mut e, &fixture);
        let over = |u: &UiUpdate| matches!(u, UiUpdate::RingingOver(id) if id == "C2");
        assert!(updates.try_iter().any(|u| over(&u)));
        assert!(e.ringing.is_empty());
        let calls = e.store.calls().unwrap();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].chat, GROUP);
        assert_eq!(calls[0].outcome, crate::model::Outcome::Missed);
        // Nothing of it in the chat with the caller.
        assert!(e.store.chats().unwrap().iter().all(|c| c.id != RANI));
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn we_call_somebody_of_a_group() {
        let Bench {
            fixture,
            network,
            mut answers,
        } = bench().await;
        let (out, updates) = std::sync::mpsc::channel();
        let send: Updates = Arc::new(move |u| drop(out.send(u)));
        let mut store = store();
        let mut e = Engine::new(&mut store, &send);
        (e.me, e.online, e.network) = (vec![ME.into()], true, Some(network));

        // We cannot call ourselves, and nobody twice.
        let people = vec![RANI.into(), ME.into(), RANI.into()];
        let command = Command::StartGroupCall {
            chat: Some(GROUP.into()),
            people,
            video: false,
        };
        e.command(command).unwrap();
        let mut last = None;
        shown(&updates, &mut last);
        let call = last.clone().unwrap();
        assert_eq!((call.stage, call.people.len()), (Stage::Calling, 1));

        let offer = fixture.next_offer().await.expect("it is sent");
        let node = offer.stanza().clone();
        offer.complete().unwrap();
        let inner = node.children().unwrap().iter().find(|n| n.tag == "offer");
        let inner = inner.unwrap();
        let id = |n: &Node, name: &str| n.attrs().optional_string(name).unwrap().to_string();
        let (request, call_id) = (id(&node, "id"), id(inner, "call-id"));
        let creator: Jid = id(inner, "call-creator").parse().unwrap();
        // WhatsApp refuses.
        let refused = NodeBuilder::new("ack")
            .attr("class", "call")
            .attr("type", "offer")
            .attr("id", request)
            .attr("error", "427")
            .children([info(&call_id, &creator, 1, &[(ME, true), (RANI, false)])]);
        fixture.inject(refused.build()).await.unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(20), answers.recv());
        let answer = answer.await.expect("an answer").unwrap();
        assert!(matches!(answer, From::CallUp(_, Err(_))));
        e.input(answer).unwrap();
        let news: Vec<_> = updates.try_iter().collect();
        assert!(news.contains(&UiUpdate::Call(None)), "nothing goes on");
        assert!(news.iter().any(|u| matches!(u, UiUpdate::Error(_))));
        assert!(e.talk.is_none());
        fixture.shutdown().await.unwrap();
    }

    #[test]
    fn a_call_without_a_name_is_called_after_its_people() {
        let names = |n: &[&str]| together(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&[]), "Panggilan grup");
        assert_eq!(names(&["Ani"]), "Ani");
        assert_eq!(names(&["Ani", "Budi"]), "Ani dan Budi");
        assert_eq!(names(&["A", "B", "C", "D"]), "A, B, dan 2 lainnya");
    }
}
