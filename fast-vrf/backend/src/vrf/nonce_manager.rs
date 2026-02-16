use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;
use ethers::prelude::*;
use ethers::providers::{Http, Provider};
use std::time::{Duration, Instant};
use anyhow::{Result, anyhow};
use tracing::{debug, info, warn};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::task::JoinHandle;

// Define our own result type
type AppResult<T> = Result<T>;

/// Tracks individual pending transactions
#[derive(Debug, Clone)]
struct PendingTx {
    nonce: U256,
    tx_hash: H256,
    submitted_at: Instant,
    confirmed: bool,
}

/// Fast nonce tracker using atomic counters
/// Eliminates mutex contention in the hot path
pub struct FastNonceTracker {
    next_nonce: Arc<AtomicU64>,
    last_confirmed: Arc<AtomicU64>,
    sync_task: Option<JoinHandle<()>>,
}

impl FastNonceTracker {
    /// Create a new fast nonce tracker
    pub fn new(initial_nonce: U256) -> Self {
        Self {
            next_nonce: Arc::new(AtomicU64::new(initial_nonce.as_u64())),
            last_confirmed: Arc::new(AtomicU64::new(initial_nonce.as_u64())),
            sync_task: None,
        }
    }
    
    /// Get the next nonce synchronously with no blocking
    pub fn get_next_nonce(&self) -> U256 {
        U256::from(self.next_nonce.fetch_add(1, Ordering::SeqCst))
    }
    
    /// Immediately sync with blockchain nonce and start background task
    pub async fn start_sync_task(&mut self, provider: Arc<Provider<Http>>, address: Address) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Immediately sync with the blockchain before we start the task
        if let Ok(chain_nonce) = provider.get_transaction_count(address, None).await {
            let chain_nonce = chain_nonce.as_u64();
            let current = self.next_nonce.load(Ordering::SeqCst);
            
            // Update the last confirmed nonce
            self.last_confirmed.store(chain_nonce, Ordering::SeqCst);
            
            // Always initialize with chain nonce to avoid "nonce too low" errors
            // If chain nonce is ahead of our next nonce, update it
            if chain_nonce >= current {
                info!("Initializing nonce tracker with blockchain nonce {}", chain_nonce);
                self.next_nonce.store(chain_nonce, Ordering::SeqCst);
            }
        } else {
            return Err("Failed to get initial nonce from blockchain".into());
        }
        
        let next_nonce = self.next_nonce.clone();
        let last_confirmed = self.last_confirmed.clone();
        
        let handle = tokio::spawn(async move {
            // Sync more frequently (every 3 seconds) to reduce nonce conflicts
            let mut interval = tokio::time::interval(Duration::from_secs(3));
            loop {
                interval.tick().await;
                if let Ok(chain_nonce) = provider.get_transaction_count(address, None).await {
                    let chain_nonce = chain_nonce.as_u64();
                    let current = next_nonce.load(Ordering::SeqCst);
                    
                    // Update the last confirmed nonce
                    last_confirmed.store(chain_nonce, Ordering::SeqCst);
                    
                    // If chain nonce is ahead of our next nonce, update it
                    if chain_nonce > current {
                        info!("Chain nonce {} is ahead of our next nonce {}, updating", chain_nonce, current);
                        next_nonce.store(chain_nonce, Ordering::SeqCst);
                    }
                }
            }
        });
        
        self.sync_task = Some(handle);
        Ok(())
    }
    
    /// Get the last confirmed nonce from the blockchain
    pub fn get_last_confirmed(&self) -> U256 {
        U256::from(self.last_confirmed.load(Ordering::SeqCst))
    }
}

/// Ultra-fast nonce tracker for single address use case
/// Eliminates ALL mutex contention by using only atomic operations
pub struct UltraFastNonceTracker {
    next_nonce: Arc<AtomicU64>,
    last_confirmed: Arc<AtomicU64>,
    address: Address,
    _sync_task: Option<JoinHandle<()>>,
}

impl UltraFastNonceTracker {
    /// Create a new ultra-fast nonce tracker
    pub fn new(initial_nonce: U256, address: Address) -> Self {
        Self {
            next_nonce: Arc::new(AtomicU64::new(initial_nonce.as_u64())),
            last_confirmed: Arc::new(AtomicU64::new(initial_nonce.as_u64())),
            address,
            _sync_task: None,
        }
    }

