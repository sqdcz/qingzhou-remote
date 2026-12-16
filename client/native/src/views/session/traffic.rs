//! Rates come only from the encrypted session transport. A direct Moonlight
//! stream bypasses this channel and its traffic must never be estimated here.
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) struct Traffic {
    pub(super) totals: (u64, u64),
    pub(super) rates: Option<(f64, f64)>,
    pub(super) rtt: Option<u32>,
}

#[derive(Clone, Copy)]
struct Sample {
    at: Instant,
    totals: (u64, u64),
    rates: Option<(f64, f64)>,
}

impl Sample {
    fn new(at: Instant, totals: (u64, u64)) -> Self {
        Self {
            at,
            totals,
            rates: None,
        }
    }

    fn update(&mut self, now: Instant, totals: (u64, u64)) {
        let elapsed = now.saturating_duration_since(self.at);
        if elapsed > Duration::from_secs(5) || totals.0 < self.totals.0 || totals.1 < self.totals.1
        {
            // A stale average after unlocking or resuming is not a live rate.
            *self = Self::new(now, totals);
        } else if elapsed >= Duration::from_secs(1) {
            let seconds = elapsed.as_secs_f64();
            self.rates = Some((
                (totals.0 - self.totals.0) as f64 / seconds,
                (totals.1 - self.totals.1) as f64 / seconds,
            ));
            self.at = now;
            self.totals = totals;
        }
    }
}

pub(super) fn sample(
    ctx: &egui::Context,
    started: Instant,
    viewer: &crate::net::session::Viewer,
) -> Traffic {
    let id = egui::Id::new(("session-traffic", started));
    let totals = viewer.totals();
    let now = Instant::now();
    let rates = ctx.data_mut(|data| {
        let mut sample = data
            .get_temp::<Sample>(id)
            .unwrap_or_else(|| Sample::new(now, totals));
        sample.update(now, totals);
        data.insert_temp(id, sample);
        sample.rates
    });
    Traffic {
        totals,
        rates,
        rtt: viewer.rtt_ms(),
    }
}

fn amount(value: f64) -> String {
    let mut n = value;
    for unit in ["B", "KiB", "MiB", "GiB"] {
        if n < 1024.0 {
            return if unit == "B" {
                format!("{n:.0} B")
            } else {
                format!("{n:.1} {unit}")
            };
        }
        n /= 1024.0;
    }
    format!("{n:.1} TiB")
}

pub(super) fn duration(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn latency(rtt: Option<u32>) -> String {
    match rtt {
        None => "待测".into(),
        Some(0) => "<1 ms".into(),
        Some(ms) => format!("{ms} ms"),
    }
}

impl Traffic {
    pub(super) fn show(self, ui: &mut egui::Ui) {
        ui.strong("实时统计 · 轻舟通道");
        let (tx, rx) = self.totals;
        let rate = |bytes: Option<f64>| {
            bytes
                .map(|n| format!("{}/s", amount(n)))
                .unwrap_or_else(|| "采样中".into())
        };
        egui::Grid::new("stream-traffic")
            .min_col_width(20.0)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for (label, speed, total) in [
                    ("方向", "速率".into(), "累计".into()),
                    ("接收", rate(self.rates.map(|r| r.1)), amount(rx as f64)),
                    ("发送", rate(self.rates.map(|r| r.0)), amount(tx as f64)),
                ] {
                    ui.label(label);
                    ui.label(speed);
                    ui.label(total);
                    ui.end_row();
                }
            });
        ui.label(format!("往返延迟  {}", latency(self.rtt)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_rates_follow_actual_elapsed_time_and_transport_directions() {
        let start = Instant::now();
        let mut sample = Sample::new(start, (1_000, 50));
        sample.update(start + Duration::from_millis(800), (1_400, 100));
        assert_eq!(sample.rates, None);
        sample.update(start + Duration::from_millis(1500), (1_600, 3_050));
        assert_eq!(sample.rates, Some((400.0, 2_000.0)));
        sample.update(start + Duration::from_secs(3), (1_600, 3_050));
        assert_eq!(sample.rates, Some((0.0, 0.0)));
        sample.update(start + Duration::from_secs(4), (0, 3_051));
        assert_eq!(sample.rates, None);
        sample.update(start + Duration::from_secs(12), (300, 4_000));
        assert_eq!(sample.rates, None);
    }

    #[test]
    fn stats_distinguish_missing_data_from_zero() {
        assert_eq!(latency(None), "待测");
        assert_eq!(latency(Some(0)), "<1 ms");
        assert_eq!(latency(Some(8)), "8 ms");
        assert_eq!(amount(0.0), "0 B");
        assert_eq!(amount(1536.0), "1.5 KiB");
        assert_eq!(amount(1_048_576.0), "1.0 MiB");
        assert_eq!(duration(Duration::from_secs(90061)), "25:01:01");
    }
}
