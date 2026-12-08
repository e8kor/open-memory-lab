//! The admin page's overview and its users page (ADR-0045 d10, d13;
//! ADR-0068 d5, d6, d8), moved from the lead's `GET /web/admin` and
//! `/web/admin/users` (ADR-0070 d7 (b)):
//!
//! - `/web/admin/people`: the allowlist (`listWebEmails`), adding or
//!   changing an entry and its admin flag (`allowWebEmail`), removing one
//!   (`removeWebEmail`), both refusing to leave the organisation without an
//!   admin entry (`keep_an_admin`), and a person's review or curation
//!   capacity on a workspace (`grantWebCapacities`);
//! - `/web/admin/users`: each person's quotas (`listWebUsers`,
//!   `setWebUserQuota`), disabling a person (`disableWebUser`) and closing
//!   a deletion request (`closeWebDeletion`).
//!
//! Every act runs as the session's admin key under the form's nonce, and
//! the API replays a resubmission. The destructive acts, removing an
//! address, disabling a person and closing a deletion request, are
//! confirmed first: the first post records nothing and answers the
//! confirmation, and only its form, carrying `confirm=yes`, acts.

use std::fmt::Write as _;
use std::sync::Arc;

use axum::Extension;
use axum::extract::rejection::FormRejection;
use axum::extract::{Form, State};
use axum::response::Response;
use http::{StatusCode, Uri};
use oml_page::web::{form, hidden, input, select, shell, short, state_tag};
use oml_sdk::WebEmail;

use crate::pages::{Fields, WalkEnd, refused, walk};
use crate::session::{PageCalls, Session, call};
use crate::{Capacity, Web, acts, keys, outcome, usage};

/// The admin overview: the allowlist and the capacities.
pub const PEOPLE_PATH: &str = "/web/admin/people";
/// The users page: quotas, disabling, deletion requests.
pub const USERS_PATH: &str = "/web/admin/users";

/// The overview's acts (ADR-0045 d10, d13).
pub const PEOPLE_ACTIONS: &[&str] = &[
    "allow_email",
    "remove_email",
    "set_admin",
    "grant_review",
    "grant_curation",
    "grant_read",
];

/// The users page's acts (ADR-0068 d5, d6, d8).
pub const USERS_ACTIONS: &[&str] = &[
    "set_quota",
    "disable_user",
    "close_deletion",
    "relink_keys",
    "enable_user",
];

/// The quotas `POST /v2/web/users/{user}/quota` takes (ADR-0068 d5). The
/// route takes no `text_bytes` or `writes_per_month`, which the account's
/// profile and its overrides set (ADR-0071 d5), so the form offers neither.
const QUOTAS: [&str; 4] = ["memories", "keys", "connections", "requests_per_minute"];

/// The allowlist's page size, and how many pages the overview reads.
const EMAIL_PAGE: u32 = 200;
const EMAIL_PAGES_MAX: usize = 50;

/// Any session but an admin entry's answers `access.not_found` (ADR-0045
/// d10).
fn admin_only(session: &Session, calls: &PageCalls) -> Option<Response> {
    (!session.admin).then(|| {
        refused(
            StatusCode::NOT_FOUND,
            "access.not_found",
            "no such page here",
            calls,
        )
    })
}

fn page(session: &Session, title: &str, active: &str, note: Option<&str>, body: &str) -> Response {
    outcome::html(
        StatusCode::OK,
        shell(title, &session.administration(), active, note, body),
    )
}