    /// Get the next nonce - completely lock-free and non-blocking
    #[inline]
    pub fn get_next_nonce(&self) -> U256 {
        U256::from(self.next_nonce.fetch_add(1, Ordering::SeqCst))
    }

    /// Start background sync task - call once during initialization
    pub async fn start_sync_task(&mut self, provider: Arc<Provider<Http>>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Immediately sync with blockchain
        if let Ok(chain_nonce) = provider.get_transaction_count(self.address, None).await {
            let chain_nonce_u64 = chain_nonce.as_u64();
            let current = self.next_nonce.load(Ordering::SeqCst);

            self.last_confirmed.store(chain_nonce_u64, Ordering::SeqCst);

            if chain_nonce_u64 >= current {
                info!("UltraFast: Initializing nonce with blockchain value {}", chain_nonce_u64);
                self.next_nonce.store(chain_nonce_u64, Ordering::SeqCst);
            }
        }

        // Share the actual atomic values with the background task (not copies!)
        let next_nonce = self.next_nonce.clone();
        let last_confirmed = self.last_confirmed.clone();
        let address = self.address;

        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            loop {
                interval.tick().await;
                if let Ok(chain_nonce) = provider.get_transaction_count(address, None).await {
                    let chain_nonce_u64 = chain_nonce.as_u64();
                    let current = next_nonce.load(Ordering::SeqCst);

                    last_confirmed.store(chain_nonce_u64, Ordering::SeqCst);

                    // Only update if blockchain is ahead (handles confirmed transactions)
                    if chain_nonce_u64 > current {
                        info!("UltraFast: Chain nonce {} ahead of current {}, updating", chain_nonce_u64, current);
                        next_nonce.store(chain_nonce_u64, Ordering::SeqCst);
                    }
                }
            }
        });

        self._sync_task = Some(handle);
        Ok(())
    }

    /// Force-sync the nonce counter with the on-chain value
    pub async fn force_sync(&self, provider: &Provider<Http>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let chain_nonce = provider.get_transaction_count(self.address, None).await?;
        let chain_nonce_u64 = chain_nonce.as_u64();
        let current = self.next_nonce.load(Ordering::SeqCst);
        if chain_nonce_u64 > current {
            info!("UltraFast: Force-syncing nonce from {} to {}", current, chain_nonce_u64);
            self.next_nonce.store(chain_nonce_u64, Ordering::SeqCst);
        }
        self.last_confirmed.store(chain_nonce_u64, Ordering::SeqCst);
        Ok(())
    }

    /// Get last confirmed nonce
    #[inline]
    pub fn get_last_confirmed(&self) -> U256 {
        U256::from(self.last_confirmed.load(Ordering::Relaxed))
    }
}

/// Manages nonces for wallet addresses across different networks
/// Properly handles pending transactions to avoid nonce collisions
#[derive(Clone)]
pub struct NonceManager {
    /// Maps (wallet_address, network_name) -> NonceTracker (legacy mode)
    trackers: Arc<Mutex<HashMap<(Address, String), NonceTracker>>>,
    
    /// Fast trackers using atomic counters - no mutex needed for access
    fast_trackers: Arc<Mutex<HashMap<(Address, String), Arc<FastNonceTracker>>>>,
    
    /// Ultra-fast tracker for single address use case
    ultra_fast_tracker: Option<Arc<Mutex<Option<UltraFastNonceTracker>>>>,
    ultra_fast_address: Option<Address>,
}

#[derive(Debug)]
struct NonceTracker {
    /// The next nonce to use (always increments, never goes backwards)
    next_nonce: U256,
    /// Track pending transactions to handle confirmations/failures
    pending_txs: HashMap<U256, PendingTx>,
    /// Last time we synced with the blockchain
    last_sync: Instant,
    /// How often to resync with blockchain (to handle external transactions)
    sync_interval: Duration,
}

impl NonceTracker {
    fn new(initial_nonce: U256) -> Self {
        Self {
            next_nonce: initial_nonce,
            pending_txs: HashMap::new(),
            last_sync: Instant::now(),
            sync_interval: Duration::from_secs(30), // Resync every 30 seconds
        }
    }
    
