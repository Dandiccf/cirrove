//! A filtered diagnostics bundle for review before sharing.
//!
//! What the daemon knows -- `status` -- and what it did -- its journal -- are
//! what a support question needs, and both are full of the things a user must
//! not share by accident: the account they signed in with, the tenant, the
//! folders they chose, the names of their files. This replaces those and keeps
//! the rest: states, counts, timings, and the labels the user chose for their
//! connections.
//!
//! Replacement, not deletion, and stable: the same value becomes the same token
//! everywhere in the bundle, so "the same tenant on both accounts" or "the
//! same item in three journal lines" still reads, without the value itself.
//! The token carries the first eight hex characters of a SHA-256 of the value,
//! which allows correlation. Review the report even after filtering.
//!
//! Free text -- error messages, journal lines -- is scanned for the shapes
//! that carry identity: mail addresses, absolute paths, URLs, quoted strings,
//! provider item ids, GUIDs. Anything that matches goes. This is a filter on
//! shapes, not an understanding of meaning, and the bundle says so at the
//! top: read it before sharing it.
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Keys whose whole value is an identity and is replaced with a token.
const IDENTITY_KEYS: &[&str] = &[
    "account",
    "tenant",
    "drive",
    "mount_path",
    "drive_id",
    "root_id",
    "account_id",
    "item",
    "collection",
    // Pin and job paths can be relative or just a filename. Free-text
    // matching cannot distinguish these from ordinary words. Export and
    // native operation receipts also embed file and revision identities.
    "path",
    "name",
    "destination",
    "id",
    "parent_id",
    "operation",
    "file",
    "etag",
    "content_version",
    "sha256",
    "wastebasket",
];

/// `<key:hash8>` for a value: the same value, the same token.
pub fn token(kind: &str, value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    format!("<{kind}:{}>", &hex::encode(digest)[..8])
}

/// Replace identities in a status document. Structure, counts, states and
/// user-chosen labels stay; free-text values are scanned like journal text.
pub fn redact_status(value: &Value) -> Value {
    redact_value(value, None)
}

fn redact_value(value: &Value, key: Option<&str>) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), redact_value(v, Some(k))))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|v| redact_value(v, key)).collect()),
        Value::String(text) => match key {
            Some(k) if IDENTITY_KEYS.contains(&k) => Value::String(token(k, text)),
            // A label is the user's own word for the connection and is what
            // every command names it by; it stays.
            Some("label") => Value::String(text.clone()),
            _ => Value::String(redact_text(text)),
        },
        other => other.clone(),
    }
}

/// Replace, in free text, everything shaped like an identity.
pub fn redact_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut in_unquoted_path = false;
    let mut after_auth_scheme = false;
    while !rest.is_empty() {
        // Quoted and angle-bracketed spans first (including `key="..."`,
        // `key='...'` and `('...')`): a path inside delimiters is one
        // replacement, not split at internal spaces.
        if let Some((replacement, consumed)) = try_redact_delimited_span(rest) {
            in_unquoted_path = false;
            after_auth_scheme = false;
            out.push_str(&replacement);
            rest = &rest[consumed..];
            continue;
        }
        let word_end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        if word_end == 0 {
            let ws_end = rest
                .find(|c: char| !c.is_whitespace())
                .unwrap_or(rest.len());
            let ws = &rest[..ws_end];
            if ws.contains('\n') {
                after_auth_scheme = false;
            }
            if in_unquoted_path
                && !ws.contains('\n')
                && let Some((tail, consumed, still_open)) = consume_unquoted_path_continuation(rest)
            {
                out.push_str(tail);
                in_unquoted_path = still_open;
                rest = &rest[consumed..];
                continue;
            }
            in_unquoted_path = false;
            out.push_str(ws);
            rest = &rest[ws_end..];
            continue;
        }
        let word = &rest[..word_end];
        if after_auth_scheme && let Some(redacted) = redact_auth_scheme_credential(word) {
            in_unquoted_path = false;
            after_auth_scheme = false;
            out.push_str(&redacted);
            rest = &rest[word_end..];
            continue;
        }
        after_auth_scheme = is_auth_scheme_keyword(word);
        let (redacted, started_open_path) = redact_word_with_path_state(word);
        in_unquoted_path = started_open_path;
        out.push_str(&redacted);
        rest = &rest[word_end..];
    }
    out
}

fn is_auth_scheme_keyword(word: &str) -> bool {
    let trimmed = word
        .trim_start_matches(['(', '[', '{'])
        .trim_end_matches([':', '=']);
    trimmed.eq_ignore_ascii_case("bearer") || trimmed.eq_ignore_ascii_case("basic")
}

fn redact_auth_scheme_credential(word: &str) -> Option<String> {
    let trimmed = word.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '>']);
    let tail = &word[trimmed.len()..];
    let (lead, core) = match trimmed.find(|c: char| !matches!(c, '(' | '[' | '{' | '<')) {
        Some(index) => (&trimmed[..index], &trimmed[index..]),
        None => ("", trimmed),
    };
    if core.is_empty() || core.contains('=') {
        return None;
    }
    if core.len() < 12 && core.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(format!("{lead}<secret>{tail}"))
}

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

fn is_sensitive_key(key: &str) -> bool {
    let last = key
        .rsplit(['_', '.', '-'])
        .next()
        .unwrap_or(key)
        .to_ascii_lowercase();
    matches!(
        last.as_str(),
        "token"
            | "secret"
            | "password"
            | "passwd"
            | "pwd"
            | "cookie"
            | "authorization"
            | "tempauth"
            | "apikey"
            | "refresh"
            | "sig"
            | "signature"
    )
}

