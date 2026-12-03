//! A workspace's **Export** on its own page, the Personal side (ADR-0084
//! d15; #465): `GET /web/workspace?workspace=&kind=export` draws the form,
//! the age recipients one per line; `POST /web/workspace` with
//! `action=export` draws the confirmation, and with `confirm=yes` sends
//! `POST /v2/workspaces/{w}/exports {mode: history, recipients}` once, as
//! the key the page acts with there, and answers the age file the API
//! answered as an attachment. Every step works without script.
//!
//! The export takes no idempotency key on the API (each export is a new
//! bundle and journals its own `workspace.exported`), so the page holds a
//! second send of the same form while the first is in flight and says so
//! on the confirmation.

use axum::response::{IntoResponse, Response};
use http::{HeaderValue, StatusCode, header};
use oml_page::web::{USER_WORKSPACES_PATH, attr, form, hidden, shell, text};
use oml_sdk::encode;

use crate::pages::Fields;
use crate::session::{PageCalls, Session, call};
use crate::workspace::{Kind, WORKSPACE_PATH, crumbs, kinds_nav, place};
use crate::{Web, acts, outcome};

/// The most recipients one export names, a bound the page states.
pub(crate) const RECIPIENTS_MAX: usize = 16;

/// The act this module adds to the workspace page's `POST`.
pub(crate) const EXPORT_ACTION: &str = "export";

/// The fields `action=export` takes.
pub(crate) fn defined(name: &str) -> bool {
    matches!(name, "workspace" | "recipients" | "confirm")
}

/// The recipients as sent: one per line, blank lines dropped; none, more
/// than [`RECIPIENTS_MAX`], or one that is not an age public key is
/// refused by name before any call.
fn recipients(sent: &str) -> Result<Vec<String>, String> {
    let lines: Vec<String> = sent
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    if lines.is_empty() {
        return Err("recipients names at least one age public key, one per line".to_owned());
    }
    if lines.len() > RECIPIENTS_MAX {
        return Err(format!(
            "recipients names at most {RECIPIENTS_MAX} age public keys"
        ));
    }
    if let Some(bad) = lines
        .iter()
        .find(|l| !l.starts_with("age1") || !l.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err(format!(
            "recipients line {:?} is not an age public key (age1…)",
            bad.chars().take(16).collect::<String>()
        ));
    }
    Ok(lines)
}

/// What an export carries and what it costs, said on the form and again on
/// the confirmation.
const WHAT: &str = "The bundle holds this workspace's subtree as the acting key reads it: approved versions, and the versions the person's own keys wrote in any state, with their signed events. It is encrypted to each recipient, and only a holder of a matching age identity reads it. Each export is journalled as workspace.exported and counted on the exports meter.";

/// `GET /web/workspace?workspace=&kind=export`: the form.
pub(crate) async fn page(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    fields: &Fields,
    next: &str,
) -> Response {
    let place = match place(web, session, calls, fields.get("workspace"), next).await {
        Ok(place) => place,
        Err(refusal) => return *refusal,
    };
    let mut body = crumbs(&place, Kind::Skill, None, false);
    body.push_str(&format!(
        r#"<h1 class="mono">{}</h1>"#,
        text(&place.reference)
    ));
    body.push_str(&kinds_nav(
        &place.reference,
        None,
        place.view.approved_by_kind.as_ref(),
        None,
        false,
    ));
    body.push_str(&format!(
        r#"<h2>Export</h2><p class="desc">{WHAT}</p><form class="oml-form" method="post" action="{WORKSPACE_PATH}"><input type="hidden" name="action" value="{EXPORT_ACTION}"><input type="hidden" name="csrf_token" value="{}">{}<label class="wide">Recipients: age public keys, one per line, at most {RECIPIENTS_MAX}<textarea name="recipients" required></textarea></label><button type="submit" class="primary">Review export</button></form>"#,
        attr(&session.csrf()),
        hidden("workspace", &place.view.id),
    ));
    outcome::html(
        StatusCode::OK,
        shell(
            &place.reference,
            &session.personal(),
            USER_WORKSPACES_PATH,
            None,
            &body,
        ),
    )
}

