use ethers::prelude::*;
use std::{env, str::FromStr, path::Path};
use anyhow::Result;
use tracing::info;
use serde_json::Value;

/// Configuration for the VRF backend service
pub struct VrfConfig {
    pub rpc_url: String,
    pub ws_url: String,
    pub vrf_address: Address,
    pub private_key: String,
    pub health_port: u16,
    pub monitoring_url: String,
    pub dice_game_address: Address,
    pub use_alt_key: bool,
}

impl VrfConfig {
    /// Load configuration from environment variables or config files
    pub fn from_env() -> Result<Self> {
        // Load environment variables from current directory or project root
        let env_loaded = dotenvy::dotenv().ok().is_some() ||
                         dotenvy::from_filename("../../.env").is_ok();
                         
        if !env_loaded {
            info!("No .env file found, using environment variables");
        } else {
            info!("Loaded environment variables from .env");
        }

        // Determine if using staging based on USE_STAGING environment variable
        let use_staging_str = env::var("USE_STAGING").unwrap_or_else(|_| "false".to_string());
        let use_staging = use_staging_str.to_lowercase() == "true";

        // Get port for health check server (common for both modes)
        let health_port = env::var("PORT")
            .unwrap_or_else(|_| "8081".to_string())
            .parse::<u16>()
            .unwrap_or(8081);
        
        // Variables that will be set based on staging mode
        let rpc_url;
        let ws_url;
        let vrf_address;
        let dice_game_address;
        
        if use_staging {
            info!("USE_STAGING=true: Loading staging environment configuration");
            
            // Get RPC and WebSocket URLs for staging
            rpc_url = env::var("STAGING_RPC")
                .unwrap_or_else(|_| "https://staging.riselabs.xyz/".to_string());
            ws_url = env::var("STAGING_INDEXING_RPC")
                .unwrap_or_else(|_| "wss://staging.riselabs.xyz/ws".to_string());
            
            info!("Staging RPC URL: {}", rpc_url);
            info!("Staging WebSocket URL: {}", ws_url);
            
            // Get contract addresses for staging
            let vrf_address_str = env::var("STAGING_VRF_ADDRESS");
            let dice_game_address_str = env::var("STAGING_DICE_GAME_ADDRESS");
            
            // Print what we're using from staging variables
            if let Ok(ref addr) = vrf_address_str {
                info!("Found staging VRF address: {}", addr);
            }
            
            vrf_address = if vrf_address_str.is_ok() {
                // Use the address from staging env var
                Address::from_str(&vrf_address_str.unwrap())
                    .expect("Invalid staging VRF address")
            } else {
                // Fall back to config.json
                info!("Staging VRF address not found, reading from config.json");
                Self::get_address_from_config_json()
            };

            dice_game_address = if dice_game_address_str.is_ok() {
                Address::from_str(&dice_game_address_str.unwrap())
                    .expect("Invalid staging DiceGame address")
            } else {
                // Fall back to config.json
                info!("Staging DiceGame address not found, reading from config.json");
                Self::get_dice_game_address_from_config_json()
            };
        } else {
            info!("USE_STAGING=false: Loading testnet environment configuration");
            
            // For non-staging, require explicit environment variables with no fallbacks
            rpc_url = env::var("RPC_URL")
                .expect("RPC_URL must be set in .env for testnet configuration");
            ws_url = env::var("INDEXING_RPC")
                .expect("INDEXING_RPC must be set in .env for testnet configuration");
            
            info!("Testnet RPC URL: {}", rpc_url);
            info!("Testnet WebSocket URL: {}", ws_url);
            
            // Get contract addresses for testnet (no fallbacks)
            let vrf_address_str = env::var("VRF_ADDRESS")
                .expect("VRF_ADDRESS must be set in .env for testnet configuration");
            let dice_game_address_str = env::var("DICE_GAME_ADDRESS")
                .expect("DICE_GAME_ADDRESS must be set in .env for testnet configuration");
            
            info!("Using testnet VRF address: {}", vrf_address_str);
            info!("Using testnet DiceGame address: {}", dice_game_address_str);
            
            vrf_address = Address::from_str(&vrf_address_str)
                .expect("Invalid testnet VRF address");
            dice_game_address = Address::from_str(&dice_game_address_str)
                .expect("Invalid testnet DiceGame address");
        }

        // Check if we're running the stress test
        let use_alt_key = env::args().any(|arg| arg.contains("stress_test"));
        
        // Get private key based on whether we're running the stress test
        let private_key = if use_alt_key {
            info!("Using ALT_PRIVATE_KEY for stress test");
            env::var("ALT_PRIVATE_KEY")
                .expect("ALT_PRIVATE_KEY not set in environment")
        } else {
            info!("Using PRIVATE_KEY for VRF backend");
            env::var("PRIVATE_KEY")
                .expect("PRIVATE_KEY not set in environment")
        };
            
        // Get monitoring service endpoint URL (optional)
        let monitoring_url = env::var("MONITORING_URL")
            .unwrap_or_else(|_| {
                info!("MONITORING_URL not set, metrics reporting will be disabled");
                String::new()
            });
            
        if !monitoring_url.is_empty() {
            info!("Monitoring URL: {}", monitoring_url);
        }
        
        // Format the address for logging (first 4 chars + last 4 chars)
        let addr_str = format!("{:?}", vrf_address);
        let formatted_addr = if addr_str.len() > 8 {
            format!("{:?}…{:?}", &addr_str[0..6], &addr_str[addr_str.len()-4..])
        } else {
            addr_str
        };
        
        info!("VRF Address: {}", formatted_addr);
        
        Ok(Self {
            rpc_url,
            ws_url,
            vrf_address,
            private_key,
            health_port,
            monitoring_url,
            dice_game_address,
            use_alt_key,
        })
    }
    
