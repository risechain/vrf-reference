use ethers::prelude::*;
use anyhow::Result;
use std::str::FromStr;
use tokio::sync::{mpsc, Semaphore, Mutex};
use tracing::{info, error, debug};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;
use serde_json::Value;
use crate::vrf::{fulfillment, types, utils, recovery, events};
use crate::vrf::nonce_manager::NonceManager;
use crate::vrf::metrics::VrfMetrics;
use crate::vrf::types::VrfState;
use crate::vrf::rpc_rate_limiter::RpcRateLimiter;
use crate::vrf::tx_batcher::TransactionBatcher;

/// Gas price cache to avoid frequent RPC calls
pub struct GasPriceCache {
    price: Arc<AtomicU64>,
    last_update: Arc<Mutex<Instant>>,
    update_interval: Duration,
    min_gas_price: u64,
    max_gas_price: u64,
    default_gas_price: u64,
}

impl GasPriceCache {
    /// Create a new gas price cache with configurable parameters
    pub fn new(
        update_interval: Duration,
        min_gas_price: u64,
        max_gas_price: u64,
        default_gas_price: u64,
    ) -> Self {
        Self {
            price: Arc::new(AtomicU64::new(default_gas_price)),
            last_update: Arc::new(Mutex::new(Instant::now())),
            update_interval,
            min_gas_price,
            max_gas_price,
            default_gas_price,
        }
    }

    /// Create a new gas price cache with default values
    pub fn new_default() -> Self {
        Self::new(
            Duration::from_secs(3),
            10, // 10 wei minimum (Rise testnet uses very low gas prices)
            1_000_000_000, // 1 gwei maximum
            100, // 100 wei default
        )
    }
    
    /// Get the cached gas price immediately with no blocking or async calls
    /// Always returns a valid gas price for immediate transaction submission
    #[inline]
    pub fn get_immediate_price(&self) -> U256 {
        let price = self.price.load(Ordering::Relaxed);
        let bounded_price = price.clamp(self.min_gas_price, self.max_gas_price);
        U256::from(bounded_price)
    }
    
    /// Get the cached gas price, ensuring it's within bounds
    pub fn get_cached_price(&self) -> U256 {
        // Use the immediate method - no need for separate implementation
        self.get_immediate_price()
    }

    /// Get the last update time
    pub async fn get_last_update(&self) -> Instant {
        *self.last_update.lock().await
    }
    
    /// Start a background task to update gas prices
    pub fn start_price_ticker(&self, provider: Arc<Provider<Http>>, rate_limiter: Option<Arc<RpcRateLimiter>>) -> JoinHandle<()> {
        let price = self.price.clone();
        let last_update = self.last_update.clone();
        let min_gas_price = self.min_gas_price;
        let max_gas_price = self.max_gas_price;
        let default_gas_price = self.default_gas_price;
        let interval = self.update_interval;

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(interval);
            loop {
                interval.tick().await;
                // Acquire rate limiter permit if available
                let _permit = if let Some(ref rl) = rate_limiter {
                    Some(rl.acquire().await)
                } else {
                    None
                };
                match provider.get_gas_price().await {
                    Ok(new_price) => {
                        let price_u64 = new_price.as_u64();
                        
                        // If the fetched price is significantly different from our default
                        // (more than 50% difference), update our default
                        if (price_u64 as f64 / default_gas_price as f64) > 1.5 
                            || (default_gas_price as f64 / price_u64 as f64) > 1.5 {
                            debug!("Network gas price {} significantly different from default {}, updating default", 
                                  price_u64, default_gas_price);
                        }
                        
                        // Store the price, bounded by min/max
                        let bounded_price = price_u64.clamp(min_gas_price, max_gas_price);
                        price.store(bounded_price, Ordering::Relaxed);
                        
                        let mut last_update_guard = last_update.lock().await;
                        *last_update_guard = Instant::now();
                        
                        debug!("Updated gas price to {} wei (bounded)", bounded_price);
                    },
                    Err(e) => {
                        error!("Failed to update gas price: {}", e);
                        // Continue using previous gas price
                    }
                }
            }
        })
    }
}

