use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio_util::io::ReaderStream;
use url::Url;

use crate::error::{AppError, AppResult};

pub(crate) const NOTES_PATH: &str = "/api/v1/notes";
pub(crate) const NOTE_TAGS_PATH: &str = "/api/v1/note-tags";
pub(crate) const NOTE_ATTACHMENTS_PATH: &str = "/api/v1/note-attachments";
pub(crate) const NOTES_SNAPSHOT_PATH: &str = "/api/v1/notes/sync/snapshot";
pub(crate) const NOTES_CHANGES_PATH: &str = "/api/v1/notes/sync/changes";
pub(crate) const NOTES_STORAGE_PATH: &str = "/api/v1/notes/storage";

pub(crate) const CODE_NOTE_NOT_FOUND: i32 = 6001;
pub(crate) const CODE_REVISION_CONFLICT: i32 = 6002;
pub(crate) const CODE_TAG_NOT_FOUND: i32 = 6003;
pub(crate) const CODE_ATTACHMENT_NOT_FOUND: i32 = 6005;
pub(crate) const CODE_NOTE_STORAGE_LIMIT_REACHED: i32 = 6007;
pub(crate) const CODE_INVALID_NOTE_REFERENCE: i32 = 6008;
pub(crate) const CODE_SYNC_CURSOR_EXPIRED: i32 = 6009;
pub(crate) const CODE_ATTACHMENT_ID_UNAVAILABLE: i32 = 6011;
pub(crate) const CODE_NOTE_ID_UNAVAILABLE: i32 = 6012;

const CLIENT_TIMEOUT: Duration = Duration::from_secs(120);

/// Dedicated HTTP client for notes: attachment uploads and downloads can
/// exceed the short default timeout used for the interactive APIs.
#[derive(Clone)]
pub(crate) struct NotesHttpClient {
    developer: crate::developer::DeveloperState,
    client: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope<T> {
    code: i32,
    data: Option<T>,
    message: String,
}

impl NotesHttpClient {
    pub fn new() -> AppResult<Self> {
        let client = reqwest::Client::builder().timeout(CLIENT_TIMEOUT).build()?;
        Ok(Self { client, developer: crate::developer::DeveloperState::default() })
    }

    pub fn with_developer(mut self, developer: crate::developer::DeveloperState) -> Self {
        self.developer = developer;
        self
    }

    pub async fn get<T>(&self, base_url: &str, path: &str, token: &str) -> AppResult<T>
    where
        T: DeserializeOwned,
    {
        let request = self
            .client
            .get(endpoint(base_url, path)?)
            .bearer_auth(token);
        self.send_data(request).await
    }

    /// Performs a GET against an already-built absolute URL (used for
    /// requests with query strings such as sync pagination).
    pub async fn get_raw<T>(&self, url: &str, token: &str) -> AppResult<T>
    where
        T: DeserializeOwned,
    {
        let request = self.client.get(url.to_string()).bearer_auth(token);
        self.send_data(request).await
    }

    pub async fn post<Req, Res>(
        &self,
        base_url: &str,
        path: &str,
        body: &Req,
        token: &str,
    ) -> AppResult<Res>
    where
        Req: Serialize + ?Sized,
        Res: DeserializeOwned,
    {
        let request = self
            .client
            .post(endpoint(base_url, path)?)
            .bearer_auth(token)
            .json(body);
        self.send_data(request).await
    }

    pub async fn put<Req, Res>(
        &self,
        base_url: &str,
        path: &str,
        body: &Req,
        token: &str,
    ) -> AppResult<Res>
    where
        Req: Serialize + ?Sized,
        Res: DeserializeOwned,
    {
        let request = self
            .client
            .put(endpoint(base_url, path)?)
            .bearer_auth(token)
            .json(body);
        self.send_data(request).await
    }

    pub async fn delete<Res>(&self, base_url: &str, path: &str, token: &str) -> AppResult<Res>
    where
        Res: DeserializeOwned,
    {
        let request = self
            .client
            .delete(endpoint(base_url, path)?)
            .bearer_auth(token);
        self.send_data(request).await
    }

