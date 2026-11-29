use std::ffi::{CStr, CString};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::raw::{c_char, c_int};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::platform::MarkdownReaderRequest;

const READER_HTML: &str = include_str!("reader.html");
const MAX_READER_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SCAN_DEPTH: usize = 4;
const MAX_SCAN_FILES: usize = 300;

type LoomJsCallback = extern "C" fn(*const c_char);

unsafe extern "C" {
    fn loom_reader_set_allowed_roots(roots_newline_utf8: *const c_char);
    fn loom_reader_run(html_utf8: *const c_char, on_js_message: LoomJsCallback);
    fn loom_reader_eval_js(js_utf8: *const c_char);
    fn loom_reader_set_title(title_utf8: *const c_char);
    fn loom_reader_bring_to_front();
    fn loom_reader_quit();
    fn loom_reader_is_visible() -> c_int;
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct ReaderSocketCommand {
    #[serde(default)]
    quit: bool,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    root_dir: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    markdown: Option<String>,
}

impl From<&MarkdownReaderRequest> for ReaderSocketCommand {
    fn from(req: &MarkdownReaderRequest) -> Self {
        Self {
            quit: false,
            path: req.path.clone(),
            root_dir: req.root_dir.clone(),
            title: req.title.clone(),
            subtitle: req.subtitle.clone(),
            markdown: req.markdown.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct WorkspaceFileItem {
    rel: String,
    abs: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WebDocumentPayload {
    path: Option<String>,
    current_dir: Option<String>,
    root_dir: Option<String>,
    title: Option<String>,
    subtitle: Option<String>,
    markdown: String,
    files: Vec<WorkspaceFileItem>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsBridgeMessage {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    href: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    current_dir: Option<String>,
    #[serde(default)]
    root_dir: Option<String>,
    #[serde(default)]
    from_history: bool,
}

#[derive(Default)]
struct ReaderState {
    web_ready: bool,
    pending_request: Option<ReaderSocketCommand>,
    current_file: Option<PathBuf>,
    current_root: Option<PathBuf>,
    allowed_roots: Vec<PathBuf>,
    current_files: Vec<WorkspaceFileItem>,
    last_mtime_nanos: u128,
    last_size: u64,
}

static STATE: OnceLock<Mutex<ReaderState>> = OnceLock::new();

fn state_lock() -> std::sync::MutexGuard<'static, ReaderState> {
    STATE
        .get_or_init(|| Mutex::new(ReaderState::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(home.join(".config").join("loom"))
}

fn ensure_private_config_dir() -> Option<PathBuf> {
    let dir = config_dir()?;
    fs::create_dir_all(&dir).ok()?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    Some(dir)
}

fn reader_socket_path() -> Option<PathBuf> {
    Some(config_dir()?.join("reader.sock"))
}

fn send_socket_command(cmd: &ReaderSocketCommand) -> bool {
    let Some(sock_path) = reader_socket_path() else {
        return false;
    };
    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return false;
    };
    let timeout = Some(Duration::from_millis(300));
    let _ = stream.set_write_timeout(timeout);
    let _ = stream.set_read_timeout(timeout);

    let Ok(mut payload) = serde_json::to_vec(cmd) else {
        return false;
    };
    payload.push(b'\n');
    if stream.write_all(&payload).is_err() || stream.flush().is_err() {
        return false;
    }
    let mut ack = [0u8; 16];
    matches!(stream.read(&mut ack), Ok(n) if n > 0)
}

fn write_private_payload_file(dir: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..8u32 {
        let candidate = dir.join(format!("reader-open-{pid}-{nanos}-{attempt}.json"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(mut file) => {
                file.write_all(bytes)?;
                file.flush()?;
                return Ok(candidate);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create unique private reader payload file",
    ))
}

pub fn open_markdown_reader(request: &MarkdownReaderRequest) -> bool {
    if cfg!(test) {
        return false;
    }
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return false;
    }

    let cmd = ReaderSocketCommand::from(request);
    // Warm path: hand off directly to an already-running embedded reader window (~1ms).
    if send_socket_command(&cmd) {
        return true;
    }

    // Cold path: spawn ourselves (`loom __reader --payload ...`) detached.
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = ensure_private_config_dir() else {
        return false;
    };
    let Ok(bytes) = serde_json::to_vec(&cmd) else {
        return false;
    };
    let Ok(payload_path) = write_private_payload_file(&dir, &bytes) else {
        return false;
    };
    if Command::new(exe)
        .arg("__reader")
        .arg("--payload")
        .arg(&payload_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
    {
        true
    } else {
        let _ = fs::remove_file(&payload_path);
        false
    }
}

pub fn stop_markdown_reader() {
    if cfg!(test) {
        return;
    }
    let quit_cmd = ReaderSocketCommand {
        quit: true,
        path: None,
        root_dir: None,
        title: None,
        subtitle: None,
        markdown: None,
    };
    let _ = send_socket_command(&quit_cmd);
}

fn remove_socket_if_owned(sock_path: &Path, expected_id: Option<(u64, u64)>) {
    let Some((dev, ino)) = expected_id else {
        return;
    };
    if let Ok(meta) = fs::symlink_metadata(sock_path) {
        if meta.dev() == dev && meta.ino() == ino {
            let _ = fs::remove_file(sock_path);
        }
    }
}

pub fn run_markdown_reader_process(args: &[String]) -> io::Result<i32> {
    let initial = parse_args(args);

    if let Some(ref req) = initial {
        if send_socket_command(req) {
            return Ok(0);
        }
    }

    let Some(dir) = ensure_private_config_dir() else {
        return Err(io::Error::other("HOME is not set"));
    };
    let sock_path = dir.join("reader.sock");

    // Probe once more before removing a stale socket file so we never clobber a live peer.
    if sock_path.exists() {
        if UnixStream::connect(&sock_path).is_ok() {
            if let Some(ref req) = initial {
                let _ = send_socket_command(req);
            }
            return Ok(0);
        }
        let _ = fs::remove_file(&sock_path);
    }

    let listener = UnixListener::bind(&sock_path)?;
    if let Err(err) = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600)) {
        let _ = fs::remove_file(&sock_path);
        return Err(err);
    }
    let sock_id = fs::symlink_metadata(&sock_path)
        .ok()
        .map(|m| (m.dev(), m.ino()));

    {
        let mut st = state_lock();
        st.pending_request = initial;
    }

    // Background socket listener for warm single-instance handoffs & quit signals.
    let listener_sock = sock_path.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            handle_socket_client(stream, &listener_sock, sock_id);
        }
        remove_socket_if_owned(&listener_sock, sock_id);
    });

    // Lightweight file-change watcher (active only while window is visible).
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(450));
        // SAFETY: loom_reader_is_visible marshals to the main queue safely.
        if unsafe { loom_reader_is_visible() } == 0 {
            continue;
        }
        let reload_req = {
            let mut st = state_lock();
            let Some(path) = st.current_file.clone() else {
                continue;
            };
            // Verify the watched path still resolves inside the original authorized roots.
            let Some(verified) = path_within_roots(&path, &st.allowed_roots) else {
                continue;
            };
            let Some((mtime, size)) = file_stats(&verified) else {
                continue;
            };
            if mtime != st.last_mtime_nanos || size != st.last_size {
                st.last_mtime_nanos = mtime;
                st.last_size = size;
                Some(ReaderSocketCommand {
                    quit: false,
                    path: Some(verified.display().to_string()),
                    root_dir: st.current_root.as_ref().map(|p| p.display().to_string()),
                    title: None,
                    subtitle: None,
                    markdown: None,
                })
            } else {
                None
            }
        };
        if let Some(req) = reload_req {
            apply_open_request(req, true, true);
        }
    });

    let html_c = CString::new(READER_HTML)
        .map_err(|_| io::Error::other("reader HTML contains unexpected NUL byte"))?;
    // SAFETY: called on the OS main thread; HTML string outlives the AppKit event loop.
    unsafe {
        loom_reader_run(html_c.as_ptr(), on_js_message);
    }

    remove_socket_if_owned(&sock_path, sock_id);
    Ok(0)
}

