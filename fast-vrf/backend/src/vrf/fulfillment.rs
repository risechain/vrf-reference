use ethers::prelude::*;
use anyhow::{Result, anyhow};
use std::fmt;
use std::error::Error as StdError;
use tracing::{info, error};
use sha2::{Sha256, Digest};
use tokio::time::timeout;
use std::time::Duration;
use rand::{SeedableRng, RngCore};
use rand_chacha::ChaCha20Rng;
use super::types::RequestRaisedFilter;
use ethers::utils::{keccak256, hex};
use super::metrics::VrfMetrics;
use super::tx_batcher::TransactionBatcher;

/// Domain separation tag for VRF seed derivation.
///
/// The tag keeps the seed derivation hash distinct from every other hash the backend computes,
/// so a value produced here can never be reinterpreted as a signature over transaction data or
/// over the fulfillment payload.
const VRF_SEED_DOMAIN: &[u8] = b"RISE-VRF-SEED-v1";

/// Custom error types for VRF fulfillment operations
#[derive(Debug)]
pub enum FulfillmentError {
    NonceError(String),
    UnderpricedError(String),
    AlreadyKnownError(String),
    TransactionRevertedError(String),
    NetworkError(String),
    TimeoutError(String),
    RateLimitError(String),
    OtherError(String),
}

// Implement Display for FulfillmentError
impl fmt::Display for FulfillmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FulfillmentError::NonceError(s) => write!(f, "Nonce error: {}", s),
            FulfillmentError::UnderpricedError(s) => write!(f, "Transaction underpriced: {}", s),
            FulfillmentError::AlreadyKnownError(s) => write!(f, "Transaction already known: {}", s),
            FulfillmentError::TransactionRevertedError(s) => write!(f, "Transaction reverted: {}", s),
            FulfillmentError::NetworkError(s) => write!(f, "Network error: {}", s),
            FulfillmentError::TimeoutError(s) => write!(f, "Timeout error: {}", s),
            FulfillmentError::RateLimitError(s) => write!(f, "Rate limited: {}", s),
            FulfillmentError::OtherError(s) => write!(f, "Other error: {}", s),
        }
    }
}

// Implement StdError for FulfillmentError
impl StdError for FulfillmentError {}

impl FulfillmentError {
    /// Returns true if this error is a rate limit and should trigger backoff, not gas bumps
    pub fn is_rate_limit(&self) -> bool {
        matches!(self, FulfillmentError::RateLimitError(_))
    }
}

/// Helper function to classify errors
pub fn classify_error(err: &str) -> FulfillmentError {
    // Rate limit errors (Cloudflare HTTP 1015, HTTP 429, explicit rate limit messages)
    if err.contains("1015") || err.contains("429") || err.contains("rate limit")
        || err.contains("Too Many Requests") || err.contains("rate_limit")
    {
        FulfillmentError::RateLimitError(err.to_string())
    } else if err.contains("nonce") {
        FulfillmentError::NonceError(err.to_string())
    } else if err.contains("replacement transaction underpriced") || err.contains("transaction underpriced") {
        FulfillmentError::UnderpricedError(err.to_string())
    } else if err.contains("already known") || err.contains("known transaction") {
        FulfillmentError::AlreadyKnownError(err.to_string())
    } else if err.contains("reverted") {
        FulfillmentError::TransactionRevertedError(err.to_string())
    } else if err.contains("timeout") || err.contains("timed out") {
        FulfillmentError::TimeoutError(err.to_string())
    } else if err.contains("network") || err.contains("connection") || err.contains("transport") {
        FulfillmentError::NetworkError(err.to_string())
    } else {
        FulfillmentError::OtherError(err.to_string())
    }
}

