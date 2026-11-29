use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::Palette;

/// Render Markdown text into wrapped styled `ratatui` lines using Loom's palette.
///
/// Pure function: no I/O, safe to cache per `(content, width)`.
pub(crate) fn render_markdown_lines(
    body: &str,
    max_width: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let width = max_width.max(16);
    let mut out = Vec::new();
    let lines: Vec<&str> = body.lines().collect();
    let mut i = 0;

    let base_style = Style::default().fg(palette.text).bg(palette.panel_bg);
    let dim_style = Style::default().fg(palette.overlay0).bg(palette.panel_bg);
    let subtext_style = Style::default().fg(palette.subtext0).bg(palette.panel_bg);

    while i < lines.len() {
        let raw = lines[i].trim_end();
        let trimmed = raw.trim();

        // Blank line (avoid collapsing all spacing, just skip redundant consecutive blanks)
        if trimmed.is_empty() {
            if !out.is_empty() && !line_is_blank(out.last()) {
                out.push(Line::raw(""));
            }
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~)
        if let Some(fence_char) = fence_opener(trimmed) {
            let lang = trimmed.trim_start_matches(fence_char).trim();
            let code_bg = palette.surface0;
            let gutter_style = Style::default().fg(palette.accent).bg(code_bg);
            let code_style = Style::default().fg(palette.text).bg(code_bg);
            if !lang.is_empty() {
                out.push(Line::from(vec![
                    Span::styled(
                        "╭─ ",
                        Style::default().fg(palette.surface1).bg(palette.panel_bg),
                    ),
                    Span::styled(
                        lang.to_owned(),
                        Style::default()
                            .fg(palette.mauve)
                            .bg(palette.panel_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
            }
            i += 1;
            while i < lines.len() {
                let code_raw = lines[i].trim_end();
                if is_fence_closer(code_raw.trim(), fence_char) {
                    i += 1;
                    break;
                }
                let expanded = code_raw.replace('\t', "    ");
                let chunks = wrap_plain_str(&expanded, width.saturating_sub(3).max(8));
                for chunk in chunks {
                    let pad = width
                        .saturating_sub(2)
                        .saturating_sub(UnicodeWidthStr::width(chunk.as_str()));
                    let mut spans = vec![
                        Span::styled("▏ ", gutter_style),
                        Span::styled(chunk, code_style),
                    ];
                    if pad > 0 {
                        spans.push(Span::styled(" ".repeat(pad), code_style));
                    }
                    out.push(Line::from(spans));
                }
                i += 1;
            }
            out.push(Line::raw(""));
            continue;
        }

        // Horizontal rule (---, ***, ___)
        if is_horizontal_rule(trimmed) {
            let rule_len = width.saturating_sub(2).max(4);
            out.push(Line::from(Span::styled(
                "─".repeat(rule_len),
                Style::default().fg(palette.surface1).bg(palette.panel_bg),
            )));
            i += 1;
            continue;
        }

        // ATX Headings (# .. ######)
        if let Some((level, heading_text)) = parse_heading(trimmed) {
            if !out.is_empty() && !line_is_blank(out.last()) {
                out.push(Line::raw(""));
            }
            let (prefix, style) = match level {
                1 => (
                    "▌ ",
                    Style::default()
                        .fg(palette.accent)
                        .bg(palette.panel_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                2 => (
                    "## ",
                    Style::default()
                        .fg(palette.mauve)
                        .bg(palette.panel_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                _ => (
                    "### ",
                    Style::default()
                        .fg(palette.text)
                        .bg(palette.panel_bg)
                        .add_modifier(Modifier::BOLD),
                ),
            };
            let prefix_w = UnicodeWidthStr::width(prefix);
            let spans = parse_inline_spans(heading_text, style, palette);
            let wrapped = wrap_styled_spans(&spans, width.saturating_sub(prefix_w).max(8));
            for (idx, line_spans) in wrapped.into_iter().enumerate() {
                let mut row = Vec::with_capacity(line_spans.len() + 1);
                if idx == 0 {
                    row.push(Span::styled(prefix.to_owned(), style));
                } else {
                    row.push(Span::styled(" ".repeat(prefix_w), style));
                }
                row.extend(line_spans);
                out.push(Line::from(row));
            }
            if level == 1 {
                let rule_len = width.saturating_sub(2).clamp(8, 48);
                out.push(Line::from(Span::styled(
                    "━".repeat(rule_len),
                    Style::default().fg(palette.surface1).bg(palette.panel_bg),
                )));
            }
            i += 1;
            continue;
        }

        // Markdown table (header row + separator row like |---|---|)
        if i + 1 < lines.len()
            && looks_like_table_row(trimmed)
            && is_table_separator(lines[i + 1].trim())
        {
            let mut table_rows: Vec<Vec<String>> = Vec::new();
            table_rows.push(split_table_row(trimmed));
            i += 2; // skip header + separator
            while i < lines.len() && looks_like_table_row(lines[i].trim()) {
                table_rows.push(split_table_row(lines[i].trim()));
                i += 1;
            }
            render_table(&table_rows, width, palette, &mut out);
            out.push(Line::raw(""));
            continue;
        }

        // Blockquote (> ...)
        if let Some(quote_body) = trimmed.strip_prefix('>') {
            let quote_text = quote_body.trim_start();
            let quote_style = subtext_style.add_modifier(Modifier::ITALIC);
            let bar = Span::styled(
                "▎ ",
                Style::default().fg(palette.accent).bg(palette.panel_bg),
            );
            let spans = parse_inline_spans(quote_text, quote_style, palette);
            for line_spans in wrap_styled_spans(&spans, width.saturating_sub(2).max(8)) {
                let mut row = Vec::with_capacity(line_spans.len() + 1);
                row.push(bar.clone());
                row.extend(line_spans);
                out.push(Line::from(row));
            }
            i += 1;
            continue;
        }

        // Unordered or ordered list item
        if let Some((indent_cols, marker, item_text)) = parse_list_item(raw) {
            let indent = " ".repeat(indent_cols.min(8));
            let marker_style = Style::default()
                .fg(palette.accent)
                .bg(palette.panel_bg)
                .add_modifier(Modifier::BOLD);
            let prefix_w = indent.len() + UnicodeWidthStr::width(marker.as_str()) + 1;
            let spans = parse_inline_spans(item_text, base_style, palette);
            let wrapped = wrap_styled_spans(&spans, width.saturating_sub(prefix_w).max(8));
            for (idx, line_spans) in wrapped.into_iter().enumerate() {
                let mut row = Vec::with_capacity(line_spans.len() + 2);
                if idx == 0 {
                    if !indent.is_empty() {
                        row.push(Span::styled(indent.clone(), dim_style));
                    }
                    row.push(Span::styled(format!("{marker} "), marker_style));
                } else {
                    row.push(Span::styled(" ".repeat(prefix_w), base_style));
                }
                row.extend(line_spans);
                out.push(Line::from(row));
            }
            i += 1;
            continue;
        }

        // Normal paragraph line
        let spans = parse_inline_spans(trimmed, base_style, palette);
        for line_spans in wrap_styled_spans(&spans, width) {
            out.push(Line::from(line_spans));
        }
        i += 1;
    }

    while out.last().is_some_and(|l| line_is_blank(Some(l))) {
        out.pop();
    }
    if out.is_empty() {
        out.push(Line::from(Span::styled("(空文件)", dim_style)));
    }
    out
}

fn line_is_blank(line: Option<&Line<'_>>) -> bool {
    let Some(line) = line else {
        return false;
    };
    line.spans.iter().all(|span| span.content.trim().is_empty())
}

fn fence_opener(trimmed: &str) -> Option<char> {
    if trimmed.starts_with("```") {
        Some('`')
    } else if trimmed.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

fn is_fence_closer(trimmed: &str, fence_char: char) -> bool {
    let count = trimmed.chars().take_while(|&c| c == fence_char).count();
    count >= 3 && trimmed[count..].trim().is_empty()
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if matches!(ch, '-' | '*' | '_') {
            match marker {
                None => {
                    marker = Some(ch);
                    count = 1;
                }
                Some(m) if m == ch => count += 1,
                _ => return false,
            }
        } else {
            return false;
        }
    }
    count >= 3
}

fn parse_heading(trimmed: &str) -> Option<(usize, &str)> {
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with(' ') && !rest.is_empty() {
        return None;
    }
    Some((hashes, rest.trim()))
}

fn parse_list_item(raw: &str) -> Option<(usize, String, &str)> {
    let leading_spaces = raw.chars().take_while(|&c| c == ' ' || c == '\t').count();
    let trimmed = raw.trim_start();
    // Checkbox list item `- [ ] ` / `- [x] `
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(bullet) {
            if let Some(task_rest) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                return Some((leading_spaces, "☑".to_owned(), task_rest.trim()));
            }
            if let Some(task_rest) = rest.strip_prefix("[ ] ") {
                return Some((leading_spaces, "☐".to_owned(), task_rest.trim()));
            }
            return Some((leading_spaces, "•".to_owned(), rest.trim()));
        }
    }
    // Ordered list item `1. ` or `1) `
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len > 0 && digits_len <= 4 {
        let after = &trimmed[digits_len..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            let marker = format!("{}.", &trimmed[..digits_len]);
            return Some((leading_spaces, marker, rest.trim()));
        }
    }
    None
}

fn looks_like_table_row(trimmed: &str) -> bool {
    trimmed.contains('|') && trimmed.len() >= 3
}

fn is_table_separator(trimmed: &str) -> bool {
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn split_table_row(trimmed: &str) -> Vec<String> {
    let stripped = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed);
    stripped
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect()
}

fn render_table(
    rows: &[Vec<String>],
    max_width: usize,
    palette: &Palette,
    out: &mut Vec<Line<'static>>,
) {
    let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if col_count == 0 {
        return;
    }
    let mut col_widths = vec![3usize; col_count];
    for row in rows {
        for (c, cell) in row.iter().enumerate() {
            let plain = strip_inline_markers(cell);
            col_widths[c] = col_widths[c].max(UnicodeWidthStr::width(plain.as_str()));
        }
    }
    let separators_w = col_count.saturating_sub(1) * 3 + 2;
    let budget = max_width.saturating_sub(separators_w).max(col_count * 4);
    let total: usize = col_widths.iter().sum();
    if total > budget {
        for w in &mut col_widths {
            *w = ((*w * budget) / total.max(1)).max(4);
        }
    }

    let border_style = Style::default().fg(palette.surface1).bg(palette.panel_bg);
    let header_style = Style::default()
        .fg(palette.accent)
        .bg(palette.panel_bg)
        .add_modifier(Modifier::BOLD);
    let cell_style = Style::default().fg(palette.text).bg(palette.panel_bg);

    for (row_idx, row) in rows.iter().enumerate() {
        let mut spans = vec![Span::styled(" ", border_style)];
        let style = if row_idx == 0 {
            header_style
        } else {
            cell_style
        };
        for (c, col_w) in col_widths.iter().enumerate() {
            if c > 0 {
                spans.push(Span::styled(" │ ", border_style));
            }
            let raw_cell = row.get(c).map(String::as_str).unwrap_or("");
            let plain = strip_inline_markers(raw_cell);
            let fitted = fit_cell_width(&plain, *col_w);
            spans.push(Span::styled(fitted, style));
        }
        out.push(Line::from(spans));
        if row_idx == 0 {
            let mut sep = String::from(" ");
            for (c, col_w) in col_widths.iter().enumerate() {
                if c > 0 {
                    sep.push_str("─┼─");
                }
                sep.push_str(&"─".repeat(*col_w));
            }
            out.push(Line::from(Span::styled(sep, border_style)));
        }
    }
}

fn fit_cell_width(text: &str, col_w: usize) -> String {
    let w = UnicodeWidthStr::width(text);
    if w <= col_w {
        let mut s = text.to_owned();
        s.push_str(&" ".repeat(col_w - w));
        return s;
    }
    let mut out = String::new();
    let mut used = 0usize;
    let target = col_w.saturating_sub(1);
    for ch in text.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > target {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    used += 1;
    if used < col_w {
        out.push_str(&" ".repeat(col_w - used));
    }
    out
}

fn strip_inline_markers(text: &str) -> String {
    text.replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .replace("~~", "")
}

/// Parse inline Markdown spans: `` `code` ``, `**bold**`, `*italic*`, `~~strike~~`, `[label](url)`.
fn parse_inline_spans(text: &str, base: Style, palette: &Palette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    let code_style = Style::default()
        .fg(palette.accent)
        .bg(palette.surface0)
        .add_modifier(Modifier::BOLD);
    let bold_style = base.add_modifier(Modifier::BOLD);
    let italic_style = base.add_modifier(Modifier::ITALIC);
    let strike_style = Style::default()
        .fg(palette.overlay0)
        .bg(palette.panel_bg)
        .add_modifier(Modifier::CROSSED_OUT);
    let link_label_style = Style::default()
        .fg(palette.accent)
        .bg(palette.panel_bg)
        .add_modifier(Modifier::UNDERLINED);
    let link_url_style = Style::default().fg(palette.overlay0).bg(palette.panel_bg);

    let flush = |buf: &mut String, spans: &mut Vec<Span<'static>>| {
        if !buf.is_empty() {
            spans.push(Span::styled(std::mem::take(buf), base));
        }
    };

    while i < bytes.len() {
        let rest = &text[i..];

        // Inline code: `...`
        if let Some(after_tick) = rest.strip_prefix('`') {
            if let Some(end) = after_tick.find('`') {
                flush(&mut buf, &mut spans);
                let code = &after_tick[..end];
                spans.push(Span::styled(code.to_owned(), code_style));
                i += end + 2;
                continue;
            }
        }

        // Bold: **...**
        if let Some(after_bold) = rest.strip_prefix("**") {
            if let Some(end) = after_bold.find("**") {
                if end > 0 {
                    flush(&mut buf, &mut spans);
                    spans.push(Span::styled(after_bold[..end].to_owned(), bold_style));
                    i += end + 4;
                    continue;
                }
            }
        }

        // Strikethrough: ~~...~~
        if let Some(after_strike) = rest.strip_prefix("~~") {
            if let Some(end) = after_strike.find("~~") {
                if end > 0 {
                    flush(&mut buf, &mut spans);
                    spans.push(Span::styled(after_strike[..end].to_owned(), strike_style));
                    i += end + 4;
                    continue;
                }
            }
        }

        // Link: [label](url)
        if let Some(after_bracket) = rest.strip_prefix('[') {
            if let Some(close_bracket) = after_bracket.find("](") {
                let label = &after_bracket[..close_bracket];
                let after_open_paren = &after_bracket[close_bracket + 2..];
                if let Some(close_paren) = after_open_paren.find(')') {
                    let url = &after_open_paren[..close_paren];
                    if !label.is_empty() && !url.is_empty() {
                        flush(&mut buf, &mut spans);
                        spans.push(Span::styled(label.to_owned(), link_label_style));
                        if !url.starts_with("file://") {
                            spans.push(Span::styled(format!(" ({url})"), link_url_style));
                        }
                        i += 1 + close_bracket + 2 + close_paren + 1;
                        continue;
                    }
                }
            }
        }

        // Italic: *...*
        if rest.starts_with('*') && !rest.starts_with("**") {
            if let Some(end) = rest[1..].find('*') {
                if end > 0 && !rest[1..1 + end].starts_with(' ') {
                    flush(&mut buf, &mut spans);
                    spans.push(Span::styled(rest[1..1 + end].to_owned(), italic_style));
                    i += end + 2;
                    continue;
                }
            }
        }

        if let Some(ch) = rest.chars().next() {
            buf.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    flush(&mut buf, &mut spans);
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

fn wrap_plain_str(text: &str, max_width: usize) -> Vec<String> {
    let limit = max_width.max(4);
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;
    for ch in text.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if current_w + cw > limit && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            current_w = 0;
        }
        current.push(ch);
        current_w += cw;
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn wrap_styled_spans(spans: &[Span<'static>], max_width: usize) -> Vec<Vec<Span<'static>>> {
    let limit = max_width.max(4);
    let mut lines: Vec<Vec<Span<'static>>> = Vec::new();
    let mut current_line: Vec<Span<'static>> = Vec::new();
    let mut current_w = 0usize;

    for span in spans {
        let mut chunk = String::new();
        for ch in span.content.chars() {
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if current_w + cw > limit && (current_w > 0 || !chunk.is_empty()) {
                if !chunk.is_empty() {
                    current_line.push(Span::styled(std::mem::take(&mut chunk), span.style));
                }
                lines.push(std::mem::take(&mut current_line));
                current_w = 0;
                if ch == ' ' {
                    continue;
                }
            }
            chunk.push(ch);
            current_w += cw;
        }
        if !chunk.is_empty() {
            current_line.push(Span::styled(chunk, span.style));
        }
    }

    if !current_line.is_empty() || lines.is_empty() {
        lines.push(current_line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_lines(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn renders_headings_lists_code_and_tables() {
        let md = "\
# 标题一

普通段落带 **加粗** 和 `code` 以及 [文档](https://example.com)。

- 第一项
- [x] 已完成项

> 引用内容

```rust
let x = 1;
```

| 名称 | 状态 |
| --- | --- |
| leader | 运行中 |
";
        let palette = Palette::catppuccin();
        let rendered = render_markdown_lines(md, 60, &palette);
        let text = plain_lines(&rendered).join("\n");
        assert!(text.contains("▌ 标题一"), "{text}");
        assert!(text.contains("加粗"), "{text}");
        assert!(text.contains("code"), "{text}");
        assert!(text.contains("• 第一项"), "{text}");
        assert!(text.contains("☑ 已完成项"), "{text}");
        assert!(text.contains("▎ 引用内容"), "{text}");
        assert!(text.contains("▏ let x = 1;"), "{text}");
        assert!(text.contains("leader"), "{text}");
        assert!(text.contains("─┼─"), "{text}");
    }

    #[test]
    fn wraps_cjk_lines_within_width() {
        let md = "这是一段很长的中文测试文本用于验证自动换行不会超出终端渲染面板边界。";
        let palette = Palette::catppuccin();
        let rendered = render_markdown_lines(md, 20, &palette);
        assert!(rendered.len() >= 3);
        for line in rendered {
            let line_w: usize = line
                .spans
                .iter()
                .map(|s| UnicodeWidthStr::width(s.content.as_ref()))
                .sum();
            assert!(line_w <= 20, "line exceeded width: {line_w}");
        }
    }
}
