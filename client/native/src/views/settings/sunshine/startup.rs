//! Local host startup stages. Only the initial response is subject to a launch deadline.
use std::time::{Duration, Instant};

pub(super) const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Phase {
    #[default]
    Idle,
    Reading,
    Checking(Instant),
    Launching(Instant),
    Waiting(Instant),
    Stopping,
    Failed,
    TimedOut,
    InitFailed,
}

impl Phase {
    pub(super) fn started(self) -> Option<Instant> {
        match self {
            Self::Checking(t) | Self::Launching(t) | Self::Waiting(t) => Some(t),
            _ => None,
        }
    }

    pub(super) fn busy(self) -> bool {
        self.started().is_some() || matches!(self, Self::Reading | Self::Stopping)
    }

    pub(super) fn can_set(self, enabled: bool) -> bool {
        !matches!(self, Self::Reading | Self::Stopping | Self::InitFailed)
            && (!enabled || self.started().is_none())
    }

    pub(super) fn expired(self, now: Instant) -> bool {
        self.started()
            .is_some_and(|t| now.saturating_duration_since(t) >= TIMEOUT)
    }

    pub(super) fn label(self, now: Instant) -> String {
        let stage = match self {
            Self::Reading => "读取共享设置…",
            Self::Checking(_) => "检查共享配置和端口",
            Self::Launching(_) => "启动共享进程",
            Self::Waiting(_) => "等待串流响应",
            Self::Stopping => "正在关闭…",
            Self::Failed => "启动失败",
            Self::TimedOut => "启动超时",
            Self::InitFailed => "设置读取失败",
            Self::Idle => return String::new(),
        };
        if let Some(t) = self.started() {
            let secs = now.saturating_duration_since(t).as_secs();
            format!("{stage} · {secs} 秒")
        } else {
            stage.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_share_one_deadline_and_allow_stop_but_no_duplicate_start() {
        let t = Instant::now();
        for phase in [Phase::Checking(t), Phase::Launching(t), Phase::Waiting(t)] {
            assert!(phase.busy() && phase.can_set(false) && !phase.can_set(true));
            assert!(phase.label(t + Duration::from_secs(7)).contains("7 秒"));
            assert!(!phase.expired(t + TIMEOUT - Duration::from_millis(1)));
            assert!(phase.expired(t + TIMEOUT));
        }
        assert!(!Phase::Idle.expired(t + TIMEOUT));
        assert!(!Phase::Stopping.can_set(true) && !Phase::Stopping.can_set(false));
        assert!(!Phase::Reading.can_set(true));
        for phase in [Phase::TimedOut, Phase::Failed] {
            assert!(!phase.busy() && phase.can_set(true) && phase.can_set(false));
        }
    }
}
