//! Calls: tells about them, and takes part in them. What only those with several people have
//! is in `group_calls`.
use super::group_calls::{self, Party};
use super::{Engine, From, Result, Server, UiUpdate, ingest};
use crate::faces::{Eye, Faces, View, screen};
use crate::lang::{here, t};
use crate::model::{
    Call, Kind, MessageKey, NewMessage, Outcome, PastCall, Settings, Stage, Status,
};
use crate::say;
use crate::voice::Line;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use whatsapp_rust::CallError;
use whatsapp_rust::Jid;
use whatsapp_rust::async_channel::{Receiver, Sender, bounded};
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::voip::{
    CallEvent, CallHandle, KeyframeUrgency, VideoFrame, VideoState, VideoUpgradeToken,
};
use whatsapp_rust::wacore::voip_control::signaling::CallPhase;

/// How long the other side may take to answer.
const PATIENCE: Duration = Duration::from_secs(60);
/// After this long it rings no more, also if nobody tells us: phones stop sooner.
const RINGS_FOR: Duration = Duration::from_secs(75);
/// How long we stay in a call that everybody else has left.
const ALONE: Duration = Duration::from_secs(60);
/// The library gives a question for video up after five seconds, which is little for somebody
/// who has to find the button. So it is asked again a few times.
const ASK_AGAIN: Duration = Duration::from_secs(4);
const ASKED: u32 = 6;

/// A call that rings right now.
pub struct Ringing {
    chat: String,
    video: bool,
    /// What an answer refers to. The largest groups only tell that there is a call.
    offer: Option<Box<IncomingCall>>,
    pub(super) until: super::Instant,
}

/// What the microphone hears, and what is to be played.
pub(super) type Ends = (Receiver<Vec<i16>>, Sender<Vec<i16>>);

/// Our camera, and where the pictures of the others go.
pub(super) type Sights = (Receiver<Vec<u8>>, Sender<VideoFrame>);

/// The pictures of a call.
#[derive(Default)]
pub(super) struct Sight {
    faces: Faces,
    /// Our camera or screen, while it is on.
    pub(super) eye: Option<Eye>,
    /// Takes the place of the camera while it is off.
    dark: Option<Sender<Vec<u8>>>,
    screen: Option<Sender<VideoFrame>>,
    /// What an answer to their question refers to.
    asked: Option<VideoUpgradeToken>,
}

/// The call we take part in. Dropping it turns the microphone and the camera off.
pub struct Talk {
    pub(super) number: u64,
    pub(super) shown: Call,
    /// `None` until WhatsApp took the call on.
    pub(super) handle: Option<CallHandle>,
    pub(super) mine: bool,
    /// When both could hear each other.
    began: Option<Instant>,
    pub(super) sight: Sight,
    pub(super) party: Party,
    line: Line,
    /// What was chosen for it: microphone, speaker and camera.
    pub(super) devices: [i32; 3],
}

fn devices(s: &Settings) -> [i32; 3] {
    [s.mic, s.speaker, s.webcam]
}

/// Someone else dealt with it: another device of ours, not the caller.
fn answered(reason: Option<&str>) -> bool {
    matches!(reason, Some("accepted_elsewhere" | "rejected_elsewhere"))
}

/// A call that began, or why it did not.
pub(super) fn answer(
    call: std::result::Result<CallHandle, CallError>,
) -> std::result::Result<Box<CallHandle>, &'static str> {
    call.map(Box::new).map_err(|e| match e {
        CallError::NoDevices => {
            t("Ada yang tidak bisa ditelepon lewat WhatsApp. Pilih orang lain.")
        }
        _ => t("Panggilan tidak tersambung. Coba lagi, atau pakai HP kamu."),
    })
}

/// Also tells the other side.
fn end(handle: CallHandle) {
    tokio::spawn(async move { handle.terminate().await });
}

/// Whether they are seen from now on; `None` if this changes nothing.
fn seen(state: VideoState) -> Option<bool> {
    match state {
        VideoState::Enabled | VideoState::UpgradeAccept => Some(true),
        VideoState::Disabled | VideoState::Paused | VideoState::Stopped => Some(false),
        _ => None,
    }
}

/// They do not want to see us, or did not answer that.
fn refused(state: VideoState) -> bool {
    use VideoState::{Error, UpgradeReject, UpgradeRejectByTimeout};
    matches!(state, UpgradeReject | UpgradeRejectByTimeout | Error)
}

