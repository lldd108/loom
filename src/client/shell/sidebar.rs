// Modified by Loom (derived from herdrdev/herdr, Apache-2.0).
use super::*;
use ratatui::{
    text::Line,
    widgets::{Paragraph, Widget},
};

fn workspace_selection_background(palette: &Palette) -> ratatui::style::Color {
    if palette.selection_bg == ratatui::style::Color::Reset {
        palette.active_row_bg
    } else {
        palette.selection_bg
    }
}

pub(in crate::client::shell) fn workspace_active_background(
    palette: &Palette,
    navigating: bool,
) -> ratatui::style::Color {
    // The fallback cursor shares the active-row color; only fill the cursor while navigating.
    if navigating && palette.selection_bg == ratatui::style::Color::Reset {
        palette.sidebar_bg
    } else {
        palette.active_row_bg
    }
}

pub(in crate::client::shell) fn collapsed_sidebar_sections(
    area: Rect,
) -> (Rect, Option<u16>, Rect) {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.is_empty() {
        return (Rect::default(), None, Rect::default());
    }
    if content.height < 7 {
        return (content, None, Rect::default());
    }
    let workspace_height = content.height.div_ceil(2);
    let divider_y = content.y + workspace_height;
    let detail_height = content.height.saturating_sub(workspace_height + 1);
    (
        Rect::new(content.x, content.y, content.width, workspace_height),
        Some(divider_y),
        Rect::new(content.x, divider_y + 1, content.width, detail_height),
    )
}

pub(in crate::client::shell) fn render_inset_divider(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    palette: &Palette,
) {
    if width == 0 {
        return;
    }
    let (start_x, line_width) = if width >= 4 {
        (x.saturating_add(1), width.saturating_sub(2))
    } else {
        (x, width)
    };
    put_text(
        buffer,
        start_x,
        y,
        line_width,
        &"─".repeat(line_width as usize),
        Style::default()
            .fg(palette.surface_dim)
            .bg(palette.sidebar_bg),
    );
}

pub(in crate::client::shell) fn render_brand_bar(
    buffer: &mut Buffer,
    brand_bar: Rect,
    palette: &Palette,
    hits: &mut ShellHitMap,
) -> bool {
    if brand_bar.is_empty() {
        return false;
    }
    let y = brand_bar.y;
    let left_x = brand_bar.x.saturating_add(1);
    let right_margin = brand_bar.right().saturating_sub(1);
    if left_x < right_margin {
        put_text(
            buffer,
            left_x,
            y,
            2.min(right_margin.saturating_sub(left_x)),
            "◆ ",
            Style::default()
                .fg(palette.accent)
                .bg(palette.sidebar_bg)
                .add_modifier(Modifier::BOLD),
        );
        let text_x = left_x.saturating_add(2);
        if text_x < right_margin.saturating_sub(2) {
            put_text(
                buffer,
                text_x,
                y,
                right_margin.saturating_sub(2).saturating_sub(text_x),
                "LOOM",
                Style::default()
                    .fg(palette.text)
                    .bg(palette.sidebar_bg)
                    .add_modifier(Modifier::BOLD),
            );
        }
    }
    let toggle_x = right_margin.saturating_sub(1);
    hits.sidebar_toggle = Rect::new(toggle_x, y, u16::from(brand_bar.width > 1), 1);
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "⇤",
        Style::default().fg(palette.overlay0).bg(palette.sidebar_bg),
    );
    if brand_bar.height >= 2 {
        render_inset_divider(
            buffer,
            brand_bar.x,
            brand_bar.y.saturating_add(1),
            brand_bar.width,
            palette,
        );
    }
    true
}

pub(in crate::client::shell) fn render_section_header(
    buffer: &mut Buffer,
    area: Rect,
    title: &str,
    count: usize,
    action_label: Option<&str>,
    palette: &Palette,
) -> Rect {
    if area.is_empty() {
        return Rect::default();
    }
    let y = area.y;
    let left_x = area.x.saturating_add(1);
    let right_limit = area.right().saturating_sub(1);
    if left_x < right_limit {
        put_text(
            buffer,
            left_x,
            y,
            right_limit.saturating_sub(left_x),
            title,
            Style::default()
                .fg(palette.overlay1)
                .bg(palette.sidebar_bg)
                .add_modifier(Modifier::BOLD),
        );
        let count_x = left_x.saturating_add(display_width(title));
        let count_text = format!(" {count}");
        if count_x < right_limit {
            put_text(
                buffer,
                count_x,
                y,
                right_limit.saturating_sub(count_x),
                &count_text,
                Style::default().fg(palette.overlay0).bg(palette.sidebar_bg),
            );
        }
    }
    let Some(label) = action_label else {
        return Rect::default();
    };
    let label_width = display_width(label).min(area.width.saturating_sub(1));
    let action_rect = Rect::new(right_limit.saturating_sub(label_width), y, label_width, 1);
    put_text(
        buffer,
        action_rect.x,
        action_rect.y,
        action_rect.width,
        label,
        Style::default()
            .fg(palette.accent)
            .bg(palette.sidebar_bg)
            .add_modifier(Modifier::BOLD),
    );
    action_rect
}

