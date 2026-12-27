//! Running desktop process enumeration for per-app / per-process split routing (R6).
//!
//! Enumerates running user processes on Windows (Toolhelp32), Linux (`/proc`),
//! and macOS (`libproc` via `libc`), deduplicating by executable name and marking
//! Billow itself and managed kernel binaries as protected so split-routing rules
//! never trap control traffic in a proxy loop.
//!
//! In macOS Packet Tunnel (App Sandbox) or on mobile platforms, process
//! enumeration is unavailable and returns `supported = false` with an explicit
//! reason (`"sandbox"` or `"platform"`).

#![allow(dead_code)]

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Known executable stems (lowercase, without `.exe`) belonging to Billow itself
/// or its managed proxy kernels, protected against split-routing loops.
const BUILTIN_PROTECTED_STEMS: &[&str] = &[
    "billow",
    "billow-kernel",
    "billow-rust",
    "billow-service",
    "billow-helper",
    "mihomo",
    "clash",
    "clash-meta",
    "clash.meta",
];

/// One deduplicated running process shown in the desktop split-routing picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopProcessEntry {
    /// Executable/process basename (e.g. `firefox`, `Google Chrome`, `chrome.exe`).
    pub name: String,
    /// Full executable path when readable by the current user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// True when this process belongs to Billow or a managed kernel binary.
    #[serde(default)]
    pub protected: bool,
}

/// Result of enumerating running desktop processes for split-routing UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopProcessList {
    /// Whether process-based split routing and enumeration are supported here.
    pub supported: bool,
    /// Machine-readable reason when `supported == false` (`"sandbox"` or `"platform"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Deduplicated, sorted list of running processes.
    pub processes: Vec<DesktopProcessEntry>,
}

/// One installed desktop application discovered for split-routing selection (R8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopInstalledApp {
    /// Human-readable application name (e.g. `Google Chrome`, `Firefox`).
    pub name: String,
    /// Primary executable/process basename for `PROCESS-NAME` matching.
    pub process_name: String,
    /// Full executable or bundle path when discoverable, for `PROCESS-PATH` matching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Optional platform identifier (macOS bundle ID or Linux desktop ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// Optional lightweight icon data URI when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// True when this app belongs to Billow itself or a managed kernel binary.
    #[serde(default)]
    pub protected: bool,
}

/// Result of scanning installed desktop applications (cached asynchronously, R8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopInstalledAppList {
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub cached: bool,
    pub apps: Vec<DesktopInstalledApp>,
}

const INSTALLED_APPS_CACHE_TTL: Duration = Duration::from_secs(300);

fn installed_apps_cache() -> &'static Mutex<Option<(Instant, Vec<DesktopInstalledApp>)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, Vec<DesktopInstalledApp>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

#[cfg(test)]
pub fn clear_installed_apps_cache() {
    if let Ok(mut guard) = installed_apps_cache().lock() {
        *guard = None;
    }
}

fn normalize_stem(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let base = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

fn normalize_path_key(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn current_exe_path() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// Returns deduplicated executable names (e.g. `Billow`, `billow-kernel`, `mihomo`,
/// plus current exe and any configured kernel binary filenames) that must always
/// be protected from split-routing deadlocks.
pub fn protected_process_names(extra_kernel_paths: &[&Path]) -> Vec<String> {
    let mut seen = HashSet::<String>::new();
    let mut names = Vec::<String>::new();

    let mut push_name = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            names.push(trimmed.to_string());
        }
    };

    if let Some(exe) = current_exe_path() {
        if let Some(file_name) = exe.file_name().and_then(|n| n.to_str()) {
            push_name(file_name);
        }
    }

    for path in extra_kernel_paths {
        if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
            push_name(file_name);
        }
    }

    for stem in BUILTIN_PROTECTED_STEMS {
        push_name(stem);
        #[cfg(target_os = "windows")]
        push_name(&format!("{stem}.exe"));
    }

    names
}