/// They ask no longer.
fn gave_up(state: VideoState) -> bool {
    use VideoState::{UpgradeCancel, UpgradeCancelByTimeout};
    matches!(state, UpgradeCancel | UpgradeCancelByTimeout)
}

/// Tells how a call goes on until it is over.
async fn watch(handle: CallHandle, number: u64, linked: bool, inbox: mpsc::UnboundedSender<From>) {
    if let Some(mut events) = handle.take_events() {
        let inbox = inbox.clone();
        tokio::spawn(async move {
            while let Ok(event) = events.recv().await {
                if inbox.send(From::CallTold(number, event)).is_err() {
                    break;
                }
            }
        });
    }
    let began = Instant::now();
    let mut told = None;
    let mut left = None;
    loop {
        tokio::select! {
            () = handle.wait_ended() => break,
            () = tokio::time::sleep(Duration::from_millis(400)) => {}
        }
        // With several people WhatsApp only says who is there.
        let others = group_calls::others(&handle);
        let stage = match (others, handle.phase()) {
            _ if handle.media_connected() => Stage::Active,
            (Some(true), _) => Stage::Active,
            (Some(false), _) if told == Some(Stage::Active) => Stage::Active,
            (Some(false), _) | (None, Some(CallPhase::Ringing)) => Stage::Ringing,
            (None, Some(CallPhase::Connecting | CallPhase::Active)) => Stage::Connecting,
            _ => Stage::Calling,
        };
        let waited = stage != Stage::Active && began.elapsed() > PATIENCE;
        // Everybody else is gone. Others can still come with a link.
        left = match others {
            Some(false) if stage == Stage::Active && !linked => left.or(Some(Instant::now())),
            _ => None,
        };
        if waited || left.is_some_and(|since: Instant| since.elapsed() > ALONE) {
            handle.terminate().await;
            break;
        }
        if told != Some(stage) && inbox.send(From::CallStage(number, stage)).is_err() {
            break;
        }
        told = Some(stage);
    }
    let _ = inbox.send(From::CallDown(number));
}

