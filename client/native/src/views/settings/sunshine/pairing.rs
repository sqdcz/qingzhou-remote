//! Session-scoped approval and correlation for an embedded Moonlight client.
use super::pairing_match::matching_device;
use super::{controller::Status, management};
use crate::net::transport::Outbox;
use qzoj_proto::{serialize, Control, Kind};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const REQUEST_LIFETIME: Duration = Duration::from_secs(45);
const PAIRING_WINDOW: Duration = Duration::from_secs(20);
const LIST_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(250);
static PENDING: Mutex<Weak<Pending>> = Mutex::new(Weak::new());
const WAITING: u8 = 0;
const POSTING: u8 = 1;
const DONE: u8 = 2;

pub(super) fn stop_sharing() {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap()).upgrade();
    if let Some(pending) = pending {
        pending.abort();
    }
}

pub(crate) struct Pending {
    id: Zeroizing<[u8; 16]>,
    pin: Mutex<Option<Zeroizing<String>>>,
    outbox: Outbox,
    session_stop: Arc<AtomicBool>,
    bridge_stop: Arc<AtomicBool>,
    deadline: Instant,
    phase: AtomicU8,
}

pub(crate) fn request(
    outbox: Outbox,
    session_stop: Arc<AtomicBool>,
    bridge_stop: Arc<AtomicBool>,
    id: [u8; 16],
    pin: u16,
) -> Option<Arc<Pending>> {
    if id == [0; 16] || pin > 9999 || session_stop.load(Ordering::Acquire) {
        let _ = send(&outbox, Control::StreamPairingFailed { request: id });
        return None;
    }
    let mut slot = PENDING.lock().unwrap();
    if slot.upgrade().is_some_and(|pending| pending.active()) {
        let _ = send(&outbox, Control::StreamPairingFailed { request: id });
        return None;
    }
    let pending = Arc::new(Pending {
        id: Zeroizing::new(id),
        pin: Mutex::new(Some(Zeroizing::new(format!("{pin:04}")))),
        outbox,
        session_stop,
        bridge_stop,
        deadline: Instant::now() + REQUEST_LIFETIME,
        phase: AtomicU8::new(WAITING),
    });
    *slot = Arc::downgrade(&pending);
    Some(pending)
}

fn send(outbox: &Outbox, message: Control) -> Result<(), String> {
    let payload = Zeroizing::new(serialize(&message));
    outbox.try_send_raw(Kind::Control, &payload)
}

impl Pending {
    fn active(&self) -> bool {
        self.phase.load(Ordering::Acquire) != DONE
            && !self.bridge_stop.load(Ordering::Acquire)
            && !self.session_stop.load(Ordering::Acquire)
            && Instant::now() < self.deadline
    }

    pub(crate) fn expire(&self) {
        if Instant::now() >= self.deadline {
            self.abort();
        }
    }

    pub(crate) fn finished(&self) -> bool {
        self.phase.load(Ordering::Acquire) == DONE
    }

    pub(crate) fn cancel(&self, id: &[u8; 16]) {
        if self.is_request(id) {
            self.abort();
        }
    }

    pub(crate) fn is_request(&self, id: &[u8; 16]) -> bool {
        bool::from(self.id.ct_eq(id))
    }

    pub(crate) fn abort(&self) {
        self.finish(false);
    }

    fn finish(&self, approved: bool) {
        let previous = self.phase.swap(DONE, Ordering::AcqRel);
        if previous != DONE {
            self.pin.lock().unwrap().take();
            if previous == POSTING && !approved {
                self.bridge_stop.store(true, Ordering::Release);
            }
            if !approved && !self.session_stop.load(Ordering::Acquire) {
                let _ = send(
                    &self.outbox,
                    Control::StreamPairingFailed { request: *self.id },
                );
            }
        }
    }
}

