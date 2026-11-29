use std::io;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;

#[cfg(target_os = "macos")]
const SERVER_LABEL: &str = "dev.loom.server";
#[cfg(target_os = "macos")]
const WEB_LABEL: &str = "dev.loom.web";
#[cfg(target_os = "macos")]
const DEFAULT_WEB_PORT: &str = "7681";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceTarget {
    All,
    Server,
    Web,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchdUnitStatus {
    pub(crate) label: &'static str,
    pub(crate) loaded: bool,
    pub(crate) state: Option<String>,
    pub(crate) pid: Option<u32>,
}

pub(super) fn run_start_command(args: &[String]) -> io::Result<i32> {
    if is_help_arg(args) {
        print_service_help();
        return Ok(0);
    }
    let Some(target) = parse_target_args(args) else {
        eprintln!("usage: loom start [--server|--web]");
        return Ok(2);
    };
    start_services(target)
}

pub(super) fn run_stop_command(args: &[String]) -> io::Result<i32> {
    if is_help_arg(args) {
        print_service_help();
        return Ok(0);
    }
    let Some(target) = parse_target_args(args) else {
        eprintln!("usage: loom stop [--server|--web]");
        return Ok(2);
    };
    stop_services(target)
}

pub(super) fn run_restart_command(args: &[String]) -> io::Result<i32> {
    if is_help_arg(args) {
        print_service_help();
        return Ok(0);
    }
    let Some(target) = parse_target_args(args) else {
        eprintln!("usage: loom restart [--server|--web]");
        return Ok(2);
    };
    restart_services(target)
}

pub(super) fn run_logs_command(args: &[String]) -> io::Result<i32> {
    if is_help_arg(args) {
        eprintln!("usage: loom logs [--server|--web] [-f|--follow] [-n LINES]");
        return Ok(0);
    }
    let mut target = ServiceTarget::All;
    let mut follow = false;
    let mut lines: usize = 60;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--server" | "server" => target = ServiceTarget::Server,
            "--web" | "web" => target = ServiceTarget::Web,
            "-f" | "--follow" => follow = true,
            "-n" | "--lines" => {
                let Some(val) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) else {
                    eprintln!("usage: loom logs [--server|--web] [-f|--follow] [-n LINES]");
                    return Ok(2);
                };
                lines = val;
                i += 1;
            }
            other => {
                if let Some(val) = other.strip_prefix("--lines=").and_then(|s| s.parse().ok()) {
                    lines = val;
                } else {
                    eprintln!("unknown option: {other}");
                    eprintln!("usage: loom logs [--server|--web] [-f|--follow] [-n LINES]");
                    return Ok(2);
                }
            }
        }
        i += 1;
    }
    show_logs(target, follow, lines)
}

pub(super) fn run_service_command(args: &[String]) -> io::Result<i32> {
    let Some(sub) = args.first().map(String::as_str) else {
        return print_service_status();
    };
    match sub {
        "start" => run_start_command(&args[1..]),
        "stop" => run_stop_command(&args[1..]),
        "restart" => run_restart_command(&args[1..]),
        "restart-web" => restart_services(ServiceTarget::Web),
        "restart-all" => restart_services(ServiceTarget::All),
        "status" => print_service_status(),
        "logs" => run_logs_command(&args[1..]),
        "install" => install_services(),
        "uninstall" => uninstall_services(),
        "help" | "--help" | "-h" => {
            print_service_help();
            Ok(0)
        }
        _ => {
            print_service_help();
            Ok(2)
        }
    }
}

fn is_help_arg(args: &[String]) -> bool {
    args.len() == 1 && matches!(args[0].as_str(), "help" | "--help" | "-h")
}

fn parse_target_args(args: &[String]) -> Option<ServiceTarget> {
    match args {
        [] => Some(ServiceTarget::All),
        [flag] if matches!(flag.as_str(), "--all" | "all") => Some(ServiceTarget::All),
        [flag] if matches!(flag.as_str(), "--server" | "server") => Some(ServiceTarget::Server),
        [flag] if matches!(flag.as_str(), "--web" | "web") => Some(ServiceTarget::Web),
        _ => None,
    }
}

