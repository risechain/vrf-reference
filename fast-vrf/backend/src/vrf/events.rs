use ethers::prelude::*;
use serde_json::Value;
use tracing::{info, error, debug};
use super::types::RequestRaisedFilter;
use std::str::FromStr;
use serde::Deserialize;

/// Constants for VRF event signatures
pub const REQUEST_RAISED_EVENT: &str = "RequestRaised(uint256,address,uint32,uint256)";
pub const REQUEST_FULFILLED_EVENT: &str = "RequestFulfilled(uint256)";

/// Calculate event signature hash from event signature string
pub fn get_event_signature_hash(event_name: &str) -> String {
    let signature = ethers::utils::keccak256(event_name.as_bytes());
    format!("0x{}", hex::encode(signature))
}

/// Process a raw Shred API message and detect VRF events
pub fn detect_vrf_events(
    message: &str,
) -> Option<RequestRaisedFilter> {
    // Try the fast path first for highest performance
    if let Some(request) = detect_vrf_events_fast(message.as_bytes()) {
        return Some(request);
    }
    
    // Fall back to traditional parsing if fast path failed
    detect_vrf_events_traditional(message)
}

/// Lightweight event detection with zero-copy parsing
/// Reduces allocations and processing time using SIMD acceleration
pub fn detect_vrf_events_fast(raw_message: &[u8]) -> Option<RequestRaisedFilter> {
    // Create a mutable copy of the raw message for simd-json to modify in-place
    let mut message_copy = raw_message.to_vec();
    
    // Use simd-json for zero-copy parsing
    match simd_json::from_slice::<PartialEvent>(&mut message_copy) {
        Ok(partial) => {
            if partial.is_vrf_event() {
                debug!("Fast-path detected a VRF event");
                return partial.into_request();
            }
        },
        Err(e) => {
            debug!("Fast-path parsing failed, falling back: {}", e);
            // Fall back to traditional parsing
        }
    }
    
    None
}

/// Traditional VRF event detection (fallback path)
pub fn detect_vrf_events_traditional(
    message: &str,
) -> Option<RequestRaisedFilter> {
    // Parse the incoming message
    let json_data: Value = match serde_json::from_str(message) {
        Ok(data) => data,
        Err(e) => {
            error!("Failed to parse JSON: {}", e);
            return None;
        }
    };

    // Check if this is an event notification (support both eth_subscription and rise_subscription)
    let method = json_data["method"].as_str().unwrap_or("");
    if (method != "eth_subscription" && method != "rise_subscription") || !json_data["params"].is_object() {
        return None;
    }

    let result = match json_data["params"]["result"].as_object() {
        Some(res) => res,
        None => return None,
    };

    // Extract topics and data
    let topics = match result.get("topics").and_then(|t| t.as_array()) {
        Some(t) => t,
        None => return None,
    };

    if topics.is_empty() {
        return None;
    }

    let topic0 = topics[0].as_str().unwrap_or("").to_lowercase();
    let request_raised_hash = get_event_signature_hash(REQUEST_RAISED_EVENT).to_lowercase();
    
    // Only process RequestRaised events for now
    if topic0 != request_raised_hash {
        return None;
    }

    // Extract request data
    let request_id = match topics.get(1)
        .and_then(|t| t.as_str())
        .map(|s| U256::from_str(s).unwrap_or_default()) {
        Some(id) => id,
        None => return None,
    };
    
    // Extract requester
    let requester = match topics.get(2)
        .and_then(|t| t.as_str())
        .and_then(|s| Address::from_str(&s[26..]).ok()) {
        Some(addr) => addr, 
        None => return None,
    };
    
    // Extract data (numNumbers and clientSeed)
    let data = result.get("data").and_then(|d| d.as_str()).unwrap_or("0x");
    let data_str = data.trim_start_matches("0x");
    
    // Parse numNumbers and clientSeed
    let num_numbers = if data_str.len() >= 64 {
        u32::from_str_radix(&data_str[0..64], 16).unwrap_or(0)
    } else { 0 };
    
    let client_seed = if data_str.len() >= 128 {
        U256::from_str_radix(&data_str[64..128], 16).unwrap_or_default()
    } else { U256::default() };
    
    // Create RequestRaisedFilter from parsed data
    let request = RequestRaisedFilter {
        request_id,
        requester,
        num_numbers,
        client_seed,
    };
    
    // Log event detection
    info!("🔼 DETECTED RequestRaised EVENT 🔼");
    info!("  Request ID: {}", request_id);
    info!("  Requester: {:?}", requester);
    info!("  Number of Random Numbers: {}", num_numbers);
    info!("  Client Seed: {}", client_seed);
    
    Some(request)
}