fn parse_args(args: &[String]) -> Option<ReaderSocketCommand> {
    let mut payload_path: Option<String> = None;
    let mut file_path: Option<String> = None;
    let mut root_dir: Option<String> = None;
    let mut title: Option<String> = None;
    let mut subtitle: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--payload" => {
                payload_path = args.get(i + 1).cloned();
                i += 2;
            }
            "--file" => {
                file_path = args.get(i + 1).cloned();
                i += 2;
            }
            "--root" => {
                root_dir = args.get(i + 1).cloned();
                i += 2;
            }
            "--title" => {
                title = args.get(i + 1).cloned();
                i += 2;
            }
            "--subtitle" => {
                subtitle = args.get(i + 1).cloned();
                i += 2;
            }
            other if !other.starts_with('-') && file_path.is_none() => {
                file_path = Some(other.to_owned());
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    if let Some(p) = payload_path {
        let bytes = fs::read(&p).ok();
        // Clean up temporary handoff payload file promptly after reading.
        let _ = fs::remove_file(&p);
        if let Some(bytes) = bytes {
            if let Ok(cmd) = serde_json::from_slice::<ReaderSocketCommand>(&bytes) {
                return Some(cmd);
            }
        }
    }

    let file = file_path?;
    let abs_file = absolutize_path(Path::new(&file));
    let abs_root = root_dir.map(|r| absolutize_path(Path::new(&r)).display().to_string());
    Some(ReaderSocketCommand {
        quit: false,
        path: Some(abs_file.display().to_string()),
        root_dir: abs_root,
        title,
        subtitle,
        markdown: None,
    })
}

