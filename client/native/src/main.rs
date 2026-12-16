//! 轻舟远程 · 原生客户端
//!
//! 轻舟主界面使用 Rust + egui 自绘。Windows 的第三方控制页使用隔离的 WebView2 窗口。

// Windows 双击运行时不弹黑色命令行窗口
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod account_client;
mod app;
mod autostart;
mod clipboard;
mod file_transfer;
mod fonts;
#[cfg(windows)]
mod graphics;
mod identity;
mod net;
mod net_task;
mod provider_host;
mod profile_ui;
#[cfg(windows)]
mod moonlight;
mod platform;
mod single_instance;
mod store;
mod tailscale;
mod term;
mod theme;
mod tray;
#[cfg(windows)]
mod update;
mod video_settings;
mod views;
mod widgets;

/// 进程启动时刻，用来量冷启动
pub static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Windows 上弹一个错误框，避免 GUI 程序出错时「什么都看不到」
#[cfg(target_os = "windows")]
fn show_error_box(msg: &str) {
    extern "system" {
        fn MessageBoxW(h: *mut std::ffi::c_void, text: *const u16, cap: *const u16, ty: u32) -> i32;
    }
    let text: Vec<u16> = format!("{msg}\0").encode_utf16().collect();
    let cap: Vec<u16> = "轻舟远程 · 启动失败\0".encode_utf16().collect();
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), cap.as_ptr(), 0x10) };
}

/// 提示框（信息图标），用于「已经在运行」这类非错误场景
#[cfg(target_os = "windows")]
fn show_info_box(msg: &str) {
    extern "system" {
        fn MessageBoxW(h: *mut std::ffi::c_void, text: *const u16, cap: *const u16, ty: u32) -> i32;
    }
    let text: Vec<u16> = format!("{msg}\0").encode_utf16().collect();
    let cap: Vec<u16> = "轻舟远程\0".encode_utf16().collect();
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), cap.as_ptr(), 0x40) };
}

