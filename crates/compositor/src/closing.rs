use super::{Compositor, WlSurface};
use core::time::Duration;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use std::{os::fd::OwnedFd, sync::mpsc};
use tehuti_core::choice::{Choice, Entry, Open, Outcome, Slot};

const WAIT: Duration = Duration::from_secs(10);
const STRAY_PRESS: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
pub(super) struct Requests {
    pending: Vec<Request>,
    offered: Option<Offer>,
}

#[derive(Debug)]
struct Offer {
    key: WlSurface,
    question: Choice,
    opened: Duration,
}

#[derive(Debug)]
struct Request {
    key: WlSurface,
    due: Duration,
    owner: Owner,
    earlier_dialogs: Vec<WlSurface>,
    asking: bool,
}

#[derive(Debug)]
enum Owner {
    Local(OwnedFd),
    Satellite(mpsc::Receiver<Option<OwnedFd>>),
    Unknown,
}

fn process_handle(pid: u32) -> Option<OwnedFd> {
    if pid <= 1 || pid == std::process::id() || crate::xwayland::is_satellite(pid) {
        return None;
    }
    let process = Pid::from_raw(i32::try_from(pid).ok()?)?;
    pidfd_open(process, PidfdFlags::empty()).ok()
}

impl Compositor {
    pub(super) fn request_close(&mut self, key: &WlSurface) {
        if self.closing.pending.iter().any(|request| request.key == *key) {
            return;
        }
        if self.placement.focused() == Some(key) {
            self.dispatch.close_keyboard();
            self.finish_control_keyboard();
        }
        let Some(toplevel) = self.placement.window(key).and_then(|window| window.toplevel()) else {
            return;
        };
        let owner = self.close_owner(key).unwrap_or(Owner::Unknown);
        let earlier_dialogs = self.dialogs(key).collect();
        toplevel.send_close();
        self.closing.pending.push(Request {
            key: key.clone(),
            due: self.clock_elapsed().saturating_add(WAIT),
            owner,
            earlier_dialogs,
            asking: false,
        });
    }

    fn dialogs(&self, key: &WlSurface) -> impl Iterator<Item = WlSurface> {
        self.placement
            .windows()
            .filter_map(|window| window.toplevel())
            .filter(move |toplevel| toplevel.parent().as_ref() == Some(key))
            .map(|toplevel| toplevel.wl_surface().clone())
    }

    pub(super) fn note_client_press(&mut self) {
        if !self.closing.pending.is_empty()
            && let Some(key) = self.placement.focused().cloned()
        {
            self.finish_close(&key);
        }
    }

    fn follow_dialogs(&mut self, now: Duration) {
        let mut requests = core::mem::take(&mut self.closing.pending);
        let mut answered = Vec::new();
        requests.retain_mut(|request| {
            if self
                .dialogs(&request.key)
                .any(|dialog| !request.earlier_dialogs.contains(&dialog))
            {
                request.asking = true;
                request.due = now.saturating_add(WAIT);
                answered.push(request.key.clone());
                return true;
            }
            if request.asking {
                answered.push(request.key.clone());
            }
            !request.asking
        });
        self.closing.pending = requests;
        for key in answered {
            self.withdraw_offer(&key);
        }
    }

    fn close_owner(&self, key: &WlSurface) -> Option<Owner> {
        let pid = u32::try_from(crate::window_context::pid(key, &self.display)?).ok()?;
        if !crate::xwayland::is_satellite(pid) {
            return process_handle(pid).map(Owner::Local);
        }
        let title = Self::toplevel_label(key).1.filter(|title| !title.is_empty())?;
        if self.placement.focused() != Some(key)
            || self
                .placement
                .windows()
                .filter_map(|window| window.toplevel())
                .any(|top| {
                    let other = top.wl_surface();
                    other != key && Self::toplevel_label(other).1.as_ref() == Some(&title)
                })
        {
            return None;
        }
        let (send, receive) = mpsc::channel();
        let _worker = std::thread::Builder::new()
            .spawn(move || {
                let _sent = send.send(x11_owner(&title));
            })
            .ok()?;
        Some(Owner::Satellite(receive))
    }

    pub(super) fn finish_close(&mut self, key: &WlSurface) {
        self.closing.pending.retain(|request| request.key != *key);
        self.withdraw_offer(key);
    }

    fn withdraw_offer(&mut self, key: &WlSurface) {
        if let Some(offer) = self.closing.offered.take_if(|offer| offer.key == *key) {
            self.dispatch.dismiss_choice(&offer.question);
        }
    }

