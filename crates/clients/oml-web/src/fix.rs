//! The admin workspace page's **Fix** tab,
//! `/web/admin/workspace?workspace=<w>&view=fix` (ADR-0096 d5, amending
//! ADR-0083 d9 while the Releases view is unbuilt): the fixes still
//! unconfirmed here, and a form for one act of `POST /v2/admin/fixes` on a
//! target taken from an open investigation's memory page, reviewed once
//! (`step=review`) before it posts to `/web/admin/fixes`.
//!
//! The tab never resolves a claim key to a version on its own: the admin
//! reads a claim only inside an investigation, each read journalled
//! (ADR-0089 d10), and the memory page's link carries the version here.
//! The fix is served at once and waits for a person with reviewer on the
//! workspace, who confirms or reverts it; which person may is what
//! `GET /v2/review/fixes` serves that person as `acts`, never computed here
//! (ADR-0096 d5).

use std::fmt::Write as _;
use std::sync::Arc;

use axum::Extension;
use axum::extract::rejection::FormRejection;
use axum::extract::{Form, State};
use axum::response::Response;
use http::StatusCode;
use oml_page::web::{ADMIN_WORKSPACES_PATH, attr, form, hidden, shell, short, text};
use oml_sdk::encode;
use serde_json::json;

use crate::keys::instant;
use crate::pages::{Fields, refused};
use crate::session::{PageCalls, Session, call};
use crate::todo::is_id;
use crate::workspace::ADMIN_WORKSPACE_PATH;
use crate::{Capacity, Web, acts, outcome};

/// Where the tab's one act posts (ADR-0096 d5).
pub const FIXES_PATH: &str = "/web/admin/fixes";

/// The tab's acts.
pub const FIX_ACTIONS: &[&str] = &["fix"];

/// The acts a workspace's status offers: a frozen workspace takes a
/// demotion or an erasure alone (ADR-0089 d12).
pub(crate) fn acts_for(status: &str) -> &'static [(&'static str, &'static str)] {
    const ALL: [(&str, &str); 4] = [
        (
            "demote",
            "demote: stop serving this version; the one before it is served again",
        ),
        ("edit", "edit: serve a new text in its place"),
        ("retire", "retire: stop serving the claim"),
        (
            "erase",
            "erase: stop serving every version of the claim now, and crypto-shred them once a second admin person confirms (at once in a tenant that has only ever had one admin person)",
        ),
    ];
    const FROZEN: [(&str, &str); 2] = [ALL[0], ALL[3]];
    if status == "frozen" { &FROZEN } else { &ALL }
}