fn is_recognized_url_scheme(scheme: &str) -> bool {
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ws" | "wss" | "dav" | "davs" | "webdav" | "webdavs"
    )
}

fn is_private_cloud_hostname(word: &str) -> bool {
    if word.contains('/') || word.contains('@') || !word.contains('.') {
        return false;
    }
    if !word
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
    {
        return false;
    }
    let lower = word.to_ascii_lowercase();
    [
        ".sharepoint.com",
        ".sharepoint.de",
        ".sharepoint-df.com",
        ".1drv.com",
        ".icloud-content.com",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix) && lower.len() > suffix.len())
}

fn try_redact_delimited_span(rest: &str) -> Option<(String, usize)> {
    if rest.starts_with(char::is_whitespace) {
        return None;
    }
    let lead_len = rest
        .find(|c: char| !matches!(c, '(' | '[' | '{'))
        .unwrap_or(rest.len());
    let after_lead = &rest[lead_len..];
    let word_end = after_lead
        .find(char::is_whitespace)
        .unwrap_or(after_lead.len());
    let prefix_len = match after_lead[..word_end].split_once('=') {
        Some((key, _)) if !key.is_empty() && key.chars().all(is_key_char) => {
            lead_len + key.len() + 1
        }
        _ => lead_len,
    };
    let prefix = &rest[..prefix_len];
    let body = &rest[prefix_len..];
    let first = body.chars().next()?;
    match first {
        '"' => {
            let after_open = &body[1..];
            let end = after_open.find('"')?;
            if after_open[..end].contains('\n') {
                return None;
            }
            Some((format!("{prefix}\"<redacted>\""), prefix_len + 1 + end + 1))
        }
        '`' => {
            let after_open = &body[1..];
            let end = after_open.find('`')?;
            if after_open[..end].contains('\n') {
                return None;
            }
            Some((format!("{prefix}`<redacted>`"), prefix_len + 1 + end + 1))
        }
        '\u{201c}' => {
            let open_len = '\u{201c}'.len_utf8();
            let close_len = '\u{201d}'.len_utf8();
            let after_open = &body[open_len..];
            let end = after_open.find('\u{201d}')?;
            if after_open[..end].contains('\n') {
                return None;
            }
            Some((
                format!("{prefix}\u{201c}<redacted>\u{201d}"),
                prefix_len + open_len + end + close_len,
            ))
        }
        '\'' | '\u{2018}' => {
            let (open_q, close_q) = if first == '\'' {
                ('\'', '\'')
            } else {
                ('\u{2018}', '\u{2019}')
            };
            let open_len = open_q.len_utf8();
            let close_len = close_q.len_utf8();
            let after_open = &body[open_len..];
            let line_len = after_open.find('\n').unwrap_or(after_open.len());
            let line = &after_open[..line_len];
            let mut search_from = 0usize;
            let end = loop {
                let rel = line[search_from..].find(close_q)?;
                let idx = search_from + rel;
                let prev_is_alnum = line[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric);
                let next_is_alpha = line[idx + close_len..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic());
                if prev_is_alnum && next_is_alpha {
                    search_from = idx + close_len;
                    continue;
                }
                break idx;
            };
            let inner = &line[..end];
            if !(inner.starts_with('/')
                || inner.starts_with("~/")
                || inner.contains('/')
                || inner.contains('@')
                || inner.contains("://"))
            {
                return None;
            }
            Some((
                format!("{prefix}{open_q}<redacted>{close_q}"),
                prefix_len + open_len + end + close_len,
            ))
        }
        '<' => {
            let after_open = &body[1..];
            let line_len = after_open.find('\n').unwrap_or(after_open.len());
            let line = &after_open[..line_len];
            let end = line.find('>')?;
            let inner = &line[..end];
            if inner.contains('<') {
                return None;
            }
            let replacement = if let Some((scheme, after)) = inner.split_once("://")
                && is_recognized_url_scheme(scheme)
            {
                let authority = after.split(['/', '?', '#']).next().unwrap_or_default();
                if authority.eq_ignore_ascii_case("graph.microsoft.com") {
                    "<url:graph.microsoft.com>"
                } else {
                    "<url>"
                }
            } else if (inner.starts_with('/') && inner.len() > 1) || inner.starts_with("~/") {
                "<path>"
            } else if !inner.chars().any(char::is_whitespace)
                && is_mail_address(inner.strip_prefix("mailto:").unwrap_or(inner))
            {
                "<email>"
            } else {
                return None;
            };
            Some((format!("{prefix}{replacement}"), prefix_len + 1 + end + 1))
        }
        _ => None,
    }
}

