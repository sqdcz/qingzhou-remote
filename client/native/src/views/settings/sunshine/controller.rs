//! One owner per application context. The worker never holds the UI context,
//! so dropping it disconnects the channel and releases only our own job.
use super::{
    bundle, management, probe,
    startup::{Phase, TIMEOUT},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub(super) struct Status {
    pub enabled: bool,
    pub phase: Phase,
    pub running: bool,
    pub message: String,
    pub form: Option<Arc<Mutex<management::Form>>>,
    pub report: Option<Arc<probe::Report>>,
    pub pairing: Option<Arc<AtomicBool>>,
}

impl Status {
    fn publish(&self, shared: &Mutex<Self>, stopped: bool) {
        let mut current = shared.lock().unwrap();
        // An in-flight start or health check may never overwrite a queued stop.
        if current.phase != Phase::Stopping || stopped {
            *current = self.clone();
        }
    }

    fn fail(&mut self, error: String) {
        self.stop_pairing();
        self.form = None;
        self.report = None;
        self.running = false;
        if self.phase.expired(Instant::now()) {
            self.phase = Phase::TimedOut;
            self.message = format!(
                "共享服务在 {} 秒内未就绪，已停止本次启动。请检查共享服务日志后重试。",
                TIMEOUT.as_secs()
            );
        } else {
            self.phase = Phase::Failed;
            self.message = error;
        }
    }

    fn stop_pairing(&mut self) {
        if let Some(alive) = self.pairing.take() {
            alive.store(false, Ordering::Release);
            super::pairing::stop_sharing();
        }
    }
}

#[derive(Clone)]
pub(super) struct Controller {
    commands: mpsc::Sender<bool>,
    status: Arc<Mutex<Status>>,
}

// Bind consent to this local installation. A second portable copy must not
// inherit permission to run a different executable from the same user profile.
fn preference(directory: &Path) -> io::Result<PathBuf> {
    let base = std::env::var("LOCALAPPDATA").map_err(|_| io::ErrorKind::NotFound)?;
    if !super::local_directory(Path::new(&base)) || !super::local_directory(directory) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let key = installation_key(directory);
    Ok(crate::store::data_dir().join(format!("sunshine-{key}.enabled")))
}

pub(super) fn installation_key(directory: &Path) -> String {
    use sha2::{Digest, Sha256};
    use std::os::windows::ffi::OsStrExt;
    let bytes: Vec<_> = directory
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    hex::encode(Sha256::digest(bytes))
}

const CONSENT: &[u8] = b"qingzhou-sunshine-v1";

fn opted_in(path: &Path) -> io::Result<bool> {
    use io::Read;
    match fs::File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(CONSENT.len() as u64 + 1)
                .read_to_end(&mut bytes)?;
            Ok(bytes == CONSENT)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn remember(path: &Path, enabled: bool) -> io::Result<()> {
    use io::Write;
    if !enabled {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(CONSENT)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

impl Controller {
    pub(super) fn create() -> Self {
        let (commands, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        // UI tests must never read the user profile or start desktop sharing.
        if cfg!(test) {
            return Self { commands, status };
        }
        status.lock().unwrap().phase = Phase::Reading;
        let shared = status.clone();
        let result = std::thread::Builder::new()
            .name("sunshine-controller".into())
            .spawn(move || {
                if let Err(error) = run(rx, &shared) {
                    *shared.lock().unwrap() = Status {
                        phase: Phase::InitFailed,
                        message: format!("无法读取共享设置，未启动：{error}"),
                        ..Status::default()
                    };
                }
            });
        if let Err(error) = result {
            *status.lock().unwrap() = Status {
                phase: Phase::InitFailed,
                message: format!("无法启动控制器：{error}"),
                ..Status::default()
            };
        }
        Self { commands, status }
    }

    pub(super) fn attach(self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("sunshine-controller"), self));
    }

    pub(super) fn get(ctx: &egui::Context) -> Self {
        ctx.data_mut(|data| {
            data.get_temp_mut_or_insert_with(egui::Id::new("sunshine-controller"), Self::create)
                .clone()
        })
    }

    pub(super) fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub(super) fn set(&self, enabled: bool) {
        let mut status = self.status.lock().unwrap();
        if status.phase.can_set(enabled) && self.commands.send(enabled).is_ok() {
            status.message.clear();
            if enabled {
                status.phase = Phase::Checking(Instant::now());
            } else {
                status.stop_pairing();
                status.phase = Phase::Stopping;
            }
        }
    }
}

fn start(
    directory: &Path,
    status: &mut Status,
    shared: &Mutex<Status>,
) -> Result<(bundle::OwnedEngine, bool), String> {
    let started = shared
        .lock()
        .unwrap()
        .phase
        .started()
        .unwrap_or_else(Instant::now);
    status.message.clear();
    status.phase = Phase::Checking(started);
    status.publish(shared, false);
    if !directory.join("sunshine.exe").is_file() {
        return Err("未找到共享服务，请使用带共享服务的组合包。".into());
    }
    let safe_pairing_logs = management::safe_pairing_logs(directory);
    probe::preflight(directory)?;
    status.phase = Phase::Launching(started);
    status.publish(shared, false);
    bundle::start(|| {
        if shared.lock().unwrap().phase == Phase::Stopping {
            return Err("已取消启动".into());
        }
        if started.elapsed() >= TIMEOUT {
            return Err("启动超时".into());
        }
        Ok(())
    })
    .map(|child| (child, safe_pairing_logs))
}

fn run(rx: mpsc::Receiver<bool>, shared: &Mutex<Status>) -> io::Result<()> {
    let directory = bundle::directory()?;
    let path = preference(&directory)?;
    let mut engine = None;
    let mut safe_pairing_logs = false;
    let mut status = Status {
        enabled: opted_in(&path)?,
        ..Status::default()
    };
    let mut command = status.enabled.then_some(true);
    loop {
        if let Some(enable) = command {
            if !enable {
                status.stop_pairing();
                engine = None;
                status = Status::default();
                if let Err(e) = remember(&path, false) {
                    status.enabled = true;
                    status.message = format!("进程已停止，取消下次启动失败，请重试关闭：{e}");
                }
            } else if engine.is_none() {
                match start(&directory, &mut status, shared) {
                    Ok((child, safe_logs)) if shared.lock().unwrap().phase != Phase::Stopping => {
                        safe_pairing_logs = safe_logs;
                        if status.enabled || remember(&path, true).is_ok() {
                            engine = Some(child);
                            status.enabled = true;
                            status.running = true;
                            status.phase = Phase::Waiting(status.phase.started().unwrap());
                            status.publish(shared, false);
                        } else {
                            status.fail("保存共享设置失败，已停止共享服务。".into());
                        }
                    }
                    Ok(_) => {}
                    Err(e) => status.fail(e),
                }
            }
        }
        let mut interval = Duration::from_secs(2);
        if let Some(child) = &engine {
            let report = probe::inspect(&directory);
            match child.exited() {
                Ok(None) if status.phase.expired(Instant::now()) => {
                    engine = None;
                    status.fail("启动超时".into());
                }
                Ok(None) => {
                    status.message = if report.responding {
                        status.phase = Phase::Idle;
                        interval = Duration::from_secs(3);
                        "共享服务已就绪"
                    } else if status.phase.started().is_some() {
                        interval = Duration::from_millis(250);
                        "共享进程已启动，正在确认串流服务是否可用…"
                    } else {
                        "串流服务暂时无响应，正在复查。若仍未恢复，请关闭后重新开启。"
                    }
                    .into();
                    if let Some(form) = &status.form {
                        form.lock().unwrap().clear_if_hidden();
                    }
                    if !report.responding {
                        status.stop_pairing();
                        status.form = None;
                    } else if status.form.is_none() {
                        if let Some(port) = report.port {
                            status.form = management::Form::new(&directory, port + 1)
                                .map(|form| Arc::new(Mutex::new(form)));
                            if safe_pairing_logs && status.form.is_some() {
                                status.pairing = Some(Arc::new(AtomicBool::new(true)));
                            }
                        }
                    }
                    status.report = Some(Arc::new(report));
                }
                Ok(Some(code)) => {
                    engine = None;
                    let error = if code.success() && !directory.join("config/sunshine.log").exists()
                    {
                        "共享服务在生成日志前退出，请确认组合包完整、目录可写且配置有效，再重试启动。".into()
                    } else {
                        format!("共享服务已退出（{code}），请检查共享服务日志后重试启动。")
                    };
                    status.fail(error);
                }
                Err(e) => {
                    engine = None;
                    status.fail(format!("无法检查进程状态，已停止共享：{e}"));
                }
            }
        }
        status.running = engine.is_some();
        status.publish(shared, command == Some(false));
        command = if engine.is_some() {
            match rx.recv_timeout(interval) {
                Ok(value) => Some(value),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(value) = rx.recv() else { break };
            Some(value)
        };
    }
    status.stop_pairing();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_tests_never_start_a_real_host() {
        let controller = Controller::get(&egui::Context::default());
        controller.set(true);
        let state = controller.snapshot();
        assert!(!state.enabled && !state.running && !state.phase.busy());
    }

    #[test]
    fn window_reuses_the_controller_prepared_before_creation() {
        let ctx = egui::Context::default();
        let prepared = Controller::create();
        let shared = prepared.status.clone();
        prepared.attach(&ctx);
        assert!(Arc::ptr_eq(&shared, &Controller::get(&ctx).status));
        assert!(Arc::ptr_eq(&shared, &Controller::get(&ctx).status));
    }

    #[test]
    fn timeout_preserves_preference_and_allows_an_explicit_retry() {
        let mut state = Status {
            enabled: true,
            running: true,
            phase: Phase::Waiting(Instant::now() - TIMEOUT),
            ..Default::default()
        };
        state.fail("late".into());
        assert_eq!(state.phase, Phase::TimedOut);
        assert!(state.enabled && !state.running && state.message.contains("重试"));
        let (commands, rx) = mpsc::channel();
        let controller = Controller {
            commands,
            status: Arc::new(Mutex::new(state)),
        };
        controller.set(true);
        assert!(rx.try_recv().unwrap());
        assert!(matches!(controller.snapshot().phase, Phase::Checking(_)));
        assert!(controller.snapshot().message.is_empty());
    }

    #[test]
    fn stop_during_launch_wins_over_late_results() {
        let (commands, rx) = mpsc::channel();
        let controller = Controller {
            commands,
            status: Arc::new(Mutex::new(Status {
                enabled: true,
                phase: Phase::Launching(Instant::now()),
                ..Default::default()
            })),
        };
        controller.set(false);
        assert!(!rx.try_recv().unwrap());
        let stale = Status {
            enabled: true,
            running: true,
            ..Default::default()
        };
        stale.publish(&controller.status, false);
        assert_eq!(controller.snapshot().phase, Phase::Stopping);
        controller.set(true);
        assert!(rx.try_recv().is_err());
        Status::default().publish(&controller.status, true);
        assert!(!controller.snapshot().enabled);
    }

    #[test]
    fn only_exact_explicit_consent_restores_and_disable_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("opt-in");
        assert!(!opted_in(&path).unwrap());
        assert!(!path.exists());
        for invalid in [b"".as_slice(), b"true", b"qingzhou-sunshine-v1-extra"] {
            fs::write(&path, invalid).unwrap();
            assert!(!opted_in(&path).unwrap());
        }
        remember(&path, true).unwrap();
        assert!(opted_in(&path).unwrap());
        remember(&path, false).unwrap();
        remember(&path, false).unwrap();
        assert!(!opted_in(&path).unwrap());
    }
}