pub(in crate::client::shell) fn render_footer_bar(
    buffer: &mut Buffer,
    footer_bar: Rect,
    brand_has_toggle: bool,
    attention: bool,
    mouse_capture: bool,
    palette: &Palette,
    hits: &mut ShellHitMap,
) {
    if footer_bar.is_empty() {
        return;
    }
    if footer_bar.height >= 2 {
        render_inset_divider(
            buffer,
            footer_bar.x,
            footer_bar.y,
            footer_bar.width,
            palette,
        );
    }
    let y = footer_bar.bottom().saturating_sub(1);
    let left_x = footer_bar.x.saturating_add(1);
    let right_limit = footer_bar.right().saturating_sub(1);
    let mut launcher_right = left_x;
    if mouse_capture && left_x < right_limit {
        if attention {
            let avail = right_limit.saturating_sub(left_x);
            let label = "● 菜单";
            let width = display_width(label).min(avail);
            hits.global_launcher = Rect::new(left_x, y, width, 1);
            launcher_right = hits.global_launcher.right();
            put_text(
                buffer,
                left_x,
                y,
                2.min(width),
                "● ",
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.sidebar_bg)
                    .add_modifier(Modifier::BOLD),
            );
            put_text(
                buffer,
                left_x.saturating_add(2),
                y,
                width.saturating_sub(2),
                "菜单",
                Style::default()
                    .fg(palette.text)
                    .bg(palette.sidebar_bg)
                    .add_modifier(Modifier::BOLD),
            );
        } else {
            let label = "☰ 菜单";
            let width = display_width(label).min(right_limit.saturating_sub(left_x));
            hits.global_launcher = Rect::new(left_x, y, width, 1);
            launcher_right = hits.global_launcher.right();
            put_text(
                buffer,
                left_x,
                y,
                width,
                label,
                Style::default().fg(palette.overlay1).bg(palette.sidebar_bg),
            );
        }
    }
    if !brand_has_toggle {
        let toggle_x = right_limit.saturating_sub(1);
        hits.sidebar_toggle = Rect::new(toggle_x, y, u16::from(footer_bar.width > 1), 1);
        put_text(
            buffer,
            hits.sidebar_toggle.x,
            hits.sidebar_toggle.y,
            hits.sidebar_toggle.width,
            "⇤",
            Style::default().fg(palette.overlay0).bg(palette.sidebar_bg),
        );
    } else {
        let hint = "^B ?";
        let hint_width = display_width(hint);
        if right_limit.saturating_sub(launcher_right) >= hint_width.saturating_add(2) {
            put_text(
                buffer,
                right_limit.saturating_sub(hint_width),
                y,
                hint_width,
                hint,
                Style::default().fg(palette.overlay0).bg(palette.sidebar_bg),
            );
        }
    }
}