/// Returns `true` when `name` or `path` refers to Billow itself or a managed
/// kernel binary and therefore must not be blocked or looped by split routing.
pub fn is_protected_process(
    name: &str,
    path: Option<&str>,
    extra_kernel_paths: &[&Path],
) -> bool {
    let mut protected_stems: HashSet<String> = BUILTIN_PROTECTED_STEMS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let mut protected_paths = HashSet::<String>::new();

    if let Some(exe) = current_exe_path() {
        if let Some(s) = exe.to_str() {
            protected_paths.insert(normalize_path_key(s));
        }
        if let Some(file_name) = exe.file_name().and_then(|n| n.to_str()) {
            let stem = normalize_stem(file_name);
            if !stem.is_empty() {
                protected_stems.insert(stem);
            }
        }
    }

    for extra in extra_kernel_paths {
        if let Some(s) = extra.to_str() {
            if !s.trim().is_empty() {
                protected_paths.insert(normalize_path_key(s));
            }
        }
        if let Some(file_name) = extra.file_name().and_then(|n| n.to_str()) {
            let stem = normalize_stem(file_name);
            if !stem.is_empty() {
                protected_stems.insert(stem);
            }
        }
    }

    let name_stem = normalize_stem(name);
    if !name_stem.is_empty() && protected_stems.contains(&name_stem) {
        return true;
    }

    if let Some(raw_path) = path {
        let trimmed = raw_path.trim();
        if !trimmed.is_empty() {
            if protected_paths.contains(&normalize_path_key(trimmed)) {
                return true;
            }
            let path_stem = normalize_stem(trimmed);
            if !path_stem.is_empty() && protected_stems.contains(&path_stem) {
                return true;
            }
        }
    }

    false
}

/// Normalizes, filters, marks protected entries, deduplicates by case-insensitive
/// process name, and sorts raw `(name, optional_path)` records.
pub fn normalize_and_dedup_processes(
    raw: Vec<(String, Option<String>)>,
    extra_kernel_paths: &[&Path],
) -> Vec<DesktopProcessEntry> {
    let mut by_key: BTreeMap<String, DesktopProcessEntry> = BTreeMap::new();

    for (raw_name, raw_path) in raw {
        let cleaned_path = raw_path
            .map(|p| {
                let trimmed = p.trim();
                trimmed
                    .strip_suffix(" (deleted)")
                    .unwrap_or(trimmed)
                    .trim()
                    .to_string()
            })
            .filter(|p| !p.is_empty());

        let name = {
            let trimmed = raw_name.trim();
            if !trimmed.is_empty() {
                trimmed.to_string()
            } else if let Some(ref path) = cleaned_path {
                Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string()
            } else {
                String::new()
            }
        };

        if name.is_empty() {
            continue;
        }
        // Skip kernel threads (Linux `[kworker/...]`) and Windows pseudo-processes.
        if (name.starts_with('[') && name.ends_with(']'))
            || name.eq_ignore_ascii_case("system")
            || name.eq_ignore_ascii_case("system idle process")
        {
            continue;
        }

        let key = name.to_ascii_lowercase();
        let protected = is_protected_process(&name, cleaned_path.as_deref(), extra_kernel_paths);

        match by_key.get_mut(&key) {
            Some(existing) => {
                existing.protected |= protected;
                match (&existing.path, cleaned_path) {
                    (None, Some(path)) => existing.path = Some(path),
                    (Some(current), Some(candidate)) if candidate.len() < current.len() => {
                        existing.path = Some(candidate);
                    }
                    _ => {}
                }
            }
            None => {
                by_key.insert(
                    key,
                    DesktopProcessEntry {
                        name,
                        path: cleaned_path,
                        protected,
                    },
                );
            }
        }
    }

    by_key.into_values().collect()
}

/// Normalizes, marks protected entries, deduplicates by case-insensitive
/// `(process_name, name)` key, and sorts installed desktop apps.
pub fn normalize_and_dedup_installed_apps(
    raw: Vec<DesktopInstalledApp>,
    extra_kernel_paths: &[&Path],
) -> Vec<DesktopInstalledApp> {
    let mut by_key: BTreeMap<String, DesktopInstalledApp> = BTreeMap::new();
    for mut app in raw {
        app.name = app.name.trim().to_string();
        app.process_name = app.process_name.trim().to_string();
        app.path = app
            .path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        app.app_id = app
            .app_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        if app.process_name.is_empty() {
            if let Some(ref path) = app.path {
                app.process_name = Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
            }
        }
        if app.name.is_empty() {
            app.name = app.process_name.clone();
        }
        if app.name.is_empty() || app.process_name.is_empty() {
            continue;
        }
        app.protected = is_protected_process(
            &app.process_name,
            app.path.as_deref(),
            extra_kernel_paths,
        ) || is_protected_process(&app.name, app.path.as_deref(), extra_kernel_paths);

        let key = format!(
            "{}::{}",
            app.name.to_ascii_lowercase(),
            app.process_name.to_ascii_lowercase()
        );
        match by_key.get_mut(&key) {
            Some(existing) => {
                existing.protected |= app.protected;
                if existing.path.is_none() && app.path.is_some() {
                    existing.path = app.path;
                }
                if existing.app_id.is_none() && app.app_id.is_some() {
                    existing.app_id = app.app_id;
                }
                if existing.icon.is_none() && app.icon.is_some() {
                    existing.icon = app.icon;
                }
            }
            None => {
                by_key.insert(key, app);
            }
        }
    }
    by_key.into_values().collect()
}

