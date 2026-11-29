//! The HTTP port and its two adapters. Neither follows redirects: the guard
//! follows them by hand so every hop is charged and checked.

use crate::urls::is_loopback_url;
use async_trait::async_trait;
use std::{sync::Arc, time::Duration};

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub cf_mitigated: Option<String>,
    pub location: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("HTTP transport error: {0}")]
pub struct TransportError(pub String);

/// One GET, no redirects followed.
#[async_trait]
pub trait HltvHttp: Send + Sync {
    async fn get(&self, url: &str, user_agent: &str) -> Result<HttpResponse, TransportError>;
}

/// Plain `reqwest`, used ONLY against loopback stand-in servers (tests, local
/// replays). Remote HLTV needs the `impersonate` feature.
pub struct ReqwestHttp {
    client: reqwest::Client,
}

impl ReqwestHttp {
    pub fn new() -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .expect("build reqwest client");
        Self { client }
    }
}

impl Default for ReqwestHttp {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl HltvHttp for ReqwestHttp {
    async fn get(&self, url: &str, user_agent: &str) -> Result<HttpResponse, TransportError> {
        let resp = self
            .client
            .get(url)
            .header(reqwest::header::USER_AGENT, user_agent)
            .header(reqwest::header::ACCEPT, "*/*")
            .header(reqwest::header::ACCEPT_LANGUAGE, "en-US;q=1.0")
            .send()
            .await
            .map_err(|e| TransportError(e.to_string()))?;
        let status = resp.status().as_u16();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let cf_mitigated = header("cf-mitigated");
        let location = header("location");
        let body = resp.text().await.map_err(|e| TransportError(e.to_string()))?;
        Ok(HttpResponse {
            status,
            cf_mitigated,
            location,
            body,
        })
    }
}

/// The transport for requests to `url`: plain for a loopback stand-in, the
/// iOS-impersonating client for anything else. A build without the
/// `impersonate` feature refuses remote HLTV.
pub fn build_transport(url: &str, ios_major: u8) -> Result<Arc<dyn HltvHttp>, TransportError> {
    if is_loopback_url(url) {
        return Ok(Arc::new(ReqwestHttp::new()));
    }
    #[cfg(feature = "impersonate")]
    {
        Ok(Arc::new(crate::impersonate::WreqIosHttp::for_ios_major(
            ios_major,
        )?))
    }
    #[cfg(not(feature = "impersonate"))]
    {
        let _ = ios_major;
        Err(TransportError(
            "remote HLTV requests need a build with the impersonating transport \
             (kallbet-ai: `--features hltv-impersonate`; see docs/deploy.md)"
                .into(),
        ))
    }
}
