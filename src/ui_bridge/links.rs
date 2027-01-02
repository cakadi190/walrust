//! Links that Walrust was started with.
use super::*;
use crate::link::{self, Link};
use std::time::{Duration, Instant};

/// A chat that takes longer to open was not found, and its text is forgotten.
const SOON: Duration = Duration::from_secs(20);

impl State {
    pub(super) fn take_link(&mut self, link: &str) {
        self.show_window();
        if let Some(link) = link::parse(link) {
            (self.link, self.link_text) = (Some(link), None);
        }
    }

    /// Does what the waiting link asks, once connected and nothing is locked.
    pub(super) fn follow_link(&mut self) {
        if !self.online || self.guard.locked {
            return;
        }
        let Some(link) = self.link.take() else {
            return;
        };
        match link {
            Link::Chat { number, text } => {
                self.start_for = 0;
                self.link_text = (!text.is_empty()).then(|| (Instant::now(), text));
                let who = format!("wa.me/{number}");
                self.send(Command::StartChat { who });
            }
            // Joining takes a click: any web page can open such a link.
            Link::Invite(url) => {
                self.open_start(0);
                self.bridge(|b| b.set_start_text(url.as_str().into()));
                self.find_people(&url);
            }
            Link::Call(url) => {
                self.opened_call_link(&url);
            }
        }
    }

    /// Writes what the link brought into its chat, for the user to send.
    pub(super) fn write_link_text(&mut self) {
        let Some((since, text)) = self.link_text.take() else {
            return;
        };
        // What was being written there already is not replaced.
        let empty = self.chat().is_some_and(|c| c.draft.is_empty());
        if since.elapsed() < SOON && empty {
            if let Some(w) = self.window.upgrade() {
                w.invoke_set_composer(text.as_str().into());
            }
            self.save_draft(&text);
        }
    }
}
