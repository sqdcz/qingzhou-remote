use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    SetHandleInformation, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};
use zeroize::{Zeroize, Zeroizing};

const HELPER_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_UUID_LEN: usize = 128;
const PIPE_BUFFER_SIZE: u32 = 4096;
const POLL_INTERVAL_MS: u32 = 25;
const REAP_TIMEOUT_MS: u32 = 1000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const INACTIVE: &str = "配对请求已取消或超时。";
const START_FAILED: &str = "无法启动或管理配对辅助程序。";

fn helper_path() -> Option<PathBuf> {
    let current = std::env::current_exe().ok()?;
    let mut path = current.parent()?.to_path_buf();
    for component in ["engines", "MoonlightPairHelper", "Moonlight.exe"] {
        path.push(component);
        let metadata = fs::symlink_metadata(&path).ok()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
        let expected_type = if component == "Moonlight.exe" {
            metadata.is_file()
        } else {
            metadata.is_dir()
        };
        if !expected_type {
            return None;
        }
    }
    Some(path)
}

pub(super) fn available() -> bool {
    helper_path().is_some()
}

/// Run on a worker. `live` tracks the approved session and its deadline.
pub(super) fn run(
    profile: &Path,
    identity: &str,
    request: [u8; 16],
    mut pin: u16,
    certificate_sha256: [u8; 32],
    live: impl Fn() -> bool,
) -> Result<(), String> {
    let deadline = Instant::now() + HELPER_TIMEOUT;
    let frame = encode_frame(identity, &request, pin, &certificate_sha256);
    pin.zeroize();
    let frame = frame?;
    let check_live = || {
        if Instant::now() >= deadline || !live() {
            Err(INACTIVE.to_owned())
        } else {
            Ok(())
        }
    };
    check_live()?;
    let executable = helper_path().ok_or("未找到配对辅助程序。")?;
    if !profile.is_absolute() || !profile.join("portable.dat").is_file() {
        return Err("配对目录尚未准备。".into());
    }
    let (child, thread) = spawn(&executable, profile, frame, &check_live)?;
    check_live()?;
    // SAFETY: The thread handle is owned and refers to the suspended primary thread.
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        return Err(START_FAILED.into());
    }
    drop(thread);
    match child.wait(check_live)? {
        0 => Ok(()),
        1 => Err("串流配对或保存配对记录失败。".into()),
        2 => Err("配对请求或本地配对目录无效，或配对目录正在使用。".into()),
        _ => Err("配对辅助程序异常退出。".into()),
    }
}

fn encode_frame(
    identity: &str,
    request: &[u8; 16],
    mut pin: u16,
    certificate_sha256: &[u8; 32],
) -> Result<Zeroizing<Vec<u8>>, String> {
    if pin > 9999
        || *request == [0; 16]
        || *certificate_sha256 == [0; 32]
        || !(1..=MAX_UUID_LEN).contains(&identity.len())
        || !identity
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        pin.zeroize();
        return Err("配对凭据无效。".into());
    }
    let mut frame = Zeroizing::new(Vec::with_capacity(56 + identity.len()));
    frame.extend_from_slice(b"QZP10000");
    for digit in frame[4..8].iter_mut().rev() {
        *digit = b'0' + (pin % 10) as u8;
        pin /= 10;
    }
    pin.zeroize();
    frame.extend_from_slice(request);
    frame.extend_from_slice(certificate_sha256);
    frame.extend_from_slice(identity.as_bytes());
    Ok(frame)
}

struct Child {
    process: OwnedHandle,
    job: Option<OwnedHandle>,
}

impl Child {
    fn wait(&self, check_live: impl Fn() -> Result<(), String>) -> Result<u32, String> {
        loop {
            check_live()?;
            // SAFETY: The owned process handle remains valid for both calls.
            match unsafe { WaitForSingleObject(self.process.as_raw_handle(), POLL_INTERVAL_MS) } {
                WAIT_OBJECT_0 => {
                    check_live()?;
                    let mut code = 0;
                    if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
                        return Err(START_FAILED.into());
                    }
                    return Ok(code);
                }
                WAIT_TIMEOUT => continue,
                _ => return Err(START_FAILED.into()),
            }
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // Closing the non-inherited job handle terminates all remaining members.
        drop(self.job.take());
        // SAFETY: The process handle stays open until this method returns.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), REAP_TIMEOUT_MS) };
    }
}

fn create_job() -> Result<OwnedHandle, String> {
    // SAFETY: Null security attributes create a non-inheritable handle.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(START_FAILED.into());
    }
    // SAFETY: The successful call above returned a fresh handle. Zero is valid for the limits.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The limit pointer and size describe the initialized structure and job is open.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(START_FAILED.into());
    }
    Ok(job)
}

struct Attributes {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
}