/// Handles the processing of VRF requests in parallel
pub struct RequestProcessor {
    contract: Arc<Contract<SignerMiddleware<Provider<Http>, LocalWallet>>>,
    provider: Provider<Http>,
    nonce_manager: Arc<NonceManager>,
    gas_price_cache: Arc<GasPriceCache>,
    semaphore: Arc<Semaphore>,
    vrf_state: Arc<Mutex<VrfState>>,
    metrics: Arc<VrfMetrics>,
    rpc_url: String,
    vrf_address: Address,
    _price_ticker: JoinHandle<()>,
    client: SignerMiddleware<Provider<Http>, LocalWallet>,
    batcher: Option<Arc<TransactionBatcher>>,
}

impl RequestProcessor {
    /// Record a fulfillment event from the WebSocket (direct processing)
    pub async fn record_fulfillment(&self, request_id: U256) {
        // Record the fulfillment timestamp in metrics
        self.metrics.record_request_fulfilled(request_id);
        info!("📊 Recorded fulfillment time for request #{}", request_id);
    }
    
    /// Create a new request processor
    pub async fn new(
        rpc_url: String,
        private_key: String,
        vrf_address: Address,
        concurrency_limit: usize,
        monitoring_url: String,
        gas_price_config: Option<GasPriceConfig>,
    ) -> Result<Self> {
        // Create a provider and wallet using our utility functions
        let provider = utils::get_provider(&rpc_url).await?;
        let wallet = utils::get_wallet(&private_key)?;
        let client = SignerMiddleware::new(provider.clone(), wallet);
        
        // Create a contract instance
        let contract = Arc::new(utils::create_contract(vrf_address, &client)?);
        
        // Track processed requests to avoid duplicates - use Arc for thread safety
        let vrf_state = Arc::new(Mutex::new(VrfState::new()));
        
        // Initialize metrics tracking with monitoring service integration
        let metrics = Arc::new(VrfMetrics::new(monitoring_url));
        
        // Use the NonceManager instead of tracking nonce manually
        let nonce_manager = Arc::new(NonceManager::new());
        
        // Initialize the fast nonce tracker for the wallet address
        let wallet_address = client.address();
        nonce_manager.initialize_fast_tracker(
            wallet_address,
            "default", // Use default network name
            Arc::new(provider.clone())
        ).await?;
        
        info!("Initialized fast nonce tracker for address {}", wallet_address);
        
        // Create a gas price cache with configurable parameters
        let gas_price_cache = match gas_price_config {
            Some(config) => Arc::new(GasPriceCache::new(
                config.update_interval,
                config.min_gas_price,
                config.max_gas_price,
                config.default_gas_price,
            )),
            None => Arc::new(GasPriceCache::new_default()),
        };
        
        let price_ticker = gas_price_cache.start_price_ticker(Arc::new(provider.clone()), None);

        // Create a semaphore to limit concurrent fulfillment tasks
        let semaphore = Arc::new(Semaphore::new(concurrency_limit));

        info!("Initialized processor with {} concurrent request limit", concurrency_limit);

        // Start metrics reporting
        metrics.start_reporting_task();

        Ok(Self {
            contract,
            provider,
            nonce_manager,
            gas_price_cache,
            semaphore,
            vrf_state,
            metrics,
            rpc_url,
            vrf_address,
            _price_ticker: price_ticker,
            client,
            batcher: None,
        })
    }

