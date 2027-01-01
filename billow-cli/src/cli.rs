//! Zero-dependency strict CLI argument parser for `billow-cli` (R6, R11).
//!
//! Guarantees verbatim argument passthrough after `<COMMAND>` or `--` in `billow run`.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GlobalOptions {
    pub ipc_endpoint: Option<String>,
    pub edition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCli {
    pub global: GlobalOptions,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Run(RunArgs),
    Shim(ShimCommand),
    Status { json: bool },
    Mode { mode: Option<String>, json: bool },
    Profile(ProfileCommand),
    Inbound(InboundCommand),
    Group(GroupCommand),
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    pub target: Option<String>,
    pub inherit_children: bool,
    pub detach: bool,
    pub wait_children: bool,
    pub strict: bool,
    pub allow_quic: bool,
    pub bypass_tailscale: bool,
    pub bypass_lan: bool,
    pub cwd: Option<String>,
    pub verbose: bool,
    pub quiet: bool,
    pub dry_run: bool,
    pub show_args: bool,
    pub json: bool,
    pub command: String,
    pub args: Vec<String>,
}

impl Default for RunArgs {
    fn default() -> Self {
        Self {
            target: None,
            inherit_children: true,
            detach: false,
            wait_children: false,
            strict: false,
            allow_quic: false,
            bypass_tailscale: false,
            bypass_lan: false,
            cwd: None,
            verbose: false,
            quiet: false,
            dry_run: false,
            show_args: false,
            json: false,
            command: String::new(),
            args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimCommand {
    Add(ShimAddArgs),
    Edit(ShimEditArgs),
    Enable { name: String, json: bool },
    Disable { name: String, json: bool },
    Remove { name: String, json: bool },
    List { json: bool },
    Path { action: PathAction, json: bool },
    Sync { json: bool },
    Doctor { json: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathAction {
    Status,
    Enable,
    Disable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimAddArgs {
    pub name: String,
    pub target: Option<String>,
    pub strict: bool,
    pub inherit_children: bool,
    pub allow_quic: bool,
    pub bypass_tailscale: bool,
    pub bypass_lan: bool,
    pub cwd: Option<String>,
    pub prepend_args: Vec<String>,
    pub target_binary: Option<String>,
    pub notes: String,
    pub enabled: bool,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShimEditArgs {
    pub name: String,
    pub target: Option<Option<String>>,
    pub strict: Option<bool>,
    pub inherit_children: Option<bool>,
    pub allow_quic: Option<bool>,
    pub bypass_tailscale: Option<bool>,
    pub bypass_lan: Option<bool>,
    pub cwd: Option<Option<String>>,
    pub prepend_args: Option<Vec<String>>,
    pub target_binary: Option<Option<String>>,
    pub notes: Option<String>,
    pub enabled: Option<bool>,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileCommand {
    List { json: bool },
    Use { target: String, json: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundCommand {
    List { json: bool },
    Url { target: Option<String>, json: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupCommand {
    List { json: bool },
    Use { group: String, node: String, json: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

/// Strips a single trailing Windows executable extension (`.exe`, `.com`, `.cmd`, `.bat`)
/// case-insensitively while preserving the original casing of the stem.
pub fn strip_windows_exec_ext(name: &str) -> &str {
    for ext in [".exe", ".com", ".cmd", ".bat"] {
        if name.len() >= ext.len()
            && name.is_char_boundary(name.len() - ext.len())
            && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
        {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

/// Returns the detected shim name if `argv[0]` is a managed shim invocation rather than `billow`.
pub fn detect_shim_invocation(argv0: &str) -> Option<String> {
    if let Ok(explicit) = std::env::var("BILLOW_SHIM_NAME") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let filename = std::path::Path::new(argv0)
        .file_name()
        .and_then(|s| s.to_str())?
        .trim();
    if filename.is_empty() {
        return None;
    }
    let orig_stem = strip_windows_exec_ext(filename);
    if orig_stem.is_empty() {
        return None;
    }
    let stem = orig_stem.to_ascii_lowercase();
    // Test runner binaries or direct `billow` invocations are never shims.
    if matches!(stem.as_str(), "billow" | "billow-cli" | "billow_cli")
        || stem.starts_with("billow-")
        || stem.starts_with("billow_cli-")
    {
        return None;
    }
    Some(orig_stem.to_string())
}

pub fn help_text() -> &'static str {
    concat!(
        "billow - Billow CLI session proxy, transparent command shims & MCP stdio bridge\n\n",
        "USAGE:\n",
        "  billow [GLOBAL OPTIONS] <SUBCOMMAND> [ARGS...]\n\n",
        "GLOBAL OPTIONS:\n",
        "  --ipc <ENDPOINT>           Override local IPC pipe/socket endpoint\n",
        "  --edition <rust|mihomo>    Prefer Billow edition IPC endpoint\n",
        "  -h, --help                 Show this help message\n",
        "  -V, --version              Show version\n\n",
        "SUBCOMMANDS:\n",
        "  run [OPTIONS] [--] <COMMAND> [ARGS...]\n",
        "                             Run a command inside a Billow proxy session\n",
        "  shim <add|edit|enable|disable|remove|list|path|sync|doctor>\n",
        "                             Manage transparent PATH command shims\n",
        "  status [--json]            Show Billow connection and kernel status\n",
        "  mode [rule|global|direct] [--json]\n",
        "                             Query or switch outbound routing mode\n",
        "  profile <list|use <NAME_OR_ID>> [--json]\n",
        "                             List or switch active profile\n",
        "  inbound <list|url [NAME_OR_ID]> [--json]\n",
        "                             List local proxy inbounds or print proxy URL\n",
        "  group <list|use <GROUP> <NODE>> [--json]\n",
        "                             List proxy groups or select a node\n",
        "  mcp                        Start MCP JSON-RPC 2.0 stdio bridge over local IPC\n"
    )
}

pub fn parse_args(args: &[String]) -> Result<ParsedCli, ParseError> {
    let mut global = GlobalOptions::default();
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = args[idx].as_str();
        match arg {
            "-h" | "--help" => {
                return Ok(ParsedCli {
                    global,
                    command: Command::Help,
                });
            }
            "-V" | "--version" => {
                return Ok(ParsedCli {
                    global,
                    command: Command::Version,
                });
            }
            "--ipc" => {
                let val = take_value(args, &mut idx, "--ipc")?;
                global.ipc_endpoint = Some(val);
            }
            "--edition" => {
                let val = take_value(args, &mut idx, "--edition")?;
                validate_edition(&val)?;
                global.edition = Some(val.to_ascii_lowercase());
            }
            s if s.starts_with("--ipc=") => {
                let val = s["--ipc=".len()..].to_string();
                if val.is_empty() {
                    return Err(ParseError("`--ipc` requires a non-empty endpoint".to_string()));
                }
                global.ipc_endpoint = Some(val);
            }
            s if s.starts_with("--edition=") => {
                let val = s["--edition=".len()..].to_string();
                validate_edition(&val)?;
                global.edition = Some(val.to_ascii_lowercase());
            }
            s if s.starts_with('-') => {
                return Err(ParseError(format!("unknown global option: {s}")));
            }
            _ => break,
        }
        idx += 1;
    }

    if idx >= args.len() {
        return Ok(ParsedCli {
            global,
            command: Command::Help,
        });
    }

    let sub = args[idx].as_str();
    let rest = &args[idx + 1..];
    let command = match sub {
        "help" => Command::Help,
        "version" => Command::Version,
        "run" => Command::Run(parse_run(rest)?),
        "shim" => Command::Shim(parse_shim(rest)?),
        "status" => Command::Status {
            json: parse_json_only(rest, "status")?,
        },
        "mode" => parse_mode(rest)?,
        "profile" => Command::Profile(parse_profile(rest)?),
        "inbound" => Command::Inbound(parse_inbound(rest)?),
        "group" => Command::Group(parse_group(rest)?),
        "mcp" => {
            if let Some(bad) = rest.first() {
                if bad == "-h" || bad == "--help" {
                    return Ok(ParsedCli {
                        global,
                        command: Command::Help,
                    });
                }
                return Err(ParseError(format!("unexpected argument for `mcp`: {bad}")));
            }
            Command::Mcp
        }
        other => return Err(ParseError(format!("unknown subcommand: {other}"))),
    };

    Ok(ParsedCli { global, command })
}

fn validate_edition(v: &str) -> Result<(), ParseError> {
    if matches!(v.to_ascii_lowercase().as_str(), "rust" | "mihomo") {
        Ok(())
    } else {
        Err(ParseError(format!(
            "invalid `--edition` value `{v}` (expected `rust` or `mihomo`)"
        )))
    }
}

fn take_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, ParseError> {
    if *idx + 1 >= args.len() {
        return Err(ParseError(format!("option `{flag}` requires a value")));
    }
    *idx += 1;
    Ok(args[*idx].clone())
}

fn parse_json_only(args: &[String], cmd: &str) -> Result<bool, ParseError> {
    let mut json = false;
    for a in args {
        if a == "--json" {
            json = true;
        } else {
            return Err(ParseError(format!("unexpected argument for `{cmd}`: {a}")));
        }
    }
    Ok(json)
}

fn parse_run(args: &[String]) -> Result<RunArgs, ParseError> {
    let mut out = RunArgs::default();
    let mut idx = 0usize;

    while idx < args.len() {
        let arg = args[idx].as_str();
        if arg == "--" {
            idx += 1;
            if idx >= args.len() {
                return Err(ParseError("`billow run` requires `<COMMAND>` after `--`".to_string()));
            }
            out.command = args[idx].clone();
            out.args = args[idx + 1..].to_vec();
            break;
        }
        if !arg.starts_with('-') {
            out.command = arg.to_string();
            out.args = args[idx + 1..].to_vec();
            break;
        }
        match arg {
            "-t" | "--target" => {
                out.target = Some(take_value(args, &mut idx, arg)?);
            }
            s if s.starts_with("--target=") => {
                out.target = Some(s["--target=".len()..].to_string());
            }
            "--no-children" => out.inherit_children = false,
            "-d" | "--detach" => out.detach = true,
            "--wait-children" => out.wait_children = true,
            "--fail-closed" | "--strict" => out.strict = true,
            "--allow-quic" => out.allow_quic = true,
            "--bypass-tailscale" => out.bypass_tailscale = true,
            "--bypass-lan" => out.bypass_lan = true,
            "-C" | "--cwd" => {
                out.cwd = Some(take_value(args, &mut idx, arg)?);
            }
            s if s.starts_with("--cwd=") => {
                out.cwd = Some(s["--cwd=".len()..].to_string());
            }
            "-v" | "--verbose" => out.verbose = true,
            "-q" | "--quiet" => out.quiet = true,
            "--dry-run" => out.dry_run = true,
            "--show-args" => out.show_args = true,
            "--json" => out.json = true,
            other => {
                return Err(ParseError(format!("unknown option for `billow run`: {other}")));
            }
        }
        idx += 1;
    }

    if out.command.is_empty() {
        return Err(ParseError(
            "`billow run` requires `<COMMAND>` (usage: billow run [OPTIONS] [--] <COMMAND> [ARGS...])"
                .to_string(),
        ));
    }
    if out.detach && out.wait_children {
        return Err(ParseError(
            "`--detach` and `--wait-children` cannot be used together".to_string(),
        ));
    }
    if out.show_args && !out.dry_run {
        return Err(ParseError(
            "`--show-args` is only valid when combined with `--dry-run`".to_string(),
        ));
    }
    Ok(out)
}

fn parse_shim(args: &[String]) -> Result<ShimCommand, ParseError> {
    if args.is_empty() {
        return Err(ParseError(
            "`billow shim` requires a subcommand (add|edit|enable|disable|remove|list|path|sync|doctor)"
                .to_string(),
        ));
    }
    let mut leading_json = false;
    let mut start = 0usize;
    while start < args.len() && args[start] == "--json" {
        leading_json = true;
        start += 1;
    }
    if start >= args.len() {
        return Err(ParseError("`billow shim` requires a subcommand".to_string()));
    }
    let sub = args[start].as_str();
    let rest = &args[start + 1..];

    match sub {
        "add" => parse_shim_add(rest, leading_json).map(ShimCommand::Add),
        "edit" => parse_shim_edit(rest, leading_json).map(ShimCommand::Edit),
        "enable" => {
            let (name, json) = parse_single_name_with_json(rest, leading_json, "shim enable")?;
            Ok(ShimCommand::Enable { name, json })
        }
        "disable" => {
            let (name, json) = parse_single_name_with_json(rest, leading_json, "shim disable")?;
            Ok(ShimCommand::Disable { name, json })
        }
        "remove" | "rm" => {
            let (name, json) = parse_single_name_with_json(rest, leading_json, "shim remove")?;
            Ok(ShimCommand::Remove { name, json })
        }
        "list" | "ls" => Ok(ShimCommand::List {
            json: leading_json || parse_json_only(rest, "shim list")?,
        }),
        "path" => parse_shim_path(rest, leading_json),
        "sync" => Ok(ShimCommand::Sync {
            json: leading_json || parse_json_only(rest, "shim sync")?,
        }),
        "doctor" => Ok(ShimCommand::Doctor {
            json: leading_json || parse_json_only(rest, "shim doctor")?,
        }),
        other => Err(ParseError(format!("unknown `billow shim` subcommand: {other}"))),
    }
}

fn parse_single_name_with_json(
    args: &[String],
    leading_json: bool,
    label: &str,
) -> Result<(String, bool), ParseError> {
    let mut name: Option<String> = None;
    let mut json = leading_json;
    for a in args {
        if a == "--json" {
            json = true;
        } else if a.starts_with('-') {
            return Err(ParseError(format!("unknown option for `{label}`: {a}")));
        } else if name.is_none() {
            name = Some(a.clone());
        } else {
            return Err(ParseError(format!("unexpected extra argument for `{label}`: {a}")));
        }
    }
    let name = name.ok_or_else(|| ParseError(format!("`{label}` requires `<NAME>`")))?;
    Ok((name, json))
}

fn parse_shim_add(args: &[String], leading_json: bool) -> Result<ShimAddArgs, ParseError> {
    let mut name: Option<String> = None;
    let mut target = None;
    let mut strict = false;
    let mut inherit_children = true;
    let mut allow_quic = false;
    let mut bypass_tailscale = false;
    let mut bypass_lan = false;
    let mut cwd = None;
    let mut prepend_args = Vec::new();
    let mut target_binary = None;
    let mut notes = String::new();
    let mut enabled = true;
    let mut json = leading_json;

    let mut idx = 0usize;
    while idx < args.len() {
        let arg = args[idx].as_str();
        match arg {
            "-t" | "--target" => target = Some(take_value(args, &mut idx, arg)?),
            s if s.starts_with("--target=") => target = Some(s["--target=".len()..].to_string()),
            "--strict" | "--fail-closed" => strict = true,
            "--no-children" => inherit_children = false,
            "--allow-quic" => allow_quic = true,
            "--bypass-tailscale" => bypass_tailscale = true,
            "--bypass-lan" => bypass_lan = true,
            "-C" | "--cwd" => cwd = Some(take_value(args, &mut idx, arg)?),
            s if s.starts_with("--cwd=") => cwd = Some(s["--cwd=".len()..].to_string()),
            "--prepend-arg" => prepend_args.push(take_value(args, &mut idx, arg)?),
            s if s.starts_with("--prepend-arg=") => {
                prepend_args.push(s["--prepend-arg=".len()..].to_string())
            }
            "--target-binary" => target_binary = Some(take_value(args, &mut idx, arg)?),
            s if s.starts_with("--target-binary=") => {
                target_binary = Some(s["--target-binary=".len()..].to_string())
            }
            "--notes" => notes = take_value(args, &mut idx, arg)?,
            s if s.starts_with("--notes=") => notes = s["--notes=".len()..].to_string(),
            "--disabled" => enabled = false,
            "--json" => json = true,
            s if s.starts_with('-') => {
                return Err(ParseError(format!("unknown option for `shim add`: {s}")));
            }
            _ if name.is_none() => name = Some(arg.to_string()),
            other => {
                return Err(ParseError(format!(
                    "unexpected extra argument for `shim add`: {other}"
                )));
            }
        }
        idx += 1;
    }

    let name = name.ok_or_else(|| ParseError("`shim add` requires `<NAME>`".to_string()))?;
    Ok(ShimAddArgs {
        name,
        target,
        strict,
        inherit_children,
        allow_quic,
        bypass_tailscale,
        bypass_lan,
        cwd,
        prepend_args,
        target_binary,
        notes,
        enabled,
        json,
    })
}

fn parse_shim_edit(args: &[String], leading_json: bool) -> Result<ShimEditArgs, ParseError> {
    let mut out = ShimEditArgs {
        json: leading_json,
        ..Default::default()
    };
    let mut name: Option<String> = None;
    let mut prepend_collect: Option<Vec<String>> = None;

    let mut idx = 0usize;
    while idx < args.len() {
        let arg = args[idx].as_str();
        match arg {
            "-t" | "--target" => out.target = Some(Some(take_value(args, &mut idx, arg)?)),
            s if s.starts_with("--target=") => {
                out.target = Some(Some(s["--target=".len()..].to_string()))
            }
            "--clear-target" => out.target = Some(None),
            "--strict" | "--fail-closed" => out.strict = Some(true),
            "--no-strict" => out.strict = Some(false),
            "--inherit-children" => out.inherit_children = Some(true),
            "--no-children" => out.inherit_children = Some(false),
            "--allow-quic" => out.allow_quic = Some(true),
            "--no-allow-quic" => out.allow_quic = Some(false),
            "--bypass-tailscale" => out.bypass_tailscale = Some(true),
            "--no-bypass-tailscale" => out.bypass_tailscale = Some(false),
            "--bypass-lan" => out.bypass_lan = Some(true),
            "--no-bypass-lan" => out.bypass_lan = Some(false),
            "-C" | "--cwd" => out.cwd = Some(Some(take_value(args, &mut idx, arg)?)),
            s if s.starts_with("--cwd=") => out.cwd = Some(Some(s["--cwd=".len()..].to_string())),
            "--clear-cwd" => out.cwd = Some(None),
            "--prepend-arg" => {
                prepend_collect
                    .get_or_insert_with(Vec::new)
                    .push(take_value(args, &mut idx, arg)?);
            }
            s if s.starts_with("--prepend-arg=") => {
                prepend_collect
                    .get_or_insert_with(Vec::new)
                    .push(s["--prepend-arg=".len()..].to_string());
            }
            "--clear-prepend-args" => prepend_collect = Some(Vec::new()),
            "--target-binary" => out.target_binary = Some(Some(take_value(args, &mut idx, arg)?)),
            s if s.starts_with("--target-binary=") => {
                out.target_binary = Some(Some(s["--target-binary=".len()..].to_string()))
            }
            "--clear-target-binary" => out.target_binary = Some(None),
            "--notes" => out.notes = Some(take_value(args, &mut idx, arg)?),
            s if s.starts_with("--notes=") => out.notes = Some(s["--notes=".len()..].to_string()),
            "--enable" => out.enabled = Some(true),
            "--disable" => out.enabled = Some(false),
            "--json" => out.json = true,
            s if s.starts_with('-') => {
                return Err(ParseError(format!("unknown option for `shim edit`: {s}")));
            }
            _ if name.is_none() => name = Some(arg.to_string()),
            other => {
                return Err(ParseError(format!(
                    "unexpected extra argument for `shim edit`: {other}"
                )));
            }
        }
        idx += 1;
    }

    out.name = name.ok_or_else(|| ParseError("`shim edit` requires `<NAME>`".to_string()))?;
    out.prepend_args = prepend_collect;
    Ok(out)
}

fn parse_shim_path(args: &[String], leading_json: bool) -> Result<ShimCommand, ParseError> {
    let mut action = PathAction::Status;
    let mut seen_action = false;
    let mut json = leading_json;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            "status" if !seen_action => {
                action = PathAction::Status;
                seen_action = true;
            }
            "enable" if !seen_action => {
                action = PathAction::Enable;
                seen_action = true;
            }
            "disable" if !seen_action => {
                action = PathAction::Disable;
                seen_action = true;
            }
            other => {
                return Err(ParseError(format!(
                    "unexpected argument for `shim path`: {other} (expected status|enable|disable)"
                )));
            }
        }
    }
    Ok(ShimCommand::Path { action, json })
}

fn parse_mode(args: &[String]) -> Result<Command, ParseError> {
    let mut mode: Option<String> = None;
    let mut json = false;
    for a in args {
        if a == "--json" {
            json = true;
        } else if a.starts_with('-') {
            return Err(ParseError(format!("unknown option for `mode`: {a}")));
        } else if mode.is_none() {
            let lower = a.to_ascii_lowercase();
            if !matches!(lower.as_str(), "rule" | "global" | "direct") {
                return Err(ParseError(format!(
                    "invalid mode `{a}` (expected rule|global|direct)"
                )));
            }
            mode = Some(lower);
        } else {
            return Err(ParseError(format!("unexpected extra argument for `mode`: {a}")));
        }
    }
    Ok(Command::Mode { mode, json })
}

fn parse_profile(args: &[String]) -> Result<ProfileCommand, ParseError> {
    let mut json = false;
    let mut positional = Vec::new();
    for a in args {
        if a == "--json" {
            json = true;
        } else if a.starts_with('-') {
            return Err(ParseError(format!("unknown option for `profile`: {a}")));
        } else {
            positional.push(a.as_str());
        }
    }
    match positional.as_slice() {
        ["list"] | ["ls"] => Ok(ProfileCommand::List { json }),
        ["use", target] => Ok(ProfileCommand::Use {
            target: (*target).to_string(),
            json,
        }),
        _ => Err(ParseError(
            "usage: billow profile <list | use <NAME_OR_ID>> [--json]".to_string(),
        )),
    }
}

fn parse_inbound(args: &[String]) -> Result<InboundCommand, ParseError> {
    let mut json = false;
    let mut positional = Vec::new();
    for a in args {
        if a == "--json" {
            json = true;
        } else if a.starts_with('-') {
            return Err(ParseError(format!("unknown option for `inbound`: {a}")));
        } else {
            positional.push(a.as_str());
        }
    }
    match positional.as_slice() {
        ["list"] | ["ls"] => Ok(InboundCommand::List { json }),
        ["url"] => Ok(InboundCommand::Url { target: None, json }),
        ["url", target] => Ok(InboundCommand::Url {
            target: Some((*target).to_string()),
            json,
        }),
        _ => Err(ParseError(
            "usage: billow inbound <list | url [NAME_OR_ID]> [--json]".to_string(),
        )),
    }
}

fn parse_group(args: &[String]) -> Result<GroupCommand, ParseError> {
    let mut json = false;
    let mut positional = Vec::new();
    for a in args {
        if a == "--json" {
            json = true;
        } else if a.starts_with('-') {
            return Err(ParseError(format!("unknown option for `group`: {a}")));
        } else {
            positional.push(a.as_str());
        }
    }
    match positional.as_slice() {
        ["list"] | ["ls"] => Ok(GroupCommand::List { json }),
        ["use", group, node] => Ok(GroupCommand::Use {
            group: (*group).to_string(),
            node: (*node).to_string(),
            json,
        }),
        _ => Err(ParseError(
            "usage: billow group <list | use <GROUP> <NODE>> [--json]".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn run_passes_through_flags_after_separator_and_after_command() {
        let parsed = parse_args(&s(&[
            "run",
            "-t",
            "JP-Group",
            "--strict",
            "--",
            "curl",
            "-v",
            "--proxy",
            "http://ignored.local",
            "--dry-run",
            "https://api.ip.sb",
        ]))
        .unwrap();
        let Command::Run(run) = parsed.command else {
            panic!("expected Run");
        };
        assert_eq!(run.target.as_deref(), Some("JP-Group"));
        assert!(run.strict);
        assert!(run.inherit_children);
        assert!(!run.dry_run);
        assert_eq!(run.command, "curl");
        assert_eq!(
            run.args,
            s(&["-v", "--proxy", "http://ignored.local", "--dry-run", "https://api.ip.sb"])
        );

        // Without `--`, everything starting at `<COMMAND>` is still passed verbatim.
        let parsed_no_sep = parse_args(&s(&[
            "run",
            "--target=US-AI",
            "--no-children",
            "--allow-quic",
            "--bypass-tailscale",
            "--bypass-lan",
            "-C",
            "/work",
            "curl",
            "-v",
            "-t",
            "ignored-target",
        ]))
        .unwrap();
        let Command::Run(run2) = parsed_no_sep.command else {
            panic!("expected Run");
        };
        assert_eq!(run2.target.as_deref(), Some("US-AI"));
        assert!(!run2.inherit_children);
        assert!(run2.allow_quic);
        assert!(run2.bypass_tailscale);
        assert!(run2.bypass_lan);
        assert_eq!(run2.cwd.as_deref(), Some("/work"));
        assert_eq!(run2.command, "curl");
        assert_eq!(run2.args, s(&["-v", "-t", "ignored-target"]));
    }

    #[test]
    fn run_rejects_conflicting_flags_and_orphan_show_args() {
        assert!(parse_args(&s(&["run", "-d", "--wait-children", "echo", "hi"])).is_err());
        assert!(parse_args(&s(&["run", "--show-args", "echo", "hi"])).is_err());
        assert!(parse_args(&s(&["run", "--dry-run", "--show-args", "echo", "secret"])).is_ok());
        assert!(parse_args(&s(&["run", "--"])).is_err());
    }

    #[test]
    fn shim_and_control_commands_parse_cleanly() {
        let p = parse_args(&s(&[
            "shim",
            "add",
            "claude",
            "--strict",
            "-t",
            "AI",
            "--prepend-arg",
            "--verbose",
            "--json",
        ]))
        .unwrap();
        match p.command {
            Command::Shim(ShimCommand::Add(add)) => {
                assert_eq!(add.name, "claude");
                assert!(add.strict);
                assert_eq!(add.target.as_deref(), Some("AI"));
                assert_eq!(add.prepend_args, s(&["--verbose"]));
                assert!(add.json);
            }
            other => panic!("unexpected: {other:?}"),
        }

        let doc = parse_args(&s(&["shim", "doctor", "--json"])).unwrap();
        assert_eq!(doc.command, Command::Shim(ShimCommand::Doctor { json: true }));

        let path = parse_args(&s(&["shim", "path", "enable"])).unwrap();
        assert_eq!(
            path.command,
            Command::Shim(ShimCommand::Path {
                action: PathAction::Enable,
                json: false
            })
        );

        let grp = parse_args(&s(&["group", "use", "Proxy", "JP-01", "--json"])).unwrap();
        assert_eq!(
            grp.command,
            Command::Group(GroupCommand::Use {
                group: "Proxy".to_string(),
                node: "JP-01".to_string(),
                json: true,
            })
        );
    }

    #[test]
    fn shim_invocation_detection_distinguishes_billow_from_shims() {
        assert_eq!(detect_shim_invocation("billow"), None);
        assert_eq!(detect_shim_invocation("/usr/local/bin/billow"), None);
        assert_eq!(detect_shim_invocation(r"C:\Program Files\Billow\billow.com"), None);
        assert_eq!(detect_shim_invocation(r"C:\Users\dev\billow-cli.exe"), None);
        assert_eq!(
            detect_shim_invocation(r"C:\Users\dev\AppData\Local\Billow\shims\claude.exe"),
            Some("claude".to_string())
        );
        assert_eq!(
            detect_shim_invocation(r"C:\Users\dev\AppData\Local\Billow\shims\Claude.Exe"),
            Some("Claude".to_string())
        );
        assert_eq!(detect_shim_invocation(".exe"), None);
        assert_eq!(
            detect_shim_invocation("/home/dev/.local/share/billow/shims/codex"),
            Some("codex".to_string())
        );
    }
}
