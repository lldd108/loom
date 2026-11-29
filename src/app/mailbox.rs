use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::api::schema::{AgentMessage, MessageKind, MessageState};

const MAX_MAILBOX_MESSAGES: usize = 2000;
const INLINE_WAKE_MAX_CHARS: usize = 280;
const PREVIEW_MAX_CHARS: usize = 120;
const MULTI_SUMMARY_LIMIT: usize = 4;
pub(crate) const MAIL_WAKE_COOLDOWN: Duration = Duration::from_secs(2);

pub(crate) struct EnqueueMessageInput {
    pub(crate) from_pane_id: Option<String>,
    pub(crate) from_workspace_id: Option<String>,
    pub(crate) from_label: String,
    pub(crate) to_terminal_id: String,
    pub(crate) to_pane_id: String,
    pub(crate) to_workspace_id: String,
    pub(crate) to_label: String,
    pub(crate) kind: MessageKind,
    pub(crate) title: Option<String>,
    pub(crate) reply_to: Option<String>,
    pub(crate) body: String,
    pub(crate) wake: bool,
}

#[derive(Debug, Default)]
pub(crate) struct AgentMailbox {
    next_seq: u64,
    messages: VecDeque<AgentMessage>,
    pending_wake_terminals: HashSet<String>,
    last_wake_at: HashMap<String, Instant>,
}