    /// Create a new request processor with ultra-fast optimizations
    pub async fn new_ultra_fast(
        rpc_url: String,
        private_key: String,
        vrf_address: Address,
        concurrency_limit: usize,
        monitoring_url: String,
        gas_price_config: Option<GasPriceConfig>,
    ) -> Result<Self> {
        let provider = Arc::new(Provider::<Http>::try_from(rpc_url.clone())?);
        let wallet: LocalWallet = private_key.parse()?;
        let chain_id = provider.get_chainid().await?;
        let wallet_with_chain = wallet.with_chain_id(chain_id.as_u64());
        let client = SignerMiddleware::new((*provider).clone(), wallet_with_chain);
        
        // Create ultra-fast nonce manager for single address use case
        let wallet_address = client.address();
        let nonce_manager = Arc::new(NonceManager::new_ultra_fast(wallet_address));
        nonce_manager.initialize_ultra_fast_tracker(provider.clone()).await?;
        
        // Gas price configuration
        let gas_config = gas_price_config.unwrap_or_default();
        let gas_price_cache = Arc::new(GasPriceCache::new(
            gas_config.update_interval,
            gas_config.min_gas_price,
            gas_config.max_gas_price,
            gas_config.default_gas_price,
        ));

        // Create global RPC rate limiter (limits concurrent outbound HTTP requests)
        let rate_limiter = Arc::new(RpcRateLimiter::new(5));

        // Create transaction batcher (batches eth_sendRawTransaction into single HTTP calls)
        let batcher = Arc::new(TransactionBatcher::new(
            rpc_url.clone(),
            rate_limiter.clone(),
            10,   // flush every 10ms
            20,   // max 20 txs per batch
        ));

        // Start background gas price updates (rate-limited)
        let price_ticker = gas_price_cache.start_price_ticker(provider.clone(), Some(rate_limiter.clone()));

        let semaphore = Arc::new(Semaphore::new(concurrency_limit));
        let vrf_state = Arc::new(Mutex::new(VrfState::new()));
        let metrics = Arc::new(VrfMetrics::new(monitoring_url));

        info!("Created ULTRA-FAST RequestProcessor: concurrency={}, rate_limit=5, batch_interval=10ms", concurrency_limit);

        Ok(RequestProcessor {
            contract: Arc::new(utils::create_contract(vrf_address, &client)?),
            provider: (*provider).clone(),
            nonce_manager,
            gas_price_cache,
            semaphore,
            vrf_state,
            metrics,
            rpc_url,
            vrf_address,
            _price_ticker: price_ticker,
            client,
            batcher: Some(batcher),
        })
    }
    