    /// Get the next nonce and mark it as pending
    fn get_next_nonce(&mut self) -> U256 {
        let nonce = self.next_nonce;
        self.next_nonce += U256::one();
        nonce
    }
    
    /// Mark a transaction as submitted with the given nonce
    fn mark_pending(&mut self, nonce: U256, tx_hash: H256) {
        self.pending_txs.insert(nonce, PendingTx {
            nonce,
            tx_hash,
            submitted_at: Instant::now(),
            confirmed: false,
        });
        debug!("Marked transaction {} with nonce {} as pending", tx_hash, nonce);
    }
    
    /// Mark a transaction as confirmed and clean up
    fn mark_confirmed(&mut self, nonce: U256) {
        if let Some(mut pending_tx) = self.pending_txs.remove(&nonce) {
            pending_tx.confirmed = true;
            debug!("Confirmed transaction with nonce {}", nonce);
        }
    }
    
    /// Check if we need to resync with the blockchain
    fn needs_sync(&self) -> bool {
        self.last_sync.elapsed() > self.sync_interval
    }
    
    /// Clean up old pending transactions that might have been dropped
    fn cleanup_stale_transactions(&mut self, current_blockchain_nonce: U256) {
        let cutoff_time = Instant::now() - Duration::from_secs(300); // 5 minutes
        
        // Remove transactions that are older than 5 minutes and below blockchain nonce
        let to_remove: Vec<U256> = self.pending_txs
            .iter()
            .filter(|(nonce, tx)| {
                **nonce < current_blockchain_nonce || tx.submitted_at < cutoff_time
            })
            .map(|(nonce, _)| *nonce)
            .collect();
            
        for nonce in to_remove {
            if let Some(tx) = self.pending_txs.remove(&nonce) {
                warn!("Cleaned up stale transaction {} with nonce {}", tx.tx_hash, nonce);
            }
        }
    }
}

impl NonceManager {
    pub fn new() -> Self {
        Self {
            trackers: Arc::new(Mutex::new(HashMap::new())),
            fast_trackers: Arc::new(Mutex::new(HashMap::new())),
            ultra_fast_tracker: None,
            ultra_fast_address: None,
        }
    }
    
    /// Create a new nonce manager with ultra-fast tracker for single address use case
    pub fn new_ultra_fast(address: Address) -> Self {
        Self {
            trackers: Arc::new(Mutex::new(HashMap::new())),
            fast_trackers: Arc::new(Mutex::new(HashMap::new())),
            ultra_fast_tracker: Some(Arc::new(Mutex::new(None))),
            ultra_fast_address: Some(address),
        }
    }
    
    /// Get the next nonce using the optimized fast path
    /// This is a non-async, non-blocking function that can be called from hot paths
    pub fn get_next_nonce_fast(&self, wallet_address: Address, network_name: &str) -> Option<U256> {
        // Access to the HashMap is still protected by a mutex, but the actual nonce increment is lock-free
        if let Ok(trackers) = self.fast_trackers.try_lock() {
            let key = (wallet_address, network_name.to_string());
            if let Some(tracker) = trackers.get(&key) {
                return Some(tracker.get_next_nonce());
            }
        }
        None
    }
    
    /// Initialize the fast nonce tracker for an address
    /// Call this at startup time to prepare for fast nonce allocation
    pub async fn initialize_fast_tracker(
        &self,
        wallet_address: Address,
        network_name: &str,
        provider: Arc<Provider<Http>>
    ) -> Result<()> {
        let mut trackers = self.fast_trackers.lock().await;
        let key = (wallet_address, network_name.to_string());
        
        // Check if already initialized
        if trackers.contains_key(&key) {
            return Ok(());
        }
        
        // Get current nonce from blockchain
        let blockchain_nonce = provider
            .get_transaction_count(wallet_address, Some(BlockId::Number(BlockNumber::Pending)))
            .await
            .map_err(|e| anyhow!("Failed to get blockchain nonce: {}", e))?;
        
        info!("Initializing fast nonce tracker for {} with nonce {}", wallet_address, blockchain_nonce);
        
        // Create and initialize the fast tracker
        let mut fast_tracker = FastNonceTracker::new(blockchain_nonce);
        
        // Call the async start_sync_task method
        fast_tracker.start_sync_task(provider.clone(), wallet_address).await
            .map_err(|e| anyhow!("Failed to start nonce sync task: {}", e))?;
        
        // Store in the map
        trackers.insert(key, Arc::new(fast_tracker));
        
        Ok(())
    }
    
