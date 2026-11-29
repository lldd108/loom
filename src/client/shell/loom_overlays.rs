use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};

use super::*;
use crate::api::schema::{
    AgentMessage, AgentStatus, MessageHistoryParams, MessageKind, MessageState, Method,
};

const MAX_MD_SCAN_DEPTH: usize = 4;
const MAX_MD_SCAN_FILES: usize = 300;
const MAX_MD_FILE_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone)]
pub(super) struct MarkdownFileEntry {
    pub(super) rel_path: String,
    pub(super) abs_path: PathBuf,
    pub(super) modified_secs: u64,
}

#[derive(Debug)]
pub(super) struct ClientTasksOverlay {
    pub(super) messages: Vec<AgentMessage>,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    pub(super) all_workspaces: bool,
    pub(super) selected: usize,
    pub(super) scroll: usize,
}

#[derive(Debug)]
pub(super) struct ClientMarkdownPickerOverlay {
    pub(super) root_dir: PathBuf,
    pub(super) files: Vec<MarkdownFileEntry>,
    pub(super) query: String,
    pub(super) selected: usize,
    pub(super) scroll: usize,
}

#[derive(Debug)]
pub(super) struct ClientMarkdownPreviewOverlay {
    pub(super) title: String,
    pub(super) subtitle: Option<String>,
    pub(super) body: String,
    pub(super) scroll: usize,
    pub(super) return_to: Option<Box<ClientShellOverlay>>,
    cache: Option<Box<MarkdownPreviewCache>>,
}

#[derive(Debug)]
struct MarkdownPreviewCache {
    width: u16,
    palette: Palette,
    lines: Vec<Line<'static>>,
}

impl ClientMarkdownPreviewOverlay {
    fn cached_lines(&self, width: u16, palette: &Palette) -> Option<&[Line<'static>]> {
        self.cache
            .as_ref()
            .filter(|cache| cache.width == width && &cache.palette == palette)
            .map(|cache| cache.lines.as_slice())
    }

    pub(super) fn prepare_cache(&mut self, viewport: Rect, palette: &Palette) {
        let Some((_, width)) = markdown_preview_layout(viewport) else {
            return;
        };
        if self.cached_lines(width, palette).is_none() {
            self.cache = Some(Box::new(MarkdownPreviewCache {
                width,
                palette: palette.clone(),
                lines: crate::ui::render_markdown_lines(&self.body, usize::from(width), palette),
            }));
        }
    }
}

#[derive(Clone)]
pub(super) struct TaskOverlayItem {
    pub(super) workspace_label: String,
    pub(super) pane_id: String,
    pub(super) agent_label: String,
    pub(super) status: AgentStatus,
    pub(super) unread_count: usize,
    pub(super) latest_task: Option<AgentMessage>,
    pub(super) latest_update: Option<AgentMessage>,
    pub(super) all_related: Vec<AgentMessage>,
}

impl ClientTasksOverlay {
    pub(super) fn items(&self, snapshot: &ClientShellSnapshot) -> Vec<TaskOverlayItem> {
        let focused_ws = snapshot.focused_workspace_id.as_deref();
        let ws_labels: HashMap<&str, &str> = snapshot
            .workspaces
            .iter()
            .map(|ws| (ws.workspace_id.as_str(), ws.label.as_str()))
            .collect();

        // Index messages by target pane_id and sender pane_id.
        let mut unread_by_pane: HashMap<&str, usize> = HashMap::new();
        let mut latest_task_by_pane: HashMap<&str, &AgentMessage> = HashMap::new();
        let mut latest_update_by_pane: HashMap<&str, &AgentMessage> = HashMap::new();
        let mut related_by_pane: HashMap<&str, Vec<AgentMessage>> = HashMap::new();

        for msg in &self.messages {
            let to_pane = msg.to_pane_id.as_str();
            if msg.state != MessageState::Read {
                *unread_by_pane.entry(to_pane).or_default() += 1;
            }
            if msg.kind == MessageKind::Task {
                latest_task_by_pane.insert(to_pane, msg);
            }
            if matches!(
                msg.kind,
                MessageKind::Report | MessageKind::Question | MessageKind::Reply
            ) {
                latest_update_by_pane.insert(to_pane, msg);
                if let Some(from_pane) = msg.from_pane_id.as_deref() {
                    latest_update_by_pane.insert(from_pane, msg);
                    related_by_pane
                        .entry(from_pane)
                        .or_default()
                        .push(msg.clone());
                }
            }
            related_by_pane
                .entry(to_pane)
                .or_default()
                .push(msg.clone());
        }

        let mut items: Vec<TaskOverlayItem> = snapshot
            .agents
            .iter()
            .filter(|agent| {
                self.all_workspaces || focused_ws.is_none_or(|ws| agent.workspace_id == ws)
            })
            .map(|agent| {
                let pane_id = agent.pane_id.as_str();
                let agent_label = agent
                    .name
                    .as_deref()
                    .or(agent.display_agent.as_deref())
                    .or(agent.agent.as_deref())
                    .unwrap_or(pane_id)
                    .to_owned();
                let workspace_label = ws_labels
                    .get(agent.workspace_id.as_str())
                    .copied()
                    .unwrap_or(agent.workspace_id.as_str())
                    .to_owned();
                TaskOverlayItem {
                    workspace_label,
                    pane_id: agent.pane_id.clone(),
                    agent_label,
                    status: agent.agent_status,
                    unread_count: unread_by_pane.get(pane_id).copied().unwrap_or(0),
                    latest_task: latest_task_by_pane.get(pane_id).copied().cloned(),
                    latest_update: latest_update_by_pane.get(pane_id).copied().cloned(),
                    all_related: related_by_pane.remove(pane_id).unwrap_or_default(),
                }
            })
            .collect();

        // Sort: agents with active tasks or unread first, then by status priority.
        items.sort_by_key(|item| {
            let has_task = item.latest_task.is_some() || item.unread_count > 0;
            let status_rank = match item.status {
                AgentStatus::Blocked => 0u8,
                AgentStatus::Working => 1,
                AgentStatus::Done => 2,
                AgentStatus::Idle => 3,
                AgentStatus::Unknown => 4,
            };
            (std::cmp::Reverse(has_task), status_rank)
        });
        items
    }
}

impl ClientMarkdownPickerOverlay {
    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        let q = self.query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (0..self.files.len()).collect();
        }
        self.files
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.rel_path.to_ascii_lowercase().contains(&q))
            .map(|(idx, _)| idx)
            .collect()
    }
}

impl ClientShellState {
    pub(super) fn open_tasks_overlay(&mut self, outcome: &mut ClientShellInput) {
        self.chrome_drag = None;
        self.clear_link_hover();
        self.overlay = Some(ClientShellOverlay::Tasks(ClientTasksOverlay {
            messages: Vec::new(),
            loading: true,
            error: None,
            all_workspaces: false,
            selected: 0,
            scroll: 0,
        }));
        self.request_tasks_overlay_refresh(outcome);
        outcome.repaint = true;
    }

