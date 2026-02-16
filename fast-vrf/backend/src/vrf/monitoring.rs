use anyhow::Result;
use ethers::prelude::*;
use reqwest::Client;
use serde_json::json;
use std::time::Duration;
use tracing::{info, error, warn};
use tokio::time::timeout;

/// Handles communication with the monitoring service for VRF metrics reporting
/// Implements fail-safe patterns to ensure monitoring never affects VRF operations
pub struct MonitoringClient {
    client: Client,
    endpoint_url: String,
    enabled: bool,
}

impl MonitoringClient {
    /// Create a new monitoring client with fail-safe configuration
    pub fn new(endpoint_url: String) -> Self {
        // Create a client with a strict 2-second timeout
        let client = Client::builder()
            .timeout(Duration::from_secs(2))  // Reduced from 5s to 2s for faster fail-safe
            .connect_timeout(Duration::from_secs(1))  // Fast connection timeout
            .build()
            .unwrap_or_else(|_| {
                error!("Failed to create HTTP client for monitoring, using default");
                Client::new()
            });
        
        // Check if monitoring is enabled (non-empty URL)
        let enabled = !endpoint_url.is_empty();
        if enabled {
            info!("🔗 Monitoring enabled, reporting to: {}", endpoint_url);
        } else {
            warn!("⚠️ Monitoring disabled (no endpoint URL provided)");
        }
        
        Self {
            client,
            endpoint_url,
            enabled,
        }
    }
    
    /// Report VRF request metrics to the monitoring service
    /// Uses fire-and-forget pattern with timeout to prevent blocking
    pub async fn report_vrf_metrics(
        &self,
        request_id: &U256,
        latency_ms: f64,
        status: &str,
        num_numbers: u32,
    ) -> Result<()> {
        info!("📊 Attempting to report VRF metrics for request #{} to monitoring service", request_id);
        
        // Skip if monitoring is disabled
        if !self.enabled {
            warn!("📊 Monitoring disabled, skipping metrics report for request #{}", request_id);
            return Ok(());
        }
        
        // Clone data for async task
        let endpoint = self.endpoint_url.clone();
        let client = self.client.clone();
        let request_id_str = request_id.to_string();
        let status_str = status.to_string();
        
        // Fire-and-forget: spawn task without awaiting
        tokio::spawn(async move {
            info!("📤 Sending VRF metrics for request #{} to {}", request_id_str, endpoint);
            
            // Create the payload
            let payload = json!({
                "request_id": request_id_str,
                "requester": "vrf_backend",
                "num_numbers": num_numbers,
                "latency_ms": latency_ms,
                "status": status_str
            });
            
            info!("📦 Payload: {}", payload);
            
            // Apply additional timeout wrapper for extra safety
            let send_future = client.post(&endpoint)
                .json(&payload)
                .send();
            
            match timeout(Duration::from_secs(2), send_future).await {
                Ok(Ok(response)) => {
                    if response.status().is_success() {
                        info!("✅ Successfully reported metrics for request #{} to monitoring service", request_id_str);
                    } else {
                        let status = response.status();
                        warn!("❌ Monitoring service returned error for request #{}: HTTP {}", request_id_str, status);
                        
                        // Try to read response body for more details
                        if let Ok(body) = response.text().await {
                            warn!("❌ Response body: {}", body);
                        }
                    }
                },
                Ok(Err(e)) => {
                    warn!("❌ Failed to send metrics to monitoring service for request #{}: {}", request_id_str, e);
                },
                Err(_) => {
                    warn!("⏰ Monitoring request timed out after 2s for request #{}", request_id_str);
                }
            }
        });
        
        Ok(())  // Always return success immediately
    }
    
    /// Report detailed latency metrics from a completed request
    /// Uses fire-and-forget pattern with timeout to prevent blocking
    pub async fn report_latency_metrics(
        &self,
        request_id: &U256,
        tx_submitted: Option<u64>,
        request_received: Option<u64>,
        fulfillment_sent: Option<u64>,
        request_fulfilled: Option<u64>,
    ) -> Result<()> {
        info!("📈 Attempting to report latency metrics for request #{} to monitoring service", request_id);
        
        // Skip if monitoring is disabled
        if !self.enabled {
            warn!("📈 Monitoring disabled, skipping latency metrics report for request #{}", request_id);
            return Ok(());
        }
        
        // Clone data for async task
        let endpoint = self.endpoint_url.clone();
        let client = self.client.clone();
        let request_id_str = request_id.to_string();
        
        // Fire-and-forget: spawn task without awaiting
        tokio::spawn(async move {
            // Calculate latencies
            let request_to_fulfillment = if let (Some(req), Some(ful)) = (request_received, fulfillment_sent) {
                Some(ful.saturating_sub(req) as f64)
            } else {
                None
            };
            
            let fulfillment_to_confirmation = if let (Some(ful), Some(conf)) = (fulfillment_sent, request_fulfilled) {
                Some(conf.saturating_sub(ful) as f64)
            } else {
                None
            };
            
            let total_latency = if let (Some(req), Some(conf)) = (request_received, request_fulfilled) {
                Some(conf.saturating_sub(req) as f64)
            } else {
                None
            };
            
            // Create the payload
            let payload = json!({
                "request_id": request_id_str,
                "requester": "vrf_backend",
                "tx_submitted": tx_submitted,
                "request_received": request_received,
                "fulfillment_sent": fulfillment_sent,
                "request_fulfilled": request_fulfilled,
                "request_to_fulfillment_ms": request_to_fulfillment,
                "fulfillment_to_confirmation_ms": fulfillment_to_confirmation,
                "total_latency_ms": total_latency,
                "event_type": "latency_metrics"
            });
            
            // Apply additional timeout wrapper for extra safety
            let send_future = client.post(&endpoint)
                .json(&payload)
                .send();
                
            match timeout(Duration::from_secs(2), send_future).await {
                Ok(Ok(response)) => {
                    if response.status().is_success() {
                        info!("✅ Successfully reported latency metrics for request #{} to monitoring service", request_id_str);
                    } else {
                        let status = response.status();
                        warn!("❌ Monitoring service returned error for latency metrics request #{}: HTTP {}", request_id_str, status);
                        
                        // Try to read response body for more details
                        if let Ok(body) = response.text().await {
                            warn!("❌ Latency metrics response body: {}", body);
                        }
                    }
                },
                Ok(Err(e)) => {
                    warn!("❌ Failed to send latency metrics to monitoring service for request #{}: {}", request_id_str, e);
                },
                Err(_) => {
                    warn!("⏰ Latency metrics request timed out after 2s for request #{}", request_id_str);
                }
            }
        });
        
        Ok(())  // Always return success immediately
    }
}
