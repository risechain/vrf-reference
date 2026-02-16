use anyhow::Result;
use std::sync::Arc;
use futures::future::join_all;
use tracing::info;

// Import our modular VRF components
use vrf_backend::vrf::config::VrfConfig;
use vrf_backend::vrf::health::HealthServer;
use vrf_backend::vrf::websocket::ShredApiClient;
use vrf_backend::vrf::processor::RequestProcessor;

#[tokio::main]
async fn main() -> Result<()> {
    // Setup logging
    tracing_subscriber::fmt::init();
    info!("Starting VRF backend service with Shred API - ULTRA-FAST Optimized Version");
    
    // Load configuration from environment variables
    let config = VrfConfig::from_env()?;
    
    // Log monitoring configuration for debugging
    if config.monitoring_url.is_empty() {
        info!("⚠️ MONITORING DISABLED: No monitoring URL configured");
    } else {
        info!("🔗 MONITORING ENABLED: Will report metrics to {}", config.monitoring_url);
    }
    
    // Create a health check server
    let health_server = HealthServer::new(config.health_port);
    
    // Create a request processor with ULTRA-FAST optimizations
    let processor = Arc::new(RequestProcessor::new_ultra_fast(
        config.rpc_url.clone(),
        config.private_key.clone(),
        config.vrf_address,
        64, // Concurrency limit (batcher prevents RPC rate limiting)
        config.monitoring_url.clone(), // Pass monitoring URL for metrics reporting
        None, // Use default gas price configuration
    ).await?);
    
    // Create a WebSocket client for Shred API that processes events directly (no channel)
    let ws_client = ShredApiClient::new(
        config.ws_url.clone(),
        config.vrf_address,
        processor.clone(),
    );
    
    // Start the health check server
    let health_future = health_server.start();
    
    // Start the WebSocket client
    let ws_future = ws_client.connect_and_listen();
    
    // Just wait for the WebSocket client since processing happens directly
    let _ws_result = ws_future.await;
    
    // The health_future is intentionally not joined to the others because
    // it never completes unless there's an error. This is by design.
    
    Ok(())
}