//! One owner per application context. The worker never holds the UI context,
//! so dropping it disconnects the channel and releases only our own job.
use super::{bundle, management, probe};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

#[derive(Clone, Default)]
pub(super) struct Status {
    pub enabled: bool,
    pub busy: bool,
    pub running: bool,
    pub message: String,
    pub form: Option<Arc<Mutex<management::Form>>>,
    pub report: Option<Arc<probe::Report>>,
    pub pairing: Option<Arc<AtomicBool>>,
}

impl Status {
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
    pub(super) fn get(ctx: &egui::Context) -> Self {
        ctx.data_mut(|data| {
            let id = egui::Id::new("sunshine-controller");
            if let Some(controller) = data.get_temp::<Self>(id) {
                return controller;
            }
            let (commands, rx) = mpsc::channel();
            let status = Arc::new(Mutex::new(Status {
                busy: true,
                ..Status::default()
            }));
            // UI tests must never read the user profile or start desktop sharing.
            if cfg!(test) {
                status.lock().unwrap().busy = false;
                return Self { commands, status };
            }
            let shared = status.clone();
            let result = std::thread::Builder::new()
                .name("sunshine-controller".into())
                .spawn(move || {
                    if let Err(error) = run(rx, &shared) {
                        *shared.lock().unwrap() = Status {
                            message: format!("无法初始化共享设置：{error}"),
                            ..Status::default()
                        };
                    }
                });
            if let Err(error) = result {
                *status.lock().unwrap() = Status {
                    message: format!("无法启动控制器：{error}"),
                    ..Status::default()
                };
            }
            let controller = Self { commands, status };
            data.insert_temp(id, controller.clone());
            controller
        })
    }

    pub(super) fn snapshot(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub(super) fn set(&self, enabled: bool) {
        let mut status = self.status.lock().unwrap();
        if !status.busy && self.commands.send(enabled).is_ok() {
            if !enabled {
                status.stop_pairing();
            }
            status.busy = true;
            status.message = if enabled {
                "正在检查并启动…"
            } else {
                "正在关闭…"
            }
            .into();
        }
    }
}

fn start(directory: &Path) -> Result<bundle::OwnedEngine, String> {
    if !directory.join("sunshine.exe").is_file() {
        return Err("未找到共享服务，请使用带共享服务的组合包。".into());
    }
    probe::preflight(directory)?;
    bundle::start()
}

fn run(rx: mpsc::Receiver<bool>, shared: &Mutex<Status>) -> io::Result<()> {
    let directory = bundle::directory()?;
    let path = preference(&directory)?;
    let mut engine = None;
    let mut safe_pairing_logs = false;
    let mut status = Status::default();
    let mut command = match opted_in(&path) {
        Ok(true) => {
            status.enabled = true;
            Some(true)
        }
        Ok(false) => None,
        Err(e) => {
            status.message = format!("读取上次共享设置失败，未启动：{e}");
            None
        }
    };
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
                safe_pairing_logs = management::safe_pairing_logs(&directory);
                match start(&directory) {
                    Ok(child) => {
                        if status.enabled || remember(&path, true).is_ok() {
                            engine = Some(child);
                            status.enabled = true;
                        } else {
                            status.message = "保存共享设置失败，已停止共享服务。".into();
                        }
                    }
                    Err(e) => status.message = e,
                }
            }
        }
        let mut interval = Duration::from_secs(2);
        if let Some(child) = &engine {
            let report = probe::inspect(&directory);
            match child.exited() {
                Ok(None) => {
                    status.message = if report.responding {
                        interval = Duration::from_secs(3);
                        "共享服务已就绪"
                    } else {
                        "共享进程运行中，等待串流服务响应…"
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
                    status.stop_pairing();
                    engine = None;
                    status.form = None;
                    status.report = None;
                    status.message = if code.success()
                        && !directory.join("config/sunshine.log").exists()
                    {
                        "共享服务在生成日志前退出，请确认组合包完整、目录可写且配置有效，再重试启动。".into()
                    } else {
                        format!("共享服务已退出（{code}），请检查共享服务日志后重试启动。")
                    };
                }
                Err(e) => {
                    status.stop_pairing();
                    status.form = None;
                    status.report = None;
                    status.message = format!("无法检查进程状态：{e}");
                }
            }
        }
        status.running = engine.is_some();
        {
            let mut current = shared.lock().unwrap();
            // A stop queued during a health check must remain pending.
            if command.is_some() || !current.busy || !status.running {
                *current = status.clone();
            }
        }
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
        assert!(!state.enabled && !state.running && !state.busy);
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