    /// Process incoming events from the WebSocket
    pub async fn process_events(&self, mut event_receiver: mpsc::Receiver<Value>) -> Result<()> {
        info!("Starting high-throughput event processor with parallel request handling");
        
        // Process events as they come in
        loop {
            // Wait for new events
            tokio::select! {
                Some(value) = event_receiver.recv() => {
                    // Try to extract VRF event data
                    let message = value.to_string();
                    
                    // Check for pre-confirmation events first (highest priority for low latency)
                    if value.get("pre_confirmation").is_some() && value.get("pre_confirmation").unwrap().as_bool().unwrap_or(false) {
                        // Extract request data from pre-confirmation event
                        if let Some(request_data) = value.get("request") {
                            // Parse the request data
                            let request_id = match request_data.get("request_id")
                                .and_then(|id| id.as_str()) {
                                Some(id_str) => match U256::from_dec_str(id_str) {
                                    Ok(id) => id,
                                    Err(_) => {
                                        error!("Failed to parse request_id from pre-confirmation event");
                                        continue;
                                    }
                                },
                                None => {
                                    error!("Missing request_id in pre-confirmation event");
                                    continue;
                                }
                            };
                            
                            let requester = match request_data.get("requester")
                                .and_then(|addr| addr.as_str()) {
                                Some(addr_str) => match Address::from_str(addr_str) {
                                    Ok(addr) => addr,
                                    Err(_) => {
                                        error!("Failed to parse requester address from pre-confirmation event");
                                        continue;
                                    }
                                },
                                None => {
                                    error!("Failed to get requester from pre-confirmation event");
                                    continue;
                                }
                            };
                            
                            let num_numbers = match request_data.get("num_numbers")
                                .and_then(|num| num.as_u64()) {
                                Some(num) => num as u32,
                                _ => {
                                    error!("Failed to parse num_numbers from pre-confirmation event");
                                    continue;
                                }
                            };
                            
                            let client_seed = match request_data.get("client_seed")
                                .and_then(|seed| seed.as_str()) {
                                Some(seed_str) => match U256::from_dec_str(seed_str) {
                                    Ok(seed) => seed,
                                    Err(_) => {
                                        error!("Failed to parse client_seed from pre-confirmation event");
                                        continue;
                                    }
                                },
                                None => {
                                    error!("Missing client_seed in pre-confirmation event");
                                    continue;
                                }
                            };
                            
                            // Create the request object
                            let request = types::RequestRaisedFilter {
                                request_id,
                                requester,
                                num_numbers,
                                client_seed,
                            };
                            
                            info!("⚡️ PRE-CONFIRMATION: Processing VRF request #{} immediately", request_id);
                            
                            // Record request received timestamp
                            self.metrics.record_request_received(request_id);
                            
                            // Check if we've already processed this request
                            let already_processed = {
                                let mut state = self.vrf_state.lock().await;
                                if state.is_processed(&request_id) {
                                    info!("Already processed request #{}, skipping", request_id);
                                    true
                                } else {
                                    // Mark as processed to avoid duplicates
                                    state.mark_processed(request_id);
                                    false
                                }
                            };
                            
                            if already_processed {
                                continue;
                            }
                            
                            // Increment request counter for metrics
                            self.metrics.increment_request();
                            
                            // Spawn a task to process this request with high priority
                            info!("🚀 Spawning FAST processing for pre-confirmation request #{}", request_id);
                            self.spawn_request_processor(request).await;
                        }
                        continue;
                    }
                    
                    // Check if this is a fulfilled event by looking for the fulfilled flag
                    if value.get("fulfilled").is_some() && value.get("fulfilled").unwrap().as_bool().unwrap_or(false) {
                        // Extract request_id from the fulfilled event
                        if let Some(request_id_str) = value.get("request_id").and_then(|v| v.as_str()) {
                            if let Ok(request_id) = U256::from_dec_str(request_id_str) {
                                // Record the fulfillment timestamp in metrics
                                info!("📊 Recording fulfillment time for request #{}", request_id);
                                self.metrics.record_request_fulfilled(request_id);
                            } else {
                                error!("Failed to parse request_id from fulfilled event: {}", request_id_str);
                            }
                        }
                        continue;
                    }
                    
                    // Check if this is a recovery event by looking for the recovery flag
                    let is_recovery_event = value.get("recovery").is_some() && 
                                           value.get("recovery").unwrap().as_bool().unwrap_or(false);
                    
                    // Use our modular event detection
                    if let Some(request) = events::detect_vrf_events(&message) {
                        let request_id = request.request_id;
                        
                        // Record request received timestamp
                        self.metrics.record_request_received(request_id);
                        
                        // Check if we've already processed this request
                        let already_processed = {
                            let mut state = self.vrf_state.lock().await;
                            if state.is_processed(&request_id) {
                                info!("Already processed request #{}, skipping", request_id);
                                true
                            } else {
                                // Mark as processed to avoid duplicates
                                state.mark_processed(request_id);
                                
                                // If this is a recovery event, mark it as needing a fulfillment check
                                if is_recovery_event {
                                    info!("Recovery event detected for request #{}, will check fulfillment status", request_id);
                                    state.mark_needs_fulfillment_check(request_id);
                                }
                                false
                            }
                        };
                        
                        if already_processed {
                            continue;
                        }
                        
                        // Increment request counter for metrics
                        self.metrics.increment_request();
                        
                        // Spawn a task to process this request
                        self.spawn_request_processor(request).await;
                    }
                }
                // Add a timeout to make this loop more responsive
                _ = tokio::time::sleep(tokio::time::Duration::from_secs(1)) => {
                    // No action needed here, just keeping the loop responsive
                }
            }
        }
    }
    
