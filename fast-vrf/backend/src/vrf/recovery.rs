use anyhow::Result;
use ethers::prelude::*;
use tracing::{info, error};
use tokio::sync::mpsc;
use serde_json::{json, Value};
use std::time::Duration;

/// Configuration for the recovery process
pub struct RecoveryConfig {
    /// RPC URL for blockchain access
    pub rpc_url: String,
    /// VRF Coordinator contract address
    pub vrf_address: Address,
    /// Minimum number of blocks to look back on reconnection
    pub min_blocks_lookback: u64,
    /// Multiplier for seconds to blocks conversion
    pub blocks_per_second: u64,
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        Self {
            rpc_url: "https://staging.riselabs.xyz/".to_string(),
            vrf_address: Address::zero(),
            min_blocks_lookback: 5,
            blocks_per_second: 5,
        }
    }
}

/// Recovers missed VRF requests after a WebSocket disconnection
pub async fn recover_missed_requests(
    config: &RecoveryConfig,
    disconnection_duration_secs: u64,
    last_seen_block: U64,
    event_sender: &mpsc::Sender<Value>,
) -> Result<u64> {
    info!("🔄 RECOVERY: Starting missed request recovery process");
    
    // Calculate how many blocks to look back based on disconnection time
    let time_based_blocks = config.blocks_per_second * disconnection_duration_secs;
    let blocks_to_look_back = std::cmp::max(config.min_blocks_lookback, time_based_blocks);
    
    info!("🕒 Disconnection duration: {} seconds", disconnection_duration_secs);
    info!("📊 Dynamic lookback: {} blocks ({} base + {} blocks/sec × {} seconds)", 
         blocks_to_look_back, config.min_blocks_lookback, 
         config.blocks_per_second, disconnection_duration_secs);
    
    // Determine the starting block for our search - use saturating_sub to avoid underflow
    let from_block = last_seen_block.saturating_sub(U64::from(blocks_to_look_back));
    
    info!("🔍 Scanning blocks {} to latest for missed events", from_block);
    
    // Connect to provider
    let provider = Provider::<Http>::try_from(config.rpc_url.clone())?;
    
    // Get latest block for calculating coverage
    let latest_block = provider.get_block_number().await?;
    info!("📋 Current chain height: {}", latest_block);
    
    // Create a filter for the RequestRaised events
    let filter = Filter::new()
        .address(config.vrf_address)
        .event("RequestRaised(uint256,address,uint32,uint256)")
        .from_block(from_block)
        .to_block(BlockNumber::Latest);

    // Execute the query
    let logs = provider.get_logs(&filter).await?;
    
    if logs.is_empty() {
        info!("✅ No missed VRF requests found during disconnection");
        return Ok(0);
    }
    
    info!("🔔 FOUND {} MISSED VRF REQUESTS during disconnection", logs.len());
    
    // Process each log and send it to the event queue
    let mut queued_count = 0;
    let mut skipped_count = 0;
    for (idx, log) in logs.iter().enumerate() {
        // Try to extract the request ID for better logging
        let request_id = if log.topics.len() > 1 {
            U256::from_big_endian(&log.topics[1].as_bytes())
        } else {
            U256::zero() // Fallback if we can't extract
        };
        
        // Extract block number for logging
        let block_number = log.block_number.unwrap_or_default();
        
        info!("📋 Processing missed request #{} ({}/{}) from block {}", 
              request_id, idx+1, logs.len(), block_number);
        
        // Check if this request has already been fulfilled
        match is_request_fulfilled(&config.rpc_url, config.vrf_address, request_id).await {
            Ok(true) => {
                info!("✅ Skipping already fulfilled request #{}", request_id);
                skipped_count += 1;
                continue;
            },
            Ok(false) => {
                info!("📋 Request #{} not yet fulfilled, queueing for processing", request_id);
            },
            Err(e) => {
                error!("❌ Error checking fulfillment status for request #{}: {}", request_id, e);
                // Continue processing anyway since we can't confirm it's been fulfilled
            }
        }
        
        // Convert log to a format matching WebSocket messages
        let topics: Vec<String> = log
            .topics
            .iter()
            .map(|t| format!("{:#066x}", t))
            .collect();
        let data = format!("0x{}", hex::encode(log.data.clone()));
        let result = json!({
            "data": data,
            "topics": topics,
            "block_number": format!("{:#x}", block_number),
        });
        
        // Add a marker in the message to indicate this is a recovery event that needs fulfillment check
        let msg = json!({
            "method": "rise_subscription", 
            "params": {"result": result},
            "recovery": true  // This flag will be used to identify recovery events
        });
        
        // Add a small delay between sending events to avoid overwhelming the system
        if idx > 0 && idx % 5 == 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        
        // Send the event to the processor queue
        match event_sender.send(msg).await {
            Ok(_) => {
                queued_count += 1;
                info!("✅ Queued missed request #{} for fulfillment", request_id);
            },
            Err(e) => {
                error!("❌ Failed to queue missed request #{}: {}", request_id, e);
            }
        }
    }
    
    info!("✅ Recovery complete! Queued {} requests, skipped {} already fulfilled requests", 
          queued_count, skipped_count);
    
    Ok(queued_count)
}

