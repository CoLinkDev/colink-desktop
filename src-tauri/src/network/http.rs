use std::time::{Duration, Instant};

use reqwest::RequestBuilder;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::error::{AppError, AppResult};

fn traffic_category_for_path(path: &str) -> &'static str {
    if path.starts_with("/api/v1/tunnels") {
        "tunnel"
    } else {
        "server"
    }
}

#[derive(Clone)]
pub struct HttpClient {
    pub(crate) developer: crate::developer::DeveloperState,
    client: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope {
    code: i32,
    data: Option<Value>,
    message: String,
}

#[derive(Debug, Deserialize)]
struct ApiStatusEnvelope {
    code: i32,
    message: String,
}

impl HttpClient {
    pub fn new() -> AppResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()?;

        Ok(Self { client, developer: crate::developer::DeveloperState::default() })
    }

    pub fn with_developer(mut self, developer: crate::developer::DeveloperState) -> Self {
        self.developer = developer;
        self
    }

    pub async fn get<T>(
        &self,
        base_url: &str,
        path: &str,
        access_token: Option<&str>,
    ) -> AppResult<T>
    where
        T: DeserializeOwned,
    {
        let request = self.authorized(
            self.client.get(Self::endpoint(base_url, path)?),
            access_token,
        );
        self.send_data(request).await
    }

    pub async fn post<Req, Res>(
        &self,
        base_url: &str,
        path: &str,
        body: &Req,
        access_token: Option<&str>,
    ) -> AppResult<Res>
    where
        Req: Serialize + ?Sized,
        Res: DeserializeOwned,
    {
        let request = self
            .authorized(
                self.client.post(Self::endpoint(base_url, path)?),
                access_token,
            )
            .json(body);

        self.send_data(request).await
    }

    pub async fn post_empty<Req>(
        &self,
        base_url: &str,
        path: &str,
        body: &Req,
        access_token: Option<&str>,
    ) -> AppResult<()>
    where
        Req: Serialize + ?Sized,
    {
        let request = self
            .authorized(
                self.client.post(Self::endpoint(base_url, path)?),
                access_token,
            )
            .json(body);

        self.send_empty(request).await
    }

    pub async fn put_empty<Req>(
        &self,
        base_url: &str,
        path: &str,
        body: &Req,
        access_token: Option<&str>,
    ) -> AppResult<()>
    where
        Req: Serialize + ?Sized,
    {
        let request = self
            .authorized(
                self.client.put(Self::endpoint(base_url, path)?),
                access_token,
            )
            .json(body);

        self.send_empty(request).await
    }

    pub async fn delete_empty(
        &self,
        base_url: &str,
        path: &str,
        access_token: Option<&str>,
    ) -> AppResult<()> {
        let request = self.authorized(
            self.client.delete(Self::endpoint(base_url, path)?),
            access_token,
        );

        self.send_empty(request).await
    }