#[derive(Deserialize)]
struct PartialEvent {
    method: String,
    params: PartialParams,
}

#[derive(Deserialize)] 
struct PartialParams {
    result: PartialResult,
}

#[derive(Deserialize)]
struct PartialResult {
    topics: Vec<String>,
    #[serde(default)]
    data: String,
}

impl PartialEvent {
    /// Check if this is a VRF request event
    fn is_vrf_event(&self) -> bool {
        if self.method != "eth_subscription" && self.method != "rise_subscription" {
            return false;
        }
        
        // Get the first topic (event signature)
        if let Some(topic0) = self.params.result.topics.get(0) {
            let request_raised_hash = get_event_signature_hash(REQUEST_RAISED_EVENT).to_lowercase();
            return topic0.to_lowercase() == request_raised_hash;
        }
        
        false
    }
    
    /// Convert to RequestRaisedFilter
    fn into_request(self) -> Option<RequestRaisedFilter> {
        let topics = &self.params.result.topics;
        
        if topics.len() < 3 {
            return None;
        }
        
        // Extract request_id from topic 1
        let request_id = match topics.get(1)
            .map(|s| U256::from_str(s).unwrap_or_default()) {
            Some(id) => id,
            None => return None,
        };
        
        // Extract requester from topic 2
        let requester = match topics.get(2)
            .and_then(|s| Address::from_str(&s[26..]).ok()) {
            Some(addr) => addr, 
            None => return None,
        };
        
        // Extract data (numNumbers and clientSeed)
        let data_str = self.params.result.data.trim_start_matches("0x");
        
        // Parse numNumbers and clientSeed
        let num_numbers = if data_str.len() >= 64 {
            u32::from_str_radix(&data_str[0..64], 16).unwrap_or(0)
        } else { 0 };
        
        let client_seed = if data_str.len() >= 128 {
            U256::from_str_radix(&data_str[64..128], 16).unwrap_or_default()
        } else { U256::default() };
        
        let request = RequestRaisedFilter {
            request_id,
            requester,
            num_numbers,
            client_seed,
        };
        
        debug!("Fast-path parsed request ID: {}", request_id);
        Some(request)
    }
}

/// Detect pre-confirmation transaction data from Shreds API
pub fn detect_pre_confirmation_tx(message: &str) -> Option<Value> {
    // Parse the incoming message
    let json_data: Value = match serde_json::from_str(message) {
        Ok(data) => data,
        Err(e) => {
            error!("Failed to parse JSON for pre-confirmation data: {}", e);
            return None;
        }
    };

    // Check if this is a pre-confirmation transaction notification
    // Pre-confirmation data comes in via subscription method with specific format
    let method = json_data["method"].as_str().unwrap_or("");
    if (method != "eth_subscription" && method != "rise_subscription") || !json_data["params"].is_object() {
        return None;
    }

    let result = match json_data["params"]["result"].as_object() {
        Some(res) => res,
        None => return None,
    };

    // Check if this contains transaction data before confirmation
    // Pre-confirmation transactions will have a specific structure with the transaction data
    if !result.contains_key("transaction") {
        return None;
    }

    // Get the transaction data
    let transaction = match result.get("transaction") {
        Some(tx) => tx,
        None => return None,
    };

    // Check if the transaction is interacting with our VRF contract
    // This would typically involve checking the 'to' field of the transaction
    if let Some(to) = transaction.get("to").and_then(|t| t.as_str()) {
        // Convert to lowercase for case-insensitive comparison
        let to_lower = to.to_lowercase();
        
        // Log that we found a pre-confirmation transaction for monitoring
        info!("🔍 Found pre-confirmation transaction to: {}", to_lower);
        
        // Return the transaction data for further processing
        return Some(transaction.clone());
    }

    None
}

