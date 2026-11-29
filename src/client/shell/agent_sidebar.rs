// Modified by Loom (derived from herdrdev/herdr, Apache-2.0).
use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::{Paragraph, Widget},
};

use super::*;

pub(super) struct AgentRow {
    pub(super) pane_id: String,
    pub(super) status: crate::api::schema::AgentStatus,
    pub(super) focused: bool,
    pub(super) rows: Vec<Vec<crate::ui::ResolvedToken>>,
    pub(super) task_summary: Option<String>,
    pub(super) unread_count: usize,
}

impl AgentRow {
    pub(super) fn line_count(&self) -> usize {
        self.rows.len().max(1) + usize::from(self.task_summary.is_some() || self.unread_count > 0)
    }
}

pub(super) fn ordered_agent_pane_ids(
    snapshot: &ClientShellSnapshot,
    sort: crate::config::AgentPanelSortConfig,
) -> Vec<String> {
    if snapshot.agent_view_label.is_some() {
        return snapshot
            .agent_order
            .iter()
            .filter(|pane_id| {
                snapshot
                    .agents
                    .iter()
                    .any(|agent| agent.pane_id == pane_id.as_str())
            })
            .cloned()
            .collect();
    }
    let mut agents = snapshot.agents.iter().collect::<Vec<_>>();
    if sort == crate::config::AgentPanelSortConfig::Priority {
        agents.sort_by_key(|agent| {
            (
                std::cmp::Reverse(status_priority(agent.agent_status)),
                std::cmp::Reverse(agent.state_change_seq),
            )
        });
    }
    agents
        .into_iter()
        .map(|agent| agent.pane_id.clone())
        .collect()
}

pub(super) fn render_agent_panel(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
) {
    let rows = agent_rows(snapshot, config, None);
    if !render_agent_panel_header(
        buffer,
        area,
        rows.len(),
        snapshot.agent_view_label.as_deref(),
        config,
        hits,
    ) {
        return;
    }

    let empty_message = if snapshot.agent_view_label.is_some() {
        Some("  暂无匹配的 Agent")
    } else {
        Some("  暂无运行中的 Agent")
    };
    render_agent_list(
        buffer,
        area,
        &rows,
        empty_message,
        config,
        agent_scroll,
        hits,
        |row| row.line_count(),
        |buffer, rect, row, hits| {
            hits.agents.push((rect, row.pane_id.clone()));
            render_agent_row(buffer, rect, row, config);
        },
    );
}