    pub async fn delete_ok(&self, base_url: &str, path: &str, token: &str) -> AppResult<()> {
        let request = self
            .client
            .delete(endpoint(base_url, path)?)
            .bearer_auth(token);
        self.send_ok(request).await
    }

    pub async fn upload_attachment(
        &self,
        base_url: &str,
        path: &str,
        token: &str,
        attachment_id: &str,
        kind: &str,
        sha256: &str,
        file_name: &str,
        file_path: &Path,
        size: u64,
    ) -> AppResult<AttachmentDto> {
        let media_type = infer_media_type(file_name, kind);
        let file = tokio::fs::File::open(file_path).await?;
        let body = reqwest::Body::wrap_stream(ReaderStream::new(file));
        let file_part = reqwest::multipart::Part::stream_with_length(body, size)
            .file_name(file_name.to_string())
            .mime_str(&media_type)?;
        let form = reqwest::multipart::Form::new()
            .text("attachmentId", attachment_id.to_string())
            .text("kind", kind.to_string())
            .text("sha256", sha256.to_string())
            .part("file", file_part);

        let request = self
            .client
            .post(endpoint(base_url, path)?)
            .bearer_auth(token)
            .multipart(form);
        self.send_data_with_extra(
            request,
            Some(serde_json::json!({
                "multipart": {
                    "attachmentId": attachment_id,
                    "kind": kind,
                    "sha256": sha256,
                    "fileName": file_name,
                    "size": size,
                }
            })),
        )
        .await
    }

    /// Downloads raw attachment content. Returns 304 when the provided
    /// ETag (if any) still matches.
    pub async fn download_attachment(
        &self,
        base_url: &str,
        path: &str,
        token: &str,
        if_none_match: Option<&str>,
    ) -> AppResult<Option<reqwest::Response>> {
        let mut request = self
            .client
            .get(endpoint(base_url, path)?)
            .bearer_auth(token);
        if let Some(etag) = if_none_match {
            request = request.header("If-None-Match", format!("\"{etag}\""));
        }

        let (response, tracked) = self.send_tracked(request, None).await?;
        let status = response.status();
        let resp_headers = tracked.as_ref().map(|_| {
            crate::developer::headers_to_json(
                response
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            )
        });
        let resp_content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);

        if status == reqwest::StatusCode::NOT_MODIFIED {
            record_notes_traffic(
                tracked,
                status.as_u16().to_string(),
                0,
                resp_headers,
                None,
                None,
            );
            return Ok(None);
        }
        if !status.is_success() {
            let payload = match response.text().await {
                Ok(payload) => payload,
                Err(error) => {
                    record_notes_traffic(
                        tracked,
                        "failed".to_string(),
                        0,
                        resp_headers,
                        None,
                        Some(&error.to_string()),
                    );
                    return Err(error.into());
                }
            };
            let resp_body =
                crate::developer::parse_text_body(payload.as_bytes(), resp_content_type.as_deref());
            record_notes_traffic(
                tracked,
                status.as_u16().to_string(),
                payload.len() as i64,
                resp_headers,
                resp_body,
                None,
            );
            return Err(parse_error_envelope(status, &payload));
        }

        let size_bytes = response.content_length().unwrap_or_default() as i64;
        if let Some(mut tracked) = tracked {
            tracked.merge_extra(serde_json::json!({"responseBodyOmitted": "binary"}));
            record_notes_traffic(
                Some(tracked),
                status.as_u16().to_string(),
                size_bytes,
                resp_headers,
                None,
                None,
            );
        }
        Ok(Some(response))
    }

    async fn send_data<T>(&self, request: reqwest::RequestBuilder) -> AppResult<T>
    where
        T: DeserializeOwned,
    {
        self.send_data_with_extra(request, None).await
    }

    async fn send_data_with_extra<T>(
        &self,
        request: reqwest::RequestBuilder,
        extra: Option<serde_json::Value>,
    ) -> AppResult<T>
    where
        T: DeserializeOwned,
    {
        let (status, payload) = self.send_text_tracked(request, extra).await?;

        if !status.is_success() {
            return Err(parse_error_envelope(status, &payload));
        }

        let envelope: ApiEnvelope<T> = serde_json::from_str(&payload)?;
        if envelope.code != 0 {
            return Err(AppError::protocol(envelope.code, envelope.message));
        }

        envelope
            .data
            .ok_or_else(|| AppError::message("response data is missing"))
    }

