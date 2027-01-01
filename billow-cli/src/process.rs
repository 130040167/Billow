//! Cross-platform OS utilities for `billow-cli`:
//! - SHA-256 file digests (shim binary checksum verification)
//! - Executable PATH resolution with skip-directory anti-recursion & Windows PATHEXT
//! - Process creation time lookup (Windows `GetProcessTimes`)
//! - Zero-race suspended process launch (`CREATE_SUSPENDED` on Windows, pre-exec pipe barrier on Unix)
//! - Descendant process waiting (`--wait-children`: Windows nested Job Object / Unix process group)

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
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

/// Descendant waiter for `--wait-children`:
/// - Windows: local nested Job Object polling `ActiveProcesses`.
/// - Unix (macOS / Linux): isolates child into its own process group (`setpgid(0, 0)`) and
///   polls `kill(-pgid, 0)` until `ESRCH` confirms all surviving descendants have exited.
pub struct ChildWaitJob {
    #[cfg(target_os = "windows")]
    inner: Option<windows_proc::LocalJobHandle>,
    #[cfg(unix)]
    enabled: bool,
    #[cfg(unix)]
    pgid: std::sync::atomic::AtomicI32,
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
        #[cfg(unix)]
        {
            Self {
                enabled,
                pgid: std::sync::atomic::AtomicI32::new(0),
            }
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        {
            let _ = enabled;
            Self {}
        }
    }

    /// Configures `cmd` before spawning so descendants are tracked (Unix process group setup).
    pub fn configure_command(&self, cmd: &mut Command) {
        #[cfg(unix)]
        if self.enabled {
            unix_proc::configure_process_group(cmd);
        }
        #[cfg(not(unix))]
        let _ = cmd;
    }

    pub fn assign_pid(&self, pid: u32) {
        #[cfg(target_os = "windows")]
        if let Some(ref job) = self.inner {
            let _ = job.assign_pid(pid);
        }
        #[cfg(unix)]
        if self.enabled {
            if let Ok(pgid) = i32::try_from(pid) {
                self.pgid.store(pgid, std::sync::atomic::Ordering::SeqCst);
            }
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        let _ = pid;
    }

    pub fn wait_until_empty(&self) {
        #[cfg(target_os = "windows")]
        if let Some(ref job) = self.inner {
            job.wait_until_empty();
        }
        #[cfg(unix)]
        if self.enabled {
            let pgid = self.pgid.load(std::sync::atomic::Ordering::SeqCst);
            if pgid > 0 {
                unix_proc::wait_for_process_group_empty(pgid);
            }
        }
    }
}

/// Child process created in a suspended / pre-exec barrier state so the caller can register
/// a kernel session and bind OS Job Objects BEFORE the target program executes a single instruction.
///
/// Dropping a `SuspendedChild` without calling `resume()` automatically aborts/terminates the child.
pub struct SuspendedChild {
    #[cfg(target_os = "windows")]
    inner: windows_proc::WindowsSuspendedChild,
    #[cfg(unix)]
    inner: unix_proc::UnixSuspendedChild,
    #[cfg(not(any(target_os = "windows", unix)))]
    inner: Option<(Child, ChildWaitJob)>,
}

impl SuspendedChild {
    pub fn spawn(cmd: Command, wait_children: bool) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(Self {
                inner: windows_proc::WindowsSuspendedChild::spawn(cmd, wait_children)?,
            })
        }
        #[cfg(unix)]
        {
            Ok(Self {
                inner: unix_proc::UnixSuspendedChild::spawn(cmd, wait_children)?,
            })
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        {
            let mut cmd = cmd;
            let wait_job = ChildWaitJob::create(wait_children);
            let child = cmd.spawn().map_err(|e| e.to_string())?;
            wait_job.assign_pid(child.id());
            Ok(Self {
                inner: Some((child, wait_job)),
            })
        }
    }

