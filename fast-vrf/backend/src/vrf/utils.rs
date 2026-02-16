use ethers::prelude::*;
use ethers::abi::Abi;
use serde_json::Value;
use anyhow::Result;
use std::str::FromStr; // Add this for H256::from_str
use tracing::info;  // Add this for the info! macro

/// Get provider from RPC URL
pub async fn get_provider(rpc_url: &str) -> Result<Provider<Http>> {
    match Provider::<Http>::try_from(rpc_url) {
        Ok(provider) => Ok(provider),
        Err(e) => Err(anyhow::anyhow!("Failed to create provider from RPC URL: {}", e)),
    }
}

/// Get wallet from private key with the correct chain ID
pub fn get_wallet(private_key: &str) -> Result<LocalWallet> {
    // Parse the private key into a wallet
    let wallet = match private_key.parse::<LocalWallet>() {
        Ok(wallet) => wallet,
        Err(e) => return Err(anyhow::anyhow!("Failed to create wallet from private key: {}", e)),
    };
    
    // Determine which chain ID to use based on USE_STAGING environment variable
    let use_staging_str = std::env::var("USE_STAGING").unwrap_or_else(|_| "false".to_string());
    let use_staging = use_staging_str.to_lowercase() == "true";
    
    let chain_id = if use_staging {
        // Staging chain ID
        11155008u64
    } else {
        // Testnet chain ID
        11155931u64
    };
    
    let wallet_with_chain_id = wallet.with_chain_id(chain_id);
    
    if use_staging {
        info!("Configured wallet with chain ID: 11155008 (Staging)");
    } else {
        info!("Configured wallet with chain ID: 11155931 (Testnet)");
    }
    
    Ok(wallet_with_chain_id)
}

/// Create a contract instance from address and ABI using the VRF Coordinator ABI
pub fn create_contract(
    address: Address,
    provider: &SignerMiddleware<Provider<Http>, LocalWallet>,
) -> Result<Contract<SignerMiddleware<Provider<Http>, LocalWallet>>> {
    let abi = get_vrf_abi();
    // Use Arc::new to properly wrap the provider
    let contract = Contract::new(address, abi, std::sync::Arc::new(provider.clone()));
    Ok(contract)
}

/// Create a DiceGame contract instance
pub fn create_dice_game_contract(
    address: Address,
    provider: &SignerMiddleware<Provider<Http>, LocalWallet>,
) -> Result<Contract<SignerMiddleware<Provider<Http>, LocalWallet>>> {
    let abi = get_dice_game_abi();
    // Use Arc::new to properly wrap the provider
    let contract = Contract::new(address, abi, std::sync::Arc::new(provider.clone()));
    Ok(contract)
}

/// Get the VRF Coordinator ABI
pub fn get_vrf_abi() -> Abi {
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
        }
    ]"#).expect("Invalid ABI")
}

/// Extract the transaction hash from a Shred API result
pub fn extract_tx_hash(result: &Value) -> Option<H256> {
    result.get("transactionHash")
        .and_then(|h| h.as_str())
        .and_then(|s| H256::from_str(s).ok())
}

/// Extract the block number from a Shred API result
pub fn extract_block_number(result: &Value) -> Option<U64> {
    result.get("blockNumber")
        .and_then(|b| b.as_str())
        .and_then(|s| U64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
}

/// Get the DiceGame contract ABI
pub fn get_dice_game_abi() -> Abi {
    serde_json::from_str(r#"[
        {
            "inputs": [],
            "name": "rollDice",
            "outputs": [
                {
                    "internalType": "uint256",
                    "name": "requestId",
                    "type": "uint256"
                }
            ],
            "stateMutability": "nonpayable",
            "type": "function"
        },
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
                }
            ],
            "name": "rawFulfillRandomNumbers",
            "outputs": [],
            "stateMutability": "nonpayable",
            "type": "function"
        },
        {
            "inputs": [],
            "name": "coordinator",
            "outputs": [
                {
                    "internalType": "contract IVRFCoordinator",
                    "name": "",
                    "type": "address"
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
                    "name": "player",
                    "type": "address"
                }
            ],
            "name": "DiceRollRequested",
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
                    "indexed": true,
                    "internalType": "address",
                    "name": "player",
                    "type": "address"
                },
                {
                    "indexed": false,
                    "internalType": "uint256",
                    "name": "outcome",
                    "type": "uint256"
                }
            ],
            "name": "DiceRollCompleted",
            "type": "event"
        }
    ]"#).expect("Invalid ABI")
}
