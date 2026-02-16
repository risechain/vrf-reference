use std::sync::Arc;
use tokio::sync::Semaphore;
use tracing::debug;

/// Global rate limiter for outbound RPC requests.
/// Prevents overwhelming the RPC endpoint with concurrent HTTP calls,
/// which triggers Cloudflare rate limiting (HTTP 1015).
#[derive(Clone)]
pub struct RpcRateLimiter {
    semaphore: Arc<Semaphore>,
    max_concurrent: usize,
}

impl RpcRateLimiter {
    /// Create a new rate limiter with the given max concurrent requests
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_concurrent)),
            max_concurrent,
        }
    }

    /// Acquire a permit before making an RPC call.
    /// Returns a guard that releases the permit when dropped.
    pub async fn acquire(&self) -> RpcPermit {
        let permit = self.semaphore.clone().acquire_owned().await
            .expect("RPC rate limiter semaphore closed");
        debug!("RPC permit acquired ({} available)", self.semaphore.available_permits());
        RpcPermit { _permit: permit }
    }

    /// Get the number of available permits
    pub fn available(&self) -> usize {
        self.semaphore.available_permits()
    }

    /// Get the max concurrent limit
    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent
    }
}

/// Guard that releases an RPC rate limit permit when dropped
pub struct RpcPermit {
    _permit: tokio::sync::OwnedSemaphorePermit,
}