fn absolutize_path(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    fs::canonicalize(&joined).unwrap_or(joined)
}

fn is_markdown_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

fn path_within_roots(candidate: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let canon = fs::canonicalize(candidate).ok()?;
    if !canon.is_file() {
        return None;
    }
    for root in roots {
        let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if canon == canon_root || canon.starts_with(&canon_root) {
            return Some(canon);
        }
    }
    None
}

fn sync_allowed_roots_to_objc(roots: &[PathBuf]) {
    let joined = roots
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    if let Ok(cstr) = CString::new(joined) {
        // SAFETY: Objective-C copies and canonicalizes root paths immediately.
        unsafe {
            loom_reader_set_allowed_roots(cstr.as_ptr());
        }
    }
}

fn handle_socket_client(mut stream: UnixStream, sock_path: &Path, sock_id: Option<(u64, u64)>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.contains(&b'\n') || buf.len() > 4 * 1024 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
        buf.truncate(pos);
    }
    let Ok(cmd) = serde_json::from_slice::<ReaderSocketCommand>(&buf) else {
        return;
    };
    let _ = stream.write_all(b"ok\n");
    let _ = stream.flush();

    if cmd.quit {
        remove_socket_if_owned(sock_path, sock_id);
        // SAFETY: dispatches NSApp terminate on the main queue.
        unsafe {
            loom_reader_quit();
        }
        return;
    }

    apply_open_request(cmd, false, false);
}