pub(crate) fn print_service_help() {
    eprintln!("loom service management:");
    eprintln!("  loom start [--server|--web]        start background Loom service(s)");
    eprintln!("  loom stop [--server|--web]         stop background Loom service(s)");
    eprintln!("  loom restart [--server|--web]      restart background Loom service(s)");
    eprintln!("  loom logs [--server|--web] [-f]    show or follow Loom service logs");
    eprintln!("  loom service status                show launchd service status & mobile URL");
    eprintln!("  loom service install               install/refresh launchd plists & start");
    eprintln!("  loom service uninstall             stop and remove launchd plists");
}

fn show_logs(target: ServiceTarget, follow: bool, lines: usize) -> io::Result<i32> {
    let config_dir = crate::config::config_dir();
    let mut candidates = Vec::new();
    if matches!(target, ServiceTarget::All | ServiceTarget::Server) {
        candidates.push(config_dir.join("loom-server.err.log"));
        candidates.push(config_dir.join("loom-server.log"));
    }
    if matches!(target, ServiceTarget::All | ServiceTarget::Web) {
        candidates.push(config_dir.join("loom-web.log"));
        candidates.push(config_dir.join("loom-web.err.log"));
    }
    let existing: Vec<PathBuf> = candidates.into_iter().filter(|p| p.exists()).collect();
    if existing.is_empty() {
        println!("暂无日志文件（目录：{}）", config_dir.display());
        return Ok(0);
    }

    #[cfg(unix)]
    {
        let mut cmd = Command::new("tail");
        cmd.arg("-n").arg(lines.to_string());
        if follow {
            cmd.arg("-f");
        }
        for path in &existing {
            cmd.arg(path);
        }
        let status = cmd.status()?;
        Ok(status.code().unwrap_or(1))
    }

    #[cfg(not(unix))]
    {
        let _ = follow;
        for path in &existing {
            println!("==> {} <==", path.display());
            if let Ok(content) = std::fs::read_to_string(path) {
                let all: Vec<&str> = content.lines().collect();
                let start = all.len().saturating_sub(lines);
                for line in &all[start..] {
                    println!("{line}");
                }
            }
        }
        Ok(0)
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn query_macos_services() -> (LaunchdUnitStatus, LaunchdUnitStatus, Option<String>) {
    let uid = current_uid();
    let server = query_launchd_unit(&uid, SERVER_LABEL);
    let web = query_launchd_unit(&uid, WEB_LABEL);
    let url = resolve_mobile_url();
    (server, web, url)
}

#[cfg(target_os = "macos")]
fn current_uid() -> String {
    // SAFETY: getuid has no preconditions and never fails.
    unsafe { libc::getuid() }.to_string()
}

#[cfg(target_os = "macos")]
fn launch_agents_dir() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is not set"))?;
    Ok(home.join("Library").join("LaunchAgents"))
}

#[cfg(target_os = "macos")]
fn plist_path(label: &str) -> io::Result<PathBuf> {
    Ok(launch_agents_dir()?.join(format!("{label}.plist")))
}

#[cfg(target_os = "macos")]
fn resolve_loom_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        return exe;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/bin/loom");
        if local.exists() {
            return local;
        }
    }
    PathBuf::from("loom")
}

