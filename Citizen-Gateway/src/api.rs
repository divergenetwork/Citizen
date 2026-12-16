//! The gateway's API, beneath `/api`, for a person's own account: the
//! URL the outside agent reaches its MCP server at, and the key it
//! reaches it with.
//!
//! The rules:
//!
//! 1. `GET /api/url` and `GET /api/key` are a person's own account's
//!    alone: any other caller, the public among them, is `403`.
//! 2. `/api/url` answers `{"url":"<the API's public URL>/mcp"}`. The
//!    public URL is read from the daemon at each request, never kept, so
//!    it is the one open now. While the exposure is closed it is `503`,
//!    with the daemon's reason.
//! 3. `/api/key` answers `{"key":…}`.

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use diverge_sdk::daemon::endpoints::tools;
use diverge_sdk::daemon::expose::Door;
use serde_json::{Value, json};

use crate::state::STORE;
use crate::{caller, daemon, register};

/// A refusal: its status, and a body of its kind and why.
pub type Refusal = (StatusCode, Json<Value>);

/// A refusal, with its kind and why.
pub fn refused(status: StatusCode, kind: &str, error: &str) -> Refusal {
    (status, Json(json!({ "kind": kind, "error": error })))
}

/// The registration, or `409` before it.
pub fn registered() -> Result<&'static register::Registered, Refusal> {
    register::registered().ok_or_else(|| refused(StatusCode::CONFLICT, "unregistered", "the gateway is not registered"))
}

/// Rule 1.
fn person(headers: &HeaderMap) -> Result<(), Refusal> {
    caller::person(headers).map_err(|why| refused(StatusCode::FORBIDDEN, "forbidden", &why))
}

/// The API's public URL as the daemon has it open now, with no `/` at
/// its end; or why there is none.
pub async fn address() -> Result<String, Refusal> {
    let unreached = |why: String| refused(StatusCode::SERVICE_UNAVAILABLE, "daemon", &why);
    let own = registered()?.own.clone();
    let handle = daemon::handle().await.map_err(unreached)?;
    let request = tools::get::client::request::Frame { tool: own, arguments: false, relay: None };
    let found = match tools::get::client::execute::execute(&handle, &request).await {
        Ok(tools::get::server::response::Frame::Found(found)) => found,
        Ok(other) => return Err(unreached(format!("the daemon answered the gateway's own record with {}", serde_json::to_string(&other).unwrap_or_default()))),
        Err(error) => {
            daemon::forget().await;
            return Err(unreached(error.to_string()));
        }
    };
    let Some(exposure) = found.exposures.into_iter().find(|exposure| exposure.door == Door::Api) else {
        return Err(refused(StatusCode::SERVICE_UNAVAILABLE, "unexposed", "the gateway's API is not exposed: its template names no exposure"));
    };
    match exposure.url {
        Some(url) => Ok(url.trim_end_matches('/').to_string()),
        None => Err(refused(StatusCode::SERVICE_UNAVAILABLE, "closed", exposure.closed.as_deref().unwrap_or("the exposure is closed"))),
    }
}

/// `GET /api/url`: rules 1 and 2.
pub async fn url(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    person(&headers)?;
    Ok(Json(json!({ "url": format!("{}/mcp", address().await?) })))
}

/// `GET /api/key`: rules 1 and 3.
pub async fn key(headers: HeaderMap) -> Result<Json<Value>, Refusal> {
    person(&headers)?;
    let key = STORE.key().await.map_err(|why| refused(StatusCode::SERVICE_UNAVAILABLE, "store", &why))?;
    Ok(Json(json!({ "key": key })))
}
