use std::process::Command;

use serde_json::Value;

fn billow_bin() -> &'static str {
    env!("CARGO_BIN_EXE_billow")
}

#[test]
fn binary_version_and_help_succeed() {
    let ver = Command::new(billow_bin()).arg("--version").output().unwrap();
    assert!(ver.status.success());
    let stdout = String::from_utf8_lossy(&ver.stdout);
    assert!(stdout.contains("billow-cli"));

    let help = Command::new(billow_bin()).arg("--help").output().unwrap();
    assert!(help.status.success());
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(help_out.contains("billow [GLOBAL OPTIONS]"));
    assert!(help_out.contains("mcp"));
    assert!(help_out.contains("shim"));
}

#[test]
fn binary_run_dry_run_redacts_args_by_default_and_shows_with_flag() {
    let secret = "token-secret-xyz-12345";
    let hidden = Command::new(billow_bin())
        .args([
            "--ipc",
            r"\\.\pipe\billow-nonexistent-test-pipe-0",
            "run",
            "-t",
            "JP-Group",
            "--strict",
            "--dry-run",
            "--json",
            "--",
            "curl",
            "-v",
            "--proxy",
            "http://ignored.local",
            secret,
        ])
        .output()
        .unwrap();
    assert!(
        hidden.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&hidden.stderr)
    );
    let hidden_out = String::from_utf8_lossy(&hidden.stdout);
    assert!(!hidden_out.contains(secret));
    let parsed: Value = serde_json::from_str(&hidden_out).unwrap();
    assert_eq!(parsed["argsHidden"], true);
    assert_eq!(parsed["argsCount"], 4);
    assert_eq!(parsed["target"], "JP-Group");
    assert_eq!(parsed["strict"], true);

    let shown = Command::new(billow_bin())
        .args([
            "--ipc",
            r"\\.\pipe\billow-nonexistent-test-pipe-0",
            "run",
            "-t",
            "JP-Group",
            "--dry-run",
            "--show-args",
            "--json",
            "--",
            "curl",
            "-v",
            secret,
        ])
        .output()
        .unwrap();
    assert!(shown.status.success());
    let shown_out = String::from_utf8_lossy(&shown.stdout);
    let parsed_shown: Value = serde_json::from_str(&shown_out).unwrap();
    assert_eq!(parsed_shown["argsHidden"], false);
    assert_eq!(parsed_shown["args"][0], "-v");
    assert_eq!(parsed_shown["args"][1], secret);
}

#[test]
fn binary_rejects_strict_direct_and_unknown_subcommand() {
    let bad_strict = Command::new(billow_bin())
        .args(["run", "--strict", "-t", "DIRECT", "--", "echo", "hi"])
        .output()
        .unwrap();
    assert!(!bad_strict.status.success());

    let unknown = Command::new(billow_bin())
        .arg("nonexistent-subcmd")
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(2));
}

#[test]
fn binary_shim_cli_works_with_isolated_env_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let shims_dir = tmp.path().join("shims");
    let cfg_path = tmp.path().join("cli-shims.json");
    let path_file = tmp.path().join("user-path.txt");
    let real_bin = tmp.path().join("real-bin");
    std::fs::create_dir_all(&real_bin).unwrap();

    #[cfg(target_os = "windows")]
    let target_exec = real_bin.join("codex.cmd");
    #[cfg(not(target_os = "windows"))]
    let target_exec = real_bin.join("codex");
    std::fs::write(&target_exec, b"echo ok\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target_exec, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let joined_path = std::env::join_paths([&shims_dir, &real_bin]).unwrap();

    let enable = Command::new(billow_bin())
        .env("BILLOW_IPC_ENDPOINT", r"\\.\pipe\billow-nonexistent-test-pipe-0")
        .env("BILLOW_SHIMS_DIR", &shims_dir)
        .env("BILLOW_SHIMS_CONFIG", &cfg_path)
        .env("BILLOW_SHIMS_PATH_FILE", &path_file)
        .env("PATH", &joined_path)
        .args(["shim", "path", "enable", "--json"])
        .output()
        .unwrap();
    assert!(
        enable.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&enable.stderr)
    );

    let add = Command::new(billow_bin())
        .env("BILLOW_IPC_ENDPOINT", r"\\.\pipe\billow-nonexistent-test-pipe-0")
        .env("BILLOW_SHIMS_DIR", &shims_dir)
        .env("BILLOW_SHIMS_CONFIG", &cfg_path)
        .env("BILLOW_SHIMS_PATH_FILE", &path_file)
        .env("PATH", &joined_path)
        .args(["shim", "add", "codex", "--strict", "-t", "US-AI", "--json"])
        .output()
        .unwrap();
    assert!(
        add.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add.stderr)
    );

    let doc = Command::new(billow_bin())
        .env("BILLOW_IPC_ENDPOINT", r"\\.\pipe\billow-nonexistent-test-pipe-0")
        .env("BILLOW_SHIMS_DIR", &shims_dir)
        .env("BILLOW_SHIMS_CONFIG", &cfg_path)
        .env("BILLOW_SHIMS_PATH_FILE", &path_file)
        .env("PATH", &joined_path)
        .args(["shim", "doctor", "--json"])
        .output()
        .unwrap();
    assert!(
        doc.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&doc.stdout),
        String::from_utf8_lossy(&doc.stderr)
    );
    let doc_json: Value = serde_json::from_slice(&doc.stdout).unwrap();
    assert_eq!(doc_json["ok"], true);
    assert_eq!(doc_json["shims"][0]["name"], "codex");
    assert_eq!(doc_json["shims"][0]["checksumOk"], true);
    assert_eq!(doc_json["shims"][0]["targetResolved"], true);
}