impl AgentMailbox {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// O(1) check used on the hot server loop path.
    pub(crate) fn has_pending_wakes(&self) -> bool {
        !self.pending_wake_terminals.is_empty()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Latest task summary and unread count for an agent terminal.
    /// Fast-paths in O(1) when the mailbox has no messages.
    pub(crate) fn agent_task_summary(&self, terminal_id: &str) -> (Option<String>, usize) {
        if self.messages.is_empty() {
            return (None, 0);
        }
        let mut latest_task: Option<&AgentMessage> = None;
        let mut unread = 0usize;
        for message in &self.messages {
            if message.to_terminal_id != terminal_id {
                continue;
            }
            if message.state != MessageState::Read {
                unread += 1;
            }
            if message.kind == MessageKind::Task {
                latest_task = Some(message);
            }
        }
        let task_title = latest_task.map(|msg| {
            msg.title
                .as_deref()
                .map(|t| compact_preview(t, 48))
                .unwrap_or_else(|| compact_preview(&msg.body, 48))
        });
        (task_title, unread)
    }

    pub(crate) fn pending_wake_terminal_ids(&self) -> Vec<String> {
        self.pending_wake_terminals.iter().cloned().collect()
    }

    pub(crate) fn enqueue(&mut self, input: EnqueueMessageInput) -> AgentMessage {
        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;
        let id = format!("m{seq}");
        let title = input
            .title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .or_else(|| derive_message_title(&input.body));
        let message = AgentMessage {
            id,
            seq,
            created_at_ms: unix_now_ms(),
            delivered_at_ms: None,
            read_at_ms: None,
            from_pane_id: input.from_pane_id,
            from_workspace_id: input.from_workspace_id,
            from_label: input.from_label,
            to_terminal_id: input.to_terminal_id.clone(),
            to_pane_id: input.to_pane_id,
            to_workspace_id: input.to_workspace_id,
            to_label: input.to_label,
            kind: input.kind,
            title,
            reply_to: input.reply_to,
            body: input.body,
            wake: input.wake,
            state: MessageState::Queued,
        };
        if message.wake {
            self.pending_wake_terminals.insert(input.to_terminal_id);
        }
        self.messages.push_back(message.clone());
        self.enforce_capacity();
        message
    }

    pub(crate) fn get(&self, id: &str) -> Option<&AgentMessage> {
        self.messages.iter().find(|message| message.id == id)
    }

    pub(crate) fn read_one(
        &mut self,
        id: &str,
        mark_read: bool,
        reader_terminal_id: Option<&str>,
    ) -> Option<AgentMessage> {
        let now_ms = unix_now_ms();
        let target = self.messages.iter_mut().find(|message| message.id == id)?;
        let should_mark = mark_read
            && reader_terminal_id
                .map(|terminal_id| terminal_id == target.to_terminal_id)
                .unwrap_or(true);
        let touched_terminal = if should_mark && target.state != MessageState::Read {
            target.state = MessageState::Read;
            target.read_at_ms = Some(now_ms);
            Some(target.to_terminal_id.clone())
        } else {
            None
        };
        let cloned = target.clone();
        if let Some(terminal_id) = touched_terminal {
            self.refresh_pending_wake_for(&terminal_id);
        }
        Some(cloned)
    }

    pub(crate) fn inbox_for_terminal(
        &mut self,
        terminal_id: &str,
        include_read: bool,
        mark_read: bool,
    ) -> Vec<AgentMessage> {
        let now_ms = unix_now_ms();
        let mut results = Vec::new();
        let mut marked_any = false;
        for message in &mut self.messages {
            if message.to_terminal_id != terminal_id {
                continue;
            }
            if !include_read && message.state == MessageState::Read {
                continue;
            }
            if mark_read && message.state != MessageState::Read {
                message.state = MessageState::Read;
                message.read_at_ms = Some(now_ms);
                marked_any = true;
            }
            results.push(message.clone());
        }
        if marked_any {
            self.refresh_pending_wake_for(terminal_id);
        }
        results
    }

    pub(crate) fn history(
        &self,
        workspace_id: Option<&str>,
        with_terminal_id: Option<&str>,
        with_pane_id: Option<&str>,
        reply_to: Option<&str>,
        limit: usize,
    ) -> Vec<AgentMessage> {
        let filtered: Vec<AgentMessage> = self
            .messages
            .iter()
            .filter(|message| {
                if let Some(ws) = workspace_id {
                    let in_ws = message.to_workspace_id == ws
                        || message.from_workspace_id.as_deref() == Some(ws);
                    if !in_ws {
                        return false;
                    }
                }
                if let Some(target_tid) = with_terminal_id {
                    let matches_to = message.to_terminal_id == target_tid;
                    let matches_from = with_pane_id
                        .is_some_and(|pane| message.from_pane_id.as_deref() == Some(pane));
                    if !matches_to && !matches_from {
                        return false;
                    }
                }
                if let Some(parent_id) = reply_to {
                    if message.reply_to.as_deref() != Some(parent_id) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        let cap = limit.clamp(1, 200);
        if filtered.len() > cap {
            filtered[filtered.len() - cap..].to_vec()
        } else {
            filtered
        }
    }

    pub(crate) fn can_wake_terminal_now(&self, terminal_id: &str, now: Instant) -> bool {
        self.last_wake_at
            .get(terminal_id)
            .is_none_or(|last| now.saturating_duration_since(*last) >= MAIL_WAKE_COOLDOWN)
    }

    pub(crate) fn pending_wake_messages(&self, terminal_id: &str) -> Vec<AgentMessage> {
        self.messages
            .iter()
            .filter(|message| {
                message.to_terminal_id == terminal_id
                    && message.wake
                    && message.state == MessageState::Queued
            })
            .cloned()
            .collect()
    }

    pub(crate) fn mark_wake_delivered(
        &mut self,
        terminal_id: &str,
        message_ids: &[String],
        now: Instant,
    ) {
        let now_ms = unix_now_ms();
        let delivered_set: HashSet<&str> = message_ids.iter().map(String::as_str).collect();
        for message in &mut self.messages {
            if message.to_terminal_id == terminal_id
                && delivered_set.contains(message.id.as_str())
                && message.state == MessageState::Queued
            {
                message.state = MessageState::Delivered;
                message.delivered_at_ms = Some(now_ms);
            }
        }
        self.last_wake_at.insert(terminal_id.to_owned(), now);
        self.refresh_pending_wake_for(terminal_id);
    }

    pub(crate) fn clear_pending_wake_for_closed_terminal(&mut self, terminal_id: &str) {
        self.pending_wake_terminals.remove(terminal_id);
        self.last_wake_at.remove(terminal_id);
    }

    fn refresh_pending_wake_for(&mut self, terminal_id: &str) {
        let still_pending = self.messages.iter().any(|message| {
            message.to_terminal_id == terminal_id
                && message.wake
                && message.state == MessageState::Queued
        });
        if still_pending {
            self.pending_wake_terminals.insert(terminal_id.to_owned());
        } else {
            self.pending_wake_terminals.remove(terminal_id);
        }
    }

    fn enforce_capacity(&mut self) {
        while self.messages.len() > MAX_MAILBOX_MESSAGES {
            if let Some(pos) = self
                .messages
                .iter()
                .position(|message| message.state == MessageState::Read)
            {
                self.messages.remove(pos);
            } else if let Some(evicted) = self.messages.pop_front() {
                self.refresh_pending_wake_for(&evicted.to_terminal_id);
            }
        }
    }
}

/// Format a batch of queued messages into a single clean wake-up prompt.
///
/// - 1 short single-line message: inline the full body directly.
/// - 1 long or multi-line message: inline a compact preview and point to `loom msg read <id>`.
/// - Multiple messages: coalesce into a single digest pointing to `loom msg inbox`.
pub(crate) fn format_wake_prompt(messages: &[AgentMessage]) -> Option<String> {
    match messages {
        [] => None,
        [single] => {
            let trimmed = single.body.trim();
            let single_line = !trimmed.contains('\n') && !trimmed.contains('\r');
            let char_count = trimmed.chars().count();
            if single_line && char_count <= INLINE_WAKE_MAX_CHARS {
                if single.kind == MessageKind::Question {
                    Some(format!(
                        "[Loom Mail #{} from {} ({})] {} — Reply with: loom msg reply {} \"<answer>\"",
                        single.id,
                        single.from_label,
                        single.kind.as_str(),
                        trimmed,
                        single.id,
                    ))
                } else {
                    Some(format!(
                        "[Loom Mail #{} from {} ({})] {}",
                        single.id,
                        single.from_label,
                        single.kind.as_str(),
                        trimmed,
                    ))
                }
            } else {
                let summary = single
                    .title
                    .as_deref()
                    .map(|title| compact_preview(title, PREVIEW_MAX_CHARS))
                    .unwrap_or_else(|| compact_preview(trimmed, PREVIEW_MAX_CHARS));
                Some(format!(
                    "[Loom Mail #{} from {} ({}): \"{}\" — Run `loom msg read {}` to read the full brief.]",
                    single.id,
                    single.from_label,
                    single.kind.as_str(),
                    summary,
                    single.id,
                ))
            }
        }
        many => {
            let mut summary = many
                .iter()
                .take(MULTI_SUMMARY_LIMIT)
                .map(|message| {
                    format!(
                        "#{} {} {}",
                        message.id,
                        message.from_label,
                        message.kind.as_str()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            if many.len() > MULTI_SUMMARY_LIMIT {
                summary.push_str(&format!(", +{} more", many.len() - MULTI_SUMMARY_LIMIT));
            }
            Some(format!(
                "[Loom Mail: {} new messages ({}) — Run `loom msg inbox` to read them.]",
                many.len(),
                summary,
            ))
        }
    }
}

fn derive_message_title(body: &str) -> Option<String> {
    let first = body.lines().map(str::trim).find(|line| !line.is_empty())?;
    let stripped = first.trim_start_matches('#').trim();
    if stripped.is_empty() {
        return None;
    }
    Some(compact_preview(stripped, 72))
}

fn compact_preview(text: &str, max_chars: usize) -> String {
    let mut normalized = String::new();
    let mut prev_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space && !normalized.is_empty() {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    let trimmed = normalized.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input(to: &str, kind: MessageKind, body: &str, wake: bool) -> EnqueueMessageInput {
        EnqueueMessageInput {
            from_pane_id: Some("w1:p2".into()),
            from_workspace_id: Some("w1".into()),
            from_label: "worker-fe".into(),
            to_terminal_id: to.into(),
            to_pane_id: "w1:p1".into(),
            to_workspace_id: "w1".into(),
            to_label: "leader".into(),
            kind,
            title: None,
            reply_to: None,
            body: body.into(),
            wake,
        }
    }

    #[test]
    fn enqueue_deliver_and_read_updates_pending_wake_set() {
        let mut mailbox = AgentMailbox::new();
        assert!(!mailbox.has_pending_wakes());

        let m1 = mailbox.enqueue(sample_input("t1", MessageKind::Report, "tests pass", true));
        assert!(mailbox.has_pending_wakes());
        assert_eq!(mailbox.pending_wake_messages("t1").len(), 1);

        let now = Instant::now();
        mailbox.mark_wake_delivered("t1", std::slice::from_ref(&m1.id), now);
        assert!(!mailbox.has_pending_wakes());
        assert!(!mailbox.can_wake_terminal_now("t1", now + Duration::from_millis(500)));
        assert!(mailbox.can_wake_terminal_now("t1", now + MAIL_WAKE_COOLDOWN));

        let inbox = mailbox.inbox_for_terminal("t1", false, true);
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].state, MessageState::Read);
        assert!(mailbox.inbox_for_terminal("t1", false, true).is_empty());
        assert_eq!(mailbox.inbox_for_terminal("t1", true, false).len(), 1);
    }

    #[test]
    fn no_wake_message_never_enters_pending_wake_set() {
        let mut mailbox = AgentMailbox::new();
        mailbox.enqueue(sample_input("t1", MessageKind::Info, "fyi", false));
        assert!(!mailbox.has_pending_wakes());
        assert_eq!(mailbox.inbox_for_terminal("t1", false, false).len(), 1);
    }

    #[test]
    fn wake_prompt_inlines_short_and_coalesces_batches() {
        let mut mailbox = AgentMailbox::new();
        let q = mailbox.enqueue(sample_input(
            "t1",
            MessageKind::Question,
            "Use JWT or cookies?",
            true,
        ));
        let single_prompt = format_wake_prompt(std::slice::from_ref(&q)).unwrap();
        assert!(single_prompt.contains("[Loom Mail #m1 from worker-fe (question)]"));
        assert!(single_prompt.contains("Use JWT or cookies?"));
        assert!(single_prompt.contains("loom msg reply m1"));

        let long_body = "line 1\nline 2\nline 3";
        let long_msg = mailbox.enqueue(sample_input("t1", MessageKind::Report, long_body, true));
        let long_prompt = format_wake_prompt(std::slice::from_ref(&long_msg)).unwrap();
        assert!(long_prompt.contains("loom msg read m2"));

        let batch = mailbox.pending_wake_messages("t1");
        let batch_prompt = format_wake_prompt(&batch).unwrap();
        assert!(batch_prompt.contains("2 new messages"));
        assert!(batch_prompt.contains("loom msg inbox"));
    }
}
