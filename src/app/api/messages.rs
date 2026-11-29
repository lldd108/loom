use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::api::schema::{
    MessageHistoryParams, MessageInboxParams, MessageKind, MessageReadParams, MessageReplyParams,
    MessageSendParams, ResponseResult,
};
use crate::app::mailbox::{format_wake_prompt, EnqueueMessageInput};
use crate::app::App;

use super::responses::{encode_error, encode_error_body, encode_success};

const MAIL_WAKE_SUBMIT_DELAY: Duration = Duration::from_millis(300);

#[cfg(windows)]
fn append_codex_paste_boundary(runtime: &crate::terminal::TerminalRuntime, text: &mut Vec<u8>) {
    let keys = match crate::app::api_helpers::encode_api_keys(runtime, &["right".to_string()]) {
        Ok(keys) => keys,
        Err(key) => {
            tracing::warn!(key = %key, "failed to encode Codex paste boundary key");
            return;
        }
    };
    if let Some(key) = keys.into_iter().find(|bytes| !bytes.is_empty()) {
        text.extend_from_slice(&key);
    }
}

struct CallerIdentity {
    pane_id: Option<String>,
    workspace_id: Option<String>,
    terminal_id: Option<String>,
    short_label: String,
    workspace_label: Option<String>,
}

impl CallerIdentity {
    fn label_for_workspace(&self, target_workspace_id: &str) -> String {
        if self.workspace_id.as_deref() == Some(target_workspace_id) {
            return self.short_label.clone();
        }
        match &self.workspace_label {
            Some(ws_label) if self.pane_id.is_some() => {
                format!("{ws_label}/{}", self.short_label)
            }
            _ => self.short_label.clone(),
        }
    }
}

impl App {
    pub(super) fn handle_message_send(&mut self, id: String, params: MessageSendParams) -> String {
        if params.body.trim().is_empty() {
            return encode_error(id, "empty_message_body", "message body must not be empty");
        }
        let caller = self.resolve_message_caller(
            params.caller_pane_id.as_deref(),
            params.caller_workspace_id.as_deref(),
        );
        let target_trimmed = params.target.trim();
        let resolved = match self
            .resolve_agent_target_with_context(target_trimmed, caller.workspace_id.as_deref())
        {
            Ok(resolved) => resolved,
            Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
        };

        let now = Instant::now();
        let to_workspace_id = self.public_workspace_id(resolved.ws_idx);
        let Some(to_pane_id) = self.public_pane_id(resolved.ws_idx, resolved.pane_id) else {
            return encode_error(
                id,
                "agent_not_found",
                format!("agent target {} not found", params.target),
            );
        };
        let to_label = self.agent_display_label(&resolved.terminal_id, &to_pane_id);
        let from_label = caller.label_for_workspace(&to_workspace_id);
        let msg = self.state.mailbox.enqueue(EnqueueMessageInput {
            from_pane_id: caller.pane_id,
            from_workspace_id: caller.workspace_id,
            from_label,
            to_terminal_id: resolved.terminal_id.clone(),
            to_pane_id,
            to_workspace_id,
            to_label,
            kind: params.kind,
            title: params.title,
            reply_to: params.reply_to,
            body: params.body,
            wake: params.wake,
        });
        if params.wake {
            self.try_deliver_agent_mail_to_terminal(&resolved.terminal_id, now);
        }
        self.render_dirty.request_generic();
        let latest = self.state.mailbox.get(&msg.id).cloned().unwrap_or(msg);
        encode_success(
            id,
            ResponseResult::MessageSent {
                messages: vec![latest],
            },
        )
    }