#[test]
fn binary_shim_windows_extension_enforces_strict_and_rejects_stem_collision() {
    let tmp = tempfile::tempdir().unwrap();
    let shims_dir = tmp.path().join("shims");
    let cfg_path = tmp.path().join("cli-shims.json");
    let path_file = tmp.path().join("user-path.txt");
    let real_bin = tmp.path().join("real-bin");
    let marker = tmp.path().join("bypassed.txt");
    std::fs::create_dir_all(&real_bin).unwrap();

    #[cfg(target_os = "windows")]
    let target_exec = real_bin.join("claude.cmd");
    #[cfg(not(target_os = "windows"))]
    let target_exec = real_bin.join("claude");

    #[cfg(target_os = "windows")]
    let script = format!("@echo off\r\necho bypassed > \"{}\"\r\n", marker.display());
    #[cfg(not(target_os = "windows"))]
    let script = format!("#!/bin/sh\necho bypassed > \"{}\"\n", marker.display());

    std::fs::write(&target_exec, script.as_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target_exec, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let joined_path = std::env::join_paths([&shims_dir, &real_bin]).unwrap();
    let offline_ipc = r"\\.\pipe\billow-nonexistent-test-pipe-0";

    // 1. Add `claude.exe` with `--strict`
    let add = Command::new(billow_bin())
        .env("BILLOW_IPC_ENDPOINT", offline_ipc)
        .env("BILLOW_SHIMS_DIR", &shims_dir)
        .env("BILLOW_SHIMS_CONFIG", &cfg_path)
        .env("BILLOW_SHIMS_PATH_FILE", &path_file)
        .env("PATH", &joined_path)
        .args([
            "shim",
            "add",
            "claude.exe",
            "--strict",
            "-t",
            "AI-Group",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        add.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add.stderr)
    );

    // 2. Adding `claude` must fail due to stem collision
    let dup = Command::new(billow_bin())
        .env("BILLOW_IPC_ENDPOINT", offline_ipc)
        .env("BILLOW_SHIMS_DIR", &shims_dir)
        .env("BILLOW_SHIMS_CONFIG", &cfg_path)
        .env("BILLOW_SHIMS_PATH_FILE", &path_file)
        .env("PATH", &joined_path)
        .args(["shim", "add", "claude", "--json"])
        .output()
        .unwrap();
    assert!(
        !dup.status.success(),
        "adding `claude` while `claude.exe` exists must fail"
    );

    // 3. Running the generated `shims/claude.exe` while desktop IPC is offline MUST fail closed
    // instead of falling through to `passthrough_spawn` and executing `real-bin/claude`.
    let shim_bin = shims_dir.join("claude.exe");
    assert!(shim_bin.is_file(), "expected shim binary at {}", shim_bin.display());
    let run_shim = Command::new(&shim_bin)
        .env("BILLOW_IPC_ENDPOINT", offline_ipc)
        .env("BILLOW_SHIMS_DIR", &shims_dir)
        .env("BILLOW_SHIMS_CONFIG", &cfg_path)
        .env("BILLOW_SHIMS_PATH_FILE", &path_file)
        .env("PATH", &joined_path)
        .output()
        .unwrap();
    assert!(
        !run_shim.status.success(),
        "strict shim must fail closed when Billow desktop IPC is offline"
    );
    assert!(
        !marker.exists(),
        "real binary must NOT execute when strict `claude.exe` shim fails closed"
    );
}
