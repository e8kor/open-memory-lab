//! The web pages and the allowlist's routes through the router, over the
//! in-memory doubles and a sign-in provider double: no Postgres, and no
//! call ever reaches Google or GitHub (ADR-0045 d1–d8, d14, d15, d18).
//! Each test is named after the sentence it proves.

mod support;

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use oml_app::domain::name::Name;
use oml_app::domain::oauth::Issuer;
use oml_app::domain::web::{Email, GitHubEmail, Provider};
use oml_app::domain::{Role, UsedBy};
use oml_app::doubles::{MemSignIn, MemStore};
use oml_app::ports::JournalStore as _;
use oml_app::types::{
    BootstrapRequest, BootstrapResult, GrantRequest, IssueKeyRequest, ProviderAnswer,
    ProviderFailure, WebEmailRequest,
};
use oml_transport_http::ROUTES;
use oml_transport_http::session::WebClient;
use oml_transport_http::traffic::{ScopeObserver, Traffic};
use oml_transport_http::web::{SESSION_COOKIE, SIGN_IN_COOKIE, USER_ACTIONS, WEB_ROUTES, WebPages};

use support::{Captured, TestApp, app, state};

const ISSUER: &str = "https://oml.example.com";
const CLIENT_GOOGLE: &str = "google-client.apps.googleusercontent.com";
const CLIENT_GITHUB: &str = "github-client";
const FORM: &str = "application/x-www-form-urlencoded";
const EMAIL: &str = "alice@example.com";

struct Rig {
    store: MemStore,
    app: Arc<TestApp>,
    router: Router,
    boot: BootstrapResult,
    providers: MemSignIn,
    traffic: Traffic,
}

fn test_app(store: &MemStore) -> TestApp {
    app(store)
        .with_observer(Arc::new(ScopeObserver))
        .with_oauth_issuer(Issuer::parse(ISSUER).expect("a public origin"))
        .with_formats(oml_format::compiled())
}

/// A tenant whose admin key put `alice@example.com` on the list as `alice`,
/// and the router with both providers on.
async fn rig() -> Rig {
    let store = MemStore::new();
    let providers = MemSignIn::new();
    let boot = test_app(&store)
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("oml").expect("a name"),
            admin_key_name: Name::parse("root-admin").expect("a name"),
            admin_principal: "operator".to_owned(),
        })
        .await
        .expect("bootstrap");
    let traffic = Traffic::default();
    let router = state(&store, test_app(&store))
        .with_traffic(traffic.clone())
        .with_web_client(WebClient::new(Some(WEB_CLIENT_SECRET.to_owned()), None))
        .with_web(WebPages::new(
            vec![
                (Provider::Google, CLIENT_GOOGLE.to_owned()),
                (Provider::GitHub, CLIENT_GITHUB.to_owned()),
            ],
            providers.clone(),
        ))
        .into_router();
    let rig = Rig {
        app: Arc::new(test_app(&store)),
        store,
        router,
        boot,
        providers,
        traffic,
    };
    rig.allow(EMAIL, "alice", false).await;
    rig
}

impl Rig {
    async fn allow(&self, email: &str, user: &str, admin: bool) {
        self.app
            .allow_web_email(
                &self.boot.admin_key.value,
                &WebEmailRequest {
                    email: Email::parse(email).expect("an email"),
                    user: Name::parse(user).expect("a name"),
                    admin,
                },
            )
            .await
            .expect("the admin key adds the entry");
    }

    async fn head(&self) -> u64 {
        self.store
            .chain_head(self.boot.tenant_id)
            .await
            .expect("a head")
            .expect("a chain")
            .seq
    }
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a readable body")
        .to_vec();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

fn pct(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn form(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(n, v)| format!("{}={}", pct(n), pct(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn post(path: &str, fields: &[(&str, &str)], cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::post(path)
        .header(header::CONTENT_TYPE, FORM)
        .header("sec-fetch-site", "same-origin");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    builder.body(Body::from(form(fields))).expect("a request")
}

fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::get(path);
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    builder.body(Body::empty()).expect("a request")
}

/// The value a `Set-Cookie` header gives `name`, and the whole header.
fn set_cookie(headers: &HeaderMap, name: &str) -> Option<(String, String)> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| {
            let value = v[name.len() + 1..]
                .split(';')
                .next()
                .unwrap_or("")
                .to_owned();
            (value, v.to_owned())
        })
}

fn query_param(location: &str, name: &str) -> Option<String> {
    let query = location.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (n, v) = pair.split_once('=')?;
        (n == name).then(|| {
            let bytes = v.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' {
                    out.push(u8::from_str_radix(&v[i + 1..i + 3], 16).expect("hex"));
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            String::from_utf8(out).expect("UTF-8")
        })
    })
}

fn b64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
        }
    }
    out
}

