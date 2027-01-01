//! Cross-platform OS utilities for `billow-cli`:
//! - SHA-256 file digests (shim binary checksum verification)
//! - Executable PATH resolution with skip-directory anti-recursion & Windows PATHEXT
//! - Process creation time lookup (Windows `GetProcessTimes`)
//! - Windows local nested Job Object for `--wait-children`

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Computes lowercase hex SHA-256 digest of a file.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Normalizes a path for case-insensitive (Windows) or exact (Unix) directory comparison.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| normalize_lexical(a));
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| normalize_lexical(b));
    let ca_lossy = ca.to_string_lossy();
    let cb_lossy = cb.to_string_lossy();
    let sa = strip_verbatim_prefix(&ca_lossy);
    let sb = strip_verbatim_prefix(&cb_lossy);
    #[cfg(target_os = "windows")]
    {
        sa.trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(sb.trim_end_matches(['\\', '/']))
    }
    #[cfg(not(target_os = "windows"))]
    {
        sa.trim_end_matches('/') == sb.trim_end_matches('/')
    }
}

fn strip_verbatim_prefix(s: &str) -> &str {
    s.strip_prefix(r"\\?\").unwrap_or(s)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    let trimmed = s.trim();
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(trimmed.replace('/', "\\").trim_end_matches('\\'))
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from(trimmed.trim_end_matches('/'))
    }
}

/// Checks if `candidate` lives inside directory `dir`.
pub fn is_in_dir(candidate: &Path, dir: &Path) -> bool {
    candidate
        .parent()
        .is_some_and(|parent| paths_equal(parent, dir))
}

/// Splits a PATH string using the platform separator.
pub fn split_path_var(raw: &str) -> Vec<PathBuf> {
    std::env::split_paths(raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

/// Resolves an executable command across `path_dirs`, optionally skipping `skip_dir`
/// (to prevent a Billow shim from recursing into itself).
pub fn resolve_command_in_dirs(
    command: &str,
    path_dirs: &[PathBuf],
    skip_dir: Option<&Path>,
) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }

    let cmd_path = Path::new(trimmed);
    if trimmed.contains('/') || trimmed.contains('\\') {
        return check_candidate_path(cmd_path);
    }

    for dir in path_dirs {
        if let Some(skip) = skip_dir {
            if paths_equal(dir, skip) {
                continue;
            }
        }
        let candidate = dir.join(trimmed);
        if let Some(found) = check_candidate_path(&candidate) {
            return Some(found);
        }
    }
    None
}

/// Resolves an executable using the current process `PATH` environment variable.
pub fn resolve_command(command: &str, skip_dir: Option<&Path>) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path_var)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    resolve_command_in_dirs(command, &dirs, skip_dir)
}

fn check_candidate_path(base: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if base.is_file() {
            return Some(base.to_path_buf());
        }
        // Only try PATHEXT when no explicit executable extension is already present.
        let pathext = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        let base_str = base.to_string_lossy();
        for ext in pathext.split(';').map(str::trim).filter(|e| !e.is_empty()) {
            let candidate = PathBuf::from(format!("{base_str}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
            let lower_candidate = PathBuf::from(format!("{base_str}{}", ext.to_ascii_lowercase()));
            if lower_candidate.is_file() {
                return Some(lower_candidate);
            }
        }
        None
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(base) {
            if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
                return Some(base.to_path_buf());
            }
        }
        None
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        if base.is_file() {
            Some(base.to_path_buf())
        } else {
            None
        }
    }
}

/// Returns the OS creation timestamp for `pid` (Windows FILETIME 100ns ticks; 0 on Unix).
pub fn process_creation_time(pid: u32) -> u64 {
    #[cfg(target_os = "windows")]
    {
        windows_proc::process_creation_time(pid).unwrap_or(0)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        0
    }
}

/// Local nested Job Object helper for waiting on all descendant processes (`--wait-children`).
pub struct ChildWaitJob {
    #[cfg(target_os = "windows")]
    inner: Option<windows_proc::LocalJobHandle>,
}