    /// Get the next nonce for a wallet on a specific network
    /// This function ensures no nonce collisions even with pending transactions
    pub async fn get_next_nonce(
        &self, 
        wallet_address: Address, 
        network_name: &str, 
        provider: &Provider<Http>
    ) -> AppResult<U256> {
        let mut trackers = self.trackers.lock().await;
        let key = (wallet_address, network_name.to_string());
        
        // Get or create tracker for this wallet/network combination
        let tracker = match trackers.get_mut(&key) {
            Some(tracker) => {
                // Check if we need to resync with blockchain
                if tracker.needs_sync() {
                    self.resync_tracker(tracker, wallet_address, provider).await
                        .map_err(|e| anyhow!("Failed to resync nonce tracker: {}", e))?;
                }
                tracker
            }
            None => {
                // First time - initialize from blockchain
                let blockchain_nonce = self.get_blockchain_nonce(wallet_address, provider).await
                    .map_err(|e| anyhow!("Failed to get blockchain nonce: {}", e))?;
                let tracker = NonceTracker::new(blockchain_nonce);
                trackers.insert(key.clone(), tracker);
                trackers.get_mut(&key).unwrap()
            }
        };
        
        // Get the next nonce
        let nonce = tracker.get_next_nonce();
        
        debug!("Allocated nonce {} for address {} on network {} (pending: {})", 
               nonce, wallet_address, network_name, tracker.pending_txs.len());
        
        Ok(nonce)
    }
    
    /// Mark a transaction as submitted (call this after successful tx submission)
    pub async fn mark_transaction_submitted(
        &self,
        wallet_address: Address,
        network_name: &str,
        nonce: U256,
        tx_hash: H256,
    ) {
        let mut trackers = self.trackers.lock().await;
        let key = (wallet_address, network_name.to_string());
        
        if let Some(tracker) = trackers.get_mut(&key) {
            tracker.mark_pending(nonce, tx_hash);
        }
    }
    
    /// Mark a transaction as confirmed (call this when you get a receipt)
    pub async fn mark_transaction_confirmed(
        &self,
        wallet_address: Address,
        network_name: &str,
        nonce: U256,
    ) {
        let mut trackers = self.trackers.lock().await;
        let key = (wallet_address, network_name.to_string());
        
        if let Some(tracker) = trackers.get_mut(&key) {
            tracker.mark_confirmed(nonce);
        }
    }
    
    /// Reset the nonce for a wallet (use when there are nonce errors)
    pub async fn reset_nonce(
        &self, 
        wallet_address: Address, 
        network_name: &str, 
        provider: &Provider<Http>
    ) -> AppResult<()> {
        let mut trackers = self.trackers.lock().await;
        let key = (wallet_address, network_name.to_string());
        
        // Get fresh nonce from blockchain
        let blockchain_nonce = self.get_blockchain_nonce(wallet_address, provider).await
            .map_err(|e| anyhow!("Failed to get blockchain nonce: {}", e))?;
        
        // Reset the tracker
        let tracker = NonceTracker::new(blockchain_nonce);
        trackers.insert(key, tracker);
        
        info!("Reset nonce to {} for address {} on network {}", 
              blockchain_nonce, wallet_address, network_name);
        
        Ok(())
    }
    
    /// Get the current nonce from the blockchain (includes pending transactions)
    async fn get_blockchain_nonce(
        &self,
        wallet_address: Address,
        provider: &Provider<Http>
    ) -> Result<U256, Box<dyn std::error::Error + Send + Sync>> {
        // Use "pending" to include pending transactions in mempool
        let nonce = provider
            .get_transaction_count(wallet_address, Some(BlockId::Number(BlockNumber::Pending)))
            .await
            .map_err(|e| format!("Failed to get nonce: {}", e))?;
            
        debug!("Fetched blockchain nonce {} for address {}", nonce, wallet_address);
        Ok(nonce)
    }
    
