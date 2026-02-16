use ethers::prelude::*;
use anyhow::Result;
use futures::{StreamExt, SinkExt};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};
use url::Url;
use serde_json::{json, Value};
use tracing::{info, error, debug};
use std::time::Instant;
use std::sync::Arc;
use crate::vrf::events::{REQUEST_RAISED_EVENT, REQUEST_FULFILLED_EVENT, get_event_signature_hash};
use crate::vrf::processor::RequestProcessor;
use crate::vrf::events;

/// Handles WebSocket connections to the Shred API for low-latency event listening
pub struct ShredApiClient {
    ws_url: String,
    vrf_address: Address,
    processor: Arc<RequestProcessor>,
}

impl ShredApiClient {
    /// Create a new Shred API client
    pub fn new(
        ws_url: String,
        vrf_address: Address,
        processor: Arc<RequestProcessor>,
    ) -> Self {
        Self {
            ws_url,
            vrf_address,
            processor,
        }
    }
    
    /// Connect to the Shred API and listen for events
    pub async fn connect_and_listen(&self) -> Result<()> {
        info!("Starting Shred API listener");
        
        let mut attempt = 1;
        let mut disconnection_time: Option<Instant> = None;
        
        loop {
            info!("Connecting to Shred API (attempt {})", attempt);
            
            // Connect to the WebSocket
            let url = Url::parse(&self.ws_url).expect("Invalid WebSocket URL");
            match connect_async(url).await {
                Ok((ws_stream, _)) => {
                    info!("Successfully connected to WebSocket");
                    
                    // Split the stream
                    let (mut write, mut read) = ws_stream.split();
                    
                    // Process the streams
                    let vrf_address_str = self.vrf_address.to_string().to_lowercase();
                    let vrf_short = format!("{:.6}...{}", vrf_address_str, &vrf_address_str[vrf_address_str.len()-4..]);
                    
                    // Get event signature hashes for filtering
                    let request_raised_hash = get_event_signature_hash(REQUEST_RAISED_EVENT);
                    let request_fulfilled_hash = get_event_signature_hash(REQUEST_FULFILLED_EVENT);
                    
                    info!("RequestRaised event hash: {}", request_raised_hash);
                    info!("RequestFulfilled event hash: {}", request_fulfilled_hash);
                    
                    // Subscribe specifically to logs from the VRF contract
                    let subscription_request = json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "rise_subscribe",
                        "params": [
                            "logs",
                            {
                                "address": format!("{:#x}", self.vrf_address)
                            }
                        ]
                    });
                    
                    info!("Low-latency Shred API listener for VRF events");
                    info!("Monitoring VRF contract: {}", vrf_short);
                    info!("Subscription: {}", subscription_request);
                    
                    info!("Subscribing to logs for address: {}", vrf_address_str);
                    
                    // Send subscription request
                    if let Err(e) = write.send(Message::Text(subscription_request.to_string())).await {
                        error!("WebSocket send error: {}", e);
                        info!("Reconnecting immediately...");
                        attempt += 1;
                        continue;
                    }
                    
                    info!("Listening for events from Shred API...");
                    
                    // Parse subscription response
                    if let Some(msg) = read.next().await {
                        match msg {
                            Ok(Message::Text(text)) => {
                                info!("Subscription response: {}", text);
                                
                                // Parse subscription ID
                                if let Ok(response) = serde_json::from_str::<Value>(&text) {
                                    if response["error"].is_object() {
                                        error!("Subscription error: {}", response["error"]);
                                        info!("WebSocket stream ended, will reconnect");
                                        // Set disconnection time
                                        disconnection_time = Some(Instant::now());
                                        info!("Recording disconnection time");
                                        attempt += 1;
                                        // Add exponential backoff with a cap
                                        let backoff_secs = std::cmp::min(2_u64.pow(attempt.min(6) as u32 - 1), 30);
                                        info!("Reconnecting in {} seconds (attempt {})", backoff_secs, attempt);
                                        tokio::time::sleep(tokio::time::Duration::from_secs(backoff_secs)).await;
                                        continue;
                                    }
                                    
                                    if let Some(subscription_id) = response["result"].as_str() {
                                        info!("Successfully subscribed with ID: {}", subscription_id);
                                    } else {
                                        error!("Invalid subscription response: {}", text);
                                        // Handle error with exponential backoff
                                        self.handle_error_with_backoff(&mut attempt, &mut disconnection_time).await;
                                        continue;
                                    }
                                } else {
                                    error!("Invalid JSON in subscription response: {}", text);
                                    // Handle error with exponential backoff
                                    self.handle_error_with_backoff(&mut attempt, &mut disconnection_time).await;
                                    continue;
                                }
                            },
                            Ok(msg) => {
                                error!("Unexpected message type: {:?}", msg);
                                // Handle error with exponential backoff
                                self.handle_error_with_backoff(&mut attempt, &mut disconnection_time).await;
                                continue;
                            },
                            Err(e) => {
                                error!("WebSocket error: {}", e);
                                // Handle error with exponential backoff
                                self.handle_error_with_backoff(&mut attempt, &mut disconnection_time).await;
                                continue;
                            }
                        }
                    }
                    
                    // Now we're connected and subscribed, process incoming messages
                    let mut message_count = 0;
                    while let Some(msg) = read.next().await {
                        match msg {
                            Ok(Message::Text(text)) => {
                                message_count += 1;
                                
                                // Only log occasional messages to avoid console spam
                                if message_count % 50 == 0 {
                                    info!("Received {} messages from Shred API", message_count);
                                }
                                
                                // Process this message
                                if let Ok(_value) = serde_json::from_str::<Value>(&text) {
                                    // Check if this is a pre-confirmation event
                                    if let Some(pre_confirmation_data) = crate::vrf::events::detect_pre_confirmation_tx(&text) {
                                        let is_vrf_request = pre_confirmation_data.get("is_vrf_request")
                                            .and_then(|v| v.as_bool())
                                            .unwrap_or(false);
                                        
                                        if is_vrf_request {
                                            // Extract request data
                                            if let Ok(request) = crate::vrf::events::extract_vrf_request_from_shreds(&pre_confirmation_data) {
                                                info!("🔍 Detected pre-confirmation VRF request: {}", request.request_id);
                                                
                                                // Process request directly to eliminate channel hop
                                                self.processor.spawn_request_processor(request).await;
                                            }
                                        }
                                    } 
                                    // Check if this is a RequestFulfilled event
                                    else if let Some(request_id) = crate::vrf::events::detect_request_fulfilled_event(&text) {
                                        info!("🏁 DETECTED fulfilled event for request #{}", request_id);
                                        
                                        // Record fulfillment in metrics
                                        self.processor.record_fulfillment(request_id).await;
                                    } 
                                    // Check if this is a RequestRaised event using zero-copy parsing
                                    else if let Some(request) = events::detect_vrf_events_fast(text.as_bytes()) {
                                        // Process directly instead of sending through channel
                                        info!("⚡ Fast processing for request #{}", request.request_id);
                                        self.processor.spawn_request_processor(request).await;
                                    }
                                    // Fall back to traditional parsing if fast path failed
                                    else if let Some(request) = events::detect_vrf_events_traditional(&text) {
                                        info!("🔄 Traditional processing for request #{}", request.request_id);
                                        self.processor.spawn_request_processor(request).await;
                                    } 
                                    // Otherwise, it's some other event we don't need to process
                                    else if message_count % 200 == 0 {
                                        // Log every 200th unrecognized message to monitor what's happening
                                        debug!("Received unrecognized message: {}", text);
                                    }
                                }
                            },
                            Ok(Message::Close(frame)) => {
                                if let Some(frame) = frame {
                                    info!("WebSocket closed with code {}: {}", frame.code, frame.reason);
                                } else {
                                    info!("WebSocket closed");
                                }
                                
                                // Handle disconnection with recovery
                                info!("WebSocket disconnected at {}", Instant::now().elapsed().as_secs_f64());
                                break;
                            },
                            Ok(_) => {
                                // Ignore other message types
                            },
                            Err(e) => {
                                error!("WebSocket read error: {}", e);
                                info!("WebSocket error at {}, reconnecting immediately...", Instant::now().elapsed().as_secs_f64());
                                break;
                            }
                        }
                    }
                },
                Err(e) => {
                    error!("WebSocket connection error: {}", e);
                    
                    // Handle connection error with exponential backoff
                    self.handle_error_with_backoff(&mut attempt, &mut disconnection_time).await;
                    continue;
                }
            }
            
            // Reset disconnection time tracking for the next potential disconnect
            disconnection_time = Some(Instant::now());
            
            // Reconnect immediately for better responsiveness
            info!("Reconnecting immediately...");
            // Keep track of attempts for logging purposes but don't delay
            attempt += 1;
        }
    }
    
    /// Handle connection errors with exponential backoff
    async fn handle_error_with_backoff(&self, attempt: &mut u32, disconnection_time: &mut Option<Instant>) {
        // Set disconnection time
        *disconnection_time = Some(Instant::now());
        info!("Recording disconnection time");
        *attempt += 1;
        
        // Add exponential backoff with a cap
        let backoff_secs = std::cmp::min(2_u64.pow((*attempt).min(6) as u32 - 1), 30);
        info!("Reconnecting in {} seconds (attempt {})", backoff_secs, *attempt);
        tokio::time::sleep(tokio::time::Duration::from_secs(backoff_secs)).await;
    }
}