/// Checks if a request has already been fulfilled
/// This function checks in the most recent blocks (last 50,000 blocks)
/// since a full historical search can exceed provider limits
pub async fn is_request_fulfilled(
    rpc_url: &str, 
    vrf_address: Address,
    request_id: U256
) -> Result<bool> {
    let provider = Provider::<Http>::try_from(rpc_url.to_string())?;
    
    // Check for RequestFulfilled events with this request ID
    // Create a properly padded H256 from the U256 request_id
    let mut bytes = [0u8; 32];
    request_id.to_big_endian(&mut bytes);
    let topic = H256::from(bytes);
    
    // Get the latest block number
    let latest_block = provider.get_block_number().await?;
    
    // Calculate from_block - limit to last 50,000 blocks to avoid hitting provider limits
    // This should be enough for recent requests
    let max_lookback = 50_000;
    let from_block = latest_block.saturating_sub(U64::from(max_lookback));
    
    let filter = Filter::new()
        .address(vrf_address)
        .event("RequestFulfilled(uint256,uint256[])")
        .topic1(topic) // request_id is indexed
        .from_block(from_block)
        .to_block(BlockNumber::Latest);
    
    let logs = provider.get_logs(&filter).await?;
    
    // If we find any logs, the request has been fulfilled
    Ok(!logs.is_empty())
}

/// Checks if a request has been fulfilled efficiently
/// Should be used for new WebSocket events that likely haven't been fulfilled yet
pub async fn is_request_fulfilled_quick_check(
    rpc_url: &str, 
    vrf_address: Address,
    request_id: U256,
    request_block: Option<U64>
) -> Result<bool> {
    // For very recent requests, we can optimize by assuming they're not fulfilled yet
    // if they just came in through the WebSocket
    if request_block.is_none() {
        return Ok(false);
    }
    
    let provider = Provider::<Http>::try_from(rpc_url.to_string())?;
    
    // Check for RequestFulfilled events with this request ID
    let mut bytes = [0u8; 32];
    request_id.to_big_endian(&mut bytes);
    let topic = H256::from(bytes);
    
    // Only look from the request block to the latest block
    // This ensures we don't search too far back
    let from_block = request_block.unwrap_or_else(|| U64::from(0));
    
    let filter = Filter::new()
        .address(vrf_address)
        .event("RequestFulfilled(uint256,uint256[])")
        .topic1(topic)
        .from_block(from_block)
        .to_block(BlockNumber::Latest);
    
    let logs = provider.get_logs(&filter).await?;
    
    Ok(!logs.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;
    
    #[tokio::test]
    async fn test_recovery_config_default() {
        let config = RecoveryConfig::default();
        assert_eq!(config.min_blocks_lookback, 5);
        assert_eq!(config.blocks_per_second, 5);
    }
    
    #[tokio::test]
    async fn test_dynamic_lookback_calculation() {
        let config = RecoveryConfig {
            min_blocks_lookback: 10,
            blocks_per_second: 2,
            ..Default::default()
        };
        
        // For 0 seconds, should use min_blocks_lookback
        let disconnection_duration = 0;
        let time_based_blocks = config.blocks_per_second * disconnection_duration;
        let blocks_to_look_back = std::cmp::max(config.min_blocks_lookback, time_based_blocks);
        assert_eq!(blocks_to_look_back, 10);
        
        // For 20 seconds with blocks_per_second=2, should be 40 blocks
        let disconnection_duration = 20;
        let time_based_blocks = config.blocks_per_second * disconnection_duration;
        let blocks_to_look_back = std::cmp::max(config.min_blocks_lookback, time_based_blocks);
        assert_eq!(blocks_to_look_back, 40);
    }
}
