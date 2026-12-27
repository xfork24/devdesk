//! Only the dashboard and Vite's flat hashed assets are accessible.
//! The deployment explicitly supplies an independent, read-only build root.
use super::*;
use axum::{
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};

pub(super) async fn index(State(c): State<Arc<members::Slot>>) -> Response {
    serve(&c, "cluster.html").await
}
pub(super) async fn asset(
    State(c): State<Arc<members::Slot>>,
    Path(file): Path<String>,
) -> Response {
    if file.is_empty()
        || !file
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"-_.".contains(&ch))
        || !matches!(
            file.rsplit('.').next(),
            Some("css" | "js" | "woff2" | "svg" | "png")
        )
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve(&c, &format!("assets/{file}")).await
}
async fn serve(c: &members::Slot, file: &str) -> Response {
    let missing = StatusCode::NOT_FOUND.into_response();
    let Some(root) = c.cfg["web_root"].as_str() else {
        return missing;
    };
    let Ok(root) = tokio::fs::canonicalize(root).await else {
        return missing;
    };
    let Ok(path) = tokio::fs::canonicalize(root.join(file)).await else {
        return missing;
    };
    if !path.starts_with(root) {
        return missing;
    }
    let Ok(content) = tokio::fs::read(path).await else {
        return missing;
    };
    let mime = mime_guess::from_path(file).first_or_octet_stream();
    (
        [
            (header::CONTENT_TYPE, mime.as_ref()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        content,
    )
        .into_response()
}
