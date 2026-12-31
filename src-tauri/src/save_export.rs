//! Exports go where the user says, through the save window of the system.
//!
//! The commands write the finished file into a private folder first. Its name is what the
//! window suggests, and the folder goes away with every outcome.

use std::path::Path;
use std::sync::{Mutex, TryLockError};

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

/// Lets the user save what `write` puts into the folder it is given.
///
/// Returns where the file went, or `None` when the user closed the window or another one
/// is still open. Phones answer with an address nobody can read, so they get the file
/// name instead.
pub(crate) fn save(
    app: &AppHandle,
    write: impl FnOnce(&Path) -> Result<std::path::PathBuf, String>,
    failed: &str,
) -> Result<Option<String>, String> {
    // One window at a time: phones keep a single pending answer, so a second tap would
    // leave the first export waiting forever.
    static OPEN: Mutex<()> = Mutex::new(());
    let _open = match OPEN.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(guard)) => guard.into_inner(),
        Err(TryLockError::WouldBlock) => return Ok(None),
    };
    let refused = |error: std::io::Error| format!("{failed}：{error}");
    let folder = staging(app).map_err(refused)?;
    let file = write(folder.path())?;
    let name = file.file_name().and_then(|name| name.to_str()).ok_or_else(|| failed.to_string())?;
    deliver(app, &file, name).map_err(refused)
}

/// Before Android 13 the usual temporary folder is one that apps cannot write to.
#[cfg(target_os = "android")]
fn staging(app: &AppHandle) -> std::io::Result<tempfile::TempDir> {
    let cache = app.path().app_cache_dir().map_err(std::io::Error::other)?;
    std::fs::create_dir_all(&cache)?;
    tempfile::tempdir_in(cache)
}

#[cfg(not(target_os = "android"))]
fn staging(_app: &AppHandle) -> std::io::Result<tempfile::TempDir> {
    tempfile::tempdir()
}

/// Leaves no half-written file where there was none before.
#[cfg(desktop)]
fn copy_to(file: &Path, target: &Path) -> std::io::Result<()> {
    // Not `exists`, which is false for a link whose target is gone.
    let existed = target.symlink_metadata().is_ok();
    std::fs::copy(file, target).map(drop).inspect_err(|_| {
        if !existed {
            let _ = std::fs::remove_file(target);
        }
    })
}

#[cfg(desktop)]
fn deliver(app: &AppHandle, file: &Path, name: &str) -> std::io::Result<Option<String>> {
    #[cfg(target_os = "macos")]
    if !sandbox::allows_save_window() {
        return sandbox::keep_in_app_folder(app, file, name).map(Some);
    }
    let mut dialog = app.dialog().file().set_file_name(name);
    if let Some(extension) = Path::new(name).extension().and_then(|value| value.to_str()) {
        dialog = dialog.add_filter(extension.to_uppercase(), &[extension]);
    }
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    let Some(target) = dialog.blocking_save_file() else { return Ok(None) };
    let target = target.into_path().map_err(std::io::Error::other)?;
    copy_to(file, &target)?;
    Ok(Some(target.display().to_string()))
}

/// iOS moves a file out of the app instead of naming a place to write to. The plugin offers
/// the one called `name` in Documents and only creates an empty one when there is none.
#[cfg(target_os = "ios")]
fn deliver(app: &AppHandle, file: &Path, name: &str) -> std::io::Result<Option<String>> {
    let documents = app.path().document_dir().map_err(std::io::Error::other)?;
    std::fs::create_dir_all(&documents)?;
    let offered = documents.join(name);
    // An earlier export the user keeps here steps aside meanwhile.
    let earlier = file.with_extension("earlier");
    let had_earlier = std::fs::rename(&offered, &earlier).is_ok();
    let restore = || {
        let _ = std::fs::remove_file(&offered);
        if had_earlier {
            let _ = std::fs::rename(&earlier, &offered);
        }
    };
    std::fs::copy(file, &offered).inspect_err(|_| restore())?;
    let saved = app.dialog().file().set_file_name(name).blocking_save_file();
    // The system has made its own copy by now, unless the user picked this very file:
    // the Files app shows the Documents folder of Billow too.
    let kept = saved.clone().and_then(|target| target.into_path().ok()).is_some_and(|target| {
        matches!((target.canonicalize(), offered.canonicalize()), (Ok(target), Ok(offered)) if target == offered)
    });
    if !kept {
        restore();
    }
    Ok(saved.map(|_| name.to_string()))
}

