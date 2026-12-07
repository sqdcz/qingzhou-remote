//! Launch the upstream Osmium client. Authentication and node selection stay in its UI.
#[cfg(windows)]
fn install_dir_from_registry() -> Option<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY};
    let key: Vec<u16> = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{D84B93F2-6C1E-4A95-8B27-5E3C1094F6A2}_is1".encode_utf16().chain(Some(0)).collect();
    let field: Vec<u16> = "InstallLocation".encode_utf16().chain(Some(0)).collect();
    for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
        let mut path = vec![0u16; 32768];
        let mut size = (path.len() * 2) as u32;
        let result = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), field.as_ptr(), RRF_RT_REG_SZ | view, std::ptr::null_mut(), path.as_mut_ptr().cast(), &mut size) };
        if result == 0 && size >= 2 {
            let len = path.iter().position(|c| *c == 0).unwrap_or(size as usize / 2);
            let dir = std::path::PathBuf::from(OsString::from_wide(&path[..len]));
            if dir.is_absolute() && dir.join("Osmium.exe").is_file() { return Some(dir); }
        }
    }
    None
}

#[cfg(windows)]
pub fn launch_installed() -> Result<(), String> {
    let common = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].into_iter()
        .filter_map(std::env::var_os).map(|root| std::path::PathBuf::from(root).join("Osmium"));
    let exe = install_dir_from_registry().into_iter().chain(common)
        .filter(|dir| dir.is_absolute()).map(|dir| dir.join("Osmium.exe")).find(|path| path.is_file())
        .ok_or("未找到已安装的 Osmium。可使用官方网页主控或下载安装客户端。")?;
    std::process::Command::new(exe).spawn().map(|_| ()).map_err(|e| format!("打开 Osmium 失败：{e}"))
}

#[cfg(not(windows))]
pub fn launch_installed() -> Result<(), String> {
    Err("请使用官方 Osmium 网页主控。".into())
}
