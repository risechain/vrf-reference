use ethers::prelude::*;
use dotenvy::dotenv;
use std::{env, sync::Arc};
use anyhow::Result;
use tracing::{info, error};
use sha2::{Sha256, Digest};
use ethers::utils::{keccak256, hex};
use ethers::signers::Signer;
use clap::Parser;
use rand_chacha::ChaCha20Rng;
use rand::SeedableRng;
use rand::RngCore;

/// Domain separation tag for VRF seed derivation.
///
/// This must match the tag used by `vrf::fulfillment` so that a request recovered here yields
/// the same random numbers the live backend would have produced.
const VRF_SEED_DOMAIN: &[u8] = b"RISE-VRF-SEED-v1";

// CLI arguments
#[derive(Parser, Debug)]
#[clap(author, version, about = "Index and fulfill missed VRF requests")]
struct Args {
    /// Starting block number
    #[clap(short, long)]
    start_block: Option<u64>,

    /// Ending block number (defaults to latest)
    #[clap(short, long)]
    end_block: Option<u64>,

    /// Dry run (don't submit transactions)
    #[clap(short, long)]
    dry_run: bool,
    
    /// Specific request ID to check (skips blockchain scanning)
    #[clap(long)]
    request_id: Option<u64>,
}

// Event definitions
#[derive(Debug, Clone, EthEvent)]
#[ethevent(
    name = "RequestRaised",
    abi = "RequestRaised(uint256,address,uint32,uint256)"
)]
struct RequestRaisedFilter {
    #[ethevent(indexed)]
    pub request_id: U256,
    #[ethevent(indexed)]
    pub requester: Address,
    pub num_numbers: u32,
    pub client_seed: U256,
}

#[derive(Debug, Clone, EthEvent)]
#[ethevent(
    name = "RequestFulfilled",
    abi = "RequestFulfilled(uint256,uint256[])"
)]
struct RequestFulfilledFilter {
    #[ethevent(indexed)]
    pub request_id: U256,
    pub random_numbers: Vec<U256>,
}

