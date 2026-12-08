use super::*;
use crate::platform::SystemPointer;

#[derive(Clone, Default)]
pub struct RemoteCursor {
    seq: u64,
    pub clean_version: u64,
    pub x: u32,
    pub y: u32,
    pub source: (u32, u32),
    pub visible: bool,
    pub buttons: u8,
    pub shape: Option<Arc<CursorShape>>,
}

impl RemoteCursor {
    pub(super) fn apply(&mut self, update: CursorFeedback, version: u64) -> bool {
        if version == 0 || update.seq <= self.seq || update.source_w == 0 || update.source_h == 0
            || update.x >= update.source_w || update.y >= update.source_h || update.buttons > 7
            || update.shape.as_ref().is_some_and(|s| !s.valid()) { return false; }
        if self.seq == 0 || self.source != (update.source_w, update.source_h) || update.shape.is_some() {
            self.clean_version = version;
        }
        self.seq = update.seq;
        self.x = update.x;
        self.y = update.y;
        self.source = (update.source_w, update.source_h);
        self.visible = update.visible;
        self.buttons = update.buttons;
        if let Some(shape) = update.shape { self.shape = Some(Arc::new(shape)); }
        true
    }
}

fn cropped_state(pointer: SystemPointer, g: FrameGeometry) -> CursorFeedback {
    let x = i64::from(pointer.x) - i64::from(g.origin.0);
    let y = i64::from(pointer.y) - i64::from(g.origin.1);
    let w = i64::from(g.source.0.max(1));
    let h = i64::from(g.source.1.max(1));
    CursorFeedback {
        seq: 0, x: x.clamp(0, w-1) as u32, y: y.clamp(0, h-1) as u32,
        source_w: w as u32, source_h: h as u32,
        visible: pointer.visible && (0..w).contains(&x) && (0..h).contains(&y),
        buttons: pointer.buttons, shape: None,
    }
}

pub(super) fn start_feedback(geometry: Arc<Mutex<FrameGeometry>>, out: super::super::transport::Outbox, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    thread::Builder::new().name("qz-cursor".into()).spawn(move || {
        let mut previous = None;
        let mut previous_crop = None;
        let mut last_handle = 0;
        let mut last_buttons = 0;
        let mut last_shape = None;
        let mut probe = Instant::now();
        let mut seq = 0;
        while !stop.load(Ordering::Relaxed) {
            // Sample when the writer has room, avoiding a trail of stale moves.
            if !out.capture_backpressured() {
                // SetSystemCursor can replace a bitmap in place. Press/release also rechecks the handle.
                let refresh = probe.elapsed() >= Duration::from_millis(250);
                if refresh { probe = Instant::now(); }
                let (pointer, sampled) = platform::sample_cursor(if refresh { 0 } else { last_handle }, last_buttons);
                last_buttons = pointer.buttons;
                if sampled.is_some() || pointer.handle == 0 { last_handle = pointer.handle; }
                let mut shape = sampled.filter(|new| last_shape.as_ref() != Some(new));
                if let Some(new) = &shape { last_shape = Some(new.clone()); }
                let current = geometry.lock().unwrap();
                let state = cropped_state(pointer, *current);
                let crop = (current.origin, current.source);
                let crop_changed = previous_crop.replace(crop) != Some(crop);
                // A same-size pan also needs a presentation barrier at each viewer.
                if crop_changed && shape.is_none() { shape = last_shape.clone(); }
                if crop_changed || previous.as_ref() != Some(&state) || shape.is_some() {
                    previous = Some(state.clone());
                    seq += 1;
                    let update = CursorFeedback { seq, shape, ..state };
                    if out.send_raw(Kind::Control, &serialize(&Control::CursorFeedback(update))).is_err() { break; }
                }
            }
            thread::sleep(Duration::from_millis(8));
        }
    })?;
    Ok(())
}