    pub(super) fn request_tasks_overlay_refresh(&mut self, outcome: &mut ClientShellInput) {
        if let Some(ClientShellOverlay::Tasks(tasks)) = self.overlay.as_mut() {
            tasks.loading = true;
            tasks.error = None;
        }
        let focused_pane = self.focused_pane_id();
        let focused_ws = self
            .snapshot
            .as_deref()
            .and_then(|s| s.focused_workspace_id.clone());
        self.push_endpoint_method_with_kind(
            Method::MessageHistory(MessageHistoryParams {
                workspace: None,
                all_workspaces: true,
                with_agent: None,
                reply_to: None,
                limit: Some(200),
                caller_pane_id: focused_pane,
                caller_workspace_id: focused_ws,
            }),
            PendingEndpointKind::TasksOverlayFetch,
            outcome,
        );
    }

    pub(super) fn complete_tasks_overlay_fetch(
        &mut self,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let Some(ClientShellOverlay::Tasks(tasks)) = self.overlay.as_mut() else {
            return (false, Vec::new());
        };
        tasks.loading = false;
        match result {
            Ok(crate::api::schema::ResponseResult::MessageList { messages }) => {
                tasks.messages = messages;
                tasks.error = None;
            }
            Ok(_) => {
                tasks.error = Some("服务端返回了意外的任务列表格式".to_owned());
            }
            Err(err) => {
                tasks.error = Some(err.message);
            }
        }
        (true, Vec::new())
    }

    pub(super) fn open_markdown_picker(&mut self, outcome: &mut ClientShellInput) {
        self.chrome_drag = None;
        self.clear_link_hover();
        let root_dir = self
            .current_workspace_root_dir()
            .unwrap_or_else(|| PathBuf::from("."));
        let files = scan_markdown_files(&root_dir);
        self.overlay = Some(ClientShellOverlay::MarkdownPicker(
            ClientMarkdownPickerOverlay {
                root_dir,
                files,
                query: String::new(),
                selected: 0,
                scroll: 0,
            },
        ));
        outcome.repaint = true;
    }

    pub(super) fn open_markdown_file(
        &mut self,
        path: &Path,
        root_dir: Option<PathBuf>,
        return_to: Option<Box<ClientShellOverlay>>,
        prefer_tui: bool,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        if !prefer_tui {
            let effective_root = root_dir.or_else(|| self.current_workspace_root_dir());
            let request = crate::platform::MarkdownReaderRequest {
                path: Some(path.display().to_string()),
                root_dir: effective_root.map(|p| p.display().to_string()),
                title: None,
                subtitle: None,
                markdown: None,
            };
            if crate::platform::open_markdown_reader(&request) {
                self.chrome_drag = None;
                self.clear_link_hover();
                self.overlay = None;
                outcome.repaint = true;
                return true;
            }
        }
        self.open_markdown_file_preview(path, return_to, outcome)
    }

    pub(super) fn open_markdown_file_preview(
        &mut self,
        path: &Path,
        return_to: Option<Box<ClientShellOverlay>>,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let body = if meta.len() > MAX_MD_FILE_BYTES {
            match std::fs::read(path) {
                Ok(bytes) => {
                    let slice = &bytes[..bytes.len().min(MAX_MD_FILE_BYTES as usize)];
                    format!(
                        "{}\n\n---\n*(文件超过 512 KB，已截断显示)*",
                        String::from_utf8_lossy(slice)
                    )
                }
                Err(err) => format!("读取文件失败：{err}"),
            }
        } else {
            match std::fs::read_to_string(path) {
                Ok(text) => text,
                Err(err) => format!("读取文件失败：{err}"),
            }
        };
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Markdown 预览")
            .to_owned();
        let subtitle = Some(path.display().to_string());
        self.chrome_drag = None;
        self.clear_link_hover();
        self.overlay = Some(ClientShellOverlay::MarkdownPreview(
            ClientMarkdownPreviewOverlay {
                title,
                subtitle,
                body,
                scroll: 0,
                return_to,
                cache: None,
            },
        ));
        outcome.repaint = true;
        true
    }

    pub(super) fn try_open_md_path_at_pane_click(
        &mut self,
        pane_id: &str,
        col: u16,
        row: u16,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(candidate) = self.extract_md_candidate_at_pane(pane_id, col, row) else {
            return false;
        };
        let Some(resolved) = self.resolve_md_candidate_path(pane_id, &candidate) else {
            return false;
        };
        self.open_markdown_file(&resolved, None, None, false, outcome)
    }

    fn extract_md_candidate_at_pane(&self, pane_id: &str, col: u16, row: u16) -> Option<String> {
        let surface = self.pane_surface.as_ref()?;
        let pane = surface.panes.iter().find(|p| p.pane_id == pane_id)?;
        let rect = pane.inner_rect;
        if row >= rect.height || col >= rect.width {
            return None;
        }

        // First check explicit OSC 8 file:// hyperlink pointing to a .md file.
        let abs_x = usize::from(rect.x) + usize::from(col);
        let abs_y = usize::from(rect.y) + usize::from(row);
        let frame_w = usize::from(surface.frame.width);
        let frame_h = usize::from(surface.frame.height);
        if abs_x < frame_w && abs_y < frame_h {
            if let Some(cell) = surface.frame.cells.get(abs_y * frame_w + abs_x) {
                if let Some(h_idx) = cell.hyperlink {
                    if let Some(uri) = surface.frame.hyperlinks.get(h_idx as usize) {
                        if let Some(path_part) = extract_md_path_from_uri(uri) {
                            return Some(path_part);
                        }
                    }
                }
            }
        }

        // Otherwise reconstruct the rendered row text and extract the token under `col`.
        if abs_y >= frame_h {
            return None;
        }
        let mut line = String::new();
        let mut byte_at_col: Option<usize> = None;
        for c in 0..rect.width {
            let x = usize::from(rect.x) + usize::from(c);
            if x >= frame_w {
                break;
            }
            if c == col {
                byte_at_col = Some(line.len());
            }
            if let Some(cell) = surface.frame.cells.get(abs_y * frame_w + x) {
                let sym = cell.symbol.as_str();
                if sym.is_empty() {
                    line.push(' ');
                } else {
                    line.push_str(sym);
                }
            } else {
                line.push(' ');
            }
        }
        let target_byte = byte_at_col?;
        extract_md_token_around(&line, target_byte)
    }

