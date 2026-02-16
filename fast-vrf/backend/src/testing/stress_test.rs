use ethers::prelude::*;
use ethers::providers::{Http, Provider};
use std::sync::Arc;
use tokio::sync::Mutex; 
use tokio::time::Duration;
use std::time::Instant;
use anyhow::{Result, anyhow};
use std::collections::HashMap;
use tracing::{debug, info, error, warn};
use std::io::Write;
use std::fs::File;
use std::env;
use dotenvy::dotenv;
use url::Url;
use serde_json::{json, Value};
use chrono;
use futures::{StreamExt, SinkExt};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};
use crate::vrf::events;
use std::str::FromStr;
use crate::vrf::utils;
use crate::vrf::config::VrfConfig;
use ethers::core::types::{BlockNumber}; // Import BlockNumber

// Structure to hold statistics for each request with detailed timestamps
#[derive(Debug, Clone)]
struct RequestStats {
    request_id: Option<U256>,  // Will be filled in at the end
    tx_hash: H256,            // Store the transaction hash
    // When the transaction was sent
    tx_sent_time: Instant,
    // When we detected the RequestRaised event in the Shreds API
    request_detected_time: Option<Instant>,
    // When we detected the RequestFulfilled event in the Shreds API
    fulfill_detected_time: Option<Instant>,
    // When the request was fulfilled (for direct monitoring)
    fulfilled_time: Option<Instant>,
    // Calculated latencies
    tx_to_request_ms: Option<u64>,     // Time from tx sent to request detected
    request_to_fulfill_ms: Option<u64>, // Time from request detected to fulfillment
    total_latency_ms: Option<u64>,      // Total time from tx sent to fulfillment
    // Request was successfully fulfilled
    success: bool,
    error_message: Option<String>,
}

// Structure to hold overall test statistics
struct TestStats {
    // End-to-end latency (from tx sent to fulfillment)
    min_latency: u64,
    max_latency: u64,
    avg_latency: f64,
    median_latency: u64,
    p95_latency: u64,
    p99_latency: u64,
    std_dev: f64,
    
    // Tx to request detection latency
    min_tx_to_request: u64,
    max_tx_to_request: u64,
    avg_tx_to_request: f64,
    median_tx_to_request: u64,
    p95_tx_to_request: u64,
    
    // Request to fulfillment latency
    min_request_to_fulfill: u64,
    max_request_to_fulfill: u64,
    avg_request_to_fulfill: f64,
    median_request_to_fulfill: u64,
    p95_request_to_fulfill: u64,
    
    total_requests: usize,
    fulfilled_requests: usize,
}

impl TestStats {
    fn new() -> Self {
        Self {
            min_latency: 0,
            max_latency: 0,
            avg_latency: 0.0,
            median_latency: 0,
            p95_latency: 0,
            p99_latency: 0,
            std_dev: 0.0,
            
            min_tx_to_request: 0,
            max_tx_to_request: 0,
            avg_tx_to_request: 0.0,
            median_tx_to_request: 0,
            p95_tx_to_request: 0,
            
            min_request_to_fulfill: 0,
            max_request_to_fulfill: 0,
            avg_request_to_fulfill: 0.0,
            median_request_to_fulfill: 0,
            p95_request_to_fulfill: 0,
            
            total_requests: 0,
            fulfilled_requests: 0,
        }
    }

    fn calculate_from_latencies(&mut self, latencies: &[u64]) {
        if latencies.is_empty() {
            self.min_latency = 0;
            self.max_latency = 0;
            self.avg_latency = 0.0;
            self.median_latency = 0;
            self.p95_latency = 0;
            self.p99_latency = 0;
            self.std_dev = 0.0;
            return;
        }

        // Calculate average
        let sum: u64 = latencies.iter().sum();
        self.avg_latency = sum as f64 / latencies.len() as f64;
        
        // Find min and max
        self.min_latency = *latencies.iter().min().unwrap_or(&0);
        self.max_latency = *latencies.iter().max().unwrap_or(&0);
        
        // Make a sorted copy for percentiles
        let mut sorted = latencies.to_vec();
        sorted.sort();
        
        // Calculate median (50th percentile)
        let median_idx = sorted.len() / 2;
        self.median_latency = sorted[median_idx];
        
        // Calculate 95th percentile
        let p95_idx = (sorted.len() as f64 * 0.95) as usize;
        self.p95_latency = sorted[p95_idx];
        
        // Calculate 99th percentile
        let p99_idx = (sorted.len() as f64 * 0.99) as usize;
        self.p99_latency = sorted[p99_idx];
        
        // Calculate standard deviation
        let variance: f64 = sorted.iter().map(|x| (*x as f64 - self.avg_latency).powi(2)).sum::<f64>() / sorted.len() as f64;
        self.std_dev = variance.sqrt();
    }

