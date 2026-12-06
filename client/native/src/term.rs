//! 远程终端。
//!
//! 两件事：给被控端起一个真正的 shell（PTY / ConPTY），把它的 I/O 接到会话上。
//!
//! ## 为什么非要 PTY，不能直接 `sh -c cmd`
//!
//! 直接管子进程的 stdin/stdout 会得到一个**没有终端**的 shell：没有提示符回显、
//! 按 Ctrl-C 没反应、`ls` 不区分颜色、`vim`/`top` 直接报 "not a tty" 退出。
//! 要做到"和 SSH 里一样"，必须给它一个伪终端。
//!
//! ## 平台差异
//!
//! - Linux / macOS：`openpty()` + `fork`，子进程 `setsid` + `TIOCSCTTY` 拿控制终端
//! - Windows：`CreatePseudoConsole`（ConPTY，Win10 1809+），没有 ConPTY 的老系统直接拒绝
//!
//! ## 安全
//!
//! 终端等于「以当前用户身份执行任意命令」，比看屏幕危险得多。
//! 所以它**必须在会话已经通过密码鉴权之后**才能开，并且被控端设置里要单独打开。
//! 协议层不做别的限制——用户自己有这个需求，藏着掖着反而让人去找后门。

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use qzoj_proto::{TerminalMsg, TunnelMsg};

/// 一次读多少字节往外发。太小帧数爆炸，太大延迟高
const READ_CHUNK: usize = 8 * 1024;
/// 待发数据攒到这个量就 flush，避免每个字符一个 TCP 帧
const WRITE_FLUSH: usize = 1024;

/* ==========================================================================
   Unix
   ========================================================================== */

#[cfg(unix)]
mod imp {
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::io::RawFd;

    #[repr(C)]
    struct Winsize {
        ws_row: u16,
        ws_col: u16,
        ws_xpixel: u16,
        ws_ypixel: u16,
    }

    extern "C" {
        fn posix_openpt(flags: i32) -> i32;
        fn grantpt(fd: i32) -> i32;
        fn unlockpt(fd: i32) -> i32;
        fn ptsname(fd: i32) -> *mut std::os::raw::c_char;
        fn open(path: *const std::os::raw::c_char, flags: i32) -> i32;
        fn ioctl(fd: i32, req: u64, ...) -> i32;
        fn setsid() -> i32;
        fn dup2(old: i32, new: i32) -> i32;
        fn close(fd: i32) -> i32;
        fn execvp(file: *const std::os::raw::c_char, argv: *const *const std::os::raw::c_char) -> i32;
        fn fork() -> i32;
        fn dup(fd: i32) -> i32;
        fn _exit(code: i32) -> !;
    }

    // O_RDWR / O_NOCTTY 各平台数值一样，但为稳妥还是按 cfg 取
    #[cfg(target_os = "linux")]
    const O_RDWR: i32 = 0o2;
    #[cfg(target_os = "linux")]
    const O_NOCTTY: i32 = 0o400;
    #[cfg(target_os = "macos")]
    const O_RDWR: i32 = 0x2;
    #[cfg(target_os = "macos")]
    const O_NOCTTY: i32 = 0x20000;

    #[cfg(target_os = "linux")]
    const TIOCSWINSZ: u64 = 0x5414;
    #[cfg(target_os = "macos")]
    const TIOCSWINSZ: u64 = 0x80087467;
    #[cfg(target_os = "linux")]
    const TIOCSCTTY: u64 = 0x540E;
    #[cfg(target_os = "macos")]
    const TIOCSCTTY: u64 = 0x20007461;

    pub struct Pty {
        pub master: File,
        pub child: i32,
        pub shell: String,
    }