impl Attributes {
    fn new() -> Result<Self, String> {
        let mut bytes = 0;
        // SAFETY: A null list queries the required allocation size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        if bytes == 0 {
            return Err(START_FAILED.into());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        // SAFETY: Storage is aligned, pinned by its allocation and at least bytes long.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) } == 0 {
            return Err(START_FAILED.into());
        }
        Ok(Self {
            list,
            _storage: storage,
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: The successfully initialized list is still backed by live storage.
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

fn wide_path(path: &Path) -> Result<Vec<u16>, String> {
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(START_FAILED.into());
    }
    wide.push(0);
    Ok(wide)
}

fn spawn(
    executable: &Path,
    profile: &Path,
    frame: Zeroizing<Vec<u8>>,
    check_live: impl Fn() -> Result<(), String>,
) -> Result<(Child, OwnedHandle), String> {
    let application = wide_path(executable)?;
    let directory = wide_path(profile)?;
    let mut command: Vec<_> = "Moonlight.exe qz-pair-stdin\0".encode_utf16().collect();
    let job = create_job()?;
    let output = OpenOptions::new()
        .write(true)
        .open(r"\\.\NUL")
        .map_err(|_| START_FAILED)?;
    let mut reader = null_mut();
    let mut writer = null_mut();
    // SAFETY: Both output pointers are valid. Null security attributes disallow inheritance.
    if unsafe { CreatePipe(&mut reader, &mut writer, null(), PIPE_BUFFER_SIZE) } == 0 {
        return Err(START_FAILED.into());
    }
    // SAFETY: The successful call returned a fresh handle for each end.
    let input = unsafe { OwnedHandle::from_raw_handle(reader) };
    let mut writer = unsafe { File::from_raw_handle(writer) };
    let inherited = [input.as_raw_handle(), output.as_raw_handle()];
    let attributes = Attributes::new()?;
    check_live()?;
    for handle in inherited {
        // SAFETY: Only these two open handles are marked inheritable. The writer remains private.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(START_FAILED.into());
        }
    }
    // SAFETY: The listed handles stay open through CreateProcessW and the array outlives the list.
    if unsafe {
        UpdateProcThreadAttribute(
            attributes.list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherited.as_ptr().cast(),
            size_of_val(&inherited),
            null_mut(),
            null(),
        )
    } == 0
    {
        return Err(START_FAILED.into());
    }
    // SAFETY: The zeroed Win32 POD structures are populated below as required by CreateProcessW.
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherited[0];
    startup.StartupInfo.hStdOutput = inherited[1];
    startup.StartupInfo.hStdError = inherited[1];
    startup.lpAttributeList = attributes.list;
    // SAFETY: The strings are NUL terminated, command is mutable and the startup list and handles
    // are live. The only handles allowed into the child are stdin and the shared NUL output.
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_NO_WINDOW,
            null(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    drop(input);
    drop(output);
    if created == 0 {
        return Err(START_FAILED.into());
    }
    // SAFETY: Successful process creation returned fresh handles for the process and thread.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    // SAFETY: Both handles are open and the suspended process cannot launch children yet.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } == 0 {
        // SAFETY: The process handle remains valid across termination and the bounded wait.
        unsafe {
            TerminateProcess(process.as_raw_handle(), 1);
            WaitForSingleObject(process.as_raw_handle(), REAP_TIMEOUT_MS);
        }
        return Err(START_FAILED.into());
    }
    let child = Child {
        process,
        job: Some(job),
    };
    check_live()?;
    // One frame (at most 184 bytes) fits in the empty pipe. Writing while the child is still
    // suspended also gives it a complete frame and EOF as soon as it starts.
    writer.write_all(&frame).map_err(|_| "无法交付配对凭据。")?;
    drop(writer);
    drop(frame);
    Ok((child, thread))
}

#[cfg(test)]
mod tests {
    use super::encode_frame;

    #[test]
    fn frame_preserves_leading_zeroes_and_raw_fields() {
        let request = [0x81; 16];
        let cert = [0x93; 32];
        let frame = encode_frame("Abc-123", &request, 42, &cert).unwrap();
        assert_eq!(&frame[..8], b"QZP10042");
        assert_eq!(&frame[8..24], &request);
        assert_eq!(&frame[24..56], &cert);
        assert_eq!(&frame[56..], b"Abc-123");
        assert_eq!(
            encode_frame(&"a".repeat(128), &request, 0, &cert)
                .unwrap()
                .len(),
            184
        );
    }

    #[test]
    fn frame_rejects_invalid_fields() {
        let request = [1; 16];
        let cert = [2; 32];
        for uuid in ["", "a_b", "a\0b", "配对", &"a".repeat(129)] {
            assert!(encode_frame(uuid, &request, 42, &cert).is_err());
        }
        assert!(encode_frame("a", &request, 10000, &cert).is_err());
        assert!(encode_frame("a", &[0; 16], 42, &cert).is_err());
        assert!(encode_frame("a", &request, 42, &[0; 32]).is_err());
    }
}