    fn calculate_from_tx_to_request_latencies(&mut self, latencies: &[u64]) {
        if latencies.is_empty() {
            return;
        }

        // Calculate average
        let sum: u64 = latencies.iter().sum();
        self.avg_tx_to_request = sum as f64 / latencies.len() as f64;
        
        // Find min and max
        self.min_tx_to_request = *latencies.iter().min().unwrap_or(&0);
        self.max_tx_to_request = *latencies.iter().max().unwrap_or(&0);
        
        // Make a sorted copy for percentiles
        let mut sorted = latencies.to_vec();
        sorted.sort();
        
        // Calculate median (50th percentile)
        let median_idx = sorted.len() / 2;
        self.median_tx_to_request = sorted[median_idx];
        
        // Calculate 95th percentile
        let p95_idx = (sorted.len() as f64 * 0.95) as usize;
        self.p95_tx_to_request = sorted[p95_idx];
    }

    fn calculate_from_request_to_fulfill_latencies(&mut self, latencies: &[u64]) {
        if latencies.is_empty() {
            return;
        }

        // Calculate average
        let sum: u64 = latencies.iter().sum();
        self.avg_request_to_fulfill = sum as f64 / latencies.len() as f64;
        
        // Find min and max
        self.min_request_to_fulfill = *latencies.iter().min().unwrap_or(&0);
        self.max_request_to_fulfill = *latencies.iter().max().unwrap_or(&0);
        
        // Make a sorted copy for percentiles
        let mut sorted = latencies.to_vec();
        sorted.sort();
        
        // Calculate median (50th percentile)
        let median_idx = sorted.len() / 2;
        self.median_request_to_fulfill = sorted[median_idx];
        
        // Calculate 95th percentile
        let p95_idx = (sorted.len() as f64 * 0.95) as usize;
        self.p95_request_to_fulfill = sorted[p95_idx];
    }

    fn print_report(&self) {
        info!("=== VRF Stress Test Results ===");
        info!("Total Requests: {}", self.total_requests);
        info!("Fulfilled Requests: {}", self.fulfilled_requests);
        info!("Success Rate: {:.1}%", (self.fulfilled_requests as f64 / self.total_requests as f64) * 100.0);
        
        info!("\n⏱️ END-TO-END LATENCY (tx sent → fulfillment):");
        info!("Min Latency: {} ms", self.min_latency);
        info!("Max Latency: {} ms", self.max_latency);
        info!("Avg Latency: {:.2} ms", self.avg_latency);
        info!("Median Latency: {} ms", self.median_latency);
        info!("95th Percentile: {} ms", self.p95_latency);
        info!("99th Percentile: {} ms", self.p99_latency);
        info!("Standard Deviation: {:.2} ms", self.std_dev);
        
        info!("\n🔍 TX TO REQUEST LATENCY (tx sent → request detected):");
        info!("Min: {} ms", self.min_tx_to_request);
        info!("Max: {} ms", self.max_tx_to_request);
        info!("Avg: {:.2} ms", self.avg_tx_to_request);
        info!("Median: {} ms", self.median_tx_to_request);
        info!("95th Percentile: {} ms", self.p95_tx_to_request);
        
        info!("\n✅ REQUEST TO FULFILLMENT LATENCY (request detected → fulfillment):");
        info!("Min: {} ms", self.min_request_to_fulfill);
        info!("Max: {} ms", self.max_request_to_fulfill);
        info!("Avg: {:.2} ms", self.avg_request_to_fulfill);
        info!("Median: {} ms", self.median_request_to_fulfill);
        info!("95th Percentile: {} ms", self.p95_request_to_fulfill);
    }