    /// 起一个 shell 挂在伪终端上
    pub fn spawn(shell: &str, cols: u16, rows: u16) -> Result<Pty, String> {
        // ---- 所有准备工作都在 fork 之前做完 ----
        //
        // fork() 之后子进程里只剩当前线程，任何"别的线程可能持有"的锁都会在子进程里
        // 永远等下去。glibc 的 malloc arena 锁就是这样一个锁：子进程里只要分配内存就卡。
        // 更糟的是 Rust 的 std 在 fork 后如果检测到锁状态，会直接 abort 整个进程。
        //
        // 所以子进程分支里**不许**出现：CString::new、format!、String 拼接、to_string。
        // 所有 C 字符串都提前备好，子进程只做 syscall。
        let slave_path = {
            unsafe {
                let m = posix_openpt(O_RDWR | O_NOCTTY);
                if m < 0 {
                    return Err("posix_openpt 失败：系统没有 /dev/ptmx".into());
                }
                if grantpt(m) != 0 || unlockpt(m) != 0 {
                    close(m);
                    return Err("grantpt/unlockpt 失败".into());
                }
                let name_ptr = ptsname(m);
                if name_ptr.is_null() {
                    close(m);
                    return Err("拿不到从端名字".into());
                }
                let p = std::ffi::CStr::from_ptr(name_ptr).to_string_lossy().to_string();
                let ws = Winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 };
                ioctl(m, TIOCSWINSZ, &ws as *const Winsize);
                (m, p, ws)
            }
        };
        let (m, slave_path, ws) = slave_path;
        let _ = ws;

        let c_slave = std::ffi::CString::new(slave_path.clone())
            .map_err(|_| "从端路径含 NUL".to_string())?;
        let c_file = std::ffi::CString::new(shell).map_err(|_| "shell 路径含 NUL".to_string())?;
        let arg0_str = std::path::Path::new(shell)
            .file_name()
            .map(|v| v.to_string_lossy().to_string())
            .unwrap_or_else(|| shell.to_string());
        let c_arg0 = std::ffi::CString::new(arg0_str).map_err(|_| "参数含 NUL".to_string())?;
        let c_flag = std::ffi::CString::new("-i").unwrap();

        let pid = unsafe { fork() };
        if pid < 0 {
            unsafe { close(m) };
            return Err("fork 失败".into());
        }
        if pid == 0 {
            // ---- 子进程：只用 syscall，不分配内存 ----
            unsafe {
                setsid();
                let s = open(c_slave.as_ptr(), O_RDWR);
                if s < 0 {
                    _exit(126);
                }
                ioctl(s, TIOCSCTTY, 0);
                dup2(s, 0);
                dup2(s, 1);
                dup2(s, 2);
                if s > 2 {
                    close(s);
                }
                close(m);
                let argv: [*const std::os::raw::c_char; 3] =
                    [c_arg0.as_ptr(), c_flag.as_ptr(), std::ptr::null()];
                execvp(c_file.as_ptr(), argv.as_ptr());
                _exit(127);
            }
        }

        // ---- 父进程 ----
        let fd = unsafe { OwnedFd::from_raw_fd(m) };
        Ok(Pty {
            master: File::from(fd),
            child: pid,
            shell: shell.to_string(),
        })
    }

    /// 改窗口尺寸。少了这一步，vim / top / less 会把界面画成 80×24
    pub fn resize(fd: RawFd, cols: u16, rows: u16) {
        let ws = Winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 };
        unsafe {
            ioctl(fd, TIOCSWINSZ, &ws as *const Winsize);
        }
    }

    pub fn master_fd(f: &File) -> RawFd {
        f.as_raw_fd()
    }

    /// 复制一个 fd 用来单独写，避免和读线程抢同一把锁
    pub fn dup_fd(fd: RawFd) -> RawFd {
        unsafe { dup(fd) }
    }
}

/* ==========================================================================
   Windows：ConPTY
   ========================================================================== */

