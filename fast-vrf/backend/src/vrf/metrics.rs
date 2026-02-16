use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use std::time::{SystemTime, UNIX_EPOCH};
use std::collections::HashMap;
use ethers::prelude::U256;
use tracing::{info, error};
use crate::vrf::monitoring::MonitoringClient;

/// Tracks timestamps for a single VRF request through its lifecycle
#[derive(Debug, Clone, Default)]
pub struct RequestTimestamps {
    pub tx_submitted: Option<u64>,          // When tx was submitted (optional, may not have this for all requests)
    pub request_received: Option<u64>,      // When request event was received
    pub fulfillment_sent: Option<u64>,      // When fulfillment was sent
    pub request_fulfilled: Option<u64>,     // When fulfillment was confirmed
}

/// Statistics about latency percentiles
#[derive(Debug, Default, Clone)]
pub struct PercentileStats {
    pub p50: u64,  // Median
    pub p95: u64,
    pub p99: u64,
    pub min: u64,
    pub max: u64,
    pub count: u64,
}

/// Complete latency statistics for all stages
#[derive(Debug, Default, Clone)]
pub struct LatencyStats {
    pub received_to_fulfill: PercentileStats,
    pub fulfill_to_confirmed: PercentileStats,
    pub total: PercentileStats,
}

/// Metrics tracking for VRF backend performance
pub struct VrfMetrics {
    pub request_counter: Arc<AtomicU64>,
    pub success_counter: Arc<AtomicU64>,
    pub error_counter: Arc<AtomicU64>,
    pub last_metrics_log: Arc<Mutex<Instant>>,
    
    // New latency tracking fields
    pub request_to_received_latency: Arc<Mutex<Vec<u64>>>,    // Time between tx submission and request event
    pub received_to_fulfill_latency: Arc<Mutex<Vec<u64>>>,    // Time between request event and sending fulfillment
    pub fulfill_to_confirmed_latency: Arc<Mutex<Vec<u64>>>,   // Time between sending fulfillment and confirmation
    pub total_latency: Arc<Mutex<Vec<u64>>>,                  // Total end-to-end latency
    
    // Request tracking for matching fulfillments
    pub request_timestamps: Arc<Mutex<HashMap<U256, RequestTimestamps>>>,
    
    // Monitoring service client for reporting metrics
    pub monitoring: Arc<MonitoringClient>,
}

impl VrfMetrics {
    /// Create a new metrics tracker
    pub fn new(monitoring_url: String) -> Self {
        // Create the monitoring client
        let monitoring = Arc::new(MonitoringClient::new(monitoring_url));
        
        Self {
            request_counter: Arc::new(AtomicU64::new(0)),
            success_counter: Arc::new(AtomicU64::new(0)),
            error_counter: Arc::new(AtomicU64::new(0)),
            last_metrics_log: Arc::new(Mutex::new(Instant::now())),
            
            // Initialize latency tracking
            request_to_received_latency: Arc::new(Mutex::new(Vec::new())),
            received_to_fulfill_latency: Arc::new(Mutex::new(Vec::new())),
            fulfill_to_confirmed_latency: Arc::new(Mutex::new(Vec::new())),
            total_latency: Arc::new(Mutex::new(Vec::new())),
            request_timestamps: Arc::new(Mutex::new(HashMap::new())),
            monitoring,
        }
    }
    
    /// Increment the request counter
    pub fn increment_request(&self) {
        self.request_counter.fetch_add(1, Ordering::Relaxed);
    }
    
    /// Increment the success counter
    pub fn increment_success(&self) {
        self.success_counter.fetch_add(1, Ordering::Relaxed);
    }
    
    /// Increment the error counter
    pub fn increment_error(&self) {
        self.error_counter.fetch_add(1, Ordering::Relaxed);
    }
    
