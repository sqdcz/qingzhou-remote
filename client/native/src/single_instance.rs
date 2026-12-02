//! 单实例锁：同一用户会话只允许一个客户端。
//!
//! 判定方式：**命名互斥体（CreateMutexW）**，不是文件锁。
//!
//! 文件锁踩过两个坑：
//! 1. `LockFileEx` 在文件被别的进程以独占方式打开时会**直接失败**（不是排队等锁），
//!    于是杀毒软件、资源管理器预览窗格一扫，就把「已有实例在运行」误报出来；
//! 2. 持有者被强杀后要等句柄回收，期间新进程进不来，
//!    用户看到的是「明明关掉了还是打不开」。
//!
//! 命名互斥体由内核维护：进程一死立刻释放，`GetLastError == ERROR_ALREADY_EXISTS`
//! 的判断语义也明确，没有中间状态。Unix 上沿用 flock（语义等价且没有上面两个问题）。

#[cfg(unix)]
use std::path::PathBuf;

/// 持有它期间锁有效；drop 时释放。`None` 表示已有实例在跑。
pub struct InstanceLock {
    #[cfg(windows)]
    handle: *mut std::ffi::c_void,
    #[cfg(unix)]
    _file: std::fs::File,
}

#[cfg(unix)]
fn data_dir() -> PathBuf {
    if let Ok(base) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(base).join("qingzhou-remote");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/qingzhou-remote");
    }
    std::env::temp_dir().join("qingzhou-remote")
}

#[cfg(windows)]
pub fn acquire() -> Option<InstanceLock> {
    extern "system" {
        fn CreateMutexW(
            attr: *mut std::ffi::c_void,
            owner: i32,
            name: *const u16,
        ) -> *mut std::ffi::c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
    }
    const ERROR_ALREADY_EXISTS: u32 = 183;
    // Local\ 前缀 = 每个登录会话一份，贴合「每个用户一个客户端」的预期
    let name: Vec<u16> = "Local\\qingzhou-remote-single-instance\0"
        .encode_utf16()
        .collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr());
        if h.is_null() {
            // 互斥体都建不出来（极罕见），不能当成「已有实例」把用户挡在门外
            return Some(InstanceLock {
                handle: std::ptr::null_mut(),
            });
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return None;
        }
        Some(InstanceLock { handle: h })
    }
}

#[cfg(windows)]
impl Drop for InstanceLock {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            extern "system" {
                fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
            }
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(unix)]
pub fn acquire() -> Option<InstanceLock> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("instance.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .ok()?;

    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    extern "C" {
        fn flock(fd: i32, op: i32) -> i32;
    }
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    if unsafe { flock(fd, LOCK_EX | LOCK_NB) } != 0 {
        return None;
    }
    Some(InstanceLock { _file: file })
}