    /// Get VRF address from config.json file
    fn get_address_from_config_json() -> Address {
        // Try to find config.json in multiple possible locations due to directory restructuring
        let config_path = if Path::new("config.json").exists() {
            "config.json"
        } else if Path::new("../config.json").exists() {
            "../config.json"
        } else if Path::new("../../config.json").exists() {
            "../../config.json"
        } else {
            panic!("Could not find config.json in current directory, parent directory, or project root");
        };
        
        let config_str = std::fs::read_to_string(config_path)
            .expect("Unable to read config.json");
            
        let config: Value = serde_json::from_str(&config_str)
            .expect("Invalid JSON in config.json");
        
        let staging_config = &config["environments"]["staging"];
        
        let vrf_address_str = staging_config["contracts"]["vrf_coordinator"].as_str()
            .expect("VRF address not found in config.json");
        
        info!("Using VRF address from config.json: {}", vrf_address_str);
        
        Address::from_str(vrf_address_str)
            .expect("Invalid VRF address in config.json")
    }
    
    /// Get DiceGame address from config.json file
    fn get_dice_game_address_from_config_json() -> Address {
        // Try to find config.json in multiple possible locations due to directory restructuring
        let config_path = if Path::new("config.json").exists() {
            "config.json"
        } else if Path::new("../config.json").exists() {
            "../config.json"
        } else if Path::new("../../config.json").exists() {
            "../../config.json"
        } else {
            panic!("Could not find config.json in current directory, parent directory, or project root");
        };
        
        let config_str = std::fs::read_to_string(config_path)
            .expect("Unable to read config.json");
            
        let config: Value = serde_json::from_str(&config_str)
            .expect("Invalid JSON in config.json");
        
        let staging_config = &config["environments"]["staging"];
        
        let dice_game_address_str = staging_config["contracts"]["dice_game"].as_str()
            .expect("DiceGame address not found in config.json");
        
        info!("Using DiceGame address from config.json: {}", dice_game_address_str);
        
        Address::from_str(dice_game_address_str)
            .expect("Invalid DiceGame address in config.json")
    }
}