    pub(super) fn handle_message_reply(
        &mut self,
        id: String,
        params: MessageReplyParams,
    ) -> String {
        if params.body.trim().is_empty() {
            return encode_error(id, "empty_message_body", "reply body must not be empty");
        }
        let Some(original) = self.state.mailbox.get(&params.message_id).cloned() else {
            return encode_error(
                id,
                "message_not_found",
                format!("message {} not found", params.message_id),
            );
        };
        let caller = self.resolve_message_caller(
            params.caller_pane_id.as_deref(),
            params.caller_workspace_id.as_deref(),
        );
        // Mark the original message read if the replier is its recipient.
        if caller.terminal_id.as_deref() == Some(original.to_terminal_id.as_str()) {
            let _ = self
                .state
                .mailbox
                .read_one(&original.id, true, caller.terminal_id.as_deref());
        }

        let now = Instant::now();
        let (to_terminal_id, to_pane_id, to_workspace_id, to_label, should_wake) =
            if let Some(orig_from_pane) = original.from_pane_id.as_deref() {
                let resolved = match self.resolve_agent_target_with_context(
                    orig_from_pane,
                    original.from_workspace_id.as_deref(),
                ) {
                    Ok(resolved) => resolved,
                    Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
                };
                let to_workspace_id = self.public_workspace_id(resolved.ws_idx);
                let to_pane_id = self
                    .public_pane_id(resolved.ws_idx, resolved.pane_id)
                    .unwrap_or_else(|| orig_from_pane.to_owned());
                let to_label = self.agent_display_label(&resolved.terminal_id, &to_pane_id);
                (
                    resolved.terminal_id,
                    to_pane_id,
                    to_workspace_id,
                    to_label,
                    params.wake,
                )
            } else {
                // External/user sender: still store the reply so `--wait-reply` receives it cleanly.
                (
                    "user".to_owned(),
                    "user".to_owned(),
                    original
                        .from_workspace_id
                        .clone()
                        .unwrap_or_else(|| original.to_workspace_id.clone()),
                    original.from_label.clone(),
                    false,
                )
            };

        let from_label = caller.label_for_workspace(&to_workspace_id);
        let msg = self.state.mailbox.enqueue(EnqueueMessageInput {
            from_pane_id: caller.pane_id,
            from_workspace_id: caller.workspace_id,
            from_label,
            to_terminal_id: to_terminal_id.clone(),
            to_pane_id,
            to_workspace_id,
            to_label,
            kind: MessageKind::Reply,
            title: None,
            reply_to: Some(original.id),
            body: params.body,
            wake: should_wake,
        });
        if should_wake {
            self.try_deliver_agent_mail_to_terminal(&to_terminal_id, now);
        }
        self.render_dirty.request_generic();
        let latest = self.state.mailbox.get(&msg.id).cloned().unwrap_or(msg);
        encode_success(id, ResponseResult::MessageInfo { message: latest })
    }

    pub(super) fn handle_message_inbox(
        &mut self,
        id: String,
        params: MessageInboxParams,
    ) -> String {
        let caller = self.resolve_message_caller(
            params.caller_pane_id.as_deref(),
            params.caller_workspace_id.as_deref(),
        );
        let terminal_id = if let Some(target) = params.target.as_deref() {
            match self.resolve_agent_target_with_context(target, caller.workspace_id.as_deref()) {
                Ok(resolved) => resolved.terminal_id,
                Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
            }
        } else if let Some(tid) = caller.terminal_id {
            tid
        } else {
            return encode_error(
                id,
                "inbox_target_required",
                "specify --target <agent> when calling `loom msg inbox` outside a managed pane",
            );
        };

        let messages = self.state.mailbox.inbox_for_terminal(
            &terminal_id,
            params.include_read,
            params.mark_read,
        );
        if params.mark_read && !messages.is_empty() {
            self.render_dirty.request_generic();
        }
        encode_success(id, ResponseResult::MessageList { messages })
    }

    pub(super) fn handle_message_read(&mut self, id: String, params: MessageReadParams) -> String {
        let caller = self.resolve_message_caller(
            params.caller_pane_id.as_deref(),
            params.caller_workspace_id.as_deref(),
        );
        let Some(message) = self.state.mailbox.read_one(
            &params.message_id,
            params.mark_read,
            caller.terminal_id.as_deref(),
        ) else {
            return encode_error(
                id,
                "message_not_found",
                format!("message {} not found", params.message_id),
            );
        };
        if params.mark_read {
            self.render_dirty.request_generic();
        }
        encode_success(id, ResponseResult::MessageInfo { message })
    }