pub(super) fn render_agent_panel_header(
    buffer: &mut Buffer,
    area: Rect,
    agent_count: usize,
    agent_view_label: Option<&str>,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> bool {
    if area.height == 0 {
        return false;
    }
    super::sidebar::render_inset_divider(buffer, area.x, area.y, area.width, &config.palette);
    if area.height < 2 {
        return false;
    }
    let header_y = area.y + 1;
    let title_x = area.x.saturating_add(1);
    let title = "Agent";
    super::render::put_text(
        buffer,
        title_x,
        header_y,
        area.width.saturating_sub(2),
        title,
        Style::default()
            .fg(config.palette.overlay1)
            .bg(config.palette.sidebar_bg)
            .add_modifier(Modifier::BOLD),
    );
    let count_text = format!(" {agent_count}");
    let count_x = title_x.saturating_add(super::render::display_width(title));
    if count_x < area.right().saturating_sub(1) {
        super::render::put_text(
            buffer,
            count_x,
            header_y,
            area.right().saturating_sub(1).saturating_sub(count_x),
            &count_text,
            Style::default()
                .fg(config.palette.overlay0)
                .bg(config.palette.sidebar_bg),
        );
    }

    let sort_label = agent_view_label.unwrap_or(match config.agent_panel_sort {
        crate::config::AgentPanelSortConfig::Spaces => "分组",
        crate::config::AgentPanelSortConfig::Priority => "优先",
    });
    let sort_width = super::render::display_width(sort_label).min(area.width.saturating_sub(1));
    let sort_right = area.right().saturating_sub(1);
    let sort_rect = Rect::new(
        sort_right.saturating_sub(sort_width),
        header_y,
        sort_width,
        1,
    );
    hits.agent_sort_toggle = if config.mouse_capture && agent_view_label.is_none() {
        sort_rect
    } else {
        Rect::default()
    };
    super::render::put_text(
        buffer,
        sort_rect.x,
        sort_rect.y,
        sort_rect.width,
        sort_label,
        Style::default()
            .fg(if agent_view_label.is_some() {
                config.palette.accent
            } else {
                config.palette.overlay0
            })
            .bg(config.palette.sidebar_bg)
            .add_modifier(Modifier::BOLD),
    );

    let tasks_label = "任务";
    let tasks_width = super::render::display_width(tasks_label);
    let min_tasks_x = count_x
        .saturating_add(super::render::display_width(&count_text))
        .saturating_add(1);
    let tasks_right = sort_rect.x.saturating_sub(1);
    if config.mouse_capture && tasks_right >= min_tasks_x.saturating_add(tasks_width) {
        let tasks_rect = Rect::new(
            tasks_right.saturating_sub(tasks_width),
            header_y,
            tasks_width,
            1,
        );
        hits.agent_tasks_button = tasks_rect;
        super::render::put_text(
            buffer,
            tasks_rect.x,
            tasks_rect.y,
            tasks_rect.width,
            tasks_label,
            Style::default()
                .fg(config.palette.accent)
                .bg(config.palette.sidebar_bg)
                .add_modifier(Modifier::BOLD),
        );
    } else {
        hits.agent_tasks_button = Rect::default();
    }
    true
}

pub(super) fn render_agent_list<T>(
    buffer: &mut Buffer,
    area: Rect,
    rows: &[T],
    empty_message: Option<&str>,
    config: &ClientShellConfig,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
    row_lines: impl Fn(&T) -> usize,
    mut render_row: impl FnMut(&mut Buffer, Rect, &T, &mut ShellHitMap),
) {
    let body = Rect::new(
        area.x,
        area.y.saturating_add(3),
        area.width,
        area.height.saturating_sub(3),
    );
    hits.agent_body = body;
    if body.is_empty() || rows.is_empty() {
        *agent_scroll = 0;
        if let Some(message) = empty_message.filter(|_| !body.is_empty()) {
            super::render::put_text(
                buffer,
                body.x,
                body.y,
                body.width.saturating_sub(1),
                message,
                Style::default()
                    .fg(config.palette.overlay0)
                    .bg(config.palette.sidebar_bg)
                    .add_modifier(Modifier::DIM),
            );
        }
        return;
    }

    let row_heights = rows
        .iter()
        .map(|row| row_lines(row).max(1).min(u16::MAX as usize) as u16)
        .collect::<Vec<_>>();
    let gaps = rows
        .iter()
        .enumerate()
        .map(|(index, _)| {
            if index + 1 < rows.len() {
                config.agents.row_gap
            } else {
                0
            }
        })
        .collect::<Vec<_>>();
    let metrics =
        super::scroll::list_scroll_metrics(&row_heights, &gaps, body.height, *agent_scroll);
    hits.agent_max_scroll = metrics.max_offset_from_bottom;
    hits.agent_scroll_metrics = Some(metrics);
    *agent_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let mut y = body.y;
    for (index, row) in rows.iter().enumerate().skip(*agent_scroll) {
        let height = row_heights[index].min(body.height);
        if y.saturating_add(height) > body.bottom() {
            break;
        }
        let rect = Rect::new(body.x, y, content_width, height);
        render_row(buffer, rect, row, hits);
        y = y
            .saturating_add(height)
            .saturating_add(if index + 1 < rows.len() {
                config.agents.row_gap
            } else {
                0
            });
    }

    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.agent_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, &config.palette);
    }
}

pub(super) fn agent_rows(
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    machine: Option<&str>,
) -> Vec<AgentRow> {
    ordered_agent_pane_ids(snapshot, config.agent_panel_sort)
        .into_iter()
        .filter_map(|pane_id| agent_row(snapshot, &pane_id, config, machine))
        .collect()
}

pub(super) fn agent_row(
    snapshot: &ClientShellSnapshot,
    pane_id: &str,
    config: &ClientShellConfig,
    machine: Option<&str>,
) -> Option<AgentRow> {
    let agent = snapshot
        .agents
        .iter()
        .find(|agent| agent.pane_id == pane_id)?;
    let workspace = snapshot
        .workspaces
        .iter()
        .find(|workspace| workspace.workspace_id == agent.workspace_id)?;
    let tab = snapshot.tabs.iter().find(|tab| tab.tab_id == agent.tab_id);
    let pane = snapshot
        .panes
        .iter()
        .find(|pane| pane.pane_id == agent.pane_id);
    let tab_count = snapshot
        .tabs
        .iter()
        .filter(|candidate| candidate.workspace_id == agent.workspace_id)
        .count();
    let tab_label = tab
        .filter(|tab| tab_count > 1 || tab.custom_label)
        .map(|tab| tab.label.as_str());
    let agent_label = agent
        .display_agent
        .as_deref()
        .or(agent.name.as_deref())
        .or(agent.agent.as_deref())
        .or(agent.title.as_deref());
    let labels = agent
        .state_labels
        .iter()
        .cloned()
        .collect::<HashMap<_, _>>();
    let tokens = agent.tokens.iter().cloned().collect::<HashMap<_, _>>();
    let state_text = labels
        .get(status_text(agent.agent_status))
        .map(String::as_str)
        .unwrap_or_else(|| sidebar_status_text(agent.agent_status));
    let canonical_agent = agent
        .agent
        .as_deref()
        .and_then(crate::detect::parse_agent_label);
    let rows = crate::ui::sidebar_agent_rows(
        &config.agents,
        crate::ui::AgentTokenContext {
            machine,
            workspace: &workspace.label,
            tab: tab_label,
            pane: agent
                .title
                .as_deref()
                .or_else(|| pane.and_then(|pane| pane.label.as_deref())),
            agent_label,
            terminal_title: agent.terminal_title.as_deref(),
            terminal_title_stripped: agent.terminal_title_stripped.as_deref(),
            canonical_agent,
            tokens: &tokens,
        },
        state_text,
    );
    let task_summary = tokens
        .get("__loom_task")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let unread_count = tokens
        .get("__loom_unread")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    Some(AgentRow {
        pane_id: agent.pane_id.clone(),
        status: agent.agent_status,
        focused: agent.focused,
        rows,
        task_summary,
        unread_count,
    })
}