#[cfg(target_os = "macos")]
fn resolve_web_dir() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("LOOM_WEB_DIR") {
        let dir = PathBuf::from(explicit);
        if dir.join("server.mjs").is_file() {
            return Some(dir);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let installed = PathBuf::from(home).join(".local/share/loom/web-mobile");
        if installed.join("server.mjs").is_file() {
            return Some(installed);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "macos")]
fn resolve_node_binary() -> String {
    for candidate in ["/opt/homebrew/bin/node", "/usr/local/bin/node"] {
        if Path::new(candidate).exists() {
            return candidate.to_string();
        }
    }
    if let Ok(out) = Command::new("which").arg("node").output() {
        if out.status.success() {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !path.is_empty() {
                return path;
            }
        }
    }
    "node".to_string()
}

#[cfg(target_os = "macos")]
fn write_plists() -> io::Result<(PathBuf, Option<PathBuf>)> {
    let launch_dir = launch_agents_dir()?;
    let config_dir = crate::config::config_dir();
    std::fs::create_dir_all(&launch_dir)?;
    std::fs::create_dir_all(&config_dir)?;

    let home = xml_escape(&std::env::var("HOME").unwrap_or_default());
    let loom_bin = xml_escape(&resolve_loom_binary().display().to_string());
    let config_dir_esc = xml_escape(&config_dir.display().to_string());
    let server_plist = launch_dir.join(format!("{SERVER_LABEL}.plist"));
    let server_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{SERVER_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{loom_bin}</string>
    <string>server</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:{home}/.local/bin:{home}/.cargo/bin</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>StandardOutPath</key>
  <string>{config_dir_esc}/loom-server.log</string>
  <key>StandardErrorPath</key>
  <string>{config_dir_esc}/loom-server.err.log</string>
</dict>
</plist>
"#
    );
    std::fs::write(&server_plist, server_xml)?;

    let web_plist = if let Some(web_dir) = resolve_web_dir() {
        let node_bin = xml_escape(&resolve_node_binary());
        let web_dir_esc = xml_escape(&web_dir.display().to_string());
        let port = xml_escape(
            &std::env::var("LOOM_PORT").unwrap_or_else(|_| DEFAULT_WEB_PORT.to_string()),
        );
        let host =
            xml_escape(&std::env::var("LOOM_HOST").unwrap_or_else(|_| "127.0.0.1".to_string()));
        let path = launch_dir.join(format!("{WEB_LABEL}.plist"));
        let web_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{WEB_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{node_bin}</string>
    <string>{web_dir_esc}/server.mjs</string>
  </array>
  <key>WorkingDirectory</key>
  <string>{web_dir_esc}</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:{home}/.local/bin</string>
    <key>LOOM_HOST</key>
    <string>{host}</string>
    <key>LOOM_PORT</key>
    <string>{port}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{config_dir_esc}/loom-web.log</string>
  <key>StandardErrorPath</key>
  <string>{config_dir_esc}/loom-web.err.log</string>
</dict>
</plist>
"#
        );
        std::fs::write(&path, web_xml)?;
        Some(path)
    } else {
        None
    };

    Ok((server_plist, web_plist))
}

#[cfg(target_os = "macos")]
fn query_launchd_unit(uid: &str, label: &'static str) -> LaunchdUnitStatus {
    let target = format!("gui/{uid}/{label}");
    let Ok(output) = Command::new("launchctl").args(["print", &target]).output() else {
        return LaunchdUnitStatus {
            label,
            loaded: false,
            state: None,
            pid: None,
        };
    };
    if !output.status.success() {
        return LaunchdUnitStatus {
            label,
            loaded: false,
            state: None,
            pid: None,
        };
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_launchctl_print(label, &stdout)
}

#[cfg(any(target_os = "macos", test))]
fn parse_launchctl_print(label: &'static str, stdout: &str) -> LaunchdUnitStatus {
    let mut state = None;
    let mut pid = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if state.is_none() {
            if let Some(val) = trimmed.strip_prefix("state = ") {
                state = Some(val.trim().to_string());
            }
        }
        if pid.is_none() {
            if let Some(val) = trimmed.strip_prefix("pid = ") {
                pid = val.trim().parse::<u32>().ok();
            }
        }
    }
    LaunchdUnitStatus {
        label,
        loaded: true,
        state,
        pid,
    }
}

#[cfg(target_os = "macos")]
fn resolve_mobile_url() -> Option<String> {
    let port = std::env::var("LOOM_PORT").unwrap_or_else(|_| DEFAULT_WEB_PORT.to_string());
    if let Ok(output) = Command::new("tailscale").args(["ip", "-4"]).output() {
        if output.status.success() {
            if let Some(ip) = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
            {
                return Some(format!("http://{ip}:{port}"));
            }
        }
    }
    Some(format!("http://127.0.0.1:{port}"))
}

#[cfg(target_os = "macos")]
fn ensure_plist_exists(label: &str) -> io::Result<Option<PathBuf>> {
    let path = plist_path(label)?;
    if path.exists() {
        return Ok(Some(path));
    }
    let (server_plist, web_plist) = write_plists()?;
    if label == SERVER_LABEL {
        Ok(Some(server_plist))
    } else {
        Ok(web_plist)
    }
}

#[cfg(target_os = "macos")]
fn start_or_restart_unit(uid: &str, label: &'static str, kill_existing: bool) -> io::Result<bool> {
    let Some(plist) = ensure_plist_exists(label)? else {
        return Ok(false);
    };
    let status = query_launchd_unit(uid, label);
    let target = format!("gui/{uid}/{label}");
    if status.loaded {
        let mut cmd = Command::new("launchctl");
        cmd.arg("kickstart");
        if kill_existing {
            cmd.arg("-k");
        }
        cmd.arg(&target);
        let out = cmd.output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(io::Error::other(format!(
                "launchctl kickstart {target} failed: {}",
                err.trim()
            )));
        }
    } else {
        let domain = format!("gui/{uid}");
        let out = Command::new("launchctl")
            .args(["bootstrap", &domain])
            .arg(&plist)
            .output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(io::Error::other(format!(
                "launchctl bootstrap {} failed: {}",
                plist.display(),
                err.trim()
            )));
        }
    }
    Ok(true)
}

