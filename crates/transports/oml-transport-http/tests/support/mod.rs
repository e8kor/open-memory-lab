//! A router over the in-memory doubles: no Postgres, no network.

#![allow(dead_code)]

use std::sync::Arc;

use axum::Router;
use oml_app::App;
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_transport_http::{ApiState, DbPing};

pub const SEED: [u8; 32] = [7; 32];

pub type TestApp = App<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;
pub type TestState = ApiState<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

pub fn ping() -> DbPing {
    Arc::new(|| Box::pin(async { true }))
}

pub fn app(store: &MemStore) -> TestApp {
    App::new(
        store.clone(),
        MemSigner::new(SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
}

pub fn state(store: &MemStore, app: TestApp) -> TestState {
    ApiState::new(Arc::new(app), store.clone(), ping(), true, None)
}

pub async fn router() -> Router {
    let store = MemStore::new();
    state(&store, app(&store)).into_router()
}

/// Every line the code under test logs, as the lead's JSON subscriber
/// writes it: `tracing-subscriber`'s JSON format, the event's fields at the
/// top level and no span fields (ADR-0042 d1).
#[derive(Clone, Default)]
pub struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("unpoisoned").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// The process-wide subscriber while tests capture: it records nothing and
/// answers every callsite "sometimes", so a test thread with no subscriber of
/// its own never caches a callsite as unwanted for a thread that captures.
struct Undecided;

static UNDECIDED: std::sync::Once = std::sync::Once::new();

impl tracing::Subscriber for Undecided {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        false
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

impl Captured {
    /// Captures this thread's lines until the guard drops.
    pub fn start() -> (tracing::subscriber::DefaultGuard, Self) {
        let captured = Self::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .flatten_event(true)
            .with_current_span(false)
            .with_span_list(false)
            .with_writer(captured.clone())
            .finish();
        UNDECIDED.call_once(|| {
            let _ = tracing::subscriber::set_global_default(Undecided);
        });
        (tracing::subscriber::set_default(subscriber), captured)
    }

    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("unpoisoned").clone()).expect("UTF-8 lines")
    }

    /// Each line, parsed: every one is a JSON object.
    pub fn lines(&self) -> Vec<serde_json::Value> {
        self.text()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
            .collect()
    }

    /// The lines whose `event` is `event`.
    pub fn events(&self, event: &str) -> Vec<serde_json::Value> {
        self.lines()
            .into_iter()
            .filter(|l| l["event"] == event)
            .collect()
    }
}

/// A bearer admin key named `name`, belonging to `user`, a person whose
/// entry carries the admin flag an admin key's person must hold (ADR-0097
/// d21, the operator's decision of 2026-11-27), its link accepted from `user`'s own session:
/// every admin key belongs to a person and authenticates once that person
/// accepts its link (ADR-0097 d21). Answers the key's value.
#[allow(dead_code, reason = "not every test crate issues a second admin key")]
pub async fn linked_admin_key(app: &TestApp, admin: &str, user: &str, name: &str) -> String {
    use oml_app::app::Capacity;
    use oml_app::domain::name::Name;
    use oml_app::domain::web::Email;
    use oml_app::domain::{Role, UsedBy};
    use oml_app::types::{Bearer, IssueKeyRequest, WebEmailRequest};
    let user = Name::parse(user).expect("a user name");
    let (entry, _) = app
        .allow_web_email(
            admin,
            &WebEmailRequest {
                email: Email::parse(&format!("{}@example.com", user.as_str())).expect("an email"),
                user: user.clone(),
                admin: true,
            },
        )
        .await
        .expect("the person's entry");
    app.web_ensure_keys(&entry)
        .await
        .expect("the person's keys");
    let issued = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                profile: None,
                role: Role::Admin,
                name: Name::parse(name).expect("a key name"),
                principal: name.to_owned(),
                used_by: Some(UsedBy::Person),
                default_workspace: None,
                crew: None,
                grants: Vec::new(),
                connect_code: false,
                user: None,
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: Some(user.clone()),
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("the admin key");
    let token = app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("a session")
        .token;
    let session = app
        .web_session(&token)
        .await
        .expect("a read")
        .expect("a live session");
    let web = app
        .web_caller(&session, Capacity::Web)
        .await
        .expect("the person's web key");
    app.accept_key_link(Bearer::Session(&web), issued.key_id.into())
        .await
        .expect("the person accepts the link");
    issued.value
}

/// A session of `capacity` for `entry`, opened now.
#[allow(dead_code, reason = "not every test crate links a key")]
pub async fn session_of(
    app: &TestApp,
    entry: &oml_app::types::WebEntry,
    capacity: oml_app::app::Capacity,
) -> oml_app::app::Caller {
    let token = app
        .web_session_open(entry, 3600, None)
        .await
        .expect("a session")
        .token;
    let session = app
        .web_session(&token)
        .await
        .expect("a read")
        .expect("a live session");
    app.web_caller(&session, capacity)
        .await
        .expect("the session key")
}

/// The entry of `user` under `admin`, added where the tenant holds none,
/// with its session keys.
#[allow(dead_code, reason = "not every test crate links a key")]
pub async fn entry_of(
    app: &TestApp,
    admin: &str,
    user: &str,
    is_admin: bool,
) -> oml_app::types::WebEntry {
    use oml_app::domain::name::Name;
    use oml_app::domain::web::Email;
    use oml_app::types::WebEmailRequest;
    let held = app
        .list_web_emails(admin, None, 500)
        .await
        .expect("entries")
        .into_iter()
        .find(|e| e.user.as_str() == user);
    let entry = match held {
        Some(entry) => entry,
        None => {
            app.allow_web_email(
                admin,
                &WebEmailRequest {
                    email: Email::parse(&format!("{user}@example.com")).expect("an email"),
                    user: Name::parse(user).expect("a user name"),
                    admin: is_admin,
                },
            )
            .await
            .expect("the entry")
            .0
        }
    };
    app.web_ensure_keys(&entry).await.expect("session keys");
    entry
}

/// The bootstrap admin key `admin` linked to the admin person `ops` by
/// possession and accepted from ops's session, so it, and the keys it
/// issues, count as ops (ADR-0097 d12, d16, d22).
#[allow(dead_code, reason = "not every test crate links a key")]
pub async fn admin_counts(app: &TestApp, admin: &str) {
    use oml_app::app::Capacity;
    use oml_app::domain::name::Name;
    use oml_app::types::Bearer;
    let ops = entry_of(app, admin, "ops", true).await;
    if let Ok(key) = app
        .link_self(
            admin,
            &Name::parse("ops").expect("a name"),
            Some("the person holds this key"),
        )
        .await
    {
        let web = session_of(app, &ops, Capacity::Web).await;
        app.accept_key_link(Bearer::Session(&web), key.key_id.into())
            .await
            .expect("ops accepts the link");
    }
}

/// The tenant key `key_id` linked to the person `person`, by the admin
/// person `ops`, and accepted from `person`'s session, so it counts as
/// `person` (ADR-0085 d16; ADR-0097 d12).
#[allow(dead_code, reason = "not every test crate links a key")]
pub async fn counts_as(app: &TestApp, admin: &str, key_id: uuid::Uuid, person: &str) {
    use oml_app::app::Capacity;
    use oml_app::domain::name::Name;
    use oml_app::types::Bearer;
    let ops = entry_of(app, admin, "ops", true).await;
    let entry = entry_of(app, admin, person, false).await;
    let by = session_of(app, &ops, Capacity::Admin).await;
    app.link_key_to_person(
        Bearer::Session(&by),
        key_id.into(),
        &Name::parse(person).expect("a name"),
        Some("the person holds this key"),
    )
    .await
    .expect("the key is linked");
    let web = session_of(app, &entry, Capacity::Web).await;
    app.accept_key_link(Bearer::Session(&web), key_id.into())
        .await
        .expect("the person accepts the link");
}