fn extract_plist_string(xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let start = xml.find(&needle)? + needle.len();
    let rest = &xml[start..];
    let s_open = rest.find("<string>")?;
    // Ensure we don't skip into another <key> if the value isn't a <string>.
    if let Some(next_key) = rest.find("<key>") {
        if next_key < s_open {
            return None;
        }
    }
    let after_open = &rest[s_open + "<string>".len()..];
    let s_close = after_open.find("</string>")?;
    let val = after_open[..s_close]
        .trim()
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'");
    (!val.is_empty()).then_some(val)
}

/// Scans macOS `.app` bundles in the given directories (depth <= 2).
/// Permission errors on unreadable directories/files are silently degraded.
pub fn parse_macos_app_bundles(
    dirs: &[PathBuf],
    extra_kernel_paths: &[&Path],
) -> Vec<DesktopInstalledApp> {
    let mut apps = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = dirs.iter().cloned().map(|d| (d, 0)).collect();

    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_app = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("app"));
            if is_app {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if stem.is_empty() {
                    continue;
                }
                let plist_path = path.join("Contents").join("Info.plist");
                let plist_xml = std::fs::read_to_string(&plist_path).ok();
                let display_name = plist_xml
                    .as_deref()
                    .and_then(|xml| {
                        extract_plist_string(xml, "CFBundleDisplayName")
                            .or_else(|| extract_plist_string(xml, "CFBundleName"))
                    })
                    .unwrap_or_else(|| stem.clone());
                let app_id = plist_xml
                    .as_deref()
                    .and_then(|xml| extract_plist_string(xml, "CFBundleIdentifier"));
                let mut executable = plist_xml
                    .as_deref()
                    .and_then(|xml| extract_plist_string(xml, "CFBundleExecutable"));

                let macos_dir = path.join("Contents").join("MacOS");
                if executable.is_none() {
                    if let Ok(bins) = std::fs::read_dir(&macos_dir) {
                        let names: Vec<String> = bins
                            .flatten()
                            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                            .filter_map(|e| e.file_name().to_str().map(str::to_string))
                            .filter(|n| !n.starts_with('.'))
                            .collect();
                        executable = names
                            .iter()
                            .find(|n| n.eq_ignore_ascii_case(&stem))
                            .cloned()
                            .or_else(|| names.into_iter().next());
                    }
                }

                let process_name = executable.unwrap_or_else(|| stem.clone());
                let candidate_bin = macos_dir.join(&process_name);
                let resolved_path = if candidate_bin.is_file() {
                    candidate_bin.to_string_lossy().into_owned()
                } else {
                    path.to_string_lossy().into_owned()
                };
                apps.push(DesktopInstalledApp {
                    name: display_name,
                    process_name,
                    path: Some(resolved_path),
                    app_id,
                    icon: None,
                    protected: false,
                });
            } else if depth < 1 && entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push((path, depth + 1));
            }
        }
    }

    normalize_and_dedup_installed_apps(apps, extra_kernel_paths)
}

fn parse_exec_command(raw: &str) -> Option<(String, Option<String>)> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;

    for ch in raw.trim().chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    // Skip leading `env` and `KEY=VALUE` assignments.
    let mut iter = tokens.into_iter().peekable();
    if iter.peek().is_some_and(|t| t == "env" || t.ends_with("/env")) {
        iter.next();
    }
    while iter
        .peek()
        .is_some_and(|t| t.contains('=') && !t.starts_with('/') && !t.starts_with('.'))
    {
        iter.next();
    }
    let bin = iter.next()?;
    let bin = bin.trim();
    if bin.is_empty() || bin.starts_with('%') {
        return None;
    }
    let process_name = Path::new(bin)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin)
        .trim()
        .to_string();
    if process_name.is_empty() {
        return None;
    }
    let full_path = if bin.contains('/') || bin.contains('\\') {
        Some(bin.to_string())
    } else {
        None
    };
    Some((process_name, full_path))
}

