//! @mention parsing and routing (DESIGN.md §3.1, FLOWCHART.md §3).
//!
//! Pure functions over plain data — no database, no webview — so the
//! routing rules are unit-testable in isolation. The database-backed part
//! (which workers exist, their queue depths) is supplied by the caller as
//! `WorkerInfo` rows; `resolve_targets` only decides.
//!
//! Rules, from the spec:
//! * `@alias prompt` — strip the tag, route to that one enabled worker.
//! * `@auto prompt` — least-recently-used idle enabled worker; if none is
//!   idle, the enabled worker with the shortest queue.
//! * `@all prompt` — every enabled worker, for side-by-side comparison.
//! * The message must start with a directive and the prompt must be
//!   non-empty after stripping. Aliases match case-insensitively
//!   (DATABASE.md stores `alias` `UNIQUE COLLATE NOCASE`).

/// A parsed `@mention` message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMention {
    /// The directive as typed, e.g. `@muse_us1`, `@auto`, `@all`.
    pub directive: String,
    /// Which target the directive selects.
    pub target: Target,
    /// The prompt with the mention tag stripped and trimmed.
    pub prompt: String,
}

/// Which worker(s) a directive selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// One worker, by alias (lowercased).
    Alias(String),
    /// Least-recently-used idle worker, with shortest-queue fallback.
    Auto,
    /// Every enabled worker.
    All,
}

/// Why routing failed. The message is user-facing copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// No leading `@directive` at all.
    NoDirective,
    /// Nothing left after the tag was stripped.
    EmptyPrompt,
    /// No enabled worker has this alias.
    UnknownAlias(String),
    /// The alias exists but the worker is disabled.
    DisabledAlias(String),
    /// No enabled worker exists for `@auto` / `@all`.
    NoWorkers,
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RouteError::NoDirective => write!(
                f,
                "Start your message with @alias, @auto, or @all so RelayDesk knows where to send it"
            ),
            RouteError::EmptyPrompt => {
                write!(f, "Write a prompt after the @mention")
            }
            RouteError::UnknownAlias(a) => {
                write!(f, "No worker named @{a} — add the account first")
            }
            RouteError::DisabledAlias(a) => {
                write!(f, "@{a} is disabled — enable the worker first")
            }
            RouteError::NoWorkers => write!(f, "No enabled workers — add an account first"),
        }
    }
}

impl std::error::Error for RouteError {}

/// Parse the leading `@directive` off a submitted message.
///
/// Accepts `@alias`, `@auto`, `@all` (case-insensitive for the alias).
/// The directive must be the first token; anything after it is the prompt.
pub fn parse_mention(raw: &str) -> Result<ParsedMention, RouteError> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix('@').ok_or(RouteError::NoDirective)?;
    let (tag, prompt) = match rest.split_once(char::is_whitespace) {
        Some((tag, prompt)) => (tag, prompt.trim()),
        None => (rest, ""),
    };
    if tag.is_empty() {
        return Err(RouteError::NoDirective);
    }
    if prompt.is_empty() {
        return Err(RouteError::EmptyPrompt);
    }
    let tag_lower = tag.to_ascii_lowercase();
    let target = match tag_lower.as_str() {
        "auto" => Target::Auto,
        "all" => Target::All,
        _ => Target::Alias(tag_lower.clone()),
    };
    Ok(ParsedMention {
        directive: format!("@{tag}"),
        target,
        prompt: prompt.to_string(),
    })
}

/// The worker facts routing needs. Supplied by the caller (from SQLite).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerInfo {
    pub id: String,
    pub alias: String,
    pub status: String,
    pub is_enabled: bool,
    /// Last dispatch, epoch ms; `None` sorts before any timestamp
    /// (never-used workers are the least recently used).
    pub last_used_at: Option<i64>,
    /// Pending + running queue rows for this worker.
    pub queue_depth: usize,
}

fn is_idle(w: &WorkerInfo) -> bool {
    w.is_enabled && w.status == "idle"
}