fn consume_unquoted_path_continuation(rest: &str) -> Option<(&str, usize, bool)> {
    let mut cursor = 0usize;
    let mut best: Option<(&str, usize, bool)> = None;
    let mut in_diagnostic_clause = false;
    let mut terminated = false;
    for _ in 0..5 {
        let rem = &rest[cursor..];
        let ws_end = rem.find(|c: char| !c.is_whitespace()).unwrap_or(rem.len());
        if ws_end == 0 || ws_end == rem.len() || rem[..ws_end].contains('\n') {
            break;
        }
        let after_ws = &rem[ws_end..];
        let word_end = after_ws
            .find(|c: char| c.is_whitespace())
            .unwrap_or(after_ws.len());
        let word = &after_ws[..word_end];
        let next_cursor = cursor + ws_end + word_end;
        let trimmed = word.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '>']);
        let tail = &word[trimmed.len()..];
        if trimmed.is_empty()
            || trimmed.contains('=')
            || trimmed.contains("://")
            || trimmed.starts_with('/')
            || trimmed.starts_with("~/")
            || trimmed.starts_with(['(', '[', '{', '<', '"', '\'', '`', '\u{2018}', '\u{201c}'])
            || is_systemd_unit_name(trimmed)
            || (in_diagnostic_clause && is_internal_sqlite_filename(trimmed))
        {
            terminated = true;
            break;
        }
        if is_unquoted_path_slash_segment(trimmed) || is_unquoted_filename_with_ext(trimmed) {
            best = Some((tail, next_cursor, tail.is_empty()));
            in_diagnostic_clause = false;
        } else if is_diagnostic_clause_word(trimmed) {
            in_diagnostic_clause = true;
        } else if in_diagnostic_clause
            && !trimmed
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '\'' || c == '-')
        {
            in_diagnostic_clause = false;
        }
        cursor = next_cursor;
        if !tail.is_empty() {
            break;
        }
    }
    if terminated && let Some((tail, end, _)) = best {
        return Some((tail, end, false));
    }
    best
}

fn is_systemd_unit_name(trimmed: &str) -> bool {
    let Some((stem, ext)) = trimmed.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !stem.contains('/')
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.' | '@'))
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "service" | "socket" | "timer" | "target" | "slice" | "scope"
        )
}

fn is_internal_sqlite_filename(trimmed: &str) -> bool {
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "metadata.db" | "blocks.db" | "uploads.db"
    )
}

fn is_diagnostic_clause_word(trimmed: &str) -> bool {
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "while"
            | "when"
            | "during"
            | "after"
            | "before"
            | "failed"
            | "failure"
            | "error"
            | "cannot"
            | "can't"
            | "unable"
            | "could"
            | "couldn't"
            | "refused"
            | "denied"
            | "opening"
            | "reading"
            | "writing"
            | "locking"
            | "closing"
            | "migrating"
            | "querying"
            | "checking"
    )
}

fn is_unquoted_path_slash_segment(trimmed: &str) -> bool {
    let Some((lhs, rhs)) = trimmed.split_once('/') else {
        return false;
    };
    if lhs.is_empty() || rhs.is_empty() {
        return false;
    }
    if lhs.chars().count() == 1 && rhs.chars().count() == 1 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http/") || lower.starts_with("tls/") || lower.starts_with("tcp/") {
        return false;
    }
    !matches!(
        lower.as_str(),
        "input/output"
            | "read/write"
            | "client/server"
            | "local/remote"
            | "source/destination"
            | "request/response"
            | "send/receive"
            | "open/close"
            | "start/stop"
            | "enable/disable"
            | "active/passive"
            | "public/private"
            | "user/system"
            | "uid/gid"
            | "owner/group"
            | "parent/child"
            | "encode/decode"
            | "lock/unlock"
            | "and/or"
            | "yes/no"
            | "true/false"
            | "on/off"
    )
}

fn is_unquoted_filename_with_ext(trimmed: &str) -> bool {
    if trimmed.contains('@') {
        return false;
    }
    let Some((stem, ext)) = trimmed.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty()
        || stem.ends_with('.')
        || !(1..=8).contains(&ext.len())
        || !ext.chars().all(|c| c.is_ascii_alphanumeric())
        || !ext.chars().any(|c| c.is_ascii_alphabetic())
    {
        return false;
    }
    // Keep package and release tokens such as `0.5.1-1.fc42` or `6.12.4.arch1`.
    if starts_with_digit_dot_digit(trimmed)
        && (trimmed.contains('-') || ext.chars().any(|c| c.is_ascii_digit()))
    {
        return false;
    }
    true
}

fn starts_with_digit_dot_digit(text: &str) -> bool {
    let Some((first, rest)) = text.split_once('.') else {
        return false;
    };
    !first.is_empty()
        && first.chars().all(|c| c.is_ascii_digit())
        && rest.starts_with(|c: char| c.is_ascii_digit())
}

/// One whitespace-delimited word. Trailing punctuation is kept outside the
/// replacement so a sentence still reads.
fn redact_word_with_path_state(word: &str) -> (String, bool) {
    let trimmed = word.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '>']);
    let tail = &word[trimmed.len()..];
    let (lead, core) = match trimmed.find(|c: char| !matches!(c, '(' | '[' | '{' | '<')) {
        Some(index) => (&trimmed[..index], &trimmed[index..]),
        None => ("", trimmed),
    };
    // A `key=value` pair: the key is vocabulary, the value may not be.
    if let Some((key, value)) = core.split_once('=')
        && !key.is_empty()
        && key.chars().all(is_key_char)
    {
        if is_sensitive_key(key) && !value.is_empty() {
            return (format!("{lead}{key}=<secret>{tail}"), false);
        }
        let (redacted_val, val_open_path) = redact_word_with_path_state(value);
        return (
            format!("{lead}{key}={redacted_val}{tail}"),
            val_open_path && tail.is_empty(),
        );
    }
    let mut is_path = false;
    let replacement = if let Some((scheme, after)) = core.split_once("://")
        && is_recognized_url_scheme(scheme)
    {
        // A tenant hostname can identify the account. Never copy raw
        // authority text, even when there is no slash before a query.
        let authority = after.split(['/', '?', '#']).next().unwrap_or_default();
        Some(if authority.eq_ignore_ascii_case("graph.microsoft.com") {
            "<url:graph.microsoft.com>".to_owned()
        } else {
            "<url>".to_owned()
        })
    } else if (core.starts_with('/') && core.len() > 1) || core.starts_with("~/") {
        is_path = true;
        Some("<path>".to_owned())
    } else if is_mail_address(core) {
        Some("<email>".to_owned())
    } else if is_guid(core) {
        Some(token("id", core))
    } else if core.len() == 64 && core.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(token("sha256", core))
    } else if is_item_id(core) {
        Some(token("item", core))
    } else if looks_like_a_secret(core) {
        Some("<secret>".to_owned())
    } else if is_private_cloud_hostname(core) {
        Some("<host>".to_owned())
    } else {
        None
    };
    match replacement {
        Some(text) => {
            // Collapse `<<email>>` when the source already wrapped an identity in `<...>`.
            let (eff_lead, eff_tail) =
                if lead.ends_with('<') && tail.starts_with('>') && text.starts_with('<') {
                    (&lead[..lead.len() - 1], &tail[1..])
                } else {
                    (lead, tail)
                };
            (
                format!("{eff_lead}{text}{eff_tail}"),
                is_path && lead.is_empty() && tail.is_empty(),
            )
        }
        None => (word.to_owned(), false),
    }
}