/// Scans Linux `.desktop` files in the given directories.
/// Permission errors and malformed desktop entries are safely ignored.
pub fn parse_linux_desktop_dirs(
    dirs: &[PathBuf],
    extra_kernel_paths: &[&Path],
) -> Vec<DesktopInstalledApp> {
    let mut apps = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut in_entry = false;
            let mut entry_type = String::new();
            let mut name = String::new();
            let mut exec_raw = String::new();
            let mut no_display = false;
            let mut hidden = false;

            for raw_line in text.lines() {
                let line = raw_line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if line.starts_with('[') && line.ends_with(']') {
                    in_entry = line == "[Desktop Entry]";
                    continue;
                }
                if !in_entry {
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                let k = k.trim();
                let v = v.trim();
                match k {
                    "Type" => entry_type = v.to_string(),
                    "Name" if name.is_empty() => name = v.to_string(),
                    "Exec" if exec_raw.is_empty() => exec_raw = v.to_string(),
                    "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
                    "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
                    _ => {}
                }
            }

            if no_display || hidden || (!entry_type.is_empty() && entry_type != "Application") {
                continue;
            }
            let Some((process_name, full_path)) = parse_exec_command(&exec_raw) else {
                continue;
            };
            let app_id = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string);
            apps.push(DesktopInstalledApp {
                name: if name.is_empty() { process_name.clone() } else { name },
                process_name,
                path: full_path,
                app_id,
                icon: None,
                protected: false,
            });
        }
    }
    normalize_and_dedup_installed_apps(apps, extra_kernel_paths)
}

/// Scans Windows application installation directories (depth <= 2) for top-level
/// `.exe` binaries, skipping common uninstaller/updater helpers.
pub fn parse_windows_app_dirs(
    dirs: &[PathBuf],
    extra_kernel_paths: &[&Path],
) -> Vec<DesktopInstalledApp> {
    let mut apps = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = dirs.iter().cloned().map(|d| (d, 0)).collect();

    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < 2 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let is_exe = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            if !is_exe {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(file_name)
                .trim();
            let lower = stem.to_ascii_lowercase();
            if lower.contains("unins")
                || lower.contains("uninstall")
                || lower.contains("crashpad")
                || lower.contains("updater")
                || lower.starts_with("setup")
            {
                continue;
            }
            apps.push(DesktopInstalledApp {
                name: stem.to_string(),
                process_name: file_name.to_string(),
                path: Some(path.to_string_lossy().into_owned()),
                app_id: None,
                icon: None,
                protected: false,
            });
        }
    }
    normalize_and_dedup_installed_apps(apps, extra_kernel_paths)
}

fn scan_host_installed_apps(extra_kernel_paths: &[&Path]) -> Vec<DesktopInstalledApp> {
    #[cfg(target_os = "macos")]
    {
        let mut dirs = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Applications"));
        }
        return parse_macos_app_bundles(&dirs, extra_kernel_paths);
    }

    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    {
        let mut dirs = vec![
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/usr/local/share/applications"),
            PathBuf::from("/var/lib/flatpak/exports/share/applications"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            dirs.push(h.join(".local/share/applications"));
            dirs.push(h.join(".local/share/flatpak/exports/share/applications"));
        }
        return parse_linux_desktop_dirs(&dirs, extra_kernel_paths);
    }

    #[cfg(target_os = "windows")]
    {
        let mut dirs = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(val) = std::env::var_os(env_key) {
                dirs.push(PathBuf::from(val));
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Programs"));
        }
        return parse_windows_app_dirs(&dirs, extra_kernel_paths);
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_os = "android"))
    )))]
    {
        let _ = extra_kernel_paths;
        Vec::new()
    }
}

