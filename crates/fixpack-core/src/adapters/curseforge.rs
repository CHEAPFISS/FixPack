//! CurseForge API client for resolving modpack file metadata (M4.2b).
//!
//! Every API request sends the `x-api-key` header (the caller supplies the key
//! from the keyring or a session override). The metadata transport is
//! injectable via [`CurseForgeTransport`] so tests can provide programmable
//! JSON responses without network access.

use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use super::download::build_http_client;

const API_BASE: &str = "https://api.curseforge.com";
const MAX_ATTEMPTS: usize = 3;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CurseForgeError {
    #[error("Ключ CurseForge API недействителен или отсутствует (HTTP 401)")]
    InvalidKey,
    #[error("Доступ к CurseForge API запрещён (HTTP 403)")]
    Forbidden,
    #[error("CurseForge API ограничил частоту запросов (HTTP 429)")]
    RateLimited,
    #[error("Ошибка сети CurseForge: {0}")]
    Network(String),
    #[error("HTTP-ошибка CurseForge {status}: {context}")]
    Http { status: u16, context: String },
    #[error("Ошибка чтения ответа CurseForge: {0}")]
    Io(String),
    #[error("Некорректный ответ CurseForge API: {0}")]
    Api(String),
    #[error(
        "Мод запрещено распространять вне CurseForge — установите его через приложение CurseForge"
    )]
    DistributionDisabled,
    #[error("Файл CurseForge не найден (projectID={project_id}, fileID={file_id})")]
    NotFound { project_id: u64, file_id: u64 },
}

/// Resolved CurseForge file metadata used to build a download task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfFileMeta {
    pub project_id: u64,
    pub file_id: u64,
    pub display_name: String,
    pub file_name: String,
    pub file_length: Option<u64>,
    pub download_url: String,
    pub sha1: Option<String>,
}

/// Metadata API abstraction (injectable for tests).
pub trait CurseForgeMetadata {
    fn resolve_file(&self, project_id: u64, file_id: u64) -> Result<CfFileMeta, CurseForgeError>;
}

/// Raw HTTP response returned by a [`CurseForgeTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfHttpResponse {
    pub status: u16,
    pub body: String,
}

/// Low-level HTTP transport for the CurseForge API.
pub trait CurseForgeTransport {
    fn get_json(&self, url: &str, api_key: &str) -> Result<CfHttpResponse, CurseForgeError>;
}

/// Blocking reqwest transport; adds `x-api-key` and `Accept: application/json`.
pub struct ReqwestTransport {
    client: reqwest::blocking::Client,
}

impl ReqwestTransport {
    pub fn new() -> Result<Self, CurseForgeError> {
        let client = build_http_client()
            .map_err(|error| CurseForgeError::Network(format!("HTTP-клиент: {error}")))?;
        Ok(Self { client })
    }
}

impl CurseForgeTransport for ReqwestTransport {
    fn get_json(&self, url: &str, api_key: &str) -> Result<CfHttpResponse, CurseForgeError> {
        let response = self
            .client
            .get(url)
            .header("x-api-key", api_key)
            .header("Accept", "application/json")
            .send()
            .map_err(|error| CurseForgeError::Network(format!("{url}: {error}")))?;
        let status = response.status().as_u16();
        let body = response
            .text()
            .map_err(|error| CurseForgeError::Io(format!("{url}: {error}")))?;
        Ok(CfHttpResponse { status, body })
    }
}

/// CurseForge metadata client with modest retry/backoff for 429, 5xx and
/// network errors (3 attempts total, 200ms * attempt delay). `Retry-After` from
/// 429 responses is not honored: fixed backoff is enough for a single client.
pub struct CurseForgeApiClient {
    api_key: String,
    transport: Box<dyn CurseForgeTransport>,
    retry_delay: Duration,
}

impl CurseForgeApiClient {
    pub fn new(api_key: &str) -> Result<Self, CurseForgeError> {
        Ok(Self {
            api_key: api_key.trim().to_string(),
            transport: Box::new(ReqwestTransport::new()?),
            retry_delay: RETRY_BASE_DELAY,
        })
    }

    pub fn with_transport(api_key: &str, transport: Box<dyn CurseForgeTransport>) -> Self {
        Self {
            api_key: api_key.trim().to_string(),
            transport,
            retry_delay: RETRY_BASE_DELAY,
        }
    }

    pub fn with_transport_and_delay(
        api_key: &str,
        transport: Box<dyn CurseForgeTransport>,
        retry_delay: Duration,
    ) -> Self {
        Self {
            api_key: api_key.trim().to_string(),
            transport,
            retry_delay,
        }
    }

