//! 证据卡片与成文引用检查（VL-RAO-010/011/012）。
//!
//! Cards are filled by the tool loop from the call itself. The writeup sample
//! cites those cards. A time range comes from the user text; when the user
//! names none, the newest dated card is the latest status. Covered targets are
//! not executed again. External obligations require a non-HTML observation;
//! local-config phrases admit the config directory as a read root; write
//! phrases gate product vs scratch paths.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EvidenceCard {
    pub id: String,
    pub tool: String,
    pub command: String,
    pub targets: Vec<String>,
    pub success: bool,
    pub truncated: bool,
    pub start: Option<String>,
    pub end: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskWindow {
    /// User text names no time. Latest-status sentences cite the newest card.
    Latest,
    /// User named one window. Out-of-range cards stay in the pack.
    Specified { start: String, end: Option<String> },
    /// User asked to compare periods. The latest-period default stays off.
    Comparison { dates: Vec<String> },
    /// No dates on the task and no dated cards will be required.
    Undated,
}

pub(crate) fn card_from_call(
    index: usize,
    tool: &str,
    arguments: &str,
    output: &str,
    success: bool,
) -> EvidenceCard {
    let command = command_text(arguments);
    let mut targets = targets_in(&command);
    if targets.is_empty() {
        if let Ok(value) = serde_json::from_str::<Value>(arguments) {
            for key in ["path", "file", "filepath", "file_path"] {
                if let Some(path) = value.get(key).and_then(|v| v.as_str()) {
                    let path = path.trim();
                    if !path.is_empty() {
                        targets.push(path.to_string());
                        break;
                    }
                }
            }
        }
    }
    let (start, end) = timestamp_span(output);
    EvidenceCard {
        id: format!("c{}", index + 1),
        tool: tool.to_string(),
        command: command.clone(),
        targets,
        success,
        truncated: command_is_truncated(&command),
        start,
        end,
        body: output.to_string(),
    }
}

pub(crate) fn command_text(arguments: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(arguments) else {
        return arguments.to_string();
    };
    for key in ["command", "cmd", "path", "file", "filepath", "file_path"] {
        if let Some(text) = value.get(key).and_then(|v| v.as_str()) {
            return text.to_string();
        }
    }
    arguments.to_string()
}

fn command_tokens_normalized(command: &str) -> Vec<String> {
    command
        .split_whitespace()
        .map(|token| {
            token
                .trim_matches(|c| c == '"' || c == '\'' || c == '`')
                .to_string()
        })
        .filter(|token| !token.is_empty())
        .collect()
}

fn commands_match_for_coverage(card_command: &str, new_command: &str) -> bool {
    let a = command_tokens_normalized(card_command);
    let b = command_tokens_normalized(new_command);
    if a == b {
        return true;
    }
    if b.len() < a.len() {
        return false;
    }
    b[..a.len()] == a[..]
}

pub(crate) fn command_is_truncated(command: &str) -> bool {
    command.split_whitespace().any(|token| {
        let bare = token.trim_matches(|c| c == '"' || c == '\'' || c == '`');
        matches!(bare, "head" | "tail" | "limit")
            || bare.starts_with("--limit")
            || bare.starts_with("--max")
    })
}

fn looks_like_path_token(bare: &str) -> bool {
    bare.contains('/') || bare.starts_with("./") || bare.starts_with("../") || bare.starts_with('~')
}

pub(crate) fn targets_in(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in command.split_whitespace() {
        let bare = token.trim_matches(|c| c == '"' || c == '\'' || c == '`');
        if bare.starts_with('-') || bare.is_empty() {
            continue;
        }
        if looks_like_path_token(bare) && !out.iter().any(|seen| seen == bare) {
            out.push(bare.to_string());
        }
    }
    out
}

fn timestamp_span(text: &str) -> (Option<String>, Option<String>) {
    let mut found = timestamps_in(text);
    found.sort();
    found.dedup();
    match (found.first(), found.last()) {
        (Some(start), Some(end)) => (Some(start.clone()), Some(end.clone())),
        _ => (None, None),
    }
}

fn timestamps_in(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 10 <= bytes.len() {
        if let Some(stamp) = parse_stamp_at(text, i) {
            out.push(stamp);
            i += 10;
            continue;
        }
        i += 1;
    }
    out
}

fn parse_stamp_at(text: &str, i: usize) -> Option<String> {
    let rest = text.get(i..)?;
    let date = rest.get(..10)?;
    if !is_date(date) {
        return None;
    }
    let time = rest.get(10..19).filter(|tail| {
        let b = tail.as_bytes();
        (b[0] == b'T' || b[0] == b' ') && is_clock(&tail[1..])
    });
    Some(match time {
        Some(tail) => format!("{date}T{}", &tail[1..]),
        None => format!("{date}T00:00:00"),
    })
}

fn is_date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn is_clock(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 8
        && b[2] == b':'
        && b[5] == b':'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 2 || i == 5 || c.is_ascii_digit())
}

pub(crate) fn task_window(user_text: &str, cards: &[EvidenceCard]) -> TaskWindow {
    let dates = timestamps_in(user_text);
    let comparison = is_comparison(user_text);
    if comparison && !dates.is_empty() {
        return TaskWindow::Comparison { dates };
    }
    if let Some(start) = dates.first() {
        let end = if dates.len() >= 2 {
            Some(dates[dates.len() - 1].clone())
        } else {
            None
        };
        return TaskWindow::Specified {
            start: start.clone(),
            end,
        };
    }
    if cards.iter().all(|card| card.end.is_none()) {
        TaskWindow::Undated
    } else {
        TaskWindow::Latest
    }
}

fn is_comparison(user_text: &str) -> bool {
    let lower = user_text.to_ascii_lowercase();
    lower.contains("compare")
        || lower.contains("versus")
        || user_text.contains("对照")
        || user_text.contains("比较")
}

pub(crate) fn newest_card(cards: &[EvidenceCard]) -> Option<&EvidenceCard> {
    cards.iter().max_by(|a, b| a.end.cmp(&b.end))
}

fn day_of(stamp: &str) -> &str {
    stamp.get(..10).unwrap_or(stamp)
}

fn ranges_overlap(card: &EvidenceCard, start: &str, end: Option<&str>) -> bool {
    let Some(card_end) = card.end.as_deref() else {
        return false;
    };
    let card_start = card.start.as_deref().unwrap_or(card_end);
    if day_of(card_end) < day_of(start) {
        return false;
    }
    if let Some(end) = end {
        if day_of(card_start) > day_of(end) {
            return false;
        }
    }
    true
}

fn card_in_window(card: &EvidenceCard, window: &TaskWindow) -> bool {
    match window {
        TaskWindow::Undated | TaskWindow::Latest => true,
        TaskWindow::Specified { start, end } => ranges_overlap(card, start, end.as_deref()),
        TaskWindow::Comparison { dates } => dates
            .iter()
            .any(|date| ranges_overlap(card, date, Some(date))),
    }
}