/// A bearer token or anything else shaped like one.
///
/// The bundle exists to be sent to someone else, so the redaction is the last
/// thing standing between a journal line and a stranger. It was not catching
/// tokens at all: a JWT went through `redact_text` unchanged, which was found
/// by asking rather than by reading, after a real access and refresh token were
/// printed to a terminal by a command that helpfully includes secrets.
///
/// Two shapes. A JWT is three base64url runs separated by dots and begins
/// `eyJ`, which is `{"` encoded -- that is unmistakable and cheap to spot. And
/// a long unbroken base64url run with no structure is a refresh token, a client
/// secret or a session id; nothing a person needs to read in a diagnostics
/// bundle looks like that. Item ids are caught earlier and by name, so they
/// keep their stable pseudonym rather than becoming `<secret>`.
fn looks_like_a_secret(word: &str) -> bool {
    let base64url = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '=')
    };
    let parts: Vec<&str> = word.split('.').collect();
    if parts.len() == 3 && parts[0].starts_with("eyJ") && parts.iter().all(|p| base64url(p)) {
        return true;
    }
    if word.len() >= 20
        && (word.starts_with("ya29.")
            || word.starts_with("1//")
            || word.starts_with("sl.")
            || ((word.starts_with("M.C") || word.starts_with("M.R")) && word[3..].contains('.')))
    {
        return true;
    }
    if is_nextcloud_app_password(word) {
        return true;
    }
    // Long enough that no ordinary word, path fragment or version reaches it,
    // and mixed enough that a run of hex or a hostname does not.
    word.len() >= 40
        && base64url(word)
        && word.chars().any(|c| c.is_ascii_uppercase())
        && word.chars().any(|c| c.is_ascii_lowercase())
        && word.chars().any(|c| c.is_ascii_digit())
}

fn is_nextcloud_app_password(word: &str) -> bool {
    if word.len() != 29 {
        return false;
    }
    let parts: Vec<&str> = word.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .all(|part| part.len() == 5 && part.chars().all(|c| c.is_ascii_alphanumeric()))
        && word.chars().any(|c| c.is_ascii_uppercase())
        && word.chars().any(|c| c.is_ascii_lowercase())
        && word.chars().any(|c| c.is_ascii_digit())
}

fn is_mail_address(word: &str) -> bool {
    let Some((local, domain)) = word.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

fn is_guid(word: &str) -> bool {
    let parts: Vec<&str> = word.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The opaque identifiers a provider hands out: item ids, and the id of the
/// drive itself.
///
/// Two shapes, because they do not look alike. An item id is a long run of
/// upper-case letters and digits, sometimes with a `!`. A drive id is a longer
/// base64-ish run, mixed case, with `-` and `_` and a leading `b!` -- so the
/// upper-case test walked straight past it, and the id of the drive a person
/// signed into reached a bundle meant for pasting into a support thread. It
/// arrives through free text, in journal lines like `collection=b!...`; the
/// status document was never affected, because there it is a named key.
///
/// The second shape is deliberately narrow: at least 32 characters, only
/// base64url characters, and all three of upper case, lower case and a digit.
/// No word of any language reaches that, and neither do the state names,
/// module paths and version strings a bundle is read for.
fn is_item_id(word: &str) -> bool {
    is_upper_case_item_id(word) || is_opaque_drive_id(word)
}

fn is_upper_case_item_id(word: &str) -> bool {
    word.len() >= 24
        && word
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '!')
        && word.chars().any(|c| c.is_ascii_digit())
        && word.chars().any(|c| c.is_ascii_uppercase())
}

fn is_opaque_drive_id(word: &str) -> bool {
    // A `b!` prefix is Microsoft's; strip any short prefix ending in `!` so the
    // run itself is what is measured.
    let core = match word.split_once('!') {
        Some((prefix, rest)) if prefix.len() <= 2 => rest,
        _ => word,
    };
    core.len() >= 32
        && core
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && core.chars().any(|c| c.is_ascii_uppercase())
        && core.chars().any(|c| c.is_ascii_lowercase())
        && core.chars().any(|c| c.is_ascii_digit())
}

/// Result of collecting service logs. A missing command and an empty
/// successful query need different troubleshooting steps.
pub enum Journal<'a> {
    Output(&'a [u8]),
    Timeout,
    TooLarge,
    Failed,
    Unavailable,
}

/// Keep the reason for a failed status exchange without printing the
/// response or parser diagnostics, which may contain private values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusFailure {
    Unreachable,
    Timeout,
    InvalidReply,
    Unavailable,
}

