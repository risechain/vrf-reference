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

/// Custom error types for VRF fulfillment operations
#[derive(Debug)]
pub enum FulfillmentError {
    NonceError(String),
    UnderpricedError(String),
    AlreadyKnownError(String),
    TransactionRevertedError(String),
    NetworkError(String),
    TimeoutError(String),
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
            FulfillmentError::OtherError(s) => write!(f, "Other error: {}", s),
        }
    }
}

// Implement StdError for FulfillmentError
impl StdError for FulfillmentError {}

/// Helper function to classify errors
pub fn classify_error(err: &str) -> FulfillmentError {
    if err.contains("nonce") {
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
    
    // Generate random numbers using deterministic PRNG
    // Hash the request_id and client_seed to create a secure seed
    let mut hasher = Sha256::new();
    
    // Convert U256 to bytes for hashing (using a 32-byte array)
    let mut request_id_bytes = [0u8; 32];
    let mut client_seed_bytes = [0u8; 32];
    request.request_id.to_big_endian(&mut request_id_bytes);
    request.client_seed.to_big_endian(&mut client_seed_bytes);
    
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
    
    // Get the provider for client operations
    let provider = contract.client();
    let wallet = provider.signer();
    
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
    const MAX_ATTEMPTS: usize = 10;
    
    let mut attempt = 0;
    let current_nonce = starting_nonce;
    let mut gas_price = network_gas_price;
    
    while attempt < MAX_ATTEMPTS {
        attempt += 1;
        info!("Attempt {}/{}: Fulfilling request #{} with nonce {}", 
             attempt, MAX_ATTEMPTS, request.request_id, current_nonce.as_u64());
        
        // Send transaction with current parameters
        match call.clone()
            .gas(gas_limit)
            .gas_price(gas_price)
            .nonce(current_nonce)
            .send()
            .await
        {
            Ok(tx) => {
                let tx_hash = tx.tx_hash();
                info!("📤 Attempt {}/{}: Sent tx for request #{} with gas {} wei: {}", 
                     attempt, MAX_ATTEMPTS, request.request_id, gas_price, tx_hash);
                
                // Log transaction details
                info!("📋 TX: {} | From: {} | To: {} | Nonce: {} | Gas: {} wei", 
                      tx_hash,
                      wallet.address(),
                      contract.address(),
                      current_nonce,
                      gas_price);
                
                // Mark transaction as submitted in nonce manager if available
                if let Some(nm) = nonce_manager {
                    nm.mark_transaction_submitted(
                        wallet.address(),
                        "staging", 
                        current_nonce, 
                        tx_hash
                    ).await;
                }
                
                // Record transaction submission in metrics if available
                if let Some(m) = metrics {
                    m.record_tx_submitted(request.request_id);
                    m.increment_request();
                }

                // Wait 3 seconds for receipt
                info!("⏱️ Waiting 3 seconds for receipt...");
                
                // Check for receipt
                match tx.await {
                    Ok(receipt) => {
                        if let Some(receipt) = receipt {
                            info!("✅ Transaction confirmed: {}", receipt.transaction_hash);
                            return Ok(());
                        } else {
                            error!("❌ Transaction receipt is None");
                            if attempt < MAX_ATTEMPTS {
                                // Increase gas by 50% for next attempt
                                gas_price = gas_price + (gas_price / 2);
                                info!("⚠️ Retrying with gas {} wei and nonce {}", gas_price, current_nonce);
                                continue;
                            } else {
                                return Err(FulfillmentError::TimeoutError("Failed to get receipt after max attempts".to_string()).into());
                            }
                        }
                    },
                    Err(e) => {
                        error!("❌ Transaction failed: {}", e);
                        if attempt < MAX_ATTEMPTS {
                            // Increase gas by 50% for next attempt
                            gas_price = gas_price + (gas_price / 2);
                            info!("⚠️ Retrying with gas {} wei and nonce {}", gas_price, current_nonce);
                            continue;
                        } else {
                            return Err(FulfillmentError::TimeoutError("Failed to get receipt after max attempts".to_string()).into());
                        }
                    }
                }
            },
            Err(e) => {
                error!("❌ Failed to send transaction: {}", e);
                if attempt < MAX_ATTEMPTS {
                    // Increase gas by 50% for next attempt
                    gas_price = gas_price + (gas_price / 2);
                    info!("⚠️ Retrying with gas {} wei and nonce {}", gas_price, current_nonce);
                    continue;
                } else {
                    return Err(FulfillmentError::TimeoutError("Failed to send transaction after max attempts".to_string()).into());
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