    pub(super) fn handle_message_history(
        &mut self,
        id: String,
        params: MessageHistoryParams,
    ) -> String {
        let caller = self.resolve_message_caller(
            params.caller_pane_id.as_deref(),
            params.caller_workspace_id.as_deref(),
        );
        let workspace_filter = if params.all_workspaces {
            None
        } else if let Some(ws_selector) = params.workspace.as_deref() {
            let Some(ws_idx) = self.resolve_workspace_selector(ws_selector) else {
                return encode_error(
                    id,
                    "workspace_not_found",
                    format!("workspace {ws_selector} not found"),
                );
            };
            Some(self.public_workspace_id(ws_idx))
        } else if params.reply_to.is_none() && params.with_agent.is_none() {
            caller.workspace_id.clone()
        } else {
            None
        };

        let (with_tid, with_pane) = if let Some(agent_target) = params.with_agent.as_deref() {
            match self
                .resolve_agent_target_with_context(agent_target, caller.workspace_id.as_deref())
            {
                Ok(resolved) => {
                    let pane_id = self.public_pane_id(resolved.ws_idx, resolved.pane_id);
                    (Some(resolved.terminal_id), pane_id)
                }
                Err(err) => return encode_error_body(id, self.agent_target_error_body(err)),
            }
        } else {
            (None, None)
        };

        let limit = params.limit.unwrap_or(50);
        let messages = self.state.mailbox.history(
            workspace_filter.as_deref(),
            with_tid.as_deref(),
            with_pane.as_deref(),
            params.reply_to.as_deref(),
            limit,
        );
        encode_success(id, ResponseResult::MessageList { messages })
    }

    /// Event-driven idle-safe delivery pass invoked by the server loop.
    ///
    /// Fast-paths in O(1) when no queued wake-ups exist so it never adds work
    /// on normal render or PTY ticks.
    pub(crate) fn flush_due_agent_mail(&mut self, now: Instant) -> bool {
        if !self.state.mailbox.has_pending_wakes() {
            return false;
        }
        let mut delivered_any = false;
        for terminal_id in self.state.mailbox.pending_wake_terminal_ids() {
            if self.try_deliver_agent_mail_to_terminal(&terminal_id, now) {
                delivered_any = true;
            }
        }
        delivered_any
    }

    fn try_deliver_agent_mail_to_terminal(&mut self, terminal_id: &str, now: Instant) -> bool {
        if !self.state.mailbox.can_wake_terminal_now(terminal_id, now) {
            return false;
        }
        let Some((ws_idx, pane_id)) = self.find_pane_for_terminal_id(terminal_id) else {
            self.state
                .mailbox
                .clear_pending_wake_for_closed_terminal(terminal_id);
            return false;
        };
        let Some(terminal) = self.state.terminals.get(terminal_id) else {
            self.state
                .mailbox
                .clear_pending_wake_for_closed_terminal(terminal_id);
            return false;
        };
        if !terminal.is_agent_terminal() || terminal.managed_agent_launch_pending() {
            return false;
        }
        // Only deliver when the target agent is genuinely settled (Idle, which
        // covers both API Idle and Done). Never interrupt Working or Blocked.
        if terminal.state != crate::detect::AgentState::Idle {
            return false;
        }
        let Some(expected_agent) = terminal.effective_known_agent() else {
            return false;
        };
        let Some(runtime) = self.lookup_runtime_sender(ws_idx, pane_id) else {
            return false;
        };
        if !super::super::agents::runtime_hosts_agent(runtime, expected_agent) {
            return false;
        }

        let pending = self.state.mailbox.pending_wake_messages(terminal_id);
        let Some(wake_prompt) = format_wake_prompt(&pending) else {
            return false;
        };

        if expected_agent == crate::detect::Agent::GithubCopilot {
            if let Ok(focus) = crate::ghostty::encode_focus(crate::ghostty::FocusEvent::Gained) {
                let _ = runtime.try_send_bytes(Bytes::from(focus));
            }
        }
        let (text, enter) =
            crate::app::api_helpers::encode_api_submission_parts(runtime, &wake_prompt);
        #[cfg(windows)]
        let text = if expected_agent == crate::detect::Agent::Codex {
            let mut text = text;
            append_codex_paste_boundary(runtime, &mut text);
            text
        } else {
            text
        };
        if let Err(err) = runtime.queue_user_input_submission(
            Bytes::from(text),
            Bytes::from(enter),
            MAIL_WAKE_SUBMIT_DELAY,
            None,
        ) {
            tracing::warn!(
                terminal_id,
                err = %err,
                "failed to queue idle-safe agent mail wake submission"
            );
            return false;
        }

        let ids: Vec<String> = pending.iter().map(|message| message.id.clone()).collect();
        self.state
            .mailbox
            .mark_wake_delivered(terminal_id, &ids, now);
        tracing::debug!(
            terminal_id,
            delivered_count = ids.len(),
            "delivered coalesced idle-safe agent mail wake prompt"
        );
        true
    }