#[cfg(target_os = "android")]
fn deliver(app: &AppHandle, file: &Path, name: &str) -> std::io::Result<Option<String>> {
    use tauri_plugin_fs::{FsExt, OpenOptions};

    let mime = match Path::new(name).extension().and_then(|value| value.to_str()) {
        Some("json") => "application/json",
        Some("csv") => "text/csv",
        // Android would add .txt to a name it does not know the type of.
        _ => "application/octet-stream",
    };
    let Some(target) = app.dialog().file().set_file_name(name).add_filter(mime, &[mime]).blocking_save_file() else {
        return Ok(None);
    };
    let mut options = OpenOptions::new();
    options.write(true).truncate(true);
    let mut out = app.fs().open(target, options)?;
    // Not synced: some providers hand out a pipe, which refuses that after a complete write.
    std::io::copy(&mut std::fs::File::open(file)?, &mut out)?;
    Ok(Some(name.to_string()))
}

/// The App Store and TestFlight build runs in the App Sandbox, where the save window needs
/// an entitlement. Without it the file stays in the app's own folder and Finder shows it.
#[cfg(target_os = "macos")]
mod sandbox {
    use std::ffi::c_void;
    use std::path::Path;

    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSString, NSURL};
    use tauri::{AppHandle, Manager};

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecTaskCreateFromSelf(allocator: *const c_void) -> *const c_void;
        fn SecTaskCopyValueForEntitlement(task: *const c_void, name: *const c_void, error: *mut c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
        static kCFBooleanTrue: *const c_void;
    }

    pub(super) fn allows_save_window() -> bool {
        std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_none()
            || entitled("com.apple.security.files.user-selected.read-write")
    }

    fn entitled(name: &str) -> bool {
        let name = NSString::from_str(name);
        // SAFETY: NSString is toll-free bridged to CFString, both results are owned and
        // released once, and a null error pointer is allowed.
        unsafe {
            let task = SecTaskCreateFromSelf(std::ptr::null());
            if task.is_null() {
                return false;
            }
            let value = SecTaskCopyValueForEntitlement(task, (&raw const *name).cast(), std::ptr::null_mut());
            CFRelease(task);
            if value.is_null() {
                return false;
            }
            let granted = value == kCFBooleanTrue;
            CFRelease(value);
            granted
        }
    }

    pub(super) fn keep_in_app_folder(app: &AppHandle, file: &Path, name: &str) -> std::io::Result<String> {
        let folder = app.path().app_data_dir().map_err(std::io::Error::other)?.join("exports");
        std::fs::create_dir_all(&folder)?;
        let target = folder.join(name);
        std::fs::copy(file, &target)?;
        let path = target.display().to_string();
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path));
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
        Ok(path)
    }
}

#[cfg(all(test, desktop))]
mod tests {
    use super::copy_to;

    #[test]
    fn a_failed_copy_removes_only_what_it_created() {
        let folder = tempfile::tempdir().unwrap();
        let (source, target) = (folder.path().join("a.json"), folder.path().join("b.json"));
        assert!(copy_to(&source, &target).is_err());
        assert!(!target.exists());
        std::fs::write(&target, "old").unwrap();
        assert!(copy_to(&source, &target).is_err());
        assert!(target.exists(), "a file that was there stays");
        std::fs::write(&source, "new").unwrap();
        copy_to(&source, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
    }
}