#[cfg(target_os = "macos")]
fn bootout_unit(uid: &str, label: &str) {
    let target = format!("gui/{uid}/{label}");
    let _ = Command::new("launchctl")
        .args(["bootout", &target])
        .output();
}

#[cfg(target_os = "macos")]
fn start_services(target: ServiceTarget) -> io::Result<i32> {
    let uid = current_uid();
    if matches!(target, ServiceTarget::All | ServiceTarget::Server) {
        start_or_restart_unit(&uid, SERVER_LABEL, false)?;
        println!("[ok] 已启动 Loom 终端后台服务 ({SERVER_LABEL})");
    }
    if matches!(target, ServiceTarget::All | ServiceTarget::Web) {
        if start_or_restart_unit(&uid, WEB_LABEL, false)? {
            println!("[ok] 已启动 Loom 手机端服务 ({WEB_LABEL})");
        } else {
            eprintln!("[warn] 未找到 web-mobile/server.mjs，跳过手机端服务");
        }
    }
    Ok(0)
}

#[cfg(not(target_os = "macos"))]
fn start_services(target: ServiceTarget) -> io::Result<i32> {
    if target == ServiceTarget::Web {
        eprintln!("mobile web launchd service management is only supported on macOS");
        return Ok(1);
    }
    println!(
        "Run `loom` to start or attach to the local server, or `loom server` for headless mode."
    );
    Ok(0)
}

#[cfg(target_os = "macos")]
fn stop_services(target: ServiceTarget) -> io::Result<i32> {
    let uid = current_uid();
    if matches!(target, ServiceTarget::All | ServiceTarget::Web) {
        bootout_unit(&uid, WEB_LABEL);
        println!("[ok] 已停止 Loom 手机端服务 ({WEB_LABEL})");
    }
    if matches!(target, ServiceTarget::All | ServiceTarget::Server) {
        crate::platform::stop_markdown_reader();
        bootout_unit(&uid, SERVER_LABEL);
        // Also stop any manually-launched server still listening on the API socket.
        let _ = crate::session::stop_active_server();
        println!("[ok] 已停止 Loom 终端后台服务 ({SERVER_LABEL})");
    }
    Ok(0)
}

#[cfg(not(target_os = "macos"))]
fn stop_services(target: ServiceTarget) -> io::Result<i32> {
    if target == ServiceTarget::Web {
        eprintln!("mobile web launchd service management is only supported on macOS");
        return Ok(1);
    }
    match crate::session::stop_active_server() {
        Ok(()) => {
            println!("[ok] 已停止 Loom 后台服务");
            Ok(0)
        }
        Err(err) => {
            eprintln!("{err}");
            Ok(1)
        }
    }
}

#[cfg(target_os = "macos")]
fn restart_services(target: ServiceTarget) -> io::Result<i32> {
    let uid = current_uid();
    if matches!(target, ServiceTarget::All | ServiceTarget::Server) {
        crate::platform::stop_markdown_reader();
        let status = query_launchd_unit(&uid, SERVER_LABEL);
        if !status.loaded {
            // Stop any stray non-launchd server holding the socket before bootstrapping.
            let _ = crate::session::stop_active_server();
        }
        start_or_restart_unit(&uid, SERVER_LABEL, true)?;
        println!("[ok] 已重启 Loom 终端后台服务 ({SERVER_LABEL})");
    }
    if matches!(target, ServiceTarget::All | ServiceTarget::Web) {
        if start_or_restart_unit(&uid, WEB_LABEL, true)? {
            if target == ServiceTarget::Web {
                println!("[ok] 已重启 Loom 手机端服务 ({WEB_LABEL}，不影响后台终端会话)");
            } else {
                println!("[ok] 已重启 Loom 手机端服务 ({WEB_LABEL})");
            }
        } else {
            eprintln!("[warn] 未找到 web-mobile/server.mjs，跳过手机端服务");
        }
    }
    Ok(0)
}