pub(crate) fn render_collapsed_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    selected_workspace_id: Option<&str>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    let selection_background = workspace_selection_background(palette);
    let active_background = workspace_active_background(palette, selected_workspace_id.is_some());
    render_sidebar_background(buffer, area, palette);
    let (workspace_area, divider_y, detail_area) = collapsed_sidebar_sections(area);
    for (index, workspace) in snapshot
        .workspaces
        .iter()
        .take(workspace_area.height as usize)
        .enumerate()
    {
        let rect = Rect::new(
            workspace_area.x,
            workspace_area.y + index as u16,
            workspace_area.width,
            1,
        );
        let selected = selected_workspace_id == Some(workspace.workspace_id.as_str());
        let row_bg = if selected {
            Some(selection_background)
        } else if workspace.focused {
            Some(active_background)
        } else {
            None
        };
        if let Some(bg) = row_bg {
            buffer.set_style(rect, Style::default().bg(bg));
        }
        let accent_bar = selected || workspace.focused;
        if accent_bar && rect.width >= 3 {
            if let Some(cell) = buffer.cell_mut((rect.x, rect.y)) {
                cell.set_symbol("▎")
                    .set_fg(if selected {
                        palette.mauve
                    } else {
                        palette.accent
                    })
                    .set_bg(row_bg.unwrap_or(palette.sidebar_bg));
            }
        }
        let num_x = rect.x.saturating_add(u16::from(rect.width >= 3));
        let number_style = if selected {
            Style::default()
                .fg(palette.text)
                .bg(selection_background)
                .add_modifier(Modifier::BOLD)
        } else if workspace.focused {
            Style::default()
                .fg(palette.text)
                .bg(active_background)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay0)
        };
        put_text(
            buffer,
            num_x,
            rect.y,
            rect.right().saturating_sub(num_x).min(2),
            &format!("{}", index + 1),
            number_style,
        );
        let status = workspace.agent_status;
        let icon_x = num_x.saturating_add(2).min(rect.right().saturating_sub(1));
        put_text(
            buffer,
            icon_x,
            rect.y,
            rect.right().saturating_sub(icon_x),
            status_icon(status, config.status_indicators),
            Style::default()
                .fg(status_color(status, palette))
                .bg(row_bg.unwrap_or(palette.sidebar_bg)),
        );
        hits.workspaces.push(WorkspaceHit {
            rect,
            endpoint_id: ClientEndpointId::Local,
            workspace_id: workspace.workspace_id.clone(),
            indented: false,
            group_toggle: None,
        });
    }

    if let Some(divider_y) = divider_y {
        put_text(
            buffer,
            workspace_area.x,
            divider_y,
            workspace_area.width,
            &"─".repeat(workspace_area.width as usize),
            Style::default().fg(palette.surface_dim),
        );
    }

    let detail_content = Rect::new(
        detail_area.x,
        detail_area.y,
        detail_area.width,
        detail_area.height.saturating_sub(1),
    );
    for (index, pane_id) in super::ordered_agent_pane_ids(snapshot, config.agent_panel_sort)
        .into_iter()
        .take(detail_content.height as usize)
        .enumerate()
    {
        let Some(agent) = snapshot
            .agents
            .iter()
            .find(|agent| agent.pane_id == pane_id)
        else {
            continue;
        };
        let rect = Rect::new(
            detail_content.x,
            detail_content.y + index as u16,
            detail_content.width,
            1,
        );
        if agent.focused {
            buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
        }
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width.min(2),
            &format!("{:<2}", index + 1),
            Style::default().fg(if agent.focused {
                palette.text
            } else {
                palette.overlay0
            }),
        );
        put_text(
            buffer,
            rect.x.saturating_add(2),
            rect.y,
            rect.width.saturating_sub(2),
            status_icon(agent.agent_status, config.status_indicators),
            Style::default().fg(status_color(agent.agent_status, palette)),
        );
        hits.agents.push((rect, pane_id));
    }
    hits.sidebar_toggle = if area.is_empty() || workspace_area.width == 0 {
        Rect::default()
    } else {
        Rect::new(
            workspace_area.x + workspace_area.width / 2,
            area.bottom().saturating_sub(1),
            1,
            1,
        )
    };
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "⇥",
        if super::super::global_menu::global_menu_attention(snapshot) {
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay0)
        },
    );
}