impl From<&anyhow::Error> for StatusFailure {
    fn from(error: &anyhow::Error) -> Self {
        use std::io::ErrorKind;
        if error.is::<tokio::time::error::Elapsed>() {
            Self::Timeout
        } else if error.is::<serde_json::Error>() {
            Self::InvalidReply
        } else if error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused))
        {
            Self::Unreachable
        } else {
            Self::Unavailable
        }
    }
}

/// The bundle's text.
/// `hostname` is replaced wherever it appears: the journal names the machine
/// on every line, and a machine's name is often a person's.
pub fn bundle(
    cli_version: &str,
    kernel: &str,
    hostname: &str,
    status: Result<&Value, StatusFailure>,
    journal: Journal<'_>,
    since: &str,
) -> String {
    let mut out = String::new();
    out.push_str("# Cirrove diagnostics\n\n");
    out.push_str(
        "Read this before sharing it. Account names, tenants, folders, file names, \
         addresses and provider ids are replaced by tokens (the same value gives the same \
         token, so things still correlate); what remains is state, counts and timing. \
         The labels you chose for your connections are kept. The replacement works on \
         the shapes of things, not their meaning: a name that looks like an ordinary \
         word is not caught.\n\n",
    );
    out.push_str("## Versions\n\n");
    out.push_str(&format!("cirrove (command line): {cli_version}\n"));
    match status {
        Ok(status) => {
            let version = status.get("version").and_then(Value::as_str).unwrap_or("?");
            let protocol = status
                .get("protocol_version")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            out.push_str(&format!(
                "cirroved: {version} (status protocol {protocol})\n"
            ));
            let expected = crate::STATUS_PROTOCOL_VERSION;
            if protocol != u64::from(expected) {
                out.push_str(&format!(
                    "incompatible status protocol (expected {expected})\n"
                ));
            }
        }
        Err(reason) => {
            let message = match reason {
                StatusFailure::Unreachable => "not reachable",
                StatusFailure::Timeout => "status request timed out",
                StatusFailure::InvalidReply => "invalid reply",
                StatusFailure::Unavailable => "status unavailable",
            };
            out.push_str(&format!("cirroved: {message}\n"));
        }
    }
    out.push_str(&format!("kernel: {kernel}\n\n"));
    out.push_str("## Status\n\n");
    match status {
        Ok(status) => {
            if status["accounts"].as_array().is_some_and(|accounts| {
                accounts.iter().any(|account| {
                    matches!(
                        account["state"].as_str(),
                        Some("newer_metadata_schema" | "newer_journal_schema")
                    )
                })
            }) {
                out.push_str("A local index or upload journal requires a newer service. Keep your local data and install a compatible version of Cirrove before restarting the service.\n\n");
            }
            out.push_str(&serde_json::to_string_pretty(&redact_status(status)).unwrap_or_default());
            out.push('\n');
        }
        Err(_) => out.push_str("not available\n"),
    }
    out.push_str(&format!(
        "\n## Journal of cirroved.service, last {since}\n\n"
    ));
    match journal {
        Journal::Timeout => {
            out.push_str("(journalctl timed out after 5 seconds, try a shorter --since interval)\n")
        }
        Journal::TooLarge => {
            out.push_str("(journal exceeded 1 MiB, try a shorter --since interval)\n")
        }
        Journal::Unavailable => out.push_str("(journalctl could not be started)\n"),
        Journal::Failed => {
            out.push_str("(journalctl could not read the journal for this time range)\n")
        }
        Journal::Output(bytes) if bytes.trim_ascii().is_empty() => {
            out.push_str("(no journal entries returned)\n")
        }
        Journal::Output(bytes) => {
            for line in String::from_utf8_lossy(bytes).lines() {
                let line = if hostname.is_empty() {
                    redact_text(line)
                } else {
                    redact_text(&line.replace(hostname, "<host>"))
                };
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_urls_hide_private_hosts_and_pathless_queries() {
        for address in [
            "https://private-workspace.example.invalid?collection=ExampleProject",
            "HTTPS://private-workspace.example.invalid#ExampleProject",
            "http://private-workspace.example.invalid/documents",
            "https://graph.microsoft.com.example.invalid/",
            "https://graph.microsoft.com@private-workspace.example.invalid/",
        ] {
            assert_eq!(
                redact_text(&format!("retry endpoint={address}.")),
                "retry endpoint=<url>."
            );
        }
        assert_eq!(
            redact_text("https://graph.microsoft.com?collection=ExampleProject"),
            "<url:graph.microsoft.com>"
        );
    }

    #[test]
    fn free_text_loses_every_shape_that_carries_identity_and_keeps_the_rest() {
        let line = "2026-09-13T09:20:00 cirroved[1]: refresh failed for alex.langer@example.com \
                    at /home/alex/Cloud/work path=/home/alex/x item 01YQR2QYORVS6W3KEVUBD37GQP2RNIPFRA \
                    tenant 00000000-0000-4000-8000-000000000002 via https://graph.microsoft.com/v1.0/me \
                    named \"Quarterly report.docx\" (retry in 30s).";
        let redacted = redact_text(line);
        for gone in [
            "alex",
            "example.com",
            "/home/",
            "Quarterly",
            "01YQR2QY",
            "00000000-0000-4000-8000-000000000002",
            "/v1.0/me",
        ] {
            assert!(
                !redacted.contains(gone),
                "{gone:?} survived in {redacted:?}"
            );
        }
        for kept in [
            "2026-09-13T09:20:00",
            "refresh failed for",
            "<email>",
            "at <path>",
            "path=<path>",
            "<url:graph.microsoft.com>",
            "\"<redacted>\"",
            "(retry in 30s).",
        ] {
            assert!(
                redacted.contains(kept),
                "{kept:?} missing from {redacted:?}"
            );
        }
        assert!(redacted.contains("<item:"), "the item id becomes a token");
        assert!(redacted.contains("<id:"), "the tenant guid becomes a token");
    }

    #[test]
    fn the_same_value_gives_the_same_token_and_a_different_one_does_not() {
        assert_eq!(token("tenant", "a"), token("tenant", "a"));
        assert_ne!(token("tenant", "a"), token("tenant", "b"));
        assert!(token("tenant", "a").starts_with("<tenant:"));
    }

    #[test]
    fn a_status_keeps_its_shape_states_and_labels_and_loses_its_identities() {
        let status = serde_json::json!({
            "version": "0.1.0-dev",
            "protocol_version": 1,
            "accounts": [{
                "label": "work",
                "account": "alex@example.com",
                "tenant": "t-1",
                "drive": "Work documents",
                "mount_path": "/home/alex/Cloud/work",
                "state": "ready",
                "stuck_changes": 2,
                "feeds": [{"collection": "drive-1", "state": "ready",
                           "message": "throttled at /home/alex/Cloud/work/x"}],
                "pins": [{"item": "01ABC", "reserved": 10}]
            }, {
                "label": "personal",
                "account": "alex@example.com",
                "tenant": "t-1",
                "drive": "Personal",
                "mount_path": "/home/alex/Cloud/personal",
                "state": "disabled",
                "stuck_changes": 0,
                "feeds": [],
                "pins": []
            }]
        });
        let redacted = redact_status(&status);
        let text = redacted.to_string();
        for gone in [
            "alex",
            "example.com",
            "Work documents",
            "/home/",
            "drive-1",
            "01ABC",
            "t-1",
        ] {
            assert!(!text.contains(gone), "{gone:?} survived: {text}");
        }
        let accounts = redacted["accounts"].as_array().unwrap();
        assert_eq!(accounts[0]["label"], "work");
        assert_eq!(accounts[0]["state"], "ready");
        assert_eq!(accounts[0]["stuck_changes"], 2);
        assert_eq!(
            accounts[0]["account"], accounts[1]["account"],
            "the same account on both connections still reads as the same"
        );
        assert_ne!(accounts[0]["mount_path"], accounts[1]["mount_path"]);
        assert!(
            accounts[0]["feeds"][0]["message"]
                .as_str()
                .unwrap()
                .contains("throttled at <path>")
        );
        assert_eq!(
            redacted["version"], "0.1.0-dev",
            "versions are not identities"
        );
    }

    #[test]
    fn bundle_masks_pin_paths_job_names_and_nested_receipts() {
        let status = serde_json::json!({"accounts":[{"label":"work",
        "pins":[{"path":"Work plans/Report.docx","resident":8}, {"path":null}],
        "jobs":[{"id":"private-job","name":"Budget.xlsx","files_total":3,
            "export":{"destination":"Saved copy.pdf","sha256":"private-hash"},
            "working_export":{"source":{"file":"private-file","name":"Budget.xlsx"}},
            "native_import":{"operation":"private-operation","remote":{
                "id":"private-item","name":"Notes.pages","parent_id":"private-parent",
                "etag":"private-version","content_version":"private-content"
            }}}]}]});
        let report = bundle(
            "0.5.1",
            "test",
            "",
            Ok(&status),
            Journal::Output(b""),
            "15min",
        );
        for value in [
            "Work plans",
            "Report.docx",
            "Budget.xlsx",
            "Saved copy",
            "Notes.pages",
            "private-",
        ] {
            assert!(!report.contains(value), "unexpected unmasked status field");
        }
        let redacted = redact_status(&status);
        let account = &redacted["accounts"][0];
        assert_eq!(account["label"], "work");
        assert_eq!(account["pins"][0]["resident"], 8);
        assert!(account["pins"][1]["path"].is_null());
        let job = &account["jobs"][0];
        assert_eq!(job["files_total"], 3);
        assert_eq!(job["name"], token("name", "Budget.xlsx"));
        assert_eq!(job["name"], job["working_export"]["source"]["name"]);
    }

    #[test]
    fn newer_local_formats_explain_recovery_without_guessing_from_other_errors() {
        for state in [
            "account_start_failed",
            "newer_metadata_schema",
            "newer_journal_schema",
        ] {
            let status = serde_json::json!({"accounts":[{"state":state,"mount_path":"/PRIVATE"}]});
            let text = bundle(
                "dev",
                "kernel",
                "host",
                Ok(&status),
                Journal::Unavailable,
                "2h",
            );
            assert!(text.contains(state));
            assert!(!text.contains("PRIVATE"));
            assert_eq!(
                text.contains("Keep your local data"),
                state != "account_start_failed"
            );
        }
    }

    #[test]
    fn the_bundle_says_to_read_it_first_and_survives_a_missing_daemon() {
        let text = bundle(
            "0.1.0",
            "6.1",
            "box",
            Err(StatusFailure::Unreachable),
            Journal::Unavailable,
            "2h",
        );
        assert!(text.starts_with("# Cirrove diagnostics"));
        assert!(text.contains("Read this before sharing it."));
        assert!(text.contains("cirroved: not reachable"));
        assert!(text.contains("## Status\n\nnot available"));
        assert!(text.contains("(journalctl could not be started)"));
    }

    #[test]
    fn a_drive_id_in_a_journal_line_does_not_reach_the_bundle() {
        // The exact shape the engine logs when a collection stops updating.
        // A drive id is not an item id: it is mixed case with `-` and `_`, so
        // the upper-case-and-digits test that catches item ids walks past it,
        // and the id of the drive a person signed into went into a bundle
        // meant for pasting into a support thread.
        let drive = "b!xyhYD-ysPUSe1frzb1g0BEulqeqG8e9FlOQCLouOohVALpTibMRRQ53REotC5rqV";
        let journal = format!(
            "2026-09-13T13:44:44 host cirroved[1029]: WARN cirrove_service::engine: \
             a collection stopped updating collection={drive} state=sign_in_required\n"
        );
        let text = bundle(
            "0.1.0",
            "6.1",
            "host",
            Err(StatusFailure::Unavailable),
            Journal::Output(journal.as_bytes()),
            "2h",
        );
        assert!(
            !text.contains(drive),
            "the drive id survived into the bundle:\n{text}"
        );
        // What the line is about must still read.
        assert!(text.contains("a collection stopped updating"));
        assert!(text.contains("state=sign_in_required"));
        assert!(text.contains("collection=<item:"));
    }

    /// The bundle is made to be sent to someone else, so this is the last
    /// thing between a journal line and a stranger -- and it was not catching
    /// tokens at all. Found by asking rather than by reading.
    #[test]
    fn a_token_does_not_survive_redaction() {
        let jwt = "eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.eyJhdWQiOiJodHRwczovL2dyYXBoLm1pY3Jvc29mdC5jb20ifQ.SGVsbG9fdGhlcmVfZnJpZW5k";
        let out = super::redact_text(&format!("token was {jwt} in a log line"));
        assert!(!out.contains(jwt), "a JWT must not reach a bundle: {out}");
        assert!(
            out.contains("<secret>"),
            "and it must be visibly removed: {out}"
        );

        // A refresh token has no structure at all: one long opaque run.
        let refresh = "1AYEAhiBgzo1x8U2blpU4Fh7cBOhsw6zlzBMlK3brKwFMu0AAFOBAAbQABAwEAAAADAOzf";
        let out = super::redact_text(&format!("refresh_token={refresh}"));
        assert!(
            !out.contains(refresh),
            "an opaque secret must not reach a bundle: {out}"
        );

        // And the redaction must not eat the things a bundle is for.
        let kept = super::redact_text(
            "cirroved 0.1.0-dev state=ready feeds=2 stuck_changes=0 ENOSPC writable-preview",
        );
        for word in [
            "0.1.0-dev",
            "state=ready",
            "feeds=2",
            "ENOSPC",
            "writable-preview",
        ] {
            assert!(kept.contains(word), "{word} should survive: {kept}");
        }
    }

    #[test]
    fn ordinary_words_and_the_things_a_bundle_is_for_are_not_redacted() {
        // The shape test must not eat the vocabulary a reader needs.
        for keep in [
            "sign_in_required",
            "VerifyRequired",
            "cirrove_service::engine",
            "writable-preview",
            "0.1.0-dev",
            "quickXorHash",
            "unsupported database schema version",
            "stuck_changes=0",
            "internationalization",
        ] {
            assert_eq!(
                redact_text(keep),
                keep,
                "{keep:?} is vocabulary a bundle needs and must survive"
            );
        }
    }

    #[test]
    fn the_machines_name_is_not_in_the_journal_lines() {
        let journal = "2026-09-13T11:16:29+02:00 alexbox systemd[1]: Stopping Cirrove cloud filesystem service...\n";
        let text = bundle(
            "0.1.0",
            "6.1",
            "alexbox",
            Err(StatusFailure::Unavailable),
            Journal::Output(journal.as_bytes()),
            "2h",
        );
        assert!(!text.contains("alexbox"));
        assert!(text.contains("<host> systemd[1]: Stopping Cirrove"));
    }

    #[test]
    fn single_quoted_paths_spaced_paths_and_bracketed_emails_are_redacted() {
        let single_quoted = super::redact_text(
            "cannot open '/home/alice/My Documents/TaxMarker 2026.pdf': permission denied",
        );
        for leak in ["alice", "Documents", "TaxMarker", "2026.pdf"] {
            assert!(
                !single_quoted.contains(leak),
                "single-quoted path leaked {leak:?}: {single_quoted}"
            );
        }
        assert!(single_quoted.contains("permission denied"));

        let unquoted_spaced = super::redact_text(
            "failed at /home/alice/My Documents/TaxMarker 2026.pdf during export",
        );
        for leak in ["alice", "Documents", "TaxMarker", "2026.pdf"] {
            assert!(
                !unquoted_spaced.contains(leak),
                "unquoted spaced path leaked {leak:?}: {unquoted_spaced}"
            );
        }
        assert!(unquoted_spaced.contains("during export"));

        let bracketed_mail =
            super::redact_text("signed in as <alice@example.invalid> for Cirrove's folder");
        assert!(
            !bracketed_mail.contains("alice") && !bracketed_mail.contains("example.invalid"),
            "angle-bracketed email leaked: {bracketed_mail}"
        );
        assert!(
            bracketed_mail.contains("Cirrove's folder"),
            "contractions/possessives must survive redaction: {bracketed_mail}"
        );
    }

    #[test]
    fn key_quoted_apostrophe_and_multiword_paths_redact_without_eating_diagnostics() {
        for sample in [
            "failed path=\"/home/alice/My Documents/TaxMarker 2026.pdf\" state=failed",
            "failed path='/home/alice/My Documents/TaxMarker 2026.pdf' state=failed",
            "failed ('/home/alice/My Documents/TaxMarker.pdf') now",
            "open '/home/alice/Bob's Files/TaxMarker 2026.pdf' failed",
            "state 'ready' at '/home/alice/Bob's Files/TaxMarker 2026.pdf' failed",
            "open ‘/home/alice/My Documents/TaxMarker.pdf’ failed",
            "open </home/alice/My Documents/TaxMarker.pdf> failed",
            "open /home/alice/My TaxMarker Documents/LegalMarker.pdf failed",
            "open /home/alice/Letter to LawyerMarker.docx failed",
            "open /home/alice/Offer - ClientMarker.docx failed",
            "open /home/alice/A B/C D/TaxMarker 2026 final.pdf failed",
        ] {
            let redacted = super::redact_text(sample);
            for leak in [
                "alice",
                "Bob",
                "Documents",
                "TaxMarker",
                "LegalMarker",
                "LawyerMarker",
                "ClientMarker",
                "final.pdf",
            ] {
                assert!(
                    !redacted.contains(leak),
                    "{leak:?} survived in {redacted:?} (from {sample:?})"
                );
            }
        }

        assert!(
            super::redact_text("state 'ready' at '/home/alice/Bob's Files/TaxMarker.pdf'")
                .contains("'ready'")
        );
        assert_eq!(
            super::redact_text("read /home/alice/Cloud I/O error"),
            "read <path> I/O error"
        );
        assert_eq!(
            super::redact_text("binary /usr/bin/cirroved 0.5.1-1.fc42 started"),
            "binary <path> 0.5.1-1.fc42 started"
        );
        assert_eq!(
            super::redact_text("socket /run/user/1000/s client/server mismatch state=failed"),
            "socket <path> client/server mismatch state=failed"
        );
    }

    #[test]
    fn provider_tokens_bearer_headers_cookies_and_non_http_urls_are_redacted() {
        for (input, secret) in [
            (
                "Authorization: Bearer ya29.a0AfB_byC1234567890abcdefghijklmnopqrstuvwxyzABCDEF",
                "ya29.",
            ),
            (
                "refresh=1//0gABCDefghIJKLmnop-QRSTuvwxyz0123456789abcdefgh",
                "1//0g",
            ),
            (
                "dropbox sl.u.AFabc123DEFghi456JKLmno789PQRstu012VWXyz345abcDEF",
                "sl.u.",
            ),
            (
                "ms M.C5_BAY.0.U.-Ab1Cd2Ef3Gh4Ij5Kl6Mn7Op8Qr9St0Uv!xyz*abc$",
                "M.C5_",
            ),
            ("nc app password xK3dP-9sLmQ-Wz7Rt-aB2cD-eF4gH", "xK3dP"),
            ("wss://notify.example.net/socket?token=SECRET", "SECRET"),
            (
                "hex token 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "0123456789abcdef0123456789abcdef",
            ),
            ("host mycompany.sharepoint.com refused", "mycompany"),
            ("cookie X-APPLE-WEBAUTH-TOKEN=\"v=2:t=AbC==\"", "AbC"),
        ] {
            let out = super::redact_text(input);
            assert!(
                !out.contains(secret),
                "{secret:?} survived in {out:?} (from {input:?})"
            );
        }
    }

    #[test]
    fn diagnostic_clauses_systemd_units_and_sqlite_filenames_survive_after_unquoted_paths() {
        for unit in [
            "cirroved.service",
            "cirroved.socket",
            "cirrove-update.timer",
            "graphical-session.target",
            "app.slice",
            "session-2.scope",
        ] {
            assert_eq!(
                super::redact_text(&format!("mount /home/alice/Cloud failed for {unit}")),
                format!("mount <path> failed for {unit}")
            );
        }

        assert_eq!(
            super::redact_text("/home/alice/state while opening metadata.db: locked"),
            "<path> while opening metadata.db: locked"
        );
        assert_eq!(
            super::redact_text("/home/alice/state error opening blocks.db: permission denied"),
            "<path> error opening blocks.db: permission denied"
        );
        assert_eq!(
            super::redact_text("/home/alice/state failed for uploads.db"),
            "<path> failed for uploads.db"
        );
        assert_eq!(
            super::redact_text(
                "open /home/alice/My Documents/TaxMarker 2026.pdf failed for cirroved.service"
            ),
            "open <path> failed for cirroved.service"
        );
        assert_eq!(
            super::redact_text(
                "open /home/alice/My Documents/TaxMarker 2026.pdf while opening metadata.db: locked"
            ),
            "open <path> while opening metadata.db: locked"
        );
        assert_eq!(
            super::redact_text("rename /home/alice/A to /home/alice/B.txt"),
            "rename <path> to <path>"
        );
        assert_eq!(
            super::redact_text("rename ~/Cloud/Draft 1.txt to ~/Cloud/Final 2.txt"),
            "rename <path> to <path>"
        );

        // Privacy guarantees must remain intact for multi-word user paths and non-internal files.
        assert_eq!(
            super::redact_text("open /home/alice/Letter to LawyerMarker.docx failed"),
            "open <path> failed"
        );
        assert_eq!(
            super::redact_text("open /home/alice/My Units/cirroved.service failed"),
            "open <path> failed"
        );
        assert_eq!(
            super::redact_text("open /home/alice/My State/metadata.db failed"),
            "open <path> failed"
        );
        assert_eq!(
            super::redact_text("open /home/alice/Notes while opening TaxMarker.pdf"),
            "open <path>"
        );
        assert_eq!(
            super::redact_text("open /home/alice/Notes while opening SecretMarker metadata.db"),
            "open <path>"
        );
    }
}
