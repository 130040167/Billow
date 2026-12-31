//! Offline controllers are independent of the live kernel and of each other.
//! A file lock distinguishes an active owner from an interrupted invocation.
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;

// Closing the registry serializes exit with the last possible spawn.
static ACTIVE: Mutex<Option<BTreeSet<PathBuf>>> = Mutex::new(Some(BTreeSet::new()));

// No executable path starts with NUL. Never infer staging from an empty
// file: another owner may still be between create_new and lock.
const STAGING: &[u8] = b"\0staged";

pub struct Record {
    marker: PathBuf,
    file: File,
}

impl Record {
    pub fn create(dir: &Path) -> io::Result<Self> {
        let mut nonce = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut nonce)?;
        let marker = dir.join(format!("probe-{:032x}.pid", u128::from_ne_bytes(nonce)));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&marker)?;
        file.lock()?;
        file.write_all(STAGING)?;
        file.rewind()?; // spawn overwrites the marker before forking.
        Ok(Self { marker, file })
    }

    pub fn config(&self) -> PathBuf {
        self.marker.with_extension("yaml")
    }

    #[cfg(target_os = "linux")]
    pub fn copy_executable(&self, source: &Path) -> io::Result<PathBuf> {
        // Executing a TUN-authorized image can hide /proc/<pid>/exe from its
        // owner. A fresh inode receives bytes only, never security.capability.
        let path = self.marker.with_extension("bin");
        let mut input = File::open(source)?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        io::copy(&mut input, &mut output)?;
        output.set_permissions(fs::Permissions::from_mode(0o700))?;
        Ok(path)
    }

    pub fn spawn(&mut self, command: &mut Command) -> io::Result<Child> {
        let mut registry = ACTIVE.lock().unwrap();
        let active = registry
            .as_mut()
            .ok_or_else(|| io::Error::other("Billow exiting"))?;
        let executable = fs::canonicalize(command.get_program())?;
        self.file.write_all(executable.as_os_str().as_bytes())?;
        self.file.write_all(&[0])?;
        self.file.write_all(self.config().as_os_str().as_bytes())?;
        self.file.write_all(&[0])?;
        let file = self.file.try_clone()?;
        // Record the PID before exec, even if the host dies during spawn. Only
        // async-signal-safe syscalls are permitted in this post-fork closure.
        unsafe {
            command.pre_exec(move || {
                let pid = libc::getpid().to_ne_bytes();
                if libc::write(file.as_raw_fd(), pid.as_ptr().cast(), pid.len())
                    != pid.len() as isize
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        active.insert(self.marker.clone());
        Ok(child)
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        if let Some(active) = ACTIVE.lock().unwrap().as_mut() {
            active.remove(&self.marker);
        }
        cleanup(&self.marker);
    }
}

fn cleanup(marker: &Path) {
    #[cfg(target_os = "linux")]
    remove(&marker.with_extension("bin"));
    remove(&marker.with_extension("yaml"));
    remove(marker);
}

fn remove(path: &Path) {
    if let Err(err) = fs::remove_file(path)
        && err.kind() != io::ErrorKind::NotFound
    {
        eprintln!("Billow probe cleanup {}: {err}", path.display());
    }
}

#[cfg(target_os = "linux")]
fn identity(pid: i32) -> io::Result<(PathBuf, Vec<u8>)> {
    Ok((
        fs::read_link(format!("/proc/{pid}/exe"))?,
        fs::read(format!("/proc/{pid}/cmdline"))?,
    ))
}

#[cfg(target_os = "macos")]
fn identity(pid: i32) -> io::Result<(PathBuf, Vec<u8>)> {
    use std::ffi::OsStr;
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if len <= 0 {
        return Err(io::Error::last_os_error());
    }
    let (_, argv) = launch_arguments(pid)?;
    Ok((PathBuf::from(OsStr::from_bytes(&path[..len as usize])), argv))
}

// Unlike proc_pidpath, the executable path preceding argv in KERN_PROCARGS2
// survives the updater moving or unlinking the previous app bundle.
#[cfg(target_os = "macos")]
fn launch_arguments(pid: i32) -> io::Result<(PathBuf, Vec<u8>)> {
    use std::ffi::OsStr;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let max = unsafe { libc::sysconf(libc::_SC_ARG_MAX) };
    if max <= 0 {
        return Err(io::Error::last_os_error());
    }
    let mut args = vec![0u8; max as usize];
    let mut size = args.len();
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            args.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0 {
        return Err(io::Error::last_os_error());
    }
    args.truncate(size);
    let invalid = || io::Error::other("invalid KERN_PROCARGS2");
    let (count, data) = args.split_first_chunk::<4>().ok_or_else(invalid)?;
    let count = u32::from_ne_bytes(*count) as usize;
    let end = data.iter().position(|&b| b == 0).ok_or_else(invalid)?;
    let start = data[end..]
        .iter()
        .position(|&b| b != 0)
        .ok_or_else(invalid)?
        + end;
    let argv = &data[start..];
    let last = argv
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == 0)
        .nth(count.checked_sub(1).ok_or_else(invalid)?)
        .ok_or_else(invalid)?
        .0;
    Ok((
        PathBuf::from(OsStr::from_bytes(&data[..end])),
        argv[..=last].to_vec(),
    ))
}

/// Authenticate a standalone macOS launch using argument boundaries, not
/// a process name or a listening port. The profile may have been removed
/// after a hot reload, so check its original name without opening the file.
#[cfg(target_os = "macos")]
fn matches_kernel(argv: &[u8], exe: &Path, dir: &Path, home: Option<&Path>) -> bool {
    let args: Vec<_> = argv.split(|&b| b == 0).collect();
    if args.first().copied() != Some(exe.as_os_str().as_bytes()) {
        return false;
    }
    let config = match args.as_slice() {
        [_, path, b"--geosite-dir", base, b""]
        | [_, path, b"--geosite-dir", base, b"--tun", b""]
            if home.is_none_or(|p| p.as_os_str().as_bytes() == *base) => *path,
        [_, b"-d", _, b"-f", path, b""] if home.is_none() => *path,
        _ => return false,
    };
    let path = Path::new(std::ffi::OsStr::from_bytes(config));
    path.parent() == Some(dir)
        && path.file_name().and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("runtime-")?.strip_suffix(".yaml"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

#[cfg(target_os = "macos")]
fn kernel_process(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let len = std::mem::size_of_val(&info) as i32;
    // SAFETY: PROC_PIDTBSDINFO writes one proc_bsdinfo. Treat partial reads
    // as unavailable and only access the result when all bytes were supplied.
    unsafe {
        if libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), len) != len {
            return None;
        }
        let info = info.assume_init();
        (info.pbi_status != libc::SZOMB).then_some(info)
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn stop_recorded_kernel(pid: i32, exe: &Path, dir: &Path, home: Option<&Path>) -> bool {
    if pid <= 1 || pid == std::process::id() as i32 || !exe.is_absolute() {
        return false;
    }
    let Some(process) = kernel_process(pid) else { return false };
    if process.pbi_pgid != pid as u32 || process.pbi_ruid != unsafe { libc::getuid() }
        || (process.pbi_ppid != 1 && (home.is_some() || process.pbi_ppid != std::process::id()))
    {
        return false;
    }
    let same_process = || kernel_process(pid).is_some_and(|current| {
        current.pbi_start_tvsec == process.pbi_start_tvsec
            && current.pbi_start_tvusec == process.pbi_start_tvusec
    });
    let image = exe.canonicalize().unwrap_or_else(|_| exe.to_owned());
    // Let the CLI restore TUN routes and close its sockets before replacing it.
    // Recheck the image, arguments and process birth time before escalating.
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        let launch = if home.is_some() { launch_arguments(pid) } else { identity(pid) };
        let Ok((actual, argv)) = launch else { return false };
        if (actual != image && actual != exe) || !matches_kernel(&argv, exe, dir, home) || !same_process() {
            return false;
        }
        // SAFETY: target only the verified positive PID, never its process group.
        if unsafe { libc::kill(pid, signal) } != 0 {
            return io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        }
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            if !same_process() {
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "macos")]
pub(crate) fn reap_orphaned_rust_kernel(exe: &Path, dir: &Path, home: &Path) {
    // Older versions consumed kernel.pid even if verification failed. Only
    // consider launchd-adopted, same-user copies of this packaged CLI.
    if !exe.ends_with("Contents/Resources/runtime/billow-kernel") {
        return;
    }
    let uid = unsafe { libc::getuid() };
    let Ok(output) = Command::new("/usr/bin/pgrep")
        .args(["-P", "1", "-U", &uid.to_string(), "-x", "billow-kernel"])
        .output() else { return };
    if !output.status.success() {
        return;
    }
    for pid in String::from_utf8_lossy(&output.stdout).lines().filter_map(|s| s.parse().ok()) {
        stop_recorded_kernel(pid, exe, dir, Some(home));
    }
}

fn terminate(marker: &Path) -> io::Result<()> {
    let data = fs::read(marker)?;
    if data == STAGING {
        return Ok(());
    }
    let mut fields = data.splitn(3, |&b| b == 0);
    let invalid = || io::Error::other("unverified probe identity");
    let exe = fields.next().ok_or_else(invalid)?;
    let config = fields.next().ok_or_else(invalid)?;
    let pid = i32::from_ne_bytes(
        fields
            .next()
            .ok_or_else(invalid)?
            .try_into()
            .map_err(|_| invalid())?,
    );
    if pid <= 1
        || pid == std::process::id() as i32
        || config != marker.with_extension("yaml").as_os_str().as_bytes()
    {
        return Err(invalid());
    }
    let group = unsafe { libc::getpgid(pid) };
    if group == -1 {
        let err = io::Error::last_os_error();
        return if err.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(err)
        };
    }
    let (actual, argv) = identity(pid)?;
    let args: Vec<_> = argv.split(|&b| b == 0).collect();
    let matches = match args.as_slice() {
        [_, path, b"--geosite-dir", _, b""] | [_, b"-d", _, b"-f", path, b""] => *path == config,
        _ => false,
    };
    if group != pid || actual.as_os_str().as_bytes() != exe || !matches {
        return Err(invalid());
    }
    if unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn shutdown() {
    let mut registry = ACTIVE.lock().unwrap();
    for marker in registry.take().into_iter().flatten() {
        if let Err(err) = terminate(&marker) {
            eprintln!("Billow probe exit {}: {err}", marker.display());
        }
    }
}

pub fn reap(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let marker = entry?.path();
        let Some(nonce) = marker
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("probe-")?.strip_suffix(".pid"))
        else {
            continue;
        };
        if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let owner = match File::open(&marker) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        match owner.try_lock() {
            Err(fs::TryLockError::WouldBlock) => continue,
            Err(fs::TryLockError::Error(err)) => return Err(err),
            Ok(()) => {}
        }
        match terminate(&marker) {
            Ok(()) => cleanup(&marker),
            Err(err) => eprintln!("Billow probe recovery {}: {err}", marker.display()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_kernel_identity_checks_boundaries_and_exact_profile_directory() {
        let exe = Path::new("/Billow Rust/runtime/billow-kernel");
        let dir = Path::new("/a b/profiles");
        let home = Path::new("/kernel home");
        let valid = b"/Billow Rust/runtime/billow-kernel\0/a b/profiles/runtime-123.yaml\0--geosite-dir\0/kernel home\0--tun\0";
        assert!(matches_kernel(valid, exe, dir, Some(home)));
        let bare = b"/Billow Rust/runtime/billow-kernel\0/a b/profiles/runtime-123.yaml\0";
        assert!(!matches_kernel(bare, exe, dir, None));
        assert!(!matches_kernel(valid, exe, dir, Some(Path::new("/other"))));
        assert!(!matches_kernel(valid, exe, Path::new("/a b"), Some(home)));
        assert!(!matches_kernel(valid, Path::new("/Billow"), dir, Some(home)));
        for bad in ["runtime-1.yaml.bak", "runtime-.yaml", "other/runtime-1.yaml", "runtime-1.yaml --tun"] {
            let argv = format!("{}\0/a b/profiles/{bad}\0--geosite-dir\0/kernel home\0", exe.display());
            assert!(!matches_kernel(argv.as_bytes(), exe, dir, Some(home)));
        }
    }

    #[test]
    fn only_unlocked_staging_records_are_discarded_before_spawn() {
        let dir = std::env::temp_dir().join(format!("billow staging {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let record = Record::create(&dir).unwrap();
        fs::write(record.config(), "staging").unwrap();
        reap(&dir).unwrap();
        assert!(record.config().is_file());
        let marker = record.marker.clone();
        let config = record.config();
        drop(record);
        fs::write(&config, "interrupted").unwrap();
        for bytes in [&b""[..], b"/partial", STAGING] {
            fs::write(&marker, bytes).unwrap();
            reap(&dir).unwrap();
            assert_eq!(marker.exists(), bytes != STAGING);
            assert_eq!(config.exists(), bytes != STAGING);
        }
        fs::remove_dir(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn probe_copies_only_bytes_and_owns_its_executable() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("billow images {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("kernel");
        fs::write(&source, b"test kernel").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o6755)).unwrap();
        let first = Record::create(&dir).unwrap();
        let second = Record::create(&dir).unwrap();
        let a = first.copy_executable(&source).unwrap();
        let b = second.copy_executable(&source).unwrap();
        assert_ne!(
            a.metadata().unwrap().ino(),
            source.metadata().unwrap().ino()
        );
        assert_ne!(a.metadata().unwrap().ino(), b.metadata().unwrap().ino());
        assert_eq!(a.metadata().unwrap().mode() & 0o7777, 0o700);
        assert_eq!(fs::read(&a).unwrap(), b"test kernel");
        drop(first);
        assert!(!a.exists() && b.is_file());
        drop(second);
        assert!(!b.exists() && source.is_file());
        fs::remove_file(source).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn active_lock_wrong_image_nonce_and_group_prevent_reaping() {
        let dir = std::env::temp_dir().join(format!("billow probe {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut record = Record::create(&dir).unwrap();
        let config = record.config();
        fs::write(&config, "read input\n").unwrap();
        #[cfg(target_os = "linux")]
        let program = record.copy_executable(Path::new("/bin/sh")).unwrap();
        // On macOS /bin/sh execs the configured shell, changing the image
        // proc_pidpath reports. Use the actual image for this identity test.
        #[cfg(target_os = "macos")]
        let program = Path::new("/bin/bash");
        let mut child = record
            .spawn(
                Command::new(&program)
                    .arg(&config)
                    .arg("--geosite-dir")
                    .arg(&dir)
                    .stdin(Stdio::piped())
                    .process_group(0),
            )
            .unwrap();
        reap(&dir).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        let data = fs::read(&record.marker).unwrap();
        let other = Record::create(&dir).unwrap();
        fs::write(&other.marker, &data).unwrap();
        assert!(terminate(&other.marker).is_err());
        let mut wrong = data.clone();
        wrong[1] ^= 1;
        fs::write(&record.marker, wrong).unwrap();
        assert!(terminate(&record.marker).is_err());
        fs::write(&record.marker, &data).unwrap();
        let mut unrelated = Command::new(&program)
            .arg(&config)
            .arg("--geosite-dir")
            .arg(&dir)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut wrong_group = data.clone();
        wrong_group[data.len() - 4..].copy_from_slice(&unrelated.id().to_ne_bytes());
        fs::write(&record.marker, wrong_group).unwrap();
        assert!(terminate(&record.marker).is_err());
        assert!(unrelated.try_wait().unwrap().is_none());
        drop(unrelated.stdin.take());
        unrelated.wait().unwrap();
        fs::write(&record.marker, data).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        terminate(&record.marker).unwrap();
        assert!(!child.wait().unwrap().success());
        drop((record, other));
        fs::remove_dir(dir).unwrap();
    }
}
