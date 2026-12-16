//! Only the official portable engine beside Qingzhou can be launched by this panel.
use std::{
    io,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
};

const CREATE_NO_WINDOW: u32 = 0x08000000;

pub(super) fn directory() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .ok_or(io::ErrorKind::NotFound)?
        .join("engines/Sunshine"))
}

pub(super) struct OwnedEngine {
    child: Mutex<Child>,
    _job: OwnedHandle,
}

impl OwnedEngine {
    pub(super) fn exited(&self) -> io::Result<Option<std::process::ExitStatus>> {
        self.child
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .try_wait()
    }
}

// This also covers tray exit and crashes that bypass Rust destructors. The process
// may launch games; those belong to the user and break away from our job.
fn lifetime_job() -> io::Result<OwnedHandle> {
    use windows_sys::Win32::System::JobObjects::*;
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
    let set = unsafe {
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

fn supervise(mut child: Child, job: OwnedHandle) -> io::Result<OwnedEngine> {
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let error = io::Error::last_os_error();
        let _ = child.kill();
        return Err(error);
    }
    Ok(OwnedEngine {
        child: Mutex::new(child),
        _job: job,
    })
}

// Both Windows helpers can stall. Keep cancellation and the same startup deadline
// in effect before spawning the host, and reap only the helper we created.
fn checked_output(
    command: &mut Command,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<std::process::Output, String> {
    check()?;
    let mut child = command
        .spawn()
        .map_err(|e| format!("无法启动检查程序：{e}"))?;
    loop {
        let pending = child
            .try_wait()
            .map_err(|e| e.to_string())
            .and_then(|state| {
                check()?;
                Ok(state.is_none())
            });
        match pending {
            Ok(true) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Ok(false) => return child.wait_with_output().map_err(|e| e.to_string()),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    }
}

// The pinned Windows engine derives appdata from GetModuleFileNameW and then
// uses narrow paths. A directory junction keeps the same config, keys and assets.
fn launch_path(
    directory: &Path,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<PathBuf, String> {
    use std::fs;
    use std::os::windows::fs::MetadataExt;
    let failure = "无法为共享服务创建安全的兼容路径，请将组合包完整解压到可写的英文目录后重试。";
    let usable = |path: &Path| path.to_string_lossy().is_ascii() && path.as_os_str().len() < 200;
    if usable(directory) {
        return Ok(directory.to_owned());
    }
    let profile = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(failure)?);
    if !super::local_directory(&profile) || !usable(&profile) {
        return Err(failure.into());
    }
    let key = super::controller::installation_key(directory);
    let alias = profile.join(format!("Qingzhou-Sunshine-{key}"));
    if !usable(&alias) {
        return Err(failure.into());
    }
    let target = fs::canonicalize(directory).map_err(|_| failure)?;
    if fs::symlink_metadata(&alias).is_err() {
        // Keep paths out of the command text. Quoted environment expansion with
        // delayed expansion disabled preserves spaces, percent signs and ampersands.
        let system = std::env::var_os("SystemRoot").ok_or(failure)?;
        let ok = checked_output(
            Command::new(Path::new(&system).join("System32").join("cmd.exe"))
                .env("QZ_LINK", &alias)
                .env("QZ_TARGET", directory)
                .raw_arg(r#"/d /v:off /c mklink /J "%QZ_LINK%" "%QZ_TARGET%""#)
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
            check,
        )
        .map_err(|_| failure)?
        .status
        .success();
        if !ok {
            return Err(failure.into());
        }
    }
    let meta = fs::symlink_metadata(&alias).map_err(|_| failure)?;
    if meta.file_attributes() & 0x400 == 0
        || fs::canonicalize(&alias).map_err(|_| failure)? != target
    {
        return Err(failure.into());
    }
    Ok(alias)
}

fn spawn_engine(directory: &Path) -> io::Result<OwnedEngine> {
    let job = lifetime_job()?;
    let child = Command::new(directory.join("sunshine.exe"))
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    supervise(child, job)
}

pub(super) fn start(check: impl Fn() -> Result<(), String>) -> Result<OwnedEngine, String> {
    check()?;
    let directory = directory().map_err(|e| e.to_string())?;
    start_from(&directory, &check)
}

fn start_from(
    directory: &Path,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<OwnedEngine, String> {
    // Serialize the check-and-spawn interval across multiple Qingzhou windows/processes.
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
        System::Threading::CreateMutexW,
    };
    let name: Vec<u16> = "Local\\Qingzhou.Sunshine.Start"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(format!(
            "无法检查并行启动状态：{}",
            io::Error::last_os_error()
        ));
    }
    let already_starting = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _startup_guard = unsafe { OwnedHandle::from_raw_handle(raw) };
    if already_starting {
        return Err("另一个轻舟进程正在启动共享服务".into());
    }
    let system_root = std::env::var_os("SystemRoot").ok_or("无法确定 Windows 系统目录")?;
    let listing = checked_output(
        Command::new(Path::new(&system_root).join("System32/tasklist.exe"))
            .args(["/FO", "CSV", "/NH", "/FI", "IMAGENAME eq sunshine.exe"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
        check,
    )?;
    if !listing.status.success() {
        return Err("无法确认已有共享服务 进程，请在任务管理器中检查".into());
    }
    if String::from_utf8_lossy(&listing.stdout)
        .lines()
        .any(|line| {
            line.split(',')
                .next()
                .unwrap_or("")
                .trim_matches('"')
                .eq_ignore_ascii_case("sunshine.exe")
        })
    {
        return Err("本机已有共享服务 正在运行，请使用已有服务完成配置和配对".into());
    }
    let launch = launch_path(directory, check)?;
    check()?;
    spawn_engine(&launch).map_err(|e| format!("启动组合包共享服务 失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_process_uses_fixed_filename_and_own_handle() {
        let temp =
            std::env::temp_dir().join(format!("qingzhou-bundle-test-{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        assert!(spawn_engine(&temp).is_err());
        // A harmless Windows utility stands in for the portable host. No real service starts.
        let root = std::env::var_os("SystemRoot").unwrap();
        std::fs::copy(
            Path::new(&root).join("System32/whoami.exe"),
            temp.join("sunshine.exe"),
        )
        .unwrap();
        let engine = spawn_engine(&temp).unwrap();
        assert!(engine.child.lock().unwrap().wait().unwrap().success());
        drop(engine);
        std::fs::remove_dir_all(temp).unwrap();
    }
    #[test]
    fn refuses_concurrent_engine_and_only_terminates_its_owned_child() {
        let temp =
            std::env::temp_dir().join(format!("qingzhou-existing-sunshine-{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let executable = temp.join("sunshine.exe");
        let root = std::env::var_os("SystemRoot").unwrap();
        std::fs::copy(Path::new(&root).join("System32/cmd.exe"), &executable).unwrap();
        let new_fixture = || {
            Command::new(&executable)
                .args(["/d", "/q"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .unwrap()
        };
        let mut existing = new_fixture();
        let result = start_from(&temp, &|| Ok(()));
        let untouched = existing.try_wait().unwrap().is_none();
        let _ = existing.kill();
        let _ = existing.wait();
        assert!(untouched && matches!(result, Err(message) if message.contains("已有共享服务")));
        let engine = supervise(new_fixture(), lifetime_job().unwrap()).unwrap();
        assert!(engine.exited().unwrap().is_none());
        // Duplicating the wait handle lets the test observe exit after the owner is dropped.
        use std::os::windows::io::{AsHandle, AsRawHandle};
        #[link(name = "kernel32")]
        extern "system" {
            fn WaitForSingleObject(handle: *mut std::ffi::c_void, millis: u32) -> u32;
        }
        let handle = engine
            .child
            .lock()
            .unwrap()
            .as_handle()
            .try_clone_to_owned()
            .unwrap();
        drop(engine);
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 3000) },
            0
        );
        drop(handle);
        std::fs::remove_dir_all(temp).unwrap();
    }
}