    fn to_csv(&self, path: &str) -> Result<()> {
        let mut file = File::create(path)?;
        writeln!(file, "metric,value")?;
        writeln!(file, "total_requests,{}", self.total_requests)?;
        writeln!(file, "fulfilled_requests,{}", self.fulfilled_requests)?;
        writeln!(file, "success_rate,{:.2}", (self.fulfilled_requests as f64 / self.total_requests as f64) * 100.0)?;
        writeln!(file, "avg_latency_ms,{:.2}", self.avg_latency)?;
        writeln!(file, "min_latency_ms,{}", self.min_latency)?;
        writeln!(file, "max_latency_ms,{}", self.max_latency)?;
        writeln!(file, "median_latency_ms,{}", self.median_latency)?;
        writeln!(file, "p95_latency_ms,{}", self.p95_latency)?;
        writeln!(file, "p99_latency_ms,{}", self.p99_latency)?;
        writeln!(file, "std_dev_ms,{:.2}", self.std_dev)?;
        
        // Also add the new metrics
        writeln!(file, "\ntx_to_request_latency")?;
        writeln!(file, "min_tx_to_request_ms,{}", self.min_tx_to_request)?;
        writeln!(file, "max_tx_to_request_ms,{}", self.max_tx_to_request)?;
        writeln!(file, "avg_tx_to_request_ms,{:.2}", self.avg_tx_to_request)?;
        writeln!(file, "median_tx_to_request_ms,{}", self.median_tx_to_request)?;
        writeln!(file, "p95_tx_to_request_ms,{}", self.p95_tx_to_request)?;
        
        writeln!(file, "\nrequest_to_fulfill_latency")?;
        writeln!(file, "min_request_to_fulfill_ms,{}", self.min_request_to_fulfill)?;
        writeln!(file, "max_request_to_fulfill_ms,{}", self.max_request_to_fulfill)?;
        writeln!(file, "avg_request_to_fulfill_ms,{:.2}", self.avg_request_to_fulfill)?;
        writeln!(file, "median_request_to_fulfill_ms,{}", self.median_request_to_fulfill)?;
        writeln!(file, "p95_request_to_fulfill_ms,{}", self.p95_request_to_fulfill)?;
        Ok(())
    }
}

/// Check if a request has been fulfilled on-chain
async fn is_request_fulfilled_on_chain(rpc_url: String, vrf_address: Address, request_id: U256) -> bool {
    // Connect to the blockchain
    let provider = match Provider::<Http>::try_from(rpc_url) {
        Ok(p) => p,
        Err(e) => {
            error!("Failed to connect to provider: {}", e);
            return false;
        }
    };
    
    // Create a contract instance for checking fulfillment status
    // Use a hardcoded ABI for the isRequestFulfilled function since we only need this one
    let abi = ethers::abi::parse_abi(&[
        "function isRequestFulfilled(uint256) view returns (bool)",
    ]).unwrap_or_else(|e| {
        error!("Failed to parse contract ABI: {}", e);
        panic!("Cannot create contract ABI")
    });
    
    let contract = Contract::new(vrf_address, abi, Arc::new(provider));
    
    // Call the isRequestFulfilled view function
    match contract.method::<_, bool>("isRequestFulfilled", request_id) {
        Ok(method) => match method.call().await {
            Ok(is_fulfilled) => is_fulfilled,
            Err(e) => {
                error!("Error calling isRequestFulfilled for request #{}: {}", request_id, e);
                false
            }
        },
        Err(e) => {
            error!("Failed to create isRequestFulfilled method call for request #{}: {}", request_id, e);
            false
        }
    }
}