#[tokio::main]
async fn main() -> Result<()> {
    // Setup logging
    tracing_subscriber::fmt::init();
    info!("Starting VRF request indexer");
    
    // Load environment variables
    dotenv().ok();
    
    // Parse command line arguments
    let args = Args::parse();
    
    // Load environment variables - ensure we use HTTP URL for indexing
    let rpc_url = "https://indexing.testnet.riselabs.xyz/".to_string();
    info!("Using indexing RPC: {}", rpc_url);
    let private_key = env::var("PRIVATE_KEY").expect("PRIVATE_KEY must be set");
    let vrf_address_str = env::var("VRF_ADDRESS").expect("VRF_ADDRESS must be set");
    let vrf_address: Address = vrf_address_str.parse().expect("Invalid VRF_ADDRESS format");
    
    // For transaction submission, we need a regular RPC endpoint
    let tx_rpc_url = env::var("RPC_URL").expect("RPC_URL must be set");
    
    // Setup provider for indexing
    info!("Connecting to indexing RPC: {}", rpc_url);
    let provider = Provider::<Http>::try_from(rpc_url)?;
    
    // Setup provider for transaction submission
    info!("Connecting to transaction RPC: {}", tx_rpc_url);
    let tx_provider = Provider::<Http>::try_from(tx_rpc_url)?;
    
    // Get chain ID
    let chain_id = tx_provider.get_chainid().await?;
    info!("Connected to chain ID: {}", chain_id);
    
    // Setup wallet
    let wallet: LocalWallet = private_key.parse::<LocalWallet>()?.with_chain_id(chain_id.as_u64());
    let wallet_address = wallet.address();
    info!("Using wallet address: {}", wallet_address);
    
    // Setup client for transactions
    let client = Arc::new(SignerMiddleware::new(tx_provider, wallet));
    
    // Create contract instance
    let contract = Contract::new(vrf_address, get_vrf_abi(), client.clone());
    info!("VRF Coordinator contract initialized at: {}", vrf_address);
    
    // Determine start and end blocks
    let latest_block = provider.get_block_number().await?;
    let end_block = args.end_block.map(U64::from).unwrap_or(latest_block);
    
    // Default to 1000 blocks back if not specified
    let start_block = args.start_block.map(U64::from).unwrap_or_else(|| {
        if latest_block > U64::from(1000) {
            latest_block - U64::from(1000)
        } else {
            U64::zero()
        }
    });
    
    info!("Indexing blocks from {} to {}", start_block, end_block);
    
    // Process in chunks of 100,000 blocks to avoid RPC limitations
    const CHUNK_SIZE: u64 = 100_000;
    let mut request_logs = Vec::new();
    let mut fulfillment_logs = Vec::new();
    
    let mut current_start = start_block;
    while current_start <= end_block {
        // Calculate the end of this chunk
        let current_end = if current_start.as_u64() + CHUNK_SIZE > end_block.as_u64() {
            end_block
        } else {
            U64::from(current_start.as_u64() + CHUNK_SIZE - 1)
        };
        
        info!("Processing block chunk {} to {}", current_start, current_end);
        
        // Create filters for this chunk
        let request_filter = Filter::new()
            .address(vrf_address)
            .event("RequestRaised(uint256,address,uint32,uint256)")
            .from_block(current_start)
            .to_block(current_end);
        
        let fulfillment_filter = Filter::new()
            .address(vrf_address)
            .event("RequestFulfilled(uint256,uint256[])")
            .from_block(current_start)
            .to_block(current_end);
        
        // Get events for this chunk
        info!("Fetching RequestRaised events for blocks {} to {}", current_start, current_end);
        let chunk_request_logs = provider.get_logs(&request_filter).await?;
        info!("Found {} RequestRaised events in this chunk", chunk_request_logs.len());
        request_logs.extend(chunk_request_logs);
        
        info!("Fetching RequestFulfilled events for blocks {} to {}", current_start, current_end);
        let chunk_fulfillment_logs = provider.get_logs(&fulfillment_filter).await?;
        info!("Found {} RequestFulfilled events in this chunk", chunk_fulfillment_logs.len());
        fulfillment_logs.extend(chunk_fulfillment_logs);
        
        // Move to the next chunk
        current_start = U64::from(current_end.as_u64() + 1);
    }
    
    info!("Total RequestRaised events found: {}", request_logs.len());
    info!("Total RequestFulfilled events found: {}", fulfillment_logs.len());
    
    // Parse the logs
    let mut requests = Vec::new();
    for log in request_logs {
        match parse_request_event(&log) {
            Ok(request) => {
                requests.push((request, log.block_number.unwrap_or_default()));
            },
            Err(e) => {
                error!("Failed to parse request event: {}", e);
            }
        }
    }
    
    let mut fulfillments = Vec::new();
    for log in fulfillment_logs {
        if let Some(request_id) = log.topics.get(1) {
            let request_id = U256::from_big_endian(&request_id.as_fixed_bytes()[..]);
            fulfillments.push(request_id);
        }
    }
    
    // Handle specific request ID if provided
    let mut unfulfilled_requests = Vec::new();
    if let Some(specific_request_id) = args.request_id {
        info!("Checking specific request ID: {}", specific_request_id);
        let request_id = U256::from(specific_request_id);
        
        // Check if this specific request is valid
        match is_request_valid(&contract, request_id).await {
            Ok(true) => {
                info!("Request #{} appears to be valid and unfulfilled", specific_request_id);
                // We need to create a dummy request since we don't have the original event data
                let dummy_request = RequestRaisedFilter {
                    request_id,
                    requester: Address::zero(), // We don't know the original requester
                    num_numbers: 1,             // Default to 1 random number
                    client_seed: U256::zero(),  // Use a zero seed (will be combined with request ID)
                };
                unfulfilled_requests.push(dummy_request);
            },
            Ok(false) => {
                info!("Request #{} is not valid (already fulfilled or cancelled)", specific_request_id);
            },
            Err(e) => {
                error!("Failed to check if request #{} is valid: {}", specific_request_id, e);
            }
        }
    } else {
        // Find unfulfilled requests from blockchain events
        for (request, block_number) in requests {
            if !fulfillments.contains(&request.request_id) {
                info!("Found unfulfilled request #{} from block {}", request.request_id, block_number);
                unfulfilled_requests.push(request);
            }
        }
    }
    
    let unfulfilled_count = unfulfilled_requests.len();
    info!("Found {} unfulfilled requests", unfulfilled_count);
    
    // Process unfulfilled requests
    if args.dry_run {
        info!("Dry run mode - not submitting transactions");
    }
    
    let mut success_count = 0;
    let mut failure_count = 0;
    let mut already_fulfilled_count = 0;
    
    for request in &unfulfilled_requests {
        info!(
            "Processing request #{}: requester={}, num_numbers={}", 
            request.request_id, 
            request.requester, 
            request.num_numbers
        );
        
        if !args.dry_run {
            // Quick check if this request has already been fulfilled
            // This avoids unnecessary contract calls for requests that are likely fulfilled
            if fulfillments.contains(&request.request_id) {
                info!("Request #{} already has a fulfillment event - skipping", request.request_id);
                already_fulfilled_count += 1;
                continue;
            }
            
            // First check if the request is still valid
            match is_request_valid(&contract, request.request_id).await {
                Ok(true) => {
                    info!("Request #{} is valid, attempting to fulfill", request.request_id);
                    match process_vrf_request(&contract, request.clone()).await {
                        Ok(_) => {
                            success_count += 1;
                            info!("Successfully fulfilled request #{}", request.request_id);
                        },
                        Err(e) => {
                            let err_str = e.to_string();
                            failure_count += 1;
                            error!("Failed to fulfill request #{}: {}", request.request_id, err_str);
                            
                            // Check if this is likely already fulfilled
                            if err_str.contains("reverted") || err_str.contains("Invalid data") {
                                info!("Request #{} likely already fulfilled - marking as such", request.request_id);
                                // Adjust counts
                                failure_count -= 1;
                                already_fulfilled_count += 1;
                            }
                        }
                    }
                },
                Ok(false) => {
                    info!("Request #{} is no longer valid (already fulfilled or cancelled)", request.request_id);
                    already_fulfilled_count += 1;
                },
                Err(e) => {
                    error!("Failed to check if request #{} is valid: {}", request.request_id, e);
                    failure_count += 1;
                }
            }
        } else {
            // In dry run mode, just show what would be generated
            let random_numbers = generate_random_numbers(
                client.signer(),
                request.request_id,
                request.client_seed,
                request.num_numbers
            )?;
            
            info!(
                "[DRY RUN] Would submit random numbers for request #{}: {}", 
                request.request_id, 
                random_numbers.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
            );
        }
    }
    
    info!(
        "Indexing complete: {} requests processed, {} successful, {} already fulfilled, {} failed",
        unfulfilled_count,
        success_count,
        already_fulfilled_count,
        failure_count
    );
    
    Ok(())
}