/// `POST /web/workspace` with `action=export`: the confirmation, then with
/// `confirm=yes` the export as an attachment.
pub(crate) async fn act(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    fields: &Fields,
) -> Response {
    let Some(workspace) = fields.given("workspace") else {
        return acts::invalid("workspace is required", calls);
    };
    let back = format!(
        "{WORKSPACE_PATH}?workspace={}&kind=export",
        encode(workspace)
    );
    let recipients = match recipients(fields.get("recipients").unwrap_or_default()) {
        Ok(recipients) => recipients,
        Err(message) => return acts::invalid(&message, calls),
    };
    let place = match place(web, session, calls, Some(workspace), &back).await {
        Ok(place) => place,
        Err(refusal) => return *refusal,
    };
    let acting = session.credential(place.capacity);
    let key_name = session.whoami.user.as_ref().map_or_else(
        || "the person's key".to_owned(),
        |u| format!("{}-{}", u.name, place.capacity.as_str()),
    );
    if fields.given("confirm") != Some("yes") {
        let listed: String = recipients
            .iter()
            .map(|r| format!("<li><code>{}</code></li>", text(r)))
            .collect();
        let body = format!(
            r#"<h1>Export {}?</h1><p class="desc">{WHAT}</p><p class="desc">Read as <code>{}</code>. Encrypted to:</p><ul>{listed}</ul><p class="oml-consequence">The file downloads once; sending the form again exports again, a new bundle.</p>{}<p><a href="{}">Change the recipients</a></p>"#,
            text(&place.reference),
            text(&key_name),
            form(
                WORKSPACE_PATH,
                EXPORT_ACTION,
                &session.csrf(),
                &format!(
                    "{}{}{}",
                    hidden("workspace", &place.view.id),
                    hidden("recipients", &recipients.join("\n")),
                    hidden("confirm", "yes"),
                ),
                "Export",
                true
            ),
            attr(&back),
        );
        return outcome::html(
            StatusCode::OK,
            shell(
                "Confirm",
                &session.personal(),
                USER_WORKSPACES_PATH,
                None,
                &body,
            ),
        );
    }
    // One export at a time per form: a double click waits for the first.
    let _in_flight = acts::hold(&session.act_key(&format!("export:{}", place.view.id))).await;
    let ids = calls.next_ids();
    match web
        .api
        .export_workspace(&call(&acting, &ids), &place.view.id, &recipients)
        .await
    {
        Ok(download) => {
            let mut response = (StatusCode::OK, download.bytes).into_response();
            let h = response.headers_mut();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            let name = format!(
                "attachment; filename=\"{}.oml-bundle\"",
                place
                    .view
                    .name
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    .collect::<String>()
            );
            h.insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&name).unwrap_or_else(|_| {
                    HeaderValue::from_static("attachment; filename=\"workspace.oml-bundle\"")
                }),
            );
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(e) => outcome::page(&e, calls, &back),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipients_are_age_public_keys_one_per_line_and_at_least_one() {
        let key = "age1c7uc8xfckg2ntq76m2tsazw6xqsm9awvg8v4f4g57xqgcvs3e5pq9963un";
        assert_eq!(
            recipients(&format!("\n {key} \n\n")).unwrap(),
            [key.to_owned()]
        );
        assert!(recipients("  \n").unwrap_err().contains("at least one"));
        assert!(
            recipients("ssh-ed25519 AAAA")
                .unwrap_err()
                .contains("not an age public key")
        );
        let many = vec![key; RECIPIENTS_MAX + 1].join("\n");
        assert!(recipients(&many).unwrap_err().contains("at most 16"));
    }
}