/// Scans installed desktop applications with in-memory TTL caching and
/// graceful permission degradation (R8). Never blocks or affects running
/// process enumeration.
pub fn list_desktop_installed_apps(
    packet_tunnel: bool,
    force_refresh: bool,
    extra_kernel_paths: &[&Path],
) -> DesktopInstalledAppList {
    if packet_tunnel {
        return DesktopInstalledAppList {
            supported: false,
            reason: Some("sandbox".to_string()),
            cached: false,
            apps: Vec::new(),
        };
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (force_refresh, extra_kernel_paths);
        return DesktopInstalledAppList {
            supported: false,
            reason: Some("platform".to_string()),
            cached: false,
            apps: Vec::new(),
        };
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_os = "android"))
    ))]
    {
        if !force_refresh {
            if let Ok(guard) = installed_apps_cache().lock() {
                if let Some((ts, ref apps)) = *guard {
                    if ts.elapsed() < INSTALLED_APPS_CACHE_TTL {
                        return DesktopInstalledAppList {
                            supported: true,
                            reason: None,
                            cached: true,
                            apps: apps.clone(),
                        };
                    }
                }
            }
        }
        let scanned = scan_host_installed_apps(extra_kernel_paths);
        if let Ok(mut guard) = installed_apps_cache().lock() {
            *guard = Some((Instant::now(), scanned.clone()));
        }
        DesktopInstalledAppList {
            supported: true,
            reason: None,
            cached: false,
            apps: scanned,
        }
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    )))]
    {
        let _ = (force_refresh, extra_kernel_paths);
        DesktopInstalledAppList {
            supported: false,
            reason: Some("platform".to_string()),
            cached: false,
            apps: Vec::new(),
        }
    }
}

/// Enumerates running desktop processes for split routing.
///
/// When `packet_tunnel` is `true` (macOS Packet Tunnel App Sandbox) or on mobile
/// platforms, returns `supported = false` with an explicit reason instead of
/// returning a misleading empty list.
pub fn list_desktop_processes(
    packet_tunnel: bool,
    extra_kernel_paths: &[&Path],
) -> DesktopProcessList {
    if packet_tunnel {
        return DesktopProcessList {
            supported: false,
            reason: Some("sandbox".to_string()),
            processes: Vec::new(),
        };
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = extra_kernel_paths;
        return DesktopProcessList {
            supported: false,
            reason: Some("platform".to_string()),
            processes: Vec::new(),
        };
    }

    #[cfg(target_os = "macos")]
    {
        match macos::enumerate_processes() {
            Some(raw) => DesktopProcessList {
                supported: true,
                reason: None,
                processes: normalize_and_dedup_processes(raw, extra_kernel_paths),
            },
            None => DesktopProcessList {
                supported: false,
                reason: Some("sandbox".to_string()),
                processes: Vec::new(),
            },
        }
    }

    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    {
        let raw = read_linux_proc_dir(Path::new("/proc"));
        DesktopProcessList {
            supported: true,
            reason: None,
            processes: normalize_and_dedup_processes(raw, extra_kernel_paths),
        }
    }

    #[cfg(target_os = "windows")]
    {
        let raw = windows::enumerate_processes();
        DesktopProcessList {
            supported: true,
            reason: None,
            processes: normalize_and_dedup_processes(raw, extra_kernel_paths),
        }
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    )))]
    {
        let _ = extra_kernel_paths;
        DesktopProcessList {
            supported: false,
            reason: Some("platform".to_string()),
            processes: Vec::new(),
        }
    }
}

