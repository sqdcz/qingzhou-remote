//! Resolve the GNU binding's two loader imports from Microsoft's embedded DLL.
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::PathBuf,
    sync::OnceLock,
};
const IMAGE: &[u8] = include_bytes!("../../../res/webview2/loader-x64.bin");
const LICENSE: &str = include_str!("../../../res/webview2/LICENSE.txt");
type Create = unsafe extern "system" fn(*const u16, *const u16, *mut c_void, *mut c_void) -> i32;
type Version = unsafe extern "system" fn(*const u16, *mut *mut u16) -> i32;
static API: OnceLock<(Create, Version)> = OnceLock::new();
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(lib: *mut c_void, symbol: *const u8) -> *mut c_void;
}

pub fn initialize() -> io::Result<()> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?;
    let dir = PathBuf::from(base)
        .join("QingzhouRemote/WebView2Loader")
        .join(hex::encode(Sha256::digest(IMAGE)));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("WebView2Loader.dll");
    if !path.exists() {
        let pending = dir.join(format!("{}.tmp", std::process::id()));
        File::create(&pending)?.write_all(IMAGE)?;
        if let Err(err) = std::fs::rename(&pending, &path) {
            let _ = std::fs::remove_file(&pending);
            if !path.exists() {
                return Err(err);
            }
        }
    }
    std::fs::write(dir.join("LICENSE.txt"), LICENSE)?;
    // Keep the verified file locked against writes and replacement until mapped.
    let mut file = OpenOptions::new().read(true).share_mode(1).open(&path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if bytes != IMAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SDK loader content mismatch",
        ));
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let lib = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x800); // system32 dependencies only
        if lib.is_null() {
            return Err(io::Error::last_os_error());
        }
        let create = GetProcAddress(
            lib,
            c"CreateCoreWebView2EnvironmentWithOptions".as_ptr().cast(),
        );
        let version = GetProcAddress(
            lib,
            c"GetAvailableCoreWebView2BrowserVersionString"
                .as_ptr()
                .cast(),
        );
        if create.is_null() || version.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _ = API.set((
            std::mem::transmute::<*mut c_void, Create>(create),
            std::mem::transmute::<*mut c_void, Version>(version),
        ));
    }
    Ok(())
}

#[no_mangle]
unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(
    folder: *const u16,
    data: *const u16,
    opts: *mut c_void,
    callback: *mut c_void,
) -> i32 {
    API.get().map_or(0x80004005u32 as i32, |&(create, _)| {
        create(folder, data, opts, callback)
    })
}
#[no_mangle]
unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(
    folder: *const u16,
    value: *mut *mut u16,
) -> i32 {
    API.get()
        .map_or(0x80004005u32 as i32, |&(_, version)| version(folder, value))
}