fn run(
    pending: &Pending,
    manager: management::PairingManager,
    pin: Zeroizing<String>,
    sharing: &AtomicBool,
) -> Result<(), ()> {
    let name = Zeroizing::new(format!(
        "qz-{}",
        &*Zeroizing::new(hex::encode(&*pending.id))
    ));
    let usable = || pending.active() && sharing.load(Ordering::Acquire);
    if !usable() {
        return Err(());
    }
    // Refuse an identifier already present before the client is allowed to start.
    let devices = manager.list(LIST_TIMEOUT).map_err(|_| ())?;
    if matching_device(&devices, &name, None)?.is_some() || !usable() {
        return Err(());
    }
    send(
        &pending.outbox,
        Control::StreamPairingReady {
            request: *pending.id,
            certificate_sha256: manager.certificate_sha256(),
        },
    )
    .map_err(|_| ())?;

    let deadline = pending.deadline.min(Instant::now() + PAIRING_WINDOW);
    let mut candidate = None;
    while usable() && Instant::now() < deadline {
        let devices = manager.list(LIST_TIMEOUT).map_err(|_| ())?;
        if let Some(device) = matching_device(&devices, &name, candidate.as_ref())? {
            if candidate.is_some() {
                let time_left = deadline.saturating_duration_since(Instant::now());
                if !usable() || time_left.is_zero() {
                    break;
                }
                if pending
                    .phase
                    .compare_exchange(WAITING, POSTING, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    break;
                }
                if !usable() {
                    break;
                }
                let result = manager.pair(device.clone(), pin, time_left).map_err(|_| ());
                pending.finish(result.is_ok());
                if result.is_err() {
                    manager.cancel(device.clone(), LIST_TIMEOUT);
                }
                return result;
            }
            candidate = Some(device.clone());
        }
        thread::sleep(POLL_INTERVAL);
    }
    if let Some(device) = candidate {
        manager.cancel(device, LIST_TIMEOUT);
    }
    Err(())
}

fn start_pairing(pending: &Arc<Pending>, status: &Status) {
    let (Some(form), Some(sharing)) = (&status.form, &status.pairing) else { return };
    if !pending.active() || !sharing.load(Ordering::Acquire) { return; }
    let Some(pin) = pending.pin.lock().unwrap().take() else { return };
    let credentials = form.lock().unwrap().pairing_credentials();
    let request = pending.clone();
    let sharing = sharing.clone();
    let task = thread::Builder::new()
        .name("sunshine-pairing".into())
        .spawn(move || {
            let result = management::pairing_manager(credentials)
                .map_err(|_| ())
                .and_then(|manager| run(&request, manager, pin, &sharing));
            request.finish(result.is_ok());
        });
    if task.is_err() { pending.abort(); }
}

// This is called from the session pump even when the settings panel is closed.
// A pending request from another connection must never inherit this grant.
pub(crate) fn service_approved_pairing(
    ctx: &egui::Context,
    session: &Arc<AtomicBool>,
    approved: impl FnOnce() -> bool,
) {
    let Some(pending) = PENDING.lock().unwrap().upgrade() else { return };
    if !Arc::ptr_eq(&pending.session_stop, session) || !pending.active()
        || pending.bridge_stop.load(Ordering::Acquire)
        || pending.pin.lock().unwrap().is_none() || !approved() { return; }
    let status = super::controller::Controller::get(ctx).snapshot();
    if super::check_status(&status).is_ok() {
        start_pairing(&pending, &status);
    }
}

pub(super) fn show(ui: &mut egui::Ui, status: &Status) {
    let pending = PENDING.lock().unwrap().upgrade();
    let Some(pending) = pending.filter(|request| request.active()) else {
        return;
    };
    ui.ctx().request_repaint_after(POLL_INTERVAL);
    ui.group(|ui| {
        ui.strong("当前会话请求添加串流设备");
        ui.label("核对会话中的对方设备。仅在允许该设备保存串流配对时确认。");
        let started = pending.pin.lock().unwrap().is_none();
        if started {
            ui.label("正在配对…");
        } else if status.form.is_some() && status.pairing.is_some() {
            if ui.button("允许本次配对").clicked() {
                start_pairing(&pending, status);
            }
        } else {
            ui.label("本机管理服务不支持自动配对。可使用手动配对。");
            pending.abort();
        }
        if ui.button("取消配对").clicked() {
            pending.abort();
        }
    });
}