pub(crate) fn writeup_pack(
    user_text: &str,
    cards: &[EvidenceCard],
    answered_at: &str,
    observation: Option<&str>,
) -> String {
    let window = task_window(user_text, cards);
    let mut out = String::from("[evidence-cards]\n");
    out.push_str("answered_at: ");
    out.push_str(answered_at);
    out.push('\n');
    out.push_str("window: ");
    out.push_str(&window_label(&window));
    out.push('\n');
    for card in cards {
        let range = match (&card.start, &card.end) {
            (Some(start), Some(end)) => format!("{start}..{end}"),
            _ => "none".into(),
        };
        let target = if card.targets.is_empty() {
            "none".to_string()
        } else {
            card.targets.join(",")
        };
        use std::fmt::Write as _;
        let _ = write!(
            out,
            "- {id} tool={tool} target={target} success={success} truncated={truncated} range={range} in_range={in_range}\n{body}\n",
            id = card.id,
            tool = card.tool,
            success = card.success,
            truncated = card.truncated,
            in_range = card_in_window(card, &window),
            body = card.body,
        );
    }
    if let Some(observation) = observation {
        out.push_str("\nObservation: ");
        out.push_str(observation);
        out.push('\n');
    }
    out
}

fn window_label(window: &TaskWindow) -> String {
    match window {
        TaskWindow::Latest => "latest".into(),
        TaskWindow::Undated => "undated".into(),
        TaskWindow::Specified { start, end } => match end {
            Some(end) => format!("{start}..{end}"),
            None => format!("since {start}"),
        },
        TaskWindow::Comparison { dates } => format!("comparison {}", dates.join(",")),
    }
}

pub(crate) fn coverage_line(card: &EvidenceCard) -> String {
    let range = match (&card.start, &card.end) {
        (Some(start), Some(end)) => format!("{start}..{end}"),
        _ => "none".into(),
    };
    let target = if card.targets.is_empty() {
        "none".to_string()
    } else {
        card.targets.join(",")
    };
    format!(
        "[coverage] {id} target={target} range={range} truncated={}",
        card.truncated,
        id = card.id,
    )
}

/// A prior non-truncated card already covers this call's target and range.
pub(crate) fn covered_by<'a>(cards: &'a [EvidenceCard], arguments: &str) -> Option<&'a str> {
    let command = command_text(arguments);
    if command_is_truncated(&command) {
        return None;
    }
    let targets = targets_in(&command);
    if targets.is_empty() {
        return None;
    }
    let (asked_start, _) = timestamp_span(&command);
    cards.iter().rev().find_map(|card| {
        if card.truncated || !card.success || !same_target(card, &targets) {
            return None;
        }
        if !commands_match_for_coverage(&card.command, &command) {
            return None;
        }
        if let Some(asked) = &asked_start {
            if card.start.as_ref().is_some_and(|start| asked < start) {
                return None;
            }
            if let Some(card_end) = card.end.as_deref() {
                if day_of(asked) > day_of(card_end) {
                    return None;
                }
            }
        }
        Some(card.id.as_str())
    })
}

fn same_target(card: &EvidenceCard, targets: &[String]) -> bool {
    targets
        .iter()
        .any(|target| card.targets.iter().any(|have| have == target))
}

pub(crate) fn citation_issue(
    reply: &str,
    user_text: &str,
    cards: &[EvidenceCard],
    read_roots: &[String],
) -> Option<String> {
    if cards.is_empty() {
        return None;
    }
    if reply.trim().is_empty() {
        return None;
    }
    let tokens = name_tokens(user_text);
    if read_failure_fallback_satisfied(user_text, cards, read_roots, &tokens) {
        return None;
    }
    let cited = cited_ids(reply);
    if cited.is_empty() {
        if !content_required(user_text) && !external_required(user_text) {
            return None;
        }
        return needs_citation(reply).then_some("cite a card id".to_string());
    }
    let window = task_window(user_text, cards);
    if reply_dates_miss_cards(reply, &cited, cards) {
        return Some("cited card does not overlap the sentence time".into());
    }
    if universal_on_truncated(reply, &cited, cards) {
        return Some("truncated card cannot support a universal claim".into());
    }
    if misses_conflicting_card(reply, &cited, cards) {
        return Some("cite every card for this target".into());
    }
    if let Some(issue) = window_issue(reply, &cited, cards, &window) {
        return Some(issue);
    }
    if currency_claim(reply) && external_required(user_text) {
        let has_external = cites_qualifying_external(&cited, cards);
        if content_required(user_text) {
            let has_content = cited.iter().any(|id| {
                cards
                    .iter()
                    .any(|card| card.id == *id && is_content_tool(&card.tool) && card.success)
            });
            if !(has_content && has_external) {
                return Some("cite a content card and a qualifying external card".into());
            }
        } else if !has_external {
            return Some("cite a qualifying external card".into());
        }
    }
    None
}

fn needs_citation(reply: &str) -> bool {
    reply.contains("最新")
        || reply.contains("全部")
        || reply.contains("完全")
        || reply.contains("成功")
        || reply.contains("失败")
        || reply.contains("当前")
        || reply.contains("现在")
        || reply.contains("有效")
        || reply.contains("过时")
        || reply.contains('%')
        || has_word(reply, "current")
        || has_word(reply, "live")
        || has_word(reply, "presently")
        || has_word(reply, "valid")
        || has_word(reply, "outdated")
        || has_word(reply, "update")
        || has_word(reply, "updated")
        || has_word(reply, "aligned")
        || !timestamps_in(reply).is_empty()
}

fn cited_ids(reply: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = reply;
    while let Some(start) = rest.find("[c") {
        let tail = &rest[start + 1..];
        let Some(end) = tail.find(']') else {
            break;
        };
        let id = &tail[..end];
        if id.starts_with('c') && id[1..].chars().all(|c| c.is_ascii_digit()) {
            let id = id.to_string();
            if !out.contains(&id) {
                out.push(id);
            }
        }
        rest = &tail[end + 1..];
    }
    out
}

fn reply_dates_miss_cards(reply: &str, cited: &[String], cards: &[EvidenceCard]) -> bool {
    let dates = timestamps_in(reply);
    if dates.is_empty() {
        return false;
    }
    cited.iter().any(|id| {
        let Some(card) = cards.iter().find(|card| card.id == *id) else {
            return true;
        };
        if card.end.is_none() {
            return false;
        }
        dates
            .iter()
            .any(|date| !ranges_overlap(card, date, Some(date)))
    })
}

fn universal_on_truncated(reply: &str, cited: &[String], cards: &[EvidenceCard]) -> bool {
    let universal = reply.contains("全部") || reply.contains("完全") || reply.contains('%');
    if !universal {
        return false;
    }
    cited.iter().any(|id| {
        cards
            .iter()
            .find(|card| card.id == *id)
            .is_some_and(|card| card.truncated)
    })
}