    fn resolve_md_candidate_path(&self, pane_id: &str, candidate: &str) -> Option<PathBuf> {
        let cleaned = candidate
            .split('#')
            .next()
            .unwrap_or(candidate)
            .split(':')
            .next()
            .unwrap_or(candidate)
            .trim();
        if cleaned.is_empty() {
            return None;
        }
        let raw_path = if let Some(rest) = cleaned.strip_prefix("~/") {
            let home = std::env::var_os("HOME")?;
            PathBuf::from(home).join(rest)
        } else {
            PathBuf::from(cleaned)
        };
        if raw_path.is_absolute() {
            return raw_path.is_file().then_some(raw_path);
        }

        let mut base_dirs = Vec::new();
        if let Some(snapshot) = self.snapshot.as_deref() {
            if let Some(pane) = snapshot.panes.iter().find(|p| p.pane_id == pane_id) {
                if let Some(fg) = pane.foreground_cwd.as_deref() {
                    base_dirs.push(PathBuf::from(fg));
                }
                if let Some(cwd) = pane.cwd.as_deref() {
                    base_dirs.push(PathBuf::from(cwd));
                }
                if let Some(ws) = snapshot
                    .workspaces
                    .iter()
                    .find(|w| w.workspace_id == pane.workspace_id)
                {
                    base_dirs.push(PathBuf::from(&ws.new_workspace_cwd));
                }
            }
        }
        for base in base_dirs {
            let joined = base.join(&raw_path);
            if joined.is_file() {
                return Some(joined);
            }
        }
        None
    }