extern "C" fn on_js_message(json_ptr: *const c_char) {
    if json_ptr.is_null() {
        return;
    }
    // SAFETY: Objective-C passes a valid NUL-terminated UTF-8 string for the duration of this call.
    let Ok(raw) = unsafe { CStr::from_ptr(json_ptr) }.to_str() else {
        return;
    };
    let Ok(msg) = serde_json::from_str::<JsBridgeMessage>(raw) else {
        return;
    };

    match msg.kind.as_str() {
        "ready" => {
            let pending = {
                let mut st = state_lock();
                st.web_ready = true;
                st.pending_request.take()
            };
            if let Some(req) = pending {
                apply_open_request(req, false, false);
            }
        }
        "openFile" => {
            if let Some(path) = msg.path {
                let (allowed_roots, current_root) = {
                    let st = state_lock();
                    (st.allowed_roots.clone(), st.current_root.clone())
                };
                if let Some(verified) = path_within_roots(Path::new(&path), &allowed_roots) {
                    if is_markdown_extension(&verified) {
                        apply_open_request(
                            ReaderSocketCommand {
                                quit: false,
                                path: Some(verified.display().to_string()),
                                root_dir: current_root.map(|p| p.display().to_string()),
                                title: None,
                                subtitle: None,
                                markdown: None,
                            },
                            msg.from_history,
                            false,
                        );
                        return;
                    }
                }
                show_toast("仅允许打开当前工作区内的 Markdown 文档");
            }
        }
        "openLink" => {
            if let Some(href) = msg.href {
                resolve_and_open_link(&href, msg.current_dir.as_deref(), msg.root_dir.as_deref());
            }
        }
        "openWikilink" => {
            if let Some(target) = msg.target {
                resolve_and_open_wikilink(
                    &target,
                    msg.current_dir.as_deref(),
                    msg.root_dir.as_deref(),
                );
            }
        }
        _ => {}
    }
}

fn eval_js(script: &str) {
    if let Ok(cstr) = CString::new(script) {
        // SAFETY: Objective-C copies the string before dispatching to main queue.
        unsafe {
            loom_reader_eval_js(cstr.as_ptr());
        }
    }
}

fn show_toast(message: &str) {
    if let Ok(encoded) = serde_json::to_string(message) {
        eval_js(&format!("window.loomShowToast({encoded});"));
    }
}

fn apply_open_request(req: ReaderSocketCommand, from_history: bool, preserve_scroll: bool) {
    {
        let mut st = state_lock();
        if !st.web_ready {
            st.pending_request = Some(req);
            // SAFETY: dispatches on main queue.
            unsafe {
                loom_reader_bring_to_front();
            }
            return;
        }
    }

    let resolved_path = req.path.as_deref().map(|p| absolutize_path(Path::new(p)));
    let current_dir = resolved_path
        .as_ref()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf);

    let title = req.title.clone().or_else(|| {
        resolved_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned)
    });

    let markdown = if let Some(md) = req.markdown {
        md
    } else if let Some(ref p) = resolved_path {
        read_markdown_file(p)
    } else {
        String::new()
    };

    let (root_dir, allowed_roots, files) = {
        let mut st = state_lock();
        if let Some(ref p) = resolved_path {
            st.current_file = Some(p.clone());
            if let Some((mtime, size)) = file_stats(p) {
                st.last_mtime_nanos = mtime;
                st.last_size = size;
            }
        } else {
            st.current_file = None;
            st.last_mtime_nanos = 0;
            st.last_size = 0;
        }

        let candidate_root = req
            .root_dir
            .as_deref()
            .map(|r| absolutize_path(Path::new(r)))
            .or_else(|| st.current_root.clone())
            .or_else(|| current_dir.clone());

        if let Some(ref root) = candidate_root {
            if !preserve_scroll
                || st.current_root.as_ref() != Some(root)
                || st.current_files.is_empty()
            {
                st.current_root = Some(root.clone());
                st.current_files = scan_markdown_files(root);
            }
        }

        let roots = if preserve_scroll {
            st.allowed_roots.clone()
        } else {
            let mut next_roots = Vec::new();
            if let Some(ref r) = st.current_root {
                next_roots.push(r.clone());
            }
            if let Some(ref d) = current_dir {
                if !next_roots.contains(d) {
                    next_roots.push(d.clone());
                }
            }
            st.allowed_roots = next_roots.clone();
            next_roots
        };

        (st.current_root.clone(), roots, st.current_files.clone())
    };

    // Update authorized roots in Objective-C BEFORE exposing the document to WebKit.
    sync_allowed_roots_to_objc(&allowed_roots);

    if let Some(ref t) = title {
        if let Ok(cstr) = CString::new(format!("{t} — Loom Reader")) {
            // SAFETY: Objective-C copies string before dispatching to main queue.
            unsafe {
                loom_reader_set_title(cstr.as_ptr());
            }
        }
    }

    let payload = WebDocumentPayload {
        path: resolved_path.map(|p| p.display().to_string()),
        current_dir: current_dir.map(|p| p.display().to_string()),
        root_dir: root_dir.map(|p| p.display().to_string()),
        title,
        subtitle: req.subtitle,
        markdown,
        files,
    };

    if let Ok(json_str) = serde_json::to_string(&payload) {
        let script = format!(
            "window.loomLoadDocument({json_str}, {{fromHistory:{from_history},preserveScroll:{preserve_scroll}}});"
        );
        eval_js(&script);
    }

    if !preserve_scroll {
        // SAFETY: dispatches on main queue.
        unsafe {
            loom_reader_bring_to_front();
        }
    }
}