pub(crate) fn render_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    render_sidebar_background(buffer, area, palette);
    hits.sidebar_divider = if area.is_empty() {
        Rect::default()
    } else {
        Rect::new(area.right().saturating_sub(1), area.y, 1, area.height)
    };
    let layout = crate::ui::expanded_sidebar_layout(area, state.sidebar_section_split);
    let workspace_area = layout.workspace_area;
    let detail_area = layout.detail_area;
    hits.sidebar_section_divider =
        crate::ui::sidebar_section_divider_rect(area, state.sidebar_section_split);
    let brand_has_toggle = render_brand_bar(buffer, layout.brand_bar, palette, hits);

    hits.new_workspace = render_section_header(
        buffer,
        workspace_area,
        "空间",
        snapshot.workspaces.len(),
        config.mouse_capture.then_some("+ 新建"),
        palette,
    );

    let entries = workspace_entries(snapshot, state.collapsed_groups);
    let body = Rect::new(
        workspace_area.x,
        workspace_area.y.saturating_add(WORKSPACE_HEADER_ROWS),
        workspace_area.width,
        workspace_area.height.saturating_sub(WORKSPACE_HEADER_ROWS),
    );
    hits.workspace_body = body;
    let row_heights = entries
        .iter()
        .map(|entry| {
            snapshot
                .workspaces
                .get(entry.index)
                .map(|workspace| {
                    workspace_rows(
                        workspace,
                        displayed_workspace_status(snapshot, workspace, state.collapsed_groups),
                        entry.indented,
                        &config.spaces,
                    )
                    .len()
                    .max(1)
                    .min(u16::MAX as usize) as u16
                })
                .unwrap_or(1)
        })
        .collect::<Vec<_>>();
    let gaps = entries
        .iter()
        .enumerate()
        .map(|(index, _)| {
            entries
                .get(index + 1)
                .map_or(0, |next| u16::from(!next.indented) * config.spaces.row_gap)
        })
        .collect::<Vec<_>>();
    let mut metrics = super::scroll::list_scroll_metrics(
        &row_heights,
        &gaps,
        body.height,
        *state.workspace_scroll,
    );
    if !body.is_empty() && std::mem::take(state.reveal_focused_workspace) {
        if let Some(target) = entries
            .iter()
            .position(|entry| snapshot.workspaces[entry.index].focused)
        {
            *state.workspace_scroll = super::scroll::list_scroll_start_to_reveal(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
                target,
            );
            metrics = super::scroll::list_scroll_metrics(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
            );
        }
    }
    hits.workspace_max_scroll = metrics.max_offset_from_bottom;
    hits.workspace_scroll_metrics = Some(metrics);
    *state.workspace_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let agent_counts = workspace_agent_counts_map(snapshot);
    let mut y = body.y;
    for (entry_position, entry) in entries.iter().enumerate().skip(*state.workspace_scroll) {
        let Some(workspace) = snapshot.workspaces.get(entry.index) else {
            continue;
        };
        let status = displayed_workspace_status(snapshot, workspace, state.collapsed_groups);
        let counts = displayed_workspace_agent_counts(
            snapshot,
            workspace,
            state.collapsed_groups,
            &agent_counts,
        );
        let has_group_toggle = parent_group_key(snapshot, entry.index).is_some();
        let rows = workspace_rows(workspace, status, entry.indented, &config.spaces);
        let row_height = (rows.len().max(1).min(u16::MAX as usize) as u16).min(body.height);
        if y.saturating_add(row_height) > body.bottom() {
            break;
        }
        let rect = Rect::new(body.x, y, content_width, row_height);
        let selected = state.selected_workspace_id.is_some_and(|target| {
            target.matches(state.active_endpoint_id, &workspace.workspace_id)
        });
        let dragged = state.dragged_workspace_id == Some(workspace.workspace_id.as_str());
        render_workspace_rows(
            buffer,
            rect,
            status,
            counts,
            has_group_toggle,
            config.status_indicators,
            entry,
            rows,
            workspace.focused,
            selected,
            state.selected_workspace_id.is_some(),
            dragged,
            palette,
        );
        let group_toggle = render_parent_group_toggle(
            buffer,
            rect,
            snapshot,
            entry.index,
            state.collapsed_groups,
            palette,
        );
        hits.workspaces.push(WorkspaceHit {
            rect,
            endpoint_id: ClientEndpointId::Local,
            workspace_id: workspace.workspace_id.clone(),
            indented: entry.indented,
            group_toggle,
        });
        let gap = entries
            .get(entry_position + 1)
            .map_or(0, |next| u16::from(!next.indented) * config.spaces.row_gap);
        y = y.saturating_add(row_height + gap);
    }

    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.workspace_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, palette);
    }

    if let Some(row) = state
        .workspace_drop_indicator_row
        .filter(|row| *row >= body.y.saturating_sub(1) && *row <= body.bottom())
    {
        let drop_x = body.x.saturating_add(1);
        let drop_w = body.width.saturating_sub(2).max(1);
        put_text(
            buffer,
            drop_x,
            row,
            drop_w,
            &"─".repeat(drop_w as usize),
            Style::default().fg(palette.accent),
        );
    }

    super::render_agent_panel(
        buffer,
        detail_area,
        snapshot,
        config,
        state.agent_scroll,
        hits,
    );

    render_footer_bar(
        buffer,
        layout.footer_bar,
        brand_has_toggle,
        super::super::global_menu::global_menu_attention(snapshot),
        config.mouse_capture,
        palette,
        hits,
    );
}

