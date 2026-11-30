//! The production host's file routes: the page, the stylesheet, the dice, the fixtures and the
//! client files, each answered from the verified release package held in memory
//! (`playground::package`). A name the package does not list is a 404; nothing is read from disk.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;

use super::{
    DICE_CACHE_CONTROL, FileError, ServedFileKind, checked_by_tag, content_type, held_tag,
    not_modified, respond,
};
use crate::playground::package::VerifiedFile;
use crate::state::AppState;

/// The verified file `name` of the package, found by `find`.
fn found(
    state: &AppState,
    find: impl FnOnce(&crate::playground::package::VerifiedPackage) -> Option<VerifiedFile>,
) -> Option<VerifiedFile> {
    state
        .playground()
        .files()
        .served
        .as_ref()
        .and_then(|served| find(served))
}

/// The file name the package gives a role of the page (empty when no package is held).
fn found_name(
    state: &AppState,
    find: impl FnOnce(&crate::playground::package::VerifiedPackage) -> String,
) -> String {
    state
        .playground()
        .files()
        .served
        .as_ref()
        .map(|served| find(served))
        .unwrap_or_default()
}

/// The answer for a verified file: its bytes, its type and its digest as entity tag (a bodiless
/// 304 when the page holds it), or a 404 when the package lists no such file.
fn answer(
    state: &AppState,
    kind: ServedFileKind,
    name: &str,
    file: Option<VerifiedFile>,
    headers: &HeaderMap,
) -> Response {
    let Some(file) = file else {
        return respond(state, kind, Some(name), Err(FileError::NotFound));
    };
    let tag = format!("\"{}\"", file.sha256);
    if held_tag(headers).as_deref() == Some(tag.as_str()) {
        return not_modified(&tag);
    }
    let mut response = Response::new(Body::from(Bytes::from_owner(file.bytes)));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(name)),
    );
    checked_by_tag(&mut response, &tag);
    response
}

pub(in crate::playground) async fn page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let name = found_name(&state, |served| served.roles.page.clone());
    let file = found(&state, |served| {
        served.pages.get(&served.roles.page).cloned()
    });
    answer(&state, ServedFileKind::Asset, &name, file, &headers)
}

/// The boot module, the one script of the page: the verified file of the `boot` role.
pub(in crate::playground) async fn boot(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let name = found_name(&state, |served| served.roles.boot.clone());
    let file = found(&state, |served| {
        served.client.get(&served.roles.boot).cloned()
    });
    answer(&state, ServedFileKind::Asset, &name, file, &headers)
}

pub(in crate::playground) async fn theme(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let name = found_name(&state, |served| served.roles.theme.clone());
    let file = found(&state, |served| {
        served.pages.get(&served.roles.theme).cloned()
    });
    answer(&state, ServedFileKind::Theme, &name, file, &headers)
}

pub(in crate::playground) async fn dice(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let file = found(&state, |served| served.dice.get(&name).cloned());
    let mut response = answer(&state, ServedFileKind::Dice, &name, file, &headers);
    if response.status() == StatusCode::OK {
        // The dice art is large and changes rarely: a card draws it from the browser's memory
        // after the page's first read, so the first roll does not wait for it.
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(DICE_CACHE_CONTROL),
        );
    }
    response
}

/// A fixture exactly as verified: its bytes are not composed with anything else. The JSON answer's
/// entity tag is the one the player listener makes from the body (`player::traffic`).
pub(in crate::playground) async fn fixture(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
) -> Response {
    let file = found(&state, |served| served.fixtures.get(&name).cloned());
    let Some(file) = file else {
        return respond(
            &state,
            ServedFileKind::Fixture,
            Some(&name),
            Err(FileError::NotFound),
        );
    };
    let mut response = Response::new(Body::from(Bytes::from_owner(file.bytes)));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&name)),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(in crate::playground) async fn package_file(
    State(state): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let file = found(&state, |served| served.client.get(&name).cloned());
    answer(&state, ServedFileKind::Package, &name, file, &headers)
}