#[cfg(not(target_os = "macos"))]
fn restart_services(target: ServiceTarget) -> io::Result<i32> {
    if target == ServiceTarget::Web {
        eprintln!("mobile web launchd service management is only supported on macOS");
        return Ok(1);
    }
    let _ = crate::session::stop_active_server();
    println!("[ok] 已停止旧服务，请运行 `loom` 重新拉起。");
    Ok(0)
}

#[cfg(target_os = "macos")]
fn install_services() -> io::Result<i32> {
    let uid = current_uid();
    let (server_plist, web_plist) = write_plists()?;
    bootout_unit(&uid, SERVER_LABEL);
    let _ = crate::session::stop_active_server();
    let domain = format!("gui/{uid}");
    let out = Command::new("launchctl")
        .args(["bootstrap", &domain])
        .arg(&server_plist)
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(io::Error::other(format!(
            "launchctl bootstrap {} failed: {}",
            server_plist.display(),
            err.trim()
        )));
    }
    println!("[ok] 已安装并启动 Loom 终端后台服务 ({SERVER_LABEL})");

    if let Some(web_plist) = web_plist {
        bootout_unit(&uid, WEB_LABEL);
        let out = Command::new("launchctl")
            .args(["bootstrap", &domain])
            .arg(&web_plist)
            .output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(io::Error::other(format!(
                "launchctl bootstrap {} failed: {}",
                web_plist.display(),
                err.trim()
            )));
        }
        println!("[ok] 已安装并启动 Loom 手机端服务 ({WEB_LABEL})");
    }
    Ok(0)
}

#[cfg(not(target_os = "macos"))]
fn install_services() -> io::Result<i32> {
    eprintln!("launchd service installation is only supported on macOS");
    Ok(1)
}

#[cfg(target_os = "macos")]
fn uninstall_services() -> io::Result<i32> {
    let uid = current_uid();
    bootout_unit(&uid, WEB_LABEL);
    bootout_unit(&uid, SERVER_LABEL);
    let _ = crate::session::stop_active_server();
    if let Ok(path) = plist_path(WEB_LABEL) {
        let _ = std::fs::remove_file(path);
    }
    if let Ok(path) = plist_path(SERVER_LABEL) {
        let _ = std::fs::remove_file(path);
    }
    println!("[ok] 已停止并卸载 Loom 常驻服务配置");
    Ok(0)
}

#[cfg(not(target_os = "macos"))]
fn uninstall_services() -> io::Result<i32> {
    eprintln!("launchd service uninstallation is only supported on macOS");
    Ok(1)
}

#[cfg(target_os = "macos")]
fn print_service_status() -> io::Result<i32> {
    let (server, web, url) = query_macos_services();
    print_unit_line(&server);
    print_unit_line(&web);
    if let Some(url) = url {
        println!("mobile_url: {url}");
    }
    Ok(0)
}

#[cfg(not(target_os = "macos"))]
fn print_service_status() -> io::Result<i32> {
    super::status::run_status_command(&[])
}

#[cfg(target_os = "macos")]
fn print_unit_line(unit: &LaunchdUnitStatus) {
    if !unit.loaded {
        println!("{}: stopped (not loaded)", unit.label);
        return;
    }
    let state = unit.state.as_deref().unwrap_or("loaded");
    match unit.pid {
        Some(pid) => println!("{}: {state} (pid {pid})", unit.label),
        None => println!("{}: {state}", unit.label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_target_accepts_flags_and_bare_words() {
        assert_eq!(parse_target_args(&[]), Some(ServiceTarget::All));
        assert_eq!(
            parse_target_args(&["--web".into()]),
            Some(ServiceTarget::Web)
        );
        assert_eq!(parse_target_args(&["web".into()]), Some(ServiceTarget::Web));
        assert_eq!(
            parse_target_args(&["--server".into()]),
            Some(ServiceTarget::Server)
        );
        assert_eq!(
            parse_target_args(&["server".into()]),
            Some(ServiceTarget::Server)
        );
        assert_eq!(parse_target_args(&["--unknown".into()]), None);
    }

    #[test]
    fn parse_launchctl_print_extracts_state_and_pid() {
        let sample = "\
gui/501/dev.loom.server = {
    active count = 1
    state = running
    pid = 48123
}
";
        let status = parse_launchctl_print("dev.loom.server", sample);
        assert!(status.loaded);
        assert_eq!(status.state.as_deref(), Some("running"));
        assert_eq!(status.pid, Some(48123));
    }
}
