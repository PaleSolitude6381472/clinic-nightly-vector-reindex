use reqwest::{header::RETRY_AFTER, Method, StatusCode};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{env, time::Duration};
use thiserror::Error;
use tokio::time::sleep;

pub const BASE_URL: &str = "https://api.infrai.cc";
pub const OPENAI_BASE_URL: &str = "https://api.infrai.cc/v1";

#[derive(Clone)]
pub struct InfraiClient {
    http: reqwest::Client,
    api_key: String,
    base_url: String,
}

#[derive(Debug, Error)]
pub enum InfraiError {
    #[error("INFRAI_API_KEY is required")]
    MissingKey,
    #[error("request transport failed: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("Infrai returned {code}: {message}")]
    Rejected {
        code: String,
        message: String,
        status: u16,
    },
    #[error("Infrai response could not be decoded: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("Infrai HTTP response was {0}")]
    Http(u16),
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    ok: bool,
    data: Option<T>,
    error: Option<ApiError>,
    #[allow(dead_code)]
    metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ApiError {
    code: String,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
pub struct ScrapedPage {
    #[serde(alias = "text", alias = "markdown")]
    pub content: String,
}

#[derive(Debug, Deserialize)]
struct EmbeddingList {
    data: Vec<EmbeddingItem>,
}

#[derive(Debug, Deserialize)]
struct EmbeddingItem {
    embedding: Vec<f32>,
}

#[derive(Debug, Deserialize)]
pub struct CreatedJob {
    pub job_id: String,
}

impl InfraiClient {
    pub fn from_env() -> Result<Self, InfraiError> {
        let api_key = env::var("INFRAI_API_KEY").map_err(|_| InfraiError::MissingKey)?;
        Ok(Self {
            http: reqwest::Client::new(),
            api_key,
            base_url: BASE_URL.to_owned(),
        })
    }

    pub async fn create_collection(
        &self,
        collection: &str,
        dimension: usize,
    ) -> Result<Value, InfraiError> {
        self.enveloped(
            Method::POST,
            "/v1/vector/collection/create",
            json!({
                "collection": collection,
                "dimension": dimension,
                "metric": "cosine",
                "metadata": {"purpose": "patient-education-search"}
            }),
            Some(&format!("collection-{collection}")),
        )
        .await
    }

    pub async fn scrape(&self, url: &str) -> Result<ScrapedPage, InfraiError> {
        self.enveloped(
            Method::POST,
            "/v1/web/scrape",
            json!({"url": url, "format": "markdown"}),
            None,
        )
        .await
    }

    pub async fn embed(&self, input: &str) -> Result<Vec<f32>, InfraiError> {
        let result: EmbeddingList = self
            .openai_compatible(
                Method::POST,
                "/v1/embeddings",
                json!({"model": "text-embedding-3-small", "input": input}),
            )
            .await?;
        result
            .data
            .into_iter()
            .next()
            .map(|item| item.embedding)
            .ok_or_else(|| {
                InfraiError::Decode(serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "embedding list was empty",
                )))
            })
    }

    pub async fn upsert(
        &self,
        collection: &str,
        document_id: &str,
        embedding: Vec<f32>,
        source_url: &str,
    ) -> Result<Value, InfraiError> {
        self.enveloped(
            Method::POST,
            "/v1/vector/upsert",
            json!({
                "collection": collection,
                "vectors": [{
                    "id": document_id,
                    "values": embedding,
                    "metadata": {"source_url": source_url, "audience": "patient"}
                }]
            }),
            Some(&format!("reindex-{document_id}")),
        )
        .await
    }

    pub async fn create_schedule(
        &self,
        cron_expr: &str,
        task: &str,
    ) -> Result<CreatedJob, InfraiError> {
        self.enveloped(
            Method::POST,
            "/v1/cron/create",
            json!({"cron_expr": cron_expr, "task": task}),
            Some(&format!("nightly-{task}")),
        )
        .await
    }

    async fn enveloped<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Value,
        idempotency_key: Option<&str>,
    ) -> Result<T, InfraiError> {
        for attempt in 0..4 {
            let mut request = self
                .http
                .request(method.clone(), format!("{}{}", self.base_url, path))
                .bearer_auth(&self.api_key)
                .json(&body);
            if let Some(key) = idempotency_key {
                request = request.header("Idempotency-Key", key);
            }
            let response = request.send().await?;
            let status = response.status();
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok());
            let bytes = response.bytes().await?;
            let envelope = serde_json::from_slice::<Envelope<T>>(&bytes);

            if status == StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
                sleep(Duration::from_secs(retry_after.unwrap_or(1_u64 << attempt))).await;
                continue;
            }

            match envelope {
                Ok(env) if !env.ok => {
                    let error = env.error.unwrap_or(ApiError {
                        code: "REQUEST_REJECTED".to_owned(),
                        message: "request was rejected".to_owned(),
                    });
                    return Err(InfraiError::Rejected {
                        code: error.code,
                        message: error.message,
                        status: status.as_u16(),
                    });
                }
                Ok(_) if status.is_server_error() => {
                    return Err(InfraiError::Http(status.as_u16()));
                }
                Ok(env) => {
                    return env.data.ok_or_else(|| {
                        InfraiError::Decode(serde_json::Error::io(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "successful envelope omitted data",
                        )))
                    });
                }
                Err(_) if status.is_server_error() => {
                    return Err(InfraiError::Http(status.as_u16()));
                }
                Err(error) => return Err(InfraiError::Decode(error)),
            }
        }
        unreachable!("retry loop always returns")
    }

    async fn openai_compatible<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<T, InfraiError> {
        for attempt in 0..4 {
            let response = self
                .http
                .request(
                    method.clone(),
                    format!("{OPENAI_BASE_URL}{}", path.trim_start_matches("/v1")),
                )
                .bearer_auth(&self.api_key)
                .json(&body)
                .send()
                .await?;
            let status = response.status();
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok());
            let bytes = response.bytes().await?;

            if status == StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
                sleep(Duration::from_secs(retry_after.unwrap_or(1_u64 << attempt))).await;
                continue;
            }
            if status.is_server_error() {
                return Err(InfraiError::Http(status.as_u16()));
            }
            return Ok(serde_json::from_slice(&bytes)?);
        }
        unreachable!("retry loop always returns")
    }
}
