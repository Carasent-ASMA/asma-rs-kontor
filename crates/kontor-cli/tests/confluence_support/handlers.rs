//! Stand-in Confluence router, shared responses and pagination.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::extract::State as AxumState;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post, put};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::handlers_api::{
    old_search, upload_attachment, v2_attachments, v2_create_page, v2_direct_children,
    v2_folder_direct_children, v2_get_folder, v2_get_page, v2_list_pages, v2_space_pages,
    v2_spaces, v2_update_page,
};
use super::server::{Failure, State};

pub(super) fn router(state: Arc<State>) -> Router {
    Router::new()
        .route("/api/v2/spaces", get(v2_spaces))
        .route("/api/v2/spaces/{id}/pages", get(v2_space_pages))
        .route("/api/v2/pages", get(v2_list_pages).post(v2_create_page))
        .route("/api/v2/pages/{id}", get(v2_get_page).put(v2_update_page))
        .route(
            "/api/v2/pages/{id}/direct-children",
            get(v2_direct_children),
        )
        .route("/api/v2/folders/{id}", get(v2_get_folder))
        .route(
            "/api/v2/folders/{id}/direct-children",
            get(v2_folder_direct_children),
        )
        .route("/api/v2/pages/{id}/attachments", get(v2_attachments))
        .route("/rest/api/content/search", get(old_search))
        .route(
            "/rest/api/content/{id}/child/attachment",
            put(upload_attachment).get(deprecated).post(deprecated),
        )
        .route(
            "/rest/api/content/{id}/child/attachment/{aid}/data",
            post(deprecated),
        )
        .route("/rest/api/space", any(deprecated))
        .route("/rest/api/space/{key}", any(deprecated))
        .route("/rest/api/content", any(deprecated))
        .route("/rest/api/content/{id}", any(deprecated))
        .route("/rest/api/content/{id}/child/page", any(deprecated))
        .fallback(deprecated)
        .with_state(state)
}

type AppState = Arc<State>;

pub(super) fn response(status: u16, value: Value) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (code, Json(value)).into_response()
}

pub(super) fn failure_response(failure: Failure) -> Option<Response> {
    match failure {
        Failure::Status(code, message) => Some(response(code, json!({"message": message}))),
        Failure::Raw(code, body) => {
            let status = StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            Some(
                (
                    status,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    body,
                )
                    .into_response(),
            )
        }
        Failure::Huge(bytes) => Some(
            (
                StatusCode::OK,
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                vec![b'x'; bytes],
            )
                .into_response(),
        ),
        Failure::Slow(_) | Failure::CreateThen500 | Failure::UpdateThen500 | Failure::Mismatch => {
            None
        }
    }
}

pub(super) async fn handle_failure(
    state: &AppState,
    method: &Method,
    uri: &Uri,
) -> Option<Response> {
    let failure = state.take_failure(method.as_str(), uri.path())?;
    if let Failure::Slow(delay) = failure {
        tokio::time::sleep(delay).await;
        return None;
    }
    failure_response(failure)
}

pub(super) fn paginate(
    state: &State,
    path: &str,
    params: &BTreeMap<String, String>,
    items: Vec<Value>,
) -> Response {
    let total = items.len();
    let configured = state.list_page_size.load(Ordering::SeqCst);
    let requested = params
        .get("limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(250)
        .max(1);
    let size = if configured > 0 {
        configured.min(requested)
    } else {
        requested
    };
    let offset = params
        .get("cursor")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let slice: Vec<Value> = items.into_iter().skip(offset).take(size).collect();
    let mut payload = json!({"results": slice});
    if offset + slice.len() < total {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in params {
            if key != "cursor" {
                query.append_pair(key, value);
            }
        }
        query.append_pair("cursor", &(offset + slice.len()).to_string());
        payload["_links"] = json!({"next": format!("{path}?{}", query.finish())});
    }
    response(200, payload)
}

pub(super) async fn deprecated(
    AxumState(state): AxumState<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    response(
        410,
        json!({"message": "This deprecated endpoint has been removed"}),
    )
}

pub(super) fn multipart_filename(body: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    let marker = "filename=\"";
    let start = text.find(marker)? + marker.len();
    let end = text[start..].find('"')? + start;
    Some(text[start..end].to_owned())
}

pub(super) fn multipart_minor_edit(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body);
    let Some(start) = text.find("name=\"minorEdit\"") else {
        return false;
    };
    let rest = &text[start..];
    let Some(value) = rest.find("\r\n\r\n") else {
        return false;
    };
    rest[value + 4..].trim_start().starts_with("true")
}

pub(super) fn cql_string(cql: &str, marker: &str) -> Option<String> {
    let start = cql.find(marker)? + marker.len();
    let rest = &cql[start..];
    let mut out = String::new();
    let mut characters = rest.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            if let Some(next) = characters.next() {
                out.push(next);
            }
            continue;
        }
        if character == '"' {
            return Some(out);
        }
        out.push(character);
    }
    None
}