impl ChildWaitJob {
    pub fn create(enabled: bool) -> Self {
        #[cfg(target_os = "windows")]
        {
            Self {
                inner: if enabled {
                    windows_proc::LocalJobHandle::new().ok()
                } else {
                    None
                },
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = enabled;
            Self {}
        }
    }

    pub fn assign_pid(&self, pid: u32) {
        #[cfg(target_os = "windows")]
        if let Some(ref job) = self.inner {
            let _ = job.assign_pid(pid);
        }
        #[cfg(not(target_os = "windows"))]
        let _ = pid;
    }

    pub fn wait_until_empty(&self) {
        #[cfg(target_os = "windows")]
        if let Some(ref job) = self.inner {
            job.wait_until_empty();
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_proc {
    use std::ffi::c_void;
    use std::ptr;
    use std::time::Duration;

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;

    const PROCESS_QUERY_LIMITED_INFORMATION: Dword = 0x1000;
    const PROCESS_SET_QUOTA: Dword = 0x0100;
    const PROCESS_TERMINATE: Dword = 0x0001;
    const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: Dword = 1;

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: Dword,
        high: Dword,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectBasicAccountingInformation {
        total_user_time: i64,
        total_kernel_time: i64,
        this_period_total_user_time: i64,
        this_period_total_kernel_time: i64,
        total_page_fault_count: Dword,
        total_processes: Dword,
        active_processes: Dword,
        total_terminated_processes: Dword,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(desired_access: Dword, inherit_handle: Bool, process_id: Dword) -> Handle;
        fn GetProcessTimes(
            process: Handle,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> Bool;
        fn CreateJobObjectW(security_attributes: *mut c_void, name: *const u16) -> Handle;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
        fn QueryInformationJobObject(
            job: Handle,
            info_class: Dword,
            info: *mut c_void,
            info_len: Dword,
            return_len: *mut Dword,
        ) -> Bool;
        fn CloseHandle(h: Handle) -> Bool;
    }

    pub(super) fn process_creation_time(pid: u32) -> Option<u64> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut creation = FileTime::default();
            let mut exit = FileTime::default();
            let mut kernel = FileTime::default();
            let mut user = FileTime::default();
            let ok = GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user);
            let _ = CloseHandle(h);
            if ok == 0 {
                return None;
            }
            Some(((creation.high as u64) << 32) | (creation.low as u64))
        }
    }

    pub(super) struct LocalJobHandle(Handle);

    impl LocalJobHandle {
        pub(super) fn new() -> Result<Self, ()> {
            let h = unsafe { CreateJobObjectW(ptr::null_mut(), ptr::null()) };
            if h.is_null() {
                Err(())
            } else {
                Ok(Self(h))
            }
        }

        pub(super) fn assign_pid(&self, pid: u32) -> Result<(), ()> {
            unsafe {
                let proc_h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                if proc_h.is_null() {
                    return Err(());
                }
                let ok = AssignProcessToJobObject(self.0, proc_h);
                let _ = CloseHandle(proc_h);
                if ok != 0 { Ok(()) } else { Err(()) }
            }
        }

        pub(super) fn active_processes(&self) -> Option<u32> {
            unsafe {
                let mut info = JobObjectBasicAccountingInformation::default();
                let mut returned: Dword = 0;
                let ok = QueryInformationJobObject(
                    self.0,
                    JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                    (&mut info as *mut JobObjectBasicAccountingInformation).cast(),
                    std::mem::size_of::<JobObjectBasicAccountingInformation>() as Dword,
                    &mut returned,
                );
                if ok != 0 {
                    Some(info.active_processes)
                } else {
                    None
                }
            }
        }

        pub(super) fn wait_until_empty(&self) {
            loop {
                match self.active_processes() {
                    Some(0) | None => break,
                    Some(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            }
        }
    }

    impl Drop for LocalJobHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_file_computes_known_digest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.bin");
        // Standard NIST FIPS 180-4 SHA-256 test vector for "abc".
        std::fs::write(&file, b"abc").unwrap();
        let digest = sha256_file(&file).unwrap();
        assert_eq!(digest.len(), 64);
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn resolve_command_skips_shims_directory_to_avoid_self_recursion() {
        let dir = tempfile::tempdir().unwrap();
        let shims_dir = dir.path().join("shims");
        let real_dir = dir.path().join("real");
        std::fs::create_dir_all(&shims_dir).unwrap();
        std::fs::create_dir_all(&real_dir).unwrap();

        #[cfg(target_os = "windows")]
        let (shim_file, real_file) = (shims_dir.join("mytool.exe"), real_dir.join("mytool.cmd"));
        #[cfg(not(target_os = "windows"))]
        let (shim_file, real_file) = (shims_dir.join("mytool"), real_dir.join("mytool"));

        std::fs::write(&shim_file, b"shim").unwrap();
        std::fs::write(&real_file, b"real").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shim_file, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&real_file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let dirs = vec![shims_dir.clone(), real_dir.clone()];
        let found = resolve_command_in_dirs("mytool", &dirs, Some(&shims_dir)).unwrap();
        assert!(paths_equal(&found, &real_file));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_current_process_creation_time_is_nonzero() {
        assert!(process_creation_time(std::process::id()) > 0);
    }
}