fn parse_request_event(log: &Log) -> Result<RequestRaisedFilter> {
    // Parse indexed parameters from topics
    let request_id = U256::from_big_endian(&log.topics[1].as_fixed_bytes()[..]);
    let requester = Address::from_slice(&log.topics[2].as_fixed_bytes()[12..]);
    
    // Parse the non-indexed parameters from the data field
    let data = log.data.to_vec();
    
    // The data field contains numNumbers (uint32) and clientSeed (uint256)
    // The first 32 bytes (0-31) are for padding numNumbers to 32 bytes
    // numNumbers is actually stored in the last 4 bytes of this first 32-byte chunk
    // Looking at bytes 28-31 for the uint32 value
    let num_numbers = if data.len() >= 32 {
        // Extract the uint32 from the last 4 bytes of the first 32-byte chunk
        u32::from_be_bytes([data[28], data[29], data[30], data[31]])
    } else {
        // Default to 1 if we can't parse correctly
        info!("Data too short to parse numNumbers, defaulting to 1");
        1
    };
    
    // Parse client seed from the second 32 bytes
    let client_seed = if data.len() >= 64 {
        let mut seed_bytes = [0u8; 32];
        seed_bytes.copy_from_slice(&data[32..64]);
        U256::from_big_endian(&seed_bytes)
    } else {
        // Default to some value if we can't parse correctly
        info!("Data too short to parse clientSeed, using default");
        U256::zero()
    };
    
    info!("Parsed event data: request_id={}, requester={}, num_numbers={}, client_seed={}", 
          request_id, requester, num_numbers, client_seed);
    
    Ok(RequestRaisedFilter {
        request_id,
        requester,
        num_numbers,
        client_seed,
    })
}