/// The whole allowlist, or a refusal, so the list is never shown cut
/// short: `limit.list_too_long` past the pages the overview reads, and at
/// a cursor the API repeats, the API's fault, `unavailable` with 502, as
/// the key list answers (#293).
async fn entries(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
) -> Result<Vec<WebEmail>, acts::Refusal> {
    let credential = &session.credential(Capacity::Admin);
    walk(EMAIL_PAGES_MAX, |cursor| async move {
        let ids = calls.next_ids();
        let page = web
            .api
            .list_web_emails(&call(credential, &ids), EMAIL_PAGE, cursor.as_deref())
            .await?;
        Ok((page.items, page.next_cursor))
    })
    .await
    .map_err(|end| {
        Box::new(match end {
            WalkEnd::Failed(e) => outcome::page(&e, calls, PEOPLE_PATH),
            WalkEnd::Repeated => refused(
                StatusCode::BAD_GATEWAY,
                "unavailable",
                "the server repeated a cursor of the allowlist, so the list cannot be read whole; try again",
                calls,
            ),
            WalkEnd::TooLong => refused(
                StatusCode::UNPROCESSABLE_ENTITY,
                "limit.list_too_long",
                "the allowlist is longer than this page reads; use the API or the command line",
                calls,
            ),
        })
    })
}

fn people_notice(fields: &Fields) -> Option<&'static str> {
    match fields.get("done")? {
        "added" => Some("Added."),
        "added_pending" => Some(
            "Added, pending: the person signs in already, so the address signs in to nothing until they accept it on their own Keys page.",
        ),
        "changed" => Some("Changed."),
        "removed" => Some("Removed: its sessions ended; its agent keys keep working."),
        "granted" => Some("Granted."),
        _ => None,
    }
}

/// `GET /web/admin/people`: the allowlist and the capacity forms.
pub async fn people_page(
    State(web): State<Web>,
    Extension(session): Extension<Session>,
    Extension(calls): Extension<Arc<PageCalls>>,
    uri: Uri,
) -> Response {
    if let Some(refusal) = admin_only(&session, &calls) {
        return refusal;
    }
    let fields = match Fields::of(&uri) {
        Ok(fields) => fields,
        Err(message) => return acts::invalid(&message, &calls),
    };
    let listed = match entries(&web, &session, &calls).await {
        Ok(listed) => listed,
        Err(response) => return *response,
    };
    let csrf = session.csrf();
    let mut body = String::from(
        r#"<h1>People</h1><p class="desc">Removing an address ends its sessions; its agent keys keep working.</p><table><tr><th>Email</th><th>User</th><th>Admin</th><th></th></tr>"#,
    );
    for e in &listed {
        let flip = if e.admin { "no" } else { "yes" };
        let _ = write!(
            body,
            r#"<tr><td class="mono">{}</td><td class="mono">{}</td><td>{}</td><td>{}{}</td></tr>"#,
            short(&e.email),
            short(&e.user),
            match (e.admin, e.pending) {
                (true, true) => format!("{}{}", state_tag("admin"), state_tag("pending")),
                (true, false) => state_tag("admin"),
                (false, true) => state_tag("pending"),
                (false, false) => String::new(),
            },
            form(
                PEOPLE_PATH,
                "set_admin",
                &csrf,
                &format!(
                    "{}{}{}{}",
                    hidden("email", &e.email),
                    hidden("admin", flip),
                    // An admin flag set outside sole_admin, or taken off
                    // another admin person, carries a reason (ADR-0097 d8,
                    // d26).
                    input("reason", "reason", "", false),
                    acts::nonce_field()
                ),
                if e.admin {
                    "Remove admin"
                } else {
                    "Make admin"
                },
                false
            ),
            form(
                PEOPLE_PATH,
                "remove_email",
                &csrf,
                &hidden("email", &e.email),
                "Remove",
                false
            )
        );
    }
    body.push_str("</table><h2>Address</h2>");
    body.push_str(&form(
        PEOPLE_PATH,
        "allow_email",
        &csrf,
        &format!(
            "{}{}{}{}{}",
            input("email", "email", "", true),
            input("user", "user", "", true),
            select("admin", "admin", &[("no", "no"), ("yes", "yes")]),
            // A new admin person outside sole_admin carries a reason
            // (ADR-0097 d5, d26).
            input(
                "reason",
                "reason (a new admin waits on another admin)",
                "",
                false
            ),
            acts::nonce_field()
        ),
        "Add",
        true,
    ));
    body.push_str("<h2>Review and curation</h2><details class=\"help\"><summary>?</summary>Each person reviews their own workspace from their first sign-in. Grant review elsewhere, grant read so a person's Memories and Catalog list a shared workspace, or make someone a curator of the shared area. A curator designation takes effect at the person's next sign-in.</details>");
    for (action, label, button) in [
        ("grant_review", "workspace", "Grant review"),
        (
            "grant_curation",
            "reads from workspace",
            "Designate curator",
        ),
        ("grant_read", "workspace", "Grant read"),
    ] {
        body.push_str(&form(
            PEOPLE_PATH,
            action,
            &csrf,
            &format!(
                "{}{}{}{}",
                input("user", "user", "", true),
                input("workspace", label, "", true),
                // The reason a grant that waits on another admin requires
                // (ADR-0097 d5, d26); a tenant that has only ever had one
                // admin person takes it empty.
                input("reason", "reason (waits on another admin)", "", false),
                acts::nonce_field()
            ),
            button,
            false,
        ));
    }
    page(&session, "", PEOPLE_PATH, people_notice(&fields), &body)
}