fn google_token(nonce: &str, subject: &str, email: &str, verified: bool) -> String {
    let claims = json!({
        "iss": "https://accounts.google.com",
        "aud": CLIENT_GOOGLE,
        "exp": 4_102_444_800_i64,
        "nonce": nonce,
        "sub": subject,
        "email": email,
        "email_verified": verified,
    });
    format!(
        "{}.{}.{}",
        b64url(br#"{"alg":"RS256"}"#),
        b64url(claims.to_string().as_bytes()),
        b64url(b"sig")
    )
}

/// A started sign-in: the provider's `Location` and the sealed cookie.
async fn start(rig: &Rig, provider: Provider) -> (String, String) {
    let (status, headers, _) = send(
        &rig.router,
        post("/web/sign-in", &[("provider", provider.as_str())], None),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = headers[header::LOCATION]
        .to_str()
        .expect("ASCII")
        .to_owned();
    let (sealed, whole) = set_cookie(&headers, SIGN_IN_COOKIE).expect("the sign-in cookie");
    for attribute in [
        "Path=/",
        "Secure",
        "HttpOnly",
        "SameSite=Lax",
        "Max-Age=600",
    ] {
        assert!(whole.contains(attribute), "{whole}");
    }
    (location, sealed)
}

/// The provider's redirect back, with the sealed cookie and the state.
async fn callback(
    rig: &Rig,
    provider: Provider,
    code: &str,
    state: &str,
    cookies: &str,
) -> (StatusCode, HeaderMap, String) {
    send(
        &rig.router,
        get(
            &format!(
                "/web/callback/{}?code={}&state={}",
                provider.as_str(),
                pct(code),
                pct(state)
            ),
            Some(cookies),
        ),
    )
    .await
}

/// A whole Google sign-in as `subject` for `email`; the session token.
async fn sign_in_google(
    rig: &Rig,
    subject: &str,
    email: &str,
) -> (StatusCode, Option<String>, String) {
    let (location, sealed) = start(rig, Provider::Google).await;
    let state = query_param(&location, "state").expect("a state");
    let nonce = query_param(&location, "nonce").expect("a nonce");
    rig.providers.answer(
        Provider::Google,
        Ok(ProviderAnswer::GoogleIdToken(google_token(
            &nonce, subject, email, true,
        ))),
    );
    let (status, headers, body) = callback(
        rig,
        Provider::Google,
        "the-code-4711",
        &state,
        &format!("{SIGN_IN_COOKIE}={sealed}"),
    )
    .await;
    (
        status,
        set_cookie(&headers, SESSION_COOKIE).map(|(v, _)| v),
        body,
    )
}

/// The CSRF token of the session `cookie` names, as its pages carry it.
fn csrf_for(cookie: &str) -> String {
    let token = cookie.split_once('=').expect("a session cookie").1;
    oml_app::domain::web::csrf_token(token)
}

#[tokio::test]
async fn the_lead_serves_exactly_web_routes() {
    let rig = rig().await;
    for &(method, path) in WEB_ROUTES {
        let path = path.replace("{provider}", "google");
        let request = Request::builder()
            .method(method)
            .uri(&path)
            .body(Body::empty())
            .expect("a request");
        let (status, _, body) = send(&rig.router, request).await;
        assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        assert!(
            status != StatusCode::NOT_FOUND || body.contains("access.not_found"),
            "{method} {path}"
        );
    }
    assert_eq!(
        WEB_ROUTES.len(),
        7,
        "a new route is a new decision amending ADR-0045; ADR-0068 d10 added seven, ADR-0070 d4 GET /web/sign-in, ADR-0070 d7 (b) moved the two JSON routes, the onboarding page with its poll and export, and the users page to oml-web, v0.7.1 deleted GET and POST /web/admin (ADR-0070, \"The old URLs deleted\"), and ADR-0097 d8 added POST /web/contest"
    );
    assert_eq!(USER_ACTIONS, ["sign_out"]);
    // An unknown provider in the path is an unknown page.
    let (status, _, _) = send(&rig.router, get("/web/callback/facebook", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Without the pages, or without oauth.issuer, every web route is an
    // unknown path.
    let store = MemStore::new();
    let off = state(&store, test_app(&store)).into_router();
    let no_issuer = state(&store, app(&store))
        .with_web(WebPages::new(
            vec![(Provider::GitHub, CLIENT_GITHUB.to_owned())],
            MemSignIn::new(),
        ))
        .into_router();
    for router in [off, no_issuer] {
        for &(method, path) in WEB_ROUTES {
            let request = Request::builder()
                .method(method)
                .uri(path.replace("{provider}", "github"))
                .body(Body::empty())
                .expect("a request");
            let (status, _, _) = send(&router, request).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
        }
    }
}

#[tokio::test]
async fn every_web_answer_carries_the_csp_no_store_and_no_script() {
    let rig = rig().await;
    let (status, headers, body) = send(&rig.router, get("/web", None)).await;
    assert_eq!(status, StatusCode::OK);
    let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(
        csp.starts_with("default-src 'none'; style-src 'sha256-"),
        "{csp}"
    );
    assert!(
        csp.contains("form-action 'self' https://accounts.google.com https://github.com;"),
        "{csp}"
    );
    assert!(
        csp.contains("frame-ancestors 'none'; base-uri 'none'"),
        "{csp}"
    );
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::REFERRER_POLICY], "same-origin");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(!body.contains("<script"), "no script on a page");
    assert!(body.contains("Sign in with Google") && body.contains("Sign in with GitHub"));
}

#[tokio::test]
async fn the_sign_in_start_redirects_with_s256_pkce_state_and_a_google_nonce_and_writes_no_row() {
    let rig = rig().await;
    let before = rig.head().await;
    let (location, _) = start(&rig, Provider::Google).await;
    assert!(location.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert_eq!(
        query_param(&location, "client_id").as_deref(),
        Some(CLIENT_GOOGLE)
    );
    assert_eq!(
        query_param(&location, "redirect_uri").as_deref(),
        Some("https://oml.example.com/web/callback/google")
    );
    assert_eq!(
        query_param(&location, "code_challenge_method").as_deref(),
        Some("S256")
    );
    assert_eq!(
        query_param(&location, "scope").as_deref(),
        Some("openid email")
    );
    assert_eq!(
        query_param(&location, "code_challenge").map(|c| c.len()),
        Some(43)
    );
    assert_eq!(query_param(&location, "state").map(|s| s.len()), Some(64));
    assert!(query_param(&location, "nonce").is_some());
    let (github, _) = start(&rig, Provider::GitHub).await;
    assert!(github.starts_with("https://github.com/login/oauth/authorize?"));
    assert_eq!(query_param(&github, "nonce"), None);
    assert_eq!(
        query_param(&github, "scope").as_deref(),
        Some("read:user user:email")
    );
    assert_eq!(rig.head().await, before, "a sign-in start journals nothing");
    assert_eq!(rig.providers.calls(), 0, "and calls no provider");
}

#[tokio::test]
async fn a_callback_without_the_sealed_state_makes_no_outbound_call() {
    let rig = rig().await;
    let (location, sealed) = start(&rig, Provider::Google).await;
    let state = query_param(&location, "state").expect("a state");
    let cookie = format!("{SIGN_IN_COOKIE}={sealed}");
    for (provider, state, cookies) in [
        // No cookie at all.
        (Provider::Google, state.as_str(), ""),
        // Another state.
        (Provider::Google, "0000", cookie.as_str()),
        // The Google sign-in's cookie on the GitHub callback.
        (Provider::GitHub, state.as_str(), cookie.as_str()),
        // A cookie that does not open.
        (
            Provider::Google,
            state.as_str(),
            "__Host-oml_signin=deadbeef",
        ),
    ] {
        let (status, headers, body) = callback(&rig, provider, "a-code", state, cookies).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert!(body.contains("auth.invalid"), "{body}");
        let (_, cleared) = set_cookie(&headers, SIGN_IN_COOKIE).expect("cleared");
        assert!(cleared.contains("Max-Age=0"), "{cleared}");
        assert!(set_cookie(&headers, SESSION_COOKIE).is_none());
    }
    assert_eq!(rig.providers.calls(), 0);
}

#[tokio::test]
async fn a_listed_verified_google_email_signs_in_and_sees_who_it_is() {
    let rig = rig().await;
    let before = rig.head().await;
    let (status, token, _) = sign_in_google(&rig, "sub-1", "Alice@Example.com").await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let token = token.expect("a session cookie");
    assert_eq!(token.len(), 64, "a 256-bit token, hex");
    let (provider, code, verifier, redirect) = rig.providers.last().expect("one exchange");
    assert_eq!(provider, Provider::Google);
    assert_eq!(code, "the-code-4711");
    assert_eq!(verifier.len(), 64);
    assert_eq!(redirect, "https://oml.example.com/web/callback/google");
    // The landing is the Keys view, which oml-web serves (ADR-0070 d7 (b)):
    // `oml-web/tests/web_pages.rs` holds that it lists the session keys.
    let (status, headers, _) = send(
        &rig.router,
        get("/web", Some(&format!("{SESSION_COOKIE}={token}"))),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[header::LOCATION], "/web/keys");
    // The first sign-in journals the session keys and the root, nothing
    // more; a second sign-in journals nothing.
    let after_first = rig.head().await;
    assert!(after_first > before);
    let (status, _, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        rig.head().await,
        after_first,
        "a later sign-in journals nothing"
    );
}

#[tokio::test]
async fn github_signs_in_only_the_primary_verified_email() {
    let rig = rig().await;
    for (emails, signs_in) in [
        (
            vec![
                GitHubEmail {
                    email: EMAIL.to_owned(),
                    primary: false,
                    verified: true,
                },
                GitHubEmail {
                    email: "other@example.com".to_owned(),
                    primary: true,
                    verified: true,
                },
            ],
            false,
        ),
        (
            vec![GitHubEmail {
                email: EMAIL.to_owned(),
                primary: true,
                verified: true,
            }],
            true,
        ),
    ] {
        let (location, sealed) = start(&rig, Provider::GitHub).await;
        let state = query_param(&location, "state").expect("a state");
        rig.providers.answer(
            Provider::GitHub,
            Ok(ProviderAnswer::GitHub {
                account_id: 77,
                emails,
            }),
        );
        let (status, headers, body) = callback(
            &rig,
            Provider::GitHub,
            "gh-code",
            &state,
            &format!("{SIGN_IN_COOKIE}={sealed}"),
        )
        .await;
        if signs_in {
            assert_eq!(status, StatusCode::SEE_OTHER, "{body}");
            assert!(set_cookie(&headers, SESSION_COOKIE).is_some());
        } else {
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert!(
                body.contains("not on the list"),
                "a secondary address does not sign in: {body}"
            );
        }
    }
}

#[tokio::test]
async fn a_google_token_with_email_verified_false_is_refused() {
    let rig = rig().await;
    let (location, sealed) = start(&rig, Provider::Google).await;
    let state = query_param(&location, "state").expect("a state");
    let nonce = query_param(&location, "nonce").expect("a nonce");
    rig.providers.answer(
        Provider::Google,
        Ok(ProviderAnswer::GoogleIdToken(google_token(
            &nonce, "sub-1", EMAIL, false,
        ))),
    );
    let (status, headers, body) = callback(
        &rig,
        Provider::Google,
        "c",
        &state,
        &format!("{SIGN_IN_COOKIE}={sealed}"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        body.contains("does not call this email address verified"),
        "{body}"
    );
    assert!(set_cookie(&headers, SESSION_COOKIE).is_none());
}

#[tokio::test]
async fn no_session_exists_before_the_callback_admits() {
    let rig = rig().await;
    // An address on no list: the provider answered, nothing is opened.
    let (status, token, body) = sign_in_google(&rig, "sub-9", "mallory@example.com").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("not on the list"), "{body}");
    assert_eq!(token, None);
    // A planted session cookie is no session: the sign-in page answers.
    let (status, _, page) = send(
        &rig.router,
        get(
            "/web",
            Some(&format!("{SESSION_COOKIE}={}", "a".repeat(64))),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Sign in with Google"));
    // A browser arriving with an old session leaves with only the new one.
    let (_, first, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    let first = first.expect("a session");
    let (location, sealed) = start(&rig, Provider::Google).await;
    let state = query_param(&location, "state").expect("a state");
    let nonce = query_param(&location, "nonce").expect("a nonce");
    rig.providers.answer(
        Provider::Google,
        Ok(ProviderAnswer::GoogleIdToken(google_token(
            &nonce, "sub-1", EMAIL, true,
        ))),
    );
    let (_, headers, _) = callback(
        &rig,
        Provider::Google,
        "c2",
        &state,
        &format!("{SIGN_IN_COOKIE}={sealed}; {SESSION_COOKIE}={first}"),
    )
    .await;
    let (second, _) = set_cookie(&headers, SESSION_COOKIE).expect("a new session");
    assert_ne!(second, first, "a fresh token, never the planted one");
    assert!(
        rig.app.web_session(&first).await.unwrap().is_none(),
        "the old row ended"
    );
    assert!(rig.app.web_session(&second).await.unwrap().is_some());
}

#[tokio::test]
async fn a_moved_account_is_refused_as_identity_changed() {
    let rig = rig().await;
    let (status, _, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, token, body) = sign_in_google(&rig, "sub-2", EMAIL).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("another account"), "{body}");
    assert_eq!(token, None);
    // The pin is per provider: a GitHub sign-in pins its own subject.
    let (location, sealed) = start(&rig, Provider::GitHub).await;
    let state = query_param(&location, "state").expect("a state");
    rig.providers.answer(
        Provider::GitHub,
        Ok(ProviderAnswer::GitHub {
            account_id: 5,
            emails: vec![GitHubEmail {
                email: EMAIL.to_owned(),
                primary: true,
                verified: true,
            }],
        }),
    );
    let (status, _, _) = callback(
        &rig,
        Provider::GitHub,
        "c",
        &state,
        &format!("{SIGN_IN_COOKIE}={sealed}"),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn removing_an_email_ends_its_sessions() {
    let rig = rig().await;
    let (_, token, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    let token = token.expect("a session");
    let (removed, _, _) = rig
        .app
        .remove_web_email(&rig.boot.admin_key.value, &Email::parse(EMAIL).unwrap())
        .await
        .expect("removed");
    assert_eq!(removed.user.as_str(), "alice");
    let (_, _, page) = send(
        &rig.router,
        get("/web", Some(&format!("{SESSION_COOKIE}={token}"))),
    )
    .await;
    assert!(page.contains("Sign in with Google"), "signed out: {page}");
    // Changing the entry's admin flag ends its sessions too. alice signed
    // in before, so the address comes back for a new person: one added for
    // alice would wait on her (the operator's decision of 2026-11-19).
    rig.allow(EMAIL, "alice-two", false).await;
    let (_, token, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    let token = token.expect("a session");
    rig.allow(EMAIL, "alice-two", true).await;
    assert!(rig.app.web_session(&token).await.unwrap().is_none());
}

/// The operator's decision of 2026-11-19 (ADR-0045 d2's note): an address
/// an admin adds for a person who signs in already signs in to nothing, with
/// the reason named and no session cookie, until that person accepts it
/// through the API from a session they already have; then it signs in as
/// them. A first address for a new person signs in at once.
#[tokio::test]
async fn an_email_an_admin_adds_for_a_person_who_signs_in_already_signs_in_only_once_that_person_accepts_it()
 {
    const ADDED: &str = "mallory@example.net";
    let rig = rig().await;
    let alice = signed_in(&rig, "sub-1", EMAIL).await;
    rig.allow(ADDED, "alice", false).await;
    let (status, token, body) = sign_in_google(&rig, "sub-9", ADDED).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("waits for its person to accept it"), "{body}");
    assert_eq!(token, None, "a pending email opens no session");

    // The admin key is no session, and a session of another person is not
    // alice's: both are refused, by name.
    let (status, refused) = as_admin(
        &rig,
        "/v2/web/emails/accept",
        "accept-0",
        json!({ "email": ADDED, "admin": false }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "session_only",
        "{refused}"
    );
    rig.allow("bob@example.com", "bob", false).await;
    let bob = signed_in(&rig, "sub-2", "bob@example.com").await;
    let (status, refused) = as_web(
        &rig,
        &bob,
        "web",
        "/v2/web/emails/accept",
        json!({ "email": ADDED, "admin": false }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "not_named_person",
        "{refused}"
    );

    let (status, accepted) = as_web(
        &rig,
        &alice,
        "web",
        "/v2/web/emails/accept",
        json!({ "email": ADDED, "admin": false }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["user"], "alice", "{accepted}");
    assert_eq!(accepted["pending"], false, "{accepted}");
    let (status, token, body) = sign_in_google(&rig, "sub-9", ADDED).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{body}");
    let token = token.expect("the accepted email opens a session");
    let session = rig
        .app
        .web_session(&token)
        .await
        .expect("a read")
        .expect("a live session");
    assert_eq!(session.user.as_str(), "alice");
}

#[tokio::test]
async fn a_post_without_the_csrf_token_journals_nothing() {
    let rig = rig().await;
    let (_, token, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    let cookie = format!("{SESSION_COOKIE}={}", token.expect("a session"));
    let before = rig.head().await;
    for fields in [
        vec![("action", "sign_out")],
        vec![
            ("action", "sign_out"),
            ("csrf_token", "0".repeat(64).as_str()),
        ],
    ] {
        let fields: Vec<(&str, &str)> = fields.iter().map(|(n, v)| (*n, *v)).collect();
        let (status, _, body) = send(&rig.router, post("/web", &fields, Some(&cookie))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body.contains("request.validation") && body.contains("csrf_token"),
            "{body}"
        );
    }
    assert_eq!(rig.head().await, before);
    // The session stands: a signed-in GET /web goes on to the Keys view.
    let (status, headers, _) = send(&rig.router, get("/web", Some(&cookie))).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[header::LOCATION], "/web/keys", "the session stands");
}

#[tokio::test]
async fn a_post_from_another_origin_is_refused_before_the_session_is_read() {
    let rig = rig().await;
    let (_, token, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    let cookie = format!("{SESSION_COOKIE}={}", token.expect("a session"));
    for (name, value) in [("sec-fetch-site", "cross-site"), ("origin", "null")] {
        for path in ["/web", "/web/sign-in"] {
            let request = Request::post(path)
                .header(header::CONTENT_TYPE, FORM)
                .header(name, value)
                .header(header::COOKIE, &cookie)
                .body(Body::from("action=sign_out"))
                .expect("a request");
            let (status, _, body) = send(&rig.router, request).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            assert!(body.contains("oauth.origin_refused"), "{body}");
        }
    }
}

/// The status `GET /v2/whoami` answers the session's `capacity` credential
/// as `oml-web` presents it: whether the credential still names a session.
async fn credential_status(rig: &Rig, cookie: &str, capacity: &str) -> StatusCode {
    let token = cookie.split_once('=').expect("a session cookie").1;
    let credential = oml_app::domain::web::capacity_credential(token, capacity);
    let request = Request::get("/v2/whoami")
        .header(header::AUTHORIZATION, format!("Bearer {credential}"))
        .header("oml-web-client", WEB_CLIENT_SECRET)
        .body(Body::empty())
        .expect("a request");
    send(&rig.router, request).await.0
}

/// The post the console's header sends (#327): the session row ends, so
/// its capacity credentials resolve to nothing at the API, and the cookie
/// is cleared with the attributes the sign-in set it with (ADR-0045 d5;
/// ADR-0070 d2).
#[tokio::test]
async fn sign_out_ends_the_session_and_clears_the_cookie() {
    let rig = rig().await;
    let (location, sealed) = start(&rig, Provider::Google).await;
    let state = query_param(&location, "state").expect("a state");
    let nonce = query_param(&location, "nonce").expect("a nonce");
    rig.providers.answer(
        Provider::Google,
        Ok(ProviderAnswer::GoogleIdToken(google_token(
            &nonce, "sub-1", EMAIL, true,
        ))),
    );
    let (status, headers, body) = callback(
        &rig,
        Provider::Google,
        "the-code-4711",
        &state,
        &format!("{SIGN_IN_COOKIE}={sealed}"),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{body}");
    let (token, set) = set_cookie(&headers, SESSION_COOKIE).expect("the session cookie");
    let cookie = format!("{SESSION_COOKIE}={token}");
    for capacity in ["web", "review"] {
        assert_eq!(
            credential_status(&rig, &cookie, capacity).await,
            StatusCode::OK,
            "{capacity}: live before the sign-out"
        );
    }
    let csrf = csrf_for(&cookie);
    let (status, headers, _) = send(
        &rig.router,
        post(
            "/web",
            &[("action", "sign_out"), ("csrf_token", &csrf)],
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers[header::LOCATION], "/web");
    let (value, cleared) = set_cookie(&headers, SESSION_COOKIE).expect("cleared");
    assert_eq!(value, "", "{cleared}");
    let attributes = |whole: &str| -> Vec<String> {
        whole
            .split("; ")
            .skip(1)
            .filter(|a| !a.starts_with("Max-Age="))
            .map(str::to_owned)
            .collect()
    };
    assert!(cleared.split("; ").any(|a| a == "Max-Age=0"), "{cleared}");
    assert_eq!(attributes(&cleared), attributes(&set));
    assert_eq!(
        attributes(&set),
        ["Path=/", "Secure", "HttpOnly", "SameSite=Lax"]
    );
    for capacity in ["web", "review"] {
        assert_eq!(
            credential_status(&rig, &cookie, capacity).await,
            StatusCode::UNAUTHORIZED,
            "{capacity}: the credential ended with the session"
        );
    }
    let (_, _, page) = send(&rig.router, get("/web", Some(&cookie))).await;
    assert!(page.contains("Sign in with Google"));
    // A POST after the session ended is session_expired on the sign-in page.
    let (status, _, body) = send(
        &rig.router,
        post(
            "/web",
            &[("action", "sign_out"), ("csrf_token", &csrf)],
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("session has ended"), "{body}");
}

/// The lead's own refusal page carries the sign-out control wherever the
/// cookie names a live session: an old `?view=` URL, and a form the act
/// refuses once it has read the session, one without the session's CSRF
/// token included, since the cookie names the session and the control's
/// token is that session's. A refusal answered before the session is read,
/// and the sign-in page a dead cookie gets, carry none (ADR-0070 d2;
/// ADR-0045 d5, d8; #327).
#[tokio::test]
async fn the_leads_refusal_page_draws_the_sign_out_control_for_a_live_session_and_for_no_one_else()
{
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let csrf = csrf_for(&cookie);
    let control = format!(
        r#"<form method="post" action="/web"><input type="hidden" name="action" value="sign_out"><input type="hidden" name="csrf_token" value="{csrf}"><button type="submit" class="linkish">Sign out</button></form></div></header>"#
    );
    let (status, _, page) = send(&rig.router, get("/web?view=keys", Some(&cookie))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{page}");
    assert!(page.contains(&control), "{page}");
    // It is drawn in the Personal bar, naming the person, with one link back
    // to the side's first page; a person without the admin capacity is
    // shown no switch (design notes row 25).
    assert!(page.contains(r#"<header class="top personal">"#), "{page}");
    assert!(
        page.contains(r#"<span class="name">alice</span>"#),
        "{page}"
    );
    assert!(
        page.contains(r#"<p><a href="/web/start">Back to Start</a></p>"#),
        "{page}"
    );
    assert!(!page.contains(r#"class="switch""#), "{page}");
    for fields in [
        vec![("action", "sign_out")],
        vec![("action", "sign_out"), ("csrf_token", "0000")],
        vec![("action", "issue_key"), ("csrf_token", csrf.as_str())],
        vec![
            ("action", "sign_out"),
            ("csrf_token", csrf.as_str()),
            ("next", "/web"),
        ],
    ] {
        let (status, _, page) = send(&rig.router, post("/web", &fields, Some(&cookie))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{fields:?}: {page}");
        assert!(page.contains(&control), "{fields:?}: {page}");
    }
    // Before the session is read: another origin's form, and an unknown
    // provider's callback.
    let request = Request::post("/web")
        .header(header::CONTENT_TYPE, FORM)
        .header("sec-fetch-site", "cross-site")
        .header(header::COOKIE, &cookie)
        .body(Body::from(form(&[
            ("action", "sign_out"),
            ("csrf_token", csrf.as_str()),
        ])))
        .expect("a request");
    let (status, _, page) = send(&rig.router, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{page}");
    assert!(!page.contains("sign_out"), "{page}");
    let (status, _, page) = send(&rig.router, get("/web/callback/nowhere", Some(&cookie))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{page}");
    assert!(!page.contains("sign_out"), "{page}");
    // The control as drawn ends the session, and a cookie that names none
    // gets the sign-in page, which draws no control.
    let (status, _, _) = send(
        &rig.router,
        post(
            "/web",
            &[("action", "sign_out"), ("csrf_token", &csrf)],
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, _, page) = send(
        &rig.router,
        post("/web", &[("action", "issue_key")], Some(&cookie)),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{page}");
    assert!(!page.contains("sign_out"), "{page}");
}

#[tokio::test]
async fn the_old_page_urls_and_acts_answer_not_found_or_refused_and_run_nothing() {
    // The 303s from the page URLs and acts of v0.6 are deleted in v0.7.1
    // (ADR-0070, "The old URLs deleted"): the old admin page URL is an
    // unknown path, an old `?view=` is a view the lead does not have, and an
    // old act is no action of `POST /web`, signed in or not, admin or not.
    let rig = rig().await;
    rig.allow("boss@example.com", "boss", true).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let admin = signed_in(&rig, "sub-boss", "boss@example.com").await;
    for who in [Some(cookie.as_str()), Some(admin.as_str()), None] {
        for path in ["/web/admin", "/web/admin?view=people"] {
            let (status, headers, _) = send(&rig.router, get(path, who)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "GET {path}");
            assert!(headers.get(header::LOCATION).is_none(), "GET {path}");
        }
    }
    let head = rig.head().await;
    let csrf = csrf_for(&admin);
    let request = Request::post("/web/admin")
        .header(header::CONTENT_TYPE, FORM)
        .header(header::COOKIE, &admin)
        .body(Body::from(form(&[
            ("action", "allow_email"),
            ("csrf_token", &csrf),
            ("email", "carol@example.com"),
        ])))
        .expect("a request");
    let (status, headers, _) = send(&rig.router, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "POST /web/admin");
    assert!(headers.get(header::LOCATION).is_none());
    for view in [
        "guardrails",
        "setup",
        "workspace",
        "memories",
        "review",
        "keys",
    ] {
        let path = format!("/web?view={view}");
        let (status, headers, body) = send(&rig.router, get(&path, Some(&admin))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert!(body.contains("access.not_found"), "{path}: {body}");
        assert!(headers.get(header::LOCATION).is_none(), "{path}");
    }
    for action in [
        "issue_key",
        "connect_key",
        "connect_code",
        "cut_off",
        "create_workspace",
        "workspace_mode",
        "review_next",
        "verdict",
    ] {
        let (status, headers, body) = act(&rig, &admin, "/web", &[("action", action)]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{action}: {body}");
        assert!(
            body.contains("request.validation") && body.contains("action"),
            "{action}: {body}"
        );
        assert!(headers.get(header::LOCATION).is_none(), "{action}");
    }
    assert_eq!(rig.head().await, head, "nothing journalled");
    // The onboarding and users pages are not the lead's at all.
    for path in [
        "/web/start",
        "/web/start/status",
        "/web/start/export",
        "/web/admin/users",
    ] {
        let (status, _, _) = send(&rig.router, get(path, Some(&admin))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn an_authorization_header_on_a_web_route_is_verb_ceiling() {
    let rig = rig().await;
    for &(method, path) in WEB_ROUTES {
        let request = Request::builder()
            .method(method)
            .uri(path.replace("{provider}", "google"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", rig.boot.admin_key.value),
            )
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, FORM)
            .body(Body::from("provider=google"))
            .expect("a request");
        let (status, _, body) = send(&rig.router, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
        assert!(
            body.contains("access.verb_ceiling") && body.contains("Authorization"),
            "{method} {path}: {body}"
        );
    }
    assert_eq!(rig.providers.calls(), 0);
}

#[tokio::test]
async fn a_session_cookie_on_the_api_is_auth_missing() {
    let rig = rig().await;
    let (_, token, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    let cookie = format!("{SESSION_COOKIE}={}", token.expect("a session"));
    let api = ROUTES
        .iter()
        .filter(|(_, path)| !["/healthz", "/readyz", "/v2/bootstrap/claim"].contains(path))
        .chain(&[("POST", "/mcp")]);
    for &(method, path) in api {
        let path = path
            .replace("{artifact_id}", "0b5f6c3e-5d0b-4d8f-9a5e-2f1d7c9e8a10")
            .replace("{key}", "root-admin")
            .replace("{connection_id}", "0b5f6c3e-5d0b-4d8f-9a5e-2f1d7c9e8a11")
            .replace("{crew}", "crew-a")
            .replace("{workspace}", "universe");
        let request = Request::builder()
            .method(method)
            .uri(&path)
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "k-1")
            .body(Body::from("{}"))
            .expect("a request");
        let (status, _, body) = send(&rig.router, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}: {body}");
        if path != "/mcp" {
            assert_eq!(
                serde_json::from_str::<Value>(&body).expect("JSON")["error"]["code"],
                "auth.missing",
                "{method} {path}"
            );
        }
    }
}

#[tokio::test]
async fn the_provider_cap_answers_limit_rate_and_the_metrics_listener_counts_failed_exchanges() {
    let rig = rig().await;
    for failure in [
        ProviderFailure::Busy,
        ProviderFailure::Refused("error_answer"),
    ] {
        let (location, sealed) = start(&rig, Provider::Google).await;
        let state = query_param(&location, "state").expect("a state");
        rig.providers.answer(Provider::Google, Err(failure));
        let (status, _, body) = callback(
            &rig,
            Provider::Google,
            "c",
            &state,
            &format!("{SIGN_IN_COOKIE}={sealed}"),
        )
        .await;
        match failure {
            ProviderFailure::Busy => {
                assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
                assert!(body.contains("limit.rate"));
            }
            ProviderFailure::Refused(_) => {
                assert_eq!(status, StatusCode::UNAUTHORIZED);
                assert!(body.contains("auth.invalid"));
            }
        }
    }
    let text = rig.traffic.metrics().encode();
    for expected in [
        r#"oml_web_exchanges_failed_total{provider="google",reason="busy"} 1"#,
        r#"oml_web_exchanges_failed_total{provider="google",reason="error_answer"} 1"#,
    ] {
        assert!(text.contains(expected), "no {expected} in:\n{text}");
    }
    assert!(!text.contains(r#"provider="github""#), "{text}");
    // /readyz names the providers and counts nothing (ADR-0054 d1).
    let (_, _, body) = send(&rig.router, get("/readyz", None)).await;
    let ready: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(ready["web"]["providers"], json!(["google", "github"]));
}

#[tokio::test]
async fn no_log_line_holds_a_code_state_cookie_or_email() {
    let rig = rig().await;
    let (guard, captured) = Captured::start();
    let (location, sealed) = start(&rig, Provider::Google).await;
    let state = query_param(&location, "state").expect("a state");
    let nonce = query_param(&location, "nonce").expect("a nonce");
    let challenge = query_param(&location, "code_challenge").expect("a challenge");
    rig.providers.answer(
        Provider::Google,
        Ok(ProviderAnswer::GoogleIdToken(google_token(
            &nonce,
            "sub-secret-42",
            EMAIL,
            true,
        ))),
    );
    let (status, headers, _) = callback(
        &rig,
        Provider::Google,
        "codezebra",
        &state,
        &format!("{SIGN_IN_COOKIE}={sealed}"),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (token, _) = set_cookie(&headers, SESSION_COOKIE).expect("a session");
    let cookie = format!("{SESSION_COOKIE}={token}");
    let csrf = csrf_for(&cookie);
    let _ = sign_in_google(&rig, "sub-other", "mallory@example.com").await;
    let (status, _, _) = send(
        &rig.router,
        post(
            "/web",
            &[("action", "sign_out"), ("csrf_token", &csrf)],
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    drop(guard);

    let text = captured.text();
    for (what, secret) in [
        ("the code", "codezebra"),
        ("the state", state.as_str()),
        ("the nonce", nonce.as_str()),
        ("the PKCE challenge", challenge.as_str()),
        ("the sealed sign-in cookie", sealed.as_str()),
        ("the session token", token.as_str()),
        ("the CSRF token", csrf.as_str()),
        ("an email", "example.com"),
        ("the provider subject", "sub-secret-42"),
    ] {
        assert!(!text.contains(secret), "{what} is in the log:\n{text}");
    }
    let signed: Vec<Value> = captured.events("web_sign_in");
    let outcomes: Vec<&str> = signed
        .iter()
        .filter_map(|l| l["outcome"].as_str())
        .collect();
    assert!(
        outcomes.contains(&"signed_in") && outcomes.contains(&"not_allowed"),
        "{outcomes:?}"
    );
    let admitted = signed
        .iter()
        .find(|l| l["outcome"] == "signed_in")
        .expect("one");
    assert_eq!(admitted["user"], "alice");
    assert_eq!(admitted["provider"], "google");
    assert!(admitted["request_id"].is_string());
    let lines = captured.events("http_request");
    let routes: Vec<&str> = lines.iter().filter_map(|l| l["route"].as_str()).collect();
    assert!(
        routes.contains(&"/web/callback/{provider}"),
        "the template: {routes:?}"
    );
    let sign_out = lines
        .iter()
        .find(|l| l["web_action"] == "sign_out")
        .expect("the sign-out line");
    assert_eq!(sign_out["credential"], "session");
    assert_eq!(sign_out["tenant_id"], rig.boot.tenant_id.to_string());
    let start_line = lines
        .iter()
        .find(|l| l["route"] == "/web/sign-in")
        .expect("the start line");
    assert_eq!(start_line["web_provider"], "google");
    assert!(
        start_line["credential"].is_null(),
        "no session before the callback"
    );
}

#[tokio::test]
async fn the_allowlist_routes_take_an_admin_key_and_the_email_only_in_a_body() {
    let rig = rig().await;
    let admin = format!("Bearer {}", rig.boot.admin_key.value);
    let writer = rig
        .app
        .issue_key(
            &rig.boot.admin_key.value,
            &IssueKeyRequest {
                profile: None,
                role: Role::Submitter,
                name: Name::parse("agent-7").expect("a name"),
                principal: "crew/agent-7".to_owned(),
                used_by: Some(UsedBy::Agent),
                default_workspace: None,
                crew: None,
                grants: vec![GrantRequest {
                    node: rig.boot.root_workspace_id.into(),
                    role: Role::Submitter,
                    deny: Vec::new(),
                    covers: Default::default(),
                    create: false,
                }],
                connect_code: false,
                user: None,
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: None,
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("a writer key");
    let json_post = |path: &str, auth: &str, body: Value| {
        Request::post(path)
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "k")
            .body(Body::from(body.to_string()))
            .expect("a request")
    };
    let (status, _, body) = send(
        &rig.router,
        json_post(
            "/v2/web/emails",
            &admin,
            json!({"email": "Bob@Example.com", "user": "bob", "admin": true}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"email": "bob@example.com", "user": "bob", "admin": true, "pending": false})
    );
    let (status, _, body) = send(
        &rig.router,
        json_post(
            "/v2/web/emails",
            &format!("Bearer {}", writer.value),
            json!({"email": "eve@example.com", "user": "eve", "admin": false}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.contains("access.verb_ceiling"));
    let (status, _, body) = send(
        &rig.router,
        Request::get("/v2/web/emails?limit=1")
            .header(header::AUTHORIZATION, &admin)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page: Value = serde_json::from_str(&body).unwrap();
    let cursor = page["next_cursor"]
        .as_str()
        .expect("a second page")
        .to_owned();
    assert!(
        !cursor.contains('@'),
        "the cursor is a digest, never an address"
    );
    let (_, _, body) = send(
        &rig.router,
        Request::get(format!("/v2/web/emails?limit=1&cursor={cursor}"))
            .header(header::AUTHORIZATION, &admin)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let second: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(second["items"].as_array().map(Vec::len), Some(1));
    assert_ne!(second["items"][0], page["items"][0]);
    let (status, _, body) = send(
        &rig.router,
        json_post(
            "/v2/web/emails/remove",
            &admin,
            json!({"email": "nobody@example.com"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // bob's is the last admin entry, kept on every surface (ADR-0097 d25,
    // d27 item 4), so another admin is added before it is removed.
    rig.allow(EMAIL, "alice", true).await;
    let (status, _, body) = send(
        &rig.router,
        json_post(
            "/v2/web/emails/remove",
            &admin,
            // Another admin person's entry: an act against an admin, which
            // requires a reason (ADR-0097 d8, d26).
            json!({"email": "BOB@example.com", "reason": "bob moved on"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(serde_json::from_str::<Value>(&body).unwrap()["journal_seq"].is_u64());
}

#[tokio::test]
async fn the_journal_holds_an_email_digest_and_never_the_address() {
    let rig = rig().await;
    rig.allow(EMAIL, "alice", true).await;
    // The last admin entry is kept (ADR-0097 d25), so a second admin first.
    rig.allow("ops@example.com", "ops", true).await;
    rig.app
        .remove_web_email_with_reason(
            &rig.boot.admin_key.value,
            &Email::parse(EMAIL).unwrap(),
            true,
            Some("alice moved on"),
        )
        .await
        .expect("removed");
    let events = rig
        .store
        .events_range(rig.boot.tenant_id, 1, 100)
        .await
        .expect("the chain");
    let digest = Email::parse(EMAIL).unwrap().digest().to_prefixed();
    // alice's address's events; the second admin's entry has its own.
    let web: Vec<_> = events
        .iter()
        .filter(|e| {
            e.envelope.event_type.starts_with("web.")
                && e.envelope.payload["email_digest"] == digest.as_str()
        })
        .collect();
    let types: Vec<&str> = web.iter().map(|e| e.envelope.event_type.as_str()).collect();
    assert_eq!(
        types,
        [
            "web.email_allowed",
            "web.email_changed",
            "web.email_removed"
        ]
    );
    for event in &web {
        assert_eq!(event.envelope.payload["email_digest"], digest.as_str());
        assert_eq!(event.envelope.payload["user"], "alice");
        assert_eq!(
            event.envelope.api_key_id,
            Some(rig.boot.admin_key.key_id),
            "the admin key acts"
        );
    }
    for event in &events {
        assert!(
            !event.envelope.payload.to_string().contains("example.com"),
            "{}",
            event.envelope.event_type
        );
    }
    // An entry asked again exactly as it stands journals nothing.
    rig.allow(EMAIL, "alice", false).await;
    let head = rig.head().await;
    rig.allow(EMAIL, "alice", false).await;
    assert_eq!(rig.head().await, head);
}

// ---------------------------------------------------------------------------
// W3 and W4: session keys, the user page, the admin page, the admin read
// ---------------------------------------------------------------------------

/// A signed-in browser: its cookie header.
async fn signed_in(rig: &Rig, subject: &str, email: &str) -> String {
    let (status, token, body) = sign_in_google(rig, subject, email).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{body}");
    format!("{SESSION_COOKIE}={}", token.expect("a session"))
}

/// A page act with the CSRF token read off the page first.
async fn act(
    rig: &Rig,
    cookie: &str,
    path: &str,
    fields: &[(&str, &str)],
) -> (StatusCode, HeaderMap, String) {
    let csrf = csrf_for(cookie);
    let mut all: Vec<(&str, &str)> = vec![("csrf_token", &csrf)];
    all.extend_from_slice(fields);
    send(&rig.router, post(path, &all, Some(cookie))).await
}

async fn key_named(rig: &Rig, name: &str) -> oml_app::types::KeyRecord {
    let id = rig
        .store
        .resolve_name(
            rig.boot.tenant_id,
            oml_app::domain::name::NamedKind::Key,
            &Name::parse(name).expect("a name"),
        )
        .await
        .expect("a lookup")
        .unwrap_or_else(|| panic!("no key {name}"));
    rig.store
        .key(rig.boot.tenant_id, id)
        .await
        .expect("a read")
        .expect("the key")
}

/// The web client secret the lead is configured with, which `oml-web`
/// presents beside a session's capacity credential (ADR-0070 d2).
const WEB_CLIENT_SECRET: &str = "lead-web-client-secret-0123456789";

/// A call to the API as `oml-web` makes it for the session `cookie` names:
/// the capacity's credential, the web client's identity, a fresh key.
async fn as_web(
    rig: &Rig,
    cookie: &str,
    capacity: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let token = cookie.split_once('=').expect("a session cookie").1;
    let credential = oml_app::domain::web::capacity_credential(token, capacity);
    let request = Request::post(path)
        .header(header::AUTHORIZATION, format!("Bearer {credential}"))
        .header("oml-web-client", WEB_CLIENT_SECRET)
        .header(header::CONTENT_TYPE, "application/json")
        .header("idempotency-key", idempotency_for(path, &body))
        .body(Body::from(body.to_string()))
        .expect("a request");
    let (status, _, answer) = send(&rig.router, request).await;
    (status, serde_json::from_str(&answer).unwrap_or(Value::Null))
}

/// The `Idempotency-Key` `as_web` sends: the same for the same path and
/// body, within the header's 256 characters.
fn idempotency_for(path: &str, body: &Value) -> String {
    use std::hash::{Hash, Hasher};
    let key = format!("k-{path}-{body}");
    if key.len() <= 256 {
        return key;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    format!("k-{path}-{:016x}", hasher.finish())
}

/// The person's own `<user>-<name>` writer key, issued through the API as
/// the Keys page, which `oml-web` serves, issues it: the card it shows,
/// `OML_API_KEY=<value>`.
async fn issued(rig: &Rig, cookie: &str, name: &str) -> String {
    let token = cookie.split_once('=').expect("a session cookie").1;
    let credential = oml_app::domain::web::capacity_credential(token, "web");
    let whoami = Request::get("/v2/whoami")
        .header(header::AUTHORIZATION, format!("Bearer {credential}"))
        .header("oml-web-client", WEB_CLIENT_SECRET)
        .body(Body::empty())
        .expect("a request");
    let (_, _, me) = send(&rig.router, whoami).await;
    let me: Value = serde_json::from_str(&me).expect("JSON");
    let user = me["user"]["name"].as_str().expect("a person").to_owned();
    let (status, key) = as_web(
        rig,
        cookie,
        "web",
        "/v2/keys",
        json!({"name": format!("{user}-{name}"), "role": "contributor", "connect_code": false}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{key}");
    format!("OML_API_KEY={}\n", key["value"].as_str().expect("a value"))
}

fn value_of(page: &str) -> String {
    let at = page.find("OML_API_KEY=").expect("a key value") + "OML_API_KEY=".len();
    page[at..at + page[at..].find(['<', '\n']).expect("an end")].to_owned()
}

async fn agent_writes(rig: &Rig, value: &str, body: &str) -> uuid::Uuid {
    agent_writes_in(rig, value, None, body).await
}

/// The same write into `workspace`; `None` is the key's default workspace.
async fn agent_writes_in(
    rig: &Rig,
    value: &str,
    workspace: Option<&str>,
    body: &str,
) -> uuid::Uuid {
    rig.app
        .submit_memory(
            value,
            &oml_app::types::SubmitRequest {
                on_similar: Default::default(),
                anchor: None,
                origin: None,
                idempotency_key: format!("k-{body}"),
                claim_key: None,
                verb: Some(oml_app::types::SubmitVerb::Remember),
                kind: oml_app::domain::MemoryKind::Memory,
                body: body.to_owned(),
                workspace: workspace
                    .map(|w| oml_app::domain::name::Reference::parse(w).expect("a reference")),
                derives_from: Vec::new(),
                severity: None,
                rule: None,
                kind_fields: None,
                valid_from: None,
                valid_until: None,
                format: None,
                title: None,
            },
        )
        .await
        .expect("the agent writes")
        .receipt
        .memory_id
}

#[tokio::test]
async fn the_first_sign_in_creates_the_users_root_and_web_key() {
    let rig = rig().await;
    let _ = signed_in(&rig, "sub-1", EMAIL).await;
    let web = key_named(&rig, "alice-web").await;
    assert_eq!(web.credential.as_str(), "session");
    assert_eq!(web.session_user.as_ref().map(Name::as_str), Some("alice"));
    let root = web.user.expect("a user key");
    let workspace = rig
        .store
        .workspace(rig.boot.tenant_id, root)
        .await
        .unwrap()
        .expect("the root");
    assert!(workspace.user_root);
    assert_eq!(workspace.name.as_str(), "alice");
    assert_eq!(web.used_by, UsedBy::Person);
    assert_eq!(
        web.principal, "alice-web",
        "a session key's principal is its name"
    );
}

#[tokio::test]
async fn the_first_sign_in_issues_a_review_key_on_the_users_root() {
    let rig = rig().await;
    let _ = signed_in(&rig, "sub-1", EMAIL).await;
    let review = key_named(&rig, "alice-review").await;
    assert_eq!(review.role, Role::Reviewer);
    assert_eq!(review.user, None, "a tenant key");
    assert_eq!(review.credential.as_str(), "session");
    let access = rig
        .store
        .key_access(rig.boot.tenant_id, review.key_id)
        .await
        .unwrap()
        .expect("its access");
    let root = key_named(&rig, "alice-web").await.user.unwrap();
    let roles: Vec<Role> = access
        .grants
        .iter()
        .filter(|g| g.grant.node == root)
        .map(|g| g.grant.role)
        .collect();
    assert_eq!(roles, [Role::Reviewer, Role::Reader]);
    assert!(
        rig.store
            .resolve_name(
                rig.boot.tenant_id,
                oml_app::domain::name::NamedKind::Key,
                &Name::parse("alice-admin").unwrap()
            )
            .await
            .unwrap()
            .is_none(),
        "no admin key for a non-admin entry"
    );
}

#[tokio::test]
async fn a_session_key_has_no_value_and_no_connect_code() {
    let rig = rig().await;
    let _ = signed_in(&rig, "sub-1", EMAIL).await;
    let web = key_named(&rig, "alice-web").await;
    assert_eq!(web.key_hash, None, "no value, so no hash");
    let refused = rig
        .app
        .mint_connect_code(
            &rig.boot.admin_key.value,
            oml_app::domain::name::Reference::Name(Name::parse("alice-web").unwrap()),
        )
        .await
        .expect_err("a session key holds no connection");
    assert!(format!("{refused:?}").contains("SessionKey"), "{refused:?}");
}

/// A person's own issuance sets the key's expiry and nothing else of its
/// limits: `POST /v2/keys` as `<user>-web` with `expiry` issues a key that
/// carries the date, under the rule of every issuance, so a bare date or an
/// instant that is not later than the server's clock is `request.validation`
/// naming `/expiry`; a `requests_per_minute` outside 1 to 1,000,000 is
/// `request.validation` naming the member (ADR-0096 d2). A refusal
/// journals nothing and issues no key. Changing
/// or clearing the date afterwards stays with the admin key role: the
/// person's session key is refused the limits route (ADR-0079 d1, d5, the
/// operator's answer 3; ADR-0045 d9).
#[tokio::test]
async fn a_persons_own_issuance_takes_an_expiry_and_refuses_a_rate_out_of_bound() {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let head = rig.head().await;
    for (member, value) in [
        ("requests_per_minute", json!(0)),
        ("requests_per_minute", json!(1_000_001)),
        ("expiry", json!("2999-01-01")),
        ("expiry", json!("2999-01-01T00:00:00")),
        ("expiry", json!("2000-01-01T00:00:00Z")),
    ] {
        let mut body =
            json!({"name": "alice-laptop", "role": "contributor", "connect_code": false});
        body[member] = value.clone();
        let (status, answer) = as_web(&rig, &cookie, "web", "/v2/keys", body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{member} {value}: {answer}"
        );
        assert_eq!(answer["error"]["code"], "request.validation", "{answer}");
        assert_eq!(
            answer["error"]["details"]["field"],
            format!("/{member}"),
            "{value}: {answer}"
        );
    }
    assert_eq!(rig.head().await, head, "nothing journalled");
    let named = rig
        .store
        .resolve_name(
            rig.boot.tenant_id,
            oml_app::domain::name::NamedKind::Key,
            &Name::parse("alice-laptop").expect("a name"),
        )
        .await
        .expect("a lookup");
    assert_eq!(named, None, "no key was issued");

    // With a date later than now the key is issued and carries it, for a
    // key with a value and for a connector key alike.
    for (name, connect_code) in [("alice-laptop", false), ("alice-phone", true)] {
        let (status, key) = as_web(
            &rig,
            &cookie,
            "web",
            "/v2/keys",
            json!({
                "name": name,
                "role": "contributor",
                "connect_code": connect_code,
                "expiry": "2999-01-01T00:00:00+01:00",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{name}: {key}");
        assert_eq!(key["expiry"], "2998-12-31T23:00:00.000000Z", "{key}");
        assert_eq!(key["requests_per_minute"], Value::Null, "{key}");
        let record = key_named(&rig, name).await;
        assert_eq!(
            (
                record.expiry.as_ref().map(|at| at.as_str().to_owned()),
                record.requests_per_minute
            ),
            (Some("2998-12-31T23:00:00.000000Z".to_owned()), None),
            "{name}"
        );
    }

    // The date is the admin key role's to change: the person's session key
    // is refused, whether it moves the date or clears it, and the date stays.
    let head = rig.head().await;
    for change in [
        json!({"expiry": null}),
        json!({"expiry": "3000-01-01T00:00:00Z"}),
    ] {
        let (status, answer) = as_web(
            &rig,
            &cookie,
            "web",
            "/v2/keys/alice-laptop/limits",
            change.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{change}: {answer}");
        assert_eq!(answer["error"]["code"], "access.verb_ceiling", "{answer}");
    }
    assert_eq!(rig.head().await, head, "nothing journalled");
    let record = key_named(&rig, "alice-laptop").await;
    assert_eq!(
        record.expiry.as_ref().map(|at| at.as_str()),
        Some("2998-12-31T23:00:00.000000Z")
    );

    // An issuance without a date is still the person's to make, and its
    // key does not expire.
    let _ = issued(&rig, &cookie, "tablet").await;
    let key = key_named(&rig, "alice-tablet").await;
    assert_eq!((key.expiry, key.requests_per_minute), (None, None));
}

#[tokio::test]
async fn the_admin_read_serves_text_and_attribution_and_journals_the_read() {
    let rig = rig().await;
    // The admin read needs a person-linked admin key (ADR-0097 d16).
    support::admin_counts(&rig.app, &rig.boot.admin_key.value).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let page = issued(&rig, &cookie, "laptop").await;
    let value = value_of(&page);
    let memory = agent_writes(&rig, &value, "zebra crossing secret").await;
    let admin = format!("Bearer {}", rig.boot.admin_key.value);
    let post = |path: &str, body: Value| {
        Request::post(path)
            .header(header::AUTHORIZATION, &admin)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    // Without an open investigation the read is refused, naming the field
    // (ADR-0089 d10).
    let (status, _, body) = send(
        &rig.router,
        post(
            "/v2/admin/memories/search",
            json!({"query": "zebra", "state": "held"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let refused: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(refused["error"]["code"], "admin.investigation_required");
    assert_eq!(refused["error"]["details"]["field"], "/investigation");
    let (status, _, body) = send(
        &rig.router,
        post(
            "/v2/admin/investigations",
            json!({"reason": "who wrote the zebra claim"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let opened: Value = serde_json::from_str(&body).unwrap();
    let inv = opened["investigation_id"].as_str().unwrap().to_owned();
    let (status, _, body) = send(
        &rig.router,
        post(
            "/v2/admin/memories/search",
            json!({"query": "zebra", "state": "held", "investigation": inv}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let found: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(found["items"][0]["text"], "zebra crossing secret");
    assert_eq!(found["items"][0]["key"], "alice-laptop");
    assert_eq!(found["items"][0]["user"], "alice");
    let (status, _, body) = send(
        &rig.router,
        Request::get(format!("/v2/admin/memories/{memory}"))
            .header(header::AUTHORIZATION, &admin)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _, body) = send(
        &rig.router,
        Request::get(format!("/v2/admin/memories/{memory}?investigation={inv}"))
            .header(header::AUTHORIZATION, &admin)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let read: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(read["state"], "held");
    assert!(read["plaintext_digest"].is_string() && read["verdicts"].is_array());
    let events = rig
        .store
        .events_range(rig.boot.tenant_id, 1, 500)
        .await
        .unwrap();
    let reads: Vec<_> = events
        .iter()
        .filter(|e| e.envelope.event_type == "memory.admin_read")
        .collect();
    assert_eq!(reads.len(), 2, "one event per answer");
    assert_eq!(
        reads[1].envelope.payload["artifact_ids"],
        json!([memory.to_string()])
    );
    assert!(reads[0].envelope.payload["query_digest"].is_string());
    for e in &reads {
        assert_eq!(e.envelope.payload["investigation_id"], json!(inv));
    }
    for e in &reads {
        assert!(
            !e.envelope.payload.to_string().contains("zebra"),
            "never the text or query"
        );
    }
    // Every other role is refused; an admin key still recalls nothing.
    let (status, _, _) = send(
        &rig.router,
        Request::get(format!("/v2/admin/memories/{memory}"))
            .header(header::AUTHORIZATION, format!("Bearer {value}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let refused = rig
        .app
        .recall(
            rig.boot.admin_key.value.as_str(),
            &oml_app::types::RecallRequest {
                sources: None,
                timings: false,
                anchor: oml_app::types::AnchorFilter::default(),
                query: "zebra".to_owned(),
                k: 5,
                workspace: None,
                kinds: oml_app::types::HIT_KINDS.to_vec(),
                include_text: true,
                include_unreviewed: Some(false),
                max_tokens: None,
                search: None,
                match_mode: oml_app::search::MatchMode::Any,
                include_expired: false,
                now: None,
                as_of: None,
            },
        )
        .await
        .expect_err("an admin key still recalls nothing");
    assert!(
        format!("{refused:?}").contains("VerbCeiling"),
        "{refused:?}"
    );
}

// ---------------------------------------------------------------------------
// Guardrails on the pages (ADR-0037 d17, d18 Q5; build step S6)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_sign_in_form_that_repeats_a_field_is_refused() {
    let rig = rig().await;
    for fields in [
        [("provider", "google"), ("provider", "github")],
        [("next", "/web"), ("next", "/web/admin")],
    ] {
        let mut all = fields.to_vec();
        if all[0].0 == "next" {
            all.push(("provider", "google"));
        }
        let (status, _, page) = send(&rig.router, post("/web/sign-in", &all, None)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{fields:?}: {page}");
    }
}

/// The `next` field the sign-in page's provider forms carry.
fn next_field(page: &str) -> Option<String> {
    let marker = r#"name="next" value=""#;
    let start = page.find(marker)? + marker.len();
    Some(page[start..start + page[start..].find('"')?].replace("&amp;", "&"))
}

#[tokio::test]
async fn a_next_outside_web_or_naming_another_origin_returns_to_web() {
    // ADR-0070 d4: a same-origin relative path under /web, with no `//`,
    // `\`, `@` or scheme, checked again after one more percent-decoding.
    let rig = rig().await;
    for (sent, kept) in [
        ("/web?view=guardrails", "/web?view=guardrails"),
        ("/web/admin", "/web/admin"),
        ("/web", "/web"),
        ("//evil.example/web", "/web"),
        ("https://evil.example/web", "/web"),
        ("/web//evil.example", "/web"),
        ("/web\\evil.example", "/web"),
        ("/web@evil.example", "/web"),
        ("/web/%2F%2Fevil.example", "/web"),
        ("/web/%5Cevil.example", "/web"),
        ("/webfoo", "/web"),
        ("/v2/keys", "/web"),
        ("/web:evil", "/web"),
        ("", "/web"),
    ] {
        let (status, _, page) = send(
            &rig.router,
            get(&format!("/web/sign-in?next={}", pct(sent)), None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{sent}: {page}");
        assert!(page.contains("Sign in with Google"), "{sent}: {page}");
        assert_eq!(next_field(&page).as_deref(), Some(kept), "{sent}");
    }
    // No next at all is /web.
    let (_, _, page) = send(&rig.router, get("/web/sign-in", None)).await;
    assert_eq!(next_field(&page).as_deref(), Some("/web"));
}

#[tokio::test]
async fn a_sign_in_returns_to_its_next_on_the_public_origin() {
    let rig = rig().await;
    // A person with an agent key, so onboarding does not take the landing.
    let (cookie, _) = person_with_agent(&rig, "sub-1", EMAIL).await;
    // Signed in already: /web/sign-in sends the browser straight on.
    let (status, headers, _) = send(
        &rig.router,
        get(
            &format!("/web/sign-in?next={}", pct("/web?view=guardrails")),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers[header::LOCATION],
        format!("{ISSUER}/web?view=guardrails").as_str()
    );
    // A whole sign-in started with next lands on it, built from the
    // configured origin and never from a request header.
    let (status, headers, _) = send(
        &rig.router,
        post(
            "/web/sign-in",
            &[("provider", "google"), ("next", "/web?view=guardrails")],
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = headers[header::LOCATION]
        .to_str()
        .expect("ASCII")
        .to_owned();
    let (sealed, _) = set_cookie(&headers, SIGN_IN_COOKIE).expect("the sign-in cookie");
    let state = query_param(&location, "state").expect("a state");
    let nonce = query_param(&location, "nonce").expect("a nonce");
    rig.providers.answer(
        Provider::Google,
        Ok(ProviderAnswer::GoogleIdToken(google_token(
            &nonce, "sub-1", EMAIL, true,
        ))),
    );
    let (status, headers, _) = send(
        &rig.router,
        Request::get(format!("/web/callback/google?code=c&state={}", pct(&state)))
            .header(header::COOKIE, format!("{SIGN_IN_COOKIE}={sealed}"))
            .header(header::HOST, "evil.example")
            .header("x-forwarded-host", "evil.example")
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers[header::LOCATION],
        format!("{ISSUER}/web?view=guardrails").as_str()
    );
    // A next that fails the rule is dropped to /web at the callback too.
    let (status, headers, _) = send(
        &rig.router,
        post(
            "/web/sign-in",
            &[("provider", "google"), ("next", "//evil.example/web")],
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = headers[header::LOCATION]
        .to_str()
        .expect("ASCII")
        .to_owned();
    let (sealed, _) = set_cookie(&headers, SIGN_IN_COOKIE).expect("the sign-in cookie");
    let state = query_param(&location, "state").expect("a state");
    let nonce = query_param(&location, "nonce").expect("a nonce");
    rig.providers.answer(
        Provider::Google,
        Ok(ProviderAnswer::GoogleIdToken(google_token(
            &nonce, "sub-1", EMAIL, true,
        ))),
    );
    let (_, headers, _) = callback(
        &rig,
        Provider::Google,
        "c2",
        &state,
        &format!("{SIGN_IN_COOKIE}={sealed}"),
    )
    .await;
    assert_eq!(headers[header::LOCATION], "/web");
}

/// A signed-in person with a writer agent key; the cookie and the value.
async fn person_with_agent(rig: &Rig, subject: &str, email: &str) -> (String, String) {
    let cookie = signed_in(rig, subject, email).await;
    let page = issued(rig, &cookie, "laptop").await;
    (cookie, value_of(&page))
}

// ---------------------------------------------------------------------------
// #266: a chain conflict after a disable's first commit never journals it twice
// ---------------------------------------------------------------------------

/// A call to the API with the tenant's admin key, as `oml admin` makes it.
async fn as_admin(rig: &Rig, path: &str, idem: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::post(path)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", rig.boot.admin_key.value),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .header("idempotency-key", idem)
        .body(Body::from(body.to_string()))
        .expect("a request");
    let (status, _, answer) = send(&rig.router, request).await;
    (status, serde_json::from_str(&answer).unwrap_or(Value::Null))
}

/// The tenant's events of `event_type`, oldest first.
async fn journalled(rig: &Rig, event_type: &str) -> Vec<u64> {
    rig.store
        .events_range(rig.boot.tenant_id, 1, 1000)
        .await
        .expect("the chain")
        .iter()
        .filter(|e| e.envelope.event_type == event_type)
        .map(|e| e.envelope.seq)
        .collect()
}

/// A chain-head conflict as a concurrent writer causes it.
fn lost_race() -> oml_app::ports::StoreError {
    oml_app::ports::StoreError::SeqConflict {
        expected_seq: 0,
        found_seq: 0,
    }
}

/// alice signed in, with two writer keys of her own to cut off.
async fn alice_with_two_keys(rig: &Rig) -> String {
    let cookie = signed_in(rig, "sub-1", EMAIL).await;
    let _ = issued(rig, &cookie, "laptop").await;
    let _ = issued(rig, &cookie, "phone").await;
    cookie
}

#[tokio::test]
async fn a_disable_whose_key_denial_loses_the_chain_race_journals_web_user_disabled_once() {
    let rig = rig().await;
    let _ = alice_with_two_keys(&rig).await;
    rig.store
        .refuse_next_commit_of(oml_app::domain::event_types::KEY_DENIED, lost_race());
    let (status, done) =
        as_admin(&rig, "/v2/web/users/alice/disable", "disable-1", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    let disabled = journalled(&rig, oml_app::domain::event_types::WEB_USER_DISABLED).await;
    assert_eq!(disabled.len(), 1, "journalled once: {disabled:?}");
    assert_eq!(done["journal_seq"], disabled[0], "{done}");
    assert_eq!(done["keys_cut_off"], 2, "{done}");
    assert_eq!(
        journalled(&rig, oml_app::domain::event_types::KEY_DENIED)
            .await
            .len(),
        2,
        "each key denied once"
    );
}

#[tokio::test]
async fn a_close_whose_closing_commit_loses_the_chain_race_journals_each_event_once() {
    let rig = rig().await;
    let cookie = alice_with_two_keys(&rig).await;
    let (status, asked) =
        as_web(&rig, &cookie, "web", "/v2/web/deletion-requests", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    rig.store.refuse_next_commit_of(
        oml_app::domain::event_types::WEB_DELETION_CLOSED,
        lost_race(),
    );
    let (status, done) = as_admin(
        &rig,
        "/v2/web/users/alice/deletion/close",
        "close-1",
        json!({ "outcome": "deleted" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    use oml_app::domain::event_types::{KEY_DENIED, WEB_DELETION_CLOSED, WEB_USER_DISABLED};
    assert_eq!(
        journalled(&rig, WEB_USER_DISABLED).await.len(),
        1,
        "disabled once"
    );
    assert_eq!(
        journalled(&rig, KEY_DENIED).await.len(),
        2,
        "each key denied once"
    );
    let closed = journalled(&rig, WEB_DELETION_CLOSED).await;
    assert_eq!(closed.len(), 1, "closed once");
    assert_eq!(done["journal_seq"], closed[0], "{done}");
}

/// An admin key of the tenant whose row names alice's root, as only a
/// direct row edit makes one (no verb issues an admin key under a user
/// root): the fixture of #277.
async fn stray_admin_under_alice(rig: &Rig) -> uuid::Uuid {
    // Its person is an admin person, as an admin key's must be (ADR-0097
    // d21); the row edit below is what points it at alice's root.
    rig.allow("operator-2@example.com", "operator-2", true)
        .await;
    let entry = {
        use oml_app::ports::WebStore as _;
        rig.store
            .web_entry_by_email(&Email::parse("operator-2@example.com").unwrap().digest())
            .await
            .expect("a read")
            .expect("the entry")
    };
    rig.app
        .web_ensure_keys(&entry)
        .await
        .expect("operator-2's root and keys");
    let stray = rig
        .app
        .issue_key(
            &rig.boot.admin_key.value,
            &IssueKeyRequest {
                profile: None,
                role: Role::Admin,
                name: Name::parse("stray-admin").expect("a name"),
                principal: "operator-2".to_owned(),
                used_by: Some(UsedBy::Person),
                default_workspace: None,
                crew: None,
                grants: Vec::new(),
                connect_code: false,
                user: None,
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: Some(Name::parse("operator-2").expect("a name")),
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("an admin key");
    let root = key_named(rig, "alice-web")
        .await
        .user
        .expect("alice's root");
    rig.store
        .set_key_user(rig.boot.tenant_id, stray.key_id, Some(root));
    stray.key_id
}

/// Whether `key_id` carries a denial on any node.
async fn denied(rig: &Rig, key_id: uuid::Uuid) -> bool {
    rig.store
        .key_access(rig.boot.tenant_id, key_id)
        .await
        .expect("the key's access")
        .is_some_and(|a| !a.denials.is_empty())
}

/// An admin key whose row names the person's root is a corrupt row, not a
/// key the person holds, and no denial can cut it off: the disable refuses
/// before its first commit with `workspace.admin_key_under_root`, naming the
/// key, journals nothing and denies no key, the stray one included; once
/// the row is repaired the disable cuts off the person's keys (ADR-0068 d8,
/// d11; #277).
#[tokio::test]
async fn a_disable_is_refused_by_name_while_an_admin_key_names_the_persons_root_and_journals_nothing()
 {
    use oml_app::domain::event_types::{KEY_DENIED, WEB_USER_DISABLED};
    let rig = rig().await;
    let _ = alice_with_two_keys(&rig).await;
    let stray = stray_admin_under_alice(&rig).await;
    let (status, refused) = as_admin(
        &rig,
        "/v2/web/users/alice/disable",
        "disable-stray",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"]["code"], "workspace.admin_key_under_root",
        "{refused}"
    );
    assert_eq!(
        refused["error"]["details"]["key"], "stray-admin",
        "{refused}"
    );
    assert_eq!(refused["error"]["details"]["user"], "alice", "{refused}");
    assert!(journalled(&rig, WEB_USER_DISABLED).await.is_empty());
    assert!(journalled(&rig, KEY_DENIED).await.is_empty());
    assert!(!denied(&rig, stray).await, "the stray key is not denied");
    rig.store.set_key_user(rig.boot.tenant_id, stray, None);
    let (status, done) = as_admin(
        &rig,
        "/v2/web/users/alice/disable",
        "disable-repaired",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["keys_cut_off"], 2, "{done}");
    assert_eq!(journalled(&rig, WEB_USER_DISABLED).await.len(), 1);
    assert_eq!(journalled(&rig, KEY_DENIED).await.len(), 2);
    assert!(
        !denied(&rig, stray).await,
        "the repaired key is not alice's"
    );
}

/// A deletion close disables the person first, so it is refused the same
/// way and closes nothing while an admin key names the root (ADR-0068 d6,
/// d8; #277).
#[tokio::test]
async fn a_deletion_close_is_refused_by_name_while_an_admin_key_names_the_persons_root() {
    use oml_app::domain::event_types::{WEB_DELETION_CLOSED, WEB_USER_DISABLED};
    let rig = rig().await;
    let cookie = alice_with_two_keys(&rig).await;
    let (status, asked) =
        as_web(&rig, &cookie, "web", "/v2/web/deletion-requests", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    let _ = stray_admin_under_alice(&rig).await;
    let (status, refused) = as_admin(
        &rig,
        "/v2/web/users/alice/deletion/close",
        "close-stray",
        json!({ "outcome": "deleted" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"]["code"], "workspace.admin_key_under_root",
        "{refused}"
    );
    assert!(journalled(&rig, WEB_USER_DISABLED).await.is_empty());
    assert!(journalled(&rig, WEB_DELETION_CLOSED).await.is_empty());
}

/// A key gone between the disable's listing and its denial (`NotFound`)
/// is skipped: every other key is cut off, `web.user_disabled` is
/// journalled once, the answer counts only the keys cut off, and a
/// resubmission under the same key replays it (ADR-0068 d8; #266, #277).
#[tokio::test]
async fn a_disable_skips_a_key_gone_since_the_listing_and_cuts_off_the_rest() {
    use oml_app::domain::event_types::{KEY_DENIED, WEB_USER_DISABLED};
    let rig = rig().await;
    let _ = alice_with_two_keys(&rig).await;
    let gone = key_named(&rig, "alice-laptop").await.key_id;
    let kept = key_named(&rig, "alice-phone").await.key_id;
    rig.store.vanish_key(gone);
    let (status, done) = as_admin(
        &rig,
        "/v2/web/users/alice/disable",
        "disable-gone",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["keys_cut_off"], 1, "{done}");
    assert_eq!(journalled(&rig, WEB_USER_DISABLED).await.len(), 1);
    assert_eq!(journalled(&rig, KEY_DENIED).await.len(), 1);
    assert!(denied(&rig, kept).await, "the listed key is cut off");
    assert!(!denied(&rig, gone).await, "the gone key is skipped");
    let (status, again) = as_admin(
        &rig,
        "/v2/web/users/alice/disable",
        "disable-gone",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, done, "the resubmission replays");
    assert_eq!(journalled(&rig, WEB_USER_DISABLED).await.len(), 1);
}

/// `GET /v2/web/users` names, per person, each live admin key whose row
/// names their root, which `oml doctor` warns about (ADR-0068 d11; #277).
#[tokio::test]
async fn the_users_listing_names_an_admin_key_whose_row_names_a_persons_root() {
    let rig = rig().await;
    let _ = alice_with_two_keys(&rig).await;
    let listed = || async {
        let request = Request::get("/v2/web/users")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", rig.boot.admin_key.value),
            )
            .body(Body::empty())
            .expect("a request");
        let (status, _, body) = send(&rig.router, request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: Value = serde_json::from_str(&body).expect("JSON");
        v["users"]
            .as_array()
            .expect("users")
            .iter()
            .find(|u| u["user"] == "alice")
            .expect("alice")
            .clone()
    };
    assert_eq!(listed().await["admin_keys"], json!([]));
    let _ = stray_admin_under_alice(&rig).await;
    assert_eq!(listed().await["admin_keys"], json!(["stray-admin"]));
}

// ---------------------------------------------------------------------------
// #325: a session key an admin denied runs none of its key acts
// ---------------------------------------------------------------------------

/// alice signed in, with a writer key and a connector key of her own and
/// the workspace `notes` in her root, and then denied: the admin denied
/// `alice-web` on `workspace`, `notes` standing for that workspace's id.
async fn alice_denied_on(rig: &Rig, workspace: &str) -> String {
    let cookie = signed_in(rig, "sub-1", EMAIL).await;
    let _ = issued(rig, &cookie, "laptop").await;
    let (status, notes) = as_web(
        rig,
        &cookie,
        "web",
        "/v2/workspaces",
        json!({"name": "notes"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{notes}");
    let workspace = match workspace {
        "notes" => notes["id"].as_str().expect("an id"),
        named => named,
    };
    let (status, phone) = as_web(
        rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({"name": "alice-phone", "role": "contributor", "connect_code": true}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{phone}");
    let (status, denial) = as_admin(
        rig,
        "/v2/keys/alice-web/denials",
        "deny-alice-web",
        json!({"workspace": workspace}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{denial}");
    cookie
}

/// The refusal a denied session key's key act answers: `access.verb_ceiling`
/// naming the verb, `details.reason: session_key_denied`.
fn assert_session_key_denied(status: StatusCode, answer: &Value, verb: &str) {
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"]["code"], "access.verb_ceiling", "{answer}");
    assert_eq!(
        answer["error"]["details"]["reason"], "session_key_denied",
        "{answer}"
    );
    assert_eq!(answer["error"]["details"]["verb"], verb, "{answer}");
}

/// A `<user>-web` key an admin cut off issues no key: the answer names the
/// denial, nothing is journalled and no key exists; a denial on the person's
/// root, or on a workspace inside it, refuses the same way, since the key it
/// would issue holds the whole root (ADR-0070 d2; ADR-0045 d16; #325).
#[tokio::test]
async fn a_cut_off_session_key_issues_no_key() {
    for workspace in ["universe", "alice", "notes"] {
        let rig = rig().await;
        let cookie = alice_denied_on(&rig, workspace).await;
        let head = rig.head().await;
        for (name, connect_code) in [("alice-tablet", false), ("alice-watch", true)] {
            let (status, answer) = as_web(
                &rig,
                &cookie,
                "web",
                "/v2/keys",
                json!({"name": name, "role": "contributor", "connect_code": connect_code}),
            )
            .await;
            assert_session_key_denied(status, &answer, "issue_key");
            let named = rig
                .store
                .resolve_name(
                    rig.boot.tenant_id,
                    oml_app::domain::name::NamedKind::Key,
                    &Name::parse(name).expect("a name"),
                )
                .await
                .expect("a lookup");
            assert_eq!(named, None, "{workspace}: no key {name}");
        }
        assert_eq!(rig.head().await, head, "{workspace}: nothing journalled");
    }
}

/// A `<user>-web` key an admin cut off mints no connect code for the
/// person's connector key (ADR-0070 d2; #325).
#[tokio::test]
async fn a_cut_off_session_key_mints_no_connect_code() {
    let rig = rig().await;
    let cookie = alice_denied_on(&rig, "universe").await;
    let head = rig.head().await;
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys/alice-phone/connect-codes",
        json!({}),
    )
    .await;
    assert_session_key_denied(status, &answer, "mint_connect_code");
    assert_eq!(rig.head().await, head, "nothing journalled");
}

/// A `<user>-web` key an admin cut off cuts off none of the person's keys
/// (ADR-0070 d2; #325).
#[tokio::test]
async fn a_cut_off_session_key_cuts_off_no_key() {
    let rig = rig().await;
    let cookie = alice_denied_on(&rig, "universe").await;
    let head = rig.head().await;
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys/alice-laptop/denials",
        json!({"workspace": "universe"}),
    )
    .await;
    assert_session_key_denied(status, &answer, "deny_key");
    let laptop = key_named(&rig, "alice-laptop").await;
    assert!(!denied(&rig, laptop.key_id).await, "the key is not cut off");
    assert_eq!(rig.head().await, head, "nothing journalled");
}

/// A `<user>-web` key an admin cut off rotates none of the person's keys:
/// a new value would hand on access the session no longer holds whole
/// (ADR-0070 d2; ADR-0096 d13; #325).
#[tokio::test]
async fn a_cut_off_session_key_rotates_no_key() {
    for workspace in ["universe", "alice", "notes"] {
        let rig = rig().await;
        let cookie = alice_denied_on(&rig, workspace).await;
        let head = rig.head().await;
        let (status, answer) = as_web(
            &rig,
            &cookie,
            "web",
            "/v2/keys/alice-laptop/rotate",
            json!({}),
        )
        .await;
        assert_session_key_denied(status, &answer, "rotate_key");
        assert_eq!(rig.head().await, head, "{workspace}: nothing journalled");
    }
}

/// The refusal is permanent, and any denial brings it: `alice-web` denied on
/// a workspace outside alice's root, where the key holds no grant, runs none
/// of its key acts, and it runs none after the admin removes alice's entry,
/// adds it back and she signs in again, since no route lifts a denial and a
/// sign-in finds the session key by its name and issues no other (ADR-0070
/// d2; ADR-0045 d6; #325).
#[tokio::test]
async fn a_denied_session_key_is_still_refused_after_its_entry_is_removed_added_back_and_signed_in_again()
 {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let _ = issued(&rig, &cookie, "laptop").await;
    let (status, phone) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({"name": "alice-phone", "role": "contributor", "connect_code": true}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{phone}");
    let (status, team) = as_admin(
        &rig,
        "/v2/workspaces",
        "team",
        json!({"name": "team", "parent": "universe"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    let (status, denial) = as_admin(
        &rig,
        "/v2/keys/alice-web/denials",
        "deny-alice-web-on-team",
        json!({"workspace": "team"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{denial}");
    let refused = |cookie: String, tablet: &'static str| {
        let rig = &rig;
        async move {
            for (path, body, verb) in [
                (
                    "/v2/keys",
                    json!({"name": tablet, "role": "contributor", "connect_code": false}),
                    "issue_key",
                ),
                (
                    "/v2/keys/alice-phone/connect-codes",
                    json!({}),
                    "mint_connect_code",
                ),
                (
                    "/v2/keys/alice-laptop/denials",
                    json!({"workspace": "universe"}),
                    "deny_key",
                ),
            ] {
                let (status, answer) = as_web(rig, &cookie, "web", path, body).await;
                assert_session_key_denied(status, &answer, verb);
            }
        }
    };
    let head = rig.head().await;
    refused(cookie.clone(), "alice-tablet").await;
    assert_eq!(rig.head().await, head, "nothing journalled");
    let web = key_named(&rig, "alice-web").await.key_id;
    let issued_before = journalled(&rig, "key.issued").await;
    // The entry removed and added back: the session ends, and the next
    // sign-in opens a new one on the same key. alice signed in before, so
    // the address added back waits on her, and she accepts it from a session
    // of a second address of hers (the operator's decision of 2026-11-19).
    const SECOND: &str = "alice@second.example";
    rig.allow(SECOND, "alice", false).await;
    let (status, accepted) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/web/emails/accept",
        json!({ "email": SECOND, "admin": false }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    let bridge = signed_in(&rig, "sub-5", SECOND).await;
    rig.app
        .remove_web_email(&rig.boot.admin_key.value, &Email::parse(EMAIL).unwrap())
        .await
        .expect("removed");
    assert_eq!(
        credential_status(&rig, &cookie, "web").await,
        StatusCode::UNAUTHORIZED,
        "the old session ended with the entry"
    );
    rig.allow(EMAIL, "alice", false).await;
    let (status, accepted) = as_web(
        &rig,
        &bridge,
        "web",
        "/v2/web/emails/accept",
        json!({ "email": EMAIL, "admin": false }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    let again = signed_in(&rig, "sub-1", EMAIL).await;
    assert_ne!(again, cookie, "a new session");
    assert_eq!(
        credential_status(&rig, &again, "web").await,
        StatusCode::OK,
        "the denial refuses no sign-in"
    );
    assert_eq!(
        key_named(&rig, "alice-web").await.key_id,
        web,
        "the same session key"
    );
    assert_eq!(
        journalled(&rig, "key.issued").await,
        issued_before,
        "the sign-in issued no key"
    );
    assert!(denied(&rig, web).await, "the denial stands");
    let head = rig.head().await;
    refused(again, "alice-slate").await;
    assert_eq!(rig.head().await, head, "nothing journalled");
    let laptop = key_named(&rig, "alice-laptop").await;
    assert!(!denied(&rig, laptop.key_id).await, "no key was cut off");
}

/// alice signed in, with a writer key and a connector key of her own.
async fn alice_with_a_connector(rig: &Rig) -> String {
    let cookie = signed_in(rig, "sub-1", EMAIL).await;
    let _ = issued(rig, &cookie, "laptop").await;
    let (status, phone) = as_web(
        rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({"name": "alice-phone", "role": "contributor", "connect_code": true}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{phone}");
    cookie
}

/// The three key acts of a session key: path, body and verb.
fn session_key_acts() -> [(&'static str, Value, &'static str); 3] {
    [
        (
            "/v2/keys",
            json!({"name": "alice-tablet", "role": "contributor", "connect_code": false}),
            "issue_key",
        ),
        (
            "/v2/keys/alice-phone/connect-codes",
            json!({}),
            "mint_connect_code",
        ),
        (
            "/v2/keys/alice-laptop/denials",
            json!({"workspace": "universe"}),
            "deny_key",
        ),
    ]
}

/// The admin's denial of `alice-web` on `universe`, as a concurrent
/// request commits it.
fn denying_alice_web(rig: &Rig) -> impl Future<Output = ()> + Send + 'static {
    let (app, admin) = (rig.app.clone(), rig.boot.admin_key.value.clone());
    async move {
        let name = |name: &str| oml_app::domain::name::Reference::Name(Name::parse(name).unwrap());
        app.deny_key(admin.as_str(), name("alice-web"), name("universe"))
            .await
            .expect("the admin denies alice-web");
    }
}

/// The types of the tenant's events after `seq`, oldest first.
async fn journalled_after(rig: &Rig, seq: u64) -> Vec<String> {
    rig.store
        .events_range(rig.boot.tenant_id, seq + 1, 1000)
        .await
        .expect("the chain")
        .into_iter()
        .map(|e| e.envelope.event_type)
        .collect()
}

/// A denial that commits while a session key's act runs is never followed
/// in the journal by that key's act. Each of the three reads the chain head
/// before the key's access and seals its commit on that head: a denial
/// committed before the head read is in the access the act reads, so the
/// act is refused, and one committed after it moves the head, so the
/// commit conflicts and the retry reads the denial (ADR-0070 d2, d8; #325).
#[tokio::test]
async fn a_denial_committed_before_a_session_keys_act_reads_the_chain_head_refuses_the_act() {
    for (path, body, verb) in session_key_acts() {
        let rig = rig().await;
        let cookie = alice_with_a_connector(&rig).await;
        let head = rig.head().await;
        rig.store.before_next_head_read(denying_alice_web(&rig));
        let (status, answer) = as_web(&rig, &cookie, "web", path, body).await;
        assert_session_key_denied(status, &answer, verb);
        assert_eq!(
            journalled_after(&rig, head).await,
            ["admin.act", "key.denied"],
            "{verb}: the denial and its admin act alone, and nothing by the denied key after it"
        );
    }
}

/// The head a session key's act seals on is the one it read before the
/// key's access: the act reads the head once, so nothing commits between
/// the access it decided on and a later head read. A denial armed for a
/// second head read lands only after the act (ADR-0070 d2, d8; #325).
#[tokio::test]
async fn a_session_keys_act_reads_the_chain_head_once_before_its_access() {
    for (path, body, verb) in session_key_acts() {
        let rig = rig().await;
        let cookie = alice_with_a_connector(&rig).await;
        let web = key_named(&rig, "alice-web").await.key_id;
        let head = rig.head().await;
        let (store, denial) = (rig.store.clone(), denying_alice_web(&rig));
        rig.store
            .before_next_head_read(async move { store.before_next_head_read(denial) });
        let (status, answer) = as_web(&rig, &cookie, "web", path, body).await;
        assert_eq!(status, StatusCode::CREATED, "{verb}: {answer}");
        let acted = rig
            .store
            .events_range(rig.boot.tenant_id, head + 1, 1000)
            .await
            .expect("the chain");
        assert!(!acted.is_empty(), "{verb}: the act is journalled");
        assert!(
            !denied(&rig, web).await,
            "{verb}: no denial of alice-web landed inside the act"
        );
        // The next head read is the one the denial was armed for.
        let _ = rig.head().await;
        assert!(denied(&rig, web).await, "{verb}: the denial was armed");
    }
}

/// A cut-off session key still ends its session, and every credential of
/// the session ends with it: refusing the sign-out would keep the session
/// of a key an admin cut off (ADR-0070 d2, d5 #5; #325).
#[tokio::test]
async fn a_cut_off_session_key_still_ends_its_session() {
    let rig = rig().await;
    let cookie = alice_denied_on(&rig, "universe").await;
    let whoami = || async {
        let token = cookie.split_once('=').expect("a session cookie").1;
        let credential = oml_app::domain::web::capacity_credential(token, "web");
        let request = Request::get("/v2/whoami")
            .header(header::AUTHORIZATION, format!("Bearer {credential}"))
            .header("oml-web-client", WEB_CLIENT_SECRET)
            .body(Body::empty())
            .expect("a request");
        send(&rig.router, request).await.0
    };
    assert_eq!(whoami().await, StatusCode::OK, "the session is live");
    let (status, answer) = as_web(&rig, &cookie, "web", "/v2/web/session/end", json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
    assert_eq!(
        whoami().await,
        StatusCode::UNAUTHORIZED,
        "the session ended"
    );
}

// ---------------------------------------------------------------------------
// #343, #335: what a session key an admin denied is told and still does
// ---------------------------------------------------------------------------

/// `GET path` as `oml-web` makes it for the session `cookie` names, under the
/// `web` credential.
async fn get_as_web(rig: &Rig, cookie: &str, path: &str) -> (StatusCode, Value) {
    get_as(rig, cookie, "web", path).await
}

/// The same `GET` under the session's `capacity` credential.
async fn get_as(rig: &Rig, cookie: &str, capacity: &str, path: &str) -> (StatusCode, Value) {
    let token = cookie.split_once('=').expect("a session cookie").1;
    let credential = oml_app::domain::web::capacity_credential(token, capacity);
    let request = Request::get(path)
        .header(header::AUTHORIZATION, format!("Bearer {credential}"))
        .header("oml-web-client", WEB_CLIENT_SECRET)
        .body(Body::empty())
        .expect("a request");
    let (status, _, answer) = send(&rig.router, request).await;
    (status, serde_json::from_str(&answer).unwrap_or(Value::Null))
}

/// alice signed in with a connector key, a writer key and one memory her
/// agent wrote, and the workspace `notes` in her root: her cookie and the
/// agent key's value.
async fn alice_with_a_memory(rig: &Rig) -> (String, String) {
    let cookie = alice_with_a_connector(rig).await;
    let (status, notes) = as_web(
        rig,
        &cookie,
        "web",
        "/v2/workspaces",
        json!({"name": "notes"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{notes}");
    let laptop = issued(rig, &cookie, "agent").await;
    let value = value_of(&laptop);
    agent_writes(rig, &value, "alice keeps her export").await;
    (cookie, value)
}

/// `GET /v2/whoami` tells a person's `<user>-web` session key, and no other
/// key, whether it carries a denial: `denied` is a boolean on that key's
/// record, false while the key holds no denial, also when the person's agent
/// key is the one denied, and true once it holds one. It is absent for
/// `<user>-review`, `<user>-curate` and `<user>-admin`, denied or not, and
/// for a key with a value, so none of them learns anything of its denials
/// (ADR-0039 d15 as amended by ADR-0070, the operator's decision of
/// 2026-11-12; #343).
#[tokio::test]
async fn whoami_tells_the_web_session_key_alone_whether_it_carries_a_denial() {
    let rig = rig().await;
    rig.allow("boss@example.com", "boss", true).await;
    let (_, agent) = alice_with_a_memory(&rig).await;
    let (status, team) = as_admin(
        &rig,
        "/v2/workspaces",
        "team",
        json!({"name": "team", "parent": "universe"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    let (status, curate) = as_admin(
        &rig,
        "/v2/web/users/alice/capacities",
        "curate-alice",
        json!({"capacity": "curate", "workspaces": ["team"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{curate}");
    // A capacity is reached by the session that opens after its grant.
    let alice = signed_in(&rig, "sub-1", EMAIL).await;
    let boss = signed_in(&rig, "sub-boss", "boss@example.com").await;
    // Every key but `alice-web`, each by the name its record carries.
    async fn others(rig: &Rig, alice: &str, boss: &str, agent: &str, when: &str) {
        for (cookie, capacity, name) in [
            (alice, "review", "alice-review"),
            (alice, "curate", "alice-curate"),
            (boss, "admin", "boss-admin"),
        ] {
            let (status, me) = get_as(rig, cookie, capacity, "/v2/whoami?person=false").await;
            assert_eq!(status, StatusCode::OK, "{when}: {capacity}: {me}");
            assert_eq!(me["name"], name, "{when}: {me}");
            assert!(me.get("denied").is_none(), "{when}: {capacity}: {me}");
        }
        for (value, name) in [
            (agent, "alice-agent"),
            (rig.boot.admin_key.value.as_str(), "root-admin"),
        ] {
            let whoami = Request::get("/v2/whoami?person=false")
                .header(header::AUTHORIZATION, format!("Bearer {value}"))
                .body(Body::empty())
                .expect("a request");
            let (status, _, me) = send(&rig.router, whoami).await;
            assert_eq!(status, StatusCode::OK, "{when}: {name}: {me}");
            let me: Value = serde_json::from_str(&me).expect("JSON");
            assert_eq!(me["name"], name, "{when}: {me}");
            assert!(me.get("denied").is_none(), "{when}: {name}: {me}");
        }
    }
    let web = || async {
        let (status, me) = get_as(&rig, &alice, "web", "/v2/whoami?person=false").await;
        assert_eq!(status, StatusCode::OK, "{me}");
        assert_eq!(me["name"], "alice-web", "{me}");
        me["denied"].clone()
    };
    assert_eq!(web().await, false, "no denial yet");
    others(&rig, &alice, &boss, &agent, "no denial yet").await;

    // The person's agent key, review key and curate key denied: none of
    // them is told, and the web key, which holds no denial, reads false.
    for key in ["alice-agent", "alice-review", "alice-curate"] {
        let (status, denial) = as_admin(
            &rig,
            &format!("/v2/keys/{key}/denials"),
            &format!("deny-{key}"),
            json!({"workspace": "universe"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{key}: {denial}");
    }
    assert_eq!(web().await, false, "only the other keys are denied");
    others(&rig, &alice, &boss, &agent, "the other keys denied").await;

    let (status, denial) = as_admin(
        &rig,
        "/v2/keys/alice-web/denials",
        "deny-alice-web",
        json!({"workspace": "universe"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{denial}");
    assert_eq!(web().await, true, "alice-web denied");
    others(&rig, &alice, &boss, &agent, "alice-web denied").await;
}

/// `denied` is true exactly when the three key acts are refused: for a
/// denial on `universe`, on the person's root, on a workspace inside it and
/// on one outside it, the member is false and an issuance is a 201 before
/// the denial, and true and `session_key_denied` after it (ADR-0070 d2;
/// #343, #325).
#[tokio::test]
async fn whoami_says_denied_exactly_when_the_key_acts_are_refused() {
    for workspace in ["universe", "alice", "alice.notes", "team"] {
        let rig = rig().await;
        let (cookie, _) = alice_with_a_memory(&rig).await;
        let (status, team) = as_admin(
            &rig,
            "/v2/workspaces",
            "team",
            json!({"name": "team", "parent": "universe"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{team}");
        let issue = |name: &'static str| {
            as_web(
                &rig,
                &cookie,
                "web",
                "/v2/keys",
                json!({"name": name, "role": "contributor", "connect_code": false}),
            )
        };
        let (status, me) = get_as_web(&rig, &cookie, "/v2/whoami?person=false").await;
        assert_eq!(status, StatusCode::OK, "{me}");
        assert_eq!(me["denied"], false, "{workspace}: none yet: {me}");
        let (status, key) = issue("alice-before").await;
        assert_eq!(status, StatusCode::CREATED, "{workspace}: {key}");
        let (status, denial) = as_admin(
            &rig,
            "/v2/keys/alice-web/denials",
            "deny-alice-web",
            json!({"workspace": workspace}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{workspace}: {denial}");
        let (status, me) = get_as_web(&rig, &cookie, "/v2/whoami?person=false").await;
        assert_eq!(status, StatusCode::OK, "{me}");
        assert_eq!(me["denied"], true, "{workspace}: {me}");
        let (status, refused) = issue("alice-after").await;
        assert_session_key_denied(status, &refused, "issue_key");
    }
}

/// A person whose `<user>-web` key carries a denial, on `universe`, on her
/// root or on a workspace outside it, downloads the export she downloaded
/// before: the same text, the same keys, a 200. The route reads nothing of the
/// key's grants or denials, as sign-out reads none: it serves every memory in
/// her root and below, which after a denial on `universe` or inside the root
/// includes text the same key is refused by its id (the next test). Without
/// it she has no way in the console to take her memories out (ADR-0070 d2,
/// the operator's decision of 2026-11-12; #335).
#[tokio::test]
async fn a_denied_session_key_still_downloads_its_export() {
    for workspace in ["universe", "alice", "team"] {
        let rig = rig().await;
        let (cookie, _) = alice_with_a_memory(&rig).await;
        let (status, before) = get_as_web(&rig, &cookie, "/v2/web/export").await;
        assert_eq!(status, StatusCode::OK, "{before}");
        assert_eq!(before["memories"].as_array().map(Vec::len), Some(1));
        let (status, team) = as_admin(
            &rig,
            "/v2/workspaces",
            "team",
            json!({"name": "team", "parent": "universe"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{team}");
        let (status, denial) = as_admin(
            &rig,
            "/v2/keys/alice-web/denials",
            "deny-alice-web",
            json!({"workspace": workspace}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{workspace}: {denial}");
        // The denial is on the key: the three key acts refuse it.
        let (status, refused) = as_web(
            &rig,
            &cookie,
            "web",
            "/v2/keys",
            json!({"name": "alice-tablet", "role": "contributor", "connect_code": false}),
        )
        .await;
        assert_session_key_denied(status, &refused, "issue_key");
        let (status, mut after) = get_as_web(&rig, &cookie, "/v2/web/export").await;
        assert_eq!(status, StatusCode::OK, "{workspace}: {after}");
        let mut before = before;
        for export in [&mut before, &mut after] {
            export
                .as_object_mut()
                .expect("an object")
                .remove("exported_at");
        }
        assert_eq!(after, before, "{workspace}: the export is what it was");
    }
}

/// What keeping the export keeps: a memory in `alice.notes` is in the export
/// of a `<user>-web` key denied on `universe`, on the root or on `notes`
/// itself, text and all, while the same key's read of that memory by its id
/// is `access.not_found`, where it was a 200 before the denial (ADR-0070 d2,
/// the operator's decision of 2026-11-12; #335).
#[tokio::test]
async fn a_denied_session_keys_export_serves_a_memory_the_key_is_refused_by_its_id() {
    for workspace in ["universe", "alice", "alice.notes"] {
        let rig = rig().await;
        let (cookie, agent) = alice_with_a_memory(&rig).await;
        let text = "alice keeps this in her notes";
        let id = agent_writes_in(&rig, &agent, Some("alice.notes"), text).await;
        let by_id = format!("/v1/memories/{id}");
        let (status, read) = get_as_web(&rig, &cookie, &by_id).await;
        assert_eq!(status, StatusCode::OK, "{workspace}: {read}");
        assert!(read.to_string().contains(text), "{workspace}: {read}");
        let (status, denial) = as_admin(
            &rig,
            "/v2/keys/alice-web/denials",
            "deny-alice-web",
            json!({"workspace": workspace}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{workspace}: {denial}");
        let (status, refused) = get_as_web(&rig, &cookie, &by_id).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{workspace}: {refused}");
        assert_eq!(
            refused["error"]["code"], "access.not_found",
            "{workspace}: {refused}"
        );
        let (status, export) = get_as_web(&rig, &cookie, "/v2/web/export").await;
        assert_eq!(status, StatusCode::OK, "{workspace}: {export}");
        let exported: Vec<&Value> = export["memories"]
            .as_array()
            .expect("memories")
            .iter()
            .filter(|m| m["memory_id"] == id.to_string())
            .collect();
        assert_eq!(exported.len(), 1, "{workspace}: {export}");
        assert_eq!(exported[0]["text"], text, "{workspace}: {export}");
        assert_eq!(
            exported[0]["workspace"], "universe.alice.notes",
            "{workspace}: {export}"
        );
    }
}

/// The same person files a deletion request: `web.deletion_requested`
/// journals under the denied key, once, and the request is pending for the
/// admin to close (ADR-0070 d2, the operator's decision of 2026-11-12; #335).
#[tokio::test]
async fn a_denied_session_key_still_files_its_deletion_request() {
    for workspace in ["universe", "alice", "team"] {
        let rig = rig().await;
        let (cookie, _) = alice_with_a_memory(&rig).await;
        let (status, team) = as_admin(
            &rig,
            "/v2/workspaces",
            "team",
            json!({"name": "team", "parent": "universe"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{team}");
        let (status, denial) = as_admin(
            &rig,
            "/v2/keys/alice-web/denials",
            "deny-alice-web",
            json!({"workspace": workspace}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{workspace}: {denial}");
        let (status, asked) =
            as_web(&rig, &cookie, "web", "/v2/web/deletion-requests", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{workspace}: {asked}");
        let web = key_named(&rig, "alice-web").await.key_id;
        let requested: Vec<_> = rig
            .store
            .events_range(rig.boot.tenant_id, 1, 1000)
            .await
            .expect("the chain")
            .into_iter()
            .filter(|e| e.envelope.event_type == "web.deletion_requested")
            .collect();
        assert_eq!(requested.len(), 1, "{workspace}: journalled once");
        assert_eq!(
            requested[0].envelope.api_key_id,
            Some(web),
            "{workspace}: under the denied session key"
        );
    }
}

// ---------------------------------------------------------------------------
// ADR-0096: the console key builder, the admin one-key read, limits and deny
// ---------------------------------------------------------------------------

/// alice signed in, with `alice.proj` and `alice.notes` made in her root:
/// her cookie and the two workspaces' ids.
async fn alice_with_two_workspaces(rig: &Rig) -> (String, String, String) {
    let cookie = signed_in(rig, "sub-1", EMAIL).await;
    let mut ids = Vec::new();
    for name in ["proj", "notes"] {
        let (status, made) =
            as_web(rig, &cookie, "web", "/v2/workspaces", json!({"name": name})).await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        ids.push(made["id"].as_str().expect("an id").to_owned());
    }
    let notes = ids.pop().expect("notes");
    let proj = ids.pop().expect("proj");
    (cookie, proj, notes)
}

/// The stored grants of the key `name`, as (role, workspace, covers, denials).
async fn stored_grants(rig: &Rig, name: &str) -> Vec<(String, String, String, usize)> {
    let key = key_named(rig, name).await;
    let access = rig
        .store
        .key_access(rig.boot.tenant_id, key.key_id)
        .await
        .expect("a read")
        .expect("the key's access");
    let mut grants: Vec<_> = access
        .grants
        .iter()
        .map(|g| {
            (
                g.grant.role.as_str().to_owned(),
                g.grant.node.to_string(),
                g.grant.covers.as_str().to_owned(),
                g.grant.deny.len(),
            )
        })
        .collect();
    grants.sort();
    grants
}

/// The tenant's `universe` node's id.
async fn universe_id(rig: &Rig) -> String {
    rig.store
        .resolve_name(
            rig.boot.tenant_id,
            oml_app::domain::name::NamedKind::Workspace,
            &Name::parse("universe").expect("a name"),
        )
        .await
        .expect("a lookup")
        .expect("universe")
        .to_string()
}

/// d1: with `grants`, a person's web session issues exactly the grants it
/// sent, each inside the root, a deny and a node grant included, and the
/// default workspace and guardrail scope it named; the server adds only
/// `universe`'s reader node grant to a contributor (ADR-0096 d1; ADR-0025
/// d2; ADR-0044 d3).
#[tokio::test]
async fn a_persons_web_session_issues_a_key_with_grants_inside_its_root_taken_exactly_as_sent() {
    let rig = rig().await;
    let (cookie, proj, notes) = alice_with_two_workspaces(&rig).await;
    let (status, key) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({
            "name": "alice-proj-bot",
            "role": "contributor",
            "connect_code": false,
            "grants": [
                {"workspace": "alice", "role": "reader", "deny": [{"workspace": notes}]},
                {"workspace": proj, "role": "submitter", "covers": "node"},
            ],
            "default_workspace": proj,
            "guardrail_scope": "workspace",
            "requests_per_minute": 60,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{key}");
    assert_eq!(key["requests_per_minute"], 60, "{key}");
    let record = key_named(&rig, "alice-proj-bot").await;
    assert_eq!(record.role, Role::Contributor);
    assert_eq!(record.requests_per_minute, Some(60));
    assert_eq!(record.guardrail_scope.as_str(), "workspace");
    assert_eq!(
        record.default_workspace.map(|w| w.to_string()),
        Some(proj.clone())
    );
    let alice = rig
        .store
        .resolve_name(
            rig.boot.tenant_id,
            oml_app::domain::name::NamedKind::Workspace,
            &Name::parse("alice").expect("a name"),
        )
        .await
        .expect("a lookup")
        .expect("alice's root")
        .to_string();
    let mut expected = vec![
        ("reader".to_owned(), alice, "subtree".to_owned(), 1),
        ("submitter".to_owned(), proj, "node".to_owned(), 0),
        (
            "reader".to_owned(),
            universe_id(&rig).await,
            "node".to_owned(),
            0,
        ),
    ];
    expected.sort();
    assert_eq!(stored_grants(&rig, "alice-proj-bot").await, expected);
}

/// d1: a grant outside the person's root is `403 access.issuer_ceiling`
/// naming the user, and nothing is issued or journalled.
#[tokio::test]
async fn a_persons_web_session_is_refused_a_grant_outside_its_root_with_issuer_ceiling() {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let head = rig.head().await;
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({
            "name": "alice-wide",
            "role": "reader",
            "connect_code": false,
            "grants": [{"workspace": "universe", "role": "reader"}],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"]["code"], "access.issuer_ceiling", "{answer}");
    assert_eq!(answer["error"]["details"]["user"], "alice", "{answer}");
    assert_eq!(rig.head().await, head, "nothing journalled");
}

/// d3: a submitter key from a web session carries its submitter grant and
/// no `universe` grant; a reader grant sent with it is
/// `access.issuer_ceiling` (ADR-0093 d2).
#[tokio::test]
async fn a_submitter_key_from_a_web_session_gets_no_universe_grant() {
    let rig = rig().await;
    let (cookie, proj, _) = alice_with_two_workspaces(&rig).await;
    let (status, key) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({"name": "alice-ingest", "role": "submitter", "connect_code": false}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{key}");
    let grants = stored_grants(&rig, "alice-ingest").await;
    assert_eq!(grants.len(), 1, "{grants:?}");
    assert_eq!(
        (grants[0].0.as_str(), grants[0].2.as_str()),
        ("submitter", "subtree")
    );
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({
            "name": "alice-ingest-2",
            "role": "submitter",
            "connect_code": false,
            "grants": [
                {"workspace": proj, "role": "submitter"},
                {"workspace": proj, "role": "reader"},
            ],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"]["code"], "access.issuer_ceiling", "{answer}");
    assert_eq!(answer["error"]["details"]["grant_index"], 1, "{answer}");
}

/// d1: the role check is the one guard that keeps a reviewer key out of the
/// console, since the person's issuance runs under the admin role's
/// ceiling: `reviewer`, `admin` and `operator` are `request.validation`
/// naming `/role`, and a reviewer grant on a contributor key is
/// `access.issuer_ceiling` (R1).
#[tokio::test]
async fn a_persons_web_session_issues_only_contributor_reader_or_submitter_keys_and_never_a_reviewer_key()
 {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let head = rig.head().await;
    for role in ["reviewer", "admin", "operator"] {
        let (status, answer) = as_web(
            &rig,
            &cookie,
            "web",
            "/v2/keys",
            json!({"name": format!("alice-{role}-x"), "role": role, "connect_code": false}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{role}: {answer}");
        assert_eq!(answer["error"]["code"], "request.validation", "{answer}");
        assert_eq!(answer["error"]["details"]["field"], "/role", "{answer}");
    }
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({
            "name": "alice-judge",
            "role": "contributor",
            "connect_code": false,
            "grants": [
                {"workspace": "alice", "role": "submitter"},
                {"workspace": "alice", "role": "reviewer"},
            ],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"]["code"], "access.issuer_ceiling", "{answer}");
    assert_eq!(rig.head().await, head, "nothing journalled");
    // The fields the server sets stay refused, each named.
    for field in ["user", "used_by", "crew", "label", "principal", "profile"] {
        let mut body = json!({"name": "alice-x", "role": "reader", "connect_code": false});
        body[field] = json!("agent");
        let (status, answer) = as_web(&rig, &cookie, "web", "/v2/keys", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
        assert_eq!(
            answer["error"]["details"]["field"],
            format!("/{field}"),
            "{answer}"
        );
    }
}

/// d1: exactly the four session names are reserved: `alice-review` is
/// refused naming `/name`, and `alice-proj-review` is issued.
#[tokio::test]
async fn only_the_four_session_names_are_refused_and_a_longer_name_ending_in_review_is_issued() {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    for suffix in ["web", "review", "curate", "admin"] {
        let (status, answer) = as_web(
            &rig,
            &cookie,
            "web",
            "/v2/keys",
            json!({"name": format!("alice-{suffix}"), "role": "reader", "connect_code": false}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{suffix}: {answer}");
        assert_eq!(answer["error"]["details"]["field"], "/name", "{answer}");
    }
    let (status, key) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({"name": "alice-proj-review", "role": "reader", "connect_code": false}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{key}");
}

/// d1: past sixteen grants, or sixteen denials on one grant, a session
/// issuance is `request.validation`, `details.reason: too_many`, naming
/// `/grants` or `/grants/<i>/deny`.
#[tokio::test]
async fn a_web_session_issuance_past_sixteen_grants_is_refused_too_many() {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let grants: Vec<Value> = (0..17)
        .map(|_| json!({"workspace": "alice", "role": "reader"}))
        .collect();
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({"name": "alice-many", "role": "reader", "connect_code": false, "grants": grants}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "/grants", "{answer}");
    assert_eq!(answer["error"]["details"]["reason"], "too_many", "{answer}");
    let deny: Vec<Value> = (0..17).map(|_| json!({"workspace": "alice"})).collect();
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({
            "name": "alice-many",
            "role": "reader",
            "connect_code": false,
            "grants": [{"workspace": "alice", "role": "reader", "deny": deny}],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["error"]["details"]["field"], "/grants/0/deny",
        "{answer}"
    );
    assert_eq!(answer["error"]["details"]["reason"], "too_many", "{answer}");
}

/// d2: the rate a person sets at issuance changes only by an admin key: the
/// web session is refused the limits route, and the admin session moves it.
#[tokio::test]
async fn a_rate_set_at_a_persons_issuance_changes_only_by_an_admin_key() {
    let rig = rig().await;
    rig.allow("boss@example.com", "boss", true).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let (status, key) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({"name": "alice-ci", "role": "reader", "connect_code": false, "requests_per_minute": 60}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{key}");
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys/alice-ci/limits",
        json!({"requests_per_minute": 600}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(
        key_named(&rig, "alice-ci").await.requests_per_minute,
        Some(60)
    );
    let boss = signed_in(&rig, "sub-boss", "boss@example.com").await;
    let (status, set) = as_web(
        &rig,
        &boss,
        "admin",
        "/v2/keys/alice-ci/limits",
        json!({"requests_per_minute": 600}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(
        key_named(&rig, "alice-ci").await.requests_per_minute,
        Some(600)
    );
}

/// d4: `GET /v2/keys/{key}` resolves the session caller, so `<user>-admin`
/// reads one key with its grants' coverage and denials; `<user>-web` is
/// refused `session_capacity`.
#[tokio::test]
async fn the_admin_session_reads_one_key_through_get_key() {
    let rig = rig().await;
    rig.allow("boss@example.com", "boss", true).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let _ = issued(&rig, &cookie, "laptop").await;
    let boss = signed_in(&rig, "sub-boss", "boss@example.com").await;
    let (status, key) = get_as(&rig, &boss, "admin", "/v2/keys/alice-laptop").await;
    assert_eq!(status, StatusCode::OK, "{key}");
    assert_eq!(key["name"], "alice-laptop", "{key}");
    assert!(
        key["grants"].as_array().is_some_and(|g| !g.is_empty()),
        "{key}"
    );
    let (status, answer) = get_as(&rig, &cookie, "web", "/v2/keys/alice-laptop").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(
        answer["error"]["details"]["reason"], "session_capacity",
        "{answer}"
    );
}

/// d4: the admin session's limits act claims the `Idempotency-Key`, so a
/// resubmitted form journals one `key.limits_set`, and the refusals by key
/// stand: a session key and an admin key are `request.validation` naming
/// `key`.
#[tokio::test]
async fn the_admin_session_reads_one_key_and_sets_its_limits_once_per_nonce() {
    let rig = rig().await;
    rig.allow("boss@example.com", "boss", true).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let _ = issued(&rig, &cookie, "laptop").await;
    let boss = signed_in(&rig, "sub-boss", "boss@example.com").await;
    let before = journalled(&rig, "key.limits_set").await.len();
    for _ in 0..2 {
        // `as_web` sends the same Idempotency-Key for the same path and body.
        let (status, set) = as_web(
            &rig,
            &boss,
            "admin",
            "/v2/keys/alice-laptop/limits",
            json!({"expiry": "2999-01-02T23:59:59Z", "requests_per_minute": 30}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{set}");
        assert_eq!(set["requests_per_minute"], 30, "{set}");
    }
    assert_eq!(journalled(&rig, "key.limits_set").await.len(), before + 1);
    for (target, reason) in [("alice-web", "session_key"), ("root-admin", "admin_key")] {
        let (status, answer) = as_web(
            &rig,
            &boss,
            "admin",
            &format!("/v2/keys/{target}/limits"),
            json!({"requests_per_minute": 30}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{target}: {answer}");
        assert_eq!(answer["error"]["details"]["field"], "key", "{answer}");
        assert_eq!(answer["error"]["details"]["reason"], reason, "{answer}");
    }
}

/// d4: the admin session denies a key on any workspace of the tenant;
/// `<user>-web` cuts a key off on `universe` alone; neither denies an admin
/// key, refused naming `key`.
#[tokio::test]
async fn the_admin_session_denies_a_key_on_a_workspace_and_the_web_session_on_universe_only() {
    let rig = rig().await;
    rig.allow("boss@example.com", "boss", true).await;
    let (cookie, proj, _) = alice_with_two_workspaces(&rig).await;
    let _ = issued(&rig, &cookie, "laptop").await;
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys/alice-laptop/denials",
        json!({"workspace": proj}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        answer["error"]["details"]["field"], "/workspace",
        "{answer}"
    );
    let boss = signed_in(&rig, "sub-boss", "boss@example.com").await;
    let (status, denial) = as_web(
        &rig,
        &boss,
        "admin",
        "/v2/keys/alice-laptop/denials",
        json!({"workspace": proj, "reason": "leaked in a log"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{denial}");
    let key = key_named(&rig, "alice-laptop").await;
    let access = rig
        .store
        .key_access(rig.boot.tenant_id, key.key_id)
        .await
        .expect("a read")
        .expect("access");
    assert!(
        access
            .denials
            .iter()
            .any(|d| d.denial.node.to_string() == proj),
        "{access:?}"
    );
    let (status, answer) = as_web(
        &rig,
        &boss,
        "admin",
        "/v2/keys/root-admin/denials",
        json!({"workspace": proj}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "key", "{answer}");
    assert!(
        answer["error"]["details"].get("reason").is_none(),
        "{answer}"
    );
}

/// ADR-0097 d29: `<user>-admin` issues as an admin key does, its issuance
/// one widening admin act; in a tenant that has only ever had one admin
/// person it takes effect at once, marked `effective` (d10).
#[tokio::test]
async fn the_admin_session_issues_a_key_as_an_admin_act() {
    let rig = rig().await;
    rig.allow("boss@example.com", "boss", true).await;
    let boss = signed_in(&rig, "sub-boss", "boss@example.com").await;
    let (status, answer) = as_web(
        &rig,
        &boss,
        "admin",
        "/v2/keys",
        json!({
            "name": "boss-x",
            "role": "reader",
            "principal": "boss-x",
            "connect_code": false,
            "grants": [{ "workspace": "universe", "role": "reader" }],
            "reason": "a reader for the dashboards",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert!(answer["admin_act"]["act_id"].is_string(), "{answer}");
}

/// d8: each listed grant carries its coverage, `node` for a node grant.
#[tokio::test]
async fn the_key_list_serves_each_grants_coverage() {
    let rig = rig().await;
    let (cookie, proj, _) = alice_with_two_workspaces(&rig).await;
    let (status, key) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/keys",
        json!({
            "name": "alice-one",
            "role": "reader",
            "connect_code": false,
            "grants": [{"workspace": proj, "role": "reader", "covers": "node"}],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{key}");
    let (status, list) = get_as_web(&rig, &cookie, "/v2/keys").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let one = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|k| k["name"] == "alice-one")
        .expect("alice-one listed");
    let covers: Vec<(&str, &str)> = one["grants"]
        .as_array()
        .expect("grants")
        .iter()
        .map(|g| {
            (
                g["path"].as_str().unwrap_or(""),
                g["covers"].as_str().expect("covers"),
            )
        })
        .collect();
    assert!(covers.contains(&("universe.alice.proj", "node")), "{one}");
    assert!(covers.contains(&("universe", "node")), "{one}");
}

/// d7: the brief group lists the pending brief edges `<user>-review` may
/// ratify, marked `same_user` for a proposal by another key of the person,
/// never one it proposed, and `briefs` counts them; any other caller is
/// `access.verb_ceiling`.
#[tokio::test]
async fn the_brief_group_lists_what_the_review_key_may_ratify_and_never_its_own_proposal() {
    let rig = rig().await;
    let (cookie, value) = person_with_agent(&rig, "sub-1", EMAIL).await;
    let id = agent_writes(&rig, &value, "the deploy runs from main").await;
    // A claim takes one live proposal per brief (ADR-0095 d6), so each key
    // proposes a row of its own.
    let other = agent_writes(&rig, &value, "the deploy runs on Fridays").await;
    // alice's review key approves the agent's rows, so they can join a brief.
    let (status, verdict) = as_web(
        &rig,
        &cookie,
        "review",
        "/v2/review/verdicts/bulk",
        json!({"verdict": "approve", "artifact_ids": [id.to_string(), other.to_string()]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{verdict}");
    assert_eq!(verdict["items"][0]["outcome"], "approved", "{verdict}");
    assert_eq!(verdict["items"][1]["outcome"], "approved", "{verdict}");
    // Two bearer reviewer keys of alice's, issued by the tenant admin: one
    // under its own principal, one under `alice-review`'s, each proposing
    // the row for alice's brief.
    for (name, principal, proposed) in [
        ("alice-rev-a", "alice-rev-a", id),
        ("alice-rev-b", "alice-review", other),
    ] {
        let (status, key) = as_admin(
            &rig,
            "/v2/keys",
            &format!("issue-{name}"),
            json!({
                "name": name,
                "role": "reviewer",
                "principal": principal,
                "user": "alice",
                "grants": [
                    {"workspace": "alice", "role": "reviewer"},
                    {"workspace": "alice", "role": "reader"},
                ],
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{key}");
        let request = Request::post("/v2/edges")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", key["value"].as_str().expect("a value")),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", format!("edge-{name}"))
            .body(Body::from(
                json!({"kind": "brief", "from_artifact_id": proposed, "to_workspace_id": "alice"})
                    .to_string(),
            ))
            .expect("a request");
        let (status, _, edge) = send(&rig.router, request).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{name}: {edge}");
    }
    let (status, page) = get_as(&rig, &cookie, "review", "/v2/review/briefs").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let items = page["items"].as_array().expect("items");
    // The proposal under alice-review's principal is not listed: the
    // ratification would refuse it (R2).
    assert_eq!(items.len(), 1, "{page}");
    assert_eq!(items[0]["proposed_by"]["name"], "alice-rev-a", "{page}");
    assert_eq!(items[0]["same_user"], true, "{page}");
    let (status, counts) = get_as_web(&rig, &cookie, "/v2/todo/counts").await;
    assert_eq!(status, StatusCode::OK, "{counts}");
    assert_eq!(counts["briefs"], items.len(), "{counts}");
    let (status, answer) = get_as_web(&rig, &cookie, "/v2/review/briefs").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["error"]["code"], "access.verb_ceiling", "{answer}");
}

/// d6: `GET /v2/imports` as a person's web session lists every import the
/// person's keys ran (none yet), refuses an unknown state, and a web
/// session reads no import that no key of the person ran.
#[tokio::test]
async fn a_persons_web_session_reads_and_lists_the_imports_of_every_key_of_the_person() {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let (status, page) = get_as_web(&rig, &cookie, "/v2/imports").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"], json!([]), "{page}");
    assert_eq!(page["next_cursor"], Value::Null, "{page}");
    let (status, answer) = get_as_web(&rig, &cookie, "/v2/imports?state=paused").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"]["details"]["field"], "state", "{answer}");
    let (status, answer) = get_as_web(
        &rig,
        &cookie,
        "/v2/imports/00000000-0000-4000-8000-000000000001",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
}

/// d9: whoami's person block serves the profile, the UTC month and this
/// month's recalls beside the other usage.
#[tokio::test]
async fn whoami_serves_the_persons_profile_month_and_recalls() {
    let rig = rig().await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let (status, me) = get_as_web(&rig, &cookie, "/v2/whoami").await;
    assert_eq!(status, StatusCode::OK, "{me}");
    let period = me["person"]["period"].as_str().expect("a month");
    assert_eq!(period.len(), 7, "{me}");
    assert_eq!(&period[4..5], "-", "{me}");
    assert!(me["person"].get("profile").is_some(), "{me}");
}

// ---------------------------------------------------------------------------
// v0.8.5: the console proposes as a person's session (ADR-0095 d5, d6;
// ADR-0096 P8, P9)
// ---------------------------------------------------------------------------

/// alice signed in, her agent's row approved by `alice-review`, so it is a
/// promoted memory of her root that can join a brief: her cookie and the
/// row's id.
async fn alice_with_a_promoted_memory(rig: &Rig) -> (String, uuid::Uuid) {
    let (cookie, value) = person_with_agent(rig, "sub-1", EMAIL).await;
    let id = agent_writes(rig, &value, "the deploy runs from main").await;
    let (status, verdict) = as_web(
        rig,
        &cookie,
        "review",
        "/v2/review/verdicts/bulk",
        json!({"verdict": "approve", "artifact_ids": [id.to_string()]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{verdict}");
    assert_eq!(verdict["items"][0]["outcome"], "approved", "{verdict}");
    (cookie, id)
}

/// P8: `<user>-web`, a contributor key with submitter on the root, proposes
/// a promoted memory for the root's brief as the console's Propose for
/// brief does, and a second proposal of the same memory is `409
/// proposal.pending` naming the live edge, whose listing serves when and by
/// which of the person's keys it was proposed (ADR-0095 d6 and its
/// amendment of 2026-11-24).
#[tokio::test]
async fn a_persons_web_session_proposes_a_memory_for_the_brief_and_a_second_proposal_is_proposal_pending()
 {
    let rig = rig().await;
    let (cookie, id) = alice_with_a_promoted_memory(&rig).await;
    let proposal = json!({"kind": "brief", "from_artifact_id": id, "to_workspace_id": "alice"});
    let (status, edge) = as_web(&rig, &cookie, "web", "/v2/edges", proposal.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{edge}");
    assert_eq!(edge["state"], "pending", "{edge}");
    let edge_id = edge["edge_id"].as_str().expect("an edge id").to_owned();
    // The same proposal under another key (another form's nonce).
    let mut again = proposal;
    again["reason"] = json!("again");
    let (status, answer) = as_web(&rig, &cookie, "web", "/v2/edges", again).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"]["code"], "proposal.pending", "{answer}");
    assert_eq!(answer["error"]["details"]["edge_id"], edge_id, "{answer}");
    let root = get_as_web(&rig, &cookie, "/v2/workspaces/alice").await.1["id"]
        .as_str()
        .expect("the root's id")
        .to_owned();
    let (status, page) = get_as_web(
        &rig,
        &cookie,
        &format!("/v2/edges?kind=brief&workspace_id={root}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let listed = &page["items"][0];
    assert_eq!(listed["edge_id"], edge_id, "{page}");
    assert!(listed["proposed_at"].is_string(), "{page}");
    assert_eq!(listed["proposed_by"]["name"], "alice-web", "{page}");
}

/// P9: `<user>-review`, granted reviewer on a shared workspace, proposes
/// its status move as the workspace page does, and a second proposal to
/// the same status is `409 proposal.pending` naming the live transition,
/// which the workspace read serves with its instant and, to the same
/// person, its proposer (ADR-0095 d5 and its amendment of 2026-11-24).
#[tokio::test]
async fn a_persons_review_session_proposes_a_shared_workspaces_status_and_a_second_proposal_is_proposal_pending()
 {
    let rig = rig().await;
    let _first = signed_in(&rig, "sub-1", EMAIL).await;
    let (status, platform) = as_admin(
        &rig,
        "/v2/workspaces",
        "platform",
        json!({"name": "platform", "parent": "universe"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{platform}");
    let (status, granted) = as_admin(
        &rig,
        "/v2/web/users/alice/capacities",
        "review-alice",
        json!({"capacity": "review", "workspaces": ["platform"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{granted}");
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let path = "/v2/workspaces/platform/transitions";
    let (status, proposed) =
        as_web(&rig, &cookie, "review", path, json!({"to": "protected"})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{proposed}");
    let transition = proposed["transition_id"]
        .as_str()
        .expect("a transition id")
        .to_owned();
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "review",
        path,
        json!({"to": "protected", "reason": "again"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"]["code"], "proposal.pending", "{answer}");
    assert_eq!(
        answer["error"]["details"]["transition_id"], transition,
        "{answer}"
    );
    let (status, view) = get_as(&rig, &cookie, "review", "/v2/workspaces/platform").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let pending = &view["pending_transitions"][0];
    assert_eq!(pending["transition_id"], transition, "{view}");
    assert!(pending["proposed_at"].is_string(), "{view}");
    assert_eq!(pending["proposed_by"]["name"], "alice-review", "{view}");
}

// ---------------------------------------------------------------------------
// v0.8.5: Grant read (ADR-0096, the operator's decision of 2026-11-25)
// ---------------------------------------------------------------------------

/// The shared workspace `team` holding one approved memory, written by a
/// tenant contributor and approved by a tenant reviewer: the memory's id.
async fn team_with_an_approved_memory(rig: &Rig) -> (uuid::Uuid, String) {
    let (status, team) = as_admin(
        rig,
        "/v2/workspaces",
        "team",
        json!({"name": "team", "parent": "universe"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    let mut values = Vec::new();
    for (name, role, grants) in [
        (
            "team-writer",
            "submitter",
            json!([{"workspace": "team", "role": "submitter"}]),
        ),
        (
            "team-reviewer",
            "reviewer",
            json!([{"workspace": "team", "role": "reviewer"}, {"workspace": "team", "role": "reader"}]),
        ),
    ] {
        let (status, key) = as_admin(
            rig,
            "/v2/keys",
            &format!("issue-{name}"),
            json!({"name": name, "role": role, "principal": name, "used_by": "agent", "grants": grants}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{key}");
        values.push(key["value"].as_str().expect("a value").to_owned());
    }
    let id = agent_writes_in(
        rig,
        &values[0],
        Some("team"),
        "the team deploys on Tuesdays",
    )
    .await;
    rig.app
        .post_verdict(
            values[1].as_str(),
            id,
            oml_app::types::Verdict::Approve,
            None,
        )
        .await
        .expect("the team reviewer approves");
    let team = team["id"]
        .as_str()
        .or_else(|| team["workspace_id"].as_str())
        .expect("the workspace's id")
        .to_owned();
    (id, team)
}

/// Grants `read` on `team` to alice's web session key, as the People
/// page's Grant read does.
async fn grant_read_on_team(rig: &Rig) {
    let (status, granted) = as_admin(
        rig,
        "/v2/web/users/alice/capacities",
        "read-alice-team",
        json!({"capacity": "read", "workspaces": ["team"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{granted}");
    assert_eq!(granted["key"]["name"], "alice-web", "{granted}");
    assert_eq!(granted["grants_added"][0]["role"], "reader", "{granted}");
}

/// The read grant lets the web key list the approved items of that
/// workspace, which it did not list before.
#[tokio::test]
async fn the_read_grant_lets_the_web_key_list_the_approved_items_of_that_workspace() {
    let rig = rig().await;
    let (id, team) = team_with_an_approved_memory(&rig).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    // A person's key names a shared workspace by its id: a bare name is
    // read inside the person's root.
    let listing = format!("/v1/memories?workspace={team}");
    let (_, before) = get_as_web(&rig, &cookie, &listing).await;
    assert!(!before.to_string().contains(&id.to_string()), "{before}");
    grant_read_on_team(&rig).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let (status, after) = get_as_web(&rig, &cookie, &listing).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert!(after.to_string().contains(&id.to_string()), "{after}");
}

/// The read grant gives no reviewer verb: on the workspace the web key
/// holds only reading verbs, and a verdict from it is refused.
#[tokio::test]
async fn the_read_grant_gives_the_web_key_no_reviewer_verb() {
    let rig = rig().await;
    let (id, team) = team_with_an_approved_memory(&rig).await;
    let _first = signed_in(&rig, "sub-1", EMAIL).await;
    grant_read_on_team(&rig).await;
    let cookie = signed_in(&rig, "sub-1", EMAIL).await;
    let (status, view) = get_as_web(&rig, &cookie, &format!("/v2/workspaces/{team}")).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    for verb in view["my_effective_verbs"].as_array().expect("verbs") {
        assert!(
            matches!(
                verb.as_str(),
                Some("recall" | "read" | "graph_read" | "events_tail")
            ),
            "{view}"
        );
    }
    let (status, answer) = as_web(
        &rig,
        &cookie,
        "web",
        "/v2/review/verdicts/bulk",
        json!({"verdict": "reject", "artifact_ids": [id.to_string()]}),
    )
    .await;
    assert_ne!(
        answer["items"][0]["outcome"], "rejected",
        "{status} {answer}"
    );
}

/// A removed admin's provider sign-in opens the contest of the removal and
/// nothing else: no entry matches, so the open `remove_admin` act is found
/// by the address's digest and the subject the entry had pinned; another
/// account at the same address is refused as an unlisted one (ADR-0097 d8,
/// the operator's decision of 2026-11-27).
#[tokio::test]
async fn a_removed_admins_sign_in_opens_only_the_contest_of_the_removal() {
    let rig = rig().await;
    rig.allow(EMAIL, "alice", true).await;
    rig.allow("bob@example.com", "bob", true).await;
    let (status, _, _) = sign_in_google(&rig, "sub-1", EMAIL).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "alice pins sub-1");
    rig.app
        .remove_web_email_with_reason(
            &rig.boot.admin_key.value,
            &Email::parse(EMAIL).unwrap(),
            true,
            Some("alice's laptop was stolen"),
        )
        .await
        .expect("alice's entry is removed");
    let (status, token, body) = sign_in_google(&rig, "sub-1", EMAIL).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Contest the act"), "{body}");
    // The page names the act it contests: what, by whom, when and why,
    // in the console's neutral voice (ADR-0097 d8).
    assert!(body.contains("remove admin"), "{body}");
    assert!(
        body.contains("alice&#39;s laptop was stolen")
            || body.contains("alice's laptop was stolen"),
        "{body}"
    );
    assert!(body.contains("Taken"), "{body}");
    for word in [" you ", " your ", " my "] {
        assert!(!body.to_lowercase().contains(word), "{word}: {body}");
    }
    assert_eq!(token, None, "no session opens");
    let (status, token, body) = sign_in_google(&rig, "sub-2", EMAIL).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("not on the list"), "{body}");
    assert_eq!(token, None);
}