pub(crate) fn workspace_entries(
    snapshot: &ClientShellSnapshot,
    collapsed_groups: &HashSet<String>,
) -> Vec<WorkspaceEntry> {
    let mut members = HashMap::<&str, Vec<usize>>::new();
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        if let Some(worktree) = &workspace.worktree {
            members.entry(&worktree.key).or_default().push(index);
        }
    }
    let grouped = members
        .iter()
        .filter(|(_, indices)| {
            indices.iter().any(|index| {
                snapshot.workspaces[*index]
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.is_linked_worktree)
            }) && indices.iter().any(|index| {
                snapshot.workspaces[*index]
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| !worktree.is_linked_worktree)
            })
        })
        .map(|(key, _)| *key)
        .collect::<HashSet<_>>();
    let mut emitted = HashSet::<&str>::new();
    let mut entries = Vec::new();
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        let Some(worktree) = workspace
            .worktree
            .as_ref()
            .filter(|worktree| grouped.contains(worktree.key.as_str()))
        else {
            entries.push(WorkspaceEntry {
                index,
                indented: false,
                last_child: false,
            });
            continue;
        };
        if !emitted.insert(&worktree.key) {
            continue;
        }
        let Some(group_members) = members.get(worktree.key.as_str()) else {
            continue;
        };
        for parent in group_members.iter().copied().filter(|member| {
            snapshot.workspaces[*member]
                .worktree
                .as_ref()
                .is_some_and(|worktree| !worktree.is_linked_worktree)
        }) {
            entries.push(WorkspaceEntry {
                index: parent,
                indented: false,
                last_child: false,
            });
        }
        if collapsed_groups.contains(&worktree.key) {
            if let Some(active) = group_members.iter().copied().find(|member| {
                let workspace = &snapshot.workspaces[*member];
                workspace.focused
                    && workspace
                        .worktree
                        .as_ref()
                        .is_some_and(|worktree| worktree.is_linked_worktree)
            }) {
                entries.push(WorkspaceEntry {
                    index: active,
                    indented: true,
                    last_child: true,
                });
            }
            continue;
        }
        let children = group_members
            .iter()
            .copied()
            .filter(|member| {
                snapshot.workspaces[*member]
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.is_linked_worktree)
            })
            .collect::<Vec<_>>();
        for (child_index, child) in children.iter().enumerate() {
            entries.push(WorkspaceEntry {
                index: *child,
                indented: true,
                last_child: child_index + 1 == children.len(),
            });
        }
    }
    entries
}

pub(in crate::client::shell) fn parent_group_key(
    snapshot: &ClientShellSnapshot,
    index: usize,
) -> Option<String> {
    let workspace = snapshot.workspaces.get(index)?;
    let worktree = workspace.worktree.as_ref()?;
    if worktree.is_linked_worktree {
        return None;
    }
    snapshot
        .workspaces
        .iter()
        .any(|candidate| {
            candidate.worktree.as_ref().is_some_and(|candidate| {
                candidate.key == worktree.key && candidate.is_linked_worktree
            })
        })
        .then(|| worktree.key.clone())
}

pub(in crate::client::shell) fn workspace_close_is_group(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
) -> bool {
    let Some(worktree) = workspace
        .worktree
        .as_ref()
        .filter(|worktree| !worktree.is_linked_worktree)
    else {
        return false;
    };
    let mut has_child = false;
    for member in &snapshot.workspaces {
        if member.workspace_id == workspace.workspace_id {
            continue;
        }
        if let Some(candidate) = member
            .worktree
            .as_ref()
            .filter(|candidate| candidate.key == worktree.key)
        {
            if !candidate.is_linked_worktree {
                return false;
            }
            has_child = true;
        }
    }
    has_child
}

pub(in crate::client::shell) fn render_parent_group_toggle(
    buffer: &mut Buffer,
    workspace_rect: Rect,
    snapshot: &ClientShellSnapshot,
    workspace_index: usize,
    collapsed_groups: &HashSet<String>,
    palette: &Palette,
) -> Option<(Rect, String)> {
    let key = parent_group_key(snapshot, workspace_index)?;
    let toggle = Rect::new(
        workspace_rect.right().saturating_sub(2),
        workspace_rect.y,
        1,
        1,
    );
    put_text(
        buffer,
        toggle.x,
        toggle.y,
        toggle.width,
        if collapsed_groups.contains(&key) {
            "▸"
        } else {
            "▾"
        },
        Style::default().fg(palette.accent),
    );
    Some((toggle, key))
}