fn yes(fields: &Fields, name: &str) -> bool {
    matches!(fields.given(name), Some("yes" | "true" | "on"))
}

/// The removal confirmation (ADR-0045 d13), which records nothing: when it
/// is the user's last address, their agents' keys with a cut-off beside
/// each, since removing an address cuts off none of them.
async fn removal_confirmation(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    entry: &WebEmail,
    last: bool,
) -> Response {
    let csrf = session.csrf();
    let mut body = format!(
        r#"<h1>Remove {}?</h1><p class="desc">Sessions end now. <code>{}</code>'s agent keys keep working; cut them off below.</p>"#,
        short(&entry.email),
        short(&entry.user)
    );
    if last {
        let credential = session.credential(Capacity::Admin);
        // The whole list or none of it: a key left out here would keep
        // working with no cut-off offered (#308).
        let listed = match keys::keys(web, &credential, calls, Some(&entry.user), PEOPLE_PATH).await
        {
            Ok(listed) => listed,
            Err(response) => return *response,
        };
        let agents: Vec<_> = listed
            .into_iter()
            .filter(|k| k.credential != "session")
            .collect();
        body.push_str(&keys::table(
            &agents,
            keys::Side::Admin,
            &csrf,
            &entry.user,
            None,
        ));
    } else {
        body.push_str("<p>The user keeps another address on the list, so they still sign in.</p>");
    }
    body.push_str(&form(
        PEOPLE_PATH,
        "remove_email",
        &csrf,
        &format!(
            "{}{}{}{}",
            hidden("email", &entry.email),
            hidden("confirm", "yes"),
            // Removing another admin person's entry carries a reason
            // (ADR-0097 d8, d26).
            input("reason", "reason", "", false),
            acts::nonce_field()
        ),
        "Remove the address",
        true,
    ));
    let _ = write!(body, r#"<p><a href="{PEOPLE_PATH}">Keep it</a></p>"#);
    page(session, "Remove an address", PEOPLE_PATH, None, &body)
}

fn people_defined(action: &str, name: &str) -> bool {
    match action {
        "allow_email" => matches!(name, "email" | "user" | "admin" | "reason"),
        "set_admin" => matches!(name, "email" | "admin" | "reason"),
        "remove_email" => matches!(name, "email" | "confirm" | "reason"),
        _ => matches!(name, "user" | "workspace"),
    }
}

/// `POST /web/admin/people`: an act of the overview, as the admin key.
pub async fn people_act(
    State(web): State<Web>,
    Extension(session): Extension<Session>,
    Extension(calls): Extension<Arc<PageCalls>>,
    form: Result<Form<Vec<(String, String)>>, FormRejection>,
) -> Response {
    if let Some(refusal) = admin_only(&session, &calls) {
        return refusal;
    }
    let (fields, action) = match acts::read(form, PEOPLE_ACTIONS, people_defined, &calls) {
        Ok(read) => read,
        Err(refusal) => return *refusal,
    };
    let required: &[&str] = match action {
        "allow_email" => &["email", "user"],
        "set_admin" | "remove_email" => &["email"],
        _ => &["user", "workspace"],
    };
    if let Some(missing) = required.iter().find(|n| fields.given(n).is_none()) {
        return acts::invalid(&format!("{missing} is required"), &calls);
    }
    let credential = session.credential(Capacity::Admin);
    let email = fields.given("email").unwrap_or_default().trim();
    // The entry an act on an existing address names, read before any key is
    // spent; the confirmation records nothing and draws its own nonce.
    let entry = if matches!(action, "set_admin" | "remove_email") {
        let listed = match entries(&web, &session, &calls).await {
            Ok(listed) => listed,
            Err(response) => return *response,
        };
        let found = listed
            .iter()
            .find(|e| e.email.eq_ignore_ascii_case(email))
            .cloned();
        // A confirmed removal goes to the API whether or not the address is
        // still listed: a resubmission replays the recorded removal there.
        let found = match found {
            None if action == "remove_email" && yes(&fields, "confirm") => Some(WebEmail {
                email: email.to_owned(),
                user: String::new(),
                admin: false,
                pending: false,
            }),
            found => found,
        };
        let Some(entry) = found else {
            return refused(
                StatusCode::NOT_FOUND,
                "access.not_found",
                "no such address on the list",
                &calls,
            );
        };
        if action == "remove_email" && !yes(&fields, "confirm") {
            let last = !listed
                .iter()
                .any(|e| e.user == entry.user && !e.email.eq_ignore_ascii_case(email));
            return removal_confirmation(&web, &session, &calls, &entry, last).await;
        }
        Some(entry)
    } else {
        None
    };
    let key = match acts::key(&session, &fields, &calls) {
        Ok(key) => key,
        Err(refusal) => return *refusal,
    };
    let _in_flight = acts::hold(&key).await;
    let ids = calls.next_ids();
    // An act against another admin person, and a new one outside
    // sole_admin, carries the admin's reason (ADR-0097 d8, d26).
    let reason = fields
        .given("reason")
        .map(str::trim)
        .filter(|r| !r.is_empty());
    let call = call(&credential, &ids);
    let done = match action {
        "allow_email" => web
            .api
            .allow_web_email(
                &call,
                &key,
                email,
                fields.given("user").unwrap_or_default().trim(),
                yes(&fields, "admin"),
                reason,
            )
            .await
            // An address for a person who signs in already waits on them
            // (ADR-0045 d2, the operator's decision of 2026-11-19).
            .map(|e| if e.pending { "added_pending" } else { "added" }),
        "set_admin" => {
            let entry = entry.expect("read above");
            web.api
                .allow_web_email(
                    &call,
                    &key,
                    &entry.email,
                    &entry.user,
                    yes(&fields, "admin"),
                    reason,
                )
                .await
                .map(|_| "changed")
        }
        "remove_email" => {
            let entry = entry.expect("read above");
            web.api
                .remove_web_email(&call, &key, &entry.email, reason)
                .await
                .map(|_| "removed")
        }
        _ => {
            let capacity = match action {
                "grant_review" => "review",
                "grant_read" => "read",
                _ => "curate",
            };
            web.api
                .grant_web_capacity(
                    &call,
                    &key,
                    fields.given("user").unwrap_or_default().trim(),
                    capacity,
                    fields.given("workspace").unwrap_or_default().trim(),
                    reason,
                )
                .await
                .map(|_| "granted")
        }
    };
    match done {
        Ok(done) => acts::see_other(&format!("{PEOPLE_PATH}?done={done}"), &[]),
        Err(e) => outcome::page(&e, &calls, PEOPLE_PATH),
    }
}

fn users_notice(fields: &Fields) -> Option<&'static str> {
    match fields.get("done")? {
        "set" => Some("The quota is set."),
        "pending" => Some("The raise waits on another admin person."),
        "disabled" => Some("Disabled: their sessions ended and their keys are cut off."),
        "closed" => Some("Closed: the person is disabled and their keys are cut off."),
        "passed" => Some(
            "Passed: the linked keys pause until the successor rotates them, and the keys the person issued work on under the successor.",
        ),
        "relink_waits" => Some(
            "The keys pass once the named successor accepts in their To do and a second admin person confirms the act.",
        ),
        "enabled" => Some(
            "Enabled: the person signs in again. Keys a re-link passed stay with their successor.",
        ),
        "enabled_back" => Some(
            "Enabled: the person signs in again. The keys pass back once the person accepts in their To do.",
        ),
        "enable_waits" => Some("The enable waits on another admin person."),
        _ => None,
    }
}

