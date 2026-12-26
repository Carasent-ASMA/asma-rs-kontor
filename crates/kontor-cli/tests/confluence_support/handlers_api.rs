//! Stand-in Confluence API handlers.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State as AxumState};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::Response;
use serde_json::{Value, json};

use super::handlers::{
    cql_string, failure_response, handle_failure, multipart_filename, multipart_minor_edit,
    paginate, response,
};
use super::handlers_store::{
    folder_old, folder_v2, normalize_title, page_old, page_v2, page_v2_full, space_id_for,
    space_json, space_key_for,
};
use super::server::{Failure, Page, State};

type AppState = Arc<State>;

pub(super) async fn v2_spaces(
    AxumState(state): AxumState<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let keys = params.get("keys").cloned().unwrap_or_default();
    let spaces = state.spaces.lock().unwrap();
    let items: Vec<Value> = spaces
        .iter()
        .filter(|space| keys.is_empty() || space.key == keys)
        .map(space_json)
        .collect();
    paginate(&state, "/api/v2/spaces", &params, items)
}

pub(super) async fn v2_space_pages(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let spaces = state.spaces.lock().unwrap().clone();
    let Some(space_key) = space_key_for(&spaces, &id) else {
        return response(404, json!({"message": "Space not found"}));
    };
    let pages = state.pages.lock().unwrap();
    let items: Vec<Value> = pages
        .iter()
        .filter(|page| page.space_key == space_key)
        .filter(|page| match params.get("depth").map(String::as_str) {
            Some("root") => page.parent_id.is_none(),
            _ => true,
        })
        .map(|page| page_v2(page, &spaces, false))
        .collect();
    let path = format!("/api/v2/spaces/{id}/pages");
    paginate(&state, &path, &params, items)
}

pub(super) async fn v2_list_pages(
    AxumState(state): AxumState<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let spaces = state.spaces.lock().unwrap().clone();
    let space_key = params
        .get("space-id")
        .and_then(|id| space_key_for(&spaces, id));
    let title = params.get("title").cloned();
    let pages = state.pages.lock().unwrap();
    let items: Vec<Value> = pages
        .iter()
        .filter(|page| {
            space_key
                .as_deref()
                .is_some_and(|key| page.space_key == key)
        })
        .filter(|page| title.as_ref().is_none_or(|wanted| &page.title == wanted))
        .map(|page| page_v2(page, &spaces, false))
        .collect();
    paginate(&state, "/api/v2/pages", &params, items)
}

pub(super) async fn v2_get_page(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let spaces = state.spaces.lock().unwrap().clone();
    let pages = state.pages.lock().unwrap();
    match pages.iter().find(|page| page.id == id) {
        Some(page) => {
            let with_body = params
                .get("body-format")
                .is_some_and(|format| format == "storage");
            response(200, page_v2_full(page, &spaces, with_body))
        }
        None => response(404, json!({"message": "Page not found"})),
    }
}

pub(super) async fn v2_direct_children(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let spaces = state.spaces.lock().unwrap().clone();
    let pages = state.pages.lock().unwrap();
    let mut items: Vec<Value> = pages
        .iter()
        .filter(|page| page.parent_id.as_deref() == Some(id.as_str()))
        .map(|page| page_v2(page, &spaces, false))
        .collect();
    drop(pages);
    let folders = state.folders.lock().unwrap();
    items.extend(
        folders
            .iter()
            .filter(|folder| folder.parent_id.as_deref() == Some(id.as_str()))
            .map(|folder| folder_v2(folder, &spaces)),
    );
    items.push(json!({
        "id": "whiteboard-1",
        "type": "whiteboard",
        "title": "Whiteboard",
        "spaceId": id,
    }));
    let path = format!("/api/v2/pages/{id}/direct-children");
    paginate(&state, &path, &params, items)
}

pub(super) async fn v2_get_folder(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let spaces = state.spaces.lock().unwrap().clone();
    let folders = state.folders.lock().unwrap();
    match folders.iter().find(|folder| folder.id == id) {
        Some(folder) => response(200, folder_v2(folder, &spaces)),
        None => response(404, json!({"message": "Folder not found"})),
    }
}