/// Parses a Linux-style `/proc` directory (`<root>/<pid>/{exe,comm,cmdline}`)
/// into raw `(process_name, optional_exe_path)` tuples.
///
/// Kept platform-independent so unit tests can verify Linux `/proc` parsing on
/// every host OS using temporary fixtures.
pub fn read_linux_proc_dir(proc_root: &Path) -> Vec<(String, Option<String>)> {
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(pid_str) = file_name.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) || pid_str.is_empty() {
            continue;
        }
        let pid_dir = entry.path();
        let exe_path = std::fs::read_link(pid_dir.join("exe"))
            .ok()
            .and_then(|p| p.to_str().map(str::to_string))
            .map(|s| {
                s.strip_suffix(" (deleted)")
                    .unwrap_or(&s)
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty());

        let comm = std::fs::read_to_string(pid_dir.join("comm"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        // Skip kernel threads that have neither a readable `exe` nor a non-empty `cmdline`.
        if exe_path.is_none() {
            let cmdline_empty = std::fs::read(pid_dir.join("cmdline"))
                .map(|bytes| bytes.iter().all(|&b| b == 0))
                .unwrap_or(false);
            if cmdline_empty {
                continue;
            }
        }

        let name = exe_path
            .as_deref()
            .and_then(|p| Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .or(comm);

        if let Some(name) = name {
            rows.push((name, exe_path));
        }
    }
    rows
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const MAX_PIDS: usize = 65_536;

    /// Returns `None` if `proc_listallpids` fails (for instance inside an App Sandbox).
    pub(super) fn enumerate_processes() -> Option<Vec<(String, Option<String>)>> {
        let estimated = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if estimated <= 0 {
            return None;
        }
        let cap = ((estimated as usize).saturating_add(64)).min(MAX_PIDS);
        let mut pids = vec![0 as libc::pid_t; cap];
        let byte_len = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), byte_len) };
        if count <= 0 {
            return None;
        }
        let actual = (count as usize).min(pids.len());
        let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let mut rows = Vec::with_capacity(actual);

        for &pid in &pids[..actual] {
            if pid <= 0 {
                continue;
            }
            let len = unsafe {
                libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32)
            };
            if len <= 0 {
                continue;
            }
            let bytes = match CStr::from_bytes_until_nul(&buf) {
                Ok(cstr) => cstr.to_bytes(),
                Err(_) => &buf[..(len as usize).min(buf.len())],
            };
            if bytes.is_empty() {
                continue;
            }
            let path = Path::new(OsStr::from_bytes(bytes));
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let full_path = path.to_string_lossy().into_owned();
            rows.push((name, Some(full_path)));
        }

        Some(rows)
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    type Handle = *mut c_void;

    const TH32CS_SNAPPROCESS: u32 = 0x2;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const MAX_PATH_CHARS: usize = 32_768;

    #[repr(C)]
    struct ProcessEntry {
        size: u32,
        usage: u32,
        process_id: u32,
        default_heap_id: usize,
        module_id: u32,
        threads: u32,
        parent_process_id: u32,
        priority_class_base: i32,
        flags: u32,
        exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
        fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    fn query_image_path(pid: u32) -> Option<String> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut buffer = vec![0u16; MAX_PATH_CHARS];
            let mut size = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size);
            CloseHandle(process);
            (ok != 0).then(|| {
                PathBuf::from(std::ffi::OsString::from_wide(&buffer[..size as usize]))
                    .to_string_lossy()
                    .into_owned()
            })
        }
    }

    pub(super) fn enumerate_processes() -> Vec<(String, Option<String>)> {
        let mut rows = Vec::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot.is_null() || snapshot as isize == -1 {
                return rows;
            }
            let mut entry: ProcessEntry = std::mem::zeroed();
            entry.size = std::mem::size_of::<ProcessEntry>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more {
                if entry.process_id > 4 {
                    let len = entry
                        .exe_file
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.exe_file.len());
                    let name = String::from_utf16_lossy(&entry.exe_file[..len]);
                    let path = query_image_path(entry.process_id);
                    rows.push((name, path));
                }
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_tunnel_sandbox_reports_unsupported_instead_of_empty_supported_list() {
        let result = list_desktop_processes(true, &[]);
        assert!(!result.supported);
        assert_eq!(result.reason.as_deref(), Some("sandbox"));
        assert!(result.processes.is_empty());
    }

    #[test]
    fn deduplicates_sorts_filters_kernel_threads_and_marks_protected_processes() {
        let custom_kernel = Path::new("/opt/billow/runtime/custom-core");
        let raw = vec![
            (
                "Chrome".to_string(),
                Some("/Applications/Google Chrome.app/Contents/MacOS/Chrome".to_string()),
            ),
            ("chrome".to_string(), None),
            ("firefox".to_string(), Some("/usr/bin/firefox (deleted)".to_string())),
            ("mihomo".to_string(), Some("/usr/local/bin/mihomo".to_string())),
            (
                "billow-kernel.exe".to_string(),
                Some(r"C:\Billow\billow-kernel.exe".to_string()),
            ),
            ("custom-core".to_string(), Some("/opt/billow/runtime/custom-core".to_string())),
            ("[kworker/0:1]".to_string(), None),
            ("System".to_string(), None),
            ("   ".to_string(), None),
        ];

        let list = normalize_and_dedup_processes(raw, &[custom_kernel]);
        let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["billow-kernel.exe", "Chrome", "custom-core", "firefox", "mihomo"]
        );

        let chrome = list.iter().find(|e| e.name == "Chrome").unwrap();
        assert!(!chrome.protected);
        assert!(chrome.path.as_deref().is_some_and(|p| p.contains("Google Chrome")));

        let firefox = list.iter().find(|e| e.name == "firefox").unwrap();
        assert_eq!(firefox.path.as_deref(), Some("/usr/bin/firefox"));
        assert!(!firefox.protected);

        for protected_name in ["billow-kernel.exe", "custom-core", "mihomo"] {
            let entry = list.iter().find(|e| e.name == protected_name).unwrap();
            assert!(entry.protected, "{protected_name} must be marked protected");
        }
    }

    #[test]
    fn protected_process_detection_covers_self_builtin_and_custom_kernel_paths() {
        let kernel = Path::new("/data/kernels/my-proxy-engine.exe");
        assert!(is_protected_process("Billow", None, &[kernel]));
        assert!(is_protected_process("billow.exe", None, &[kernel]));
        assert!(is_protected_process("mihomo", None, &[kernel]));
        assert!(is_protected_process("billow-kernel", None, &[kernel]));
        assert!(is_protected_process("my-proxy-engine", None, &[kernel]));
        assert!(is_protected_process(
            "unrelated",
            Some("/data/kernels/my-proxy-engine.exe"),
            &[kernel]
        ));
        assert!(!is_protected_process("curl", Some("/usr/bin/curl"), &[kernel]));

        let names = protected_process_names(&[kernel]);
        assert!(names.iter().any(|n| n.eq_ignore_ascii_case("billow")));
        assert!(names.iter().any(|n| n.eq_ignore_ascii_case("mihomo")));
        assert!(names.iter().any(|n| n.eq_ignore_ascii_case("my-proxy-engine.exe")));
    }

    #[test]
    fn linux_proc_dir_parser_reads_comm_cmdline_and_skips_kernel_threads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // User process with comm + non-empty cmdline (simulating unreadable exe symlink).
        let p100 = root.join("100");
        std::fs::create_dir(&p100).unwrap();
        std::fs::write(p100.join("comm"), "firefox\n").unwrap();
        std::fs::write(p100.join("cmdline"), b"/usr/bin/firefox\0--new-window\0").unwrap();

        // Kernel thread: no exe and empty cmdline -> skipped.
        let p2 = root.join("2");
        std::fs::create_dir(&p2).unwrap();
        std::fs::write(p2.join("comm"), "kthreadd\n").unwrap();
        std::fs::write(p2.join("cmdline"), b"").unwrap();

        // Non-PID directory -> ignored.
        std::fs::create_dir(root.join("self")).unwrap();
        std::fs::write(root.join("cpuinfo"), "processor: 0\n").unwrap();

        // User process with exe symlink (Unix only).
        #[cfg(unix)]
        {
            let p200 = root.join("200");
            std::fs::create_dir(&p200).unwrap();
            let fake_bin = root.join("curl");
            std::fs::write(&fake_bin, b"bin").unwrap();
            std::os::unix::fs::symlink(&fake_bin, p200.join("exe")).unwrap();
            std::fs::write(p200.join("comm"), "curl-short\n").unwrap();
        }

        let rows = read_linux_proc_dir(root);
        let deduped = normalize_and_dedup_processes(rows, &[]);
        assert!(deduped.iter().any(|e| e.name == "firefox"));
        assert!(!deduped.iter().any(|e| e.name == "kthreadd"));
        #[cfg(unix)]
        {
            let curl = deduped.iter().find(|e| e.name == "curl").expect("exe symlink parsed");
            assert!(curl.path.as_deref().is_some_and(|p| p.ends_with("curl")));
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_os = "android"))))]
    #[test]
    fn desktop_host_enumerates_live_processes_including_current_test_binary() {
        let list = list_desktop_processes(false, &[]);
        assert!(list.supported, "desktop host outside sandbox should support process listing");
        assert!(list.reason.is_none());
        assert!(!list.processes.is_empty());

        let current_name = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap();
        let own = list
            .processes
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&current_name))
            .expect("current test executable must appear in running process list");
        assert!(own.protected, "current executable must be marked protected");
    }

    #[test]
    fn installed_apps_sandbox_reports_unsupported_and_missing_dirs_degrade_to_empty() {
        let sandbox = list_desktop_installed_apps(true, false, &[]);
        assert!(!sandbox.supported);
        assert_eq!(sandbox.reason.as_deref(), Some("sandbox"));
        assert!(sandbox.apps.is_empty());

        let missing = PathBuf::from("/nonexistent/billow/apps/dir");
        assert!(parse_macos_app_bundles(&[missing.clone()], &[]).is_empty());
        assert!(parse_linux_desktop_dirs(&[missing.clone()], &[]).is_empty());
        assert!(parse_windows_app_dirs(&[missing], &[]).is_empty());
    }

    #[test]
    fn parses_macos_app_bundles_linux_desktop_entries_and_windows_app_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // macOS .app bundle fixture
        let mac_dir = root.join("mac_apps");
        let chrome_app = mac_dir.join("Google Chrome.app").join("Contents");
        std::fs::create_dir_all(chrome_app.join("MacOS")).unwrap();
        std::fs::write(chrome_app.join("MacOS").join("Google Chrome"), b"bin").unwrap();
        std::fs::write(
            chrome_app.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key><string>Google Chrome</string>
  <key>CFBundleExecutable</key><string>Google Chrome</string>
  <key>CFBundleIdentifier</key><string>com.google.Chrome</string>
</dict></plist>"#,
        )
        .unwrap();
        let billow_app = mac_dir.join("Billow.app").join("Contents");
        std::fs::create_dir_all(billow_app.join("MacOS")).unwrap();
        std::fs::write(billow_app.join("MacOS").join("Billow"), b"bin").unwrap();

        let mac_apps = parse_macos_app_bundles(&[mac_dir], &[]);
        assert_eq!(mac_apps.len(), 2);
        let chrome = mac_apps.iter().find(|a| a.name == "Google Chrome").unwrap();
        assert_eq!(chrome.process_name, "Google Chrome");
        assert_eq!(chrome.app_id.as_deref(), Some("com.google.Chrome"));
        assert!(!chrome.protected);
        let billow = mac_apps.iter().find(|a| a.name == "Billow").unwrap();
        assert!(billow.protected);

        // Linux .desktop fixture
        let linux_dir = root.join("linux_apps");
        std::fs::create_dir_all(&linux_dir).unwrap();
        std::fs::write(
            linux_dir.join("firefox.desktop"),
            "[Desktop Entry]\nType=Application\nName=Firefox\nExec=env MOZ_ENABLE_WAYLAND=1 /usr/bin/firefox %u\n",
        )
        .unwrap();
        std::fs::write(
            linux_dir.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=/usr/bin/hidden\nNoDisplay=true\n",
        )
        .unwrap();
        let linux_apps = parse_linux_desktop_dirs(&[linux_dir], &[]);
        assert_eq!(linux_apps.len(), 1);
        assert_eq!(linux_apps[0].name, "Firefox");
        assert_eq!(linux_apps[0].process_name, "firefox");
        assert_eq!(linux_apps[0].path.as_deref(), Some("/usr/bin/firefox"));
        assert_eq!(linux_apps[0].app_id.as_deref(), Some("firefox.desktop"));

        // Windows directory fixture
        let win_dir = root.join("win_apps");
        std::fs::create_dir_all(win_dir.join("Telegram")).unwrap();
        std::fs::write(win_dir.join("Telegram").join("Telegram.exe"), b"mz").unwrap();
        std::fs::write(win_dir.join("Telegram").join("unins000.exe"), b"mz").unwrap();
        let win_apps = parse_windows_app_dirs(&[win_dir], &[]);
        assert_eq!(win_apps.len(), 1);
        assert_eq!(win_apps[0].name, "Telegram");
        assert_eq!(win_apps[0].process_name, "Telegram.exe");
    }

    #[cfg(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_os = "android"))))]
    #[test]
    fn installed_apps_scan_populates_cache_and_supports_force_refresh() {
        clear_installed_apps_cache();
        let first = list_desktop_installed_apps(false, false, &[]);
        assert!(first.supported);
        assert!(!first.cached);

        let second = list_desktop_installed_apps(false, false, &[]);
        assert!(second.supported);
        assert!(second.cached);
        assert_eq!(first.apps, second.apps);

        let refreshed = list_desktop_installed_apps(false, true, &[]);
        assert!(refreshed.supported);
        assert!(!refreshed.cached);
    }
}