pub(in crate::client::shell) fn displayed_workspace_status(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
    collapsed_groups: &HashSet<String>,
) -> crate::api::schema::AgentStatus {
    let Some(worktree) = workspace
        .worktree
        .as_ref()
        .filter(|worktree| !worktree.is_linked_worktree)
    else {
        return workspace.agent_status;
    };
    if !collapsed_groups.contains(&worktree.key) {
        return workspace.agent_status;
    }
    snapshot
        .workspaces
        .iter()
        .filter(|candidate| {
            candidate.worktree.as_ref().is_some_and(|member| {
                member.key == worktree.key
                    && (member.is_linked_worktree
                        || candidate.workspace_id == workspace.workspace_id)
            })
        })
        .map(|candidate| candidate.agent_status)
        .max_by_key(|status| status_priority(*status))
        .unwrap_or(workspace.agent_status)
}

pub(in crate::client::shell) fn workspace_rows(
    workspace: &ClientShellWorkspace,
    status: crate::api::schema::AgentStatus,
    indented: bool,
    config: &SpacesSidebarConfig,
) -> Vec<Vec<crate::ui::ResolvedToken>> {
    let label = if indented && !workspace.custom_label {
        workspace
            .branch
            .as_deref()
            .and_then(|branch| branch.strip_prefix("worktree/").or(Some(branch)))
            .unwrap_or(&workspace.label)
    } else {
        &workspace.label
    };
    let token_values = workspace.tokens.iter().cloned().collect::<HashMap<_, _>>();
    crate::ui::sidebar_space_rows(
        config,
        crate::ui::SpaceTokenContext {
            workspace: label,
            branch: workspace.branch.as_deref(),
            state_text: status_text(status),
            ahead_behind: workspace.git_ahead_behind,
            tokens: &token_values,
            suppress_git_details: indented,
        },
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::client::shell) struct WorkspaceAgentCounts {
    pub(in crate::client::shell) total: usize,
    pub(in crate::client::shell) blocked: usize,
    pub(in crate::client::shell) working: usize,
    pub(in crate::client::shell) done: usize,
}

impl WorkspaceAgentCounts {
    fn record(&mut self, status: crate::api::schema::AgentStatus) {
        use crate::api::schema::AgentStatus;
        self.total += 1;
        match status {
            AgentStatus::Blocked => self.blocked += 1,
            AgentStatus::Working => self.working += 1,
            AgentStatus::Done => self.done += 1,
            AgentStatus::Idle | AgentStatus::Unknown => {}
        }
    }

    fn merge(&mut self, other: Self) {
        self.total += other.total;
        self.blocked += other.blocked;
        self.working += other.working;
        self.done += other.done;
    }
}

pub(in crate::client::shell) fn workspace_agent_counts_map(
    snapshot: &ClientShellSnapshot,
) -> HashMap<&str, WorkspaceAgentCounts> {
    let mut counts = HashMap::<&str, WorkspaceAgentCounts>::new();
    for agent in &snapshot.agents {
        counts
            .entry(agent.workspace_id.as_str())
            .or_default()
            .record(agent.agent_status);
    }
    counts
}

pub(in crate::client::shell) fn displayed_workspace_agent_counts(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
    collapsed_groups: &HashSet<String>,
    counts_by_workspace: &HashMap<&str, WorkspaceAgentCounts>,
) -> WorkspaceAgentCounts {
    if counts_by_workspace.is_empty() {
        return WorkspaceAgentCounts::default();
    }
    let mut counts = counts_by_workspace
        .get(workspace.workspace_id.as_str())
        .copied()
        .unwrap_or_default();
    let Some(worktree) = workspace
        .worktree
        .as_ref()
        .filter(|worktree| !worktree.is_linked_worktree)
    else {
        return counts;
    };
    if !collapsed_groups.contains(&worktree.key) {
        return counts;
    }
    for candidate in &snapshot.workspaces {
        if candidate.workspace_id == workspace.workspace_id {
            continue;
        }
        if candidate
            .worktree
            .as_ref()
            .is_some_and(|member| member.key == worktree.key && member.is_linked_worktree)
        {
            if let Some(child_counts) = counts_by_workspace.get(candidate.workspace_id.as_str()) {
                counts.merge(*child_counts);
            }
        }
    }
    counts
}

struct AgentCountPill {
    primary: String,
    secondary: String,
    primary_fg: ratatui::style::Color,
    secondary_fg: ratatui::style::Color,
    bold_primary: bool,
    alert: bool,
}

impl AgentCountPill {
    fn from_counts(
        counts: WorkspaceAgentCounts,
        palette: &Palette,
        highlighted: bool,
    ) -> Option<Self> {
        if counts.total == 0 {
            return None;
        }
        let secondary_fg = if highlighted {
            palette.subtext0
        } else {
            palette.overlay0
        };
        if counts.blocked > 0 {
            let primary = format!("!{}", counts.blocked);
            let secondary = if counts.total > 1 {
                format!("/{}", counts.total)
            } else {
                String::new()
            };
            return Some(Self {
                primary,
                secondary,
                primary_fg: palette.red,
                secondary_fg: palette.subtext0,
                bold_primary: true,
                alert: true,
            });
        }
        if counts.working > 0 {
            let (primary, secondary) = if counts.working < counts.total {
                (counts.working.to_string(), format!("/{}", counts.total))
            } else {
                (counts.total.to_string(), String::new())
            };
            return Some(Self {
                primary,
                secondary,
                primary_fg: palette.yellow,
                secondary_fg,
                bold_primary: true,
                alert: false,
            });
        }
        if counts.done > 0 {
            let (primary, secondary) = if counts.done < counts.total {
                (counts.done.to_string(), format!("/{}", counts.total))
            } else {
                (counts.total.to_string(), String::new())
            };
            return Some(Self {
                primary,
                secondary,
                primary_fg: palette.teal,
                secondary_fg,
                bold_primary: true,
                alert: false,
            });
        }
        Some(Self {
            primary: counts.total.to_string(),
            secondary: String::new(),
            primary_fg: palette.overlay1,
            secondary_fg,
            bold_primary: false,
            alert: false,
        })
    }

    fn content_width(&self) -> u16 {
        display_width(&self.primary).saturating_add(display_width(&self.secondary))
    }

    fn pill_width(&self) -> u16 {
        self.content_width().saturating_add(2)
    }

    fn background(
        &self,
        row_bg: ratatui::style::Color,
        palette: &Palette,
        highlighted: bool,
    ) -> ratatui::style::Color {
        if self.alert {
            if let (
                ratatui::style::Color::Rgb(br, bg, bb),
                ratatui::style::Color::Rgb(ar, ag, ab),
            ) = (row_bg, palette.red)
            {
                let blend = |base: u8, accent: u8| -> u8 {
                    ((u16::from(base) * 80 + u16::from(accent) * 20) / 100) as u8
                };
                return ratatui::style::Color::Rgb(blend(br, ar), blend(bg, ag), blend(bb, ab));
            }
        }
        let candidate = if highlighted {
            palette.surface1
        } else {
            palette.surface0
        };
        if candidate == ratatui::style::Color::Reset {
            row_bg
        } else {
            candidate
        }
    }

    fn render(
        &self,
        buffer: &mut Buffer,
        x: u16,
        y: u16,
        row_bg: ratatui::style::Color,
        palette: &Palette,
        highlighted: bool,
    ) {
        let width = self.pill_width();
        let pill_bg = self.background(row_bg, palette, highlighted);
        buffer.set_style(Rect::new(x, y, width, 1), Style::default().bg(pill_bg));
        put_text(buffer, x, y, 1, " ", Style::default().bg(pill_bg));
        let primary_x = x.saturating_add(1);
        let primary_w = display_width(&self.primary);
        let mut primary_style = Style::default().fg(self.primary_fg).bg(pill_bg);
        if self.bold_primary {
            primary_style = primary_style.add_modifier(Modifier::BOLD);
        }
        put_text(
            buffer,
            primary_x,
            y,
            primary_w,
            &self.primary,
            primary_style,
        );
        let secondary_x = primary_x.saturating_add(primary_w);
        if !self.secondary.is_empty() {
            let secondary_w = display_width(&self.secondary);
            put_text(
                buffer,
                secondary_x,
                y,
                secondary_w,
                &self.secondary,
                Style::default().fg(self.secondary_fg).bg(pill_bg),
            );
            put_text(
                buffer,
                secondary_x.saturating_add(secondary_w),
                y,
                1,
                " ",
                Style::default().bg(pill_bg),
            );
        } else {
            put_text(buffer, secondary_x, y, 1, " ", Style::default().bg(pill_bg));
        }
    }
}

// Render helper accepts explicit pure state inputs to keep rendering stateless and allocation-free.
#[allow(clippy::too_many_arguments)]
pub(in crate::client::shell) fn render_workspace_rows(
    buffer: &mut Buffer,
    area: Rect,
    status: crate::api::schema::AgentStatus,
    agent_counts: WorkspaceAgentCounts,
    has_group_toggle: bool,
    indicators: crate::config::StatusIndicatorStyle,
    entry: &WorkspaceEntry,
    rows: Vec<Vec<crate::ui::ResolvedToken>>,
    focused: bool,
    selected: bool,
    navigating: bool,
    dragged: bool,
    palette: &Palette,
) {
    let inset = area.width >= 4;
    let card_x = if inset {
        area.x.saturating_add(1)
    } else {
        area.x
    };
    let card_right = if inset {
        area.right().saturating_sub(1)
    } else {
        area.right()
    };
    let text_right = card_right.saturating_sub(1);
    let highlighted = focused || dragged || selected;
    let pill = AgentCountPill::from_counts(agent_counts, palette, highlighted);
    let row0_prefix_width = if entry.indented { 5 } else { 2 };
    let row0_text_start = card_x.saturating_add(row0_prefix_width);
    // Reserve space for the right-aligned pill on row 0 while preserving at least
    // 4 columns for the status dot + truncated workspace label.
    let pill_right = if has_group_toggle {
        text_right.saturating_sub(1)
    } else {
        text_right
    };
    let pill_placement = pill.as_ref().and_then(|pill| {
        let width = pill.pill_width();
        let pill_x = pill_right.checked_sub(width)?;
        let gap_x = pill_x.checked_sub(1)?;
        (gap_x >= row0_text_start.saturating_add(4)).then_some((pill_x, gap_x))
    });

    for (row_index, row) in rows.iter().enumerate() {
        let y = area.y + row_index as u16;
        if y >= area.bottom() {
            break;
        }
        let mut x = card_x;
        if entry.indented {
            let prefix = if row_index == 0 {
                if entry.last_child {
                    "  └─ "
                } else {
                    "  ├─ "
                }
            } else if entry.last_child {
                "       "
            } else {
                "  │    "
            };
            x = put_segment(
                buffer,
                x,
                y,
                text_right,
                prefix,
                Style::default().fg(palette.overlay0),
            );
        } else if row_index == 0 {
            x = x.saturating_add(2);
        } else {
            x = x.saturating_add(4);
        }
        let workspace_style = Style::default()
            .fg(if highlighted {
                palette.text
            } else {
                palette.subtext0
            })
            .add_modifier(if highlighted {
                Modifier::BOLD
            } else {
                Modifier::empty()
            });
        let secondary_style = Style::default().fg(if focused {
            palette.overlay1
        } else {
            palette.overlay0
        });
        let row_right = if row_index == 0 {
            if let Some((_, gap_x)) = pill_placement {
                gap_x
            } else if has_group_toggle {
                text_right.saturating_sub(1)
            } else {
                text_right
            }
        } else {
            text_right
        };
        let avail = row_right.saturating_sub(x);
        if avail > 0 {
            let spans = crate::ui::resolved_token_spans(
                row,
                (
                    status_icon(status, indicators),
                    Style::default().fg(status_color(status, palette)),
                ),
                Style::default().fg(status_color(status, palette)),
                workspace_style,
                secondary_style,
                Style::default().fg(palette.overlay1),
                palette,
                avail as usize,
            );
            Paragraph::new(Line::from(spans)).render(Rect::new(x, y, avail, 1), buffer);
        }
    }

    let (background, bar_color) = if selected {
        (
            Some(workspace_selection_background(palette)),
            Some(palette.mauve),
        )
    } else if dragged {
        (Some(palette.surface1), Some(palette.peach))
    } else if focused {
        (
            Some(workspace_active_background(palette, navigating)),
            Some(palette.accent),
        )
    } else {
        (None, None)
    };
    let row_bg = background.unwrap_or(palette.sidebar_bg);
    for y in area.y..area.bottom() {
        for x in card_x..card_right {
            buffer[(x, y)].set_bg(row_bg);
        }
        if let Some(accent) = bar_color {
            if card_x < card_right {
                if let Some(cell) = buffer.cell_mut((card_x, y)) {
                    cell.set_symbol("▎").set_fg(accent).set_bg(row_bg);
                }
            }
        }
    }
    if let (Some(pill), Some((pill_x, _))) = (pill, pill_placement) {
        if area.height > 0 {
            pill.render(buffer, pill_x, area.y, row_bg, palette, highlighted);
        }
    }
}