    fn url(project_id: u64, file_id: u64) -> String {
        format!("{API_BASE}/v1/mods/{project_id}/files/{file_id}")
    }
}

impl CurseForgeMetadata for CurseForgeApiClient {
    fn resolve_file(&self, project_id: u64, file_id: u64) -> Result<CfFileMeta, CurseForgeError> {
        let url = Self::url(project_id, file_id);
        let mut attempt = 0usize;
        loop {
            attempt += 1;
            let response = match self.transport.get_json(&url, &self.api_key) {
                Ok(response) => response,
                Err(CurseForgeError::Network(_)) if attempt < MAX_ATTEMPTS => {
                    std::thread::sleep(self.retry_delay * attempt as u32);
                    continue;
                }
                Err(error) => return Err(error),
            };
            match response.status {
                200..=299 => return parse_file_response(&response.body, project_id, file_id),
                401 => return Err(CurseForgeError::InvalidKey),
                403 => return Err(CurseForgeError::Forbidden),
                404 => {
                    return Err(CurseForgeError::NotFound {
                        project_id,
                        file_id,
                    });
                }
                429 => {
                    if attempt < MAX_ATTEMPTS {
                        std::thread::sleep(self.retry_delay * attempt as u32);
                        continue;
                    }
                    return Err(CurseForgeError::RateLimited);
                }
                status if (500..600).contains(&status) => {
                    if attempt < MAX_ATTEMPTS {
                        std::thread::sleep(self.retry_delay * attempt as u32);
                        continue;
                    }
                    let context = match api_error_detail(&response.body) {
                        Some(detail) => format!("{url}: {detail}"),
                        None => url.clone(),
                    };
                    return Err(CurseForgeError::Http { status, context });
                }
                status => {
                    let detail = api_error_detail(&response.body);
                    let context = match detail {
                        Some(detail) => format!("{url}: {detail}"),
                        None => url.clone(),
                    };
                    return Err(CurseForgeError::Http { status, context });
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct FileResponse {
    #[serde(default)]
    data: Option<RawFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    file_length: Option<u64>,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    hashes: Vec<RawHash>,
    #[serde(default)]
    allow_mod_distribution: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawHash {
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    algo: Option<i32>,
}

fn parse_file_response(
    body: &str,
    project_id: u64,
    file_id: u64,
) -> Result<CfFileMeta, CurseForgeError> {
    let parsed: FileResponse = serde_json::from_str(body).map_err(|error| {
        CurseForgeError::Api(format!("некорректный JSON ответа CurseForge: {error}"))
    })?;
    let raw = parsed
        .data
        .ok_or_else(|| CurseForgeError::Api("в ответе CurseForge нет поля data".to_string()))?;
    if raw.allow_mod_distribution == Some(false) {
        return Err(CurseForgeError::DistributionDisabled);
    }
    let download_url = raw
        .download_url
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
        .ok_or(CurseForgeError::DistributionDisabled)?;
    let file_name = raw
        .file_name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{project_id}-{file_id}"));
    if file_name.contains('/') || file_name.contains('\\') {
        return Err(CurseForgeError::Api(format!(
            "некорректное имя файла CurseForge «{file_name}»: разделители пути запрещены"
        )));
    }
    if let Err(error) = super::pack_archive::validate_relative_path(&file_name, false) {
        return Err(CurseForgeError::Api(format!(
            "некорректное имя файла CurseForge «{file_name}»: {error}"
        )));
    }
    let display_name = raw
        .display_name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| file_name.clone());
    let sha1 = raw
        .hashes
        .iter()
        .find(|hash| hash.algo == Some(1))
        .and_then(|hash| hash.value.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(CfFileMeta {
        project_id,
        file_id,
        display_name,
        file_name,
        file_length: raw.file_length,
        download_url,
        sha1,
    })
}

fn api_error_detail(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct ErrorEnvelope {
        #[serde(default)]
        error: Option<ErrorBody>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ErrorBody {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        code: Option<i64>,
        #[serde(default)]
        error_code: Option<i64>,
    }
    let parsed: ErrorEnvelope = serde_json::from_str(body).ok()?;
    let error = parsed.error?;
    let message = error
        .message
        .filter(|value| !value.trim().is_empty())
        .or_else(|| error.description.filter(|value| !value.trim().is_empty()));
    match (error.code.or(error.error_code), message) {
        (Some(code), Some(message)) => Some(format!("код {code}: {message}")),
        (None, Some(message)) => Some(message),
        (Some(code), None) => Some(format!("код {code}")),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct FakeTransport {
        responses: Arc<Mutex<VecDeque<Result<CfHttpResponse, CurseForgeError>>>>,
        calls: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<CfHttpResponse, CurseForgeError>>) -> Self {
            Self {
                responses: Arc::new(Mutex::new(responses.into())),
                calls: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CurseForgeTransport for FakeTransport {
        fn get_json(&self, url: &str, api_key: &str) -> Result<CfHttpResponse, CurseForgeError> {
            self.calls
                .lock()
                .unwrap()
                .push((url.to_string(), api_key.to_string()));
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(CurseForgeError::Api("нет ответа".to_string())))
        }
    }

    fn ok(body: &str) -> Result<CfHttpResponse, CurseForgeError> {
        Ok(CfHttpResponse {
            status: 200,
            body: body.to_string(),
        })
    }

    #[test]
    fn resolves_file_metadata_and_sha1() {
        let transport = FakeTransport::new(vec![ok(r#"{
          "data": {
            "id": 123,
            "modId": 42,
            "displayName": "JEI",
            "fileName": "jei-1.20.1.jar",
            "fileLength": 12345,
            "downloadUrl": "https://edge.forgecdn.net/files/1/2/jei.jar",
            "hashes": [{"value": "md5value", "algo": 2}, {"value": "aa11", "algo": 1}]
          }
        }"#)]);
        let client = CurseForgeApiClient::with_transport("test-key", Box::new(transport));
        let meta = client.resolve_file(42, 123).expect("resolve");
        assert_eq!(meta.project_id, 42);
        assert_eq!(meta.file_id, 123);
        assert_eq!(meta.display_name, "JEI");
        assert_eq!(meta.file_name, "jei-1.20.1.jar");
        assert_eq!(meta.file_length, Some(12345));
        assert_eq!(
            meta.download_url,
            "https://edge.forgecdn.net/files/1/2/jei.jar"
        );
        assert_eq!(meta.sha1.as_deref(), Some("aa11"));
    }

    #[test]
    fn distinguishes_http_errors() {
        let cases = [
            (401, CurseForgeError::InvalidKey),
            (403, CurseForgeError::Forbidden),
            (
                404,
                CurseForgeError::NotFound {
                    project_id: 7,
                    file_id: 8,
                },
            ),
        ];
        for (status, expected) in cases {
            let transport = FakeTransport::new(vec![Ok(CfHttpResponse {
                status,
                body: r#"{"error":{"code":999,"message":"detail"}}"#.to_string(),
            })]);
            let client = CurseForgeApiClient::with_transport("k", Box::new(transport));
            let error = client.resolve_file(7, 8).unwrap_err();
            assert_eq!(error, expected, "status {status}");
        }
    }

    #[test]
    fn empty_download_url_and_disabled_distribution_are_reported() {
        let transport = FakeTransport::new(vec![ok(
            r#"{"data":{"fileName":"a.jar","downloadUrl":"","hashes":[]}}"#,
        )]);
        let client = CurseForgeApiClient::with_transport("k", Box::new(transport));
        assert_eq!(
            client.resolve_file(1, 2).unwrap_err(),
            CurseForgeError::DistributionDisabled
        );

        let transport = FakeTransport::new(vec![ok(
            r#"{"data":{"fileName":"a.jar","allowModDistribution":false,"downloadUrl":"https://edge/ a.jar","hashes":[]}}"#,
        )]);
        let client = CurseForgeApiClient::with_transport("k", Box::new(transport));
        assert_eq!(
            client.resolve_file(1, 2).unwrap_err(),
            CurseForgeError::DistributionDisabled
        );
    }

    #[test]
    fn retries_429_then_succeeds() {
        let transport = FakeTransport::new(vec![
            Ok(CfHttpResponse {
                status: 429,
                body: String::new(),
            }),
            ok(PnrFile::JSON),
        ]);
        let client = CurseForgeApiClient::with_transport_and_delay(
            "retry-key",
            Box::new(transport),
            Duration::from_millis(0),
        );
        let meta = client.resolve_file(1, 2).expect("second attempt succeeds");
        assert_eq!(meta.file_name, "retry.jar");
    }

    #[test]
    fn retries_5xx_and_retries_network_errors() {
        let transport = FakeTransport::new(vec![
            Err(CurseForgeError::Network("reset".to_string())),
            Ok(CfHttpResponse {
                status: 503,
                body: r#"{"error":{"code":503,"message":"busy"}}"#.to_string(),
            }),
            ok(PnrFile::JSON),
        ]);
        let client = CurseForgeApiClient::with_transport_and_delay(
            "retry-key",
            Box::new(transport),
            Duration::from_millis(0),
        );
        let meta = client.resolve_file(1, 2).expect("third attempt succeeds");
        assert_eq!(meta.file_name, "retry.jar");
    }

    #[test]
    fn retry_exhaustion_reports_rate_limit_and_http_error() {
        let transport = FakeTransport::new(vec![
            Ok(CfHttpResponse {
                status: 429,
                body: String::new(),
            }),
            Ok(CfHttpResponse {
                status: 429,
                body: String::new(),
            }),
            Ok(CfHttpResponse {
                status: 429,
                body: String::new(),
            }),
        ]);
        let observer = transport.clone();
        let client =
            CurseForgeApiClient::with_transport_and_delay("k", Box::new(transport), Duration::ZERO);
        assert_eq!(
            client.resolve_file(1, 2).unwrap_err(),
            CurseForgeError::RateLimited
        );
        assert_eq!(observer.calls().len(), 3);

        let transport = FakeTransport::new(vec![
            Ok(CfHttpResponse {
                status: 500,
                body: r#"{"error":{"code":500,"message":"server error"}}"#.to_string(),
            }),
            Ok(CfHttpResponse {
                status: 500,
                body: r#"{"error":{"code":500,"message":"server error"}}"#.to_string(),
            }),
            Ok(CfHttpResponse {
                status: 500,
                body: r#"{"error":{"code":500,"message":"server error"}}"#.to_string(),
            }),
        ]);
        let observer = transport.clone();
        let client =
            CurseForgeApiClient::with_transport_and_delay("k", Box::new(transport), Duration::ZERO);
        let error = client.resolve_file(1, 2).unwrap_err();
        assert!(matches!(error, CurseForgeError::Http { status: 500, .. }));
        assert!(error.to_string().contains("server error"), "got {error}");
        assert_eq!(observer.calls().len(), 3);
    }

    struct PnrFile;
    impl PnrFile {
        const JSON: &'static str = r#"{
          "data": {
            "id": 2,
            "modId": 1,
            "displayName": "Retry",
            "fileName": "retry.jar",
            "fileLength": 10,
            "downloadUrl": "https://edge.forgecdn.net/retry.jar",
            "hashes": [{"value": "abcd", "algo": 1}]
          }
        }"#;
    }

    #[test]
    fn sends_api_key_header_via_transport() {
        let transport = FakeTransport::new(vec![ok(PnrFile::JSON)]);
        let observer = transport.clone();
        let client = CurseForgeApiClient::with_transport("secret-key", Box::new(transport));
        client.resolve_file(1, 2).expect("resolve");
        let calls = observer.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "https://api.curseforge.com/v1/mods/1/files/2");
        assert_eq!(calls[0].1, "secret-key");
    }

    #[test]
    fn unsafe_file_name_is_rejected_as_api_error() {
        for name in [
            "../evil.jar",
            "sub/evil.jar",
            "sub\\evil.jar",
            "/abs.jar",
            "C:evil.jar",
            ".",
        ] {
            let body = serde_json::json!({
                "data": {
                    "fileName": name,
                    "downloadUrl": "https://edge.forgecdn.net/x.jar",
                    "hashes": []
                }
            })
            .to_string();
            let transport = FakeTransport::new(vec![ok(&body)]);
            let client = CurseForgeApiClient::with_transport("k", Box::new(transport));
            let error = client.resolve_file(1, 2).unwrap_err();
            assert!(
                matches!(error, CurseForgeError::Api(_)),
                "name {name}: {error}"
            );
            assert!(error.to_string().contains("имя файла"), "got {error}");
        }
    }

    #[test]
    fn malformed_json_and_missing_data_are_api_errors() {
        let transport = FakeTransport::new(vec![ok("not json")]);
        let client = CurseForgeApiClient::with_transport("k", Box::new(transport));
        assert!(matches!(
            client.resolve_file(1, 2).unwrap_err(),
            CurseForgeError::Api(_)
        ));

        let transport = FakeTransport::new(vec![ok("{}")]);
        let client = CurseForgeApiClient::with_transport("k", Box::new(transport));
        assert!(matches!(
            client.resolve_file(1, 2).unwrap_err(),
            CurseForgeError::Api(_)
        ));

        let transport = FakeTransport::new(vec![Ok(CfHttpResponse {
            status: 418,
            body: r#"{"error":{"code":41,"message":"teapot"}}"#.to_string(),
        })]);
        let client = CurseForgeApiClient::with_transport("k", Box::new(transport));
        let error = client.resolve_file(1, 2).unwrap_err();
        assert!(matches!(error, CurseForgeError::Http { status: 418, .. }));
        assert!(error.to_string().contains("teapot"), "got {error}");
    }
}