    /// Start a background task that periodically reports metrics
    pub fn start_reporting_task(&self) {
        let metrics_request_counter = self.request_counter.clone();
        let metrics_success_counter = self.success_counter.clone();
        let metrics_error_counter = self.error_counter.clone();
        let metrics_last_log = self.last_metrics_log.clone();
        
        // Clone latency tracking fields
        let received_to_fulfill = self.received_to_fulfill_latency.clone();
        let fulfill_to_confirmed = self.fulfill_to_confirmed_latency.clone();
        let total_latency = self.total_latency.clone();
        let request_timestamps = self.request_timestamps.clone();
        
        // Clone monitoring client for the background task
        let monitoring = self.monitoring.clone();
        
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(tokio::time::Duration::from_secs(15)).await;
                
                let now = Instant::now();
                let elapsed;
                {
                    // Scope the mutex lock to ensure it's dropped before the await
                    let mut last_log = metrics_last_log.lock().unwrap();
                    elapsed = now.duration_since(*last_log).as_secs_f64();
                    *last_log = now; // Update the last log time within the lock scope
                }
                
                let requests = metrics_request_counter.load(Ordering::Relaxed);
                let successes = metrics_success_counter.load(Ordering::Relaxed);
                let errors = metrics_error_counter.load(Ordering::Relaxed);
                
                let requests_per_sec = requests as f64 / elapsed;
                let success_rate = if requests > 0 {
                    successes as f64 / requests as f64 * 100.0
                } else {
                    0.0
                };
                
                info!(
                    "📊 METRICS: Processed {} requests ({:.2}/sec) | Success: {}/{} ({:.1}%) | Errors: {}",
                    requests, requests_per_sec, successes, requests, success_rate, errors
                );
                
                // Report aggregate metrics to monitoring service
                if let Err(e) = monitoring.report_vrf_metrics(
                    &U256::from(0), // Use 0 for aggregate metrics
                    requests_per_sec,
                    "aggregate",
                    requests as u32
                ).await {
                    error!("Failed to report aggregate metrics: {}", e);
                }
                
                // Calculate and log latency statistics
                let received_to_fulfill_stats = {
                    let vec = received_to_fulfill.lock().unwrap();
                    calculate_percentiles(&vec)
                };
                
                let fulfill_to_confirmed_stats = {
                    let vec = fulfill_to_confirmed.lock().unwrap();
                    calculate_percentiles(&vec)
                };
                
                let total_stats = {
                    let vec = total_latency.lock().unwrap();
                    calculate_percentiles(&vec)
                };
                
                // Only log latency stats if we have data
                if total_stats.count > 0 {
                    info!(
                        "⏱️ LATENCY STATS (ms): Total p50={} p95={} p99={} | Request→Fulfill p50={} p95={} | Fulfill→Confirmed p50={} p95={}",
                        total_stats.p50,
                        total_stats.p95,
                        total_stats.p99,
                        received_to_fulfill_stats.p50,
                        received_to_fulfill_stats.p95,
                        fulfill_to_confirmed_stats.p50,
                        fulfill_to_confirmed_stats.p95
                    );
                }
                
                // Clean up old request timestamps to prevent memory leaks
                let mut requests_map = request_timestamps.lock().unwrap();
                // Keep only the 1000 most recent requests
                if requests_map.len() > 1000 {
                    let to_remove: Vec<U256> = requests_map
                        .iter()
                        .filter(|(_, timestamps)| timestamps.request_fulfilled.is_some())
                        .map(|(id, _)| *id)
                        .collect();
                    
                    for id in to_remove.iter().take(requests_map.len() - 1000) {
                        requests_map.remove(id);
                    }
                }
                
                // Reset metrics counters
                metrics_request_counter.store(0, Ordering::Relaxed);
                metrics_success_counter.store(0, Ordering::Relaxed);
                metrics_error_counter.store(0, Ordering::Relaxed);
            }
        });
    }

    /// Record when a transaction was submitted
    pub fn record_tx_submitted(&self, request_id: U256) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
            
        let mut requests = self.request_timestamps.lock().unwrap();
        requests.entry(request_id)
            .or_insert(RequestTimestamps::default())
            .tx_submitted = Some(timestamp);
            
        info!("🕒 Recorded transaction submission time for request #{}", request_id);
    }
    
    /// Record when a request event was received
    pub fn record_request_received(&self, request_id: U256) {
        info!("🎯 Recording request received for request #{}", request_id);
        
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
            
        let mut requests = self.request_timestamps.lock().unwrap();
        requests.entry(request_id)
            .or_insert(RequestTimestamps::default())
            .request_received = Some(timestamp);
            
        info!("🕒 Recorded request received time for request #{}", request_id);
    }
    
    /// Record when a fulfillment was sent
    pub fn record_fulfillment_sent(&self, request_id: U256, num_numbers: Option<u32>) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
            
        let mut requests = self.request_timestamps.lock().unwrap();
        requests.entry(request_id)
            .or_insert(RequestTimestamps::default())
            .fulfillment_sent = Some(timestamp);
            
        info!("🕒 Recorded fulfillment sent time for request #{}", request_id);
        
        // Calculate and record received_to_fulfill latency if we have both timestamps
        if let Some(timestamps) = requests.get(&request_id) {
            if let (Some(received), Some(sent)) = (timestamps.request_received, timestamps.fulfillment_sent) {
                let latency = sent.saturating_sub(received);
                
                // Record the fulfillment latency (only once)
                let mut latency_vec = self.received_to_fulfill_latency.lock().unwrap();
                latency_vec.push(latency);
                
                info!("⏱️ Request to fulfillment latency for request #{}: {}ms", request_id, latency);
                
                // Report to monitoring service
                let monitoring = self.monitoring.clone();
                let req_id = request_id;
                let nums = num_numbers.unwrap_or(1); // Default to 1 if not provided
                
                // Spawn a task to report metrics to avoid blocking
                tokio::spawn(async move {
                    // Report the basic metrics for this stage
                    if let Err(e) = monitoring.report_vrf_metrics(
                        &req_id,
                        latency as f64,
                        "fulfillment_sent",
                        nums
                    ).await {
                        error!("Failed to report metrics to monitoring service: {}", e);
                    }
                });
            }
        }
    }
    
    /// Record when a request fulfillment is confirmed on-chain
    pub fn record_request_fulfilled(&self, request_id: U256) {
        info!("🎯 Recording fulfillment confirmation for request #{}", request_id);
        
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        
        // Update the request timestamps
        let mut timestamps_map = self.request_timestamps.lock().unwrap();
        
        if let Some(timestamps) = timestamps_map.get_mut(&request_id) {
            // Update the fulfilled timestamp
            timestamps.request_fulfilled = Some(timestamp);
            
            // Log the fulfillment
            info!(
                "✅ Confirmed fulfillment for request #{} at timestamp {}",
                request_id, timestamp
            );
            
            // Always report to monitoring service when we detect a fulfillment
            let monitoring = self.monitoring.clone();
            let req_id = request_id;
            let num_numbers = 1; // Default if we don't know
            
            // Create a copy of timestamps for the async task
            let timestamps_copy = timestamps.clone();
            
            // Spawn a task to report metrics to avoid blocking
            tokio::spawn(async move {
                // Calculate latency if we have both timestamps
                let latency_ms = if let (Some(received), Some(fulfilled)) = (timestamps_copy.request_received, timestamps_copy.request_fulfilled) {
                    fulfilled.saturating_sub(received) as f64
                } else {
                    // If we don't have the request timestamp, use a small default latency
                    // This happens when external clients (like stress tests) make requests
                    0.0
                };
                
                // Always report basic metrics for fulfilled requests
                if let Err(e) = monitoring.report_vrf_metrics(
                    &req_id,
                    latency_ms,
                    "fulfilled",
                    num_numbers
                ).await {
                    error!("Failed to report metrics to monitoring service: {}", e);
                }
                
                // Report detailed latency metrics
                if let Err(e) = monitoring.report_latency_metrics(
                    &req_id,
                    timestamps_copy.tx_submitted,
                    timestamps_copy.request_received,
                    timestamps_copy.fulfillment_sent,
                    timestamps_copy.request_fulfilled
                ).await {
                    error!("Failed to report latency metrics to monitoring service: {}", e);
                }
            });
            
            // Calculate and record latencies for internal tracking if we have the necessary timestamps
            if let (Some(received), Some(fulfilled)) = (timestamps.request_received, timestamps.request_fulfilled) {
                let total = fulfilled.saturating_sub(received);
                
                // Log the total latency
                info!(
                    "⏱️ Total latency for request #{}: {} ms",
                    request_id, total
                );
                
                // Record the total latency
                self.total_latency.lock().unwrap().push(total);
            }
            
            // Calculate and record latencies between fulfillment sent and confirmation
            if let (Some(sent), Some(fulfilled)) = (timestamps.fulfillment_sent, timestamps.request_fulfilled) {
                let fulfillment_to_confirmation = fulfilled.saturating_sub(sent);
                
                // Log the fulfillment confirmation latency
                info!(
                    "⏱️ Fulfillment confirmation latency for request #{}: {} ms",
                    request_id, fulfillment_to_confirmation
                );
                
                // Record the fulfillment confirmation latency
                self.fulfill_to_confirmed_latency.lock().unwrap().push(fulfillment_to_confirmation);
            }
        } else {
            // This is a request we haven't seen before
            let mut timestamps = RequestTimestamps::default();
            timestamps.request_fulfilled = Some(timestamp);
            timestamps_map.insert(request_id, timestamps);
            
            info!(
                "✅ Recorded fulfillment for previously unknown request #{} at timestamp {}",
                request_id, timestamp
            );
        }
    }
    
    /// Get current latency statistics
    pub fn get_latency_stats(&self) -> LatencyStats {
        let received_to_fulfill = {
            let vec = self.received_to_fulfill_latency.lock().unwrap();
            calculate_percentiles(&vec)
        };
        
        let fulfill_to_confirmed = {
            let vec = self.fulfill_to_confirmed_latency.lock().unwrap();
            calculate_percentiles(&vec)
        };
        
        let total = {
            let vec = self.total_latency.lock().unwrap();
            calculate_percentiles(&vec)
        };
        
        LatencyStats {
            received_to_fulfill,
            fulfill_to_confirmed,
            total,
        }
    }
    
    /// Export latency data to a CSV file
    pub fn export_latency_data(&self) -> Result<String, Box<dyn std::error::Error>> {
        use std::fs::File;
        use std::io::Write;
        
        // Create a file with timestamp in name
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        
        let filename = format!("latency_export_{}.csv", timestamp);
        let mut file = File::create(&filename)?;
        
        // Write header
        writeln!(file, "request_id,tx_submitted,request_received,fulfillment_sent,request_fulfilled,received_to_fulfill_ms,fulfill_to_confirmed_ms,total_ms")?;
        
        // Write data rows
        let requests = self.request_timestamps.lock().unwrap();
        for (request_id, timestamps) in requests.iter() {
            let tx_submitted = timestamps.tx_submitted.unwrap_or(0);
            let request_received = timestamps.request_received.unwrap_or(0);
            let fulfillment_sent = timestamps.fulfillment_sent.unwrap_or(0);
            let request_fulfilled = timestamps.request_fulfilled.unwrap_or(0);
            
            let received_to_fulfill = if request_received > 0 && fulfillment_sent > 0 {
                fulfillment_sent.saturating_sub(request_received)
            } else { 0 };
            
            let fulfill_to_confirmed = if fulfillment_sent > 0 && request_fulfilled > 0 {
                request_fulfilled.saturating_sub(fulfillment_sent)
            } else { 0 };
            
            let total = if request_received > 0 && request_fulfilled > 0 {
                request_fulfilled.saturating_sub(request_received)
            } else { 0 };
            
            writeln!(file, "{},{},{},{},{},{},{},{}",
                request_id, tx_submitted, request_received, fulfillment_sent, request_fulfilled,
                received_to_fulfill, fulfill_to_confirmed, total)?;
        }
        
        info!("Exported latency data to {}", filename);
        Ok(filename)
    }
}

/// Helper function to calculate percentiles
fn calculate_percentiles(values: &[u64]) -> PercentileStats {
    if values.is_empty() {
        return PercentileStats::default();
    }
    
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    
    let len = sorted.len();
    let p50_idx = len / 2;
    let p95_idx = (len as f64 * 0.95) as usize;
    let p99_idx = (len as f64 * 0.99) as usize;
    
    PercentileStats {
        p50: sorted.get(p50_idx).copied().unwrap_or(0),
        p95: sorted.get(p95_idx).copied().unwrap_or(0),
        p99: sorted.get(p99_idx).copied().unwrap_or(0),
        min: *sorted.first().unwrap_or(&0),
        max: *sorted.last().unwrap_or(&0),
        count: len as u64,
    }
}