/// The tab's body, drawn by the admin workspace page for `view=fix`.
pub(crate) async fn tab(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    fields: &Fields,
) -> Response {
    let Some(sent) = fields.given("workspace") else {
        return acts::invalid("workspace names the workspace to read", calls);
    };
    let admin = session.credential(Capacity::Admin);
    let sent_back = format!("{ADMIN_WORKSPACE_PATH}?workspace={}&view=fix", encode(sent));
    let ids = calls.next_ids();
    let view = match web.api.workspace(&call(&admin, &ids), sent).await {
        Ok(view) => view,
        Err(e) => return outcome::page(&e, calls, &sent_back),
    };
    // The tab names the workspace by its id from here on: a nested
    // workspace's bare name names no workspace on its own (ADR-0096 d5).
    let next = format!(
        "{ADMIN_WORKSPACE_PATH}?workspace={}&view=fix",
        encode(&view.id)
    );
    let ids = calls.next_ids();
    let fixes = match web.api.admin_fixes(&call(&admin, &ids)).await {
        Ok(fixes) => fixes,
        Err(e) => return outcome::page(&e, calls, &next),
    };
    let here: Vec<_> = fixes.iter().filter(|f| f.workspace_id == view.id).collect();
    let person = session
        .whoami
        .user
        .as_ref()
        .map_or("the admin's person", |u| u.name.as_str());
    // Who settles a fix is what `GET /v2/review/fixes` serves each
    // reviewer as `acts`; the admin's routes serve no `acts`, so the tab
    // names no person it would exclude (ADR-0096 d5; ADR-0089 d15).
    let mut body = format!(
        r#"<p class="label"><a href="{ADMIN_WORKSPACES_PATH}">Workspaces</a> / {}</p><h1 class="mono">{}</h1><nav class="oml-views kinds" aria-label="Views"><a href="{ADMIN_WORKSPACE_PATH}?workspace={}">Memories</a> <a aria-current="page" href="{}">Fix {}</a></nav><p class="desc">Acting as <code>{}-admin</code>. A fix is served at once, marked admin fix, and waits for a person with reviewer on the workspace to confirm or revert it, as that person's To do offers it.</p>"#,
        text(&view.name),
        text(&view.name),
        attr(&encode(&view.id)),
        attr(&next),
        here.len(),
        text(person),
    );
    body.push_str("<h2>Unconfirmed here</h2>");
    if here.is_empty() {
        body.push_str(r#"<p class="desc">No fix waits here.</p>"#);
    } else {
        body.push_str(r#"<ul class="oml-todo">"#);
        for f in &here {
            let _ = write!(
                body,
                r#"<li><span class="oml-decision">{}</span> <code>{}</code> · <span class="oml-chip is-adminfix">unconfirmed</span>{} · {} · {}</li>"#,
                text(&f.act),
                short(&f.claim_key),
                if f.loosens_guardrail { " · alert" } else { "" },
                text(&f.reason),
                instant(&f.fixed_at)
            );
        }
        body.push_str("</ul>");
    }
    body.push_str(&new_fix(session, &view.id, &view.status, fields));
    body.push_str(&release_rollback(web, session, calls, &view.id, fields).await);
    body.push_str(&import_rollback(web, session, calls, &view.id, fields).await);
    outcome::html(
        StatusCode::OK,
        shell(
            &view.name,
            &session.administration(),
            ADMIN_WORKSPACES_PATH,
            notice(fields.get("done")),
            &body,
        ),
    )
}

fn notice(done: Option<&str>) -> Option<&'static str> {
    match done? {
        "fixed" => Some(
            "fixed: served at once, waiting for a person with reviewer on the workspace to confirm or revert it",
        ),
        "erased" => Some(
            "erased: out of service at once; the bytes are shredded once another admin person confirms the act under Admin acts to confirm, or at once where the tenant has only ever had one admin person",
        ),
        _ => None,
    }
}

/// **New fix**: the form, or with `step=review` its confirmation.
fn new_fix(session: &Session, workspace: &str, status: &str, fields: &Fields) -> String {
    let mut out = String::from("<h2>New fix</h2>");
    let Some(target) = fields.given("target").filter(|t| is_id(t)) else {
        out.push_str(r#"<p class="desc">No target: an investigation opens first. Open the memory on the investigation's page and follow <strong>Fix this version</strong>; the version it read becomes the target here.</p>"#);
        return out;
    };
    let offered = acts_for(status);
    let act = fields
        .given("act")
        .filter(|a| offered.iter().any(|(o, _)| o == a));
    let reason = fields.given("reason").unwrap_or("");
    let text_sent = fields.given("body").unwrap_or("");
    if let (Some("review"), Some(act)) = (fields.given("step"), act)
        && !reason.is_empty()
        && (act != "edit" || !text_sent.is_empty())
    {
        let consequence = match act {
            "erase" => {
                "Every approved version of the claim stops being served at once; its versions are crypto-shredded once a second admin person confirms, or at once in a tenant that has only ever had one admin person."
            }
            "demote" => {
                "The version stops being served at once; the one before it is served again."
            }
            "retire" => "The claim stops being served at once.",
            _ => "The new text is served at once in the version's place.",
        };
        let _ = write!(
            out,
            r#"<section class="card"><h3>{} version <code>{}</code>?</h3><p class="oml-consequence">{consequence} The fix waits for a person with reviewer on the workspace to confirm or revert it.</p><p class="desc">Reason: {}</p>{}</section>"#,
            text(act),
            short(&target[..8.min(target.len())]),
            text(reason),
            {
                let mut hidden_fields = format!(
                    "{}{}{}{}",
                    hidden("workspace", workspace),
                    hidden("act", act),
                    hidden("target", target),
                    hidden("reason", reason)
                );
                if act == "edit" {
                    hidden_fields.push_str(&hidden("body", text_sent));
                }
                hidden_fields.push_str(&acts::nonce_field());
                let button = if act == "erase" { "Erase" } else { "Fix" };
                form(
                    FIXES_PATH,
                    "fix",
                    &session.csrf(),
                    &hidden_fields,
                    button,
                    true,
                )
                .replace(
                    r#"<button type="submit" class="primary">Erase</button>"#,
                    r#"<button type="submit" class="danger">Erase</button>"#,
                )
            }
        );
        return out;
    }
    let mut radios = String::new();
    for (value, label) in offered {
        let _ = write!(
            radios,
            r#"<label class="oml-check"><input type="radio" name="act" value="{value}"{}> {}</label>"#,
            if act == Some(value) { " checked" } else { "" },
            text(label)
        );
    }
    if status == "frozen" {
        radios.push_str(
            r#"<p class="desc">A frozen workspace takes a demotion or an erasure alone.</p>"#,
        );
    }
    let _ = write!(
        out,
        r#"<form class="oml-form" method="get" action="{ADMIN_WORKSPACE_PATH}">{}{}{}<fieldset class="oml-radios"><legend>Act</legend>{radios}</fieldset><p class="desc">Target: version <code>{}</code>, read on the investigation's page.</p><label class="wide">Text (edit only; the version's text is on the investigation's page)<textarea name="body">{}</textarea></label><label>Reason<input name="reason" value="{}" required></label><p class="oml-consequence">Erase stops serving every version of the claim at once and crypto-shreds them once a second admin person confirms, or at once in a tenant that has only ever had one admin person.</p><button type="submit" class="primary" name="step" value="review">Review fix</button></form>"#,
        hidden("workspace", workspace),
        hidden("view", "fix"),
        hidden("target", target),
        short(target),
        text(text_sent),
        attr(reason),
    );
    out
}

/// The release acts of `POST /v2/admin/fixes` (ADR-0085 d13; A3 of
/// 2026-11-30), as the tab offers them.
const RELEASE_ACTS: [(&str, &str); 2] = [
    (
        "release_withdraw",
        "withdraw: readers of latest return to the release before it",
    ),
    (
        "release_repoint",
        "re-point: latest serves this earlier release until a person's next publish here",
    ),
];

/// **Roll a release back** (ADR-0089, note of 2026-12-03; #555): a reason
/// first; then the workspace's published releases as radio choices, read
/// through `GET /v2/admin/releases` with that reason, which the server
/// journals; then with `step=review_release` its confirmation. No id is
/// typed.
async fn release_rollback(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    workspace: &str,
    fields: &Fields,
) -> String {
    let mut out = String::from(
        r#"<h2>Roll a release back</h2><p class="desc">Withdraw a published release, or re-point latest to an earlier one. The fix is served at once and waits for a person with reviewer on the workspace, other than this admin's own person, to confirm or revert it.</p>"#,
    );
    let reason = fields.given("release_reason").unwrap_or("");
    let back_fields = format!(
        "{}{}",
        hidden("workspace", workspace),
        hidden("view", "fix")
    );
    if reason.is_empty() {
        let _ = write!(
            out,
            r#"<form class="oml-form" method="get" action="{ADMIN_WORKSPACE_PATH}">{back_fields}<label>Reason<input name="release_reason" required></label><p class="desc">Listing the releases is an admin read: the server journals it with this reason.</p><button type="submit">List published releases</button></form>"#
        );
        return out;
    }
    let act = fields
        .given("act")
        .filter(|a| RELEASE_ACTS.iter().any(|(o, _)| o == a));
    let admin = session.credential(Capacity::Admin);
    let ids = calls.next_ids();
    // The review reads the releases again, so the card names what the id
    // is in this workspace, never what the link says (ADR-0089, note of
    // 2026-12-04).
    let listed = match web
        .api
        .admin_releases(
            &call(&admin, &ids),
            reason,
            Some(workspace),
            Some("published"),
        )
        .await
    {
        Ok(listed) => listed,
        Err(e) => {
            let _ = write!(
                out,
                r#"<p class="error" role="status">The releases could not be read: {}</p>"#,
                text(&e.to_string())
            );
            return out;
        }
    };
    if let (Some("review_release"), Some(act)) = (fields.given("step"), act) {
        let release = fields.given("release").unwrap_or_default();
        let Some(row) = listed_by(&listed, "release_id", release) else {
            out.push_str(r#"<p class="error" role="status">The chosen release is not a published release of this workspace; choose one from the list again.</p>"#);
            return out;
        };
        let (id, label) = (
            row["release_id"].as_str().unwrap_or_default(),
            row["label"].as_str().unwrap_or("?"),
        );
        let consequence = if act == "release_withdraw" {
            "The release is withdrawn at once; readers of latest return to the release before it."
        } else {
            "Latest serves this release at once, until a person's next publish here."
        };
        let _ = write!(
            out,
            r#"<section class="card"><h3>{} release {}?</h3><p class="desc">Published {} · id <code>{}</code></p><p class="oml-consequence">{consequence} The fix waits for a person with reviewer on the workspace to confirm or revert it.</p><p class="desc">Reason: {}</p>{}</section>"#,
            if act == "release_withdraw" {
                "Withdraw"
            } else {
                "Re-point latest to"
            },
            text(label),
            row["published_at"]
                .as_str()
                .map(instant)
                .unwrap_or_default(),
            text(id),
            text(reason),
            form(
                FIXES_PATH,
                "fix",
                &session.csrf(),
                &format!(
                    "{}{}{}{}{}",
                    hidden("workspace", workspace),
                    hidden("act", act),
                    hidden("target", id),
                    hidden("reason", reason),
                    acts::nonce_field()
                ),
                "Fix",
                true,
            )
        );
        return out;
    }
    let mut choices = String::new();
    for r in listed["items"].as_array().into_iter().flatten() {
        let (Some(id), Some(label)) = (r["release_id"].as_str(), r["label"].as_str()) else {
            continue;
        };
        let _ = write!(
            choices,
            r#"<label class="oml-check"><input type="radio" name="release" value="{}" required> {} · published {}</label>"#,
            attr(id),
            text(label),
            r["published_at"].as_str().map(instant).unwrap_or_default()
        );
    }
    if choices.is_empty() {
        out.push_str(r#"<p class="desc">No published release here.</p>"#);
        return out;
    }
    let mut acts_radios = String::new();
    for (value, label) in RELEASE_ACTS {
        let _ = write!(
            acts_radios,
            r#"<label class="oml-check"><input type="radio" name="act" value="{value}" required> {}</label>"#,
            text(label)
        );
    }
    let _ = write!(
        out,
        r#"<form class="oml-form" method="get" action="{ADMIN_WORKSPACE_PATH}">{back_fields}{}<fieldset class="oml-radios"><legend>Release</legend>{choices}</fieldset><fieldset class="oml-radios"><legend>Act</legend>{acts_radios}</fieldset><p class="desc">Reason: {}</p><button type="submit" class="primary" name="step" value="review_release">Review fix</button></form>"#,
        hidden("release_reason", reason),
        text(reason)
    );
    out
}

/// **Roll an import back** (ADR-0089, note of 2026-12-04; #555): a reason
/// first; then the imports that ended in the workspace as radio choices,
/// read through `GET /v2/admin/imports` with that reason, which the server
/// journals; then with `step=review_import` its confirmation. No id is
/// typed.
async fn import_rollback(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    workspace: &str,
    fields: &Fields,
) -> String {
    let mut out = String::from(
        r#"<h2>Roll an import back</h2><p class="desc">Demote or retire what an import approved, and mark what it left held. The fix is served at once and waits for a person with reviewer on the workspace, other than this admin's own person, to confirm or revert it.</p>"#,
    );
    let reason = fields.given("import_reason").unwrap_or("");
    let back_fields = format!(
        "{}{}",
        hidden("workspace", workspace),
        hidden("view", "fix")
    );
    if reason.is_empty() {
        let _ = write!(
            out,
            r#"<form class="oml-form" method="get" action="{ADMIN_WORKSPACE_PATH}">{back_fields}<label>Reason<input name="import_reason" required></label><p class="desc">Listing the imports is an admin read: the server journals it with this reason.</p><button type="submit">List ended imports</button></form>"#
        );
        return out;
    }
    let admin = session.credential(Capacity::Admin);
    // The imports, page by page: the review reads them again, so the card
    // names what the id is in this workspace, never what the link says
    // (ADR-0089, note of 2026-12-04).
    let review = fields.given("step") == Some("review_import");
    let chosen = fields.given("import").unwrap_or_default();
    let mut listed = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..if review { IMPORT_PAGES } else { 1 } {
        let ids = calls.next_ids();
        let page = match web
            .api
            .admin_imports(
                &call(&admin, &ids),
                reason,
                Some(workspace),
                cursor.as_deref(),
            )
            .await
        {
            Ok(page) => page,
            Err(e) => {
                let _ = write!(
                    out,
                    r#"<p class="error" role="status">The imports could not be read: {}</p>"#,
                    text(&e.to_string())
                );
                return out;
            }
        };
        let found = review && listed_by(&page, "import_id", chosen).is_some();
        listed.extend(page["items"].as_array().into_iter().flatten().cloned());
        cursor = page["next_cursor"].as_str().map(ToOwned::to_owned);
        if found || cursor.is_none() {
            break;
        }
    }
    let listed = serde_json::json!({ "items": listed });
    if review {
        let Some(row) = listed_by(&listed, "import_id", chosen) else {
            out.push_str(r#"<p class="error" role="status">The chosen import is not an ended import of this workspace; choose one from the list again.</p>"#);
            return out;
        };
        let id = row["import_id"].as_str().unwrap_or_default();
        let _ = write!(
            out,
            r#"<section class="card"><h3>Roll back the import {}?</h3><p class="desc">{} {} · id <code>{}</code></p><p class="oml-consequence">Each version the import made its claim's approved tip is retired where the import created the claim, and demoted otherwise, at once; each held version it wrote is marked rolled back; nothing is deleted. The fix waits for a person with reviewer on the workspace to confirm or revert it.</p><p class="desc">Reason: {}</p>{}</section>"#,
            text(&import_named(row)),
            text(row["state"].as_str().unwrap_or("?")),
            row["ended_at"].as_str().map(instant).unwrap_or_default(),
            text(id),
            text(reason),
            form(
                FIXES_PATH,
                "fix",
                &session.csrf(),
                &format!(
                    "{}{}{}{}{}",
                    hidden("workspace", workspace),
                    hidden("act", "import_rollback"),
                    hidden("target", id),
                    hidden("reason", reason),
                    acts::nonce_field()
                ),
                "Fix",
                true,
            )
        );
        return out;
    }
    let mut choices = String::new();
    for i in listed["items"].as_array().into_iter().flatten() {
        let (Some(id), Some(state)) = (i["import_id"].as_str(), i["state"].as_str()) else {
            continue;
        };
        let named = import_named(i);
        let _ = write!(
            choices,
            r#"<label class="oml-check"><input type="radio" name="import" value="{}" required> {} · {} {}</label>"#,
            attr(id),
            text(&named),
            text(state),
            i["ended_at"].as_str().map(instant).unwrap_or_default()
        );
    }
    if choices.is_empty() {
        out.push_str(r#"<p class="desc">No ended import here.</p>"#);
        return out;
    }
    let _ = write!(
        out,
        r#"<form class="oml-form" method="get" action="{ADMIN_WORKSPACE_PATH}">{back_fields}{}<fieldset class="oml-radios"><legend>Import</legend>{choices}</fieldset><p class="desc">Reason: {}</p><button type="submit" class="primary" name="step" value="review_import">Review fix</button></form>"#,
        hidden("import_reason", reason),
        text(reason)
    );
    out
}

/// The pages of imports a review reads at most to find the chosen one.
const IMPORT_PAGES: usize = 20;

/// The row of a listing's `items` whose `field` is `id`, or `None`: what a
/// rollback's review draws its card from (ADR-0089, note of 2026-12-04).
fn listed_by<'a>(
    listed: &'a serde_json::Value,
    field: &str,
    id: &str,
) -> Option<&'a serde_json::Value> {
    if !is_id(id) {
        return None;
    }
    listed["items"]
        .as_array()?
        .iter()
        .find(|r| r[field].as_str() == Some(id))
}

/// What names an import on the tab: its short id and its source server.
fn import_named(import: &serde_json::Value) -> String {
    format!(
        "{} from {}",
        short(import["import_id"].as_str().unwrap_or("?")),
        import["source"]["server_id"].as_str().unwrap_or("?")
    )
}

/// `POST /web/admin/fixes`: the reviewed fix, posted once to `POST
/// /v2/admin/fixes` as `<user>-admin`, back to the tab with its notice; a
/// refusal (`admin.fix_held_by_scan`, `admin.fix_target_not_promoted`,
/// `workspace.frozen`) is drawn by name.
pub async fn act(
    State(web): State<Web>,
    Extension(session): Extension<Session>,
    Extension(calls): Extension<Arc<PageCalls>>,
    form: Result<Form<Vec<(String, String)>>, FormRejection>,
) -> Response {
    if !session.admin {
        return refused(
            StatusCode::NOT_FOUND,
            "access.not_found",
            "no such page here",
            &calls,
        );
    }
    let (fields, _) = match acts::read(
        form,
        FIX_ACTIONS,
        |_, n| matches!(n, "workspace" | "act" | "target" | "reason" | "body"),
        &calls,
    ) {
        Ok(read) => read,
        Err(refusal) => return *refusal,
    };
    let (Some(workspace), Some(fix), Some(target), Some(reason)) = (
        fields.given("workspace"),
        fields.given("act"),
        fields.given("target").filter(|t| is_id(t)),
        fields.given("reason"),
    ) else {
        return acts::invalid("workspace, act, target and reason are required", &calls);
    };
    if !matches!(
        fix,
        "demote"
            | "edit"
            | "retire"
            | "erase"
            | "release_withdraw"
            | "release_repoint"
            | "import_rollback"
    ) {
        return acts::invalid(
            "act is demote, edit, retire, erase, release_withdraw, release_repoint or import_rollback",
            &calls,
        );
    }
    let mut request = json!({"act": fix, "target": target, "reason": reason});
    if let Some(body) = fields.given("body").filter(|_| fix == "edit") {
        request["body"] = json!(body);
    }
    let key = match acts::key(&session, &fields, &calls) {
        Ok(key) => key,
        Err(refusal) => return *refusal,
    };
    let _in_flight = acts::hold(&key).await;
    let credential = session.credential(Capacity::Admin);
    let ids = calls.next_ids();
    let back = format!(
        "{ADMIN_WORKSPACE_PATH}?workspace={}&view=fix",
        encode(workspace)
    );
    match web
        .api
        .admin_fix(&call(&credential, &ids), &key, &request)
        .await
    {
        // An erase's shred waits on another admin person outside
        // `sole_admin` (ADR-0097 d4).
        Ok(_) if fix == "erase" => acts::see_other(&format!("{back}&done=erased"), &[]),
        Ok(_) => acts::see_other(&format!("{back}&done=fixed"), &[]),
        Err(e) => outcome::page(&e, &calls, &back),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frozen_workspace_offers_demote_and_erase_alone() {
        let acts = |status: &str| acts_for(status).iter().map(|(a, _)| *a).collect::<Vec<_>>();
        assert_eq!(acts("frozen"), ["demote", "erase"]);
        assert_eq!(acts("protected"), ["demote", "edit", "retire", "erase"]);
        assert_eq!(acts("development"), ["demote", "edit", "retire", "erase"]);
    }

    /// A review draws its card from the row the read returns for the id,
    /// so a label the link carried never reaches it, and an id the read
    /// does not return names no row (ADR-0089, note of 2026-12-04).
    #[test]
    fn a_review_draws_its_label_from_the_listed_row_and_never_from_the_link() {
        let id = "00000000-0000-4000-8000-0000000005a1";
        let listed = json!({"items": [
            {"release_id": "00000000-0000-4000-8000-0000000005a2", "label": "1.0.0-rc"},
            {"release_id": id, "label": "2.0.0"},
        ]});
        let row = listed_by(&listed, "release_id", id).expect("the listed row");
        assert_eq!(row["label"], "2.0.0");
        assert!(listed_by(&listed, "release_id", &format!("{id}|1.0.0-rc")).is_none());
        assert!(
            listed_by(
                &listed,
                "release_id",
                "00000000-0000-4000-8000-0000000005a3"
            )
            .is_none()
        );
    }
}