/// Resolve a parsed directive to target worker ids.
///
/// `workers` is every account in the database (enabled and disabled).
pub fn resolve_targets(
    parsed: &ParsedMention,
    workers: &[WorkerInfo],
) -> Result<Vec<String>, RouteError> {
    match &parsed.target {
        Target::Alias(alias) => {
            let found = workers
                .iter()
                .find(|w| w.alias.eq_ignore_ascii_case(alias));
            match found {
                None => Err(RouteError::UnknownAlias(alias.clone())),
                Some(w) if !w.is_enabled => Err(RouteError::DisabledAlias(alias.clone())),
                Some(w) => Ok(vec![w.id.clone()]),
            }
        }
        Target::Auto => {
            let enabled: Vec<&WorkerInfo> =
                workers.iter().filter(|w| w.is_enabled).collect();
            if enabled.is_empty() {
                return Err(RouteError::NoWorkers);
            }
            // Prefer an idle worker, least recently used first.
            let mut idle: Vec<&WorkerInfo> =
                enabled.iter().copied().filter(|w| is_idle(w)).collect();
            idle.sort_by_key(|w| w.last_used_at.unwrap_or(i64::MIN));
            if let Some(w) = idle.first() {
                return Ok(vec![w.id.clone()]);
            }
            // All busy: shortest queue, then least recently used.
            let mut busy = enabled;
            busy.sort_by_key(|w| (w.queue_depth, w.last_used_at.unwrap_or(i64::MIN)));
            Ok(vec![busy[0].id.clone()])
        }
        Target::All => {
            let ids: Vec<String> = workers
                .iter()
                .filter(|w| w.is_enabled)
                .map(|w| w.id.clone())
                .collect();
            if ids.is_empty() {
                return Err(RouteError::NoWorkers);
            }
            Ok(ids)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(id: &str, alias: &str, status: &str, enabled: bool, last: Option<i64>, depth: usize) -> WorkerInfo {
        WorkerInfo {
            id: id.to_string(),
            alias: alias.to_string(),
            status: status.to_string(),
            is_enabled: enabled,
            last_used_at: last,
            queue_depth: depth,
        }
    }

    fn pool() -> Vec<WorkerInfo> {
        vec![
            worker("w1", "muse_us1", "idle", true, Some(100), 0),
            worker("w2", "claude_1", "idle", true, Some(50), 0),
            worker("w3", "gpt_work", "busy", true, Some(200), 2),
            worker("w4", "off_1", "sleeping", false, None, 0),
        ]
    }

    #[test]
    fn parses_alias_and_strips_tag() {
        let p = parse_mention("@muse_us1 Create a 30s drone reel").unwrap();
        assert_eq!(p.target, Target::Alias("muse_us1".to_string()));
        assert_eq!(p.prompt, "Create a 30s drone reel");
        assert_eq!(p.directive, "@muse_us1");
    }

    #[test]
    fn parses_auto_and_all_case_insensitively() {
        assert_eq!(parse_mention("@AUTO do it").unwrap().target, Target::Auto);
        assert_eq!(parse_mention("@All do it").unwrap().target, Target::All);
        // Alias case is normalised to lowercase.
        assert_eq!(
            parse_mention("@Muse_US1 do it").unwrap().target,
            Target::Alias("muse_us1".to_string())
        );
    }

    #[test]
    fn rejects_missing_directive_and_empty_prompt() {
        assert_eq!(parse_mention("hello").unwrap_err(), RouteError::NoDirective);
        assert_eq!(parse_mention("").unwrap_err(), RouteError::NoDirective);
        assert_eq!(parse_mention("@").unwrap_err(), RouteError::NoDirective);
        assert_eq!(
            parse_mention("@muse_us1   ").unwrap_err(),
            RouteError::EmptyPrompt
        );
        assert_eq!(parse_mention("@muse_us1").unwrap_err(), RouteError::EmptyPrompt);
    }

    #[test]
    fn alias_resolution_matches_case_insensitively() {
        let p = parse_mention("@CLAUDE_1 hi").unwrap();
        assert_eq!(resolve_targets(&p, &pool()).unwrap(), vec!["w2"]);
    }

    #[test]
    fn alias_resolution_rejects_unknown_and_disabled() {
        let p = parse_mention("@nope hi").unwrap();
        assert_eq!(
            resolve_targets(&p, &pool()).unwrap_err(),
            RouteError::UnknownAlias("nope".to_string())
        );
        let p = parse_mention("@off_1 hi").unwrap();
        assert_eq!(
            resolve_targets(&p, &pool()).unwrap_err(),
            RouteError::DisabledAlias("off_1".to_string())
        );
    }

    #[test]
    fn auto_picks_least_recently_used_idle_worker() {
        // w2 (last_used 50) is older than w1 (100); both idle.
        let p = parse_mention("@auto hi").unwrap();
        assert_eq!(resolve_targets(&p, &pool()).unwrap(), vec!["w2"]);
    }

    #[test]
    fn auto_falls_back_to_shortest_queue_when_all_busy() {
        let mut pool = pool();
        pool[0].status = "busy".to_string();
        pool[0].queue_depth = 3;
        pool[1].status = "busy".to_string();
        pool[1].queue_depth = 1;
        // w2 has the shortest queue (1 vs w3's 2 vs w1's 3).
        let p = parse_mention("@auto hi").unwrap();
        assert_eq!(resolve_targets(&p, &pool).unwrap(), vec!["w2"]);
    }

    #[test]
    fn all_targets_every_enabled_worker() {
        let p = parse_mention("@all hi").unwrap();
        assert_eq!(
            resolve_targets(&p, &pool()).unwrap(),
            vec!["w1", "w2", "w3"]
        );
    }

    #[test]
    fn no_workers_errors_for_auto_and_all() {
        let empty: Vec<WorkerInfo> = vec![];
        let p = parse_mention("@auto hi").unwrap();
        assert_eq!(resolve_targets(&p, &empty).unwrap_err(), RouteError::NoWorkers);
        let p = parse_mention("@all hi").unwrap();
        assert_eq!(resolve_targets(&p, &empty).unwrap_err(), RouteError::NoWorkers);
        // Only disabled workers counts as no workers too.
        let disabled = vec![worker("w4", "off_1", "sleeping", false, None, 0)];
        let p = parse_mention("@auto hi").unwrap();
        assert_eq!(
            resolve_targets(&p, &disabled).unwrap_err(),
            RouteError::NoWorkers
        );
    }
}
