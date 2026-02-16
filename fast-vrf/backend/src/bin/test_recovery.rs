use ethers::prelude::*;
use dotenvy::dotenv;
use std::{env, str::FromStr};
use anyhow::Result;
use tracing::{info, error};
use tokio::sync::mpsc;
use serde_json::Value;

// Import our recovery module
use vrf_backend::vrf::recovery::{RecoveryConfig, recover_missed_requests};

#[tokio::main]
async fn main() -> Result<()> {
    // Setup logging
    tracing_subscriber::fmt::init();
    info!("Starting VRF recovery test");
    
    // Load environment variables from .env.staging first, then fall back to .env
    let env_loaded = dotenvy::from_filename(".env.staging").is_ok() || dotenv().ok().is_some();
    if !env_loaded {
        info!("No .env or .env.staging file found, using environment variables");
    } else {
        info!("Loaded environment variables from .env.staging or .env");
    }
    
    // Get RPC URL
    let rpc_url = env::var("STAGING_RPC").unwrap_or_else(|_| "https://staging.riselabs.xyz/".to_string());
    info!("RPC URL: {}", rpc_url);
    
    // Get VRF address
    let vrf_address_str = env::var("STAGING_VRF_ADDRESS")
        .expect("STAGING_VRF_ADDRESS not set in environment");
    let vrf_address = Address::from_str(&vrf_address_str)
        .expect("Invalid VRF address format");
    info!("VRF Address: {}", vrf_address);
    
    // Connect to provider to get current block number
    let provider = Provider::<Http>::try_from(rpc_url.clone())?;
    let current_block = provider.get_block_number().await?;
    
    // Create a channel for receiving events (we'll just log them for testing)
    let (event_sender, mut event_receiver) = mpsc::channel::<Value>(100);
    
    // Create a task to monitor the event channel
    let event_monitor = tokio::spawn(async move {
        while let Some(event) = event_receiver.recv().await {
            info!("Received event: {}", event);
        }
    });
    
    // Set up a test scenario
    let test_cases = vec![
        // Test case 1: Short disconnection, recent block
        (10, current_block - U64::from(20)), 
        
        // Test case 2: Longer disconnection, older block
        (60, current_block - U64::from(100)),
        
        // Test case 3: Very short disconnection, recent block
        (1, current_block - U64::from(5)),
    ];
    
    for (i, (disconnect_secs, last_block)) in test_cases.iter().enumerate() {
        info!("-----------------------------------------------------------");
        info!("Running test case {}/{}:", i+1, test_cases.len());
        info!("- Disconnection duration: {} seconds", disconnect_secs);
        info!("- Last seen block: {}", last_block);
        
        // Create recovery config
        let config = RecoveryConfig {
            rpc_url: rpc_url.clone(),
            vrf_address,
            min_blocks_lookback: 5,
            blocks_per_second: 5,
        };
        
        // Run recovery
        match recover_missed_requests(&config, *disconnect_secs, *last_block, &event_sender).await {
            Ok(count) => {
                info!("Recovery successful, found {} missed requests", count);
            },
            Err(e) => {
                error!("Recovery failed: {}", e);
            }
        }
        
        // Wait a bit between tests
        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
    }
    
    // Wait for the event monitor to finish (it won't ever finish normally, so we'll timeout)
    tokio::time::timeout(tokio::time::Duration::from_secs(2), event_monitor).await.ok();
    
    info!("Recovery test completed successfully!");
    Ok(())
}