/// What the answer's `relink` says, as a `done` word: the keys passed at
/// once, waiting, or none covered (ADR-0097, amendment of 2026-12-05, S9).
fn relink_done(relink: Option<&oml_sdk::Relink>, plain: &str) -> String {
    match relink {
        Some(r) if r.state == "pending_confirmation" => "relink_waits".to_owned(),
        Some(_) => "passed".to_owned(),
        None => plain.to_owned(),
    }
}

/// `GET /web/admin/users`: each person against their quotas, and the
/// pending deletion requests.
pub async fn users_page(
    State(web): State<Web>,
    Extension(session): Extension<Session>,
    Extension(calls): Extension<Arc<PageCalls>>,
    uri: Uri,
) -> Response {
    if let Some(refusal) = admin_only(&session, &calls) {
        return refusal;
    }
    let fields = match Fields::of(&uri) {
        Ok(fields) => fields,
        Err(message) => return acts::invalid(&message, &calls),
    };
    let credential = session.credential(Capacity::Admin);
    let ids = calls.next_ids();
    let listed = match web.api.list_web_users(&call(&credential, &ids)).await {
        Ok(listed) => listed,
        Err(e) => return outcome::page(&e, &calls, USERS_PATH),
    };
    let csrf = session.csrf();
    let mut body = String::from(
        r#"<p class="label">Administration</p><h1>Quotas</h1><p class="desc">What each person holds against their quotas. Raising a quota, disabling a person and closing a deletion request are journalled under the admin key.</p><h2>Deletion requests</h2>"#,
    );
    if listed.deletions.is_empty() {
        body.push_str(r#"<p class="dim">None pending.</p>"#);
    } else {
        body.push_str("<table><tr><th>user</th><th>requested</th><th></th></tr>");
        for d in &listed.deletions {
            let _ = write!(
                body,
                r#"<tr><td class="mono">{}</td><td class="mono">{}</td><td>{}</td></tr>"#,
                short(&d.user),
                crate::keys::instant(&d.requested_at),
                form(
                    USERS_PATH,
                    "close_deletion",
                    &csrf,
                    &hidden("user", &d.user),
                    "Disable and close",
                    false
                )
            );
        }
        body.push_str("</table><p class=\"dim\">Closing disables the person and cuts off their keys; their memories stay until they are erased with <code>oml erase</code>.</p>");
    }
    body.push_str("<h2>People</h2><p class=\"dim\">Each count against its limit. A mark shows at 80% of a limit and at the limit, for a person whose quotas are enforced. Writes count this UTC month.</p><table class=\"oml-stack t-quota\"><tr><th>user</th><th>memories</th><th>text stored</th><th>writes</th><th>keys</th><th>connections</th><th>requests/min</th><th></th></tr>");
    for u in &listed.users {
        let flags = match (u.signed_up, u.disabled) {
            (_, true) => r#" <span class="tag dim">disabled</span>"#,
            (true, false) => r#" <span class="tag ok">signed up</span>"#,
            _ => "",
        };
        // A disabled person's keys pass on their own act (S2): the API
        // refuses a person with no covered key by name. The person is
        // enabled by an act of its own, which offers the re-link back
        // (ADR-0097, note of 2026-12-08, E1, E5).
        let disable = if u.disabled {
            format!(
                "{}{}",
                form(
                    USERS_PATH,
                    "relink_keys",
                    &csrf,
                    &hidden("user", &u.user),
                    "Pass linked keys",
                    false,
                ),
                form(
                    USERS_PATH,
                    "enable_user",
                    &csrf,
                    &hidden("user", &u.user),
                    "Enable",
                    false,
                )
            )
        } else {
            form(
                USERS_PATH,
                "disable_user",
                &csrf,
                &hidden("user", &u.user),
                "Disable",
                false,
            )
        };
        let [memories, text_stored, writes, key_count, connections] =
            usage::cells(&u.usage, &u.quotas, u.under_quotas);
        let _ = write!(
            body,
            r#"<tr><td class="mono">{}{flags}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{disable}</td></tr>"#,
            short(&u.user),
            memories,
            text_stored,
            writes,
            key_count,
            connections,
            u.quotas
                .requests_per_minute
                .map_or_else(|| "—".to_owned(), |n| n.to_string()),
        );
    }
    body.push_str("</table>");
    let options: Vec<(&str, &str)> = QUOTAS.iter().map(|q| (*q, *q)).collect();
    body.push_str("<h2>Set a quota</h2><p class=\"dim\">Text stored and writes are not set here: they follow the account's profile, which an admin sets through the API or the command line.</p>");
    body.push_str(&form(
        USERS_PATH,
        "set_quota",
        &csrf,
        &format!(
            "{}{}{}{}{}",
            input("user", "user", "", true),
            select("quota", "quota", &options),
            input("limit", "limit, empty for the default", "", false),
            // The reason a raise, which waits on another admin, requires
            // (ADR-0097 d15, d26); a lowering takes it empty.
            input(
                "reason",
                "reason (a raise waits on another admin)",
                "",
                false
            ),
            acts::nonce_field()
        ),
        "Set",
        true,
    ));
    // The waiting raise's act, linked where the second admin person
    // confirms it.
    let body = match fields
        .get("act")
        .filter(|_| fields.get("done") == Some("pending"))
        .filter(|a| crate::todo::is_id(a))
    {
        Some(act) => format!(
            r#"<p class="desc">The raise waits on another admin person: <a href="{}?act={act}">open the act</a>.</p>{body}"#,
            crate::admin_acts::ACTS_PATH
        ),
        None => body,
    };
    page(&session, "Quotas", USERS_PATH, users_notice(&fields), &body)
}

/// The confirmation of disabling a person, closing their request or
/// passing their keys, which records nothing. Each names the successor for
/// the person's linked keys, a select of the live persons whose default is
/// the acting admin, and asks the reason (ADR-0097, amendment of
/// 2026-12-05, S3, S9).
fn user_confirmation(session: &Session, action: &str, user: &str, persons: &[&str]) -> Response {
    let (title, consequence, button) = match action {
        "disable_user" => (
            "Disable",
            "Their sessions end and every agent key of theirs is cut off. Their memories stay.",
            "Disable the person",
        ),
        "relink_keys" => (
            "Pass the keys of",
            "The disabled person's keys pass to the successor in one admin act.",
            "Pass the keys",
        ),
        _ => (
            "Close the deletion request of",
            "The person is disabled, their sessions end and every agent key is cut off; their memories stay until the operator erases them.",
            "Disable and close",
        ),
    };
    let mut body = format!(
        r#"<h1>{title} {}?</h1><p class="oml-consequence">{consequence}</p><p class="desc">Linked keys pass to the successor and pause until rotated; keys issued by this person pass to the successor and keep working. A successor other than the acting admin accepts in their own To do, and a second admin person confirms.</p>"#,
        short(user)
    );
    let mut options: Vec<(&str, &str)> = vec![("", "The acting admin")];
    options.extend(persons.iter().filter(|p| **p != user).map(|p| (*p, *p)));
    body.push_str(&form(
        USERS_PATH,
        action,
        &session.csrf(),
        &format!(
            "{}{}{}{}{}",
            hidden("user", user),
            select("successor", "Successor for linked keys", &options),
            input("reason", "Reason", "", action == "relink_keys"),
            hidden("confirm", "yes"),
            acts::nonce_field()
        ),
        button,
        true,
    ));
    let _ = write!(body, r#"<p><a href="{USERS_PATH}">Keep them</a></p>"#);
    page(session, "Confirm", USERS_PATH, None, &body)
}

/// The confirmation of enabling a disabled person, which records nothing:
/// the consequence in words, the reason, and the offer to pass back the
/// keys a re-link passed from the person (ADR-0097, note of 2026-12-08, E1,
/// E5).
fn enable_confirmation(session: &Session, user: &str) -> Response {
    let mut body = format!(
        r#"<h1>Enable {}?</h1><p class="oml-consequence">The person signs in again. Enabling waits on another admin person, except in a tenant that has only had one admin person.</p><p class="desc">Keys a re-link passed to a successor stay with that successor. Passing them back asks the person to accept them in their own To do, and each linked key pauses until the person rotates it. Keys the disable cut off stay cut off.</p>"#,
        short(user)
    );
    body.push_str(&form(
        USERS_PATH,
        "enable_user",
        &session.csrf(),
        &format!(
            r#"{}{}<label class="oml-check"><input type="checkbox" name="relink_back" value="yes"> Pass back the keys a re-link passed from this person</label>{}{}"#,
            hidden("user", user),
            input("reason", "Reason", "", true),
            hidden("confirm", "yes"),
            acts::nonce_field()
        ),
        "Enable the person",
        true,
    ));
    let _ = write!(
        body,
        r#"<p><a href="{USERS_PATH}">Keep them disabled</a></p>"#
    );
    page(session, "Confirm", USERS_PATH, None, &body)
}

/// Whether `user` is a name under the creation grammar, the API's own.
fn is_user(user: &str) -> bool {
    let b = user.as_bytes();
    !b.is_empty()
        && b.len() <= 56
        && b[0].is_ascii_lowercase()
        && b.last()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// `POST /web/admin/users`: a quota, or a confirmed disable or close.
pub async fn users_act(
    State(web): State<Web>,
    Extension(session): Extension<Session>,
    Extension(calls): Extension<Arc<PageCalls>>,
    form: Result<Form<Vec<(String, String)>>, FormRejection>,
) -> Response {
    if let Some(refusal) = admin_only(&session, &calls) {
        return refusal;
    }
    let (fields, action) = match acts::read(
        form,
        USERS_ACTIONS,
        |a, n| match a {
            "set_quota" => matches!(n, "user" | "quota" | "limit" | "reason"),
            "enable_user" => matches!(n, "user" | "confirm" | "reason" | "relink_back"),
            _ => matches!(n, "user" | "confirm" | "successor" | "reason"),
        },
        &calls,
    ) {
        Ok(read) => read,
        Err(refusal) => return *refusal,
    };
    let Some(user) = fields.given("user").map(str::trim).filter(|u| is_user(u)) else {
        return acts::invalid("user names a person", &calls);
    };
    // Disabling and closing are confirmed first, and fail closed: nothing
    // acts without the confirmation's own field. An enable names no
    // successor, so its confirmation lists no person.
    if action == "enable_user" && !yes(&fields, "confirm") {
        return enable_confirmation(&session, user);
    }
    if action != "set_quota" && !yes(&fields, "confirm") {
        // The live persons a successor is chosen from (S9).
        let credential = session.credential(Capacity::Admin);
        let ids = calls.next_ids();
        let listed = match web.api.list_web_users(&call(&credential, &ids)).await {
            Ok(listed) => listed,
            Err(e) => return outcome::page(&e, &calls, USERS_PATH),
        };
        let persons: Vec<&str> = listed
            .users
            .iter()
            .filter(|u| !u.disabled)
            .map(|u| u.user.as_str())
            .collect();
        return user_confirmation(&session, action, user, &persons);
    }
    let successor = fields
        .given("successor")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if successor.is_some_and(|s| !is_user(s)) {
        return acts::invalid("successor names a person", &calls);
    }
    let quota = if action == "set_quota" {
        let Some(quota) = fields.given("quota").filter(|q| QUOTAS.contains(q)) else {
            return acts::invalid(
                "quota is one of memories, keys, connections, requests_per_minute",
                &calls,
            );
        };
        let limit = match fields
            .given("limit")
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            None => None,
            Some(l) => match l.parse::<u64>() {
                Ok(l) => Some(l),
                Err(_) => {
                    return acts::invalid(
                        "a quota's limit is a whole number from 0 to 1000000",
                        &calls,
                    );
                }
            },
        };
        Some((quota, limit))
    } else {
        None
    };
    let key = match acts::key(&session, &fields, &calls) {
        Ok(key) => key,
        Err(refusal) => return *refusal,
    };
    let _in_flight = acts::hold(&key).await;
    let credential = session.credential(Capacity::Admin);
    let ids = calls.next_ids();
    let call = call(&credential, &ids);
    // A raise carries the admin's reason (ADR-0097 d15, d26).
    let reason = fields
        .given("reason")
        .map(str::trim)
        .filter(|r| !r.is_empty());
    let done = match (action, quota) {
        // A raise that waits on a second admin person is said so, with its
        // act, never "set" (ADR-0097 d15, d23; re-review finding
        // client-new-1).
        ("set_quota", Some((quota, limit))) => web
            .api
            .set_web_user_quota(&call, &key, user, quota, limit, reason)
            .await
            .map(|row| match row.admin_act {
                Some(act) if crate::todo::is_id(&act.act_id) => {
                    format!("pending&act={}", act.act_id)
                }
                _ => "set".to_owned(),
            }),
        ("disable_user", _) => web
            .api
            .disable_web_user_relinking(&call, &key, user, successor, reason.unwrap_or_default())
            .await
            .map(|d| relink_done(d.relink.as_ref(), "disabled")),
        ("relink_keys", _) => web
            .api
            .relink_web_user_keys(&call, &key, user, successor, reason.unwrap_or_default())
            .await
            .map(|r| relink_done(Some(&r.relink), "passed")),
        ("enable_user", _) => web
            .api
            .enable_web_user(
                &call,
                &key,
                user,
                reason.unwrap_or_default(),
                yes(&fields, "relink_back"),
            )
            .await
            .map(|e| {
                if e.state == "pending_confirmation" {
                    "enable_waits".to_owned()
                } else if e.relink_back.is_empty() {
                    "enabled".to_owned()
                } else {
                    "enabled_back".to_owned()
                }
            }),
        _ => web
            .api
            .close_web_deletion_relinking(&call, &key, user, successor, reason.unwrap_or_default())
            .await
            .map(|c| relink_done(c.relink.as_ref(), "closed")),
    };
    match done {
        Ok(done) => acts::see_other(&format!("{USERS_PATH}?done={done}"), &[]),
        Err(e) => outcome::page(&e, &calls, USERS_PATH),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_field_is_a_name_under_the_creation_grammar() {
        assert!(is_user("alice") && is_user("a-1"));
        for bad in ["", "Alice", "-a", "a-", "a/b", "a b"] {
            assert!(!is_user(bad), "{bad}");
        }
    }
}