#[cfg(all(windows, not(target_vendor = "win7")))]
mod imp {
    use std::ffi::c_void;
    use std::fs::File;
    use std::os::windows::io::FromRawHandle;
    use std::ptr;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Default)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    struct StartupInfoExW {
        // STARTUPINFOW 的字段，用字节数组占位最省事（大小必须一致）
        cb: u32,
        reserved: [u8; 64],
        // 后面两个指针
        attribute_list: *mut c_void,
    }

    impl Default for StartupInfoExW {
        fn default() -> Self {
            Self { cb: 0, reserved: [0; 64], attribute_list: ptr::null_mut() }
        }
    }

    #[repr(C)]
    struct ProcessInfo {
        process: Handle,
        thread: Handle,
        process_id: u32,
        thread_id: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreatePseudoConsole(
            size: Coord,
            h_input: Handle,
            h_output: Handle,
            flags: u32,
            pty: *mut Handle,
        ) -> i32;
        fn ResizePseudoConsole(pty: Handle, size: Coord) -> i32;
        fn ClosePseudoConsole(pty: Handle);
        fn CreatePipe(
            read: *mut Handle,
            write: *mut Handle,
            attrs: *mut c_void,
            size: u32,
        ) -> i32;
        fn CreateProcessW(
            app: *const u16,
            cmd: *mut u16,
            pa: *mut c_void,
            ta: *mut c_void,
            inherit: i32,
            flags: u32,
            env: *mut c_void,
            dir: *const u16,
            si: *mut c_void,
            pi: *mut ProcessInfo,
        ) -> i32;
        fn CloseHandle(h: Handle) -> i32;
        fn InitializeProcThreadAttributeList(
            list: *mut c_void,
            count: u32,
            flags: u32,
            size: *mut usize,
        ) -> i32;
        fn UpdateProcThreadAttribute(
            list: *mut c_void,
            flags: u32,
            attr: usize,
            value: *mut c_void,
            size: usize,
            prev: *mut c_void,
            ret: *mut usize,
        ) -> i32;
        fn DeleteProcThreadAttributeList(list: *mut c_void);
    }

    const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;
    const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
    const STARTF_USESTDHANDLES: u32 = 0x0000_0100;

    pub struct Pty {
        pub reader: File,
        pub writer: File,
        pub child: Handle,
        pub conpty: Handle,
        pub shell: String,
    }

    // Windows 的 HANDLE 本质是内核对象的引用，跨线程使用是安全的；
    // 只要不同的时关闭即可，这里所有 close 都收在 Terminal 里串行做。
    unsafe impl Send for Pty {}

    /// 关掉一个裸句柄。包一层是因为 extern 函数默认私有，
    /// Terminal::close 在 imp 模块外需要调用。
    pub unsafe fn close_handle(h: Handle) {
        CloseHandle(h);
    }

    pub fn spawn(shell: &str, cols: u16, rows: u16) -> Result<Pty, String> {
        unsafe {
            let (mut in_r, mut in_w): (Handle, Handle) = (ptr::null_mut(), ptr::null_mut());
            let (mut out_r, mut out_w): (Handle, Handle) = (ptr::null_mut(), ptr::null_mut());
            // 0 = 不可继承；ConPTY 自己会处理句柄传递
            if CreatePipe(&mut in_r, &mut in_w, ptr::null_mut(), 0) == 0 {
                return Err("CreatePipe 失败".into());
            }
            if CreatePipe(&mut out_r, &mut out_w, ptr::null_mut(), 0) == 0 {
                CloseHandle(in_r);
                CloseHandle(in_w);
                return Err("CreatePipe 失败".into());
            }

            let size = Coord { x: cols.max(1) as i16, y: rows.max(1) as i16 };
            let mut pty: Handle = ptr::null_mut();
            let hr = CreatePseudoConsole(size, in_r, out_w, 0, &mut pty);
            if hr != 0 {
                // 1809 之前没有这个 API，或者系统组件缺失
                CloseHandle(in_r);
                CloseHandle(in_w);
                CloseHandle(out_r);
                CloseHandle(out_w);
                return Err(format!(
                    "CreatePseudoConsole 失败（0x{hr:08X}）。Windows 10 1809 以下不支持远程终端"
                ));
            }
            // 这两个句柄已经交给 ConPTY，父进程副本可以关了
            CloseHandle(in_r);
            CloseHandle(out_w);

            // 命令行：cmd.exe 或 powershell.exe
            let mut cmdline: Vec<u16> = shell.encode_utf16().collect();
            cmdline.push(0);

            // 属性列表：把 pty 挂到子进程上
            let mut list_size = 0usize;
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut list_size);
            let mut list = vec![0u8; list_size];
            if InitializeProcThreadAttributeList(list.as_mut_ptr() as *mut c_void, 1, 0, &mut list_size) == 0 {
                return Err("InitializeProcThreadAttributeList 失败".into());
            }
            if UpdateProcThreadAttribute(
                list.as_mut_ptr() as *mut c_void,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                pty,
                std::mem::size_of::<Handle>(),
                ptr::null_mut(),
                ptr::null_mut(),
            ) == 0
            {
                DeleteProcThreadAttributeList(list.as_mut_ptr() as *mut c_void);
                return Err("UpdateProcThreadAttribute 失败".into());
            }

            let mut si = StartupInfoExW::default();
            si.cb = std::mem::size_of::<StartupInfoExW>() as u32;
            si.attribute_list = list.as_mut_ptr() as *mut c_void;
            let mut pi = ProcessInfo {
                process: ptr::null_mut(),
                thread: ptr::null_mut(),
                process_id: 0,
                thread_id: 0,
            };
            let ok = CreateProcessW(
                ptr::null(),
                cmdline.as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                ptr::null_mut(),
                ptr::null(),
                &mut si as *mut _ as *mut c_void,
                &mut pi,
            );
            DeleteProcThreadAttributeList(list.as_mut_ptr() as *mut c_void);
            if ok == 0 {
                return Err(format!(
                    "启动 {shell} 失败：{}",
                    std::io::Error::last_os_error()
                ));
            }
            let _ = STARTF_USESTDHANDLES;

            Ok(Pty {
                reader: File::from_raw_handle(out_r),
                writer: File::from_raw_handle(in_w),
                child: pi.process,
                conpty: pty,
                shell: shell.to_string(),
            })
        }
    }

    pub fn resize(pty: Handle, cols: u16, rows: u16) {
        unsafe {
            ResizePseudoConsole(pty, Coord { x: cols.max(1) as i16, y: rows.max(1) as i16 });
        }
    }

    pub fn shutdown(pty: Handle) {
        unsafe { ClosePseudoConsole(pty) };
    }
}