async fn is_request_valid(
    contract: &Contract<SignerMiddleware<Provider<Http>, LocalWallet>>,
    request_id: U256
) -> Result<bool> {
    // First, check if the request is valid using isRequestValid function
    let result: bool = match contract
        .method::<_, bool>("isRequestValid", request_id)?
        .call()
        .await {
            Ok(valid) => {
                info!("isRequestValid returned: {}", valid);
                valid
            },
            Err(e) => {
                // If the method doesn't exist or fails, we'll try an alternative approach
                info!("isRequestValid check failed: {}", e);
                
                // Try to check if the request has been fulfilled by looking for RequestFulfilled events
                let filter = Filter::new()
                    .address(contract.address())
                    .event("RequestFulfilled(uint256,uint256[])");
                
                // For indexed parameters, we need to manually create the topic
                // The first topic is the event signature, and the second is the indexed request_id
                let mut padded_bytes = [0u8; 32];
                request_id.to_big_endian(&mut padded_bytes);
                let topic = ethers::types::H256::from(padded_bytes);
                let filter = filter.topic1(topic);
                
                match contract.client().get_logs(&filter).await {
                    Ok(logs) => {
                        if !logs.is_empty() {
                            info!("Found RequestFulfilled event for request #{} - already fulfilled", request_id);
                            return Ok(false);
                        }
                        info!("No RequestFulfilled event found for request #{} - assuming valid", request_id);
                        true
                    },
                    Err(e) => {
                        info!("Failed to check RequestFulfilled events: {} - assuming valid", e);
                        true
                    }
                }
            }
        };
    
    Ok(result)
}

