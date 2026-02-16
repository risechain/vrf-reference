use anyhow::Result;
use reqwest::Client;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{error, debug};

/// Simplified observability client that sends data to our API
#[derive(Clone)]
pub struct SimpleObservabilityClient {
    api_url: String,
    client: Client,
}

impl SimpleObservabilityClient {
    pub fn new(api_base_url: String) -> Self {
        Self {
            api_url: api_base_url,
            client: Client::new(),
        }
    }

    /// Send a VRF metric (fire-and-forget)
    pub fn send_metric_async(&self, request_id: String, stage: String, latency_ms: Option<i32>, success: bool) {
        let client = self.client.clone();
        let url = format!("{}/api/v1/metrics", self.api_url);
        
        tokio::spawn(async move {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();

            let payload = json!({
                "request_id": request_id,
                "stage": stage,
                "timestamp": timestamp,
                "latency_ms": latency_ms,
                "success": success,
                "additional_data": {}
            });

            match client.post(&url).json(&payload).send().await {
                Ok(response) => {
                    if !response.status().is_success() {
                        debug!("Failed to send metric: {}", response.status());
                    }
                }
                Err(e) => {
                    debug!("Error sending metric: {}", e);
                }
            }
        });
    }

    /// Send a log entry (fire-and-forget)
    pub fn send_log_async(&self, level: String, message: String, correlation_id: Option<String>) {
        let client = self.client.clone();
        let url = format!("{}/api/v1/logs", self.api_url);
        
        tokio::spawn(async move {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();

            let payload = json!({
                "level": level,
                "message": message,
                "timestamp": timestamp,
                "service": "vrf-backend",
                "correlation_id": correlation_id,
                "additional_fields": {}
            });

            match client.post(&url).json(&payload).send().await {
                Ok(response) => {
                    if !response.status().is_success() {
                        debug!("Failed to send log: {}", response.status());
                    }
                }
                Err(e) => {
                    debug!("Error sending log: {}", e);
                }
            }
        });
    }
}