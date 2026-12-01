//! `wreq` + `wreq-util` iOS-impersonating transport (feature `impersonate`):
//! Safari iOS TLS/HTTP2 fingerprint with the HLTV app's own User-Agent and
//! headers. Automatic redirects are off so the guard charges every hop and
//! checks its path.

use crate::transport::{HltvHttp, HttpResponse, TransportError};
use async_trait::async_trait;
use std::time::Duration;
use wreq::{Client, header, redirect};
use wreq_util::{Emulation, Platform, Profile};

pub struct WreqIosHttp {
    client: Client,
}

impl WreqIosHttp {
    pub fn for_ios_major(major: u8) -> Result<Self, TransportError> {
        let profile = if major <= 16 {
            Profile::SafariIos16_5
        } else {
            Profile::SafariIos17_2
        };
        let emulation = Emulation::builder()
            .profile(profile)
            .platform(Platform::IOS)
            .headers(false)
            .build();
        let client = Client::builder()
            .emulation(emulation)
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| TransportError(e.to_string()))?;
        Ok(Self { client })
    }
}

#[async_trait]
impl HltvHttp for WreqIosHttp {
    async fn get(&self, url: &str, user_agent: &str) -> Result<HttpResponse, TransportError> {
        let resp = self
            .client
            .get(url)
            .header(header::USER_AGENT, user_agent)
            .header(header::ACCEPT, "*/*")
            .header(header::ACCEPT_LANGUAGE, "en-US;q=1.0")
            .header(header::ACCEPT_ENCODING, "br;q=1.0, gzip;q=0.9, deflate;q=0.8")
            .send()
            .await
            .map_err(|e| TransportError(e.to_string()))?;
        let status = resp.status().as_u16();
        let cf_mitigated = resp
            .headers()
            .get("cf-mitigated")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let location = resp
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = resp.text().await.map_err(|e| TransportError(e.to_string()))?;
        Ok(HttpResponse {
            status,
            cf_mitigated,
            location,
            body,
        })
    }
}