    fn current_workspace_root_dir(&self) -> Option<PathBuf> {
        let snapshot = self.snapshot.as_deref()?;
        if let Some(pane_id) = snapshot.focused_pane_id.as_deref() {
            if let Some(pane) = snapshot.panes.iter().find(|p| p.pane_id == pane_id) {
                if let Some(fg) = pane.foreground_cwd.as_deref() {
                    let p = PathBuf::from(fg);
                    if p.is_dir() {
                        return Some(p);
                    }
                }
                if let Some(cwd) = pane.cwd.as_deref() {
                    let p = PathBuf::from(cwd);
                    if p.is_dir() {
                        return Some(p);
                    }
                }
            }
        }
        if let Some(ws_id) = snapshot.focused_workspace_id.as_deref() {
            if let Some(ws) = snapshot.workspaces.iter().find(|w| w.workspace_id == ws_id) {
                let p = PathBuf::from(&ws.new_workspace_cwd);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
        None
    }

    pub(super) fn route_loom_overlay_text(&mut self, text: &str) -> bool {
        if let Some(ClientShellOverlay::MarkdownPicker(picker)) = self.overlay.as_mut() {
            let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
            if filtered.is_empty() {
                return false;
            }
            picker.query.push_str(&filtered);
            picker.selected = 0;
            picker.scroll = 0;
            return true;
        }
        false
    }

    pub(super) fn route_loom_overlay_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        match self.overlay.as_ref() {
            Some(ClientShellOverlay::Tasks(_)) => {
                self.handle_tasks_overlay_key(key, outcome);
                true
            }
            Some(ClientShellOverlay::MarkdownPicker(_)) => {
                self.handle_markdown_picker_key(key, outcome);
                true
            }
            Some(ClientShellOverlay::MarkdownPreview(_)) => {
                self.handle_markdown_preview_key(key, outcome);
                true
            }
            _ => false,
        }
    }

    fn handle_tasks_overlay_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let items = match (self.overlay.as_ref(), self.snapshot.as_deref()) {
            (Some(ClientShellOverlay::Tasks(tasks)), Some(snapshot)) => tasks.items(snapshot),
            _ => Vec::new(),
        };
        let count = items.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = None;
                outcome.repaint = true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(ClientShellOverlay::Tasks(tasks)) = self.overlay.as_mut() {
                    tasks.selected = tasks.selected.saturating_sub(1);
                }
                outcome.repaint = true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(ClientShellOverlay::Tasks(tasks)) = self.overlay.as_mut() {
                    if count > 0 {
                        tasks.selected = (tasks.selected + 1).min(count - 1);
                    }
                }
                outcome.repaint = true;
            }
            KeyCode::Char('a') => {
                if let Some(ClientShellOverlay::Tasks(tasks)) = self.overlay.as_mut() {
                    tasks.all_workspaces = !tasks.all_workspaces;
                    tasks.selected = 0;
                    tasks.scroll = 0;
                }
                outcome.repaint = true;
            }
            KeyCode::Char('r') => {
                self.request_tasks_overlay_refresh(outcome);
                outcome.repaint = true;
            }
            KeyCode::Enter => {
                let selected_idx = match self.overlay.as_ref() {
                    Some(ClientShellOverlay::Tasks(tasks)) => tasks.selected,
                    _ => 0,
                };
                if let Some(item) = items.get(selected_idx) {
                    let pane_id = item.pane_id.clone();
                    self.overlay = None;
                    self.focus_agent_pane(pane_id, outcome);
                    outcome.repaint = true;
                }
            }
            KeyCode::Char(' ') | KeyCode::Char('v') => {
                let selected_idx = match self.overlay.as_ref() {
                    Some(ClientShellOverlay::Tasks(tasks)) => tasks.selected,
                    _ => 0,
                };
                if let Some(item) = items.get(selected_idx) {
                    let md = format_task_item_markdown(item);
                    let title = format!("{} · 任务详情", item.agent_label);
                    let subtitle = Some(format!(
                        "{} [{}]",
                        item.workspace_label,
                        status_zh(item.status)
                    ));
                    let request = crate::platform::MarkdownReaderRequest {
                        path: None,
                        root_dir: self
                            .current_workspace_root_dir()
                            .map(|p| p.display().to_string()),
                        title: Some(title.clone()),
                        subtitle: subtitle.clone(),
                        markdown: Some(md.clone()),
                    };
                    if crate::platform::open_markdown_reader(&request) {
                        outcome.repaint = true;
                        return;
                    }
                    let previous = self.overlay.take().map(Box::new);
                    self.overlay = Some(ClientShellOverlay::MarkdownPreview(
                        ClientMarkdownPreviewOverlay {
                            title,
                            subtitle,
                            body: md,
                            scroll: 0,
                            return_to: previous,
                            cache: None,
                        },
                    ));
                    outcome.repaint = true;
                }
            }
            _ => {}
        }
    }

    fn handle_markdown_picker_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let filtered = match self.overlay.as_ref() {
            Some(ClientShellOverlay::MarkdownPicker(picker)) => picker.filtered_indices(),
            _ => Vec::new(),
        };
        let count = filtered.len();
        match key.code {
            KeyCode::Esc => {
                self.overlay = None;
                outcome.repaint = true;
            }
            KeyCode::Up => {
                if let Some(ClientShellOverlay::MarkdownPicker(picker)) = self.overlay.as_mut() {
                    picker.selected = picker.selected.saturating_sub(1);
                }
                outcome.repaint = true;
            }
            KeyCode::Down => {
                if let Some(ClientShellOverlay::MarkdownPicker(picker)) = self.overlay.as_mut() {
                    if count > 0 {
                        picker.selected = (picker.selected + 1).min(count - 1);
                    }
                }
                outcome.repaint = true;
            }
            KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(ClientShellOverlay::MarkdownPicker(picker)) = self.overlay.as_mut() {
                    picker.selected = picker.selected.saturating_sub(1);
                }
                outcome.repaint = true;
            }
            KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(ClientShellOverlay::MarkdownPicker(picker)) = self.overlay.as_mut() {
                    if count > 0 {
                        picker.selected = (picker.selected + 1).min(count - 1);
                    }
                }
                outcome.repaint = true;
            }
            KeyCode::Backspace => {
                if let Some(ClientShellOverlay::MarkdownPicker(picker)) = self.overlay.as_mut() {
                    picker.query.pop();
                    picker.selected = 0;
                    picker.scroll = 0;
                }
                outcome.repaint = true;
            }
            KeyCode::Enter => {
                let target = match self.overlay.as_ref() {
                    Some(ClientShellOverlay::MarkdownPicker(picker)) => filtered
                        .get(picker.selected)
                        .and_then(|&idx| picker.files.get(idx))
                        .map(|entry| (entry.abs_path.clone(), picker.root_dir.clone())),
                    _ => None,
                };
                if let Some((path, root_dir)) = target {
                    let previous = self.overlay.take().map(Box::new);
                    if !self.open_markdown_file(&path, Some(root_dir), previous, false, outcome) {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                }
            }
            KeyCode::Char('t') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let target = match self.overlay.as_ref() {
                    Some(ClientShellOverlay::MarkdownPicker(picker)) => filtered
                        .get(picker.selected)
                        .and_then(|&idx| picker.files.get(idx))
                        .map(|entry| (entry.abs_path.clone(), picker.root_dir.clone())),
                    _ => None,
                };
                if let Some((path, root_dir)) = target {
                    let previous = self.overlay.take().map(Box::new);
                    if !self.open_markdown_file(&path, Some(root_dir), previous, true, outcome) {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                }
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if let Some(ClientShellOverlay::MarkdownPicker(picker)) = self.overlay.as_mut() {
                    picker.query.push(ch);
                    picker.selected = 0;
                    picker.scroll = 0;
                }
                outcome.repaint = true;
            }
            _ => {}
        }
    }

    fn handle_markdown_preview_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let max_scroll = self.hits.loom_max_scroll;
        let page = self.hits.loom_popup.height.saturating_sub(6).max(8) as usize;
        match key.code {
            KeyCode::Esc => {
                let back = match self.overlay.take() {
                    Some(ClientShellOverlay::MarkdownPreview(preview)) => preview.return_to,
                    _ => None,
                };
                self.overlay = back.map(|b| *b);
                outcome.repaint = true;
            }
            KeyCode::Char('q') => {
                self.overlay = None;
                outcome.repaint = true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = (p.scroll + 1).min(max_scroll);
                }
                outcome.repaint = true;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = p.scroll.saturating_sub(1);
                }
                outcome.repaint = true;
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = (p.scroll + page).min(max_scroll);
                }
                outcome.repaint = true;
            }
            KeyCode::PageUp | KeyCode::Char('b') => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = p.scroll.saturating_sub(page);
                }
                outcome.repaint = true;
            }
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = (p.scroll + (page / 2).max(4)).min(max_scroll);
                }
                outcome.repaint = true;
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = p.scroll.saturating_sub((page / 2).max(4));
                }
                outcome.repaint = true;
            }
            KeyCode::Home | KeyCode::Char('g') => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = 0;
                }
                outcome.repaint = true;
            }
            KeyCode::End | KeyCode::Char('G') => {
                if let Some(ClientShellOverlay::MarkdownPreview(p)) = self.overlay.as_mut() {
                    p.scroll = max_scroll;
                }
                outcome.repaint = true;
            }
            _ => {}
        }
    }

    pub(super) fn route_loom_overlay_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(
            self.overlay,
            Some(
                ClientShellOverlay::Tasks(_)
                    | ClientShellOverlay::MarkdownPicker(_)
                    | ClientShellOverlay::MarkdownPreview(_)
            )
        ) {
            return false;
        }
        let point = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                let step = self.config.mouse_scroll_lines.max(1);
                match self.overlay.as_mut() {
                    Some(ClientShellOverlay::MarkdownPreview(p)) => {
                        p.scroll = p.scroll.saturating_sub(step);
                    }
                    Some(ClientShellOverlay::Tasks(t)) => {
                        t.selected = t.selected.saturating_sub(1);
                    }
                    Some(ClientShellOverlay::MarkdownPicker(p)) => {
                        p.selected = p.selected.saturating_sub(1);
                    }
                    _ => {}
                }
                outcome.repaint = true;
            }
            MouseEventKind::ScrollDown => {
                let step = self.config.mouse_scroll_lines.max(1);
                let max_scroll = self.hits.loom_max_scroll;
                match self.overlay.as_mut() {
                    Some(ClientShellOverlay::MarkdownPreview(p)) => {
                        p.scroll = (p.scroll + step).min(max_scroll);
                    }
                    Some(ClientShellOverlay::Tasks(t)) => {
                        let count = self.hits.loom_rows.len();
                        if count > 0 {
                            t.selected = (t.selected + 1).min(t.selected + 1);
                        }
                        if let Some(snapshot) = self.snapshot.as_deref() {
                            let total = t.items(snapshot).len();
                            if total > 0 {
                                t.selected = t.selected.min(total - 1);
                            }
                        }
                    }
                    Some(ClientShellOverlay::MarkdownPicker(p)) => {
                        let total = p.filtered_indices().len();
                        if total > 0 {
                            p.selected = (p.selected + 1).min(total - 1);
                        }
                    }
                    _ => {}
                }
                outcome.repaint = true;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if super::contains(self.hits.loom_close, point)
                    || (!self.hits.loom_popup.is_empty()
                        && !super::contains(self.hits.loom_popup, point))
                {
                    let back = match self.overlay.take() {
                        Some(ClientShellOverlay::MarkdownPreview(preview)) => preview.return_to,
                        _ => None,
                    };
                    self.overlay = back.map(|b| *b);
                    outcome.repaint = true;
                    return true;
                }
                if let Some((_, row_idx)) = self
                    .hits
                    .loom_rows
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                    .copied()
                {
                    match self.overlay.as_mut() {
                        Some(ClientShellOverlay::Tasks(t)) => {
                            if t.selected == row_idx {
                                // Second click opens markdown preview for that task item.
                                let item = self
                                    .snapshot
                                    .as_deref()
                                    .and_then(|s| t.items(s).into_iter().nth(row_idx));
                                if let Some(item) = item {
                                    let md = format_task_item_markdown(&item);
                                    let title = format!("{} · 任务详情", item.agent_label);
                                    let subtitle = Some(format!(
                                        "{} [{}]",
                                        item.workspace_label,
                                        status_zh(item.status)
                                    ));
                                    let request = crate::platform::MarkdownReaderRequest {
                                        path: None,
                                        root_dir: self
                                            .current_workspace_root_dir()
                                            .map(|p| p.display().to_string()),
                                        title: Some(title.clone()),
                                        subtitle: subtitle.clone(),
                                        markdown: Some(md.clone()),
                                    };
                                    if !crate::platform::open_markdown_reader(&request) {
                                        let previous = self.overlay.take().map(Box::new);
                                        self.overlay = Some(ClientShellOverlay::MarkdownPreview(
                                            ClientMarkdownPreviewOverlay {
                                                title,
                                                subtitle,
                                                body: md,
                                                scroll: 0,
                                                return_to: previous,
                                                cache: None,
                                            },
                                        ));
                                    }
                                }
                            } else {
                                t.selected = row_idx;
                            }
                            outcome.repaint = true;
                        }
                        Some(ClientShellOverlay::MarkdownPicker(p)) => {
                            let target = p
                                .filtered_indices()
                                .get(row_idx)
                                .and_then(|&idx| p.files.get(idx))
                                .map(|entry| (entry.abs_path.clone(), p.root_dir.clone()));
                            p.selected = row_idx;
                            if let Some((path, root_dir)) = target {
                                let previous = self.overlay.take().map(Box::new);
                                self.open_markdown_file(
                                    &path,
                                    Some(root_dir),
                                    previous,
                                    false,
                                    outcome,
                                );
                            }
                            outcome.repaint = true;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn focus_agent_pane(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        self.push_endpoint_method(
            Method::AgentFocus(crate::api::schema::AgentTarget { target: pane_id }),
            outcome,
        );
    }
}

pub(super) fn render_tasks_overlay(
    buffer: &mut Buffer,
    tasks: &ClientTasksOverlay,
    snapshot: &ClientShellSnapshot,
    palette: &Palette,
) -> Option<super::render::OverlayRender> {
    let area = centered_rect(buffer.area, 92, 26)?;
    let inner = draw_modal_panel(buffer, area, palette.accent, palette.panel_bg)?;
    if inner.width < 28 || inner.height < 8 {
        return None;
    }

    let scope_tag = if tasks.all_workspaces {
        "全部 Workspace"
    } else {
        "当前 Workspace"
    };
    let header_title = format!(" 任务总览 · {scope_tag}");
    super::render::put_text(
        buffer,
        inner.x,
        inner.y,
        inner.width.saturating_sub(14),
        &header_title,
        Style::default()
            .fg(palette.text)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let close = Rect::new(inner.right().saturating_sub(11), inner.y, 11, 1);
    draw_modal_button(
        buffer,
        close,
        " esc 关闭 ",
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD),
    );

    // Divider
    let divider_y = inner.y + 1;
    super::render::put_text(
        buffer,
        inner.x,
        divider_y,
        inner.width,
        &"─".repeat(inner.width as usize),
        Style::default().fg(palette.surface1).bg(palette.panel_bg),
    );

    let footer_y = inner.bottom().saturating_sub(1);
    let body = Rect::new(
        inner.x,
        inner.y + 2,
        inner.width,
        inner.height.saturating_sub(3),
    );

    let items = tasks.items(snapshot);
    let mut row_hits = Vec::new();
    let mut max_scroll = 0usize;

    if tasks.loading && items.is_empty() {
        super::render::put_text(
            buffer,
            body.x + 1,
            body.y,
            body.width.saturating_sub(2),
            "正在加载任务列表...",
            Style::default().fg(palette.overlay1).bg(palette.panel_bg),
        );
    } else if let Some(err) = tasks.error.as_deref() {
        super::render::put_text(
            buffer,
            body.x + 1,
            body.y,
            body.width.saturating_sub(2),
            &format!("加载失败: {err}"),
            Style::default().fg(palette.red).bg(palette.panel_bg),
        );
    } else if items.is_empty() {
        super::render::put_text(
            buffer,
            body.x + 1,
            body.y,
            body.width.saturating_sub(2),
            "当前没有运行中的 Agent 或任务（按 a 可切换全部 Workspace）",
            Style::default().fg(palette.overlay0).bg(palette.panel_bg),
        );
    } else {
        // Each item takes 2 rows (1: status/agent/workspace/unread, 2: task/report summary)
        let visible_slots = (body.height / 2).max(1) as usize;
        let selected = tasks.selected.min(items.len().saturating_sub(1));
        let scroll = if selected < tasks.scroll {
            selected
        } else if selected >= tasks.scroll + visible_slots {
            selected + 1 - visible_slots
        } else {
            tasks.scroll
        };
        max_scroll = items.len().saturating_sub(visible_slots);

        let mut y = body.y;
        for (idx, item) in items.iter().enumerate().skip(scroll) {
            if y + 1 >= body.bottom() {
                break;
            }
            let row_rect = Rect::new(body.x, y, body.width, 2);
            let is_selected = idx == selected;
            let row_bg = if is_selected {
                palette.active_row_bg
            } else {
                palette.panel_bg
            };
            buffer.set_style(row_rect, Style::default().bg(row_bg));

            // Line 1: marker + dot + agent + workspace + status + unread
            let dot_color = super::status_color(item.status, palette);
            let dot = match item.status {
                AgentStatus::Blocked | AgentStatus::Working | AgentStatus::Done => "●",
                AgentStatus::Idle => "○",
                AgentStatus::Unknown => "·",
            };
            let mut line1_spans = vec![
                Span::styled(
                    if is_selected { " ▸ " } else { "   " },
                    Style::default()
                        .fg(palette.accent)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{dot} "), Style::default().fg(dot_color).bg(row_bg)),
                Span::styled(
                    item.agent_label.clone(),
                    Style::default()
                        .fg(palette.text)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  [{}]", status_zh(item.status)),
                    Style::default().fg(dot_color).bg(row_bg),
                ),
            ];
            if tasks.all_workspaces {
                line1_spans.push(Span::styled(
                    format!("  ◆ {}", item.workspace_label),
                    Style::default().fg(palette.overlay1).bg(row_bg),
                ));
            }
            if item.unread_count > 0 {
                line1_spans.push(Span::styled(
                    format!("  ●未读 {}", item.unread_count),
                    Style::default()
                        .fg(palette.accent)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            Paragraph::new(Line::from(line1_spans))
                .render(Rect::new(body.x, y, body.width, 1), buffer);

            // Line 2: task title + latest report/question summary
            let mut summary_parts = Vec::new();
            if let Some(task) = item.latest_task.as_ref() {
                let label = task.title.as_deref().unwrap_or(task.body.as_str());
                summary_parts.push(format!("任务 #{}: {}", task.id, compact_one_line(label)));
            }
            if let Some(upd) = item.latest_update.as_ref() {
                let label = upd.title.as_deref().unwrap_or(upd.body.as_str());
                let kind_zh = match upd.kind {
                    MessageKind::Question => "提问",
                    MessageKind::Reply => "回复",
                    _ => "汇报",
                };
                summary_parts.push(format!(
                    "{kind_zh} #{}: {}",
                    upd.id,
                    compact_one_line(label)
                ));
            }
            let detail = if summary_parts.is_empty() {
                "暂无派发任务".to_owned()
            } else {
                summary_parts.join("  |  ")
            };
            let avail = body.width.saturating_sub(6) as usize;
            let fitted = crate::ui::truncate_end(&detail, avail);
            super::render::put_text(
                buffer,
                body.x + 5,
                y + 1,
                body.width.saturating_sub(6),
                &fitted,
                Style::default().fg(palette.subtext0).bg(row_bg),
            );

            row_hits.push((row_rect, idx));
            y += 2;
        }
    }

    let footer = if tasks.loading {
        " 正在刷新… · esc 关闭"
    } else {
        " ↑↓/j/k 选择 · enter 跳转 Agent · space/v 预览详情 · a 切换范围 · r 刷新 · esc 关闭"
    };
    super::render::put_text(
        buffer,
        inner.x,
        footer_y,
        inner.width,
        &crate::ui::truncate_end(footer, inner.width as usize),
        Style::default().fg(palette.overlay0).bg(palette.panel_bg),
    );

    Some(super::render::OverlayRender {
        area,
        loom_popup: area,
        loom_close: close,
        loom_rows: row_hits,
        loom_max_scroll: max_scroll,
        ..super::render::OverlayRender::default()
    })
}

pub(super) fn render_markdown_picker_overlay(
    buffer: &mut Buffer,
    picker: &ClientMarkdownPickerOverlay,
    palette: &Palette,
) -> Option<super::render::OverlayRender> {
    let area = centered_rect(buffer.area, 84, 24)?;
    let inner = draw_modal_panel(buffer, area, palette.accent, palette.panel_bg)?;
    if inner.width < 28 || inner.height < 8 {
        return None;
    }

    let header = format!(" 预览 Markdown ({} 个文件)", picker.files.len());
    super::render::put_text(
        buffer,
        inner.x,
        inner.y,
        inner.width.saturating_sub(12),
        &header,
        Style::default()
            .fg(palette.text)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    let close = Rect::new(inner.right().saturating_sub(11), inner.y, 11, 1);
    draw_modal_button(
        buffer,
        close,
        " esc 关闭 ",
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD),
    );

    // Search box row
    let search_y = inner.y + 1;
    let search_rect = Rect::new(inner.x, search_y, inner.width, 1);
    buffer.set_style(search_rect, Style::default().bg(palette.surface0));
    let search_text = if picker.query.is_empty() {
        " / 输入关键字过滤 .md 文件…".to_owned()
    } else {
        format!(" / {}", picker.query)
    };
    super::render::put_text(
        buffer,
        search_rect.x,
        search_rect.y,
        search_rect.width,
        &crate::ui::truncate_end(&search_text, search_rect.width as usize),
        Style::default()
            .fg(if picker.query.is_empty() {
                palette.overlay0
            } else {
                palette.text
            })
            .bg(palette.surface0),
    );

    let footer_y = inner.bottom().saturating_sub(1);
    let body = Rect::new(
        inner.x,
        inner.y + 3,
        inner.width,
        inner.height.saturating_sub(4),
    );

    let filtered = picker.filtered_indices();
    let mut row_hits = Vec::new();
    let mut max_scroll = 0usize;

    if filtered.is_empty() {
        let msg = if picker.files.is_empty() {
            format!("未在 {} 下找到 .md 文件", picker.root_dir.display())
        } else {
            "没有匹配的 .md 文件".to_owned()
        };
        super::render::put_text(
            buffer,
            body.x + 1,
            body.y,
            body.width.saturating_sub(2),
            &crate::ui::truncate_end(&msg, body.width.saturating_sub(2) as usize),
            Style::default().fg(palette.overlay0).bg(palette.panel_bg),
        );
    } else {
        let visible = body.height as usize;
        let selected = picker.selected.min(filtered.len().saturating_sub(1));
        let scroll = if selected < picker.scroll {
            selected
        } else if selected >= picker.scroll + visible {
            selected + 1 - visible
        } else {
            picker.scroll
        };
        max_scroll = filtered.len().saturating_sub(visible);

        for (offset, &file_idx) in filtered.iter().skip(scroll).take(visible).enumerate() {
            let y = body.y + offset as u16;
            let row_rect = Rect::new(body.x, y, body.width, 1);
            let is_selected = scroll + offset == selected;
            let row_bg = if is_selected {
                palette.active_row_bg
            } else {
                palette.panel_bg
            };
            buffer.set_style(row_rect, Style::default().bg(row_bg));
            if let Some(entry) = picker.files.get(file_idx) {
                let prefix = if is_selected { " ▸ " } else { "   " };
                let avail = body.width.saturating_sub(4) as usize;
                let label = crate::ui::truncate_end(&entry.rel_path, avail);
                let line = Line::from(vec![
                    Span::styled(
                        prefix,
                        Style::default()
                            .fg(palette.accent)
                            .bg(row_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        label,
                        Style::default()
                            .fg(if is_selected {
                                palette.text
                            } else {
                                palette.subtext0
                            })
                            .bg(row_bg)
                            .add_modifier(if is_selected {
                                Modifier::BOLD
                            } else {
                                Modifier::empty()
                            }),
                    ),
                ]);
                Paragraph::new(line).render(row_rect, buffer);
            }
            row_hits.push((row_rect, scroll + offset));
        }
    }

    super::render::put_text(
        buffer,
        inner.x,
        footer_y,
        inner.width,
        &crate::ui::truncate_end(
            " 输入过滤 · ↑↓ 选择 · enter 原生窗口阅读 · ctrl+t 终端内速览 · esc 关闭",
            inner.width as usize,
        ),
        Style::default().fg(palette.overlay0).bg(palette.panel_bg),
    );

    Some(super::render::OverlayRender {
        area,
        loom_popup: area,
        loom_close: close,
        loom_rows: row_hits,
        loom_max_scroll: max_scroll,
        ..super::render::OverlayRender::default()
    })
}

fn markdown_preview_layout(viewport: Rect) -> Option<(Rect, u16)> {
    let max_w = viewport.width.saturating_sub(4).clamp(40, 108);
    let max_h = viewport.height.saturating_sub(2).clamp(14, 42);
    let panel = centered_rect(viewport, max_w, max_h)?;
    let inner = panel.inner(ratatui::layout::Margin::new(1, 1));
    (inner.width >= 24 && inner.height >= 8).then(|| (panel, inner.width - 3))
}

pub(super) fn render_markdown_preview_overlay(
    buffer: &mut Buffer,
    preview: &ClientMarkdownPreviewOverlay,
    palette: &Palette,
) -> Option<super::render::OverlayRender> {
    let (area, text_width) = markdown_preview_layout(buffer.area)?;
    let inner = draw_modal_panel(buffer, area, palette.accent, palette.panel_bg)?;

    let close_label = if preview.return_to.is_some() {
        " esc 返回 "
    } else {
        " esc 关闭 "
    };
    let close_w = super::render::display_width(close_label);
    let close = Rect::new(inner.right().saturating_sub(close_w), inner.y, close_w, 1);
    let title_budget = inner.width.saturating_sub(close_w + 2) as usize;
    let title_text = format!(" {}", crate::ui::truncate_end(&preview.title, title_budget));
    super::render::put_text(
        buffer,
        inner.x,
        inner.y,
        inner.width.saturating_sub(close_w + 1),
        &title_text,
        Style::default()
            .fg(palette.text)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    draw_modal_button(
        buffer,
        close,
        close_label,
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD),
    );

    let mut content_top = inner.y + 1;
    if let Some(sub) = preview.subtitle.as_deref() {
        let sub_text = format!(
            " {}",
            crate::ui::truncate_end(sub, inner.width.saturating_sub(2) as usize)
        );
        super::render::put_text(
            buffer,
            inner.x,
            content_top,
            inner.width,
            &sub_text,
            Style::default().fg(palette.overlay0).bg(palette.panel_bg),
        );
        content_top += 1;
    }
    super::render::put_text(
        buffer,
        inner.x,
        content_top,
        inner.width,
        &"─".repeat(inner.width as usize),
        Style::default().fg(palette.surface1).bg(palette.panel_bg),
    );
    content_top += 1;

    let footer_y = inner.bottom().saturating_sub(1);
    let body_h = footer_y.saturating_sub(content_top);
    let text_area = Rect::new(inner.x + 1, content_top, text_width, body_h);
    let uncached;
    let rendered_lines = match preview.cached_lines(text_width, palette) {
        Some(lines) => lines,
        None => {
            uncached =
                crate::ui::render_markdown_lines(&preview.body, usize::from(text_width), palette);
            &uncached
        }
    };
    let total_lines = rendered_lines.len();
    let visible_lines = body_h as usize;
    let max_scroll = total_lines.saturating_sub(visible_lines);
    let scroll = preview.scroll.min(max_scroll);

    for (idx, line) in rendered_lines
        .iter()
        .skip(scroll)
        .take(visible_lines)
        .enumerate()
    {
        let row_rect = Rect::new(text_area.x, text_area.y + idx as u16, text_area.width, 1);
        line.render(row_rect, buffer);
    }

    let mut scrollbar_rect = Rect::default();
    let mut scroll_metrics = None;
    if max_scroll > 0 && inner.width >= 4 && body_h > 0 {
        let metrics = crate::pane::ScrollMetrics {
            offset_from_bottom: max_scroll.saturating_sub(scroll),
            max_offset_from_bottom: max_scroll,
            viewport_rows: visible_lines,
        };
        let track = Rect::new(inner.right().saturating_sub(1), content_top, 1, body_h);
        crate::ui::render_scrollbar_buffer(
            buffer,
            metrics,
            track,
            palette.surface0,
            palette.overlay0,
            "█",
        );
        scrollbar_rect = track;
        scroll_metrics = Some(metrics);
    }

    let pct = scroll
        .saturating_mul(100)
        .checked_div(max_scroll)
        .map_or(100, |value| value.min(100));
    let footer = format!(
        " ↑↓/j/k/滚轮 滚动 · space/b 翻页 · g/G 首尾 · {} · {pct}% ({}/{})",
        if preview.return_to.is_some() {
            "esc 返回 · q 关闭"
        } else {
            "esc/q 关闭"
        },
        (scroll + visible_lines).min(total_lines),
        total_lines
    );
    super::render::put_text(
        buffer,
        inner.x,
        footer_y,
        inner.width,
        &crate::ui::truncate_end(&footer, inner.width as usize),
        Style::default().fg(palette.overlay0).bg(palette.panel_bg),
    );

    Some(super::render::OverlayRender {
        area,
        loom_popup: area,
        loom_close: close,
        loom_scrollbar: scrollbar_rect,
        loom_scroll_metrics: scroll_metrics,
        loom_max_scroll: max_scroll,
        ..super::render::OverlayRender::default()
    })
}

fn centered_rect(area: Rect, max_width: u16, max_height: u16) -> Option<Rect> {
    if area.width < 12 || area.height < 8 {
        return None;
    }
    let width = max_width.min(area.width.saturating_sub(2)).max(12);
    let height = max_height.min(area.height.saturating_sub(2)).max(8);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Some(Rect::new(x, y, width, height))
}

fn draw_modal_panel(
    buffer: &mut Buffer,
    area: Rect,
    border_fg: ratatui::style::Color,
    bg: ratatui::style::Color,
) -> Option<Rect> {
    if area.width < 4 || area.height < 4 {
        return None;
    }
    let background = Style::default().bg(bg).remove_modifier(Modifier::DIM);
    let border = Style::default()
        .fg(border_fg)
        .bg(bg)
        .remove_modifier(Modifier::DIM);
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buffer[(x, y)].set_symbol(" ").set_style(background);
        }
    }
    for x in area.x..area.right() {
        buffer[(x, area.y)]
            .set_symbol(if x == area.x {
                "╭"
            } else if x + 1 == area.right() {
                "╮"
            } else {
                "─"
            })
            .set_style(border);
        let y = area.bottom() - 1;
        buffer[(x, y)]
            .set_symbol(if x == area.x {
                "╰"
            } else if x + 1 == area.right() {
                "╯"
            } else {
                "─"
            })
            .set_style(border);
    }
    for y in (area.y + 1)..area.bottom().saturating_sub(1) {
        buffer[(area.x, y)].set_symbol("│").set_style(border);
        buffer[(area.right() - 1, y)]
            .set_symbol("│")
            .set_style(border);
    }
    Some(Rect::new(
        area.x + 1,
        area.y + 1,
        area.width - 2,
        area.height - 2,
    ))
}

fn draw_modal_button(buffer: &mut Buffer, rect: Rect, label: &str, style: Style) {
    if rect.is_empty() {
        return;
    }
    buffer.set_style(rect, style);
    super::render::put_text(buffer, rect.x, rect.y, rect.width, label, style);
}

fn status_zh(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Blocked => "待确认",
        AgentStatus::Working => "运行中",
        AgentStatus::Done => "已完成",
        AgentStatus::Idle => "空闲",
        AgentStatus::Unknown => "未知",
    }
}

fn compact_one_line(text: &str) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_owned()
}

fn format_task_item_markdown(item: &TaskOverlayItem) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# {} ({})\n\n",
        item.agent_label,
        status_zh(item.status)
    ));
    md.push_str(&format!(
        "- **Workspace**: `{}`\n- **Pane**: `{}`\n- **未读消息**: `{}`\n\n",
        item.workspace_label, item.pane_id, item.unread_count
    ));
    if item.all_related.is_empty() {
        md.push_str("> 当前暂无与该 Agent 相关的任务或消息记录。\n");
        return md;
    }
    md.push_str("---\n\n");
    for msg in item.all_related.iter().rev().take(12) {
        let title_suffix = msg
            .title
            .as_deref()
            .map(|t| format!(" — {t}"))
            .unwrap_or_default();
        md.push_str(&format!(
            "## #{} [{}] {} → {} ({}){}\n\n{}\n\n---\n\n",
            msg.id,
            msg.kind.as_str(),
            msg.from_label,
            msg.to_label,
            msg.state.as_str(),
            title_suffix,
            msg.body.trim()
        ));
    }
    md
}

fn scan_markdown_files(root: &Path) -> Vec<MarkdownFileEntry> {
    let mut results = Vec::new();
    scan_markdown_dir(root, root, 0, &mut results);
    results.sort_by(|a, b| {
        b.modified_secs
            .cmp(&a.modified_secs)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    results
}

fn scan_markdown_dir(root: &Path, dir: &Path, depth: usize, out: &mut Vec<MarkdownFileEntry>) {
    if depth > MAX_MD_SCAN_DEPTH || out.len() >= MAX_MD_SCAN_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_MD_SCAN_FILES {
            break;
        }
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if matches!(
                name_str.as_ref(),
                ".git" | "target" | "node_modules" | "dist" | ".next" | "vendor" | ".venv"
            ) {
                continue;
            }
            scan_markdown_dir(root, &path, depth + 1, out);
        } else if file_type.is_file() {
            let lower = name_str.to_ascii_lowercase();
            if lower.ends_with(".md") || lower.ends_with(".markdown") {
                let rel_path = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                let modified_secs = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                out.push(MarkdownFileEntry {
                    rel_path,
                    abs_path: path,
                    modified_secs,
                });
            }
        }
    }
}

fn extract_md_path_from_uri(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    let without_frag = path.split('#').next().unwrap_or(path);
    let lower = without_frag.to_ascii_lowercase();
    if lower.ends_with(".md") || lower.ends_with(".markdown") {
        Some(without_frag.to_owned())
    } else {
        None
    }
}

fn extract_md_token_around(line: &str, target_byte: usize) -> Option<String> {
    if line.is_empty() || target_byte > line.len() {
        return None;
    }
    let is_delim = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '{' | '}'
            )
    };
    let mut start = target_byte.min(line.len());
    while start > 0 {
        let prev = line[..start].chars().next_back()?;
        if is_delim(prev) {
            break;
        }
        start -= prev.len_utf8();
    }
    let mut end = target_byte.min(line.len());
    while end < line.len() {
        let next = line[end..].chars().next()?;
        if is_delim(next) {
            break;
        }
        end += next.len_utf8();
    }
    let token = line
        .get(start..end)?
        .trim_start_matches([':', '!', '?'])
        .trim_end_matches(['.', ':', '!', '?']);
    if token.is_empty() {
        return None;
    }
    let path_only = token
        .strip_prefix("file://")
        .unwrap_or(token)
        .split('#')
        .next()
        .unwrap_or(token)
        .split(':')
        .next()
        .unwrap_or(token);
    let lower = path_only.to_ascii_lowercase();
    if lower.ends_with(".md") || lower.ends_with(".markdown") {
        Some(path_only.to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_md_paths_from_terminal_lines() {
        let line = "请查看 .local/tasks/demo-mailbox-audit.md 以及 README.md#L10-L20";
        let pos1 = line.find("demo-mailbox").unwrap();
        assert_eq!(
            extract_md_token_around(line, pos1).as_deref(),
            Some(".local/tasks/demo-mailbox-audit.md")
        );
        let pos2 = line.find("README").unwrap();
        assert_eq!(
            extract_md_token_around(line, pos2).as_deref(),
            Some("README.md")
        );
        let pos3 = line.find("以及").unwrap();
        assert_eq!(extract_md_token_around(line, pos3), None);
    }

    #[test]
    fn extracts_md_path_from_file_uri() {
        assert_eq!(
            extract_md_path_from_uri("file:///Users/me/README.md#L12").as_deref(),
            Some("/Users/me/README.md")
        );
        assert_eq!(
            extract_md_path_from_uri("https://example.com/README.md"),
            None
        );
    }

    #[test]
    fn preview_reuses_layout_until_body_width_or_palette_changes() {
        let mut palette = Palette::catppuccin();
        let mut preview = ClientMarkdownPreviewOverlay {
            title: "Preview".into(),
            subtitle: None,
            body: "markdown ".repeat(40),
            scroll: 0,
            return_to: None,
            cache: None,
        };
        let wide = Rect::new(0, 0, 120, 20);
        let mut cold = Buffer::empty(wide);
        render_markdown_preview_overlay(&mut cold, &preview, &palette).unwrap();
        preview.prepare_cache(wide, &palette);
        let mut warm = Buffer::empty(wide);
        render_markdown_preview_overlay(&mut warm, &preview, &palette).unwrap();
        assert_eq!(warm, cold);

        let lines = &preview.cache.as_ref().unwrap().lines;
        let wide_count = lines.len();
        let allocation = lines.as_ptr();
        preview.scroll = 2;
        preview.prepare_cache(Rect::new(0, 0, 140, 30), &palette);
        assert_eq!(preview.cache.as_ref().unwrap().lines.as_ptr(), allocation);

        let narrow = Rect::new(0, 0, 50, 20);
        preview.prepare_cache(narrow, &palette);
        assert!(preview.cache.as_ref().unwrap().lines.len() > wide_count);
        palette.text = ratatui::style::Color::Magenta;
        preview.prepare_cache(narrow, &palette);
        let lines = &preview.cache.as_ref().unwrap().lines;
        assert_eq!(lines[0].spans[0].style.fg, Some(palette.text));
    }

    #[test]
    fn renders_tasks_and_markdown_preview_overlays_cleanly() {
        let palette = Palette::catppuccin();
        let preview = ClientMarkdownPreviewOverlay {
            title: "README.md".into(),
            subtitle: Some("/tmp/README.md".into()),
            body: "# 标题\n\n- 第一项\n- 第二项\n\n```rust\nfn main() {}\n```".into(),
            scroll: 0,
            return_to: None,
            cache: None,
        };
        let mut buffer = Buffer::empty(Rect::new(0, 0, 100, 30));
        let rendered =
            render_markdown_preview_overlay(&mut buffer, &preview, &palette).expect("rendered");
        assert!(!rendered.loom_popup.is_empty());
        assert!(!rendered.loom_close.is_empty());

        let picker = ClientMarkdownPickerOverlay {
            root_dir: PathBuf::from("/tmp"),
            files: vec![
                MarkdownFileEntry {
                    rel_path: "README.md".into(),
                    abs_path: PathBuf::from("/tmp/README.md"),
                    modified_secs: 20,
                },
                MarkdownFileEntry {
                    rel_path: ".local/tasks/auth.md".into(),
                    abs_path: PathBuf::from("/tmp/.local/tasks/auth.md"),
                    modified_secs: 10,
                },
            ],
            query: "auth".into(),
            selected: 0,
            scroll: 0,
        };
        assert_eq!(picker.filtered_indices(), vec![1]);
        let mut picker_buf = Buffer::empty(Rect::new(0, 0, 100, 30));
        let picker_rendered =
            render_markdown_picker_overlay(&mut picker_buf, &picker, &palette).expect("picker");
        assert_eq!(picker_rendered.loom_rows.len(), 1);
    }
}
