//! Embedding backends.

use std::time::Duration;

use pm_types::{PmError, PmResult, ProviderError};

/// Turns texts into vectors. Implementations must return one vector per input,
/// in order. Vectors need not be normalised.
#[async_trait::async_trait]
pub trait Embedder: Send + Sync {
    /// Stable id of the model/config (vectors from different ids are never mixed).
    fn id(&self) -> String;
    async fn embed(&self, texts: &[String]) -> PmResult<Vec<Vec<f32>>>;
}

/// OpenAI-compatible `POST {base_url}/embeddings` (OpenAI, Ollama `/v1`, LM Studio,
/// OpenRouter, Mistral, Voyage-compatible gateways...).
pub struct OpenAiEmbedder {
    base_url: String,
    api_key: Option<String>,
    model: String,
    dimensions: Option<u32>,
    batch: usize,
    http: reqwest::Client,
}

impl OpenAiEmbedder {
    /// `base_url` like `https://api.openai.com/v1` (trailing slash optional).
    pub fn new(base_url: impl Into<String>, api_key: Option<String>, model: impl Into<String>) -> PmResult<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| PmError::other(format!("http client: {e}")))?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
            model: model.into(),
            dimensions: None,
            batch: 64,
            http,
        })
    }
    /// Ask the API to shorten vectors (text-embedding-3 family).
    pub fn with_dimensions(mut self, d: u32) -> Self {
        self.dimensions = Some(d);
        self
    }
    pub fn with_batch_size(mut self, n: usize) -> Self {
        self.batch = n.max(1);
        self
    }

    async fn embed_batch(&self, texts: &[String]) -> PmResult<Vec<Vec<f32>>> {
        let mut body = serde_json::json!({ "model": self.model, "input": texts });
        if let Some(d) = self.dimensions {
            body["dimensions"] = d.into();
        }
        let mut req = self.http.post(format!("{}/embeddings", self.base_url)).json(&body);
        if let Some(k) = &self.api_key {
            req = req.bearer_auth(k);
        }
        let resp = req.send().await.map_err(|e| ProviderError::network(format!("embeddings: {e}")))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| ProviderError::network(format!("embeddings: {e}")))?;
        if !status.is_success() {
            let msg: String = text.chars().take(300).collect();
            let err = match status.as_u16() {
                401 | 403 => ProviderError::Auth { message: msg },
                429 => ProviderError::RateLimited { retry_after_ms: None, message: msg },
                400..=499 => ProviderError::BadRequest { message: msg },
                s => ProviderError::Server { status: s, message: msg },
            };
            return Err(err.into());
        }
        parse_embeddings(&text, texts.len())
    }
}

pub(crate) fn parse_embeddings(body: &str, expected: usize) -> PmResult<Vec<Vec<f32>>> {
    let v: serde_json::Value = serde_json::from_str(body)?;
    let data = v
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| PmError::other("embeddings response has no `data` array"))?;
    let mut items: Vec<(usize, Vec<f32>)> = Vec::with_capacity(data.len());
    for (pos, d) in data.iter().enumerate() {
        let idx = d.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).unwrap_or(pos);
        let emb = d
            .get("embedding")
            .and_then(|e| e.as_array())
            .ok_or_else(|| PmError::other("embedding item without `embedding` array"))?;
        items.push((idx, emb.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()));
    }
    items.sort_by_key(|(i, _)| *i);
    if items.len() != expected {
        return Err(PmError::other(format!("embeddings count mismatch: got {}, expected {expected}", items.len())));
    }
    // indexes must be exactly 0..expected, otherwise vectors would be attached to the wrong texts
    if items.iter().enumerate().any(|(pos, (idx, _))| pos != *idx) {
        return Err(PmError::other("embeddings response has duplicate or out-of-range indexes"));
    }
    Ok(items.into_iter().map(|(_, e)| e).collect())
}

#[async_trait::async_trait]
impl Embedder for OpenAiEmbedder {
    fn id(&self) -> String {
        format!("openai:{}:{}:{}", self.base_url, self.model, self.dimensions.unwrap_or(0))
    }
    async fn embed(&self, texts: &[String]) -> PmResult<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(self.batch) {
            out.extend(self.embed_batch(batch).await?);
        }
        Ok(out)
    }
}

pub(crate) fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
}

pub(crate) fn to_blob(v: &[f32]) -> Vec<u8> {
    let mut b = Vec::with_capacity(v.len() * 4);
    for x in v {
        b.extend_from_slice(&x.to_le_bytes());
    }
    b
}

pub(crate) fn dot_blob(q: &[f32], blob: &[u8]) -> Option<f32> {
    if blob.len() != q.len() * 4 {
        return None;
    }
    let mut s = 0.0f32;
    for (i, c) in blob.chunks_exact(4).enumerate() {
        s += q[i] * f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_orders_by_index() {
        let body = r#"{"data":[{"index":1,"embedding":[0,1]},{"index":0,"embedding":[1,0]}]}"#;
        let v = parse_embeddings(body, 2).unwrap();
        assert_eq!(v[0], vec![1.0, 0.0]);
        assert!(parse_embeddings(body, 3).is_err());
        assert!(parse_embeddings("{}", 1).is_err());
        let dup = r#"{"data":[{"index":0,"embedding":[0,1]},{"index":0,"embedding":[1,0]}]}"#;
        assert!(parse_embeddings(dup, 2).is_err());
        let gap = r#"{"data":[{"index":0,"embedding":[0,1]},{"index":5,"embedding":[1,0]}]}"#;
        assert!(parse_embeddings(gap, 2).is_err());
    }

    #[test]
    fn blob_roundtrip_cosine() {
        let mut a = vec![3.0, 4.0];
        normalize(&mut a);
        let b = to_blob(&a);
        let d = dot_blob(&a, &b).unwrap();
        assert!((d - 1.0).abs() < 1e-5);
        assert!(dot_blob(&[1.0], &b).is_none());
    }
}