/// 唤醒已存在的实例：找到它的托盘隐藏窗口，`PostMessage` 一个「显示主界面」。
///
/// 为什么不用命名事件：命名事件是**手动重置**的，一旦置位就一直保持信号态，
/// 监听线程每秒都会被唤醒一次，看起来"永远有待处理请求"。
/// 而窗口消息是一次性的，投递失败也能立刻知道（说明老进程已经不在了）。
#[cfg(target_os = "windows")]
fn wake_existing_instance() -> bool {
    extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut std::ffi::c_void;
        fn GetWindowThreadProcessId(hwnd: *mut std::ffi::c_void, pid: *mut u32) -> u32;
        fn AllowSetForegroundWindow(pid: u32) -> i32;
        fn PostMessageW(hwnd: *mut std::ffi::c_void, msg: u32, w: usize, l: isize) -> i32;
    }
    let class: Vec<u16> = "QingzhouTrayWindow\0".encode_utf16().collect();
    let title: Vec<u16> = "QINGZHOU_TRAY_WINDOW\0".encode_utf16().collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), title.as_ptr());
            if !hwnd.is_null() {
                let mut pid = 0;
                if GetWindowThreadProcessId(hwnd, &mut pid) != 0 {
                    AllowSetForegroundWindow(pid);
                    if PostMessageW(hwnd, crate::tray::WM_QZ_ACTIVATE, 0, 0) != 0 {
                        return true;
                    }
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        // The first process acquires the mutex before creating its window.
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(not(target_os = "windows"))]
fn wake_existing_instance() -> bool {
    false
}

/// 退出兜底：无论从哪儿发起退出，用户都应该在 1 秒内看到进程消失。
///
/// 之前的教训：托盘线程在 `process::exit` 里可能卡在日志文件锁上；
/// 网络线程可能还在阻塞读。与其指望每个线程都干净退出，
/// 不如起一个「看门线程」——发起退出的同时，1 秒后强制终止进程。
fn install_hard_exit_fallback() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::Builder::new()
            .name("qz-hard-exit".into())
            .spawn(|| loop {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if crate::app::quit_requested() {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    // 正常路径早就 exit 了；能走到这儿说明有人卡住了
                    std::process::exit(0);
                }
            })
            .ok();
    });
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    if let Some(result) = provider_host::run_child() {
        if let Err(message) = result { show_error_box(&message); }
        return Ok(());
    }
    START.get_or_init(std::time::Instant::now);
    #[cfg(windows)]
    {
        graphics::init();
        if std::env::args_os().any(|a| a == "--graphics-selftest"
            || a == "--graphics-compat-selftest") {
            graphics::selftest();
        }
    }

    // `--tray`：开机自启时静默进托盘，不弹窗口。
    // 只有在托盘真的挂上之后才会隐藏（见 App::update），
    // 否则会变成「进程在跑但谁也看不见」——那是最糟糕的形态。
    // `--term-selftest`：只看远程终端能不能起来（CI 和排障用，不开窗口）
    // `--tunnel-selftest <host:port>`：把一条转发通道跑通（CI 与排障用）
    if let Some(pos) = std::env::args().position(|a| a == "--tunnel-selftest") {
        let target = std::env::args().nth(pos + 1).unwrap_or_default();
        match term::tunnel_selftest(&target) {
            Ok(out) => {
                println!("TUNNEL_SELFTEST_OK");
                println!("{out}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("TUNNEL_SELFTEST_FAIL {e}");
                std::process::exit(1);
            }
        }
    }

    if std::env::args().any(|a| a == "--term-selftest") {
        match term::selftest() {
            Ok(out) => {
                println!("TERM_SELFTEST_OK");
                println!("{}", out.trim());
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("TERM_SELFTEST_FAIL {e}");
                std::process::exit(1);
            }
        }
    }

    if std::env::args().any(|a| a == "--tray" || a == "--minimized" || a == "-t") {
        crate::app::START_HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    // 信号处理：Windows 上托盘线程、网络线程都可能触发退出。
    // 统一走一个「硬退出」兜底，避免某个线程卡在锁里导致进程赖着不走。
    install_hard_exit_fallback();

    // 任何 panic 都写日志 + 弹框。GUI 子程序默认吞掉所有错误，
    // 没有这个 hook 用户只会看到「双击没反应」。
    // 注意：写日志用原始 IO，不抢日志锁，否则 panic 在持锁线程里会死锁。
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("程序异常：{info}");
        crate::app::log_line_raw(&msg);
        #[cfg(target_os = "windows")]
        show_error_box(&format!(
            "{msg}\n\n详细日志：%LOCALAPPDATA%\\轻舟远程\\启动日志.txt"
        ));
    }));
    crate::app::log_line("=== 程序启动 ===");

    // 单实例：已有实例在跑就直接退出，避免两个进程抢同一个数据端口
    crate::app::log_line("检查单实例锁…");
    let _lock = match single_instance::acquire() {
        Some(l) => l,
        None => {
            crate::app::log_line("已有实例在运行，唤醒它的主窗口后退出");
            #[cfg(target_os = "windows")]
            {
                // 已经有实例在跑：不弹烦人的对话框，直接把它的窗口叫到前台。
                // 用户双击图标的本意就是「让我看看界面」，叫出来正好。
                if wake_existing_instance() {
                    crate::app::log_line("已向运行中的实例发出显示请求");
                } else {
                    show_info_box("轻舟远程已经在运行。\n\n如果看不到界面，请在右下角托盘图标上右键 →「显示主界面」。");
                }
            }
            return Ok(());
        }
    };

    // Publish the activation window before graphics, fonts and app state are initialized.
    crate::tray::init();
    // Only the primary desktop instance may restore sharing. Start before window creation.
    #[cfg(windows)]
    let attach_sharing = views::settings::sunshine::prepare();
    crate::app::log_line("单实例锁通过，初始化协议…");
    // 协议类型注册表要在任何编解码之前就位
    qzoj_proto::register_all();
    crate::app::log_line("创建窗口…");
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 660.0])
            .with_min_inner_size([520.0, 400.0])
            .with_title("轻舟远程")
            // 自绘标题栏：去掉系统装饰，靠 StartDrag 拖动
            .with_decorations(false)
            .with_transparent(false),
        vsync: true,
        ..Default::default()
    };

    let result = eframe::run_native(
        "轻舟远程",
        opts,
        Box::new(move |cc| {
            #[cfg(windows)]
            attach_sharing(&cc.egui_ctx);
            Ok(Box::new(app::App::new(cc)))
        }),
    );
    crate::tray::shutdown();
    if let Err(e) = &result {
        crate::app::log_line(&format!("窗口初始化失败：{e}"));
        #[cfg(target_os = "windows")]
        show_error_box(&format!(
            "界面初始化失败，通常是显卡驱动或 OpenGL 不可用。\n\n{e}\n\n\
             请在本机桌面重试；如日志显示 Microsoft GDI Generic / OpenGL 1.1，请安装电脑或显卡厂商提供的对应驱动。\n\
             详细日志：%LOCALAPPDATA%\\轻舟远程\\启动日志.txt"
        ));
    }
    result
}
