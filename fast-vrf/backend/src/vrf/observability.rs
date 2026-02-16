use anyhow::Result;
use reqwest::Client;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{info, error, span, Level};
use uuid::Uuid;

/// Enhanced observability client for sending structured logs and metrics
#[derive(Clone)]
pub struct ObservabilityClient {
    loki_url: String,
    prometheus_url: String,
    client: Client,
    service_name: String,
    instance_id: String,
}

impl ObservabilityClient {
    pub fn new(loki_url: String, prometheus_url: String) -> Self {
        Self {
            loki_url,
            prometheus_url,
            client: Client::new(),
            service_name: "vrf-backend".to_string(),
            instance_id: Uuid::new_v4().to_string(),
        }
    }

    /// Send structured log entry to Loki
    pub async fn send_log(&self, level: &str, message: &str, fields: Value) -> Result<()> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_nanos()
            .to_string();

        let log_entry = json!({
            "timestamp": timestamp,
            "level": level,
            "message": message,
            "service": self.service_name,
            "instance": self.instance_id,
            "fields": fields
        });

        let payload = json!({
            "streams": [{
                "stream": {
                    "service": self.service_name,
                    "level": level
                },
                "values": [[timestamp, log_entry.to_string()]]
            }]
        });

        let push_url = format!("{}/loki/api/v1/push", self.loki_url);
        
        match self.client.post(&push_url).json(&payload).send().await {
            Ok(response) => {
                if !response.status().is_success() {
                    error!("Failed to send log to Loki: {}", response.status());
                }
            }
            Err(e) => {
                error!("Error sending log to Loki: {}", e);
            }
        }

        Ok(())
    }

    /// Log VRF request processing with correlation ID
    pub async fn log_vrf_request(
        &self,
        request_id: &str,
        correlation_id: &str,
        stage: &str,
        latency_ms: Option<u64>,
        success: bool,
        additional_fields: Option<Value>,
    ) -> Result<()> {
        let mut fields = json!({
            "request_id": request_id,
            "correlation_id": correlation_id,
            "stage": stage,
            "success": success,
            "timestamp": SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
        });

        if let Some(latency) = latency_ms {
            fields["latency_ms"] = json!(latency);
        }

        if let Some(additional) = additional_fields {
            if let Value::Object(additional_map) = additional {
                if let Value::Object(ref mut fields_map) = fields {
                    fields_map.extend(additional_map);
                }
            }
        }

        let level = if success { "info" } else { "error" };
        let message = format!("VRF request {} at stage {}", request_id, stage);

        self.send_log(level, &message, fields).await
    }

    /// Log system metrics
    pub async fn log_metrics(
        &self,
        metric_name: &str,
        value: f64,
        labels: Option<Value>,
    ) -> Result<()> {
        let mut fields = json!({
            "metric_name": metric_name,
            "value": value,
            "timestamp": SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
        });

        if let Some(labels_value) = labels {
            fields["labels"] = labels_value;
        }

        self.send_log("info", &format!("Metric: {}", metric_name), fields).await
    }
}