    fn resolve_message_caller(
        &self,
        caller_pane_id: Option<&str>,
        caller_workspace_id: Option<&str>,
    ) -> CallerIdentity {
        if let Some(raw_pane) = caller_pane_id {
            if let Some((ws_idx, pane_id)) = self.parse_current_public_pane_id(raw_pane) {
                let workspace_id = self.public_workspace_id(ws_idx);
                let pane_public = self.public_pane_id(ws_idx, pane_id);
                let terminal_id = self
                    .state
                    .workspaces
                    .get(ws_idx)
                    .and_then(|ws| ws.terminal_id(pane_id))
                    .map(|id| id.to_string());
                let workspace_label =
                    self.state.workspaces.get(ws_idx).map(|ws| {
                        ws.display_name_from(&self.state.terminals, &self.terminal_runtimes)
                    });
                let short_label = terminal_id
                    .as_deref()
                    .map(|tid| {
                        self.agent_display_label(tid, pane_public.as_deref().unwrap_or(raw_pane))
                    })
                    .unwrap_or_else(|| pane_public.clone().unwrap_or_else(|| raw_pane.to_owned()));
                return CallerIdentity {
                    pane_id: pane_public,
                    workspace_id: Some(workspace_id),
                    terminal_id,
                    short_label,
                    workspace_label,
                };
            }
        }
        let ws_idx = caller_workspace_id.and_then(|id| self.resolve_workspace_selector(id));
        let workspace_id = ws_idx.map(|idx| self.public_workspace_id(idx));
        let workspace_label = ws_idx.and_then(|idx| {
            self.state
                .workspaces
                .get(idx)
                .map(|ws| ws.display_name_from(&self.state.terminals, &self.terminal_runtimes))
        });
        CallerIdentity {
            pane_id: None,
            workspace_id,
            terminal_id: None,
            short_label: "user".to_owned(),
            workspace_label,
        }
    }

    fn agent_display_label(&self, terminal_id: &str, fallback_pane_id: &str) -> String {
        self.state
            .terminals
            .get(terminal_id)
            .and_then(|terminal| {
                terminal
                    .agent_name
                    .clone()
                    .or_else(|| terminal.effective_agent_label().map(str::to_owned))
            })
            .unwrap_or_else(|| fallback_pane_id.to_owned())
    }