pub(super) async fn v2_folder_direct_children(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let spaces = state.spaces.lock().unwrap().clone();
    if !state
        .folders
        .lock()
        .unwrap()
        .iter()
        .any(|folder| folder.id == id)
    {
        return response(404, json!({"message": "Folder not found"}));
    }
    let pages = state.pages.lock().unwrap();
    let mut items: Vec<Value> = pages
        .iter()
        .filter(|page| page.parent_id.as_deref() == Some(id.as_str()))
        .map(|page| page_v2(page, &spaces, false))
        .collect();
    drop(pages);
    let folders = state.folders.lock().unwrap();
    items.extend(
        folders
            .iter()
            .filter(|folder| folder.parent_id.as_deref() == Some(id.as_str()))
            .map(|folder| folder_v2(folder, &spaces)),
    );
    items.push(json!({
        "id": "whiteboard-folder",
        "type": "whiteboard",
        "title": "Whiteboard",
        "spaceId": id,
    }));
    let path = format!("/api/v2/folders/{id}/direct-children");
    paginate(&state, &path, &params, items)
}

pub(super) async fn v2_attachments(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let filename = params.get("filename").cloned().unwrap_or_default();
    let attachments = state.attachments.lock().unwrap();
    let results: Vec<Value> = attachments
        .iter()
        .filter(|(_, page, name)| *page == id && (filename.is_empty() || *name == filename))
        .map(|(aid, _, name)| json!({"id": aid, "title": name}))
        .collect();
    response(200, json!({"results": results}))
}

pub(super) async fn old_search(
    AxumState(state): AxumState<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(params): Query<BTreeMap<String, String>>,
) -> Response {
    state.record(&method, &uri, &headers, &[]);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    let cql = params.get("cql").cloned().unwrap_or_default();
    let space = cql_string(&cql, "space=\"").unwrap_or_default();
    if cql.contains("type=folder") {
        let title = cql_string(&cql, "title=\"").or_else(|| cql_string(&cql, "title~\""));
        let folders = state.folders.lock().unwrap();
        let results: Vec<Value> = folders
            .iter()
            .filter(|folder| space.is_empty() || folder.space_key == space)
            .filter(|folder| match &title {
                Some(term) => normalize_title(&folder.title) == normalize_title(term),
                None => true,
            })
            .map(folder_old)
            .collect();
        return response(200, json!({"results": results}));
    }
    let title = cql_string(&cql, "title~\"").or_else(|| cql_string(&cql, "title=\""));
    let pages = state.pages.lock().unwrap();
    let results: Vec<Value> = pages
        .iter()
        .filter(|page| space.is_empty() || page.space_key == space)
        .filter(|page| match &title {
            Some(term) => normalize_title(&page.title).contains(&normalize_title(term)),
            None => true,
        })
        .map(|page| page_old(page, true))
        .collect();
    response(200, json!({"results": results}))
}

pub(super) async fn v2_create_page(
    AxumState(state): AxumState<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record(&method, &uri, &headers, &body);
    let failure = state.take_failure("POST", uri.path());
    let create_then_fail = matches!(failure, Some(Failure::CreateThen500));
    let mismatch = matches!(failure, Some(Failure::Mismatch));
    if let Some(failure) = failure {
        if let Failure::Slow(delay) = failure {
            tokio::time::sleep(delay).await;
        } else if !create_then_fail
            && !mismatch
            && let Some(response) = failure_response(failure)
        {
            return response;
        }
    }
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return response(400, json!({"message": "Invalid JSON"}));
    };
    let title = payload["title"].as_str().unwrap_or("").to_owned();
    let space_id = payload["spaceId"].as_str().unwrap_or("");
    let spaces = state.spaces.lock().unwrap().clone();
    let Some(space) = spaces.iter().find(|space| space.id == space_id) else {
        return response(
            400,
            json!({"message": format!("No space with id {space_id}")}),
        );
    };
    let content = payload["body"]["value"].as_str().unwrap_or("").to_owned();
    let representation = payload["body"]["representation"].as_str().unwrap_or("");
    if payload["status"].as_str() != Some("current") || representation != "storage" {
        return response(400, json!({"message": "Page payload is incomplete"}));
    }
    let parent = payload["parentId"].as_str().map(str::to_owned);
    {
        let pages = state.pages.lock().unwrap();
        if pages
            .iter()
            .any(|page| page.space_key == space.key && page.title == title)
        {
            return response(
                400,
                json!({"message": format!("A page with this title already exists in space {}", space.key)}),
            );
        }
    }
    let id = state.next_id.fetch_add(1, Ordering::SeqCst).to_string();
    let stored = if mismatch {
        "<p>server rewrote the body</p>".to_owned()
    } else {
        content
    };
    let page = Page {
        id,
        title,
        space_key: space.key.clone(),
        parent_id: parent,
        version: 1,
        body: stored,
    };
    state.pages.lock().unwrap().push(page.clone());
    if create_then_fail {
        return response(500, json!({"message": "Server error after create"}));
    }
    response(200, page_v2_full(&page, &spaces, true))
}