impl Engine<'_> {
    pub fn call(&mut self, call: &IncomingCall) -> Result<()> {
        match &call.action {
            CallAction::Offer {
                call_id,
                call_creator,
                caller_pn,
                is_video,
                group_jid,
                ..
            } => {
                if let Some(number) = caller_pn {
                    self.ingest(|i| i.link(call_creator, number))?;
                }
                // The list of the people can name the group too.
                let listed = call.group.as_ref().and_then(|g| g.group_jid.as_ref());
                let group = group_jid.as_ref().or(listed);
                // Without a list of the people there is nothing to answer.
                let whole = group.is_none() || call.group.is_some();
                let offer = whole.then(|| Box::new(call.clone()));
                self.ring(call_id, call_creator, group, *is_video, offer)
            }
            CallAction::OfferNotice {
                call_id,
                call_creator,
                is_video,
                ..
            } => {
                let group = Some(&call.from).filter(|from| from.server == Server::Group);
                self.ring(call_id, call_creator, group, *is_video, None)
            }
            CallAction::Terminate {
                call_id, reason, ..
            } => {
                let time = call.timestamp.map_or(self.server_now(), |t| t.as_secs());
                self.call_over(call_id, !answered(reason.as_deref()), time)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn ring(
        &mut self,
        id: &str,
        caller: &Jid,
        group: Option<&Jid>,
        video: bool,
        offer: Option<Box<IncomingCall>>,
    ) -> Result<()> {
        let address = ingest::id(caller);
        // The offer can come twice, and our own calls from the phone are no news.
        if self.ringing.contains_key(id) || self.is_me(&address)? {
            return Ok(());
        }
        let person = self.store.canonical(&address)?;
        let who = self.store.person_name(&person)?;
        let several = group.is_some() || offer.as_ref().is_some_and(|o| group_calls::is_group(o));
        let what = match (several, video) {
            (false, true) => t("Panggilan video masuk"),
            (false, false) => t("Panggilan suara masuk"),
            (true, true) => t("Panggilan video grup masuk"),
            (true, false) => t("Panggilan suara grup masuk"),
        };
        let (chat, name, what) = match group {
            Some(group) => {
                let chat = ingest::id(group);
                let name = self.store.chat_name(&chat)?;
                (chat, name, say!("{what} dari {who}", what, who))
            }
            None => (person, who, what.to_string()),
        };
        let settings = self.store.settings()?;
        let wanted = match video {
            true => settings.video_calls,
            false => settings.voice_calls,
        };
        // Turned off here, it only rings on the phone. It is still noted down if missed.
        if wanted {
            (self.updates)(UiUpdate::Ringing {
                can_answer: offer.is_some(),
                video,
                call: id.into(),
                chat: chat.clone(),
                name,
                what,
            });
        }
        let call = Ringing {
            chat,
            video,
            offer,
            until: super::Instant::now() + RINGS_FOR,
        };
        self.ringing.insert(id.into(), call);
        Ok(())
    }

    /// Notes one down that the phone, or this PC, knows of.
    pub(super) fn past_call(
        &mut self,
        id: Option<&str>,
        creator: Option<&Jid>,
        mine: bool,
        r: &whatsapp_rust::waproto::whatsapp::CallLogRecord,
    ) -> Result<()> {
        use whatsapp_rust::waproto::whatsapp::call_log_record::CallResult as R;
        let group = r.group_jid.as_deref().filter(|g| g.ends_with("@g.us"));
        let mut others = vec![];
        for p in r.participants.iter().filter_map(|p| p.user_jid.as_deref()) {
            if let Ok(jid) = p.parse::<Jid>() {
                let address = ingest::id(&jid);
                if !self.is_me(&address)? {
                    others.push(address);
                }
            }
        }
        let creator = creator.map(ingest::id);
        let who = match (group, mine) {
            (Some(group), _) => Some(group.to_string()),
            (None, true) => others.into_iter().next(),
            (None, false) => creator.or_else(|| others.into_iter().next()),
        };
        // The creator can be ourselves where the direction is unknown.
        let who = match who {
            Some(who) if !self.is_me(&who)? => who,
            _ => return Ok(()),
        };
        let outcome = match r.call_result {
            Some(R::CONNECTED | R::ACCEPTEDELSEWHERE | R::ONGOING) => Outcome::Answered,
            Some(R::REJECTED) => Outcome::Declined,
            Some(R::UPCOMING) => return Ok(()),
            _ => Outcome::Missed,
        };
        let (Some(id), Some(started)) = (id.or(r.call_id.as_deref()), r.start_time) else {
            return Ok(());
        };
        self.store.add_call(&PastCall {
            id: id.into(),
            chat: who,
            name: String::new(),
            mine,
            video: r.is_video == Some(true),
            // Some devices write milliseconds.
            started: if started > 1 << 36 {
                started / 1000
            } else {
                started
            },
            seconds: r.duration.unwrap_or(0).clamp(0, 1 << 24) as u32,
            outcome,
        })?;
        self.calls_changed = true;
        Ok(())
    }

    /// Notes down the call we took part in.
    fn note_talk(&mut self, talk: &Talk, declined: bool) {
        let Some(handle) = &talk.handle else { return };
        // The call of a link belongs to no chat.
        if talk.shown.chat.is_empty() {
            return;
        }
        let seconds = talk
            .began
            .map_or(0, |b| b.elapsed().as_secs().max(1) as u32);
        let noted = self.store.add_call(&PastCall {
            id: handle.call_id().into(),
            chat: talk.shown.chat.clone(),
            name: String::new(),
            mine: talk.mine,
            video: talk.shown.video,
            started: self.server_now() - i64::from(seconds),
            seconds,
            outcome: match talk.began {
                Some(_) => Outcome::Answered,
                None if declined => Outcome::Declined,
                None => Outcome::Missed,
            },
        });
        // Without the note only the list lacks a line.
        self.calls_changed |= noted.is_ok();
    }

    /// How they end will not be heard.
    pub(super) fn stop_ringing(&mut self) {
        for call in std::mem::take(&mut self.ringing).into_keys() {
            (self.updates)(UiUpdate::RingingOver(call));
        }
    }

    /// For calls whose end never reached us.
    pub(super) fn stop_long_ringing(&mut self, at: super::Instant) -> Result<()> {
        let over = self.ringing.iter().filter(|(_, r)| at >= r.until);
        let over: Vec<String> = over.map(|(id, _)| id.clone()).collect();
        let began = self.server_now() - RINGS_FOR.as_secs() as i64;
        over.iter()
            .try_for_each(|id| self.call_over(id, true, began))
    }

    /// It rings no more. `missed`: nobody answered or declined it.
    pub fn call_over(&mut self, id: &str, missed: bool, time: i64) -> Result<()> {
        // Unknown ones were never told about, or are over already.
        let Some(call) = self.ringing.remove(id) else {
            return Ok(());
        };
        (self.updates)(UiUpdate::RingingOver(id.into()));
        match missed {
            true => self.missed_call(id, call.chat, Some(call.video), time),
            false => Ok(()),
        }
    }

    /// Turns microphone and speaker on, or says why there is no call.
    pub(super) fn pick_up(
        &mut self,
        chat: String,
        stage: Stage,
        video: bool,
    ) -> Result<Option<(u64, Ends)>> {
        if self.talk.is_some() {
            self.error("Akhiri dulu panggilan yang sedang berjalan.");
            return Ok(None);
        }
        if !self.connected_or_error() {
            return Ok(None);
        }
        let settings = self.store.settings()?;
        let devices = devices(&settings);
        // Whatever runs the tests may have neither, and nobody should be heard there.
        let line = match cfg!(test) {
            true => Some(Line::unplugged()),
            false => Line::open(devices[0], devices[1]),
        };
        let Some(line) = line else {
            self.error(&crate::say!(
                "Mikrofon atau speaker tidak bisa dipakai. Cek pengaturan suara {platform}.",
                platform = crate::lang::platform()
            ));
            return Ok(None);
        };
        line.less_echo(settings.less_echo);
        self.talks += 1;
        let shown = Call {
            name: match chat.ends_with("@g.us") {
                true => self.store.chat_name(&chat)?,
                false => self.store.person_name(&chat)?,
            },
            chat,
            stage,
            video,
            ..Call::default()
        };
        let ends = (line.heard.clone(), line.said.clone());
        self.talk = Some(Talk {
            number: self.talks,
            shown,
            handle: None,
            mine: stage == Stage::Calling,
            began: None,
            sight: Sight::default(),
            party: Party::default(),
            line,
            devices,
        });
        self.tell_call();
        Ok(Some((self.talks, ends)))
    }

    /// Something else was chosen, perhaps in the middle of a call.
    pub(super) fn use_devices(&mut self, settings: &Settings) {
        let Some(talk) = &mut self.talk else { return };
        talk.line.less_echo(settings.less_echo);
        let new = devices(settings);
        let old = std::mem::replace(&mut talk.devices, new);
        let heard = new[0] == old[0] || talk.line.hear_with(new[0]);
        let spoken = new[1] == old[1] || talk.line.speak_with(new[1]);
        let filmed = new[2] != old[2] && !talk.shown.shares;
        if let (true, Some(eye)) = (filmed, &talk.sight.eye) {
            eye.see_with(View::Webcam(new[2]));
        }
        if !heard || !spoken {
            self.error(&crate::say!(
                "Mikrofon atau speaker tidak bisa dipakai. Cek pengaturan suara {platform}.",
                platform = crate::lang::platform()
            ));
        }
    }

    pub(super) fn tell_call(&self) {
        let call = self.talk.as_ref().map(|t| t.shown.clone());
        (self.updates)(UiUpdate::Call(call));
    }

    /// Prepares the pictures of the call. The camera turns on only for `camera`.
    pub(super) fn look_with_camera(&mut self, camera: bool) -> Option<Sights> {
        let talk = self.talk.as_mut()?;
        talk.shown.camera = camera;
        let webcam = View::Webcam(talk.devices[2]);
        self.look(camera.then_some(webcam))
    }

    /// The same with whatever is to be shown to the others.
    pub(super) fn look(&mut self, view: Option<View>) -> Option<Sights> {
        let inbox = self.network.as_ref()?.inbox.clone();
        let talk = self.talk.as_mut()?;
        let (number, sight) = (talk.number, &mut talk.sight);
        let updates = self.updates.clone();
        let tell = move || updates(UiUpdate::Seen);
        let screen = sight.screen.get_or_insert_with(|| {
            (self.updates)(UiUpdate::Faces(sight.faces.clone()));
            // Nobody announces the video of a call that began with one: it is just there.
            let (tell, met) = (tell.clone(), std::sync::Once::new());
            let first = inbox.clone();
            let tell = move || {
                met.call_once(|| drop(first.send(From::CallSees(number))));
                tell();
            };
            let inbox = inbox.clone();
            let lost = move || drop(inbox.send(From::CallLost(number)));
            screen(&sight.faces, tell, lost)
        });
        let screen = screen.clone();
        let (out, coded) = bounded(1);
        // The one from before is off before the new one starts: only one of them can have it.
        (sight.eye, sight.dark) = (None, Some(out));
        let Some(view) = view else {
            return Some((coded, screen));
        };
        let failed = move |shares| {
            if shares {
                let why = t("Yang kamu bagikan sudah tertutup. Panggilannya tetap jalan.");
                let _ = inbox.send(From::ShareOver(number, why));
                return;
            }
            let why = here(
                t(
                    "Kamera tidak bisa dipakai. Cek kabelnya, lalu izinkan aplikasi desktop di Pengaturan Windows, Privasi, Kamera.",
                ),
                t(
                    "Kamera tidak bisa dipakai. Cek kabelnya, dan pastikan akunmu boleh memakai kamera.",
                ),
            );
            let _ = inbox.send(From::CallBlind(number, why));
        };
        let (eye, coded) = Eye::open(view, sight.faces.mine.clone(), tell, failed);
        (sight.eye, sight.dark) = (Some(eye), None);
        Some((coded, screen))
    }

    pub fn start_call(&mut self, chat: &str, video: bool) -> Result<()> {
        let chat = self.store.canonical(chat)?;
        let jid = match chat.parse::<Jid>() {
            Ok(jid) if matches!(jid.server, Server::Pn | Server::Lid) => jid,
            _ => {
                self.error("Chat ini tidak bisa ditelepon.");
                return Ok(());
            }
        };
        let Some((talk, (heard, said))) = self.pick_up(chat, Stage::Calling, video)? else {
            return Ok(());
        };
        let sights = match video {
            true => self.look_with_camera(true),
            false => None,
        };
        self.tell_call();
        self.ask(move |client| async move {
            let voip = client.voip();
            let mut call = voip.call(&jid).audio(heard, said);
            if let Some((source, sink)) = sights {
                call = call.video(source, sink);
            }
            Some(From::CallUp(talk, answer(call.start().await)))
        });
        Ok(())
    }

    pub fn answer_call(&mut self, id: &str, camera: bool) -> Result<()> {
        let answerable = self.ringing.get(id).filter(|r| r.offer.is_some());
        let Some((chat, video)) = answerable.map(|r| (r.chat.clone(), r.video)) else {
            return Ok(());
        };
        let Some((talk, ends)) = self.pick_up(chat, Stage::Connecting, video)? else {
            return Ok(());
        };
        let sights = match video {
            true => self.look_with_camera(camera),
            false => None,
        };
        self.tell_call();
        let Some(offer) = self.ringing.remove(id).and_then(|r| r.offer) else {
            return Ok(());
        };
        (self.updates)(UiUpdate::RingingOver(id.into()));
        if group_calls::is_group(&offer) {
            return self.answer_group(talk, offer, ends, sights);
        }
        let (heard, said) = ends;
        self.ask(move |client| async move {
            let voip = client.voip();
            let mut call = voip.accept(&offer).audio(heard, said);
            if let Some((source, sink)) = sights {
                call = call.video(source, sink);
            }
            Some(From::CallUp(talk, answer(call.start().await)))
        });
        Ok(())
    }

    pub fn decline_call(&mut self, id: &str) -> Result<()> {
        let offer = self.ringing.get_mut(id).and_then(|r| r.offer.take());
        if let Some(offer) = offer {
            self.ask(move |client| async move {
                let declined = client.voip().reject(&offer).await;
                let failed = t("Panggilan belum bisa ditolak. Tolak di HP kamu.");
                declined.err().map(|_| From::Problem(failed.into()))
            });
        }
        // One that only the phone can answer just stops ringing here.
        self.call_over(id, false, 0)
    }

    /// WhatsApp took the call on, or did not.
    pub(super) fn call_up(
        &mut self,
        number: u64,
        handle: std::result::Result<CallHandle, &'static str>,
    ) -> Result<()> {
        let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) else {
            // Given up meanwhile.
            if let Ok(handle) = handle {
                end(handle);
            }
            return Ok(());
        };
        let handle = match handle {
            Ok(handle) => handle,
            Err(why) => {
                self.talk = None;
                self.tell_call();
                self.error(why);
                return Ok(());
            }
        };
        talk.handle = Some(handle.clone());
        (talk.shown.lobby, talk.party.joining) = (false, None);
        let linked = !talk.shown.link.is_empty();
        if talk.shown.muted {
            // Turned off before there was anybody to tell.
            let handle = handle.clone();
            tokio::spawn(async move { drop(handle.set_muted(true).await) });
        }
        if talk.shown.video && !talk.shown.camera {
            // Answered without a camera: otherwise they would wait for a picture.
            let handle = handle.clone();
            tokio::spawn(async move { handle.stop_video().await });
        }
        if let Some(n) = &self.network {
            tokio::spawn(watch(handle, number, linked, n.inbox.clone()));
        }
        self.show_people(number)
    }

    pub(super) fn call_stage(&mut self, number: u64, stage: Stage) {
        if let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) {
            talk.shown.stage = stage;
            if stage == Stage::Active {
                talk.began.get_or_insert_with(Instant::now);
            }
            self.tell_call();
        }
    }

    pub(super) fn call_down(&mut self, number: u64) {
        if let Some(talk) = self.talk.take_if(|t| t.number == number) {
            self.note_talk(&talk, false);
            self.tell_call();
            if talk.shown.stage != Stage::Active {
                self.error("Panggilan tidak tersambung.");
            }
        }
    }

    pub fn hang_up(&mut self) {
        if let Some(talk) = self.talk.take() {
            self.note_talk(&talk, true);
            self.tell_call();
            if let Some(handle) = talk.handle {
                end(handle);
            }
        }
    }

    /// Turns our camera on or off.
    pub fn film(&mut self, on: bool) {
        let Some(talk) = self.talk.as_mut().filter(|t| t.shown.camera != on) else {
            return;
        };
        if talk.shown.shares {
            // The camera has to wait until the screen is not shown any more.
            return;
        }
        let handle = talk.handle.clone();
        if !on {
            // The light goes out at once, whatever happens to the message about it. Before
            // WhatsApp took the call on, `call_up` sends that message.
            (talk.sight.eye, talk.shown.camera) = (None, false);
            self.tell_call();
            if let Some(handle) = handle {
                tokio::spawn(async move { handle.stop_video().await });
            }
            return;
        }
        let Some(handle) = handle else { return };
        if talk.sight.asked.is_some() {
            return self.answer_video(Some(true));
        }
        let running = std::mem::replace(&mut talk.shown.video, true);
        let number = talk.number;
        let Some((source, sink)) = self.look_with_camera(true) else {
            return;
        };
        self.tell_call();
        self.ask(move |_| async move {
            let on = match running {
                true => handle.resume_video(source, sink).await,
                false => handle.start_video(source, sink).await,
            };
            let failed = From::CallBlind(number, t("Kamera belum bisa dinyalakan. Coba lagi."));
            if on.is_err() {
                return Some(failed);
            }
            for _ in 0..if running { 0 } else { ASKED } {
                tokio::time::sleep(ASK_AGAIN).await;
                // An error means that they answered.
                if handle.re_request_video_upgrade().await.is_err() {
                    break;
                }
            }
            None
        });
    }

    /// Answers their question for video. They ask no more either way.
    pub fn answer_video(&mut self, camera: Option<bool>) {
        let Some(talk) = &mut self.talk else { return };
        talk.shown.asks = false;
        let request = talk.sight.asked.take().zip(talk.handle.clone());
        let number = talk.number;
        let (Some((token, handle)), Some(camera)) = (request, camera) else {
            return self.tell_call();
        };
        (talk.shown.video, talk.shown.sees) = (true, true);
        let Some((source, sink)) = self.look_with_camera(camera) else {
            return;
        };
        self.tell_call();
        self.ask(move |_| async move {
            if handle.accept_video(token, source, sink).await.is_err() {
                return Some(From::CallBlind(
                    number,
                    t("Videonya belum bisa dibuka. Coba lagi."),
                ));
            }
            if !camera {
                let _ = handle.stop_video().await;
            }
            None
        });
    }

    pub(super) fn call_told(&mut self, number: u64, event: CallEvent) -> Result<()> {
        if self.party_told(number, &event)? {
            return Ok(());
        }
        let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) else {
            return Ok(());
        };
        let (state, token) = match event {
            CallEvent::VideoKeyframeNeeded => {
                if let Some(eye) = &talk.sight.eye {
                    eye.whole_picture();
                }
                return Ok(());
            }
            CallEvent::PeerVideoStateChanged {
                state,
                upgrade_token,
                ..
            } => (state, upgrade_token),
            _ => return Ok(()),
        };
        if refused(state) && talk.shown.camera && !talk.shown.sees {
            self.call_blind(number, t("Video tidak diterima. Panggilannya tetap jalan."));
            return Ok(());
        }
        if let Some(sees) = seen(state) {
            talk.shown.sees = sees;
            talk.shown.video |= sees;
        }
        if token.is_some() || gave_up(state) || seen(state).is_some() {
            talk.shown.asks = token.is_some();
            talk.sight.asked = token;
        }
        self.tell_call();
        Ok(())
    }

    /// Their first picture has come.
    pub(super) fn call_sees(&mut self, number: u64) {
        if let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) {
            talk.shown.sees = true;
            self.tell_call();
        }
    }

    pub(super) fn call_lost(&self, number: u64) {
        let talk = self.talk.as_ref().filter(|t| t.number == number);
        if let Some(handle) = talk.and_then(|t| t.handle.as_ref()) {
            handle.request_peer_keyframe(KeyframeUrgency::Immediate);
        }
    }

    pub(super) fn call_blind(&mut self, number: u64, why: &str) {
        let Some(talk) = self.talk.as_mut().filter(|t| t.number == number) else {
            return;
        };
        (talk.sight.eye, talk.shown.camera) = (None, false);
        if let Some(handle) = talk.handle.clone() {
            tokio::spawn(async move { handle.stop_video().await });
        }
        self.tell_call();
        self.error(why);
    }

    pub fn mute_call(&mut self, on: bool) {
        let Some(talk) = &mut self.talk else { return };
        if let Some(chorus) = &talk.party.chorus {
            // First of all here: what is said from now on goes nowhere.
            chorus.mute(on);
        }
        talk.shown.muted = on;
        let handle = talk.handle.clone();
        self.tell_call();
        // Before WhatsApp took the call on, `call_up` tells it.
        let Some(handle) = handle else { return };
        tokio::spawn(async move {
            // The sound stops or goes on here either way.
            let _ = handle.set_muted(on).await;
        });
    }

    /// One that came while this PC was away, or just ended.
    pub fn missed_call(
        &mut self,
        id: &str,
        chat: String,
        video: Option<bool>,
        time: i64,
    ) -> Result<()> {
        let chat = self.store.canonical(&chat)?;
        let is_group = chat.ends_with("@g.us");
        if chat.ends_with("@call") || self.is_me(&chat)? {
            return Ok(());
        }
        let what = match video {
            Some(true) => t("Panggilan video tak terjawab"),
            Some(false) => t("Panggilan suara tak terjawab"),
            None => t("Panggilan tak terjawab"),
        };
        self.store.add_call(&PastCall {
            id: id.into(),
            chat: chat.clone(),
            name: String::new(),
            mine: false,
            video: video == Some(true),
            started: time,
            seconds: 0,
            outcome: Outcome::Missed,
        })?;
        self.calls_changed = true;
        self.store.upsert_chat(&chat, "", is_group)?;
        // Not counted as unread: there is nothing to send a read receipt for.
        let new = self.store.insert_message(&NewMessage {
            key: MessageKey {
                chat: chat.clone(),
                sender: chat.clone(),
                id: format!("call-{id}"),
            },
            timestamp: time,
            kind: Kind::Call,
            body: what.into(),
            quoted_id: None,
            status: Status::Read,
            address: String::new(),
            mentions: vec![],
            forwarded: false,
            expires_at: None,
            media: None,
        })?;
        if new {
            self.changed.insert(chat.clone());
            (self.updates)(UiUpdate::Notice {
                title: self.store.chat_name(&chat)?,
                chat,
                body: what.into(),
                discreet: what.into(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_about_video_means_one_thing() {
        use VideoState::*;
        for (state, sees, no, over) in [
            (Enabled, Some(true), false, false),
            (UpgradeAccept, Some(true), false, false),
            (Stopped, Some(false), false, false),
            (Paused, Some(false), false, false),
            (UpgradeReject, None, true, false),
            (UpgradeRejectByTimeout, None, true, false),
            (UpgradeCancel, None, false, true),
            (UpgradeRequestV2, None, false, false),
            (Unknown(77), None, false, false),
        ] {
            assert_eq!(
                (seen(state), refused(state), gave_up(state)),
                (sees, no, over)
            );
        }
    }
}