    async fn send_tracked(
        &self,
        request: reqwest::RequestBuilder,
        extra: Option<serde_json::Value>,
    ) -> AppResult<(reqwest::Response, Option<TrackedNotesRequest>)> {
        let request = request.build()?;
        let tracked = crate::developer::traffic_enabled().then(|| {
            let path = match request.url().query() {
                Some(query) => format!("{}?{query}", request.url().path()),
                None => request.url().path().to_string(),
            };
            let req_headers = crate::developer::headers_to_json(
                request
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            );
            let req_content_type = request
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok());
            let req_body = request
                .body()
                .and_then(|body| body.as_bytes())
                .and_then(|bytes| crate::developer::parse_text_body(bytes, req_content_type));
            TrackedNotesRequest {
                kind: format!("{} {}", request.method(), crate::developer::redact_path(&path)),
                started: Instant::now(),
                req_headers,
                req_body,
                extra,
            }
        });
        let fault = self.developer.consume_server_fault(request.url().path());
        let is_injected = fault.is_some();
        let response = match fault {
            Some(fault) => crate::network::http::injected_response(fault).await,
            None => self.client.execute(request).await,
        };
        match response {
            Ok(response) => {
                let tracked = tracked.map(|mut item| {
                    if is_injected {
                        item.merge_extra(serde_json::json!({"injected": true}));
                    }
                    item
                });
                Ok((response, tracked))
            }
            Err(error) => {
                if let Some(mut item) = tracked {
                    if is_injected {
                        item.merge_extra(serde_json::json!({"injected": true}));
                    }
                    record_notes_traffic(
                        Some(item),
                        "failed".to_string(),
                        0,
                        None,
                        None,
                        Some(&error.to_string()),
                    );
                }
                Err(error.into())
            }
        }
    }

    async fn send_text_tracked(
        &self,
        request: reqwest::RequestBuilder,
        extra: Option<serde_json::Value>,
    ) -> AppResult<(reqwest::StatusCode, String)> {
        let (response, tracked) = self.send_tracked(request, extra).await?;
        let status = response.status();
        let resp_headers = tracked.as_ref().map(|_| {
            crate::developer::headers_to_json(
                response
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            )
        });
        let resp_content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let payload = match response.text().await {
            Ok(payload) => payload,
            Err(error) => {
                record_notes_traffic(
                    tracked,
                    "failed".to_string(),
                    0,
                    resp_headers,
                    None,
                    Some(&error.to_string()),
                );
                return Err(error.into());
            }
        };
        if let Some(tracked) = tracked {
            let recorded_status = serde_json::from_str::<serde_json::Value>(&payload)
                .ok()
                .and_then(|value| value.get("code").and_then(serde_json::Value::as_i64))
                .filter(|code| *code != 0)
                .map(|code| code.to_string())
                .unwrap_or_else(|| status.as_u16().to_string());
            let resp_body =
                crate::developer::parse_text_body(payload.as_bytes(), resp_content_type.as_deref());
            record_notes_traffic(
                Some(tracked),
                recorded_status,
                payload.len() as i64,
                resp_headers,
                resp_body,
                None,
            );
        }
        Ok((status, payload))
    }

    async fn send_ok(&self, request: reqwest::RequestBuilder) -> AppResult<()> {
        let (status, payload) = self.send_text_tracked(request, None).await?;

        if !status.is_success() {
            return Err(parse_error_envelope(status, &payload));
        }

        let envelope: ApiEnvelope<serde_json::Value> = serde_json::from_str(&payload)?;
        if envelope.code != 0 {
            return Err(AppError::protocol(envelope.code, envelope.message));
        }
        Ok(())
    }
}

struct TrackedNotesRequest {
    kind: String,
    started: Instant,
    req_headers: serde_json::Value,
    req_body: Option<serde_json::Value>,
    extra: Option<serde_json::Value>,
}

