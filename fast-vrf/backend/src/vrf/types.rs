use ethers::prelude::*;

/// VRF Request event structure that matches the Solidity contract's event signature
#[derive(Debug, Clone, EthEvent)]
#[ethevent(
    name = "RequestRaised",
    abi = "RequestRaised(uint256,address,uint32,uint256)"
)]
pub struct RequestRaisedFilter {
    #[ethevent(indexed)]
    pub request_id: U256,
    #[ethevent(indexed)]
    pub requester: Address,
    pub num_numbers: u32,
    pub client_seed: U256,
}

/// Represents a decoded VRF request with all necessary information to fulfill it
#[derive(Debug, Clone)]
pub struct VrfRequest {
    pub request_id: U256,
    pub requester: Address,
    pub num_numbers: u32,
    pub client_seed: U256,
    pub tx_hash: H256,
    pub block_number: Option<U64>,
}

/// State to track processed requests and avoid duplicates
#[derive(Debug, Default)]
pub struct VrfState {
    pub processed_requests: std::collections::HashSet<U256>,
    /// Requests that need fulfillment check (requeued or from recovery)
    pub needs_fulfillment_check: std::collections::HashSet<U256>,
}

impl VrfState {
    pub fn new() -> Self {
        Self {
            processed_requests: std::collections::HashSet::new(),
            needs_fulfillment_check: std::collections::HashSet::new(),
        }
    }

    pub fn is_processed(&self, request_id: &U256) -> bool {
        self.processed_requests.contains(request_id)
    }

    pub fn mark_processed(&mut self, request_id: U256) {
        self.processed_requests.insert(request_id);
    }
    
    /// Check if a request needs fulfillment validation
    /// This is true for requests that were requeued or from recovery process
    pub fn should_check_fulfillment(&self, request_id: &U256) -> bool {
        self.needs_fulfillment_check.contains(request_id)
    }
    
    /// Mark a request as needing fulfillment validation
    /// Used when requeuing failed requests or during recovery
    pub fn mark_needs_fulfillment_check(&mut self, request_id: U256) {
        self.needs_fulfillment_check.insert(request_id);
    }
    
    /// Clear fulfillment check flag
    /// Called after a fulfillment check is complete
    pub fn clear_fulfillment_check(&mut self, request_id: &U256) {
        self.needs_fulfillment_check.remove(request_id);
    }
}