fn misses_conflicting_card(reply: &str, cited: &[String], cards: &[EvidenceCard]) -> bool {
    let asserts = reply.contains("成功") || reply.contains("失败");
    if !asserts {
        return false;
    }
    cited.iter().any(|id| {
        let Some(card) = cards.iter().find(|card| card.id == *id) else {
            return false;
        };
        cards.iter().any(|other| {
            other.id != card.id
                && other.success != card.success
                && same_target(other, &card.targets)
                && !cited.iter().any(|seen| seen == &other.id)
        })
    })
}

fn window_issue(
    reply: &str,
    cited: &[String],
    cards: &[EvidenceCard],
    window: &TaskWindow,
) -> Option<String> {
    match window {
        TaskWindow::Undated | TaskWindow::Comparison { .. } => None,
        TaskWindow::Specified { start, end } => {
            let dates = timestamps_in(reply);
            let claims_window = dates.iter().any(|date| {
                date.as_str() >= start.as_str()
                    && end.as_ref().is_none_or(|end| date.as_str() <= end.as_str())
            });
            if !claims_window {
                return None;
            }
            let cited_out = cited.iter().all(|id| {
                cards
                    .iter()
                    .find(|card| card.id == *id)
                    .is_some_and(|card| !card_in_window(card, window))
            });
            if cited_out {
                Some("out-of-range card cannot support this window".into())
            } else {
                None
            }
        }
        TaskWindow::Latest => {
            if !reply.contains("最新") {
                return None;
            }
            let newest = newest_card(cards)?.id.clone();
            if cited.iter().any(|id| id == &newest) {
                None
            } else {
                Some(format!("latest status must cite {newest}"))
            }
        }
    }
}

pub(crate) fn user_task_text(history: &[crate::providers::ChatMessage]) -> String {
    history
        .iter()
        .rev()
        .find(|message| {
            message.role == "user"
                && !message.content.starts_with("[Tool results]")
                && !message.content.starts_with("[coverage]")
                && !message.content.starts_with("[evidence-cards]")
                && !message.content.starts_with("Obligation open:")
        })
        .map(|message| message.content.clone())
        .unwrap_or_default()
}

const NAME_STOP: &[&str] = &[
    "list",
    "files",
    "file",
    "read",
    "update",
    "status",
    "current",
    "align",
    "alignment",
    "git",
    "curl",
    "wget",
    "http",
    "https",
    "www",
    "src",
    "test",
    "log",
    "logs",
    "config",
    "data",
    "repo",
    "code",
    "true",
    "false",
    "none",
    "null",
    "with",
    "from",
    "this",
    "that",
    "what",
    "when",
    "your",
    "the",
    "and",
    "for",
    "all",
    "each",
    "item",
    "items",
    "path",
    "name",
    "names",
    "tmp",
    "var",
    "usr",
    "home",
    "etc",
    "bin",
    "opt",
    "dev",
    "proc",
    "sys",
    "private",
    "users",
];