#[tokio::main]
pub async fn main() -> Result<()> {
    // Initialize logging
    tracing_subscriber::fmt::init();
    dotenv().ok();
    
    // Load configuration from environment variables
    info!("Loading environment variables from .env files");
    let config = VrfConfig::from_env()?;
    
    // Parse command-line arguments
    let args: Vec<String> = env::args().collect();
    let mut num_requests = 10;
    let mut concurrency = 2;
    let mut rps = 20;
    let mut duration_secs = 10;
    
    // Simple argument parsing
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--num-requests" => {
                if i + 1 < args.len() {
                    num_requests = args[i + 1].parse().unwrap_or(10);
                    i += 1;
                }
            },
            "--concurrency" => {
                if i + 1 < args.len() {
                    concurrency = args[i + 1].parse().unwrap_or(2);
                    i += 1;
                }
            },
            "--rps" => {
                if i + 1 < args.len() {
                    rps = args[i + 1].parse().unwrap_or(20);
                    i += 1;
                }
            },
            "--duration" => {
                if i + 1 < args.len() {
                    duration_secs = args[i + 1].parse().unwrap_or(10);
                    i += 1;
                }
            },
            _ => {}
        }
        i += 1;
    }
    
    // Create a stats map for tracking request metrics
    let stats_map = Arc::new(Mutex::new(HashMap::<H256, RequestStats>::new()));
    
    // Set up the provider and wallet
    let provider = Provider::<Http>::try_from(config.rpc_url.clone())?;
    let wallet = utils::get_wallet(&config.private_key)?;
    
    // Get the wallet's current transaction count using BlockNumber::Pending
    let starting_nonce = provider.get_transaction_count(wallet.address(), Some(BlockId::Number(BlockNumber::Pending))).await?;
    info!("Starting with nonce (from pending block): {}", starting_nonce);

    // Set a fixed gas price (e.g., 0.01 Gwei)
    let gas_price = U256::from(10_000_000_u128); // 10,000,000 wei = 0.01 Gwei
    info!("Using fixed gas price: {} wei", gas_price);
    
    // Create a nonce counter shared across all request tasks
    let nonce_counter = Arc::new(Mutex::new(starting_nonce));
    
    // Connect to the DiceGame contract for making rollDice requests
    let client = Arc::new(SignerMiddleware::new(
        provider.clone(),
        wallet.clone()
    ));
    
    // Load the DiceGame contract ABI for making rollDice calls
    let contract = Contract::new(
        config.dice_game_address,
        utils::get_dice_game_abi(),
        client.clone()
    );
    
    // Log the test parameters
    info!("Starting stress test with {} requests, concurrency: {}, rps: {}, duration: {}s", 
          num_requests, concurrency, rps, duration_secs);
    
    // Start WebSocket connection for event tracking
    let handler_ws_url = config.ws_url.clone(); // Already a String from VrfConfig
    
    // Clone stats map for WebSocket handler
    let stats_map_clone_for_ws = stats_map.clone();
    let vrf_address_for_ws = config.vrf_address; // Get VRF address for ws_handler
    
    // Spawn WebSocket event handler by calling the standalone function
    // Pass handler_ws_url directly as it should be a String from config
    let ws_handle = tokio::spawn(ws_handler(handler_ws_url, stats_map_clone_for_ws, vrf_address_for_ws));

    // Create vectors to track our task handles and results
    let mut request_handles = Vec::new();
    let mut success_count = 0;
    let mut error_count = 0;
    
    // Calculate total duration in milliseconds
    let total_duration_ms = duration_secs * 1000;
    let start_time = Instant::now();
    
    // Spawn tasks for each request based on concurrency
    for i in 0..num_requests {
        // Check if we've exceeded the duration
        if start_time.elapsed().as_millis() >= total_duration_ms as u128 {
            info!("Test duration reached, stopping request generation");
            break;
        }
        
        // Calculate delays if we're targeting a specific RPS
        if rps > 0 {
            let delay_ms = 1000 / rps as u64;
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        
        // Clone the shared resources for this task
        let contract_clone = contract.clone();
        let nonce_counter_clone = nonce_counter.clone();
        let stats_map_clone = stats_map.clone();
        let current_gas_price = gas_price; // Clone or copy if necessary, U256 is Copy
        
        // Spawn a task for each request
        let handle = tokio::spawn(async move {
            info!("Sending request #{}", i);
            
            match make_vrf_request(&contract_clone, i, nonce_counter_clone, Some(stats_map_clone), current_gas_price).await {
                Ok(_) => {
                    info!("✅ Successfully sent request #{}", i);
                    Ok(i)
                },
                Err(e) => {
                    error!("❌ Failed to send request #{}: {}", i, e);
                    Err(e)
                }
            }
        });
        
        request_handles.push(handle);
        
        // Rate limiting if concurrency is specified
        if concurrency > 0 && request_handles.len() >= concurrency {
            // Wait for one request to complete before continuing
            if let Some(handle) = request_handles.pop() {
                match handle.await {
                    Ok(result) => {
                        match result {
                            Ok(_) => success_count += 1,
                            Err(_) => error_count += 1
                        }
                    },
                    Err(e) => {
                        error!("Task join error: {}", e);
                        error_count += 1;
                    }
                }
            }
        }
    }
    
    // Wait for all remaining requests to complete
    for handle in request_handles {
        if let Err(e) = handle.await {
            error!("Task failed: {:?}", e);
        }
    }

    // Wait for the WebSocket handler to finish (optional, depending on desired behavior)
    // If you want the main stress test to wait for ws_handler to complete before exiting:
    if let Err(e) = ws_handle.await {
        error!("WebSocket handler task panicked or returned an error: {:?}", e);
    }

    info!("All requests processed or test duration reached.");
    
    let end_time = Instant::now();
    info!("Stress test finished in {:?}", end_time.duration_since(start_time));

    // Process statistics
    let stats_map_final = stats_map.lock().await;
    let mut test_stats = TestStats::new();

    let mut collected_total_latencies = Vec::new();
    let mut collected_tx_to_request_latencies = Vec::new();
    let mut collected_request_to_fulfill_latencies = Vec::new();

    test_stats.total_requests = stats_map_final.len(); // Total requests attempted

    let mut csv_records = Vec::new();
    let header = "tx_hash,request_id,tx_sent_time_unix_ms,request_detected_time_unix_ms,fulfill_detected_time_unix_ms,tx_to_request_ms,request_to_fulfill_ms,total_latency_ms,success,error_message".to_string();
    csv_records.push(header);

    let csv_base_instant = Instant::now();

    for (tx_hash, stats) in stats_map_final.iter() {
        if let Some(latency) = stats.tx_to_request_ms {
            collected_tx_to_request_latencies.push(latency);
        }

        if stats.success {
            test_stats.fulfilled_requests += 1; // Increment fulfilled count
            if let Some(latency) = stats.total_latency_ms {
                collected_total_latencies.push(latency);
            }
            if let Some(latency) = stats.request_to_fulfill_ms {
                collected_request_to_fulfill_latencies.push(latency);
            }
        } else {
            // Only warn if not successful AND no specific error message was already recorded for this tx_hash
            // And if request_id is also missing (meaning we didn't even detect RequestRaised)
            if stats.request_id.is_none() && stats.error_message.is_none() {
                warn!("No RequestRaised event detected for tx {} (thus no Request ID)", tx_hash);
            }
        }

        let record = format!(
            "{},{},{},{},{},{},{},{},{},{}",
            stats.tx_hash,
            stats.request_id.map_or_else(|| "N/A".to_string(), |id| id.to_string()),
            stats.tx_sent_time.saturating_duration_since(csv_base_instant).as_millis(), 
            stats.request_detected_time.map_or_else(|| "N/A".to_string(), |t| t.saturating_duration_since(csv_base_instant).as_millis().to_string()),
            stats.fulfill_detected_time.map_or_else(|| "N/A".to_string(), |t| t.saturating_duration_since(csv_base_instant).as_millis().to_string()),
            stats.tx_to_request_ms.map_or_else(|| "N/A".to_string(), |l| l.to_string()),
            stats.request_to_fulfill_ms.map_or_else(|| "N/A".to_string(), |l| l.to_string()),
            stats.total_latency_ms.map_or_else(|| "N/A".to_string(), |l| l.to_string()),
            stats.success,
            stats.error_message.as_deref().unwrap_or("N/A")
        );
        csv_records.push(record);
    }

    // Call calculation methods on TestStats instance
    test_stats.calculate_from_latencies(&collected_total_latencies); 
    test_stats.calculate_from_tx_to_request_latencies(&collected_tx_to_request_latencies);
    test_stats.calculate_from_request_to_fulfill_latencies(&collected_request_to_fulfill_latencies);

    test_stats.print_report();

    // Save detailed statistics to CSV
    let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let filename = format!("stress_test_results_{}.csv", timestamp);
    match File::create(&filename) {
        Ok(mut file) => {
            for record in csv_records {
                if let Err(e) = writeln!(file, "{}", record) {
                    error!("Failed to write to CSV file: {}", e);
                    break;
                }
            }
            info!("Saved detailed statistics to {}", filename);
        }
        Err(e) => {
            error!("Failed to create CSV file: {}", e);
        }
    }

    // Final check for any requests that were sent but never had a RequestStats entry updated (e.g. never got a RequestRaised or Fulfilled)
    // This is implicitly covered by iterating stats_map_final, as entries are only added upon successful tx submission.
    // The warnings for missing request_id are now handled inside the loop.

    Ok(())
}