/// Process a VRF request with the given nonce and sign the results
pub async fn process_vrf_request(
    contract: &Contract<SignerMiddleware<Provider<Http>, LocalWallet>>,
    request: RequestRaisedFilter,
    nonce: U256,
    nonce_manager: Option<&super::nonce_manager::NonceManager>,
    metrics: Option<&VrfMetrics>,
    cached_gas_price: Option<U256>,
    batcher: Option<&TransactionBatcher>,
) -> Result<()> {
    // Ensure we're generating at least one random number
    let num_to_generate = if request.num_numbers > 0 { 
        request.num_numbers 
    } else { 
        info!("Request specified 0 numbers, defaulting to 1");
        1 
    };
    
    info!("Generating {} random numbers for request #{} with client seed: {}", 
         num_to_generate, request.request_id, request.client_seed);
    
    // Get the provider for client operations. The signer has to be resolved before the random
    // numbers are generated, because the PRNG seed is bound to the backend's private key.
    let provider = contract.client();
    let wallet = provider.signer();

    // Convert U256 to bytes for hashing (using a 32-byte array)
    let mut request_id_bytes = [0u8; 32];
    let mut client_seed_bytes = [0u8; 32];
    request.request_id.to_big_endian(&mut request_id_bytes);
    request.client_seed.to_big_endian(&mut client_seed_bytes);

    // Derive secret, request-specific entropy. The request id and the client seed are both
    // public on chain the moment the request is raised, so hashing only those two values would
    // let anybody recompute the outcome before the fulfillment transaction lands. Signing a
    // domain-separated digest of the request with the backend key yields a value that is still
    // deterministic for a given request (ECDSA nonces are derived per RFC 6979, so recovery
    // reruns reproduce it) but that cannot be predicted without the private key.
    let seed_commitment = keccak256(
        [
            VRF_SEED_DOMAIN,
            request_id_bytes.as_slice(),
            client_seed_bytes.as_slice(),
        ]
        .concat(),
    );
    let seed_signature = wallet.sign_hash(ethers::types::H256::from(seed_commitment))?;
    let mut seed_entropy = [0u8; 64];
    seed_signature.r.to_big_endian(&mut seed_entropy[0..32]);
    seed_signature.s.to_big_endian(&mut seed_entropy[32..64]);

    // Generate random numbers using a deterministic PRNG keyed by the secret entropy above.
    let mut hasher = Sha256::new();
    hasher.update(VRF_SEED_DOMAIN);
    hasher.update(&seed_entropy);
    hasher.update(&request_id_bytes);
    hasher.update(&client_seed_bytes);
    let seed = hasher.finalize();

    // Create deterministic RNG from seed
    let mut seed_array = [0u8; 32];
    seed_array.copy_from_slice(&seed);
    let mut rng = ChaCha20Rng::from_seed(seed_array);
    
    // Generate the random numbers
    let mut random_numbers = Vec::with_capacity(num_to_generate as usize);
    for _ in 0..num_to_generate {
        let mut bytes = [0u8; 8];
        rng.fill_bytes(&mut bytes);
        random_numbers.push(u64::from_be_bytes(bytes));
    }
    
    info!("Submitting random numbers for request #{}: {}", 
         request.request_id, 
         random_numbers.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "));

    info!("Generating proof using backend private key");
    
    // Create the message hash (matches Solidity's keccak256(abi.encode(requestId, clientSeed, randomNumbers)))
    let data_to_hash = ethers::abi::encode(&[
        ethers::abi::Token::Uint(request.request_id),
        ethers::abi::Token::Uint(request.client_seed),
        ethers::abi::Token::Array(
            random_numbers.iter()
                .map(|n| ethers::abi::Token::Uint(U256::from(*n)))
                .collect()
        )
    ]);
    
    // Hash the data
    let data_hash = keccak256(data_to_hash);
    info!("Message data hash for signing: 0x{}", hex::encode(&data_hash));
    
    // Convert to H256 for signing
    let message_hash = ethers::types::H256::from(data_hash);
    
    // Sign the hash using the wallet
    let signature = wallet.sign_hash(message_hash)?;
    info!("Signature components: r={}, s={}, v={}", 
         signature.r, signature.s, signature.v);
    
    // Convert signature to the exact format expected by the contract
    let mut r_bytes = [0u8; 32];
    let mut s_bytes = [0u8; 32];
    signature.r.to_big_endian(&mut r_bytes);
    signature.s.to_big_endian(&mut s_bytes);
    
    // Note that 'v' must be a uint8
    let v = signature.v as u8;
    
    // Build the proof in the exact layout expected by the contract
    let mut proof = Vec::with_capacity(65);
    proof.extend_from_slice(&r_bytes);
    proof.extend_from_slice(&s_bytes);
    proof.push(v);
    
    assert_eq!(proof.len(), 65, "Proof must be 65 bytes");
    
    // Debug the proof
    info!("Proof components: r=0x{}, s=0x{}, v={}", 
         hex::encode(&r_bytes), hex::encode(&s_bytes), v);
    info!("Full proof (hex): 0x{}", hex::encode(&proof));
    
    // Convert random numbers to the expected format
    let random_number_vector: Vec<U256> = random_numbers
        .iter()
        .map(|&n| U256::from(n))
        .collect();
    
    // Build the transaction
    info!("Building fulfillRequest transaction for request #{}", request.request_id);
    let call = contract.method::<_, ()>(
        "fulfillRequest", 
        (
            request.request_id, 
            random_number_vector.clone(), 
            ethers::core::types::Bytes::from(proof.clone())
        )
    )?;
    
    if let Some(data) = call.tx.data() {
        info!("Transaction calldata: 0x{}", hex::encode(data));
    } else {
        info!("Transaction calldata: None");
    }
    
    // Use nonce supplied by the caller
    let starting_nonce = nonce;
    info!("Starting with provided nonce {}", starting_nonce);
    
    // Get the gas price - use cached value if available, otherwise fetch from network
    let network_gas_price = match cached_gas_price {
        Some(price) => {
            info!("Using cached gas price: {} wei", price);
            price
        },
        None => {
            // Fallback to fetching gas price from the network if no cache provided
            let price = provider.get_gas_price().await?;
            info!("Fetched network gas price: {} wei", price);
            price
        }
    };
    
    // Gas limit for all transactions
    let gas_limit = 500_000;

    // Attempt to send transaction up to MAX_ATTEMPTS times
    const MAX_ATTEMPTS: usize = 5;

    let mut attempt = 0;
    let current_nonce = starting_nonce;
    let gas_price = network_gas_price;

    while attempt < MAX_ATTEMPTS {
        attempt += 1;
        info!("Attempt {}/{}: Fulfilling request #{} with nonce {}",
             attempt, MAX_ATTEMPTS, request.request_id, current_nonce.as_u64());

        if let Some(batcher) = batcher {
            // Batcher path: sign transaction manually and submit via JSON-RPC batch.
            // This avoids individual HTTP requests per tx, preventing rate limiting.
            let mut tx = call.tx.clone();
            tx.set_gas(U256::from(gas_limit));
            tx.set_gas_price(gas_price);
            tx.set_nonce(current_nonce);
            tx.set_chain_id(wallet.chain_id());

            let signature = match wallet.sign_transaction(&tx).await {
                Ok(sig) => sig,
                Err(e) => {
                    error!("Failed to sign tx for request #{}: {}", request.request_id, e);
                    if attempt >= MAX_ATTEMPTS {
                        return Err(anyhow!("Failed to sign transaction: {}", e));
                    }
                    let backoff = 500 * 2u64.pow(attempt as u32 - 1);
                    tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                    continue;
                }
            };

            let raw_bytes = tx.rlp_signed(&signature);
            let raw_hex = format!("0x{}", hex::encode(&raw_bytes));

            match batcher.submit(raw_hex).await {
                Ok(result) => {
                    if let Some(hash_str) = result.get("result").and_then(|v| v.as_str()) {
                        if let Ok(tx_hash) = hash_str.parse::<H256>() {
                            info!("Sent tx via batcher for request #{}: {}",
                                 request.request_id, tx_hash);

                            if let Some(nm) = nonce_manager {
                                nm.mark_transaction_submitted(
                                    wallet.address(), "staging", current_nonce, tx_hash
                                ).await;
                            }
                            if let Some(m) = metrics {
                                m.record_tx_submitted(request.request_id);
                                m.increment_request();
                            }
                            return Ok(());
                        }
                    }
                    let err_msg = format!("Unexpected batcher response: {:?}", result);
                    error!("{}", err_msg);
                    if attempt >= MAX_ATTEMPTS {
                        return Err(anyhow!(err_msg));
                    }
                    let backoff = 500 * 2u64.pow(attempt as u32 - 1);
                    tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                    continue;
                }
                Err(e) => {
                    let classified = classify_error(&e);
                    error!("Batcher error for request #{}: {}", request.request_id, classified);

                    // Nonce errors: return immediately so the outer loop can get a fresh nonce.
                    // Retrying with the same stale nonce is always futile.
                    if matches!(classified, FulfillmentError::NonceError(_) | FulfillmentError::UnderpricedError(_)) {
                        return Err(classified.into());
                    }

                    if classified.is_rate_limit() {
                        let backoff = 1000 * 2u64.pow(attempt as u32 - 1);
                        info!("Rate limited, backing off {}ms", backoff);
                        tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                        continue;
                    }

                    if attempt >= MAX_ATTEMPTS {
                        return Err(FulfillmentError::TimeoutError(
                            format!("Failed after {} attempts: {}", MAX_ATTEMPTS, e)
                        ).into());
                    }
                    let backoff = 500 * 2u64.pow(attempt as u32 - 1);
                    tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                    continue;
                }
            }
        } else {
            // Direct send path (no batching)
            match call.clone()
                .gas(gas_limit)
                .gas_price(gas_price)
                .nonce(current_nonce)
                .send()
                .await
            {
                Ok(tx) => {
                    let tx_hash = tx.tx_hash();
                    info!("Sent tx for request #{} with gas {} wei: {}",
                         request.request_id, gas_price, tx_hash);

                    if let Some(nm) = nonce_manager {
                        nm.mark_transaction_submitted(
                            wallet.address(), "staging", current_nonce, tx_hash
                        ).await;
                    }
                    if let Some(m) = metrics {
                        m.record_tx_submitted(request.request_id);
                        m.increment_request();
                    }

                    match tx.await {
                        Ok(receipt) => {
                            if let Some(receipt) = receipt {
                                info!("Transaction confirmed for request #{}: {}",
                                     request.request_id, receipt.transaction_hash);
                                return Ok(());
                            } else {
                                error!("Transaction receipt is None for request #{}",
                                     request.request_id);
                                let backoff = 500 * 2u64.pow(attempt as u32 - 1);
                                tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                                continue;
                            }
                        },
                        Err(e) => {
                            let err_str = e.to_string();
                            let classified = classify_error(&err_str);
                            error!("Transaction failed for request #{}: {}",
                                 request.request_id, classified);

                            if classified.is_rate_limit() {
                                let backoff = 1000 * 2u64.pow(attempt as u32 - 1);
                                info!("Rate limited, backing off {}ms before retry", backoff);
                                tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                                continue;
                            }

                            if attempt >= MAX_ATTEMPTS {
                                return Err(FulfillmentError::TimeoutError(
                                    format!("Failed after {} attempts: {}", MAX_ATTEMPTS, err_str)
                                ).into());
                            }
                            let backoff = 500 * 2u64.pow(attempt as u32 - 1);
                            tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                            continue;
                        }
                    }
                },
                Err(e) => {
                    let err_str = e.to_string();
                    let classified = classify_error(&err_str);
                    error!("Failed to send tx for request #{}: {}",
                         request.request_id, classified);

                    if classified.is_rate_limit() {
                        let backoff = 1000 * 2u64.pow(attempt as u32 - 1);
                        info!("Rate limited, backing off {}ms before retry", backoff);
                        tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                        continue;
                    }

                    if attempt >= MAX_ATTEMPTS {
                        return Err(FulfillmentError::TimeoutError(
                            format!("Failed to send after {} attempts: {}", MAX_ATTEMPTS, err_str)
                        ).into());
                    }
                    let backoff = 500 * 2u64.pow(attempt as u32 - 1);
                    tokio::time::sleep(tokio::time::Duration::from_millis(backoff)).await;
                    continue;
                }
            }
        }
    }

    Err(FulfillmentError::TimeoutError("Failed to fulfill request after max attempts".to_string()).into())
}

/// Check for a transaction receipt with a timeout
/// Returns Ok(Some(receipt)) if found, Ok(None) if not found within timeout, Err if error
async fn check_for_receipt<M: Middleware>(provider: &M, tx_hash: H256) -> Result<Option<TransactionReceipt>> {
    // A single check with a timeout to see if the transaction confirms quickly
    info!("Checking for receipt of tx {}", tx_hash);
    
    // Use timeout to avoid waiting too long
    match timeout(Duration::from_secs(3), provider.get_transaction_receipt(tx_hash)).await {
        Ok(result) => {
            match result {
                Ok(Some(receipt)) => {
                    info!("✅ Found receipt for tx {} in block {}", 
                         tx_hash, receipt.block_number.unwrap_or_default());
                    Ok(Some(receipt))
                },
                Ok(None) => {
                    info!("⏳ No receipt found for tx {} within timeout", tx_hash);
                    Ok(None)
                },
                Err(e) => {
                    error!("💥 Error getting receipt for tx {}: {}", tx_hash, e);
                    Err(anyhow!("Error getting transaction receipt: {}", e))
                }
            }
        },
        Err(_) => {
            // Timeout occurred
            info!("⏰ Timeout waiting for receipt of tx {}", tx_hash);
            Ok(None)
        }
    }
}
