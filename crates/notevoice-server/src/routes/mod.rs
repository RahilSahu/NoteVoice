pub mod audio;
pub mod dub;
pub mod hub;
pub mod insights;
pub mod mcp;
pub mod meetings;
pub mod models;
pub mod openai;
pub mod stories;
pub mod stream;
pub mod system;
pub mod voices;
pub mod workspace;

use std::collections::HashMap;

use axum::extract::Multipart;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::error::{ApiError, ApiResult};

/// Collects a multipart body into an optional file plus text fields.
pub async fn collect_multipart(
    mut multipart: Multipart,
    max_bytes: usize,
) -> ApiResult<(Option<(String, Vec<u8>)>, HashMap<String, String>)> {
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut fields: HashMap<String, String> = HashMap::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("multipart: {error}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        let filename = field.file_name().map(|value| value.to_string());
        let data = field
            .bytes()
            .await
            .map_err(|error| ApiError::bad_request(format!("upload: {error}")))?;
        if data.len() > max_bytes {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("upload exceeds the {} MB limit", max_bytes / (1024 * 1024)),
            ));
        }
        match filename {
            Some(value) if !value.is_empty() => file = Some((value, data.to_vec())),
            _ => {
                fields.insert(name, String::from_utf8_lossy(&data).to_string());
            }
        }
    }
    Ok((file, fields))
}

pub fn binary_response(bytes: Vec<u8>, content_type: &str, filename: &str) -> Response {
    let disposition = format!("inline; filename=\"{}\"", safe_filename(filename));
    match Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(axum::body::Body::from(bytes))
    {
        Ok(response) => response,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub fn attachment_response(bytes: Vec<u8>, content_type: &str, filename: &str) -> Response {
    let disposition = format!("attachment; filename=\"{}\"", safe_filename(filename));
    match Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(axum::body::Body::from(bytes))
    {
        Ok(response) => response,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub fn safe_filename(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.trim_matches('-').is_empty() {
        "notevoice".to_string()
    } else {
        cleaned
    }
}

pub fn timestamp(ms: i64) -> String {
    let total_seconds = ms.max(0) / 1000;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}