pub(super) fn render_agent_row(
    buffer: &mut Buffer,
    rect: Rect,
    row: &AgentRow,
    config: &ClientShellConfig,
) {
    let palette = &config.palette;
    let inset = rect.width >= 4;
    let card_x = if inset {
        rect.x.saturating_add(1)
    } else {
        rect.x
    };
    let card_right = if inset {
        rect.right().saturating_sub(1)
    } else {
        rect.right()
    };
    let card_width = card_right.saturating_sub(card_x);
    let name_style = if row.focused {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette.subtext0)
            .add_modifier(Modifier::BOLD)
    };
    let status_style = Style::default().fg(status_color(row.status, palette));
    let secondary = Style::default().fg(palette.overlay0);
    let icon = (
        status_icon(row.status, config.status_indicators),
        Style::default().fg(status_color(row.status, palette)),
    );
    let rows = if row.rows.is_empty() {
        vec![vec![crate::ui::ResolvedToken {
            kind: crate::ui::ResolvedTokenKind::StateIcon,
            style: Default::default(),
        }]]
    } else {
        row.rows.clone()
    };
    let base_rows_len = rows.len();
    for (index, tokens) in rows.iter().take(rect.height as usize).enumerate() {
        let y = rect.y + index as u16;
        let text_x = if index == 0 {
            card_x.saturating_add(2)
        } else {
            card_x.saturating_add(4)
        };
        let avail = card_right.saturating_sub(text_x);
        if avail > 0 {
            let spans = crate::ui::resolved_token_spans(
                tokens,
                icon,
                status_style,
                name_style,
                secondary,
                secondary,
                palette,
                avail as usize,
            );
            Paragraph::new(Line::from(spans)).render(Rect::new(text_x, y, avail, 1), buffer);
        }
    }
    if (row.task_summary.is_some() || row.unread_count > 0) && base_rows_len < rect.height as usize
    {
        let y = rect.y + base_rows_len as u16;
        let text_x = card_x.saturating_add(4);
        let avail = card_right.saturating_sub(text_x);
        if avail > 0 {
            let mut spans = Vec::new();
            let mut remaining = avail as usize;
            if row.unread_count > 0 {
                let badge = format!("●{} ", row.unread_count);
                let badge_w = super::render::display_width(&badge) as usize;
                if badge_w < remaining {
                    spans.push(ratatui::text::Span::styled(
                        badge,
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD),
                    ));
                    remaining = remaining.saturating_sub(badge_w);
                }
            }
            if remaining > 0 {
                let text = match row.task_summary.as_deref() {
                    Some(title) => format!("↳ {title}"),
                    None => format!("未读 {} 条消息", row.unread_count),
                };
                let fitted = crate::ui::truncate_end(&text, remaining);
                spans.push(ratatui::text::Span::styled(
                    fitted,
                    Style::default().fg(palette.subtext0),
                ));
            }
            Paragraph::new(Line::from(spans)).render(Rect::new(text_x, y, avail, 1), buffer);
        }
    }
    let row_bg = if row.focused {
        palette.active_row_bg
    } else {
        palette.sidebar_bg
    };
    if card_width > 0 {
        for y in rect.y..rect.bottom() {
            for x in card_x..card_right {
                buffer[(x, y)].set_bg(row_bg);
            }
            if row.focused {
                if let Some(cell) = buffer.cell_mut((card_x, y)) {
                    cell.set_symbol("▎").set_fg(palette.accent).set_bg(row_bg);
                }
            }
        }
    }
}

fn sidebar_status_text(status: crate::api::schema::AgentStatus) -> &'static str {
    use crate::api::schema::AgentStatus;
    match status {
        AgentStatus::Blocked => "待确认",
        AgentStatus::Done => "已完成",
        AgentStatus::Working => "运行中",
        AgentStatus::Idle | AgentStatus::Unknown => "空闲",
    }
}