impl TrackedNotesRequest {
    fn merge_extra(&mut self, patch: serde_json::Value) {
        let serde_json::Value::Object(patch_map) = patch else {
            return;
        };
        let mut base = match self.extra.take() {
            Some(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        for (key, value) in patch_map {
            base.insert(key, value);
        }
        self.extra = Some(serde_json::Value::Object(base));
    }
}

fn record_notes_traffic(
    tracked: Option<TrackedNotesRequest>,
    status: String,
    size_bytes: i64,
    resp_headers: Option<serde_json::Value>,
    resp_body: Option<serde_json::Value>,
    error: Option<&str>,
) {
    let Some(mut tracked) = tracked else {
        return;
    };
    if let Some(error) = error {
        tracked.merge_extra(serde_json::json!({"error": error}));
    }
    crate::developer::record_traffic(crate::developer::TrafficEvent {
        created_at: crate::models::unix_now_millis(),
        direction: "out".into(),
        category: "server".into(),
        route: Some("server".into()),
        kind: tracked.kind,
        size_bytes,
        status,
        duration_ms: tracked.started.elapsed().as_millis() as i64,
        detail: crate::developer::http_detail_json(
            Some(tracked.req_headers),
            resp_headers,
            tracked.extra,
        ),
        body: crate::developer::http_body_json(tracked.req_body, resp_body),
        ..Default::default()
    });
}

fn parse_error_envelope(status: reqwest::StatusCode, payload: &str) -> AppError {
    if let Ok(envelope) = serde_json::from_str::<ApiEnvelope<serde_json::Value>>(payload) {
        if envelope.code != 0 {
            return AppError::protocol(envelope.code, envelope.message);
        }
    }

    AppError::http_status(status)
}

fn endpoint(base_url: &str, path: &str) -> AppResult<String> {
    let base = Url::parse(base_url)?;
    Ok(base.join(path.trim_start_matches('/'))?.to_string())
}

fn infer_media_type(file_name: &str, kind: &str) -> String {
    let extension = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    let guessed = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => match kind {
            "image" => "image/png",
            _ => "application/octet-stream",
        },
    };

    guessed.to_string()
}

pub(crate) fn sha256_hex(content: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content);
    let digest = hasher.finalize();
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

// ---------- DTOs ----------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NoteDto {
    pub note_id: String,
    pub title: String,
    pub markdown: String,
    pub tag_ids: Vec<String>,
    pub attachments: Vec<AttachmentDto>,
    pub revision: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttachmentDto {
    pub attachment_id: String,
    pub kind: String,
    pub file_name: String,
    pub media_type: String,
    pub size: i64,
    pub sha256: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TagDto {
    pub tag_id: String,
    pub name: String,
    pub revision: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TagListDto {
    pub tags: Vec<TagDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateNoteRequest<'a> {
    pub note_id: &'a str,
    pub title: &'a str,
    pub markdown: &'a str,
    pub tag_ids: &'a [String],
    pub attachment_ids: &'a [String],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateNoteRequest<'a> {
    pub base_revision: i64,
    pub title: &'a str,
    pub markdown: &'a str,
    pub tag_ids: &'a [String],
    pub attachment_ids: &'a [String],
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NoteDeleteDto {
    pub note_id: String,
    pub revision: i64,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TagDeleteDto {
    pub tag_id: String,
    pub revision: i64,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnapshotDto {
    pub notes: Vec<NoteDto>,
    pub tags: Vec<TagDto>,
    pub next_page_token: Option<String>,
    pub cursor: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangeEntryDto {
    #[serde(rename = "type")]
    pub resource_type: String,
    pub operation: String,
    #[serde(default)]
    pub note: Option<NoteDto>,
    #[serde(default)]
    pub tag: Option<TagDto>,
    #[serde(default)]
    pub note_id: Option<String>,
    #[serde(default)]
    pub tag_id: Option<String>,
    #[serde(default)]
    pub revision: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangesDto {
    pub changes: Vec<ChangeEntryDto>,
    pub next_cursor: String,
    pub has_more: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageDto {
    pub used_bytes: i64,
    pub limit_bytes: i64,
    pub remaining_bytes: i64,
    pub attachment_bytes: i64,
    pub markdown_bytes: i64,
    pub max_attachment_bytes: i64,
    pub max_markdown_bytes: i64,
}
