//! The HLTV stop alert by Telegram (optional): one message when a stop opens,
//! one when the operator clears it. Off unless both
//! `SIDECAR_ALERT_TELEGRAM_BOT_TOKEN` and `SIDECAR_ALERT_TELEGRAM_CHAT_ID` are
//! set. A failed send is logged (without the token, which is part of the Bot
//! API URL) and never blocks or fails collection or the clear command.

use crate::Instant;
use hltv_client::StopRecord;
use serde_json::json;
use std::time::Duration;

pub const TELEGRAM_API: &str = "https://api.telegram.org";
const TIMEOUT: Duration = Duration::from_secs(10);

/// Where the alert goes. `Debug` never shows the token.
#[derive(Clone, PartialEq, Eq)]
pub struct TelegramAlertConfig {
    pub bot_token: String,
    pub chat_id: String,
    /// The Bot API origin; tests point it at a local stand-in.
    pub api_base: String,
}

impl std::fmt::Debug for TelegramAlertConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramAlertConfig")
            .field("bot_token", &"[REDACTED]")
            .field("chat_id", &self.chat_id)
            .field("api_base", &self.api_base)
            .finish()
    }
}

impl TelegramAlertConfig {
    /// `None` when neither variable is set; an error when only one is.
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> crate::Result<Option<Self>> {
        let value = |name: &str| get(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        match (
            value("SIDECAR_ALERT_TELEGRAM_BOT_TOKEN"),
            value("SIDECAR_ALERT_TELEGRAM_CHAT_ID"),
        ) {
            (None, None) => Ok(None),
            (Some(bot_token), Some(chat_id)) => Ok(Some(Self {
                bot_token,
                chat_id,
                api_base: TELEGRAM_API.into(),
            })),
            _ => Err("set both SIDECAR_ALERT_TELEGRAM_BOT_TOKEN and SIDECAR_ALERT_TELEGRAM_CHAT_ID, or neither".into()),
        }
    }
}

/// `https://www.hltv.org/matches/1/x?y=1#z` -> `/matches/1/x`.
pub fn path_only(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.find('/').map_or("/", |i| &rest[i..]);
    path.split(['?', '#']).next().unwrap_or(path)
}

pub fn stop_message(stop: &StopRecord) -> String {
    format!(
        "KallBet sidecar: HLTV collection STOPPED at {} UTC after HTTP {} ({}) on {}. \
         All HLTV requests are halted, no retry. Clear with `kallbet-ai hltv clear-stop`.",
        stop.at.format("%Y-%m-%d %H:%M:%S"),
        stop.status,
        stop.reason,
        path_only(&stop.url)
    )
}

pub fn cleared_message(stop: &StopRecord, cleared_at: Instant, note: &str) -> String {
    format!(
        "KallBet sidecar: HLTV stop of {} UTC (HTTP {} on {}) cleared at {} UTC: {}. Requests may resume.",
        stop.at.format("%Y-%m-%d %H:%M:%S"),
        stop.status,
        path_only(&stop.url),
        cleared_at.format("%Y-%m-%d %H:%M:%S"),
        note
    )
}

pub struct TelegramAlert {
    config: TelegramAlertConfig,
    client: reqwest::Client,
}

impl TelegramAlert {
    pub fn new(config: TelegramAlertConfig) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            config,
            client: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .build()
                .expect("an HTTP client with default TLS settings"),
        }
    }

    /// Sends `text`; logs a failure and returns whether it was delivered.
    pub async fn send(&self, text: &str) -> bool {
        let url = format!(
            "{}/bot{}/sendMessage",
            self.config.api_base.trim_end_matches('/'),
            self.config.bot_token
        );
        let result = self
            .client
            .post(url)
            .json(&json!({"chat_id": self.config.chat_id, "text": text}))
            .send()
            .await;
        match result {
            Ok(resp) if resp.status().is_success() => true,
            Ok(resp) => {
                tracing::warn!(status = resp.status().as_u16(), "HLTV alert: Telegram refused the message");
                false
            }
            Err(e) => {
                // The error's URL carries the token: drop it.
                tracing::warn!(error = %e.without_url(), "HLTV alert: could not reach Telegram");
                false
            }
        }
    }
}