pub(super) async fn v2_update_page(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record(&method, &uri, &headers, &body);
    let failure = state.take_failure("PUT", uri.path());
    let update_then_fail = matches!(failure, Some(Failure::UpdateThen500));
    let mismatch = matches!(failure, Some(Failure::Mismatch));
    if let Some(failure) = failure {
        if let Failure::Slow(delay) = failure {
            tokio::time::sleep(delay).await;
        } else if !update_then_fail
            && !mismatch
            && let Some(response) = failure_response(failure)
        {
            return response;
        }
    }
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return response(400, json!({"message": "Invalid JSON"}));
    };
    if payload["id"].as_str() != Some(id.as_str())
        || payload["status"].as_str() != Some("current")
        || payload["body"]["representation"].as_str() != Some("storage")
    {
        return response(400, json!({"message": "Page payload is incomplete"}));
    }
    let number = payload["version"]["number"].as_u64().unwrap_or(0) as u32;
    let title = payload["title"].as_str().unwrap_or("").to_owned();
    let content = payload["body"]["value"].as_str().unwrap_or("").to_owned();
    let spaces = state.spaces.lock().unwrap().clone();
    let mut pages = state.pages.lock().unwrap();
    let Some(page) = pages.iter_mut().find(|page| page.id == id) else {
        return response(404, json!({"message": "Page not found"}));
    };
    if number != page.version + 1 {
        return response(
            409,
            json!({"message": "somebody changed the page in the meantime"}),
        );
    }
    page.title = title;
    page.version = number;
    page.body = if mismatch {
        "<p>server rewrote the body</p>".to_owned()
    } else {
        content
    };
    let updated = page.clone();
    if update_then_fail {
        return response(500, json!({"message": "Server error after update"}));
    }
    response(200, page_v2_full(&updated, &spaces, true))
}

pub(super) async fn upload_attachment(
    AxumState(state): AxumState<AppState>,
    AxumPath(id): AxumPath<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record(&method, &uri, &headers, &body);
    if let Some(response) = handle_failure(&state, &method, &uri).await {
        return response;
    }
    if !headers
        .get("x-atlassian-token")
        .is_some_and(|value| value == "nocheck")
    {
        return response(
            400,
            json!({"message": "Missing X-Atlassian-Token: nocheck"}),
        );
    }
    let Some(filename) = multipart_filename(&body) else {
        return response(400, json!({"message": "Missing file part"}));
    };
    if !multipart_minor_edit(&body) {
        return response(400, json!({"message": "Missing minorEdit=true part"}));
    }
    let mut attachments = state.attachments.lock().unwrap();
    let existing = attachments
        .iter()
        .find(|(_, page, name)| *page == id && *name == filename)
        .map(|(aid, _, _)| aid.clone());
    let aid = existing.unwrap_or_else(|| {
        state
            .next_attachment
            .fetch_add(1, Ordering::SeqCst)
            .to_string()
    });
    attachments.retain(|(entry, page, name)| !(*entry == aid && *page == id && *name == filename));
    attachments.push((aid.clone(), id, filename));
    response(200, json!({"results": [{"id": aid}]}))
}