fn read_markdown_file(path: &Path) -> String {
    let Ok(file) = fs::File::open(path) else {
        return format!(
            "> [!WARNING] 无法读取文件\n> `{}` 不存在或无权限读取。",
            path.display()
        );
    };
    let Ok(meta) = file.metadata() else {
        return format!("> [!WARNING] 无法读取文件元数据\n> `{}`。", path.display());
    };
    if !meta.is_file() {
        return format!(
            "> [!WARNING] 不支持的文件类型\n> `{}` 不是普通文本文件。",
            path.display()
        );
    }
    let mut buf = Vec::new();
    let limit = (MAX_READER_FILE_BYTES + 1) as u64;
    if let Err(err) = file.take(limit).read_to_end(&mut buf) {
        return format!("> [!WARNING] 读取文件失败\n> `{err}`");
    }
    let truncated = buf.len() > MAX_READER_FILE_BYTES;
    if truncated {
        buf.truncate(MAX_READER_FILE_BYTES);
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    if truncated {
        format!("{text}\n\n---\n> [!NOTE] 文件超过 2 MB，已截断显示。")
    } else {
        text
    }
}

fn file_stats(path: &Path) -> Option<(u128, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((mtime, meta.len()))
}

fn scan_markdown_files(root: &Path) -> Vec<WorkspaceFileItem> {
    let mut collected: Vec<(String, String, u128)> = Vec::new();
    walk_markdown_dir(root, root, 0, &mut collected);
    collected.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    collected
        .into_iter()
        .map(|(rel, abs, _)| WorkspaceFileItem { rel, abs })
        .collect()
}

fn walk_markdown_dir(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, String, u128)>) {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCAN_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCAN_FILES {
            break;
        }
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if matches!(
                name.as_str(),
                ".git"
                    | "node_modules"
                    | "target"
                    | ".next"
                    | "dist"
                    | "build"
                    | "vendor"
                    | ".build"
                    | "Pods"
                    | ".venv"
                    | "__pycache__"
                    | ".cache"
            ) {
                continue;
            }
            if name.starts_with('.') && name != ".local" {
                continue;
            }
            walk_markdown_dir(root, &path, depth + 1, out);
        } else if ft.is_file() {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".md") || lower.ends_with(".markdown") {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                let mtime = file_stats(&path).map(|(m, _)| m).unwrap_or(0);
                out.push((rel, path.display().to_string(), mtime));
            }
        }
    }
}

