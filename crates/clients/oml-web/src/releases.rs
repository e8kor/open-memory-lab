//! The workspace page's Releases view (ADR-0085 d4, d9, d11, d12; ADR-0083
//! d11 and its amendments of 2026-11-18; #417, #491): `GET
//! /web/workspace?workspace=&kind=releases[&stage=]`, read and acted on as
//! the person's `<user>-review`, or as a key linked to the person (`as`,
//! ADR-0085 d16), since no release is cut in a user root.
//!
//! - The stage tabs Drafts · Candidate · Published, captioned by the place:
//!   in an open workspace Development / Staging / Production, in a
//!   `protected` or `frozen` one Production / Staging / Production. Each tab
//!   carries the count of keys that read it, from the consumers read: Drafts
//!   the `tip` keys, Published the `latest` and `pin` keys; no binding
//!   reads a candidate.
//! - Drafts: **Cut a candidate** (propose) and **Restore** to a published
//!   label (decision 13 of 2026-11-29).
//! - Candidate: each proposed release with **Publish** under a label, which a
//!   person other than the one who cut it gives.
//! - Published: each published or withdrawn release, with **Withdraw** and,
//!   for a withdrawal that loosened a guardrail, **Acknowledge**.
//!
//! The acts post to `/web/workspace` beside the brief's (no new console
//! route) and answer `303` back to their tab with a notice.

use std::fmt::Write as _;

use http::StatusCode;
use oml_page::web::{USER_WORKSPACES_PATH, attr, form, hidden, input, shell, text};
use oml_sdk::{Error, encode};
use serde_json::{Value, json};

use crate::keys::instant;
use crate::pages::{Fields, refused};
use crate::session::{PageCalls, Session, call_as};
use crate::todo::is_id;
use crate::workspace::{
    Kind, Place, WORKSPACE_PATH, brief_members, crumbs, kinds_nav, place, place_as,
};
use crate::{Capacity, Web, acts, outcome};

/// The acts of the Releases view, beside the brief's on `POST /web/workspace`.
pub const RELEASE_ACTIONS: &[&str] = &[
    "propose_release",
    "publish_release",
    "withdraw_release",
    "acknowledge_release",
    "restore_release",
];

/// One of the three stage tabs (ADR-0083 d11, amended 2026-11-18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Drafts,
    Candidate,
    Published,
}

impl Stage {
    const ALL: [Stage; 3] = [Stage::Drafts, Stage::Candidate, Stage::Published];

    fn as_str(self) -> &'static str {
        match self {
            Stage::Drafts => "drafts",
            Stage::Candidate => "candidate",
            Stage::Published => "published",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Stage::Drafts => "Drafts",
            Stage::Candidate => "Candidate",
            Stage::Published => "Published",
        }
    }

    fn parse(value: Option<&str>) -> Option<Stage> {
        match value {
            None => Some(Stage::Drafts),
            Some(v) => Stage::ALL.into_iter().find(|s| s.as_str() == v),
        }
    }

    /// The caption follows the place, never the binding: a `protected` or
    /// `frozen` workspace's drafts are production (ADR-0085 D1).
    #[must_use]
    pub fn caption(self, status: &str) -> &'static str {
        match self {
            Stage::Drafts if status == "development" => "Development",
            Stage::Drafts | Stage::Published => "Production",
            Stage::Candidate => "Staging",
        }
    }
}

/// The key counts of the three tabs, from the consumers read's `tip`,
/// `latest` and `pin` buckets, the public reach included; `None` where the
/// read did not answer.
fn tab_counts(consumers: Option<&Value>) -> Option<(u64, u64)> {
    let c = consumers?;
    let sum = |bucket: &str, binding: &str| c[bucket][binding].as_u64().unwrap_or(0);
    let tip = sum("by_binding", "tip") + sum("via_public", "tip");
    let released = sum("by_binding", "latest")
        + sum("by_binding", "pin")
        + sum("via_public", "latest")
        + sum("via_public", "pin");
    Some((tip, released))
}