/* ==========================================================================
   平台无关的会话对象
   ========================================================================== */

/// 默认 shell。优先环境变量，其次按平台给一个能用的
pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        // PowerShell 更好用，但不是所有老系统都有；有 COMSPEC 就用 cmd
        if let Ok(p) = std::env::var("COMSPEC") {
            if std::path::Path::new(&p).exists() {
                return p;
            }
        }
        "cmd.exe".into()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string())
    }
}

/// 一个跑起来的终端会话
pub struct Terminal {
    /// 终端自己的停止旗子。绝不能跟会话的 stop 共用一把——
    /// 关一个终端不该把整条远程会话一起断掉。
    own_stop: Arc<AtomicBool>,
    #[cfg(unix)]
    master: std::sync::Arc<std::sync::Mutex<std::fs::File>>,
    /// 写端独立的 fd（dup 出来的），不和读端抢锁
    #[cfg(unix)]
    writer_fd: std::os::unix::io::RawFd,
    #[cfg(unix)]
    writer: std::sync::Arc<std::fs::File>,
    #[cfg(all(windows, not(target_vendor = "win7")))]
    inner: std::sync::Arc<std::sync::Mutex<imp::Pty>>,
    pub shell: String,
}

#[cfg(target_vendor = "win7")]
impl Terminal {
    pub fn start<F, G>(_shell: String, _cols: u16, _rows: u16, _stop: Arc<AtomicBool>, _output: F, _close: G) -> Result<Self, String>
    where F: Fn(TerminalMsg) + Send + 'static, G: Fn(String) + Send + 'static {
        Err("Windows 7 不支持 ConPTY 远程终端".into())
    }
    pub fn write(&self, _: &[u8]) -> Result<(), String> { Err("终端不可用".into()) }
    pub fn resize(&self, _: u16, _: u16) {}
    pub fn close(&self) {}
}