fn resolve_and_open_link(href: &str, current_dir: Option<&str>, root_dir: Option<&str>) {
    let cleaned = href
        .strip_prefix("file://")
        .unwrap_or(href)
        .split('#')
        .next()
        .unwrap_or(href);
    let (allowed_roots, trusted_root) = {
        let st = state_lock();
        (st.allowed_roots.clone(), st.current_root.clone())
    };
    let mut candidates = Vec::new();
    let raw = Path::new(cleaned);
    if raw.is_absolute() {
        candidates.push(raw.to_path_buf());
    } else {
        if let Some(cur) = current_dir.filter(|s| !s.is_empty()) {
            candidates.push(Path::new(cur).join(raw));
        }
        if let Some(root) = root_dir.filter(|s| !s.is_empty()) {
            candidates.push(Path::new(root).join(raw));
        }
    }
    for cand in candidates {
        let Some(verified) = path_within_roots(&cand, &allowed_roots) else {
            continue;
        };
        if is_markdown_extension(&verified) {
            apply_open_request(
                ReaderSocketCommand {
                    quit: false,
                    path: Some(verified.display().to_string()),
                    root_dir: trusted_root.map(|p| p.display().to_string()),
                    title: None,
                    subtitle: None,
                    markdown: None,
                },
                false,
                false,
            );
            return;
        }
        show_toast("安全策略：仅支持跳转工作区内的 Markdown 链接");
        return;
    }
    show_toast("未找到授权工作区内的目标文档");
}

fn resolve_and_open_wikilink(target: &str, current_dir: Option<&str>, root_dir: Option<&str>) {
    let cleaned = target.split('#').next().unwrap_or(target).trim();
    let with_ext = if cleaned.to_ascii_lowercase().ends_with(".md") {
        cleaned.to_owned()
    } else {
        format!("{cleaned}.md")
    };

    let (allowed_roots, trusted_root, current_files) = {
        let st = state_lock();
        (
            st.allowed_roots.clone(),
            st.current_root.clone(),
            st.current_files.clone(),
        )
    };

    let mut candidates = Vec::new();
    if let Some(cur) = current_dir.filter(|s| !s.is_empty()) {
        candidates.push(Path::new(cur).join(&with_ext));
    }
    if let Some(root) = root_dir.filter(|s| !s.is_empty()) {
        candidates.push(Path::new(root).join(&with_ext));
    }
    for cand in candidates {
        if let Some(verified) = path_within_roots(&cand, &allowed_roots) {
            if is_markdown_extension(&verified) {
                apply_open_request(
                    ReaderSocketCommand {
                        quit: false,
                        path: Some(verified.display().to_string()),
                        root_dir: trusted_root.map(|p| p.display().to_string()),
                        title: None,
                        subtitle: None,
                        markdown: None,
                    },
                    false,
                    false,
                );
                return;
            }
        }
    }

    let target_lower = with_ext.to_ascii_lowercase();
    let matched = current_files.iter().find_map(|item| {
        Path::new(&item.abs)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|name| name.eq_ignore_ascii_case(&target_lower))
            .map(|_| item.abs.clone())
    });
    if let Some(path) = matched {
        if let Some(verified) = path_within_roots(Path::new(&path), &allowed_roots) {
            apply_open_request(
                ReaderSocketCommand {
                    quit: false,
                    path: Some(verified.display().to_string()),
                    root_dir: trusted_root.map(|p| p.display().to_string()),
                    title: None,
                    subtitle: None,
                    markdown: None,
                },
                false,
                false,
            );
            return;
        }
    }

    show_toast(&format!("未找到笔记: {cleaned}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_within_roots_blocks_traversal_and_symlink_escapes() {
        let base = std::env::temp_dir().join(format!("loom-reader-sec-{}", std::process::id()));
        let workspace = base.join("ws");
        let outside = base.join("outside");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let inside_file = workspace.join("doc.md");
        let outside_file = outside.join("secret.md");
        fs::write(&inside_file, "# ok").unwrap();
        fs::write(&outside_file, "# secret").unwrap();

        let escape_link = workspace.join("escape.md");
        std::os::unix::fs::symlink(&outside_file, &escape_link).unwrap();

        let roots = vec![workspace.clone()];
        assert!(path_within_roots(&inside_file, &roots).is_some());
        assert!(path_within_roots(&outside_file, &roots).is_none());
        assert!(path_within_roots(&workspace.join("../outside/secret.md"), &roots).is_none());
        assert!(path_within_roots(&escape_link, &roots).is_none());

        let _ = fs::remove_dir_all(&base);
    }
}