/// Path-like names in the user text. Ordinary words are not filesystem targets.
/// A leading `[Memory context]` block is not part of the request.
pub(crate) fn name_tokens(user_text: &str) -> Vec<String> {
    let user_text = obligation_text(user_text);
    let stripped = strip_absolute_paths(user_text);
    let mut out = Vec::new();
    let bytes = stripped.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if is_name_start(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_name_cont(bytes[i]) {
                if bytes[i] == b'.'
                    && (i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphanumeric())
                {
                    break;
                }
                i += 1;
            }
            let tok = &stripped[start..i];
            if tok.len() >= 3
                && (tok.contains('.') || tok.contains('-') || tok.contains('_'))
                && !NAME_STOP.contains(&tok.to_ascii_lowercase().as_str())
                && !out.iter().any(|seen| seen == tok)
            {
                out.push(tok.to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn is_name_cont(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
}

fn trim_path_trailing_punctuation(mut path: String) -> String {
    while let Some(last) = path.chars().last() {
        if last.is_ascii_whitespace()
            || matches!(
                last,
                '.' | ':' | ',' | ';' | ')' | ']' | '；' | '，' | '。' | '：'
            )
        {
            path.pop();
        } else {
            break;
        }
    }
    path
}

/// Absolute paths written in `text`. Components containing `..` are dropped.
pub(crate) fn absolute_paths_in(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let boundary = i == 0
            || bytes[i - 1].is_ascii_whitespace()
            || matches!(bytes[i - 1], b'"' | b'\'' | b'=' | b'(' | b'[');
        if bytes[i] == b'/' && boundary {
            let start = i;
            let rest = &text[start..];
            let mut end = start;
            for ch in rest.chars() {
                if ch.is_whitespace()
                    || matches!(
                        ch,
                        '"' | '\'' | ',' | ';' | ')' | ']' | '；' | '，' | '。' | '：'
                    )
                {
                    break;
                }
                end += ch.len_utf8();
            }
            i = end;
            let path = trim_path_trailing_punctuation(text[start..end].to_string());
            if path.len() > 1 && !path.split('/').any(|part| part == "..") && !out.contains(&path) {
                out.push(path);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn strip_absolute_paths(text: &str) -> String {
    let mut out = text.to_string();
    for path in absolute_paths_in(text) {
        out = out.replace(&path, " ");
    }
    out
}

pub(crate) fn initial_read_roots(user_text: &str) -> Vec<String> {
    initial_read_roots_with_config(user_text, config_dir_read_root().as_deref())
}

/// Same as [`initial_read_roots`], with an injectable config directory for tests.
pub(crate) fn initial_read_roots_with_config(
    user_text: &str,
    config_dir: Option<&str>,
) -> Vec<String> {
    let mut roots = absolute_paths_in(obligation_text(user_text));
    if wants_config_read_root(user_text) {
        if let Some(dir) = config_dir.filter(|d| !d.is_empty()) {
            push_unique(&mut roots, dir.to_string());
        }
    }
    roots
}

fn wants_config_read_root(user_text: &str) -> bool {
    let text = obligation_text(user_text);
    let lower = text.to_lowercase();
    text.contains("本机")
        || text.contains("当前配置")
        || text.contains("正在用")
        || text.contains("正在使用")
        || text.contains("运行配置")
        || lower.contains("this machine")
        || lower.contains("currently using")
        || lower.contains("running config")
        || lower.contains("my config")
        || lower.contains("local config")
}

fn config_dir_read_root() -> Option<String> {
    if let Ok(custom) = std::env::var("VELACLAW_CONFIG_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    directories::UserDirs::new().map(|u| {
        u.home_dir()
            .join(".velaclaw")
            .to_string_lossy()
            .into_owned()
    })
}

/// Turn write gates from user phrasing (VL-RAO-012). Enforcement is in tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnWritePolicy {
    pub no_product_edit: bool,
    pub no_scratch_write: bool,
    pub scratch_rel: String,
}

pub(crate) fn parse_write_policy(user_text: &str, turn_id: &str) -> TurnWritePolicy {
    let text = obligation_text(user_text);
    let lower = text.to_lowercase();
    let no_scratch_write = text.contains("只读")
        || text.contains("不要写文件")
        || lower.contains("read-only")
        || lower.contains("read only")
        || lower.contains("don't write")
        || lower.contains("do not write");
    let no_product_edit = text.contains("不要动代码")
        || text.contains("先不要动代码")
        || lower.contains("don't change code")
        || lower.contains("do not change code")
        || lower.contains("no code changes");
    TurnWritePolicy {
        no_product_edit,
        no_scratch_write,
        scratch_rel: format!("{}/turn-{}", crate::security::policy::SCRATCH_REL, turn_id),
    }
}

/// True when `path` (workspace-relative or absolute under workspace) is inside scratch.
pub(crate) fn path_under_turn_scratch(path: &str, scratch_rel: &str) -> bool {
    let path = path.trim().trim_start_matches("./");
    let scratch = scratch_rel.trim().trim_start_matches("./");
    if scratch.is_empty() || path.is_empty() {
        return false;
    }
    path == scratch
        || path.starts_with(&format!("{scratch}/"))
        || path.starts_with(&format!("{scratch}\\"))
}

/// Paths that a shell rewrite (`>`, `>>`, `tee`) would touch.
pub(crate) fn shell_rewrite_targets(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].trim_matches(|c| matches!(c, '"' | '\'' | '`'));
        if tok == ">" || tok == ">>" || tok.starts_with(">>") || tok.starts_with('>') {
            let target = if tok == ">" || tok == ">>" {
                i += 1;
                tokens.get(i).copied()
            } else {
                let rest = tok.trim_start_matches('>').trim_start_matches('>');
                if rest.is_empty() {
                    i += 1;
                    tokens.get(i).copied()
                } else {
                    Some(rest)
                }
            };
            if let Some(path) = target {
                let bare = path.trim_matches(|c| matches!(c, '"' | '\'' | '`'));
                if !bare.is_empty() && bare != "&" && !bare.starts_with('&') {
                    out.push(bare.to_string());
                }
            }
        } else if tok == "tee" || tok.ends_with("/tee") {
            i += 1;
            while i < tokens.len() {
                let arg = tokens[i].trim_matches(|c| matches!(c, '"' | '\'' | '`'));
                if arg.starts_with('-') {
                    i += 1;
                    continue;
                }
                if matches!(arg, "|" | "||" | "&&" | ";" | ">" | ">>") {
                    break;
                }
                out.push(arg.to_string());
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    out
}

fn obligation_text(user_text: &str) -> &str {
    let Some(rest) = user_text.strip_prefix("[Memory context]\n") else {
        return user_text;
    };
    rest.find("\n\n")
        .map(|index| &rest[index + 2..])
        .unwrap_or(user_text)
}

/// Directories admitted because a successful observation named the user's token.
pub(crate) fn roots_from_observation(
    user_text: &str,
    command: &str,
    output: &str,
    workspace: &std::path::Path,
) -> Vec<String> {
    let tokens = name_tokens(user_text);
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut roots = Vec::new();
    let cmd = command.trim();
    if !cmd.is_empty() && !cmd.contains(char::is_whitespace) {
        for token in &tokens {
            if cmd == token.as_str() {
                if cmd.starts_with('/') {
                    push_unique(&mut roots, cmd.to_string());
                } else {
                    push_unique(
                        &mut roots,
                        workspace.join(cmd).to_string_lossy().into_owned(),
                    );
                }
            }
        }
    }
    for path in absolute_paths_in(command)
        .into_iter()
        .chain(absolute_paths_in(output))
    {
        if let Some(root) = prefix_through_token(&path, &tokens) {
            push_unique(&mut roots, root);
        }
    }
    let listed_dirs = absolute_paths_in(command);
    for token in &tokens {
        if output_has_bare_name(output, token) {
            for dir in &listed_dirs {
                push_unique(
                    &mut roots,
                    format!("{}/{}", dir.trim_end_matches('/'), token),
                );
            }
        }
        for rel in relative_paths_in(output) {
            if rel.split('/').any(|part| part == token) {
                if let Some(root) =
                    prefix_through_token(&workspace.join(&rel).to_string_lossy(), &tokens)
                {
                    push_unique(&mut roots, root);
                }
            }
        }
    }
    roots
}

fn push_unique(roots: &mut Vec<String>, root: String) {
    if !root.is_empty() && !roots.iter().any(|seen| seen == &root) {
        roots.push(root);
    }
}

fn prefix_through_token(path: &str, tokens: &[String]) -> Option<String> {
    let mut acc = String::new();
    for (index, comp) in path.split('/').filter(|part| !part.is_empty()).enumerate() {
        if path.starts_with('/') && index == 0 {
            acc = format!("/{comp}");
        } else if acc.is_empty() {
            acc = comp.to_string();
        } else {
            acc = format!("{acc}/{comp}");
        }
        if tokens.iter().any(|token| token == comp) {
            return Some(acc);
        }
    }
    None
}

fn output_has_bare_name(output: &str, token: &str) -> bool {
    output.split_whitespace().any(|word| {
        let bare = word.trim_matches(|c| matches!(c, '"' | '\'' | '`' | ',' | ':'));
        bare == token
    })
}

fn relative_paths_in(output: &str) -> Vec<String> {
    output
        .split_whitespace()
        .filter_map(|word| {
            let bare = word.trim_matches(|c| matches!(c, '"' | '\'' | '`' | ','));
            if bare.contains('/') && !bare.starts_with('/') && !bare.contains("..") {
                Some(bare.to_string())
            } else {
                None
            }
        })
        .collect()
}

fn list_only(user_text: &str) -> bool {
    let user_text = obligation_text(user_text);
    let lower = user_text.to_lowercase();
    let listing = user_text.contains("列出")
        || user_text.contains("列表")
        || user_text.contains("有哪些")
        || lower.contains("list files")
        || lower.contains("what files");
    listing && !external_predicate(user_text) && !content_verb(user_text)
}

fn content_verb(user_text: &str) -> bool {
    user_text.contains("读取")
        || user_text.contains("读文件")
        || user_text.contains("检查")
        || user_text.contains("查看")
        || user_text.contains("比较")
        || user_text.contains("对比")
        || has_word(user_text, "read")
        || has_word(user_text, "check")
        || has_word(user_text, "inspect")
        || has_word(user_text, "compare")
}

fn external_predicate(user_text: &str) -> bool {
    let user_text = obligation_text(user_text);
    user_text.contains("更新")
        || user_text.contains("对齐")
        || user_text.contains("上游")
        || user_text.contains("官方")
        || user_text.contains("现状")
        || has_word(user_text, "update")
        || has_word(user_text, "align")
        || has_word(user_text, "alignment")
        || has_word(user_text, "upstream")
        || has_word(user_text, "official")
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part.eq_ignore_ascii_case(word))
}

fn has_named_target(user_text: &str) -> bool {
    !name_tokens(user_text).is_empty() || !absolute_paths_in(obligation_text(user_text)).is_empty()
}

pub(crate) fn content_required(user_text: &str) -> bool {
    let task = obligation_text(user_text);
    // Targets identify what to read; a name alone does not request a read.
    // For example, a command operand or an output label can look like a project name.
    !list_only(task)
        && has_named_target(task)
        && (content_verb(task)
            || external_predicate(task)
            || task.contains("最新")
            || task.contains("状况")
            || task.contains("状态")
            || has_word(task, "latest")
            || lower_has_phrase(task, "status of"))
}

pub(crate) fn external_required(user_text: &str) -> bool {
    if list_only(user_text)
        || absolute_paths_in(user_text).len() >= 2
        || !has_named_target(user_text)
    {
        return false;
    }
    external_predicate(user_text)
}

fn each_requested(user_text: &str) -> bool {
    let user_text = obligation_text(user_text);
    user_text.contains('各')
        || user_text.contains("每一个")
        || user_text.contains("每个")
        || has_word(user_text, "every")
        || has_word(user_text, "each")
}

fn is_content_tool(tool: &str) -> bool {
    matches!(tool, "file_read" | "pdf_read" | "image_info")
}

pub(crate) fn command_is_external(tool: &str, command: &str) -> bool {
    match tool {
        "http_request" | "web_search" | "browser" | "browser_open" => true,
        "shell" => shell_contacts_remote(command),
        _ => false,
    }
}

fn shell_contacts_remote(command: &str) -> bool {
    let mut tokens = command.split_whitespace().map(|tok| {
        tok.trim_matches(|c| matches!(c, '"' | '\'' | '`'))
            .to_string()
    });
    while let Some(tok) = tokens.next() {
        if is_env_assignment(&tok) {
            continue;
        }
        if tok == "curl" || tok == "wget" || tok == "gh" {
            return true;
        }
        if tok == "git" {
            return tokens.any(|sub| matches!(sub.as_str(), "fetch" | "ls-remote" | "pull"));
        }
        return false;
    }
    false
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

fn file_like(path: &str) -> bool {
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains('.'))
}

fn under_root(path: &str, roots: &[String]) -> bool {
    let path = std::path::Path::new(path);
    roots
        .iter()
        .any(|root| path.starts_with(std::path::Path::new(root)))
}

fn content_card_matches(card: &EvidenceCard, roots: &[String], tokens: &[String]) -> bool {
    if !card.success || card.truncated || !is_content_tool(&card.tool) {
        return false;
    }
    card.targets.iter().any(|target| {
        under_root(target, roots)
            || tokens
                .iter()
                .any(|token| target.split(['/', '\\']).any(|part| part == token))
    })
}

fn listed_files(cards: &[EvidenceCard], roots: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for card in cards {
        if !card.success || !matches!(card.tool.as_str(), "shell" | "glob_search") {
            continue;
        }
        for path in absolute_paths_in(&card.body) {
            if file_like(&path) && under_root(&path, roots) && !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// User explicitly allows continuing after a failed read (E2E T3 / RAO-011 recovery path).
fn read_failure_fallback_allowed(user_text: &str) -> bool {
    let t = obligation_text(user_text);
    t.contains("若失败")
        || t.contains("如果失败")
        || t.contains("失败则")
        || t.contains("失败，再")
        || t.contains("失败后再")
        || (has_word(t, "fail") && (t.contains("then") || t.contains("再")))
        || lower_has_phrase(t, "if that fails")
        || lower_has_phrase(t, "on failure")
}

fn workspace_list_after_fail(user_text: &str) -> bool {
    let t = obligation_text(user_text);
    (t.contains('列') || t.contains("列出") || has_word(t, "list"))
        && (t.contains("workspace") || t.contains("工作区") || t.contains("根目录"))
}

fn failed_read_attempt(
    card: &EvidenceCard,
    roots: &[String],
    tokens: &[String],
    user_text: &str,
) -> bool {
    if card.tool != "file_read" || card.success {
        return false;
    }
    if card.targets.iter().any(|target| {
        under_root(target, roots)
            || tokens
                .iter()
                .any(|token| target.split(['/', '\\']).any(|part| part == token))
    }) {
        return true;
    }
    if tokens
        .iter()
        .any(|token| card.command.contains(token.as_str()))
    {
        return true;
    }
    for path in absolute_paths_in(obligation_text(user_text)) {
        if card.command.contains(&path)
            || card.targets.iter().any(|t| t == &path || t.contains(&path))
        {
            return true;
        }
        if let Some(leaf) = path.rsplit('/').next().filter(|s| !s.is_empty()) {
            if card.command.contains(leaf) || card.targets.iter().any(|t| t.contains(leaf)) {
                return true;
            }
        }
    }
    false
}

fn successful_workspace_listing(card: &EvidenceCard, list_after_fail: bool) -> bool {
    if !card.success {
        return false;
    }
    match card.tool.as_str() {
        "glob_search" => true,
        "shell" => {
            if list_after_fail {
                return true;
            }
            let cmd = card.command.to_ascii_lowercase();
            cmd.contains("ls") || cmd.starts_with("dir")
        }
        _ => false,
    }
}

fn read_failure_fallback_satisfied(
    user_text: &str,
    cards: &[EvidenceCard],
    roots: &[String],
    tokens: &[String],
) -> bool {
    if !read_failure_fallback_allowed(user_text) {
        return false;
    }
    let had_failed = cards
        .iter()
        .any(|card| failed_read_attempt(card, roots, tokens, user_text));
    if !had_failed {
        return false;
    }
    if workspace_list_after_fail(user_text) {
        return cards.iter().any(|c| successful_workspace_listing(c, true));
    }
    true
}

pub(crate) fn obligation_gap(
    user_text: &str,
    cards: &[EvidenceCard],
    roots: &[String],
) -> Option<String> {
    let tokens = name_tokens(user_text);
    let mut parts = Vec::new();
    if content_required(user_text)
        && !read_failure_fallback_satisfied(user_text, cards, roots, &tokens)
    {
        if each_requested(user_text) {
            let missing = listed_files(cards, roots)
                .into_iter()
                .filter(|path| {
                    !cards
                        .iter()
                        .any(|card| content_card_matches(card, std::slice::from_ref(path), &tokens))
                })
                .count();
            if missing > 0 {
                parts.push(format!("{missing} listed file(s) were not read"));
            } else if !cards
                .iter()
                .any(|card| content_card_matches(card, roots, &tokens))
            {
                parts.push("the named target has no successful read".into());
            }
        } else if !cards
            .iter()
            .any(|card| content_card_matches(card, roots, &tokens))
        {
            parts.push("the named target has no successful read".into());
        }
    }
    if external_required(user_text) && !cards.iter().any(external_observation_ok) {
        parts.push("no external observation".into());
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("Missing evidence: {}.", parts.join("; ")))
    }
}

/// External card that can close an update obligation (VL-RAO-012).
pub(crate) fn external_observation_ok(card: &EvidenceCard) -> bool {
    card.success
        && !card.truncated
        && command_is_external(&card.tool, &card.command)
        && !body_is_html_document(&card.body)
}

fn body_is_html_document(body: &str) -> bool {
    let trimmed = body.trim_start();
    let head: String = trimmed.chars().take(16).collect();
    let lower = head.to_ascii_lowercase();
    lower.starts_with("<!doctype") || lower.starts_with("<html")
}

fn currency_claim(reply: &str) -> bool {
    reply.contains("已更新")
        || reply.contains("无更新")
        || reply.contains("没有更新")
        || reply.contains("已对齐")
        || reply.contains("未对齐")
        || reply.contains("不一致")
        || reply.contains("当前")
        || reply.contains("现在")
        || reply.contains("有效")
        || reply.contains("过时")
        || has_word(reply, "updated")
        || has_word(reply, "aligned")
        || has_word(reply, "current")
        || has_word(reply, "live")
        || has_word(reply, "presently")
        || has_word(reply, "valid")
        || has_word(reply, "outdated")
        || has_word(reply, "update")
        || lower_has_phrase(reply, "no change")
}

fn lower_has_phrase(text: &str, phrase: &str) -> bool {
    text.to_ascii_lowercase().contains(phrase)
}

fn cites_qualifying_external(cited: &[String], cards: &[EvidenceCard]) -> bool {
    cited.iter().any(|id| {
        cards
            .iter()
            .any(|card| card.id == *id && external_observation_ok(card))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(
        id: &str,
        target: &str,
        success: bool,
        truncated: bool,
        start: Option<&str>,
        body: &str,
    ) -> EvidenceCard {
        EvidenceCard {
            id: id.into(),
            tool: "shell".into(),
            command: format!("cat {target}"),
            targets: vec![target.into()],
            success,
            truncated,
            start: start.map(str::to_string),
            end: start.map(str::to_string),
            body: body.into(),
        }
    }

    #[test]
    fn dated_card_outside_user_range_cannot_support_in_range_claim() {
        let cards = vec![
            card(
                "c1",
                "/tmp/a.txt",
                true,
                false,
                Some("2026-08-20T00:00:00"),
                "old",
            ),
            card(
                "c2",
                "/tmp/a.txt",
                true,
                false,
                Some("2026-09-29T00:07:00"),
                "new",
            ),
        ];
        let user = "Report since 2026-09-28.";
        let pack = writeup_pack(user, &cards, "2026-09-29T17:00:00Z", None);
        assert!(pack.contains("- c1 "));
        assert!(pack.contains("- c2 "));
        assert!(pack.contains("in_range=false"));
        assert!(pack.contains("in_range=true"));
        let issue = citation_issue("On 2026-09-28 the note failed [c1]", user, &cards, &[]);
        assert!(issue.is_some(), "{issue:?}");
        assert!(citation_issue("On 2026-09-29 the note held [c2]", user, &cards, &[]).is_none());
    }

    #[test]
    fn unspecified_range_latest_status_cites_newest_card() {
        let cards = vec![
            card(
                "c1",
                "/tmp/a.txt",
                true,
                false,
                Some("2026-08-01T00:00:00"),
                "old",
            ),
            card(
                "c2",
                "/tmp/a.txt",
                true,
                false,
                Some("2026-09-29T00:07:00"),
                "new",
            ),
        ];
        let user = "What is the note?";
        assert_eq!(task_window(user, &cards), TaskWindow::Latest);
        assert!(citation_issue("最新状况是 old [c1]", user, &cards, &[]).is_some());
        assert!(citation_issue("最新状况是 new [c2]", user, &cards, &[]).is_none());
    }

    #[test]
    fn comparison_request_keeps_both_periods() {
        let cards = vec![
            card(
                "c1",
                "/tmp/a.txt",
                true,
                false,
                Some("2026-08-01T00:00:00"),
                "old",
            ),
            card(
                "c2",
                "/tmp/a.txt",
                true,
                false,
                Some("2026-09-01T00:00:00"),
                "new",
            ),
        ];
        let user = "Compare 2026-08-01 with 2026-09-01.";
        assert!(matches!(
            task_window(user, &cards),
            TaskWindow::Comparison { .. }
        ));
        assert!(citation_issue("August record is old [c1]", user, &cards, &[]).is_none());
    }

    #[test]
    fn truncated_card_rejects_universal_claim() {
        let cards = vec![card("c1", "/tmp/a.txt", true, true, None, "one line")];
        let user = "Read the note.";
        assert!(citation_issue("全部完成 [c1]", user, &cards, &[]).is_some());
        assert!(citation_issue("样本显示一行 [c1]", user, &cards, &[]).is_none());
    }

    #[test]
    fn same_target_conflicting_success_requires_both_citations() {
        let mut fail = card("c1", "/tmp/a.txt", false, false, None, "missing");
        fail.command = "cat /tmp/a.txt".into();
        let mut ok = card("c2", "/tmp/a.txt", true, false, None, "present");
        ok.command = "cat /tmp/a.txt".into();
        let cards = vec![fail, ok];
        let user = "Read the note.";
        assert!(citation_issue("读取成功 [c2]", user, &cards, &[]).is_some());
        assert!(citation_issue("读取成功 [c1][c2]", user, &cards, &[]).is_none());
    }

    #[test]
    fn citation_allows_date_in_reply_when_cited_card_undated() {
        let cards = vec![card("c1", "/tmp/a.txt", true, false, None, "hello")];
        let user = "Read the note.";
        assert!(
            citation_issue("On 2026-09-29 the note says hello [c1]", user, &cards, &[]).is_none()
        );
    }

    #[test]
    fn citation_rejects_date_outside_bounded_card() {
        let mut bounded = card(
            "c1",
            "/tmp/a.txt",
            true,
            false,
            Some("2026-08-01"),
            "august",
        );
        bounded.end = Some("2026-08-31".into());
        let user = "Read August log.";
        assert!(citation_issue("On 2026-09-15 it failed [c1]", user, &[bounded], &[]).is_some());
    }

    #[test]
    fn undated_cards_skip_time_rule() {
        let cards = vec![card("c1", "/tmp/a.txt", true, false, None, "hello")];
        let user = "Read the note.";
        assert_eq!(task_window(user, &cards), TaskWindow::Undated);
        let pack = writeup_pack(user, &cards, "2026-09-29T17:00:00Z", None);
        assert!(pack.contains("answered_at: 2026-09-29T17:00:00Z"));
        assert!(pack.contains("window: undated"));
        assert!(!pack.contains("window: since 2026-09-29"));
        assert!(citation_issue("the note says hello [c1]", user, &cards, &[]).is_none());
    }

    #[test]
    fn targets_in_ignores_bare_version_tokens() {
        let targets = targets_in("python3.12 -m pip install foo");
        assert!(targets.is_empty());
        let paths = targets_in("rg needle /tmp/note.txt");
        assert_eq!(paths, vec!["/tmp/note.txt"]);
    }

    #[test]
    fn covered_by_rejects_command_after_card_end() {
        let mut bounded = card(
            "c1",
            "/data/log.txt",
            true,
            false,
            Some("2026-01-01"),
            "jan",
        );
        bounded.end = Some("2026-01-31".into());
        let cards = vec![bounded];
        let after = r#"{"command":"grep err /data/log.txt 2026-02-15"}"#;
        assert_eq!(covered_by(&cards, after), None);
        let inside = r#"{"command":"cat /data/log.txt 2026-01-15"}"#;
        assert_eq!(covered_by(&cards, inside), Some("c1"));
    }

    #[test]
    fn covered_target_skips_repeat_call() {
        let cards = vec![card("c1", "/tmp/note.txt", true, false, None, "hello")];
        let again = r#"{"command":"cat /tmp/note.txt"}"#;
        assert_eq!(covered_by(&cards, again), Some("c1"));
    }

    #[test]
    fn truncated_card_allows_wider_call() {
        let mut prior = card("c1", "/tmp/note.txt", true, true, None, "one");
        prior.command = "head -5 /tmp/note.txt".into();
        let wider = r#"{"command":"cat /tmp/note.txt"}"#;
        assert_eq!(covered_by(&[prior], wider), None);
    }

    #[test]
    fn failed_card_does_not_cover() {
        let cards = vec![card(
            "c1",
            "/data/proj-alpha/a.txt",
            false,
            false,
            None,
            "denied",
        )];
        let again = r#"{"path":"/data/proj-alpha/a.txt"}"#;
        assert_eq!(covered_by(&cards, again), None);
    }

    #[test]
    fn memory_preamble_does_not_open_a_content_obligation() {
        let user = "[Memory context]\n- age_fact: Age is 45\n\nhello";
        assert!(!content_required(user));
        assert!(obligation_gap(user, &[], &[]).is_none());
    }

    #[test]
    fn user_absolute_path_is_a_read_root() {
        let roots = initial_read_roots("Read /data/proj-alpha/notes.txt please");
        assert_eq!(roots, vec!["/data/proj-alpha/notes.txt".to_string()]);
    }

    #[test]
    fn absolute_paths_strip_cjk_punctuation_after_path() {
        let paths = absolute_paths_in("读取 /nonexistent/path-velaclaw-e2e；若失败");
        assert_eq!(paths, vec!["/nonexistent/path-velaclaw-e2e".to_string()]);
    }

    #[test]
    fn listed_name_token_admits_that_directory_only() {
        let roots = roots_from_observation(
            "Inspect proj-alpha",
            "ls /data",
            "other\nproj-alpha\n",
            std::path::Path::new("/work"),
        );
        assert_eq!(roots, vec!["/data/proj-alpha".to_string()]);
    }

    #[test]
    fn unrelated_absolute_path_stays_denied() {
        let roots = initial_read_roots("Inspect proj-alpha");
        assert!(roots.is_empty());
        assert_eq!(
            name_tokens("Inspect proj-alpha"),
            vec!["proj-alpha".to_string()]
        );
        assert!(name_tokens("What is the citation?").is_empty());
    }

    #[test]
    fn listing_does_not_satisfy_content() {
        let mut listed = card("c1", "/data/proj-alpha", true, false, None, "notes.txt");
        listed.tool = "shell".into();
        listed.command = "ls /data/proj-alpha".into();
        let user = "Inspect proj-alpha";
        let roots = vec!["/data/proj-alpha".to_string()];
        assert!(content_required(user));
        assert!(obligation_gap(user, &[listed], &roots).is_some());
    }

    #[test]
    fn list_only_request_has_no_content_obligation() {
        let user = "list files in proj-alpha";
        assert!(!content_required(user));
        assert!(!external_required(user));
        assert!(obligation_gap(user, &[], &[]).is_none());
    }

    #[test]
    fn a_named_command_operand_does_not_open_a_file_read_obligation() {
        let task = "Run a command that prints project_alpha and quote the output.";
        assert!(has_named_target(task));
        assert!(obligation_gap(task, &[], &[]).is_none());
        assert!(content_required(
            "Run a command that prints project_alpha, then read the file project_alpha."
        ));
    }

    #[test]
    fn file_read_card_closes_obligation_for_named_probe() {
        let mut read = card("c1", "e2e_probe.txt", true, false, None, "ok");
        read.tool = "file_read".into();
        read.command = "e2e_probe.txt".into();
        read.targets = vec!["e2e_probe.txt".into()];
        let user = "用 file_write 写入 e2e_probe.txt，再用 file_read 读取 e2e_probe.txt";
        assert!(content_required(user));
        assert!(obligation_gap(user, &[read], &[]).is_none());
    }

    #[test]
    fn absolute_path_read_fail_then_shell_lists_closes_obligation() {
        let mut miss = card(
            "c1",
            "/nonexistent/path-velaclaw-e2e",
            false,
            false,
            None,
            "not found",
        );
        miss.tool = "file_read".into();
        miss.command = "/nonexistent/path-velaclaw-e2e".into();
        miss.targets = vec!["/nonexistent/path-velaclaw-e2e".into()];
        let mut listed = card("c2", ".", true, false, None, "e2e_probe.txt");
        listed.tool = "shell".into();
        listed.command = "pwd".into();
        let user = "读取文件 /nonexistent/path-velaclaw-e2e；若失败，再列 workspace 根目录并说明。";
        let roots = initial_read_roots(user);
        assert!(content_required(user));
        assert!(obligation_gap(user, &[miss, listed], &roots).is_none());
    }

    #[test]
    fn read_failure_fallback_does_not_require_card_citations() {
        let mut miss = card(
            "c1",
            "nonexistent-velaclaw-e2e.txt",
            false,
            false,
            None,
            "not found",
        );
        miss.tool = "file_read".into();
        miss.command = "nonexistent-velaclaw-e2e.txt".into();
        miss.targets = vec!["nonexistent-velaclaw-e2e.txt".into()];
        let mut listed = card("c2", ".", true, false, None, "e2e_probe.txt");
        listed.tool = "shell".into();
        listed.command = "ls".into();
        let user = "用 file_read 读 nonexistent-velaclaw-e2e.txt；若失败，用 shell ls 列出 workspace 根目录";
        assert!(citation_issue(
            "读取失败，已列出 workspace 根目录。",
            user,
            &[miss, listed],
            &[]
        )
        .is_none());
    }

    #[test]
    fn read_failure_then_ls_closes_obligation_when_user_allows_fallback() {
        let mut miss = card(
            "c1",
            "nonexistent-velaclaw-e2e.txt",
            false,
            false,
            None,
            "not found",
        );
        miss.tool = "file_read".into();
        miss.command = "nonexistent-velaclaw-e2e.txt".into();
        miss.targets = vec!["nonexistent-velaclaw-e2e.txt".into()];
        let mut listed = card("c2", ".", true, false, None, "e2e_probe.txt");
        listed.tool = "shell".into();
        listed.command = "ls".into();
        let user = "用 file_read 读 nonexistent-velaclaw-e2e.txt；若失败，用 shell ls 列出 workspace 根目录";
        assert!(content_required(user));
        assert!(obligation_gap(user, &[miss, listed], &[]).is_none());
    }

    #[test]
    fn card_from_call_accepts_filepath_alias() {
        let card = card_from_call(
            0,
            "file_write",
            r#"{"filepath":"e2e_probe.txt","content":"ok"}"#,
            "written",
            true,
        );
        assert_eq!(card.targets, vec!["e2e_probe.txt"]);
    }

    #[test]
    fn roots_from_observation_admits_relative_file_command() {
        let roots = roots_from_observation(
            "read e2e_probe.txt",
            "e2e_probe.txt",
            "1: ok",
            std::path::Path::new("/work"),
        );
        assert!(
            roots.iter().any(|r| r.ends_with("e2e_probe.txt")),
            "{roots:?}"
        );
    }

    #[test]
    fn update_with_one_name_requires_external() {
        let user = "Has proj-alpha had an update?";
        assert!(content_required(user));
        assert!(external_required(user));
        let gap = obligation_gap(user, &[], &[]).expect("open");
        assert!(gap.contains("no external observation"));
        assert!(gap.contains("no successful read"));
    }

    #[test]
    fn two_local_paths_skip_external() {
        let user = "Compare /data/proj-alpha/a.txt and /data/proj-beta/b.txt";
        assert!(!external_required(user));
        assert!(content_required(user));
    }

    #[test]
    fn latest_alone_does_not_require_external() {
        let user = "proj-alpha 的最新状况";
        assert!(!external_required(user));
        assert!(content_required(user));
    }

    #[test]
    fn git_status_is_not_external_git_fetch_is() {
        assert!(!command_is_external("shell", "git status"));
        assert!(command_is_external("shell", "git fetch origin"));
        assert!(command_is_external(
            "shell",
            "curl https://example.test/models"
        ));
        assert!(command_is_external(
            "http_request",
            "https://example.test/models"
        ));
        assert!(!command_is_external("shell", "ls /data/proj-alpha"));
    }

    #[test]
    fn currency_sentence_cites_content_and_external() {
        let mut local = card("c1", "/data/proj-alpha/a.txt", true, false, None, "local");
        local.tool = "file_read".into();
        let mut remote = card(
            "c2",
            "https://example.test/models",
            true,
            false,
            None,
            "remote",
        );
        remote.tool = "http_request".into();
        remote.command = "https://example.test/models".into();
        let cards = vec![local, remote];
        let user = "Has proj-alpha had an update?";
        assert!(citation_issue("proj-alpha 无更新 [c1]", user, &cards, &[]).is_some());
        assert!(citation_issue("proj-alpha 无更新 [c1][c2]", user, &cards, &[]).is_none());
    }

    #[test]
    fn html_external_does_not_satisfy_update_obligation() {
        let mut html = card(
            "c1",
            "https://example.test/",
            true,
            false,
            None,
            "<!DOCTYPE html><html><body>marketing</body></html>",
        );
        html.tool = "http_request".into();
        html.command = "https://example.test/".into();
        let user = "Has proj-alpha had an update?";
        let gap = obligation_gap(user, &[html.clone()], &[]).expect("open");
        assert!(gap.contains("no external observation"));
        assert!(!external_observation_ok(&html));
    }

    #[test]
    fn json_external_satisfies_update_obligation() {
        let mut local = card("c1", "/data/proj-alpha/a.txt", true, false, None, "local");
        local.tool = "file_read".into();
        let mut remote = card(
            "c2",
            "https://example.test/models",
            true,
            false,
            None,
            r#"{"models":["a","b"]}"#,
        );
        remote.tool = "http_request".into();
        remote.command = "https://example.test/models".into();
        let user = "Has proj-alpha had an update?";
        let roots = vec!["/data/proj-alpha".to_string()];
        assert!(external_observation_ok(&remote));
        assert!(obligation_gap(user, &[local, remote], &roots).is_none());
    }

    #[test]
    fn current_claim_requires_qualifying_external_card() {
        let mut local = card("c1", "/data/proj-alpha/a.txt", true, false, None, "local");
        local.tool = "file_read".into();
        let mut html = card(
            "c2",
            "https://example.test/",
            true,
            false,
            None,
            "<html><body>ok</body></html>",
        );
        html.tool = "http_request".into();
        html.command = "https://example.test/".into();
        let mut json = card(
            "c3",
            "https://example.test/api",
            true,
            false,
            None,
            r#"{"ok":true}"#,
        );
        json.tool = "http_request".into();
        json.command = "https://example.test/api".into();
        let user = "Has proj-alpha had an update?";
        assert!(citation_issue(
            "current status is fine [c1][c2]",
            user,
            &[local.clone(), html],
            &[]
        )
        .is_some());
        assert!(
            citation_issue("current status is fine [c1][c3]", user, &[local, json], &[]).is_none()
        );
    }

    #[test]
    fn local_config_phrase_admits_config_dir_root() {
        let roots = initial_read_roots_with_config(
            "What is my local config on this machine?",
            Some("/tmp/velaclaw-test-config"),
        );
        assert!(roots.iter().any(|r| r == "/tmp/velaclaw-test-config"));
        let bare =
            initial_read_roots_with_config("Inspect proj-alpha", Some("/tmp/velaclaw-test-config"));
        assert!(!bare.iter().any(|r| r == "/tmp/velaclaw-test-config"));
    }

    #[test]
    fn no_product_edit_from_dont_change_code() {
        let policy = parse_write_policy("don't change code; probe only", "abc123");
        assert!(policy.no_product_edit);
        assert!(!policy.no_scratch_write);
        assert!(path_under_turn_scratch(
            &format!("{}/probe.sh", policy.scratch_rel),
            &policy.scratch_rel
        ));
        assert!(!path_under_turn_scratch("src/main.rs", &policy.scratch_rel));
    }

    #[test]
    fn read_only_opens_no_scratch_write() {
        let policy = parse_write_policy("read-only please", "xyz");
        assert!(policy.no_scratch_write);
        assert!(!policy.no_product_edit);
    }
}
