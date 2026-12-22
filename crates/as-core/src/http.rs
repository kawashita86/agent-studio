//! The one HTTP GET the program needs (the update check), behind a trait so tests never touch
//! the network.

use std::time::Duration;

/// One GET without credentials.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub url: String,
    /// The headers, in order.
    pub headers: Vec<(String, String)>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// The `Retry-After` header, as sent.
    pub retry_after: Option<String>,
    pub body: String,
}

/// Any transport failure (timeout, DNS, TLS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpError;

pub trait HttpClient: Send + Sync {
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError>;
}

/// The real client: `reqwest` (blocking, rustls). Built on first use so that constructing it
/// costs nothing; call it from a blocking thread, never from async code.
#[derive(Default)]
pub struct ReqwestHttp {
    client: std::sync::OnceLock<Option<reqwest::blocking::Client>>,
}

impl ReqwestHttp {
    pub fn new() -> Self {
        Self::default()
    }
}

impl HttpClient for ReqwestHttp {
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
        let client = self
            .client
            .get_or_init(|| {
                reqwest::blocking::Client::builder()
                    .timeout(request.timeout)
                    .build()
                    .ok()
            })
            .as_ref()
            .ok_or(HttpError)?;
        let mut builder = client.get(&request.url).timeout(request.timeout);
        for (k, v) in &request.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let response = builder.send().map_err(|_| HttpError)?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        // Cap the body: this is a small JSON document.
        let body = {
            use std::io::Read;
            let mut bytes = Vec::new();
            response
                .take(4 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|_| HttpError)?;
            String::from_utf8_lossy(&bytes).into_owned()
        };
        Ok(HttpResponse {
            status,
            retry_after,
            body,
        })
    }
}