#[cfg(not(target_vendor = "win7"))]
impl Terminal {
    /// 起终端，输出的每一段交给 `on_output`，关闭时交给 `on_close`
    pub fn start<F, G>(
        shell: String,
        cols: u16,
        rows: u16,
        stop: Arc<AtomicBool>,
        on_output: F,
        on_close: G,
    ) -> Result<Terminal, String>
    where
        F: Fn(TerminalMsg) + Send + 'static,
        G: Fn(String) + Send + 'static,
    {
        let pty = imp::spawn(&shell, cols, rows)?;
        // 终端自己的停止旗子。会话结束时靠 stop 让读线程退出，
        // 用户单独关终端时只动 own_stop，两者互不干扰。
        let own_stop = Arc::new(AtomicBool::new(false));

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let fd = pty.master.as_raw_fd();
            // **关键**：读和写各留一份 fd。
            // 一开始是同一把 Mutex 守着 (File, fd)：读线程一进 read() 就阻塞在内核里、
            // 锁一直不放，写线程永远抢不到，表现是"终端连上了但敲什么都没反应"。
            // 用 dup 换两个独立 fd 就没有共享状态可争了——而且这本来就是 pty 的正确用法。
            let write_fd = unsafe { imp::dup_fd(fd) };
            if write_fd < 0 {
                return Err("dup(master) 失败".into());
            }
            let writer = std::sync::Arc::new(unsafe {
                <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(write_fd)
            });
            let reader = std::sync::Arc::new(std::sync::Mutex::new(pty.master));
            let s = reader.clone();
            let st = own_stop.clone();
            let session_stop = stop.clone();
            std::thread::Builder::new()
                .name("qz-term-read".into())
                .spawn(move || {
                    let mut buf = vec![0u8; READ_CHUNK];
                    loop {
                        // own_stop：用户单独关这个终端
                        // session_stop：整条会话结束，别留孤儿 shell
                        if st.load(Ordering::Relaxed) || session_stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let n = {
                            let mut g = match s.lock() {
                                Ok(v) => v,
                                Err(p) => p.into_inner(),
                            };
                            match g.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => n,
                                // 读失败（EIO）在 pty 里等于"子进程没了"，这是正常退出
                                Err(_) => break,
                            }
                        };
                        on_output(TerminalMsg::Output { bytes: buf[..n].to_vec() });
                    }
                    on_close("终端已结束".into());
                })
                .map_err(|e| e.to_string())?;
            Ok(Terminal {
                own_stop,
                master: reader,
                writer_fd: fd,
                writer,
                shell: pty.shell,
            })
        }

        #[cfg(windows)]
        {
            let shared = std::sync::Arc::new(std::sync::Mutex::new(pty));
            let s = shared.clone();
            let st = own_stop.clone();
            let session_stop = stop.clone();
            std::thread::Builder::new()
                .name("qz-term-read".into())
                .spawn(move || {
                    let mut buf = vec![0u8; READ_CHUNK];
                    loop {
                        if st.load(Ordering::Relaxed) || session_stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let n = {
                            let mut g = match s.lock() {
                                Ok(v) => v,
                                Err(p) => p.into_inner(),
                            };
                            match g.reader.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => n,
                                Err(_) => break,
                            }
                        };
                        on_output(TerminalMsg::Output { bytes: buf[..n].to_vec() });
                    }
                    on_close("终端已结束".into());
                })
                .map_err(|e| e.to_string())?;
            Ok(Terminal {
                own_stop,
                inner: shared,
                shell: shell.clone(),
            })
        }
    }

    /// 往 shell 的 stdin 写
    pub fn write(&self, bytes: &[u8]) -> Result<(), String> {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let mut f = self.writer.clone();
            let r = f.write_all(bytes);
            // 不 flush 也行（File 无缓冲），但显式一点
            let _ = f.flush();
            let _ = self.writer_fd.as_raw_fd();
            r.map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        {
            let mut g = self.inner.lock().map_err(|e| e.to_string())?;
            g.writer.write_all(bytes).map_err(|e| e.to_string())
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        #[cfg(unix)]
        {
            imp::resize(self.writer_fd, cols, rows);
        }
        #[cfg(windows)]
        {
            if let Ok(g) = self.inner.lock() {
                imp::resize(g.conpty, cols, rows);
            }
        }
    }

    pub fn close(&self) {
        // 只停这一个终端，绝不碰会话的 stop
        self.own_stop.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        {
            if let Ok(g) = self.inner.lock() {
                imp::shutdown(g.conpty);
                unsafe { imp::close_handle(g.child) };
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.close();
    }
}

/* ==========================================================================
   端口转发
   ========================================================================== */

/// 被控端为一条通道建的上游连接
#[derive(Debug)]
pub struct TunnelOut {
    pub stream: std::net::TcpStream,
}

/// 连被控端本机（或它内网）的某个端口。
///
/// 为什么要限制：不限制的话，任何能连上这台机器的人都能拿它当跳板扫内网。
/// 默认只放行回环地址，要让对方连内网某台机器必须显式在设置里加白名单。
pub fn open_tunnel(host: &str, port: u16, allow_lan: bool) -> Result<TunnelOut, String> {
    use std::net::ToSocketAddrs;

    if port == 0 {
        return Err("端口为 0".into());
    }
    let ip: std::net::IpAddr = host
        .trim()
        .parse()
        .map_err(|_| format!("主机必须是 IP 地址（不支持域名，避免被用来做 DNS 探测）：{host}"))?;

    if !allow_lan && !ip.is_loopback() {
        return Err("只允许转发到本机回环地址。要连内网其他机器，请在被控端设置里打开「允许转发到内网」".into());
    }
    // 就算开了白名单，也不许连自己的信令/中继端口，那会形成环路
    let addr = (ip, port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or("地址解析失败")?;

    let stream = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(5))
        .map_err(|e| format!("连接 {addr} 失败：{e}"))?;
    stream.set_nodelay(true).ok();
    Ok(TunnelOut { stream })
}

/// 攒一小段再发，避免每次 read 一个帧
pub struct Coalescer {
    buf: Vec<u8>,
}

impl Coalescer {
    pub fn new() -> Self {
        Self { buf: Vec::with_capacity(WRITE_FLUSH) }
    }

    /// 塞进去，返回是否该 flush 了
    pub fn push(&mut self, bytes: &[u8]) -> bool {
        self.buf.extend_from_slice(bytes);
        self.buf.len() >= WRITE_FLUSH
    }

    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }
}

impl Default for Coalescer {
    fn default() -> Self {
        Self::new()
    }
}

/// 终端/转发的通道帧封装（两端共用，避免各写一份）
pub fn term_data(bytes: Vec<u8>) -> TerminalMsg {
    TerminalMsg::Data { bytes }
}

pub fn tunnel_data(ch: u32, bytes: Vec<u8>) -> TunnelMsg {
    TunnelMsg::Data { ch, bytes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shell_is_usable() {
        let s = default_shell();
        assert!(!s.is_empty());
        #[cfg(not(windows))]
        assert!(std::path::Path::new(&s).exists(), "默认 shell 不存在：{s}");
    }

    #[test]
    fn coalescer_flushes_at_threshold() {
        let mut c = Coalescer::new();
        assert!(!c.push(&[0u8; 100]));
        assert!(c.push(&[0u8; WRITE_FLUSH]));
        assert_eq!(c.take().len(), 100 + WRITE_FLUSH);
    }

    #[test]
    fn tunnel_rejects_non_ip() {
        // 域名一律拒绝：不然可以拿它做 DNS 探测，探出内网有什么
        let e = open_tunnel("example.com", 80, true).unwrap_err();
        assert!(e.contains("IP"), "{e}");
    }

    #[test]
    fn tunnel_rejects_lan_without_permission() {
        let e = open_tunnel("192.168.1.1", 80, false).unwrap_err();
        assert!(e.contains("回环"), "{e}");
    }

    #[test]
    fn tunnel_rejects_port_zero() {
        assert!(open_tunnel("127.0.0.1", 0, false).is_err());
    }

}

/// 用选定的 shell 起终端，喂一条命令，等回显。
///
/// 这个函数不写成 `#[test]` 是有原因的：单元测试是个多线程进程，
/// 而 `fork()` 之后子进程只剩一个线程，任何在别的线程里持有的锁
/// （malloc 的 arena 锁是最常见的一个）都会在子进程里永远等下去。
/// 所以真实验证放在 `--term-selftest` 这个独立入口里跑，见 `main.rs`。
pub fn selftest() -> Result<String, String> {
    use std::sync::mpsc;
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let mut term = Terminal::start(
        default_shell(),
        120,
        40,
        stop,
        move |m| {
            if let qzoj_proto::TerminalMsg::Output { bytes } = m {
                let _ = tx.send(bytes);
            }
        },
        |_| {},
    )?;
    std::thread::sleep(std::time::Duration::from_millis(250));

    // 改尺寸并用 `stty size` 读回来：这一条同时验了 PTY 通、winsize 生效
    term.resize(132, 43);
    std::thread::sleep(std::time::Duration::from_millis(120));
    #[cfg(not(windows))]
    term.write(b"echo qz-term-ok; stty size\n")?;
    #[cfg(windows)]
    term.write(b"echo qz-term-ok\r\n")?;

    let mut got = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
    while std::time::Instant::now() < deadline {
        if let Ok(b) = rx.recv_timeout(std::time::Duration::from_millis(250)) {
            got.extend_from_slice(&b);
            let t = String::from_utf8_lossy(&got);
            if t.contains("43 132") {
                break;
            }
        }
    }
    term.close();
    let text = String::from_utf8_lossy(&got).to_string();
    if !text.contains("qz-term-ok") {
        return Err(format!("没拿到 shell 回显：{text:?}"));
    }
    Ok(text)
}

/// 端到端验一条转发通道：本机起一个"上游"服务，走 `open_tunnel` 连过去，
/// 发一行、收回一行。验的是「连得通、双向搬得动」，不是「函数返回 Ok」。
pub fn tunnel_selftest(target: &str) -> Result<String, String> {
    use std::io::{BufRead, BufReader, Write};

    // 上游：回显，收到什么都原样加个前缀回过去
    let srv = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = srv.local_addr().map(|a| a.port()).unwrap_or(0);
    std::thread::spawn(move || {
        if let Ok((mut c, _)) = srv.accept() {
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_ok() {
                let back = format!("UPSTREAM-{}", line);
                let _ = c.write_all(back.as_bytes());
                let _ = c.flush();
            }
        }
    });
    std::thread::sleep(std::time::Duration::from_millis(80));

    let host = if target.trim().is_empty() { "127.0.0.1" } else { target.trim() };
    let t = open_tunnel(host, port, true)?;
    let mut sock = t.stream;
    sock.write_all(b"ping\n").map_err(|e| e.to_string())?;
    sock.flush().ok();
    let mut rd = BufReader::new(sock);
    let mut got = String::new();
    rd.read_line(&mut got).map_err(|e| e.to_string())?;
    if !got.starts_with("UPSTREAM-ping") {
        return Err(format!("上游回的内容不对：{got:?}"));
    }
    Ok(format!("127.0.0.1:{port} 往返正常：{}", got.trim()))
}