    fn authorized(&self, request: RequestBuilder, access_token: Option<&str>) -> RequestBuilder {
        match access_token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    fn endpoint(base_url: &str, path: &str) -> AppResult<String> {
        let base = Url::parse(base_url)?;
        Ok(base.join(path.trim_start_matches('/'))?.to_string())
    }

    async fn send_data<T>(&self, request: RequestBuilder) -> AppResult<T>
    where
        T: DeserializeOwned,
    {
        let (status, payload) = self.send_raw(request).await?;
        let envelope: ApiEnvelope = Self::parse_envelope(status, &payload)?;

        if envelope.code != 0 {
            return Err(AppError::protocol(envelope.code, envelope.message));
        }

        if !status.is_success() {
            return Err(AppError::http_status(status));
        }

        let data = envelope
            .data
            .ok_or_else(|| AppError::message("response data is missing"))?;
        Ok(serde_json::from_value(data)?)
    }

    async fn send_empty(&self, request: RequestBuilder) -> AppResult<()> {
        let (status, payload) = self.send_raw(request).await?;
        let envelope: ApiStatusEnvelope = Self::parse_envelope(status, &payload)?;

        if envelope.code != 0 {
            return Err(AppError::protocol(envelope.code, envelope.message));
        }

        if !status.is_success() {
            return Err(AppError::http_status(status));
        }

        Ok(())
    }

    async fn send_raw(&self, request: RequestBuilder) -> AppResult<(reqwest::StatusCode, String)> {
        let built = request.build()?;
        let traffic = crate::developer::traffic_enabled().then(|| {
            let path = match built.url().query() {
                Some(query) => format!("{}?{query}", built.url().path()),
                None => built.url().path().to_string(),
            };
            let req_headers = crate::developer::headers_to_json(
                built
                    .headers()
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_bytes())),
            );
            let req_content_type = built
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok());
            let req_body = built
                .body()
                .and_then(|body| body.as_bytes())
                .and_then(|bytes| crate::developer::parse_text_body(bytes, req_content_type));
            (
                built.method().to_string(),
                crate::developer::redact_path(&path),
                Instant::now(),
                req_headers,
                req_body,
            )
        });
        let fault = self.developer.consume_server_fault(built.url().path());
        let is_injected = fault.is_some();
        let response = match fault {
            Some(fault) => injected_response(fault).await,
            None => self.client.execute(built).await,
        };
        match response {
            Ok(response) => {
                let status = response.status();
                let resp_headers = traffic.as_ref().map(|_| {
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
                        if let Some((method, path, started, req_headers, req_body)) = traffic {
                            let mut extra = serde_json::Map::new();
                            extra.insert(
                                "error".to_string(),
                                serde_json::Value::String(error.to_string()),
                            );
                            if is_injected {
                                extra.insert("injected".to_string(), serde_json::Value::Bool(true));
                            }
                            crate::developer::record_traffic(crate::developer::TrafficEvent {
                                created_at: crate::models::unix_now_millis(),
                                direction: "out".into(),
                                category: traffic_category_for_path(&path).into(),
                                route: Some("server".into()),
                                kind: format!("{method} {path}"),
                                status: "failed".into(),
                                duration_ms: started.elapsed().as_millis() as i64,
                                detail: crate::developer::http_detail_json(
                                    Some(req_headers),
                                    resp_headers,
                                    Some(serde_json::Value::Object(extra)),
                                ),
                                body: crate::developer::http_body_json(req_body, None),
                                ..Default::default()
                            });
                        }
                        return Err(error.into());
                    }
                };
                if let Some((method, path, started, req_headers, req_body)) = traffic {
                    let recorded_status = serde_json::from_str::<serde_json::Value>(&payload)
                        .ok()
                        .and_then(|value| value.get("code").and_then(serde_json::Value::as_i64))
                        .filter(|code| *code != 0)
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| status.as_u16().to_string());
                    let resp_body = crate::developer::parse_text_body(
                        payload.as_bytes(),
                        resp_content_type.as_deref(),
                    );
                    let extra = is_injected.then(|| serde_json::json!({"injected": true}));
                    crate::developer::record_traffic(crate::developer::TrafficEvent {
                        created_at: crate::models::unix_now_millis(),
                        direction: "out".into(),
                        category: traffic_category_for_path(&path).into(),
                        route: Some("server".into()),
                        kind: format!("{method} {path}"),
                        size_bytes: payload.len() as i64,
                        status: recorded_status,
                        duration_ms: started.elapsed().as_millis() as i64,
                        detail: crate::developer::http_detail_json(
                            Some(req_headers),
                            resp_headers,
                            extra,
                        ),
                        body: crate::developer::http_body_json(req_body, resp_body),
                        ..Default::default()
                    });
                }
                Ok((status, payload))
            }
            Err(error) => {
                if let Some((method, path, started, req_headers, req_body)) = traffic {
                    let mut extra = serde_json::Map::new();
                    extra.insert(
                        "error".to_string(),
                        serde_json::Value::String(error.to_string()),
                    );
                    if is_injected {
                        extra.insert("injected".to_string(), serde_json::Value::Bool(true));
                    }
                    crate::developer::record_traffic(crate::developer::TrafficEvent {
                        created_at: crate::models::unix_now_millis(),
                        direction: "out".into(),
                        category: traffic_category_for_path(&path).into(),
                        route: Some("server".into()),
                        kind: format!("{method} {path}"),
                        status: "failed".into(),
                        duration_ms: started.elapsed().as_millis() as i64,
                        detail: crate::developer::http_detail_json(
                            Some(req_headers),
                            None,
                            Some(serde_json::Value::Object(extra)),
                        ),
                        body: crate::developer::http_body_json(req_body, None),
                        ..Default::default()
                    });
                }
                Err(error.into())
            }
        }
    }

    fn parse_envelope<T>(status: reqwest::StatusCode, payload: &str) -> AppResult<T>
    where
        T: DeserializeOwned,
    {
        match serde_json::from_str(payload) {
            Ok(envelope) => Ok(envelope),
            Err(_) if !status.is_success() => Err(AppError::http_status(status)),
            Err(error) => Err(error.into()),
        }
    }
}

