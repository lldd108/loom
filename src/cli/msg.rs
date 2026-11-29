use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, Command};

use crate::api::schema::{
    AgentInfo, AgentMessage, AgentStatus, EmptyParams, MessageHistoryParams, MessageInboxParams,
    MessageKind, MessageReadParams, MessageReplyParams, MessageSendParams, MessageState, Method,
    Request, WorkspaceInfo,
};

const DEFAULT_WAIT_REPLY_TIMEOUT_MS: u64 = 300_000;
const WAIT_REPLY_POLL_INTERVAL: Duration = Duration::from_millis(250);

pub(crate) fn command() -> Command {
    Command::new("msg")
        .about("Lightweight point-to-point agent task handoff, reporting, and status overview")
        .subcommand(
            Command::new("send")
                .about("Send a task brief, report, question, or note to an agent")
                .arg(
                    Arg::new("target")
                        .required(true)
                        .value_name("TARGET")
                        .help("Agent name (same workspace), space/name, or pane ID"),
                )
                .arg(
                    Arg::new("body")
                        .value_name("BODY")
                        .help("Message body (or use --file / --stdin)"),
                )
                .arg(
                    Arg::new("file")
                        .long("file")
                        .short('f')
                        .value_name("PATH")
                        .help("Read a detailed task brief or report from a file"),
                )
                .arg(
                    Arg::new("stdin")
                        .long("stdin")
                        .action(ArgAction::SetTrue)
                        .help("Read message body from stdin"),
                )
                .arg(
                    Arg::new("title")
                        .long("title")
                        .short('t')
                        .value_name("TITLE")
                        .help("Short 1-line summary shown in wake prompt and `loom msg status`"),
                )
                .arg(
                    Arg::new("kind")
                        .long("kind")
                        .short('k')
                        .value_name("KIND")
                        .default_value("task")
                        .help("Message kind: task (default), report, question, info"),
                )
                .arg(
                    Arg::new("reply_to")
                        .long("reply-to")
                        .value_name("MSG_ID")
                        .help("Optional parent message ID"),
                )
                .arg(
                    Arg::new("wake")
                        .long("wake")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("no_wake")
                        .help("Force idle-safe auto-wake (even for --kind info)"),
                )
                .arg(
                    Arg::new("no_wake")
                        .long("no-wake")
                        .action(ArgAction::SetTrue)
                        .help("Store in mailbox without auto-waking the target"),
                )
                .arg(
                    Arg::new("wait_reply")
                        .long("wait-reply")
                        .action(ArgAction::SetTrue)
                        .help("Wait until a reply to this message arrives"),
                )
                .arg(
                    Arg::new("timeout")
                        .long("timeout")
                        .value_name("MS")
                        .help("Timeout in milliseconds for --wait-reply (default: 300000)"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Print raw JSON response"),
                ),
        )
        .subcommand(
            Command::new("reply")
                .about("Reply to a received message by ID")
                .arg(
                    Arg::new("message_id")
                        .required(true)
                        .value_name("MSG_ID")
                        .help("Message ID to reply to (e.g. m12)"),
                )
                .arg(
                    Arg::new("body")
                        .value_name("BODY")
                        .help("Reply body (or use --file / --stdin)"),
                )
                .arg(
                    Arg::new("file")
                        .long("file")
                        .short('f')
                        .value_name("PATH")
                        .help("Read reply body from a file"),
                )
                .arg(
                    Arg::new("stdin")
                        .long("stdin")
                        .action(ArgAction::SetTrue)
                        .help("Read reply body from stdin"),
                )
                .arg(
                    Arg::new("no_wake")
                        .long("no-wake")
                        .action(ArgAction::SetTrue)
                        .help("Store reply without auto-waking the sender"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Print raw JSON response"),
                ),
        )
        .subcommand(
            Command::new("inbox")
                .about("Read messages addressed to this agent")
                .arg(
                    Arg::new("target")
                        .long("target")
                        .value_name("TARGET")
                        .help("Inspect another agent's inbox"),
                )
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .help("Include already-read messages"),
                )
                .arg(
                    Arg::new("peek")
                        .long("peek")
                        .action(ArgAction::SetTrue)
                        .help("Do not mark returned messages as read"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Print raw JSON response"),
                ),
        )
        .subcommand(
            Command::new("read")
                .about("Read the full body of a single message or task brief by ID")
                .arg(
                    Arg::new("message_id")
                        .required(true)
                        .value_name("MSG_ID")
                        .help("Message ID (e.g. m12)"),
                )
                .arg(
                    Arg::new("peek")
                        .long("peek")
                        .action(ArgAction::SetTrue)
                        .help("Do not mark message as read"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Print raw JSON response"),
                ),
        )
        .subcommand(
            Command::new("status")
                .about("Control-center overview of workspaces, agents, active tasks, and progress")
                .arg(
                    Arg::new("workspace")
                        .long("workspace")
                        .value_name("SPACE")
                        .help("Show only a specific workspace (ID or name)"),
                )
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .help("Show all workspaces (default when outside a workspace)"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Print structured JSON overview"),
                ),
        )
        .subcommand(
            Command::new("history")
                .about("Inspect recent inter-agent messages in a workspace or thread")
                .arg(
                    Arg::new("workspace")
                        .long("workspace")
                        .value_name("SPACE")
                        .help("Workspace ID or name (defaults to current workspace)"),
                )
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .help("Show messages across all workspaces"),
                )
                .arg(
                    Arg::new("with_agent")
                        .long("with")
                        .value_name("TARGET")
                        .help("Filter messages involving a specific agent"),
                )
                .arg(
                    Arg::new("reply_to")
                        .long("reply-to")
                        .value_name("MSG_ID")
                        .help("Show replies to a specific message ID"),
                )
                .arg(
                    Arg::new("limit")
                        .long("limit")
                        .value_name("N")
                        .default_value("30")
                        .help("Maximum number of messages to return"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Print raw JSON response"),
                ),
        )
}

pub(super) fn run_msg_command(args: &[String]) -> std::io::Result<i32> {
    let mut argv = Vec::with_capacity(args.len() + 1);
    argv.push("loom msg".to_owned());
    argv.extend(args.iter().cloned());
    let matches = match command().bin_name("loom msg").try_get_matches_from(argv) {
        Ok(matches) => matches,
        Err(err) => return super::print_clap_error(&err),
    };
    let caller_pane_id = non_empty_env("HERDR_PANE_ID");
    let caller_workspace_id = non_empty_env("HERDR_WORKSPACE_ID");

    match matches.subcommand() {
        Some(("send", sub)) => run_send(sub, caller_pane_id, caller_workspace_id),
        Some(("reply", sub)) => run_reply(sub, caller_pane_id, caller_workspace_id),
        Some(("inbox", sub)) => run_inbox(sub, caller_pane_id, caller_workspace_id),
        Some(("read", sub)) => run_read(sub, caller_pane_id, caller_workspace_id),
        Some(("status", sub)) => run_status(sub, caller_pane_id, caller_workspace_id),
        Some(("history", sub)) => run_history(sub, caller_pane_id, caller_workspace_id),
        _ => {
            eprintln!("{}", super::projection::group_commands(&command()));
            Ok(2)
        }
    }
}

fn default_wake_for_kind(kind: MessageKind) -> bool {
    !matches!(kind, MessageKind::Info)
}

fn run_send(
    matches: &clap::ArgMatches,
    caller_pane_id: Option<String>,
    caller_workspace_id: Option<String>,
) -> std::io::Result<i32> {
    let target = matches
        .get_one::<String>("target")
        .cloned()
        .unwrap_or_default();
    let (body, file_title_hint) = match read_body_arg(matches) {
        Ok(value) => value,
        Err(message) => {
            eprintln!("{message}");
            return Ok(2);
        }
    };
    let kind_raw = matches
        .get_one::<String>("kind")
        .map(String::as_str)
        .unwrap_or("task");
    let Some(kind) = MessageKind::parse(kind_raw) else {
        eprintln!(
            "invalid --kind `{kind_raw}`; expected one of: task, report, question, reply, info"
        );
        return Ok(2);
    };
    let title = matches
        .get_one::<String>("title")
        .cloned()
        .or(file_title_hint);
    let reply_to = matches.get_one::<String>("reply_to").cloned();
    let wake = if matches.get_flag("wake") {
        true
    } else if matches.get_flag("no_wake") {
        false
    } else {
        default_wake_for_kind(kind)
    };
    let wait_reply = matches.get_flag("wait_reply");
    let json = matches.get_flag("json");
    let timeout_ms = match matches.get_one::<String>("timeout") {
        Some(raw) => match raw.parse::<u64>() {
            Ok(ms) if ms > 0 => ms,
            _ => {
                eprintln!("invalid --timeout `{raw}`; expected a positive integer (milliseconds)");
                return Ok(2);
            }
        },
        None => DEFAULT_WAIT_REPLY_TIMEOUT_MS,
    };

    let response = super::send_request(&Request {
        id: "cli:msg:send".into(),
        method: Method::MessageSend(MessageSendParams {
            target,
            body,
            kind,
            title,
            reply_to,
            wake,
            caller_pane_id: caller_pane_id.clone(),
            caller_workspace_id: caller_workspace_id.clone(),
        }),
    })?;
    if response.get("error").is_some() {
        eprintln!("{response}");
        return Ok(1);
    }

    let messages: Vec<AgentMessage> =
        serde_json::from_value(response["result"]["messages"].clone()).unwrap_or_default();

    if !wait_reply {
        if json {
            println!("{response}");
        } else {
            for message in &messages {
                let title_suffix = message
                    .title
                    .as_deref()
                    .map(|t| format!(" \"{t}\""))
                    .unwrap_or_default();
                println!(
                    "sent #{} -> {} [{} · {}]{}",
                    message.id,
                    message.to_label,
                    message.kind.as_str(),
                    message.state.as_str(),
                    title_suffix,
                );
            }
        }
        return Ok(0);
    }

    let Some(first) = messages.first() else {
        if json {
            println!("{response}");
        }
        return Ok(0);
    };
    wait_for_reply(
        &first.id,
        Duration::from_millis(timeout_ms),
        caller_pane_id,
        caller_workspace_id,
        json,
    )
}

fn wait_for_reply(
    parent_id: &str,
    timeout: Duration,
    caller_pane_id: Option<String>,
    caller_workspace_id: Option<String>,
    json: bool,
) -> std::io::Result<i32> {
    let deadline = Instant::now() + timeout;
    loop {
        let response = super::send_request(&Request {
            id: "cli:msg:wait_reply".into(),
            method: Method::MessageHistory(MessageHistoryParams {
                workspace: None,
                all_workspaces: true,
                with_agent: None,
                reply_to: Some(parent_id.to_owned()),
                limit: Some(10),
                caller_pane_id: caller_pane_id.clone(),
                caller_workspace_id: caller_workspace_id.clone(),
            }),
        })?;
        if response.get("error").is_some() {
            eprintln!("{response}");
            return Ok(1);
        }
        let replies: Vec<AgentMessage> =
            serde_json::from_value(response["result"]["messages"].clone()).unwrap_or_default();
        if let Some(reply) = replies.last() {
            let _ = super::send_request(&Request {
                id: "cli:msg:wait_reply_read".into(),
                method: Method::MessageRead(MessageReadParams {
                    message_id: reply.id.clone(),
                    mark_read: true,
                    caller_pane_id,
                    caller_workspace_id,
                }),
            });
            if json {
                println!(
                    "{}",
                    serde_json::to_string(reply).unwrap_or_else(|_| response.to_string())
                );
            } else {
                print_single_message(reply);
            }
            return Ok(0);
        }
        let now = Instant::now();
        if now >= deadline {
            eprintln!(
                "{{\"id\":\"cli:msg:wait_reply\",\"error\":{{\"code\":\"timeout\",\"message\":\"timed out waiting for reply to {parent_id}\"}}}}"
            );
            return Ok(1);
        }
        let remaining = deadline.saturating_duration_since(now);
        std::thread::sleep(WAIT_REPLY_POLL_INTERVAL.min(remaining));
    }
}

fn run_reply(
    matches: &clap::ArgMatches,
    caller_pane_id: Option<String>,
    caller_workspace_id: Option<String>,
) -> std::io::Result<i32> {
    let message_id = matches
        .get_one::<String>("message_id")
        .cloned()
        .unwrap_or_default();
    let (body, _) = match read_body_arg(matches) {
        Ok(value) => value,
        Err(message) => {
            eprintln!("{message}");
            return Ok(2);
        }
    };
    let wake = !matches.get_flag("no_wake");
    let json = matches.get_flag("json");

    let response = super::send_request(&Request {
        id: "cli:msg:reply".into(),
        method: Method::MessageReply(MessageReplyParams {
            message_id,
            body,
            wake,
            caller_pane_id,
            caller_workspace_id,
        }),
    })?;
    if response.get("error").is_some() {
        eprintln!("{response}");
        return Ok(1);
    }
    if json {
        println!("{response}");
    } else if let Ok(message) =
        serde_json::from_value::<AgentMessage>(response["result"]["message"].clone())
    {
        println!(
            "replied #{} -> {} (re: #{}) [{}]",
            message.id,
            message.to_label,
            message.reply_to.as_deref().unwrap_or(""),
            message.state.as_str(),
        );
    }
    Ok(0)
}

fn run_inbox(
    matches: &clap::ArgMatches,
    caller_pane_id: Option<String>,
    caller_workspace_id: Option<String>,
) -> std::io::Result<i32> {
    let target = matches.get_one::<String>("target").cloned();
    let include_read = matches.get_flag("all");
    let mark_read = !matches.get_flag("peek");
    let json = matches.get_flag("json");

    let response = super::send_request(&Request {
        id: "cli:msg:inbox".into(),
        method: Method::MessageInbox(MessageInboxParams {
            target,
            include_read,
            mark_read,
            caller_pane_id,
            caller_workspace_id,
        }),
    })?;
    if response.get("error").is_some() {
        eprintln!("{response}");
        return Ok(1);
    }
    if json {
        println!("{response}");
        return Ok(0);
    }
    let messages: Vec<AgentMessage> =
        serde_json::from_value(response["result"]["messages"].clone()).unwrap_or_default();
    if messages.is_empty() {
        println!("(inbox empty)");
        return Ok(0);
    }
    for (index, message) in messages.iter().enumerate() {
        if index > 0 {
            println!();
        }
        print_single_message(message);
    }
    Ok(0)
}

fn run_read(
    matches: &clap::ArgMatches,
    caller_pane_id: Option<String>,
    caller_workspace_id: Option<String>,
) -> std::io::Result<i32> {
    let message_id = matches
        .get_one::<String>("message_id")
        .cloned()
        .unwrap_or_default();
    let mark_read = !matches.get_flag("peek");
    let json = matches.get_flag("json");

    let response = super::send_request(&Request {
        id: "cli:msg:read".into(),
        method: Method::MessageRead(MessageReadParams {
            message_id,
            mark_read,
            caller_pane_id,
            caller_workspace_id,
        }),
    })?;
    if response.get("error").is_some() {
        eprintln!("{response}");
        return Ok(1);
    }
    if json {
        println!("{response}");
        return Ok(0);
    }
    if let Ok(message) =
        serde_json::from_value::<AgentMessage>(response["result"]["message"].clone())
    {
        print_single_message(&message);
    }
    Ok(0)
}

fn run_status(
    matches: &clap::ArgMatches,
    caller_pane_id: Option<String>,
    caller_workspace_id: Option<String>,
) -> std::io::Result<i32> {
    let workspace_selector = matches.get_one::<String>("workspace").cloned();
    let show_all =
        matches.get_flag("all") || (workspace_selector.is_none() && caller_workspace_id.is_none());
    let json = matches.get_flag("json");

    let ws_resp = super::send_request(&Request {
        id: "cli:msg:status:ws".into(),
        method: Method::WorkspaceList(EmptyParams::default()),
    })?;
    if ws_resp.get("error").is_some() {
        eprintln!("{ws_resp}");
        return Ok(1);
    }
    let ag_resp = super::send_request(&Request {
        id: "cli:msg:status:agents".into(),
        method: Method::AgentList(EmptyParams::default()),
    })?;
    if ag_resp.get("error").is_some() {
        eprintln!("{ag_resp}");
        return Ok(1);
    }
    let hist_resp = super::send_request(&Request {
        id: "cli:msg:status:history".into(),
        method: Method::MessageHistory(MessageHistoryParams {
            workspace: workspace_selector.clone(),
            all_workspaces: show_all,
            with_agent: None,
            reply_to: None,
            limit: Some(200),
            caller_pane_id,
            caller_workspace_id: caller_workspace_id.clone(),
        }),
    })?;
    if hist_resp.get("error").is_some() {
        eprintln!("{hist_resp}");
        return Ok(1);
    }

    let workspaces: Vec<WorkspaceInfo> =
        serde_json::from_value(ws_resp["result"]["workspaces"].clone()).unwrap_or_default();
    let agents: Vec<AgentInfo> =
        serde_json::from_value(ag_resp["result"]["agents"].clone()).unwrap_or_default();
    let messages: Vec<AgentMessage> =
        serde_json::from_value(hist_resp["result"]["messages"].clone()).unwrap_or_default();

    let filtered_workspaces: Vec<&WorkspaceInfo> = workspaces
        .iter()
        .filter(|ws| {
            if show_all {
                return true;
            }
            if let Some(sel) = workspace_selector.as_deref() {
                ws.workspace_id == sel || ws.label == sel || ws.label.eq_ignore_ascii_case(sel)
            } else if let Some(caller_ws) = caller_workspace_id.as_deref() {
                ws.workspace_id == caller_ws
            } else {
                true
            }
        })
        .collect();

    if json {
        let payload = serde_json::json!({
            "workspaces": filtered_workspaces,
            "agents": agents,
            "messages": messages,
        });
        println!("{payload}");
        return Ok(0);
    }

    // Index messages per agent terminal_id: latest received task, unread count, latest outgoing report/question.
    let mut unread_by_tid: HashMap<&str, usize> = HashMap::new();
    let mut latest_task_by_tid: HashMap<&str, &AgentMessage> = HashMap::new();
    let mut latest_report_to_tid: HashMap<&str, &AgentMessage> = HashMap::new();
    let mut latest_from_pane: HashMap<&str, &AgentMessage> = HashMap::new();

    for msg in &messages {
        if msg.state != MessageState::Read {
            *unread_by_tid
                .entry(msg.to_terminal_id.as_str())
                .or_default() += 1;
        }
        if msg.kind == MessageKind::Task {
            latest_task_by_tid.insert(msg.to_terminal_id.as_str(), msg);
        }
        if matches!(msg.kind, MessageKind::Report | MessageKind::Question) {
            latest_report_to_tid.insert(msg.to_terminal_id.as_str(), msg);
        }
        if let Some(from_pane) = msg.from_pane_id.as_deref() {
            latest_from_pane.insert(from_pane, msg);
        }
    }

    if filtered_workspaces.is_empty() {
        println!("(no workspaces)");
        return Ok(0);
    }

    for (ws_index, ws) in filtered_workspaces.iter().enumerate() {
        if ws_index > 0 {
            println!();
        }
        let ws_agents: Vec<&AgentInfo> = agents
            .iter()
            .filter(|agent| agent.workspace_id == ws.workspace_id)
            .collect();
        let blocked = ws_agents
            .iter()
            .filter(|a| a.agent_status == AgentStatus::Blocked)
            .count();
        let working = ws_agents
            .iter()
            .filter(|a| a.agent_status == AgentStatus::Working)
            .count();
        let done = ws_agents
            .iter()
            .filter(|a| a.agent_status == AgentStatus::Done)
            .count();
        let mut summary_parts = Vec::new();
        if blocked > 0 {
            summary_parts.push(format!("{blocked} 待确认"));
        }
        if working > 0 {
            summary_parts.push(format!("{working} 运行中"));
        }
        if done > 0 {
            summary_parts.push(format!("{done} 已完成"));
        }
        let summary = if summary_parts.is_empty() {
            format!("{} agents", ws_agents.len())
        } else {
            format!("{} agents · {}", ws_agents.len(), summary_parts.join(", "))
        };
        println!("◆ {} ({}) [{}]", ws.label, summary, ws.workspace_id);

        if ws_agents.is_empty() {
            println!("  (暂无运行中的 Agent)");
            continue;
        }
        for agent in ws_agents {
            let role = agent
                .name
                .as_deref()
                .or(agent.display_agent.as_deref())
                .or(agent.agent.as_deref())
                .unwrap_or(&agent.pane_id);
            let kind_tag = agent
                .display_agent
                .as_deref()
                .or(agent.agent.as_deref())
                .unwrap_or("");
            let status_label = match agent.agent_status {
                AgentStatus::Blocked => "待确认",
                AgentStatus::Working => "运行中",
                AgentStatus::Done => "已完成",
                AgentStatus::Idle => "空闲",
                AgentStatus::Unknown => "未知",
            };
            let dot = match agent.agent_status {
                AgentStatus::Blocked | AgentStatus::Working | AgentStatus::Done => "●",
                AgentStatus::Idle => "○",
                AgentStatus::Unknown => "·",
            };
            let unread = unread_by_tid
                .get(agent.terminal_id.as_str())
                .copied()
                .unwrap_or(0);
            let mut details = Vec::new();
            if unread > 0 {
                details.push(format!("未读 {unread}"));
            }
            if let Some(task) = latest_task_by_tid.get(agent.terminal_id.as_str()) {
                let label = task.title.as_deref().unwrap_or(task.body.as_str());
                details.push(format!("任务 #{}: {}", task.id, truncate_chars(label, 38)));
            }
            if let Some(out) = latest_from_pane.get(agent.pane_id.as_str()) {
                if matches!(out.kind, MessageKind::Report | MessageKind::Question) {
                    let label = out.title.as_deref().unwrap_or(out.body.as_str());
                    let tag = if out.kind == MessageKind::Question {
                        "提问"
                    } else {
                        "汇报"
                    };
                    details.push(format!("{tag} #{}: {}", out.id, truncate_chars(label, 34)));
                }
            } else if let Some(incoming) = latest_report_to_tid.get(agent.terminal_id.as_str()) {
                let label = incoming.title.as_deref().unwrap_or(incoming.body.as_str());
                details.push(format!(
                    "收到 {} #{}: {}",
                    incoming.from_label,
                    incoming.id,
                    truncate_chars(label, 32)
                ));
            }
            let detail_text = if details.is_empty() {
                "—".to_owned()
            } else {
                details.join("  |  ")
            };
            let role_col = if kind_tag.is_empty() || kind_tag == role {
                role.to_owned()
            } else {
                format!("{role} ({kind_tag})")
            };
            println!(
                "  {dot} {:<18} [{}]  {}",
                role_col, status_label, detail_text
            );
        }
    }
    Ok(0)
}

fn run_history(
    matches: &clap::ArgMatches,
    caller_pane_id: Option<String>,
    caller_workspace_id: Option<String>,
) -> std::io::Result<i32> {
    let workspace = matches.get_one::<String>("workspace").cloned();
    let all_workspaces = matches.get_flag("all");
    let with_agent = matches.get_one::<String>("with_agent").cloned();
    let reply_to = matches.get_one::<String>("reply_to").cloned();
    let limit = matches
        .get_one::<String>("limit")
        .and_then(|raw| raw.parse::<usize>().ok());
    let json = matches.get_flag("json");

    let response = super::send_request(&Request {
        id: "cli:msg:history".into(),
        method: Method::MessageHistory(MessageHistoryParams {
            workspace,
            all_workspaces,
            with_agent,
            reply_to,
            limit,
            caller_pane_id,
            caller_workspace_id,
        }),
    })?;
    if response.get("error").is_some() {
        eprintln!("{response}");
        return Ok(1);
    }
    if json {
        println!("{response}");
        return Ok(0);
    }
    let messages: Vec<AgentMessage> =
        serde_json::from_value(response["result"]["messages"].clone()).unwrap_or_default();
    if messages.is_empty() {
        println!("(no messages)");
        return Ok(0);
    }
    for (index, message) in messages.iter().enumerate() {
        if index > 0 {
            println!();
        }
        print_single_message(message);
    }
    Ok(0)
}

fn read_body_arg(matches: &clap::ArgMatches) -> Result<(String, Option<String>), String> {
    if let Some(path) = matches.get_one::<String>("file") {
        let content = std::fs::read_to_string(path)
            .map_err(|err| format!("failed to read --file `{path}`: {err}"))?;
        if content.trim().is_empty() {
            return Err(format!("file `{path}` is empty"));
        }
        let heading = content
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| line.trim_start_matches('#').trim())
            .filter(|line| !line.is_empty())
            .map(|line| truncate_chars(line, 64));
        let file_name = Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned);
        let hint = match (heading, file_name) {
            (Some(h), Some(f)) if !h.contains(&f) => Some(format!("{h} ({f})")),
            (Some(h), _) => Some(h),
            (None, f) => f,
        };
        return Ok((content, hint));
    }
    if matches.get_flag("stdin") {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|_| "failed to read message body from stdin".to_owned())?;
        if buf.trim().is_empty() {
            return Err("message body from stdin must not be empty".to_owned());
        }
        return Ok((buf, None));
    }
    match matches.get_one::<String>("body") {
        Some(body) if !body.trim().is_empty() => Ok((body.clone(), None)),
        _ => Err("provide a message body argument, --file <PATH>, or --stdin".to_owned()),
    }
}

fn print_single_message(message: &AgentMessage) {
    let reply_tag = message
        .reply_to
        .as_deref()
        .map(|id| format!(" re:#{id}"))
        .unwrap_or_default();
    println!(
        "#{} [{}] {} -> {}{} ({})",
        message.id,
        message.kind.as_str(),
        message.from_label,
        message.to_label,
        reply_tag,
        message.state.as_str(),
    );
    for line in message.body.lines() {
        println!("  {line}");
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let single_line = text.lines().next().unwrap_or(text).trim();
    if single_line.chars().count() <= max_chars {
        single_line.to_owned()
    } else {
        let mut out: String = single_line
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        out.push('…');
        out
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