    /// Spawn a new task to process a request
    pub async fn spawn_request_processor(&self, request: types::RequestRaisedFilter) {
        let request_id = request.request_id;
        
        // Clone all the Arc objects needed in the task
        let contract_clone = self.contract.clone();
        let provider_clone = self.provider.clone();
        let nonce_manager_clone = self.nonce_manager.clone();
        let gas_price_cache_clone = self.gas_price_cache.clone();
        let semaphore_clone = self.semaphore.clone();
        let vrf_state_clone = self.vrf_state.clone();
        let metrics_clone = self.metrics.clone();
        let rpc_url_clone = self.rpc_url.clone();
        let vrf_address_clone = self.vrf_address;
        let client_clone = self.client.clone();
        let batcher_clone = self.batcher.clone();

        // Spawn a new task to handle this request
        info!("🚀 Spawning parallel task for request #{}", request_id);
        tokio::spawn(async move {
            // Acquire a permit from the semaphore to limit concurrency
            let _permit = match semaphore_clone.acquire_owned().await {
                Ok(permit) => permit,
                Err(e) => {
                    error!("Failed to acquire semaphore permit for request #{}: {}", request_id, e);
                    return;
                }
            };
            
            let needs_fulfillment_check = {
                let state = vrf_state_clone.lock().await;
                state.should_check_fulfillment(&request_id)
            };
            
            // Check if already fulfilled for recovery events
            if needs_fulfillment_check {
                match recovery::is_request_fulfilled(&rpc_url_clone, vrf_address_clone, request_id).await {
                    Ok(true) => {
                        info!("Skipping already fulfilled request #{}", request_id);
                        return;
                    },
                    Ok(false) => {
                        info!("Confirmed request #{} needs fulfillment, proceeding", request_id);
                    },
                    Err(e) => {
                        error!("Error checking if request #{} is fulfilled: {}", request_id, e);
                        // Continue processing anyway as a fallback
                    }
                }
            }
            
            // Max retry attempts
            const MAX_ATTEMPTS: u8 = 3;
            let mut attempt = 0;
            
            while attempt < MAX_ATTEMPTS {
                attempt += 1;
                
                // ULTRA-FAST PATH: Get nonce immediately with zero blocking
                let nonce = if let Some(ultra_fast_nonce) = nonce_manager_clone.get_next_nonce_ultra_fast() {
                    info!("⚡ Got ULTRA-FAST nonce {} for request #{}", ultra_fast_nonce, request_id);
                    Ok(ultra_fast_nonce)
                } else if let Some(fast_nonce) = nonce_manager_clone.get_next_nonce_fast(
                    client_clone.address(), 
                    "default"  // Match the name used during initialization
                ) {
                    info!("Got fast nonce {} for request #{}", fast_nonce, request_id);
                    Ok(fast_nonce)
                } else {
                    // Fall back to the legacy method if fast tracker isn't available
                    info!("Fast nonce unavailable, falling back to legacy nonce tracker for request #{}", request_id);
                    nonce_manager_clone.get_next_nonce(
                        client_clone.address(), 
                        "staging",
                        &provider_clone
                    ).await
                };

                match nonce {
                    Ok(nonce) => {
                        info!("Using nonce {} for request #{} (attempt {}/{})", 
                            nonce, request_id, attempt, MAX_ATTEMPTS);
                        nonce
                    },
                    Err(e) => {
                        error!("Failed to get nonce for request #{}: {} (attempt {}/{})",
                            request_id, e, attempt, MAX_ATTEMPTS);
                        
                        if attempt < MAX_ATTEMPTS {
                            // Mark this request as needing a fulfillment check before retrying
                            let mut state = vrf_state_clone.lock().await;
                            state.mark_needs_fulfillment_check(request_id);
                            
                            // Add a delay after errors to allow network to stabilize
                            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                            continue;
                        } else {
                            metrics_clone.increment_error();
                            error!("❌ Max attempts reached for getting nonce for request #{}", request_id);
                            return;
                        }
                    }
                };
                
                // Record the fulfillment sent timestamp
                metrics_clone.record_fulfillment_sent(request_id, Some(request.num_numbers));
                
                // IMMEDIATE GAS PRICE ACCESS - no blocking, no network I/O
                let cached_gas_price = gas_price_cache_clone.get_immediate_price();
                
                // Process the VRF request with cached gas price
                match fulfillment::process_vrf_request(
                    &contract_clone,
                    request.clone(),
                    nonce.expect("Nonce should be valid here"),
                    Some(&nonce_manager_clone),
                    Some(&metrics_clone),
                    Some(cached_gas_price),
                    batcher_clone.as_deref(),
                ).await {
                    Ok(_) => {
                        metrics_clone.increment_success();
                        info!("✅ Successfully fulfilled request #{} (attempt {}/{})", 
                            request_id, attempt, MAX_ATTEMPTS);
                        return;
                    },
                    Err(e) => {
                        let err_str = e.to_string();
                        error!("❌ Failed to process request #{}: {} (attempt {}/{})", 
                            request_id, err_str, attempt, MAX_ATTEMPTS);
                        
                        // Check for nonce-related errors
                        if err_str.contains("nonce") || 
                           err_str.contains("replacement transaction underpriced") || 
                           err_str.contains("transaction underpriced") {
                            
                            info!("Nonce error detected for request #{}, force-syncing nonce tracker", request_id);

                            // Force-sync the ultra-fast nonce tracker with on-chain state
                            if let Err(sync_err) = nonce_manager_clone
                                .force_sync_ultra_fast(&provider_clone)
                                .await {
                                error!("Failed to force-sync ultra-fast nonce for request #{}: {}", request_id, sync_err);
                            }
                            // Also reset legacy tracker
                            if let Err(reset_err) = nonce_manager_clone
                                .reset_nonce(client_clone.address(), "staging", &provider_clone)
                                .await {
                                error!("Failed to reset nonce for request #{}: {}", request_id, reset_err);
                            }
                            
                            // Mark for fulfillment check on retry
                            let mut state = vrf_state_clone.lock().await;
                            state.mark_needs_fulfillment_check(request_id);
                        } else if err_str.contains("already known") || 
                                 err_str.contains("known transaction") {
                            // Transaction is already in the mempool, consider it a success
                            metrics_clone.increment_success();
                            info!("✅ Request #{} transaction already in mempool, considering successful", request_id);
                            return;
                        } 
                        
                        // For all errors, if we have retries left, wait and retry
                        if attempt < MAX_ATTEMPTS {
                            // Exponential backoff between retries
                            let backoff = 200 * 2u64.pow(attempt as u32);
                            tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                        } else {
                            metrics_clone.increment_error();
                            error!("❌ Max attempts reached for request #{}", request_id);
                        }
                    }
                }
            }
        });
    }
}

/// Configuration for gas price parameters
#[derive(Debug, Clone)]
pub struct GasPriceConfig {
    pub update_interval: Duration,
    pub min_gas_price: u64,
    pub max_gas_price: u64,
    pub default_gas_price: u64,
}

impl Default for GasPriceConfig {
    fn default() -> Self {
        Self {
            update_interval: Duration::from_secs(3),
            min_gas_price: 10, // 10 wei (Rise testnet uses very low gas prices)
            max_gas_price: 1_000_000_000, // 1 gwei maximum
            default_gas_price: 100, // 100 wei default
        }
    }
}
