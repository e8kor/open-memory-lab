//! "Writes are paused on this server" (ADR-0002, the note of 2026-12-05,
//! d7k): while the lead's writes are closed, every answer it serves carries
//! `OML-Writes-Closed`, and every console page that reads the API draws the
//! banner above its header bars, rendered here with no script. The page
//! reads the header off the API calls it makes already, so no page spends a
//! call on it: [`Recording`] notes the header of each answer in the
//! request's task, and [`banner`] draws it into the page.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use http::header;

use crate::middleware::body_bytes;

tokio::task_local! {
    /// The last `OML-Writes-Closed` value an API answer carried during the
    /// page request this task serves.
    static SEEN: Arc<Mutex<Option<String>>>;
}

/// The SDK's transport, recording the `OML-Writes-Closed` header of each
/// answer for the page that made the call.
pub struct Recording<T>(pub T);

impl<T: oml_sdk::Transport> oml_sdk::Transport for Recording<T> {
    fn send(&self, request: http::Request<Vec<u8>>) -> oml_sdk::Sending<'_> {
        let sending = self.0.send(request);
        Box::pin(async move {
            let response = sending.await?;
            let value = response
                .headers()
                .get(oml_page::writes_closed::HEADER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            // A call outside a page request (the readiness probe) records
            // nothing; an answer with no header leaves the last one seen.
            let _ = SEEN.try_with(|seen| {
                if let Some(value) = value {
                    *seen
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
                }
            });
            Ok(response)
        })
    }
}

/// The layer that draws the banner: it serves the request in a task scope
/// that records the header, and where an API answer carried it, puts the
/// banner at the top of an HTML page's body, above the header bars.
pub async fn banner(req: Request, next: Next) -> Response {
    let seen = Arc::new(Mutex::new(None));
    let response = SEEN.scope(Arc::clone(&seen), next.run(req)).await;
    let value = seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let Some(value) = value else {
        return response;
    };
    let Some((cause, detail)) = oml_page::writes_closed::parse_header(&value) else {
        return response;
    };
    let html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/html"));
    if !html {
        return response;
    }
    let drawn = oml_page::writes_closed::banner(cause, detail);
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = body_bytes(body).await else {
        return Response::from_parts(parts, Body::empty());
    };
    let page = String::from_utf8_lossy(&bytes);
    let page = match page.find("<body>") {
        Some(at) => {
            let at = at + "<body>".len();
            format!("{}{drawn}{}", &page[..at], &page[at..])
        }
        None => page.into_owned(),
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(page))
}