// Helper function to send a transaction with retry logic for handling nonce issues
async fn send_transaction_with_retry<S: 'static + Signer>(
    contract: Contract<SignerMiddleware<Provider<Http>, S>>,
    provider: Arc<Provider<Http>>,
    wallet_address: Address,
    mut nonce: U256,
    base_gas: u64,
    max_attempts: usize,
    _request_index: usize // Prefixed with underscore to indicate it's unused
) -> Result<TransactionReceipt> {
    // Get the wallet address as a more readable string for logging
    // Get the wallet address as a readable string for logging
    let _wallet_str = format!("{:?}", wallet_address);
    
    // Initialize attempt counter and base gas price
    let mut attempts = 0;
    let mut base_gas_price = provider.get_gas_price().await?;
    
    // Loop for retry attempts
    while attempts < max_attempts {
        attempts += 1;
        
        // Calculate adjusted gas price with retry multiplier
        let retry_multiplier = 1.0 + (attempts as f64 * 0.1); // 10% increase per attempt
        let adjusted_gas_price = (base_gas_price.as_u64() as f64 * retry_multiplier) as u64;
        
        info!("Attempt #{} for transaction (nonce: {}, gas: {}, gas_price: {})", 
             attempts, nonce, base_gas, adjusted_gas_price);
        
        // Create and send the transaction
        let method_call = match contract.method::<_, U256>("rollDice", ()) {
            Ok(call) => call,
            Err(e) => {
                error!("Failed to create method call: {}", e);
                continue; // Try again
            }
        };
        
        // Break up the method chain to avoid borrowing issues
        let call = method_call.gas(base_gas);
        let call = call.gas_price(adjusted_gas_price);
        let call = call.nonce(nonce);
        let pending_tx = call.send().await;
            
        match pending_tx {
            Ok(tx) => {
                let tx_hash = tx.tx_hash(); // Store the hash before the await
                info!("Transaction sent: {:?}", tx_hash);
                
                // Wait for transaction confirmation
                match tx.await {
                    Ok(Some(receipt)) => {
                        info!("Transaction confirmed in block: {:?}", receipt.block_number);
                        return Ok(receipt);
                    },
                    Ok(None) => {
                        // Transaction hasn't been mined yet, but we don't wait in this simplified version
                        // We just consider the transaction as successfully sent
                        info!("Transaction sent but not yet confirmed");
                        
                        // Create a minimal receipt just to return something
                        let pending_receipt = TransactionReceipt {
                            transaction_hash: tx_hash, // Use the stored hash
                            block_number: None,
                            block_hash: None,
                            ..Default::default()
                        };
                        
                        return Ok(pending_receipt);
                    },
                    Err(e) => {
                        error!("Error waiting for transaction: {}", e);
                        // We'll try again with a higher gas price
                    }
                }
            },
            Err(e) => {
                let error_str = format!("{:?}", e);
                
                // Handle nonce too low error
                if error_str.contains("nonce too low") {
                    warn!("Nonce too low ({}), fetching new nonce from chain", nonce);
                    nonce = provider.get_transaction_count(wallet_address, None).await?;
                    info!("Updated nonce to {} from chain", nonce);
                    continue;
                }
                
                // Handle replacement transaction underpriced
                if error_str.contains("replacement transaction underpriced") {
                    warn!("Replacement transaction underpriced");
                    base_gas_price = provider.get_gas_price().await?;
                    let new_gas_price = (base_gas_price.as_u64() as f64 * 1.5) as u64;
                    base_gas_price = U256::from(new_gas_price);
                    info!("Increased gas price to {}", new_gas_price);
                    continue;
                }
                
                // If it's the last attempt or another type of error
                if attempts == max_attempts {
                    error!("Failed to send transaction after {} attempts: {}", attempts, e);
                    return Err(anyhow!("Transaction failed: {}", e));
                }
                
                // Brief delay before retry for other errors
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    
    // If we get here, all attempts failed
    Err(anyhow!("Failed to send transaction after {} attempts", max_attempts))
}

// Helper function to make a VRF request with manual nonce management
pub async fn make_vrf_request<S: 'static + Signer>(
    contract: &Contract<SignerMiddleware<Provider<Http>, S>>,
    index: usize,
    nonce_counter: Arc<Mutex<U256>>,
    stats_map: Option<Arc<Mutex<HashMap<H256, RequestStats>>>>,
    gas_price: U256, // Add gas_price parameter
) -> Result<()> {
    let tx_sent_time = Instant::now();
    let mut retries = 0;
    let max_retries = 3;
    
    loop {
        let nonce = {
            let mut counter = nonce_counter.lock().await;
            let current = *counter;
            *counter = current + U256::from(1);
            current
        };
        
        let tx = contract
            .method::<_, U256>("rollDice", ())?
            .nonce(nonce)
            .gas_price(gas_price); // Use the passed gas_price
            
        let tx_result = tx.send().await;
        
        match tx_result {
            Ok(pending_tx) => {
                let tx_hash = pending_tx.tx_hash();
                info!("✅ Successfully sent request #{} with tx hash: {:?}", index, tx_hash);
                
                // Store the transaction hash and timestamp
                if let Some(stats_map) = stats_map {
                    let mut stats = stats_map.lock().await;
                    stats.insert(tx_hash, RequestStats {
                        request_id: None,
                        tx_hash,
                        tx_sent_time,
                        request_detected_time: None,
                        fulfill_detected_time: None,
                        fulfilled_time: None,
                        tx_to_request_ms: None,
                        request_to_fulfill_ms: None,
                        total_latency_ms: None,
                        success: false,
                        error_message: None,
                    });
                    info!("📝 Created stats entry for tx {:?}", tx_hash);
                }
                
                return Ok(());
            },
            Err(e) => {
                error!("Failed to send transaction for request #{}: {}", index, e);
                if retries < max_retries {
                    retries += 1;
                    info!("Retrying request #{} (attempt {}/{})", index, retries, max_retries);
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                return Err(anyhow!("Transaction send failed after {} retries: {}", max_retries, e));
            }
        }
    }
}

// Helper function to fetch logs for a transaction and extract the request ID
async fn fetch_request_id_from_tx(
    provider: &Provider<Http>,
    vrf_address: Address,
    tx_hash: H256,
) -> Result<Option<U256>> {
    // Get the transaction receipt
    let receipt = provider.get_transaction_receipt(tx_hash).await?;
    
    if let Some(receipt) = receipt {
        // Look for logs from the VRF contract
        for log in receipt.logs {
            if log.address == vrf_address {
                // Try to parse the log as a RequestRaised event
                if let Some(request) = events::detect_vrf_events(&serde_json::to_string(&log)?) {
                    return Ok(Some(request.request_id));
                }
            }
        }
    }
    
    Ok(None)
}

async fn ws_handler(
    ws_url: String,
    stats_map_clone: Arc<Mutex<HashMap<H256, RequestStats>>>,
    vrf_contract_address: Address, // Add VRF contract address parameter
) {
    info!("Starting WebSocket handler for URL: {}", ws_url);
    let url = match Url::parse(&ws_url) {
        Ok(u) => u,
        Err(e) => {
            error!("Failed to parse WebSocket URL: {}: {}", ws_url, e);
            return;
        }
    };

    match connect_async(url).await {
        Ok((ws_stream, _response)) => {
            info!("Successfully connected to WebSocket: {}", ws_url);
            let (mut write, mut read) = ws_stream.split(); // Define write and read here

            // Send subscription message if Shreds API requires it.
            let subscription_request = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "rise_subscribe", // Corrected method
                "params": [
                    "logs", // Subscribe to logs
                    {
                        "address": format!("{:#x}", vrf_contract_address) // Filter by VRF contract address
                    }
                ]
            });

            info!("Subscription message: {}", subscription_request.to_string());

            if let Err(e) = write.send(Message::Text(subscription_request.to_string())).await {
                error!("Failed to send subscription message: {}", e);
                return; // Exit if subscription fails
            }
            info!("Subscription message sent.");

            let mut message_count = 0;
            loop {
                tokio::select! {
                    Some(msg) = read.next() => {
                        match msg {
                            Ok(Message::Text(text)) => {
                                info!("Raw WebSocket message: {}", text);
                                let current_time = Instant::now();
                                let mut stats_map_locked = stats_map_clone.lock().await;

                                let mut matched_as_raised_event = false;
                                let mut matched_as_fulfilled_event = false;

                                // Attempt to parse as a RequestRaised event via tx_hash from the event itself
                                if let Ok(json_value) = serde_json::from_str::<Value>(&text) {
                                    if let Some(params) = json_value.get("params") {
                                        if let Some(result_obj) = params.get("result") {
                                            if let Some(tx_hash_str) = result_obj.get("transactionHash").and_then(|h| h.as_str()) {
                                                if let Ok(event_tx_hash) = H256::from_str(tx_hash_str.trim_start_matches("0x")) {
                                                    if let Some(stats_entry) = stats_map_locked.get_mut(&event_tx_hash) {
                                                        // Process only if request_id hasn't been set yet for this tx_hash
                                                        if stats_entry.request_id.is_none() {
                                                            if let Some(raised_event_data) = events::detect_vrf_events(&text) {
                                                                if raised_event_data.request_id != U256::zero() { // Ensure valid request_id
                                                                    stats_entry.request_id = Some(raised_event_data.request_id);
                                                                    stats_entry.request_detected_time = Some(current_time);
                                                                    if let Some(tx_sent_time) = Some(stats_entry.tx_sent_time) {
                                                                        stats_entry.tx_to_request_ms = Some(current_time.duration_since(tx_sent_time).as_millis() as u64);
                                                                    }
                                                                    info!(
                                                                        "Matched RequestRaised (ID: {}) to tx_hash: {:?}. Latency: {}ms",
                                                                        raised_event_data.request_id, event_tx_hash, stats_entry.tx_to_request_ms.unwrap_or(0)
                                                                    );
                                                                    matched_as_raised_event = true;
                                                                }
                                                            }
                                                        } else {
                                                            // RequestId already found for this tx_hash, likely a duplicate message or already processed as raised.
                                                            matched_as_raised_event = true; // Considered handled for the 'raised' part
                                                        }
                                                    } // else: event_tx_hash not in stats_map, might be a fulfillment's tx_hash or unrelated.
                                                } // else: failed to parse tx_hash_str
                                            } // else: no transactionHash field in result_obj
                                        } // else: no result_obj in params
                                    } // else: no params in json_value
                                } // else: failed to parse text as JSON

                                // Attempt to parse as a RequestFulfilled event via request_id from the event
                                if let Some(fulfilled_request_id_from_event) = events::detect_request_fulfilled_event(&text) {
                                    if fulfilled_request_id_from_event != U256::zero() { // Ensure valid request_id
                                        let mut found_matching_entry_for_fulfill = false;
                                        for (original_tx_hash_key, stats_entry) in stats_map_locked.iter_mut() {
                                            if stats_entry.request_id == Some(fulfilled_request_id_from_event) {
                                                found_matching_entry_for_fulfill = true;
                                                if !stats_entry.success { // Process only if not already marked successful
                                                    stats_entry.fulfill_detected_time = Some(current_time);
                                                    stats_entry.fulfilled_time = Some(current_time); // Assuming Shreds detection is fulfillment time
                                                    stats_entry.success = true;

                                                    if let Some(req_detected_time) = stats_entry.request_detected_time {
                                                        stats_entry.request_to_fulfill_ms = Some(current_time.duration_since(req_detected_time).as_millis() as u64);
                                                    } else {
                                                        warn!(
                                                            "RequestFulfilled (ID: {}) for original tx {:?} matched, but RequestRaised was not detected via WebSocket. Cannot accurately calculate request_to_fulfill_ms.",
                                                            fulfilled_request_id_from_event, original_tx_hash_key
                                                        );
                                                    }

                                                    if let Some(tx_sent_time) = Some(stats_entry.tx_sent_time) {
                                                        stats_entry.total_latency_ms = Some(current_time.duration_since(tx_sent_time).as_millis() as u64);
                                                    }

                                                    info!(
                                                        "Matched RequestFulfilled (ID: {}) to original tx_hash: {:?}. Total Latency: {}ms, ReqToFulfill: {}ms",
                                                        fulfilled_request_id_from_event, original_tx_hash_key, stats_entry.total_latency_ms.unwrap_or(0), stats_entry.request_to_fulfill_ms.unwrap_or(0)
                                                    );
                                                    matched_as_fulfilled_event = true;
                                                    break; // Found and processed the matching entry
                                                } else {
                                                    // Already marked as success, likely a duplicate fulfillment message.
                                                    matched_as_fulfilled_event = true; // Considered handled
                                                    break;
                                                }
                                            }
                                        }
                                        if !found_matching_entry_for_fulfill {
                                            // This fulfillment ID was not found in any of our tracked requests.
                                            // Could be for an old request or one not initiated by this test run.
                                            // info!("Received RequestFulfilled for untracked ID: {}", fulfilled_request_id_from_event);
                                        }
                                    }
                                }

                                // Optional: Log if a message containing a tx_hash was not matched as a RequestRaised event and also not as a RequestFulfilled event.
                                // This helps identify messages that might be VRF-related but not parsed correctly by either detection logic.
                                if !matched_as_raised_event && !matched_as_fulfilled_event {
                                    if let Ok(json_value) = serde_json::from_str::<Value>(&text) {
                                        if let Some(params) = json_value.get("params") {
                                            if let Some(result_obj) = params.get("result") {
                                                if result_obj.get("transactionHash").is_some() && result_obj.get("topics").is_some() {
                                                    // It has a txHash and topics, looks like an event, but wasn't matched.
                                                    // warn!("WebSocket message with txHash and topics was not matched as known VRF event: {}", text);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(Message::Binary(bin)) => {
                                info!("Received binary WebSocket message (length: {})", bin.len());
                            }
                            Ok(Message::Ping(ping)) => {
                                if write.send(Message::Pong(ping)).await.is_err() {
                                    error!("Failed to send Pong");
                                    break; // Exit loop on send error
                                }
                            }
                            Ok(Message::Pong(_)) => { /* info!("Received Pong"); */ }
                            Ok(Message::Close(_)) => {
                                info!("WebSocket connection closed by server");
                                break;
                            }
                            Ok(Message::Frame(_)) => {
                                debug!("Received unhandled WebSocket Frame type, ignoring.");
                            }
                            Err(e) => {
                                error!("Error receiving WebSocket message: {}", e);
                                break;
                            }
                        }
                    }
                }
            }
            info!("WebSocket stream processing finished."); // Moved here, inside Ok arm
        }
        Err(e) => {
            error!("WebSocket connection failed for URL {}: {:?}", ws_url, e);
        }
    }
    info!("WebSocket handler function finished for URL: {}", ws_url); // This runs after connect_async match
}