    /// Resync a tracker with the current blockchain state
    async fn resync_tracker(
        &self,
        tracker: &mut NonceTracker,
        wallet_address: Address,
        provider: &Provider<Http>
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let blockchain_nonce = self.get_blockchain_nonce(wallet_address, provider).await?;
        
        // Clean up stale transactions
        tracker.cleanup_stale_transactions(blockchain_nonce);
        
        // If blockchain nonce is higher than our next nonce, update it
        // This handles cases where external transactions were made
        if blockchain_nonce > tracker.next_nonce {
            warn!("External transaction detected. Updating nonce from {} to {}", 
                  tracker.next_nonce, blockchain_nonce);
            tracker.next_nonce = blockchain_nonce;
        }
        
        tracker.last_sync = Instant::now();
        
        debug!("Resynced tracker for address {}. Blockchain nonce: {}, Our next nonce: {}, Pending: {}", 
               wallet_address, blockchain_nonce, tracker.next_nonce, tracker.pending_txs.len());
        
        Ok(())
    }
    
    /// Get status information for debugging
    pub async fn get_status(&self, wallet_address: Address, network_name: &str) -> Option<NonceStatus> {
        let trackers = self.trackers.lock().await;
        let key = (wallet_address, network_name.to_string());
        
        // Check legacy trackers first
        if let Some(tracker) = trackers.get(&key) {
            return Some(NonceStatus {
                next_nonce: tracker.next_nonce,
                pending_count: tracker.pending_txs.len(),
                last_sync: tracker.last_sync,
            });
        }
        
        // Then check fast trackers
        let fast_trackers = self.fast_trackers.lock().await;
        if let Some(tracker) = fast_trackers.get(&key) {
            return Some(NonceStatus {
                next_nonce: U256::from(tracker.next_nonce.load(Ordering::Relaxed)),
                pending_count: 0, // Fast trackers don't track individual transactions
                last_sync: Instant::now(), // Fast trackers sync continuously
            });
        }
        
        None
    }
    
    /// Get the next nonce using the ultra-fast path (completely lock-free)
    /// This is the fastest possible nonce allocation for single-address VRF use case
    pub fn get_next_nonce_ultra_fast(&self) -> Option<U256> {
        if let Some(ultra_tracker) = &self.ultra_fast_tracker {
            // This is a very quick lock just to get the reference
            if let Ok(tracker_guard) = ultra_tracker.try_lock() {
                if let Some(ref tracker) = *tracker_guard {
                    return Some(tracker.get_next_nonce());
                }
            }
        }
        None
    }
    
    /// Initialize the ultra-fast tracker (call once at startup)
    pub async fn initialize_ultra_fast_tracker(&self, provider: Arc<Provider<Http>>) -> Result<()> {
        if let (Some(ultra_tracker), Some(address)) = (&self.ultra_fast_tracker, &self.ultra_fast_address) {
            // Get initial nonce from blockchain
            let initial_nonce = provider.get_transaction_count(*address, None).await
                .map_err(|e| anyhow!("Failed to get initial nonce: {}", e))?;
            
            let mut new_tracker = UltraFastNonceTracker::new(initial_nonce, *address);
            new_tracker.start_sync_task(provider).await
                .map_err(|e| anyhow!("Failed to start sync task: {}", e))?;
            
            let mut tracker_guard = ultra_tracker.lock().await;
            *tracker_guard = Some(new_tracker);
            
            info!("Initialized ultra-fast nonce tracker for address {} with nonce {}", address, initial_nonce);
            Ok(())
        } else {
            Err(anyhow!("Ultra-fast tracker not configured"))
        }
    }

    /// Force-sync the ultra-fast tracker with the on-chain nonce.
    /// Call this after nonce errors to immediately update the counter.
    pub async fn force_sync_ultra_fast(&self, provider: &Provider<Http>) -> Result<()> {
        if let Some(ultra_tracker) = &self.ultra_fast_tracker {
            let tracker_guard = ultra_tracker.lock().await;
            if let Some(tracker) = tracker_guard.as_ref() {
                tracker.force_sync(provider).await
                    .map_err(|e| anyhow!("Failed to force-sync ultra-fast nonce: {}", e))?;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct NonceStatus {
    pub next_nonce: U256,
    pub pending_count: usize,
    pub last_sync: Instant,
}