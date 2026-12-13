use std::time::{Duration, Instant};

/// Sample capture opportunities, including the ones skipped because the socket is busy.
/// A stable recovery interval prevents repeated keyframes on an oscillating link.
#[derive(Debug)]
pub(super) struct AdaptiveVideo {
    mode: u8,
    edge: u16,
    kbps: u32,
    fps: u32,
    level: u8,
    since: Instant,
    samples: u32,
    blocked: u32,
    healthy: u8,
}

impl AdaptiveVideo {
    pub(super) fn new(mode: u8, edge: u16, kbps: u32, fps: u32) -> Option<Self> {
        (mode <= 2).then(|| Self { mode, edge, kbps, fps, level: 0, since: Instant::now(), samples: 0, blocked: 0, healthy: 0 })
    }

    pub(super) fn observe(&mut self, busy: bool, now: Instant) -> Option<(u16, u32, u32)> {
        self.samples += 1;
        self.blocked += u32::from(busy);
        if now.duration_since(self.since) < Duration::from_secs(1) || self.samples < 4 { return None; }
        let percent = 100 * self.blocked / self.samples;
        self.since = now;
        self.samples = 0;
        self.blocked = 0;
        let old = self.level;
        let threshold = [10, 20, 30][self.mode as usize];
        if percent >= threshold {
            self.level = (self.level + 1).min(4);
            self.healthy = 0;
        } else if percent <= 3 {
            self.healthy += 1;
            if self.healthy >= 4 {
                self.level = self.level.saturating_sub(1);
                self.healthy = 0;
            }
        } else { self.healthy = 0; }
        if old == self.level { return None; }
        let step = u32::from(self.level);
        let (edge_drop, fps_drop) = match self.mode { 0 => (12, 5), 1 => (8, 9), _ => (0, 15) };
        let edge = (u32::from(self.edge) * (100 - step * edge_drop) / 100).max(640) as u16;
        let kbps = (self.kbps * (100 - step * 17) / 100).max(500);
        let fps = (self.fps * (100 - step * fps_drop) / 100).max(10);
        Some((edge.min(self.edge), kbps.min(self.kbps), fps.min(self.fps)))
    }
}

/// The idle probe deadline is separate from the frame/bitrate budget.
/// Input can cancel only the former. Never discard an encoded reference frame.
pub(crate) struct CapturePacer {
    last_active: Instant,
    idle_probe: Instant,
    next_sample: Instant,
}

impl CapturePacer {
    pub(crate) fn new(now: Instant) -> Self {
        Self { last_active: now, idle_probe: now, next_sample: now }
    }

    pub(crate) fn activate(&mut self, now: Instant) {
        self.last_active = now;
        self.idle_probe = now;
    }

    pub(crate) fn deadline(&self, budget: Instant) -> Instant {
        budget.max(self.idle_probe)
    }

    pub(crate) fn after_frame(&mut self, now: Instant, changed: bool) {
        if changed {
            self.activate(now);
        } else if now.duration_since(self.last_active) >= Duration::from_secs(1) {
            self.idle_probe = now + Duration::from_millis(66);
        }
    }

    // Quick retries while congested must not count as extra lost frames.
    pub(crate) fn sample_due(&mut self, now: Instant, gap: Duration) -> bool {
        if now < self.next_sample { return false; }
        self.next_sample = now + gap;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_wake_preserves_fps_and_bitrate_deadlines() {
        let start = Instant::now();
        let mut p = CapturePacer::new(start);
        let idle = start + Duration::from_secs(1);
        p.after_frame(idle, false);
        let normal = idle + Duration::from_millis(16);
        let limited = idle + Duration::from_millis(110);
        assert_eq!(p.deadline(normal), idle + Duration::from_millis(66));
        p.activate(idle + Duration::from_millis(5));
        assert_eq!(p.deadline(normal), normal);
        assert_eq!(p.deadline(limited), limited);
        p.after_frame(normal, false);
        assert_eq!(p.deadline(normal), normal);
        p.after_frame(limited, true);
        assert_eq!(p.deadline(limited), limited);
    }

    #[test]
    fn backpressure_retries_do_not_inflate_congestion() {
        let start = Instant::now();
        let mut p = CapturePacer::new(start);
        let count = (0..100).step_by(4).filter(|&ms| {
            p.sample_due(start + Duration::from_millis(ms), Duration::from_millis(32))
        }).count();
        assert_eq!(count, 4);
    }

    fn sample(a: &mut AdaptiveVideo, percent_busy: usize) -> Option<(u16, u32, u32)> {
        let start = a.since;
        (1..=10).find_map(|i| a.observe(i <= percent_busy, start + Duration::from_millis(100 * i as u64)))
    }

    #[test]
    fn congestion_respects_mode_and_restores_original_ceiling() {
        for mode in 0..3 {
            let mut a = AdaptiveVideo::new(mode, 1920, 8000, 60).unwrap();
            let (edge, kbps, fps) = sample(&mut a, 9).unwrap();
            assert!(kbps < 8000 && fps < 60);
            assert_eq!(edge == 1920, mode == 2);
            for _ in 0..3 { assert_eq!(sample(&mut a, 0), None); }
            assert_eq!(sample(&mut a, 0), Some((1920, 8000, 60)));
        }
        assert!(AdaptiveVideo::new(3, 1920, 8000, 60).is_none());
    }
}