async fn process_vrf_request(
    contract: &Contract<SignerMiddleware<Provider<Http>, LocalWallet>>,
    request: RequestRaisedFilter,
) -> Result<()> {
    // Ensure we're generating at least one random number, even if numNumbers is parsed as 0
    let num_to_generate = if request.num_numbers > 0 { 
        request.num_numbers 
    } else { 
        info!("Request specified 0 numbers, defaulting to 1");
        1 
    };
    
    info!("Generating {} random numbers for request #{} with client seed: {}", 
          num_to_generate, request.request_id, request.client_seed);
    
    // Get the provider for client operations. The signer is needed before random number
    // generation because the PRNG seed is bound to the backend's private key.
    let provider = contract.client();
    let wallet = provider.signer();

    // Generate random numbers using the request details
    let random_numbers = generate_random_numbers(
        wallet,
        request.request_id,
        request.client_seed,
        request.num_numbers
    )?;

    info!("Submitting random numbers for request #{}: {}",
         request.request_id,
         random_numbers.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "));

    info!("Generating proof using backend private key");
    
    // Create the message hash (this is what Solidity will verify with ecrecover)
    // This matches exactly what the contract does: keccak256(abi.encode(requestId, clientSeed, randomNumbers))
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
    
    // Use sign_message with the hash, which is what the contract expects for ecrecover
    let message_hash = ethers::types::H256::from(data_hash);
    
    // Sign the hash directly using the wallet
    let signature = wallet.sign_hash(message_hash)?;
    info!("Signature components: r={}, s={}, v={}", 
          signature.r, signature.s, signature.v);
    
    // Convert to the exact format expected by the contract: abi.encodePacked(r, s, v)
    // This matches what we see in the Solidity test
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
    let random_u256: Vec<U256> = random_numbers.iter().map(|n| U256::from(*n)).collect();
    
    // Submit the transaction
    info!("Submitting fulfillRequest transaction");
    
    let mut tx_count = 0;
    let max_retries = 3;
    let mut current_nonce = provider.get_transaction_count(wallet.address(), None).await?;
    
    while tx_count < max_retries {
        // Build the transaction before sending to inspect calldata
        info!("Building fulfillRequest transaction for request #{}", request.request_id);
        let call = contract.method::<_, ()>(
            "fulfillRequest", 
            (
                request.request_id, 
                random_u256.clone(), 
                ethers::core::types::Bytes::from(proof.clone())
            )
        )?;
        
        // Debug the calldata
        if let Some(data) = call.tx.data() {
            info!("Transaction calldata: 0x{}", hex::encode(data));
        } else {
            info!("Transaction calldata: None");
        }
        
        // Prepare the transaction with the current nonce
        let tx = call
            .from(wallet.address())
            .nonce(current_nonce);
        
        // Estimate gas to ensure the transaction will succeed
        match tx.estimate_gas().await {
            Ok(gas_estimate) => {
                info!("Gas estimate for transaction: {}", gas_estimate);
                
                // Send the transaction with a gas limit
                let gas_limit = gas_estimate * 120 / 100; // Add 20% buffer
                match tx.gas(gas_limit).send().await {
                    Ok(tx_result) => {
                        info!("Transaction submitted: {}", tx_result.tx_hash());
                        
                        // Wait for the transaction to be mined
                        match tx_result.await {
                            Ok(receipt) => {
                                if let Some(receipt) = receipt {
                                    info!("Transaction confirmed in block {}", receipt.block_number.unwrap_or_default());
                                    if receipt.status.unwrap_or_default() == U64::from(1) {
                                        info!("Transaction successful");
                                        return Ok(());
                                    } else {
                                        error!("Transaction reverted");
                                        return Err(anyhow::anyhow!("Transaction reverted"));
                                    }
                                } else {
                                    error!("No receipt received");
                                    return Err(anyhow::anyhow!("No receipt received"));
                                }
                            },
                            Err(e) => {
                                error!("Error waiting for transaction: {}", e);
                                
                                // Check if we need to retry with a new nonce
                                let err_string = e.to_string();
                                if handle_transaction_error(&err_string, &mut current_nonce) {
                                    tx_count += 1;
                                    continue;
                                } else {
                                    return Err(anyhow::anyhow!("Transaction failed: {}", e));
                                }
                            }
                        }
                    },
                    Err(e) => {
                        let err_string = e.to_string();
                        error!("Error sending transaction: {}", err_string);
                        
                        // More detailed error reporting for contract reverts
                        if err_string.contains("reverted") {
                            if let Some(data) = err_string.find("data: ").map(|idx| &err_string[idx+6..]) {
                                error!("Contract revert data: {}", data);
                                
                                // Try to decode common revert reasons if possible
                                if data == "0x" {
                                    error!("Empty revert data - contract may be paused or request already fulfilled");
                                } else if data.starts_with("0x08c379a0") { // Error string signature
                                    error!("Contract reverted with error string (unable to decode)");
                                }
                            }
                        }
                        
                        // Check if we need to retry with a new nonce
                        if handle_transaction_error(&err_string, &mut current_nonce) {
                            tx_count += 1;
                            continue;
                        } else {
                            return Err(anyhow::anyhow!("Failed to send transaction: {}", e));
                        }
                    }
                }
            },
            Err(e) => {
                // More detailed error reporting
                let err_str = e.to_string();
                error!("Failed to estimate gas: {}", err_str);
                
                // Check if this is a revert with data
                if err_str.contains("reverted") {
                    if let Some(data) = err_str.find("data: ").map(|idx| &err_str[idx+6..]) {
                        error!("Contract revert data: {}", data);
                    }
                }
                
                return Err(anyhow::anyhow!("Failed to estimate gas: {}", e));
            }
        }
    }
    
    Err(anyhow::anyhow!("Failed to process request after {} attempts", max_retries))
}

// Helper function to generate random numbers
//
// The seed is bound to the backend's private key so that the outcome cannot be predicted from
// the publicly visible request id and client seed. See `vrf::fulfillment` for the same
// derivation, which this function must stay byte-for-byte compatible with.
fn generate_random_numbers(
    wallet: &LocalWallet,
    request_id: U256,
    client_seed: U256,
    num_numbers: u32,
) -> Result<Vec<u64>> {
    info!("Generating random numbers for request_id={}, client_seed={}", request_id, client_seed);

    // Create a deterministic seed based on the request ID and client seed
    // First convert both U256 values to byte arrays
    let mut request_id_bytes = [0u8; 32];
    request_id.to_big_endian(&mut request_id_bytes);

    let mut client_seed_bytes = [0u8; 32];
    client_seed.to_big_endian(&mut client_seed_bytes);

    // Sign a domain-separated digest of the request to obtain secret entropy. Both the request
    // id and the client seed are public, so they cannot be the only inputs to the seed.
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

    // Combine them and hash to create a deterministic seed
    let mut hasher = Sha256::new();
    hasher.update(VRF_SEED_DOMAIN);
    hasher.update(seed_entropy);
    hasher.update(request_id_bytes);
    hasher.update(client_seed_bytes);
    let seed = hasher.finalize();

    // Use the derived seed to generate deterministic random numbers
    let mut seed_array = [0u8; 32];
    seed_array.copy_from_slice(&seed);
    let mut deterministic_rng = ChaCha20Rng::from_seed(seed_array);

    let mut random_numbers = Vec::with_capacity(num_numbers as usize);
    for _ in 0..num_numbers {
        let mut number_bytes = [0u8; 8];
        deterministic_rng.fill_bytes(&mut number_bytes);
        let random_number = u64::from_be_bytes(number_bytes);
        random_numbers.push(random_number);
    }

    // Ensure we have at least one random number
    if random_numbers.is_empty() {
        let mut bytes = [0u8; 8];
        deterministic_rng.fill_bytes(&mut bytes);
        random_numbers.push(u64::from_be_bytes(bytes));
        info!("Added fallback random number to ensure non-empty array");
    }

    Ok(random_numbers)
}

// Helper function to handle common transaction errors and update nonce if needed
fn handle_transaction_error(err_string: &str, current_nonce: &mut U256) -> bool {
    // Check if error is due to nonce being too low and extract the next nonce
    if err_string.contains("nonce too low") {
        if let Some(next_nonce_str) = err_string
            .split("next nonce ")
            .nth(1)
            .and_then(|s| s.split(',').next())
        {
            if let Ok(next_nonce) = next_nonce_str.parse::<u64>() {
                info!("Nonce too low error: {} -> updating to next nonce: {}", 
                      current_nonce, next_nonce);
                *current_nonce = U256::from(next_nonce);
                return true;  // Continue with new nonce
            }
        }
        
        // If we couldn't parse the next nonce, just increment it
        info!("Nonce too low error, incrementing nonce from {} to {}", 
              current_nonce, *current_nonce + U256::from(1));
        *current_nonce = *current_nonce + U256::from(1);
        return true;  // Continue with incremented nonce
    } else if err_string.contains("insufficient funds") {
        error!("Insufficient funds for transaction: {}", err_string);
        return false; // Terminal error, don't retry
    }
    
    // For any other error, don't retry
    error!("Failed to process request: {}", err_string);
    false
}

// Temporary ABI function until we have proper bindings
fn get_vrf_abi() -> ethers::abi::Abi {
    serde_json::from_str(r#"[
        {
            "inputs": [
                {
                    "internalType": "uint256",
                    "name": "requestId",
                    "type": "uint256"
                },
                {
                    "internalType": "uint256[]",
                    "name": "randomNumbers",
                    "type": "uint256[]"
                },
                {
                    "internalType": "bytes",
                    "name": "proof",
                    "type": "bytes"
                }
            ],
            "name": "fulfillRequest",
            "outputs": [],
            "stateMutability": "nonpayable",
            "type": "function"
        },
        {
            "inputs": [
                {
                    "internalType": "uint256",
                    "name": "requestId",
                    "type": "uint256"
                }
            ],
            "name": "isRequestValid",
            "outputs": [
                {
                    "internalType": "bool",
                    "name": "",
                    "type": "bool"
                }
            ],
            "stateMutability": "view",
            "type": "function"
        },
        {
            "anonymous": false,
            "inputs": [
                {
                    "indexed": true,
                    "internalType": "uint256",
                    "name": "requestId",
                    "type": "uint256"
                },
                {
                    "indexed": true,
                    "internalType": "address",
                    "name": "requester",
                    "type": "address"
                },
                {
                    "indexed": false,
                    "internalType": "uint32",
                    "name": "numNumbers",
                    "type": "uint32"
                },
                {
                    "indexed": false,
                    "internalType": "uint256",
                    "name": "clientSeed",
                    "type": "uint256"
                }
            ],
            "name": "RequestRaised",
            "type": "event"
        },
        {
            "anonymous": false,
            "inputs": [
                {
                    "indexed": true,
                    "internalType": "uint256",
                    "name": "requestId",
                    "type": "uint256"
                },
                {
                    "indexed": false,
                    "internalType": "uint256[]",
                    "name": "randomNumbers",
                    "type": "uint256[]"
                }
            ],
            "name": "RequestFulfilled",
            "type": "event"
        }
    ]"#).expect("Invalid ABI")
}
