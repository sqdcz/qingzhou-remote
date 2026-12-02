//! 开机自启。
//!
//! 三个平台三种做法，但对外只有三个函数：能不能用、开没开、开关。
//!
//! | 平台 | 落点 | 备注 |
//! |---|---|---|
//! | Windows | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | 不需要管理员，写当前用户 |
//! | Linux | `~/.config/autostart/qingzhou-remote.desktop` | XDG Autostart，GNOME/KDE/XFCE 都认 |
//! | macOS | — | 暂不支持，返回 NotSupported |
//!
//! **写的是 `--tray` 参数**：开机自启不该弹一个窗口糊在用户脸上，
//! 应该静默进托盘待命。真实启动参数的处理在 `app.rs`（`start_hidden`）。
//!
//! ## 为什么不用计划任务 / systemd service
//!
//! 客户端是**用户级**程序：用户登录才有意义，跟着登录会话走最稳。
//! Windows 计划任务要额外权限、还会在"未登录"时尝试启动而失败；
//! 注册表 Run 键就是为这个场景设计的。Linux 同理，`~/.config/autostart`
//! 由桌面环境在登录后拉起，比 user systemd 更贴合（有些发行版默认不启 user 实例）。

/// 结果：能不能开
#[derive(Debug, Clone, PartialEq)]
pub enum Support {
    /// 支持，附当前是否已启用
    Yes(bool),
    /// 平台不支持，附原因
    No(String),
}

/// 本平台有没有实现（纯编译期判断，不碰注册表/磁盘，可以每帧调）
pub fn supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "linux"))
}

/// 查询：本平台是否支持 + 当前状态
pub fn status() -> Support {
    #[cfg(target_os = "windows")]
    {
        Support::Yes(win::query().unwrap_or(false))
    }
    #[cfg(target_os = "linux")]
    {
        Support::Yes(linux::path().map(|p| p.exists()).unwrap_or(false))
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Support::No("当前平台暂不支持开机自启".into())
    }
}

/// 开 / 关
pub fn set(on: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if on {
            win::install()
        } else {
            win::remove()
        }
    }
    #[cfg(target_os = "linux")]
    {
        if on {
            linux::install()
        } else {
            linux::remove()
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = on;
        Err("当前平台暂不支持开机自启".into())
    }
}

/// 自启动命令：当前 exe + `--tray`
fn command_line() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("拿不到程序路径：{e}"))?;
    // 路径可能带空格，Windows 下必须加引号，否则 Run 键会把空格当分隔符
    Ok(format!("\"{}\" --tray", exe.display()))
}

/* ============================ Windows ============================ */

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;

    type HKEY = *mut c_void;
    const HKEY_CURRENT_USER: HKEY = 0x8000_0001u32 as isize as HKEY;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    extern "system" {
        fn RegOpenKeyExW(
            hkey: HKEY,
            sub: *const u16,
            reserved: u32,
            access: u32,
            out: *mut HKEY,
        ) -> i32;
        fn RegCloseKey(hkey: HKEY) -> i32;
        fn RegSetValueExW(
            hkey: HKEY,
            name: *const u16,
            reserved: u32,
            ty: u32,
            data: *const u8,
            bytes: u32,
        ) -> i32;
        fn RegDeleteValueW(hkey: HKEY, name: *const u16) -> i32;
        fn RegQueryValueExW(
            hkey: HKEY,
            name: *const u16,
            reserved: *mut u32,
            ty: *mut u32,
            data: *mut u8,
            bytes: *mut u32,
        ) -> i32;
    }

    const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const NAME: &str = "QingzhouRemote";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open(access: u32) -> Result<HKEY, String> {
        let mut h: HKEY = std::ptr::null_mut();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(KEY).as_ptr(), 0, access, &mut h) };
        if rc != 0 || h.is_null() {
            return Err(format!("打开注册表失败（错误码 {rc}）"));
        }
        Ok(h)
    }

    pub fn install() -> Result<(), String> {
        let cmd = super::command_line()?;
        let h = open(KEY_SET_VALUE)?;
        // 必须带结尾 \0，且字节数包含它，否则读出来会粘上后面的垃圾
        let data = wide(&cmd);
        let bytes = (data.len() * 2) as u32;
        let rc = unsafe {
            RegSetValueExW(h, wide(NAME).as_ptr(), 0, REG_SZ, data.as_ptr() as *const u8, bytes)
        };
        unsafe { RegCloseKey(h) };
        if rc != 0 {
            return Err(format!("写入自启动项失败（错误码 {rc}）"));
        }
        Ok(())
    }

    pub fn remove() -> Result<(), String> {
        let h = open(KEY_SET_VALUE)?;
        let rc = unsafe { RegDeleteValueW(h, wide(NAME).as_ptr()) };
        unsafe { RegCloseKey(h) };
        // 本来就没有不算错误
        if rc != 0 && rc != ERROR_FILE_NOT_FOUND {
            return Err(format!("删除自启动项失败（错误码 {rc}）"));
        }
        Ok(())
    }

    pub fn query() -> Result<bool, String> {
        let h = open(KEY_QUERY_VALUE)?;
        let mut buf = vec![0u8; 2048];
        let mut bytes = buf.len() as u32;
        let rc = unsafe {
            RegQueryValueExW(
                h,
                wide(NAME).as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                &mut bytes,
            )
        };
        unsafe { RegCloseKey(h) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if rc != 0 {
            return Err(format!("读取自启动项失败（错误码 {rc}）"));
        }
        Ok(bytes > 0)
    }
}