/// Produce the same response/error types consumed by ordinary server calls.
pub(crate) async fn injected_response(fault: crate::developer::ServerFaultError) -> Result<reqwest::Response, reqwest::Error> {
    use crate::developer::ServerFaultError;
    let (status, body) = match fault {
        ServerFaultError::Http401 => (401, String::new()),
        ServerFaultError::Http503 => (503, String::new()),
        ServerFaultError::InvalidResponse => (200, "invalid JSON".to_string()),
        ServerFaultError::Code(code) => (400, serde_json::json!({"code": code, "message": "developer fault"}).to_string()),
        ServerFaultError::Timeout => {
            let stream = futures_util::stream::once(async {
                Err::<bytes::Bytes, _>(std::io::Error::new(std::io::ErrorKind::TimedOut, "developer timeout"))
            });
            let response: reqwest::Response = hyper::Response::new(reqwest::Body::wrap_stream(stream)).into();
            return Err(response.bytes().await.expect_err("timeout body always fails"));
        }
    };
    Ok(hyper::Response::builder().status(status).body(body).expect("valid injected response").into())
}

#[cfg(test)]
mod tests {
    use super::traffic_category_for_path;

    #[tokio::test]
    async fn injected_server_errors_use_real_response_parser_and_timeout_type() {
        use super::*;
        use crate::developer::*;
        let state = DeveloperState::default();
        let client = HttpClient::new().unwrap().with_developer(state.clone());
        for fault in [ServerFaultError::Http401, ServerFaultError::Http503, ServerFaultError::InvalidResponse, ServerFaultError::Code(1030), ServerFaultError::Timeout] {
            state.update_faults(FaultSettings { server: Some(ServerFault {
                path_prefix: "/api/v1/".into(), error: fault.clone(), remaining: 1, fired: 0,
            }), ..Default::default() });
            // The endpoint has no listener: a network send cannot produce the expected responses.
            let error = client.get::<serde_json::Value>("http://127.0.0.1:1", "/api/v1/devices", Some("token")).await.unwrap_err();
            match fault {
                ServerFaultError::Http401 => assert!(crate::service::is_auth_error(&error)),
                ServerFaultError::Http503 => assert!(error.is_http_status(reqwest::StatusCode::SERVICE_UNAVAILABLE)),
                ServerFaultError::InvalidResponse => assert!(matches!(error, AppError::Json(_))),
                ServerFaultError::Code(1030) => assert!(matches!(error, AppError::Protocol { code: 1030, .. })),
                ServerFaultError::Timeout => assert!(matches!(error, AppError::Network(ref error) if error.is_timeout())),
                _ => unreachable!(),
            }
            assert_eq!(state.snapshot().faults.server.unwrap().fired, 1);
        }
    }

    #[test]
    fn maps_main_rest_categories() {
        assert_eq!(traffic_category_for_path("/api/v1/devices"), "server");
        assert_eq!(
            traffic_category_for_path("/api/v1/tunnels/availability"),
            "tunnel"
        );
    }
}