    pub fn pid(&self) -> u32 {
        #[cfg(any(target_os = "windows", unix))]
        {
            self.inner.pid()
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        {
            self.inner.as_ref().map(|(c, _)| c.id()).unwrap_or(0)
        }
    }

    pub fn creation_time(&self) -> u64 {
        process_creation_time(self.pid())
    }

    pub fn resume(self) -> Result<(Child, ChildWaitJob), String> {
        #[cfg(any(target_os = "windows", unix))]
        {
            self.inner.resume()
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        {
            let mut this = self;
            this.inner
                .take()
                .ok_or_else(|| "子进程句柄已消费".to_string())
        }
    }

    pub fn abort(mut self) {
        #[cfg(any(target_os = "windows", unix))]
        {
            self.inner.abort();
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        if let Some((mut child, _)) = self.inner.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_proc {
    use super::ChildWaitJob;
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::ptr;
    use std::time::Duration;

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;

    const CREATE_SUSPENDED: Dword = 0x0000_0004;
    const TH32CS_SNAPTHREAD: Dword = 0x0000_0004;
    const THREAD_SUSPEND_RESUME: Dword = 0x0002;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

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
    struct ThreadEntry32 {
        dw_size: Dword,
        cnt_usage: Dword,
        th32_thread_id: Dword,
        th32_owner_process_id: Dword,
        tp_base_pri: i32,
        tp_delta_pri: i32,
        dw_flags: Dword,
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
        fn CreateToolhelp32Snapshot(flags: Dword, th32_process_id: Dword) -> Handle;
        fn Thread32First(snapshot: Handle, lpte: *mut ThreadEntry32) -> Bool;
        fn Thread32Next(snapshot: Handle, lpte: *mut ThreadEntry32) -> Bool;
        fn OpenThread(desired_access: Dword, inherit_handle: Bool, thread_id: Dword) -> Handle;
        fn ResumeThread(thread: Handle) -> Dword;
        fn GetLastError() -> Dword;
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

    fn resume_process_threads(pid: u32) -> Result<(), String> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap.is_null() || snap == INVALID_HANDLE_VALUE {
                return Err(format!("CreateToolhelp32Snapshot failed: {}", GetLastError()));
            }
            let result = (|| {
                let mut entry = ThreadEntry32 {
                    dw_size: std::mem::size_of::<ThreadEntry32>() as Dword,
                    ..Default::default()
                };
                if Thread32First(snap, &mut entry) == 0 {
                    return Err(format!("Thread32First failed: {}", GetLastError()));
                }
                let mut resumed = 0usize;
                loop {
                    if entry.th32_owner_process_id == pid {
                        let th = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32_thread_id);
                        if th.is_null() {
                            return Err(format!("OpenThread failed: {}", GetLastError()));
                        }
                        let prev = ResumeThread(th);
                        let err = GetLastError();
                        let _ = CloseHandle(th);
                        if prev == u32::MAX {
                            return Err(format!("ResumeThread failed: {err}"));
                        }
                        resumed += 1;
                    }
                    entry.dw_size = std::mem::size_of::<ThreadEntry32>() as Dword;
                    if Thread32Next(snap, &mut entry) == 0 {
                        break;
                    }
                }
                if resumed == 0 {
                    return Err(format!("未找到进程 {pid} 的挂起主线程"));
                }
                Ok(())
            })();
            let _ = CloseHandle(snap);
            result
        }
    }

    pub(super) struct WindowsSuspendedChild {
        child: Option<Child>,
        wait_job: ChildWaitJob,
        pid: u32,
    }

    impl WindowsSuspendedChild {
        pub(super) fn spawn(mut cmd: Command, wait_children: bool) -> Result<Self, String> {
            let wait_job = ChildWaitJob::create(wait_children);
            cmd.creation_flags(CREATE_SUSPENDED);
            let child = cmd.spawn().map_err(|e| e.to_string())?;
            let pid = child.id();
            if wait_children {
                wait_job.assign_pid(pid);
            }
            Ok(Self {
                child: Some(child),
                wait_job,
                pid,
            })
        }

        pub(super) fn pid(&self) -> u32 {
            self.pid
        }

        pub(super) fn resume(mut self) -> Result<(Child, ChildWaitJob), String> {
            if let Err(err) = resume_process_threads(self.pid) {
                self.abort();
                return Err(err);
            }
            let child = self
                .child
                .take()
                .ok_or_else(|| "子进程句柄已消费".to_string())?;
            let wait_job = std::mem::replace(&mut self.wait_job, ChildWaitJob::create(false));
            Ok((child, wait_job))
        }

        pub(super) fn abort(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    impl Drop for WindowsSuspendedChild {
        fn drop(&mut self) {
            self.abort();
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

#[cfg(unix)]
mod unix_proc {
    use super::ChildWaitJob;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::thread::JoinHandle;
    use std::time::Duration;

    pub(super) fn configure_process_group(cmd: &mut Command) {
        unsafe {
            cmd.pre_exec(|| {
                if libc::setpgid(0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    pub(super) fn wait_for_process_group_empty(pgid: libc::pid_t) {
        if pgid <= 0 {
            return;
        }
        loop {
            let rc = unsafe { libc::kill(-pgid, 0) };
            if rc == 0 {
                std::thread::sleep(Duration::from_millis(40));
                continue;
            }
            match io::Error::last_os_error().raw_os_error() {
                Some(libc::EPERM) => std::thread::sleep(Duration::from_millis(40)),
                _ => break,
            }
        }
    }

    fn make_cloexec_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [0 as RawFd; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        for fd in [read_fd.as_raw_fd(), write_fd.as_raw_fd()] {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags < 0 {
                return Err(io::Error::last_os_error());
            }
            if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok((read_fd, write_fd))
    }

    fn read_exact_raw(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
        let mut offset = 0usize;
        while offset < buf.len() {
            let n = unsafe {
                libc::read(fd, buf[offset..].as_mut_ptr().cast(), buf.len() - offset)
            };
            if n == 0 {
                return Ok(offset);
            }
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            offset += n as usize;
        }
        Ok(offset)
    }

    fn write_all_raw(fd: RawFd, buf: &[u8]) -> io::Result<()> {
        let mut offset = 0usize;
        while offset < buf.len() {
            let n = unsafe {
                libc::write(fd, buf[offset..].as_ptr().cast(), buf.len() - offset)
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            offset += n as usize;
        }
        Ok(())
    }

    pub(super) struct UnixSuspendedChild {
        pid: u32,
        go_write: Option<OwnedFd>,
        spawn_thread: Option<JoinHandle<io::Result<Child>>>,
        wait_job: ChildWaitJob,
    }

    impl UnixSuspendedChild {
        pub(super) fn spawn(mut cmd: Command, wait_children: bool) -> Result<Self, String> {
            let (pid_read, pid_write) = make_cloexec_pipe()
                .map_err(|e| format!("无法创建子进程 PID 同步管道: {e}"))?;
            let (go_read, go_write) = make_cloexec_pipe()
                .map_err(|e| format!("无法创建子进程启动屏障管道: {e}"))?;

            let pid_read_raw = pid_read.as_raw_fd();
            let pid_write_raw = pid_write.as_raw_fd();
            let go_read_raw = go_read.as_raw_fd();
            let go_write_raw = go_write.as_raw_fd();
            let wait_job = ChildWaitJob::create(wait_children);

            // SAFETY: Closure only invokes POSIX async-signal-safe syscalls after fork() and
            // before execve(), ensuring zero target instructions run until parent confirms.
            unsafe {
                cmd.pre_exec(move || {
                    libc::close(pid_read_raw);
                    libc::close(go_write_raw);

                    if wait_children && libc::setpgid(0, 0) != 0 {
                        let err = io::Error::last_os_error();
                        libc::close(pid_write_raw);
                        libc::close(go_read_raw);
                        return Err(err);
                    }

                    let pid_bytes = (libc::getpid() as u32).to_ne_bytes();
                    let mut written = 0usize;
                    while written < pid_bytes.len() {
                        let n = libc::write(
                            pid_write_raw,
                            pid_bytes[written..].as_ptr().cast(),
                            pid_bytes.len() - written,
                        );
                        if n < 0 {
                            let err = io::Error::last_os_error();
                            if err.raw_os_error() == Some(libc::EINTR) {
                                continue;
                            }
                            libc::close(pid_write_raw);
                            libc::close(go_read_raw);
                            return Err(err);
                        }
                        written += n as usize;
                    }
                    libc::close(pid_write_raw);

                    let mut signal = [0u8; 1];
                    let mut got_signal = false;
                    loop {
                        let n = libc::read(go_read_raw, signal.as_mut_ptr().cast(), 1);
                        if n == 0 {
                            break;
                        }
                        if n < 0 {
                            let err = io::Error::last_os_error();
                            if err.raw_os_error() == Some(libc::EINTR) {
                                continue;
                            }
                            libc::close(go_read_raw);
                            return Err(err);
                        }
                        got_signal = true;
                        break;
                    }
                    libc::close(go_read_raw);

                    if got_signal && signal[0] == b'G' {
                        Ok(())
                    } else {
                        Err(io::Error::from_raw_os_error(libc::ECANCELED))
                    }
                });
            }

            let spawn_thread = std::thread::Builder::new()
                .name("billow-pre-exec-barrier".to_string())
                .spawn(move || {
                    let _keep_pid_write = pid_write;
                    let _keep_go_read = go_read;
                    let res = cmd.spawn();
                    drop(_keep_pid_write);
                    drop(_keep_go_read);
                    res
                })
                .map_err(|e| format!("无法创建进程同步屏障线程: {e}"))?;

            let mut pid_bytes = [0u8; 4];
            let read_res = read_exact_raw(pid_read.as_raw_fd(), &mut pid_bytes);
            drop(pid_read);

            match read_res {
                Ok(4) => {
                    let pid = u32::from_ne_bytes(pid_bytes);
                    Ok(Self {
                        pid,
                        go_write: Some(go_write),
                        spawn_thread: Some(spawn_thread),
                        wait_job,
                    })
                }
                Ok(_) | Err(_) => {
                    drop(go_write);
                    match spawn_thread.join() {
                        Ok(Err(e)) => Err(e.to_string()),
                        Ok(Ok(mut child)) => {
                            let _ = child.kill();
                            let _ = child.wait();
                            Err("子进程启动同步屏障意外关闭".to_string())
                        }
                        Err(_) => Err("子进程启动同步屏障线程异常退出".to_string()),
                    }
                }
            }
        }

        pub(super) fn pid(&self) -> u32 {
            self.pid
        }

        pub(super) fn resume(mut self) -> Result<(Child, ChildWaitJob), String> {
            if let Some(go_write) = self.go_write.take() {
                let write_res = write_all_raw(go_write.as_raw_fd(), b"G");
                drop(go_write);
                if let Err(e) = write_res {
                    if let Some(handle) = self.spawn_thread.take() {
                        let _ = handle.join();
                    }
                    return Err(format!("无法唤醒挂起的子进程: {e}"));
                }
            }
            let handle = self
                .spawn_thread
                .take()
                .ok_or_else(|| "子进程同步句柄已消费".to_string())?;
            let child = handle
                .join()
                .map_err(|_| "子进程启动线程异常终止".to_string())?
                .map_err(|e| e.to_string())?;
            let wait_job = std::mem::replace(&mut self.wait_job, ChildWaitJob::create(false));
            wait_job.assign_pid(child.id());
            Ok((child, wait_job))
        }

        pub(super) fn abort(&mut self) {
            if let Some(go_write) = self.go_write.take() {
                let _ = write_all_raw(go_write.as_raw_fd(), b"A");
                drop(go_write);
            }
            if let Some(handle) = self.spawn_thread.take() {
                if let Ok(Ok(mut child)) = handle.join() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
    }

    impl Drop for UnixSuspendedChild {
        fn drop(&mut self) {
            self.abort();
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

    #[test]
    fn suspended_child_abort_prevents_any_target_execution() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("should-not-exist.txt");

        #[cfg(target_os = "windows")]
        let mut cmd = {
            let script = tmp.path().join("abort-marker.cmd");
            std::fs::write(
                &script,
                format!("@echo off\r\necho leaked > \"{}\"\r\n", marker.display()),
            )
            .unwrap();
            let mut c = Command::new("cmd");
            c.arg("/C").arg(&script);
            c
        };
        #[cfg(not(target_os = "windows"))]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.args(["-c", &format!("echo leaked > \"{}\"", marker.display())]);
            c
        };
        cmd.stdin(std::process::Stdio::null());

        let pending = SuspendedChild::spawn(cmd, false).unwrap();
        assert!(pending.pid() > 0);
        // Pause briefly while suspended to verify zero premature execution.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!marker.exists(), "suspended child executed before resume");
        pending.abort();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !marker.exists(),
            "aborted suspended child must never execute target instructions"
        );
    }

    #[test]
    fn suspended_child_executes_only_after_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("resumed.txt");

        #[cfg(target_os = "windows")]
        let mut cmd = {
            let script = tmp.path().join("resume-marker.cmd");
            std::fs::write(
                &script,
                format!("@echo off\r\necho ok > \"{}\"\r\n", marker.display()),
            )
            .unwrap();
            let mut c = Command::new("cmd");
            c.arg("/C").arg(&script);
            c
        };
        #[cfg(not(target_os = "windows"))]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.args(["-c", &format!("echo ok > \"{}\"", marker.display())]);
            c
        };
        cmd.stdin(std::process::Stdio::null());

        let pending = SuspendedChild::spawn(cmd, false).unwrap();
        assert!(pending.pid() > 0);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!marker.exists(), "child must remain paused until resume()");

        let (mut child, _job) = pending.resume().unwrap();
        let status = child.wait().unwrap();
        assert!(status.success());
        assert!(marker.is_file(), "child must execute after resume()");
    }

    #[test]
    fn child_wait_job_waits_for_surviving_grandchild() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("grandchild-done.txt");

        #[cfg(target_os = "windows")]
        let (mut cmd, wait_via_suspended) = {
            let grandchild = tmp.path().join("grandchild.cmd");
            std::fs::write(
                &grandchild,
                format!(
                    "@echo off\r\nping -n 2 127.0.0.1 >NUL\r\necho done > \"{}\"\r\n",
                    marker.display()
                ),
            )
            .unwrap();
            let parent = tmp.path().join("parent.cmd");
            std::fs::write(
                &parent,
                format!(
                    "@echo off\r\nstart \"\" /B cmd /C \"{}\" <NUL >NUL 2>&1\r\n",
                    grandchild.display()
                ),
            )
            .unwrap();
            let mut c = Command::new("cmd");
            c.arg("/C").arg(&parent);
            c.stdin(std::process::Stdio::null());
            (c, true)
        };
        #[cfg(not(target_os = "windows"))]
        let (mut cmd, wait_via_suspended) = {
            let mut c = Command::new("sh");
            c.args([
                "-c",
                &format!("(sleep 0.25; echo done > \"{}\") &", marker.display()),
            ]);
            c.stdin(std::process::Stdio::null());
            (c, false)
        };

        if wait_via_suspended {
            let pending = SuspendedChild::spawn(cmd, true).unwrap();
            let (mut child, wait_job) = pending.resume().unwrap();
            let _ = child.wait().unwrap();
            wait_job.wait_until_empty();
        } else {
            let wait_job = ChildWaitJob::create(true);
            wait_job.configure_command(&mut cmd);
            let mut child = cmd.spawn().unwrap();
            wait_job.assign_pid(child.id());
            let _ = child.wait().unwrap();
            wait_job.wait_until_empty();
        }

        assert!(
            marker.is_file(),
            "ChildWaitJob must wait until background grandchild finishes writing marker"
        );
    }
}