/// Extract VRF request data from pre-confirmation transaction data
pub fn extract_vrf_request_from_shreds(tx_data: &Value) -> Result<RequestRaisedFilter, Box<dyn std::error::Error + Send + Sync>> {
    // Extract input data from the transaction
    let input = match tx_data.get("input").and_then(|i| i.as_str()) {
        Some(input) => input.trim_start_matches("0x"),
        None => return Err("No input data in transaction".into()),
    };

    // The first 4 bytes (8 hex chars) of the input are the function selector
    if input.len() < 8 {
        return Err("Input data too short".into());
    }

    // Get the function selector
    let function_selector = &input[0..8];
    
    // Check if this is a call to the requestRandomNumbers function
    // We would need to know the exact function selector for the VRF contract's requestRandomNumbers function
    // For example: "requestRandomNumbers(uint32,uint256)" would hash to a specific selector
    // We'll use a placeholder here - replace with the actual selector
    let request_function_selector = "12345678"; // Replace with actual selector
    
    if function_selector != request_function_selector {
        return Err(format!("Not a VRF request function: {}", function_selector).into());
    }

    // Parse the input data to extract the request parameters
    // This will depend on the exact ABI of the VRF contract
    // For example, if the function is requestRandomNumbers(uint32 numNumbers, uint256 clientSeed)
    // The parameters start after the function selector
    
    // Extract numNumbers (uint32)
    let num_numbers_hex = if input.len() >= 72 { // 8 (selector) + 64 (padded uint32)
        &input[8..72]
    } else {
        return Err("Input data too short for numNumbers".into());
    };
    
    let num_numbers = u32::from_str_radix(num_numbers_hex, 16)
        .map_err(|e| format!("Failed to parse numNumbers: {}", e))?;
    
    // Extract clientSeed (uint256)
    let client_seed_hex = if input.len() >= 136 { // 8 (selector) + 64 (numNumbers) + 64 (clientSeed)
        &input[72..136]
    } else {
        return Err("Input data too short for clientSeed".into());
    };
    
    let client_seed = U256::from_str_radix(client_seed_hex, 16)
        .map_err(|e| format!("Failed to parse clientSeed: {}", e))?;
    
    // We need to determine the request ID
    // In a real implementation, this might be derived from the transaction hash or nonce
    // For demonstration, we'll create a hash of the transaction details
    let tx_hash = tx_data.get("hash").and_then(|h| h.as_str()).unwrap_or("0x");
    let request_id = U256::from_str_radix(tx_hash.trim_start_matches("0x"), 16)
        .unwrap_or(U256::zero());
    
    // Get the requester from the transaction sender
    let from = tx_data.get("from").and_then(|f| f.as_str()).unwrap_or("0x");
    let requester = Address::from_str(from)
        .unwrap_or(Address::zero());
    
    // Create and return the RequestRaisedFilter
    let request = RequestRaisedFilter {
        request_id,
        requester,
        num_numbers,
        client_seed,
    };
    
    info!("📡 Extracted pre-confirmation VRF request:");
    info!("  Request ID: {}", request_id);
    info!("  Requester: {:?}", requester);
    info!("  Number of Random Numbers: {}", num_numbers);
    info!("  Client Seed: {}", client_seed);
    
    Ok(request)
}

/// Detect RequestFulfilled events from a raw Shred API message
pub fn detect_request_fulfilled_event(message: &str) -> Option<U256> {
    // Parse the incoming message
    let json_data: Value = match serde_json::from_str(message) {
        Ok(data) => data,
        Err(e) => {
            error!("Failed to parse JSON for RequestFulfilled event: {}", e);
            return None;
        }
    };

    // Check if this is an event notification (support both eth_subscription and rise_subscription)
    let method = json_data["method"].as_str().unwrap_or("");
    if (method != "eth_subscription" && method != "rise_subscription") || !json_data["params"].is_object() {
        return None;
    }

    let result = match json_data["params"]["result"].as_object() {
        Some(res) => res,
        None => return None,
    };

    // Extract topics
    let topics = match result.get("topics").and_then(|t| t.as_array()) {
        Some(t) => t,
        None => return None,
    };

    if topics.is_empty() {
        return None;
    }

    // Compare event signature hash
    let topic0 = topics[0].as_str().unwrap_or("").to_lowercase();
    let request_fulfilled_hash = get_event_signature_hash(REQUEST_FULFILLED_EVENT).to_lowercase();
    
    // Only process RequestFulfilled events
    if topic0 != request_fulfilled_hash {
        return None;
    }

    // Extract request ID from topic 1
    let request_id = match topics.get(1)
        .and_then(|t| t.as_str())
        .map(|s| U256::from_str(s).unwrap_or_default()) {
        Some(id) => id,
        None => return None,
    };
    
    // Log event detection
    info!("🔻 DETECTED RequestFulfilled EVENT 🔻");
    info!("  Request ID: {}", request_id);
    
    Some(request_id)
}