    fn find_pane_for_terminal_id(
        &self,
        terminal_id: &str,
    ) -> Option<(usize, crate::layout::PaneId)> {
        for (ws_idx, ws) in self.state.workspaces.iter().enumerate() {
            for tab in &ws.tabs {
                for pane_id in tab.layout.pane_ids() {
                    if tab
                        .terminal_id(pane_id)
                        .is_some_and(|tid| tid.as_str() == terminal_id)
                    {
                        return Some((ws_idx, pane_id));
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::schema::{AgentRenameParams, MessageState, SuccessResponse},
        app::Mode,
        config::Config,
        detect::{Agent, AgentState},
        workspace::Workspace,
    };
    use ratatui::layout::Direction;

    fn test_app_with_two_projects() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut ws_loom = Workspace::test_new("loom");
        let _ = ws_loom.test_split(Direction::Vertical);
        let _ = ws_loom.test_split(Direction::Horizontal);
        let ws_saas = Workspace::test_new("saas-web");
        app.state.workspaces = vec![ws_loom, ws_saas];
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.mode = Mode::Terminal;

        // Mark all panes as live Claude agents and attach test runtimes.
        let pane_specs: Vec<(usize, crate::layout::PaneId, &str, AgentState)> = {
            let loom_panes = app.state.workspaces[0].tabs[0].layout.pane_ids();
            let saas_panes = app.state.workspaces[1].tabs[0].layout.pane_ids();
            vec![
                (0, loom_panes[0], "leader", AgentState::Working),
                (0, loom_panes[1], "worker-fe", AgentState::Idle),
                (0, loom_panes[2], "worker-be", AgentState::Idle),
                (1, saas_panes[0], "leader", AgentState::Working),
            ]
        };
        for (ws_idx, pane_id, name, state) in pane_specs {
            let tid = app.state.workspaces[ws_idx]
                .terminal_id(pane_id)
                .cloned()
                .expect("terminal id");
            let terminal = app.state.terminals.get_mut(&tid).expect("terminal state");
            terminal.detected_agent = Some(Agent::Claude);
            terminal.state = state;
            terminal.set_agent_name(name.to_owned());
        }
        app
    }

    #[test]
    fn workspace_scoped_names_allow_same_role_in_different_projects_and_route_cleanly() {
        let mut app = test_app_with_two_projects();
        let loom_ws_id = app.public_workspace_id(0);
        let saas_ws_id = app.public_workspace_id(1);
        let loom_panes = app.state.workspaces[0].tabs[0].layout.pane_ids();
        let worker_fe_pane = app
            .public_pane_id(0, loom_panes[1])
            .expect("worker-fe pane");
        let loom_leader_pane = app
            .public_pane_id(0, loom_panes[0])
            .expect("loom leader pane");
        let saas_panes = app.state.workspaces[1].tabs[0].layout.pane_ids();
        let saas_leader_pane = app
            .public_pane_id(1, saas_panes[0])
            .expect("saas leader pane");

        // Renaming another pane in the SAME workspace to `leader` is rejected.
        let dup_resp = app.handle_agent_rename(
            "dup".into(),
            AgentRenameParams {
                target: worker_fe_pane.clone(),
                name: Some("leader".into()),
            },
        );
        assert!(dup_resp.contains("agent_name_taken"), "{dup_resp}");

        // Sending to bare `leader` from inside `loom` routes to `loom`'s leader.
        let resp = app.handle_message_send(
            "s1".into(),
            MessageSendParams {
                target: "leader".into(),
                body: "# Login form validation\n\nAll 12 tests pass.".into(),
                kind: MessageKind::Report,
                title: None,
                reply_to: None,
                wake: true,
                caller_pane_id: Some(worker_fe_pane.clone()),
                caller_workspace_id: Some(loom_ws_id.clone()),
            },
        );
        let parsed: SuccessResponse = serde_json::from_str(&resp).expect("send success");
        let ResponseResult::MessageSent { messages } = parsed.result else {
            panic!("expected MessageSent");
        };
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].to_pane_id, loom_leader_pane);
        assert_eq!(messages[0].from_label, "worker-fe");
        assert_eq!(messages[0].title.as_deref(), Some("Login form validation"));
        assert_eq!(messages[0].state, MessageState::Queued);

        // Sending to `saas-web/leader` routes cross-workspace and qualifies from_label.
        let cross = app.handle_message_send(
            "s2".into(),
            MessageSendParams {
                target: "saas-web/leader".into(),
                body: "shared pkg released".into(),
                kind: MessageKind::Info,
                title: None,
                reply_to: None,
                wake: false,
                caller_pane_id: Some(worker_fe_pane.clone()),
                caller_workspace_id: Some(loom_ws_id.clone()),
            },
        );
        let parsed_cross: SuccessResponse = serde_json::from_str(&cross).expect("cross send");
        let ResponseResult::MessageSent {
            messages: cross_msgs,
        } = parsed_cross.result
        else {
            panic!("expected MessageSent");
        };
        assert_eq!(cross_msgs[0].to_pane_id, saas_leader_pane);
        assert_eq!(cross_msgs[0].to_workspace_id, saas_ws_id);
        assert_eq!(cross_msgs[0].from_label, "loom/worker-fe");

        // All-workspaces history returns messages across both projects.
        let all_hist_json = app.handle_message_history(
            "h_all".into(),
            MessageHistoryParams {
                workspace: None,
                all_workspaces: true,
                with_agent: None,
                reply_to: None,
                limit: Some(10),
                caller_pane_id: Some(loom_leader_pane),
                caller_workspace_id: Some(loom_ws_id),
            },
        );
        let all_hist: SuccessResponse = serde_json::from_str(&all_hist_json).unwrap();
        let ResponseResult::MessageList { messages: all_msgs } = all_hist.result else {
            panic!("expected MessageList");
        };
        assert_eq!(all_msgs.len(), 2);
    }

    #[test]
    fn reply_threads_and_marks_original_message_read() {
        let mut app = test_app_with_two_projects();
        let loom_ws_id = app.public_workspace_id(0);
        let loom_panes = app.state.workspaces[0].tabs[0].layout.pane_ids();
        let leader_pane = app.public_pane_id(0, loom_panes[0]).unwrap();
        let worker_pane = app.public_pane_id(0, loom_panes[1]).unwrap();

        let sent_json = app.handle_message_send(
            "q1".into(),
            MessageSendParams {
                target: "leader".into(),
                body: "JWT or cookies?".into(),
                kind: MessageKind::Question,
                title: None,
                reply_to: None,
                wake: false,
                caller_pane_id: Some(worker_pane.clone()),
                caller_workspace_id: Some(loom_ws_id.clone()),
            },
        );
        let sent: SuccessResponse = serde_json::from_str(&sent_json).unwrap();
        let ResponseResult::MessageSent { messages } = sent.result else {
            panic!("expected MessageSent");
        };
        let question_id = messages[0].id.clone();

        let reply_json = app.handle_message_reply(
            "r1".into(),
            MessageReplyParams {
                message_id: question_id.clone(),
                body: "Use HttpOnly cookies.".into(),
                wake: false,
                caller_pane_id: Some(leader_pane),
                caller_workspace_id: Some(loom_ws_id.clone()),
            },
        );
        let reply: SuccessResponse = serde_json::from_str(&reply_json).unwrap();
        let ResponseResult::MessageInfo { message: reply_msg } = reply.result else {
            panic!("expected MessageInfo");
        };
        assert_eq!(reply_msg.reply_to.as_deref(), Some(question_id.as_str()));
        assert_eq!(reply_msg.to_pane_id, worker_pane);
        assert_eq!(reply_msg.kind, MessageKind::Reply);
        assert_eq!(
            app.state.mailbox.get(&question_id).unwrap().state,
            MessageState::Read
        );

        let hist_json = app.handle_message_history(
            "h1".into(),
            MessageHistoryParams {
                workspace: None,
                all_workspaces: false,
                with_agent: None,
                reply_to: Some(question_id),
                limit: Some(10),
                caller_pane_id: Some(worker_pane),
                caller_workspace_id: Some(loom_ws_id),
            },
        );
        let hist: SuccessResponse = serde_json::from_str(&hist_json).unwrap();
        let ResponseResult::MessageList { messages: replies } = hist.result else {
            panic!("expected MessageList");
        };
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].body, "Use HttpOnly cookies.");
    }
}