/// The breaking items a cut confirmed, one line each: the claim key, its
/// kind and the change; empty for none (ADR-0085 d10, A1).
fn breaking_list(items: &[Value]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut out = String::from(r#"<ul class="desc">"#);
    for item in items {
        let _ = write!(
            out,
            "<li>{} {} {}</li>",
            code(item["claim_key"].as_str().unwrap_or_default()),
            text(item["kind"].as_str().unwrap_or_default()),
            text(
                &item["change"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('_', " ")
            ),
        );
    }
    out.push_str("</ul>");
    out
}

fn code(value: &str) -> String {
    format!("<code>{}</code>", text(value))
}

/// The first eight characters of a candidate id, which the page names it by.
fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// The fields `as` and `workspace` every act carries back.
fn kept(place_ref: &str, acting: Option<&str>) -> String {
    let mut out = hidden("workspace", place_ref);
    if let Some(id) = acting {
        out.push_str(&hidden("as", id));
    }
    out
}

/// The Releases view's link: the tab of `stage`, as `acting` where named.
pub(crate) fn view_link(reference: &str, stage: &str, acting: Option<&str>) -> String {
    format!(
        "{WORKSPACE_PATH}?workspace={}&kind=releases&stage={stage}{}",
        encode(reference),
        acting.map_or_else(String::new, |id| format!("&as={}", encode(id)))
    )
}

/// The notice an act answers with (Post/Redirect/Get), from a closed set.
fn done_notice(done: Option<&str>) -> Option<&'static str> {
    match done? {
        "release_proposed" => Some(
            "Cut: the candidate waits for a person other than the one who cut it to publish it. Its breaking items, which the cut confirmed, are listed on it.",
        ),
        "release_published" => {
            Some("Published: keys bound to latest read this release from now on.")
        }
        "release_withdrawn" => Some(
            "Withdrawn: keys bound to latest read the release before it; a withdrawal that loosened a guardrail waits for another person to acknowledge it.",
        ),
        "release_acknowledged" => Some("Acknowledged: the withdrawal alert ends."),
        "restored" => Some(
            "Restore written: held versions return the workspace to that release once they are approved and cut again.",
        ),
        _ => None,
    }
}

/// `GET /web/workspace?kind=releases`: the Releases view of one workspace.
pub(crate) async fn page(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    fields: &Fields,
    next: &str,
) -> axum::response::Response {
    let Some(stage) = Stage::parse(fields.get("stage")) else {
        return acts::invalid("stage is drafts, candidate or published", calls);
    };
    let acting = match fields.get("as") {
        None => None,
        Some(id) if is_id(id) => Some(id),
        Some(_) => return acts::invalid("as is a linked key's id", calls),
    };
    // As a linked key, the place is that key's read (d16; F2).
    let placed = match acting {
        Some(id) => place_as(web, session, calls, fields.get("workspace"), next, id).await,
        None => place(web, session, calls, fields.get("workspace"), next).await,
    };
    let place = match placed {
        Ok(place) => place,
        Err(refusal) => return *refusal,
    };
    let review = session.credential(Capacity::Review);
    let id = place.view.id.clone();
    let (releases, consumers) = tokio::join!(
        async {
            let ids = calls.next_ids();
            web.api
                .releases(&call_as(&review, &ids, acting), &id, None)
                .await
        },
        async {
            let ids = calls.next_ids();
            web.api
                .consumers(&call_as(&review, &ids, acting), &id)
                .await
        },
    );
    let body = view(
        &place,
        session,
        stage,
        acting,
        releases,
        consumers.ok().as_ref(),
    );
    outcome::html(
        StatusCode::OK,
        shell(
            &place.reference,
            &session.personal(),
            USER_WORKSPACES_PATH,
            done_notice(fields.get("done")),
            &body,
        ),
    )
}

/// The view's body, from its two reads.
fn view(
    place: &Place,
    session: &Session,
    stage: Stage,
    acting: Option<&str>,
    releases: Result<Value, Error>,
    consumers: Option<&Value>,
) -> String {
    let reviewer = session.whoami.user.as_ref().map_or_else(
        || "the reviewer key".to_owned(),
        |u| format!("{}-review", u.name),
    );
    let mut body = crumbs(place, Kind::Skill, None, false);
    let _ = write!(body, r#"<h1 class="mono">{}</h1>"#, text(&place.reference));
    // The kinds nav marks the Releases tab as the page, not the brief's.
    let encoded = attr(&encode(&place.reference));
    body.push_str(
        &kinds_nav(
            &place.reference,
            None,
            place.view.approved_by_kind.as_ref(),
            Some(brief_members(place)),
            false,
        )
        .replace(r#"kind=brief" aria-current="page""#, r#"kind=brief""#)
        .replace(
            &format!(r#"?workspace={encoded}&amp;kind=releases">"#),
            &format!(r#"?workspace={encoded}&amp;kind=releases" aria-current="page">"#),
        ),
    );
    let status = place.view.status.as_str();
    let counts = tab_counts(consumers);
    body.push_str(r#"<nav class="oml-views" aria-label="Release stages">"#);
    for s in Stage::ALL {
        let keys = |n: u64| {
            format!(
                r#" <span class="n">{n} {}</span>"#,
                if n == 1 { "key" } else { "keys" }
            )
        };
        let n = match (s, counts) {
            (Stage::Drafts, Some((tip, _))) => keys(tip),
            (Stage::Published, Some((_, released))) => keys(released),
            (Stage::Candidate, Some(_)) => keys(0),
            (_, None) => String::new(),
        };
        let _ = write!(
            body,
            r#"<a href="{}"{}>{} <span class="dim">{}</span>{n}</a>"#,
            attr(&view_link(&place.reference, s.as_str(), acting)),
            if s == stage {
                r#" aria-current="page""#
            } else {
                ""
            },
            s.title(),
            s.caption(status),
        );
    }
    body.push_str("</nav>");
    let _ = write!(
        body,
        r#"<p class="desc">Acts as {}. A candidate lists the approved tips of this workspace's subtree; a person other than the one who cut it publishes it under a label, and keys bound to <code>latest</code> read it from then on.</p>"#,
        code(acting.map_or(reviewer.as_str(), |_| "the linked key"))
    );
    let list: Vec<Value> = match releases {
        Ok(v) => v["items"].as_array().cloned().unwrap_or_default(),
        Err(e) => {
            let _ = write!(
                body,
                r#"<p class="error" role="status">The releases are unavailable here: {}</p>"#,
                text(&e.to_string())
            );
            Vec::new()
        }
    };
    let state_is = |r: &Value, s: &str| r["state"].as_str() == Some(s);
    let csrf = session.csrf();
    match stage {
        Stage::Drafts => {
            let _ = write!(
                body,
                r#"<h2>Drafts</h2><p class="desc">The approved items here, read by keys bound to <code>tip</code>. Cutting a candidate fixes what a release will hold, and confirms each breaking item against the latest published release: a skill, guardrail or document key dropped, or a guardrail at a lower severity. The Candidate tab lists them before anyone publishes.</p>{}"#,
                form(
                    WORKSPACE_PATH,
                    "propose_release",
                    &csrf,
                    &format!("{}{}", kept(&place.reference, acting), acts::nonce_field()),
                    "Cut a candidate",
                    true
                )
            );
            let labels: Vec<&str> = list
                .iter()
                .filter(|r| state_is(r, "published"))
                .filter_map(|r| r["label"].as_str())
                .collect();
            if !labels.is_empty() {
                let _ = write!(
                    body,
                    r#"<h3>Restore</h3><p class="desc">Writes held versions, as this key, that return the workspace to a published release once a person approves them. Nothing is served until then.</p>{}"#,
                    form(
                        WORKSPACE_PATH,
                        "restore_release",
                        &csrf,
                        &format!(
                            "{}{}{}",
                            kept(&place.reference, acting),
                            input(
                                "to",
                                "To label",
                                labels.last().copied().unwrap_or_default(),
                                true
                            ),
                            acts::nonce_field()
                        ),
                        "Restore",
                        false
                    )
                );
            }
        }
        Stage::Candidate => {
            let candidates: Vec<&Value> = list.iter().filter(|r| state_is(r, "proposed")).collect();
            let _ = write!(body, "<h2>Candidates · {}</h2>", candidates.len());
            if candidates.is_empty() {
                body.push_str(r#"<p class="dim">No candidate waits. Cut one under Drafts.</p>"#);
            }
            body.push_str(r#"<ul class="oml-todo">"#);
            for r in candidates {
                let id = r["release_id"].as_str().unwrap_or_default();
                let items = r["breaking"].as_array().cloned().unwrap_or_default();
                let breaking = items.len();
                // Each breaking item the cut confirmed, named, so the person
                // who publishes sees what the cut confirmed (A1 of
                // 2026-11-30; review finding console-4).
                let listed = breaking_list(&items);
                let _ = write!(
                    body,
                    r#"<li><div class="td-main"><div class="td-what"><span class="mono">{}</span></div><div class="td-facts"><span>{} members</span>{}<span><span class="k">cut</span> {}</span></div>{listed}</div><div class="td-act">{}</div></li>"#,
                    text(short_id(id)),
                    r["member_count"].as_u64().unwrap_or(0),
                    if breaking > 0 {
                        format!(r#"<span class="oml-tag">{breaking} breaking</span>"#)
                    } else {
                        String::new()
                    },
                    instant(r["proposed_at"].as_str().unwrap_or_default()),
                    form(
                        WORKSPACE_PATH,
                        "publish_release",
                        &csrf,
                        &format!(
                            "{}{}{}{}",
                            kept(&place.reference, acting),
                            hidden("release", id),
                            input("label", "Label", "", true),
                            acts::nonce_field()
                        ),
                        "Publish",
                        true
                    )
                );
            }
            body.push_str("</ul>");
            body.push_str(r#"<p class="desc">A label is <code>major.minor.patch</code> above the latest published one; a candidate with a breaking item takes a new major number.</p>"#);
        }
        Stage::Published => {
            let released: Vec<&Value> = list
                .iter()
                .filter(|r| state_is(r, "published") || state_is(r, "withdrawn"))
                .collect();
            let _ = write!(body, "<h2>Published · {}</h2>", released.len());
            if released.is_empty() {
                body.push_str(r#"<p class="dim">No release is published here.</p>"#);
            }
            body.push_str(r#"<ul class="oml-todo">"#);
            for r in released.iter().rev() {
                let id = r["release_id"].as_str().unwrap_or_default();
                let label = r["label"].as_str().unwrap_or_default();
                let act = if state_is(r, "published") {
                    form(
                        WORKSPACE_PATH,
                        "withdraw_release",
                        &csrf,
                        &format!(
                            "{}{}{}{}",
                            kept(&place.reference, acting),
                            hidden("release", id),
                            input("reason", "Reason", "", true),
                            acts::nonce_field()
                        ),
                        "Withdraw",
                        false,
                    )
                } else if r["awaits_acknowledgement"].as_bool() == Some(true) {
                    form(
                        WORKSPACE_PATH,
                        "acknowledge_release",
                        &csrf,
                        &format!(
                            "{}{}{}",
                            kept(&place.reference, acting),
                            hidden("release", id),
                            acts::nonce_field()
                        ),
                        "Acknowledge",
                        true,
                    )
                } else {
                    String::new()
                };
                let _ = write!(
                    body,
                    r#"<li><div class="td-main"><div class="td-what"><span class="mono">{}</span>{}</div><div class="td-facts"><span>{} members</span><span><span class="k">published</span> {}</span>{}</div></div><div class="td-act">{act}</div></li>"#,
                    text(label),
                    if state_is(r, "withdrawn") {
                        r#" <span class="oml-tag">withdrawn</span>"#
                    } else {
                        ""
                    },
                    r["member_count"].as_u64().unwrap_or(0),
                    instant(r["published_at"].as_str().unwrap_or_default()),
                    if r["loosens_guardrail"].as_bool() == Some(true) {
                        r#"<span class="oml-tag">loosened a guardrail</span>"#
                    } else {
                        ""
                    },
                );
            }
            body.push_str("</ul>");
        }
    }
    body
}

/// The fields each release act defines, beside `action`, `csrf_token` and
/// `nonce`.
pub(crate) fn defined(action: &str, name: &str) -> bool {
    match action {
        "propose_release" => matches!(name, "workspace" | "as"),
        "publish_release" => matches!(name, "workspace" | "as" | "release" | "label"),
        "withdraw_release" => matches!(name, "workspace" | "as" | "release" | "reason"),
        "acknowledge_release" => matches!(name, "workspace" | "as" | "release"),
        "restore_release" => matches!(name, "workspace" | "as" | "to"),
        _ => false,
    }
}

/// `POST /web/workspace` with a release act: as `<user>-review`, or the
/// linked key `as` names, which the lead checks is linked to this session's
/// person (ADR-0085 d16); `303` back to the act's tab with its notice.
pub(crate) async fn act(
    web: &Web,
    session: &Session,
    calls: &PageCalls,
    fields: &Fields,
    action: &str,
) -> axum::response::Response {
    let Some(workspace) = fields.given("workspace") else {
        return acts::invalid("workspace is required", calls);
    };
    let acting = match fields.given("as") {
        None => None,
        Some(id) if is_id(id) => Some(id),
        Some(_) => return acts::invalid("as is a linked key's id", calls),
    };
    let release = fields.given("release");
    if matches!(
        action,
        "publish_release" | "withdraw_release" | "acknowledge_release"
    ) && !release.is_some_and(is_id)
    {
        return acts::invalid("release is a release's id", calls);
    }
    let release = release.unwrap_or_default();
    let key = match acts::key(session, fields, calls) {
        Ok(key) => key,
        Err(refusal) => return *refusal,
    };
    let _in_flight = acts::hold(&key).await;
    let review = session.credential(Capacity::Review);
    let ids = calls.next_ids();
    let call = call_as(&review, &ids, acting);
    let (result, stage, done) = match action {
        "propose_release" => (
            web.api.propose_release(&call, &key, workspace).await,
            "candidate",
            "release_proposed",
        ),
        "publish_release" => {
            let Some(label) = fields.given("label") else {
                return acts::invalid("label is required to publish", calls);
            };
            (
                web.api
                    .release_act(
                        &call,
                        &key,
                        workspace,
                        release,
                        "ratify",
                        &json!({ "label": label }),
                    )
                    .await,
                "published",
                "release_published",
            )
        }
        "withdraw_release" => (
            web.api
                .release_act(
                    &call,
                    &key,
                    workspace,
                    release,
                    "withdraw",
                    &json!({ "reason": fields.given("reason") }),
                )
                .await,
            "published",
            "release_withdrawn",
        ),
        "acknowledge_release" => (
            web.api
                .release_act(&call, &key, workspace, release, "acknowledge", &json!({}))
                .await,
            "published",
            "release_acknowledged",
        ),
        "restore_release" => {
            let Some(to) = fields.given("to") else {
                return acts::invalid("to is the label to restore", calls);
            };
            (
                web.api.restore(&call, &key, workspace, to).await,
                "drafts",
                "restored",
            )
        }
        _ => {
            return refused(
                StatusCode::BAD_REQUEST,
                "request.validation",
                "unknown release act",
                calls,
            );
        }
    };
    match result {
        Ok(_) => acts::see_other(
            &format!("{}&done={done}", view_link(workspace, stage, acting)),
            &[],
        ),
        Err(e) => outcome::page(&e, calls, WORKSPACE_PATH),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A candidate names each breaking item its cut confirmed, so the
    /// person who publishes it sees them (A1 of 2026-11-30; review finding
    /// console-4).
    #[test]
    fn a_candidate_names_each_breaking_item_its_cut_confirmed() {
        let listed = breaking_list(&[json!({
            "workspace_id": "w",
            "claim_key": "no-deploys-friday",
            "kind": "guardrail",
            "change": "lower_severity",
        })]);
        assert_eq!(
            listed,
            r#"<ul class="desc"><li><code>no-deploys-friday</code> guardrail lower severity</li></ul>"#
        );
        assert_eq!(breaking_list(&[]), "");
    }

    #[test]
    fn the_stage_captions_follow_the_place_not_the_binding() {
        assert_eq!(Stage::Drafts.caption("development"), "Development");
        assert_eq!(Stage::Drafts.caption("protected"), "Production");
        assert_eq!(Stage::Drafts.caption("frozen"), "Production");
        assert_eq!(Stage::Candidate.caption("protected"), "Staging");
        assert_eq!(Stage::Published.caption("development"), "Production");
    }

    #[test]
    fn each_tab_counts_the_keys_that_read_it_public_reach_included() {
        let c = json!({
            "by_binding": {"tip": 2, "latest": 3, "pin": 1},
            "via_public": {"tip": 1, "latest": 4, "pin": 0},
        });
        assert_eq!(tab_counts(Some(&c)), Some((3, 8)));
        assert_eq!(tab_counts(None), None);
    }
}