/* ============================ Linux ============================ */

#[cfg(target_os = "linux")]
mod linux {
    use std::path::PathBuf;

    pub fn path() -> Option<PathBuf> {
        let base = std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")))
            .ok()?;
        Some(base.join("autostart").join("qingzhou-remote.desktop"))
    }

    pub fn install() -> Result<(), String> {
        let p = path().ok_or("找不到 ~/.config 目录")?;
        let cmd = super::command_line()?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("创建目录失败：{e}"))?;
        }
        // Exec 里的引号按 Desktop Entry 规范要转义；路径有空格时尤其重要
        let exec = cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let body = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=轻舟远程\n\
             Comment=远程桌面客户端（开机静默启动到托盘）\n\
             Exec={exec}\n\
             Terminal=false\n\
             Hidden=false\n\
             X-GNOME-Autostart-enabled=true\n\
             Categories=Network;\n"
        );
        std::fs::write(&p, body).map_err(|e| format!("写入自启动文件失败：{e}"))?;
        Ok(())
    }

    pub fn remove() -> Result<(), String> {
        let p = path().ok_or("找不到自启动目录")?;
        match std::fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("删除自启动文件失败：{e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn command_line_has_exe_and_flag() {
        let c = super::command_line().unwrap();
        assert!(c.contains("--tray"));
        // Windows 下必须带引号（路径可能含空格）
        #[cfg(target_os = "windows")]
        assert!(c.starts_with('"'));
    }

    #[test]
    fn supported_matches_platform() {
        assert_eq!(super::supported(), cfg!(any(target_os = "windows", target_os = "linux")));
    }

    /// Linux 上真写一遍、读一遍、删一遍。
    ///
    /// 用临时 XDG_CONFIG_HOME，不碰用户的真实配置。
    /// 这个测试会验证 desktop entry 的关键字段——
    /// 少一个 Exec 或者名字拼错，GNOME 会静默不启动，很难查。
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_install_and_remove_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("qz-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // 注意：进程内改环境变量会影响其他测试，所以这里只做一次且用完还原
        let old = std::env::var("XDG_CONFIG_HOME").ok();
        std::env::set_var("XDG_CONFIG_HOME", &tmp);

        super::set(true).expect("写自启动失败");
        let p = tmp.join("autostart/qingzhou-remote.desktop");
        assert!(p.exists(), "desktop 文件没生成");
        let body = std::fs::read_to_string(&p).unwrap();
        assert!(body.contains("[Desktop Entry]"));
        assert!(body.contains("Exec="), "缺 Exec，桌面环境不会启动它");
        assert!(body.contains("--tray"), "自启动必须静默进托盘");
        assert!(body.contains("Type=Application"));

        super::set(false).expect("删自启动失败");
        assert!(!p.exists(), "desktop 文件没删掉");

        // 再删一次不应该报错
        super::set(false).expect("重复删除应当无害");

        match old {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
