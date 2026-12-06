//! While the lead's writes are closed (ADR-0002, the note of 2026-12-05,
//! d7k): the `OML-Writes-Closed` header every answer carries, the remedy
//! sentence for each cause and detail, and the banner a console page draws
//! from the header. The lead and `oml-web` both read this one table, so the
//! error's `details.remedy` and the banner cannot say different things.

use crate::escape;

/// The header every answer carries while writes are closed, in the `OML-`
/// casing of `OML-Acting-Key`: `<cause>`, then `; detail=<detail>` where the
/// detail is not null.
pub const HEADER: &str = "OML-Writes-Closed";

/// The banner's heading.
pub const HEADING: &str = "Writes are paused on this server";

/// d7k's table: each cause and detail, and the sentence the operator reads.
const REMEDIES: &[(&str, Option<&str>, &str)] = &[
    (
        "fork_check_failed",
        None,
        "Writes are paused: the stored journal does not match its last signed head. Reading continues. The operator follows the runbook \"Fork check failing\" before any restart.",
    ),
    (
        "fork_check_failed",
        Some("chain_unverified"),
        "Writes are paused: a check of the journal found an event that does not verify. Reading continues. The operator runs `oml audit verify-chain` to find the first event that fails, and restores from a backup taken before it.",
    ),
    (
        "journal_key_changed",
        Some("no_previous_key"),
        "Writes are paused: the journal signing key changed and the previous key is not set. Reading continues. The operator runs `oml admin journal-key rotate` with the old keyring, sets the two settings it prints, and restarts the server.",
    ),
    (
        "journal_key_changed",
        Some("previous_key_mismatch"),
        "Writes are paused: the previous journal key that is set did not sign this journal. Reading continues. The operator sets `journal.previous_public_key` to the key that signed it, or restores that keyring, and restarts the server.",
    ),
    (
        "journal_key_changed",
        Some("cross_sig_invalid"),
        "Writes are paused: the previous journal key's cross-signature is missing or does not name the current key. Reading continues. The operator runs `oml admin journal-key rotate` again for the current keyring, sets both settings it prints, and restarts the server.",
    ),
    (
        "journal_key_changed",
        Some("previous_chain_unverified"),
        "Writes are paused: the journal does not verify under the previous key, so the new key does not sign on it. Reading continues. The operator runs `oml audit verify-chain` to find the first event that fails, and restores from a backup taken before it.",
    ),
];

/// The sentence for `cause` and `detail`; `None` for a pair the table does
/// not hold.
#[must_use]
pub fn remedy(cause: &str, detail: Option<&str>) -> Option<&'static str> {
    REMEDIES
        .iter()
        .find(|(c, d, _)| *c == cause && *d == detail)
        .map(|(_, _, sentence)| *sentence)
}

/// The header's value: the cause, and `; detail=<detail>` where there is one.
#[must_use]
pub fn header_value(cause: &str, detail: Option<&str>) -> String {
    match detail {
        Some(detail) => format!("{cause}; detail={detail}"),
        None => cause.to_owned(),
    }
}

/// The cause and detail a header value names; `None` for a value that is
/// not one [`header_value`] writes.
#[must_use]
pub fn parse_header(value: &str) -> Option<(&str, Option<&str>)> {
    let code = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    let (cause, detail) = match value.split_once(';') {
        Some((cause, rest)) => (cause.trim(), Some(rest.trim().strip_prefix("detail=")?)),
        None => (value.trim(), None),
    };
    (code(cause) && detail.is_none_or(code)).then_some((cause, detail))
}

/// The banner a console page draws above its header bars while writes are
/// closed: rendered with no script, `role="status"`, in the notice style,
/// with the heading, the sentence and the detail code (the cause where the
/// detail is null).
#[must_use]
pub fn banner(cause: &str, detail: Option<&str>) -> String {
    let sentence = remedy(cause, detail)
        .map_or_else(String::new, |s| format!("<p>{}</p>", with_code_spans(s)));
    format!(
        r#"<div class="notice paused" role="status"><h2>{HEADING}</h2>{sentence}<p class="desc">Code <code>{}</code></p></div>"#,
        escape(detail.unwrap_or(cause))
    )
}

/// `text` escaped, each backticked span as `<code>`.
fn with_code_spans(text: &str) -> String {
    let mut out = String::new();
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 {
            out.push_str("<code>");
            out.push_str(&escape(part));
            out.push_str("</code>");
        } else {
            out.push_str(&escape(part));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_value_reads_back_as_the_cause_and_detail_it_names() {
        for (cause, detail, _) in REMEDIES {
            let value = header_value(cause, *detail);
            assert_eq!(parse_header(&value), Some((*cause, *detail)), "{value}");
            assert!(remedy(cause, *detail).is_some());
        }
        assert_eq!(header_value("fork_check_failed", None), "fork_check_failed");
        for bad in ["", "Fork", "a; b", "a; detail=", "a;detail=<x>"] {
            assert_eq!(parse_header(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_banner_draws_the_heading_the_sentence_and_the_code() {
        let drawn = banner("journal_key_changed", Some("no_previous_key"));
        assert!(drawn.starts_with(r#"<div class="notice paused" role="status"><h2>Writes are paused on this server</h2><p>Writes are paused: the journal signing key changed"#));
        assert!(drawn.contains("<code>oml admin journal-key rotate</code>"));
        assert!(drawn.ends_with("Code <code>no_previous_key</code></p></div>"));
        assert!(banner("fork_check_failed", None).contains("Code <code>fork_check_failed</code>"));
        // A pair the table does not hold still draws the heading and code.
        assert!(!banner("other", Some("x<y")).contains("x<y"));
    }
}