    pub(super) fn closing_notice(&self) -> Option<String> {
        let mut names = self
            .closing
            .pending
            .iter()
            .map(|request| window_name(&request.key));
        let first = names.next()?;
        let mut notice = format!("Closing {first}");
        for name in names {
            notice.push_str("\nClosing ");
            notice.push_str(&name);
        }
        Some(notice)
    }

    pub(super) fn update_closing(&mut self) {
        if self.closing.pending.is_empty() {
            return;
        }
        let now = self.clock_elapsed();
        self.follow_dialogs(now);
        if !self.settle_offer(now) {
            return;
        }
        if self.choice().is_some_and(Open::is_open)
            || self
                .choice_list()
                .is_some_and(tehuti_core::choice_list::List::is_open)
        {
            return;
        }
        if let Some(request) = self.closing.pending.iter_mut().find(|request| now >= request.due) {
            let question = request.question();
            self.closing.offered = Some(Offer {
                key: request.key.clone(),
                question: question.clone(),
                opened: now,
            });
            self.open_choice(question);
        }
    }

    fn settle_offer(&mut self, now: Duration) -> bool {
        let Some(shown) = &self.closing.offered else {
            return true;
        };
        let outcome = self
            .choice()
            .filter(|open| open.choice() == &shown.question)
            .map(Open::outcome);
        if outcome == Some(Outcome::Pending) {
            return false;
        }
        let Some(offer) = self.closing.offered.take() else {
            return true;
        };
        let stray = now.saturating_sub(offer.opened) < STRAY_PRESS;
        let force = outcome == Some(Outcome::Picked(1));
        self.closing
            .pending
            .retain(|request| request.key != offer.key || matches!(request.owner, Owner::Local(_)));
        let Some(request) = self
            .closing
            .pending
            .iter_mut()
            .find(|request| request.key == offer.key)
        else {
            return true;
        };
        request.due = if force && stray {
            now
        } else {
            now.saturating_add(WAIT)
        };
        if force
            && !stray
            && let Owner::Local(handle) = &request.owner
            && let Err(error) = pidfd_send_signal(handle, Signal::KILL)
        {
            tracing::warn!(%error, "force quit failed");
            self.show_notice("Force quit failed");
        }
        true
    }
}

fn window_name(key: &WlSurface) -> String {
    let (app, title) = Compositor::toplevel_label(key);
    title
        .filter(|text| !text.is_empty())
        .or(app)
        .unwrap_or_else(|| "window".into())
        .chars()
        .filter(|character| !character.is_control())
        .take(36)
        .collect()
}

impl Request {
    fn question(&mut self) -> Choice {
        if let Owner::Satellite(receiver) = &self.owner {
            self.owner = receiver
                .try_recv()
                .ok()
                .flatten()
                .map_or(Owner::Unknown, Owner::Local);
        }
        let mut entries = vec![(Slot::South, Entry::new("Wait"))];
        let warning = if matches!(self.owner, Owner::Local(_)) {
            entries.push((Slot::West, Entry::new("Force quit")));
            "Force quit closes all windows of this program"
        } else {
            "Force quit unavailable"
        };
        Choice::placed(format!("{} · {warning}", window_name(&self.key)), entries)
    }
}

fn x11_owner(title: &str) -> Option<OwnedFd> {
    use x11rb::protocol::{
        res::{ClientIdMask, ClientIdSpec, ConnectionExt as _},
        xproto::{AtomEnum, ConnectionExt as _},
    };
    let display = crate::child_process::display()?.to_str()?;
    let (connection, _) = x11rb::connect(Some(display)).ok()?;
    let focus = || Some(connection.get_input_focus().ok()?.reply().ok()?.focus);
    let window = focus().filter(|resource| *resource > 1)?;
    let name = connection
        .intern_atom(true, b"_NET_WM_NAME")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let property = |atom: u32| {
        let reply = connection
            .get_property(false, window, atom, AtomEnum::ANY, 0, 4096)
            .ok()?
            .reply()
            .ok()?;
        (reply.bytes_after == 0 && reply.format == 8).then_some(reply.value)
    };
    let actual = property(name).or_else(|| property(AtomEnum::WM_NAME.into()))?;
    if actual != title.as_bytes() {
        return None;
    }
    let mask = ClientIdMask::LOCAL_CLIENT_PID;
    let ids = connection
        .res_query_client_ids(&[ClientIdSpec { client: window, mask }])
        .ok()?
        .reply()
        .ok()?
        .ids;
    let [owner] = ids.as_slice() else {
        return None;
    };
    let handle = process_handle(*owner.value.first()?)?;
    (owner.spec.mask == mask && focus() == Some(window)).then_some(handle)
}
