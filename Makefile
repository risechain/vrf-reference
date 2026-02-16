# VRF System Makefile
# This Makefile manages deployment, running the backend, and testing the VRF system

# Get environment variables from .env file if it exists
-include .env

# Export all variables to subprocesses
export

# Default network is anvil/localhost unless specified
NETWORK ?= localhost

# Default target when just running 'make'
.PHONY: all
all: help

# Help command lists all available targets
.PHONY: help
help:
	@echo "VRF System Management Commands"
	@echo "------------------------------"
	@echo "make build                - Build contracts and backend"
	@echo "make deploy-vrf-proxy     - Deploy VRFCoordinatorV2 (UUPS Proxy) using RPC_URL & PRIVATE_KEY from .env"
	@echo "make upgrade-vrf-proxy    - Upgrade VRFCoordinatorV2 implementation via proxy"
	@echo "make deploy-staging-proxy - Deploy VRFCoordinatorV2 (UUPS Proxy) to staging environment"
	@echo "make run-backend          - Run the backend service"
	@echo "make run-shred-backend    - Run the backend with Shred API for low-latency events"
	@echo "make run-shred-staging    - Run the Shred API backend against staging environment"
	@echo "make request              - Request a random number (ensure PROXY_ADDRESS is set in .env or script)"
	@echo "make fulfill              - Manually fulfill a random number request (ensure PROXY_ADDRESS is set)"
	@echo "make test                 - Run contract tests"
	@echo "make e2e-script           - Run end-to-end test script (request and fulfill, uses proxy)"
	@echo "make check-vrf-staging    - Check VRF fulfillment status on staging (uses proxy)"
	@echo "make stress-test          - Run VRF stress test (uses proxy)"
	@echo ""
	@echo "Monitoring & Observability Commands:"
	@echo "make build-monitoring     - Build the monitoring service"
	@echo "make run-monitoring       - Run the monitoring service locally"
	@echo "make start-observability  - Start the observability stack (Prometheus, Grafana, Loki, etc.)"
	@echo "make stop-observability   - Stop the observability stack"
	@echo "make deploy-monitoring    - Deploy the monitoring service to fly.io"
	@echo ""
	@echo "Staging Environment Commands (Proxy based):"
	@echo "  make deploy-staging-proxy"
	@echo "  make run-shred-staging (ensure STAGING_PROXY_ADDRESS is used by backend)"
	@echo "  make check-vrf-staging (ensure STAGING_PROXY_ADDRESS is used)"
	@echo ""
	@echo "Example (Deploy Proxy):"
	@echo "  make deploy-vrf-proxy"
	@echo "Example (Upgrade Proxy - ensure PROXY_ADDRESS is set in .env or passed to script):"
	@echo "  make upgrade-vrf-proxy"

# Build everything
.PHONY: build
build: build-contracts build-backend

# Build only the contracts
.PHONY: build-contracts
build-contracts:
	@echo "Building contracts..."
	cd smartcontracts/contracts && forge build --via-ir

# Build only the backend
.PHONY: build-backend
build-backend:
	@echo "Building Rust backend..."
	cd fast-vrf/backend && cargo build --release

# Deploy VRFCoordinatorV2 (UUPS Proxy) using environment variables from .env
.PHONY: deploy-vrf-proxy
deploy-vrf-proxy: build-contracts
	@echo "Deploying VRFCoordinatorV2 (UUPS Proxy)..."
	@echo "Using RPC_URL: $(RPC_URL)"
	@echo "Using PRIVATE_KEY: $(PRIVATE_KEY_ALIAS)"
	@echo "Ensure INITIAL_OWNER_ADDRESS, INITIAL_BACKEND_ADDRESS are set in your .env or shell"
	cd smartcontracts/contracts && \
	forge script script/DeployVRFCoordinatorV2Proxy.s.sol:DeployVRFCoordinatorV2Proxy \
		--rpc-url "$(RPC_URL)" \
		--private-key "$(PRIVATE_KEY)" \
		--broadcast \
		--json | tee ../deployment-proxy.json || { echo "Proxy deployment failed. Check .env and script parameters."; exit 1; }
	@CHAIN_ID=$$(cat smartcontracts/deployment-proxy.json | jq -r 'select(.chain) | .chain' | tail -n 1); \
	if [ -z "$$CHAIN_ID" ]; then \
		echo "Could not determine CHAIN_ID from deployment output. Please set it or improve extraction."; \
		CHAIN_ID="unknown"; \
	fi; \
	echo "Using CHAIN_ID: $$CHAIN_ID for broadcast path"; \
	BROADCAST_FILE="smartcontracts/contracts/broadcast/DeployVRFCoordinatorV2Proxy.s.sol/$${CHAIN_ID}/run-latest.json"; \
	if [ -f "$$BROADCAST_FILE" ]; then \
		PROXY_ADDRESS=$$(jq -r '.transactions[] | select(.contractName == "ERC1967Proxy" and .transactionType == "CREATE") | .contractAddress' "$$BROADCAST_FILE"); \
		LOGIC_ADDRESS=$$(jq -r '.transactions[] | select(.contractName == "VRFCoordinatorV2" and .transactionType == "CREATE") | .contractAddress' "$$BROADCAST_FILE"); \
		# Extract DiceGame address if deployed by this script
		DICE_GAME_ADDRESS_DEPLOYED=$$(jq -r '.transactions[] | select(.contractName == "DiceGame" and .transactionType == "CREATE") | .contractAddress' "$$BROADCAST_FILE"); \
		echo "PROXY_ADDRESS=$${PROXY_ADDRESS}" > .env.deployed; \
		echo "LOGIC_ADDRESS=$${LOGIC_ADDRESS}" >> .env.deployed; \
		if [ ! -z "$${DICE_GAME_ADDRESS_DEPLOYED}" ]; then \
			echo "DICE_GAME_ADDRESS_DEPLOYED=$${DICE_GAME_ADDRESS_DEPLOYED}" >> .env.deployed; \
		fi; \
		CONSOLE_LOGS_FILE="smartcontracts/deployment-proxy.json"; \
		INITIAL_OWNER_CONSOLE=$$(jq -r '.logs[] | select(.decoded.values[0]? == "Initial Owner Address:") | .decoded.values[1]?' "$$CONSOLE_LOGS_FILE" | tail -n 1); \
		INITIAL_BACKEND_CONSOLE=$$(jq -r '.logs[] | select(.decoded.values[0]? == "Initial Backend Address:") | .decoded.values[1]?' "$$CONSOLE_LOGS_FILE" | tail -n 1); \
		DERIVED_HASH_CONSOLE=$$(jq -r '.logs[] | select(.decoded.values[0]? == "Derived Initial Backend PubKey Hash:") | .decoded.values[1]?' "$$CONSOLE_LOGS_FILE" | tail -n 1); \
		MAX_GAS_CONSOLE=$$(jq -r '.logs[] | select(.decoded.values[0]? == "Initial Max Gas Per Fulfillment (defaulted):") | .decoded.values[1]?' "$$CONSOLE_LOGS_FILE" | tail -n 1); \
		echo "INITIAL_OWNER_ADDRESS_DEPLOYED=$${INITIAL_OWNER_CONSOLE}" >> .env.deployed; \
		echo "INITIAL_BACKEND_ADDRESS_DEPLOYED=$${INITIAL_BACKEND_CONSOLE}" >> .env.deployed; \
		echo "DERIVED_INITIAL_BACKEND_PUBKEY_HASH_DEPLOYED=$${DERIVED_HASH_CONSOLE}" >> .env.deployed; \
		echo "DEFAULT_INITIAL_MAX_GAS_PER_FULFILLMENT_DEPLOYED=$${MAX_GAS_CONSOLE}" >> .env.deployed; \
		echo "Proxy and Logic addresses and initial parameters saved to .env.deployed. Merge with your .env file."; \
		cat .env.deployed; \
	else \
		echo "Error: Broadcast file $$BROADCAST_FILE not found."; \
		echo "Attempting to parse deployment-proxy.json as fallback for addresses (may be unreliable):"; \
		PROXY_ADDRESS_FALLBACK=$$(jq -r 'select(.returns) | .returns.proxyAddress.value' smartcontracts/deployment-proxy.json | tail -n 1); \
		LOGIC_ADDRESS_FALLBACK=$$(jq -r 'select(.returns) | .returns.implAddress.value' smartcontracts/deployment-proxy.json | tail -n 1); \
		# Attempt to get DiceGame from fallback console logs if script logged it (less reliable)
		DICE_GAME_FALLBACK_CONSOLE=$$(jq -r '.logs[] | select(.decoded.values[0]? == "Dice Game deployed at:") | .decoded.values[1]?' smartcontracts/deployment-proxy.json | tail -n 1); \
		echo "PROXY_ADDRESS=$${PROXY_ADDRESS_FALLBACK}" > .env.deployed; \
		echo "LOGIC_ADDRESS=$${LOGIC_ADDRESS_FALLBACK}" >> .env.deployed; \
		if [ ! -z "$${DICE_GAME_FALLBACK_CONSOLE}" ]; then \
			echo "DICE_GAME_ADDRESS_DEPLOYED=$${DICE_GAME_FALLBACK_CONSOLE}" >> .env.deployed; \
		fi; \
		cat .env.deployed; \
	fi

# Upgrade VRFCoordinatorV2 implementation via proxy
.PHONY: upgrade-vrf-proxy
upgrade-vrf-proxy: build-contracts
	@echo "Upgrading VRFCoordinatorV2 implementation via proxy..."
	@echo "Ensure PROXY_ADDRESS is set in your .env or shell (this is the address of the ERC1967Proxy contract)"
	@echo "The PRIVATE_KEY used must be the current owner of the proxy."
	cd smartcontracts/contracts && \
	forge script script/UpgradeVRFCoordinatorV2Proxy.s.sol:UpgradeVRFCoordinatorV2Proxy \
		--rpc-url "$(RPC_URL)" \
		--private-key "$(PRIVATE_KEY)" \
		--broadcast \
		-vvvv || echo "Proxy upgrade failed. Check PROXY_ADDRESS, owner, and script parameters."

# Deploy VRFCoordinatorV2 (UUPS Proxy) to staging environment
.PHONY: deploy-staging-proxy
deploy-staging-proxy: build-contracts
	@echo "Deploying VRFCoordinatorV2 (UUPS Proxy) to STAGING environment..."
	@echo "Ensure INITIAL_OWNER_ADDRESS, INITIAL_BACKEND_ADDRESS, INITIAL_BACKEND_PUBKEY_HASH, INITIAL_MAX_GAS_PER_FULFILLMENT are set for staging (e.g., in .env.staging or shell)"
	@echo "Using STAGING_RPC: $(STAGING_RPC)"
	cd smartcontracts/contracts && \
	forge script script/DeployVRFCoordinatorV2Proxy.s.sol:DeployVRFCoordinatorV2Proxy \
		--rpc-url "$(STAGING_RPC)" \
		--private-key "$(PRIVATE_KEY)" \
		--broadcast \
		--json -vvvv | tee ../deployment-staging-proxy.json || echo "Staging proxy deployment failed. Check your .env file and script parameters."
	@if [ -f smartcontracts/deployment-staging-proxy.json ]; then \
		STAGING_PROXY_ADDRESS=$$(jq -r '.returns.proxyAddress.value' smartcontracts/deployment-staging-proxy.json); \
		echo "STAGING_PROXY_ADDRESS=$${STAGING_PROXY_ADDRESS}" >> .env.staging.deployed; \
		STAGING_LOGIC_ADDRESS=$$(jq -r '.logs[] | select(.emitter == "stdout") | .decoded.values[0]' smartcontracts/deployment-staging-proxy.json | grep -E '^0x[0-9a-fA-F]{40}$$' | head -n 1); \
		echo "STAGING_LOGIC_ADDRESS=$${STAGING_LOGIC_ADDRESS}" >> .env.staging.deployed; \
		echo "Staging Proxy and Logic addresses saved to .env.staging.deployed. Merge with your .env.staging file."; \
		cat .env.staging.deployed; \
	fi

# Request a random number from a deployed contract
.PHONY: request
request:
	@echo "Requesting random number from VRF system..."
	cd smartcontracts/contracts && \
	forge script script/RequestRandomNumber.s.sol:RequestRandomNumberScript \
		--rpc-url "$(RPC_URL)" \
		--private-key "$(ALT_PRIVATE_KEY)" \
		--broadcast 

# Check VRF fulfillment status on staging
.PHONY: check-vrf-staging
check-vrf-staging: build-contracts
	@echo "Checking VRF fulfillment status on STAGING..."
	@echo "Using VRF address: $(STAGING_VRF_ADDRESS)"
	cd smartcontracts/contracts && \
	VRF_ADDRESS=$(STAGING_VRF_ADDRESS) \
	forge script script/CheckVRFFulfillment.s.sol:CheckVRFFulfillmentScript \
		--rpc-url "$(STAGING_RPC)" \
		-vv

# Request a random number from the VRF contract on staging
.PHONY: request-staging
request-staging:
	@echo "Requesting random number from VRF system on STAGING..."
	@export DICE_GAME_ADDRESS=$$(jq -r '.environments.staging.contracts.dice_game' config.json) && \
	export VRF_ADDRESS=$$(jq -r '.environments.staging.contracts.vrf_coordinator' config.json) && \
	cd smartcontracts/contracts && \
	forge script script/RequestRandomNumber.s.sol:RequestRandomNumberScript \
		--rpc-url "$(STAGING_RPC)" \
		--private-key "$(ALT_PRIVATE_KEY)" \
		--broadcast
		
# Run the backend service
.PHONY: run-backend
run-backend: build-backend
	@echo "Starting VRF backend service..."
	cd fast-vrf/backend && cargo run --release --bin vrf-backend

# Run the Shred API backend service
.PHONY: run-shred-backend
run-shred-backend: build-backend
	@echo "Starting VRF backend service with Shred API..."
	cd fast-vrf/backend && USE_STAGING=false cargo run --release --bin shred_backend

# Run the Shred API backend service with staging environment
.PHONY: run-shred-staging
run-shred-staging: build-backend
	@echo "Starting VRF backend service with Shred API on STAGING..."
	@echo "Using VRF address: $(STAGING_VRF_ADDRESS)"
	@echo "Using DiceGame address: $(STAGING_DICE_GAME_ADDRESS)"
	cd fast-vrf/backend && \
	VRF_ADDRESS=$(STAGING_VRF_ADDRESS) \
	DICE_GAME_ADDRESS=$(STAGING_DICE_GAME_ADDRESS) \
	RPC_URL=$(STAGING_RPC) \
	INDEXING_RPC=$(STAGING_INDEXING_RPC) \
	USE_STAGING=true \
	cargo run --release --bin shred_backend

# Manually fulfill a random number request for testing
.PHONY: fulfill
fulfill:
	@echo "Manually fulfilling random number request..."
	@if [ -z "$(REQUEST_ID)" ]; then \
		echo "ERROR: REQUEST_ID not set. Usage: make fulfill REQUEST_ID=1"; \
		exit 1; \
	fi
	cd smartcontracts/contracts && \
	forge script script/FulfillRandomNumber.s.sol:FulfillRandomNumberScript \
		--rpc-url "$(RPC_URL)" \
		--private-key "$(PRIVATE_KEY)" \
		--broadcast

# Test contracts
.PHONY: test
test:
	@echo "Running contract tests..."
	cd smartcontracts/contracts && forge test -vv

# Run end-to-end test script that both makes and fulfills a request
.PHONY: e2e-script
e2e-script:
	@echo "Running end-to-end test script (request and fulfill)..."
	cd smartcontracts/contracts && \
	forge script script/EndToEndTest.s.sol:EndToEndTestScript \
		--rpc-url "$(RPC_URL)" \
		--private-key "$(PRIVATE_KEY)" \
		--broadcast
		--skip-simulation

# Start a local blockchain for development
.PHONY: start-anvil
start-anvil:
	@echo "Starting Anvil local blockchain..."
	anvil --block-time 2

# Deploy to anvil and set up the environment
.PHONY: local-setup
local-setup:
	@echo "Setting up local development environment..."
	$(MAKE) deploy-vrf-proxy
	@echo "Local setup complete! You can now run the backend and make requests."

# Run the index_missed_requests script
.PHONY: index-missed
index-missed: build-backend
	@echo "Running index_missed_requests script..."
	cd fast-vrf/backend && cargo run --release --bin index_missed_requests -- $(ARGS)

# Run the VRF stress test script
.PHONY: stress-test
stress-test: build-backend
	@echo "Running VRF stress test (10 RPS for 10 seconds)..."
	@echo "Using testnet environment for stress test"
	@echo "DiceGame address: $(DICE_GAME_ADDRESS)"
	@echo "VRF address: $(VRF_ADDRESS)"
	cd fast-vrf/backend && \
	USE_STAGING=false \
	VRF_ADDRESS=$(VRF_ADDRESS) \
	DICE_GAME_ADDRESS=$(DICE_GAME_ADDRESS) \
	RPC_URL=$(RPC_URL) \
	INDEXING_RPC=$(INDEXING_RPC) \
	cargo run --release --bin stress_test

# Check if a specific VRF request is valid and needs fulfillment
.PHONY: check-request
check-request:
	@if [ -z "$(REQUEST_ID)" ]; then \
		echo "ERROR: REQUEST_ID not set. Usage: make check-request REQUEST_ID=123"; \
		exit 1; \
	fi
	@echo "Checking if request #$(REQUEST_ID) is valid..."
	cd fast-vrf/backend && cargo run --release --bin index_missed_requests -- --start-block 0 --end-block 999999999 --dry-run --request-id $(REQUEST_ID)

# Process only recent blocks (last 1000) to catch up on missed requests
.PHONY: catch-up
catch-up:
	@echo "Processing recent blocks to catch up on missed VRF requests..."
	cd fast-vrf/backend && cargo run --release --bin index_missed_requests -- --dry-run

# Process recent blocks and fulfill any missed requests
.PHONY: catch-up-fulfill
catch-up-fulfill:
	@echo "Processing recent blocks and fulfilling missed VRF requests..."
	cd fast-vrf/backend && cargo run --release --bin index_missed_requests

# Build the monitoring service
.PHONY: build-monitoring
build-monitoring:
	@echo "Building VRF monitoring service..."
	cd fast-vrf/monitoring && cargo build --release

# Run the monitoring service locally
.PHONY: run-monitoring
run-monitoring: build-monitoring
	@echo "Starting VRF monitoring service locally..."
	@echo "Ensure your .env file is configured in fast-vrf/monitoring/ with DATABASE_URL, DISCORD_WEBHOOK_URL, etc."
	cd fast-vrf/monitoring && cargo run --release --bin monitoring

# Start the observability stack (Prometheus, Grafana, Loki, etc.)
.PHONY: start-observability
start-observability:
	@echo "Starting observability stack..."
	cd fast-vrf/observability && docker-compose up -d
	@echo "Observability stack started. Access Grafana at: http://localhost:3000"
	@echo "Username: admin, Password: admin"

# Stop the observability stack
.PHONY: stop-observability
stop-observability:
	@echo "Stopping observability stack..."
	cd fast-vrf/observability && docker-compose down

# Deploy the monitoring service to fly.io
.PHONY: deploy-monitoring
deploy-monitoring: build-monitoring
	@echo "Deploying monitoring service to fly.io..."
	cd fast-vrf/monitoring && \
	flyctl deploy --app vrf-monitoring

# Initialize PostgreSQL schema
.PHONY: init-db
init-db:
	@echo "Initializing PostgreSQL schema..."
	cd fast-vrf/monitoring && \
	DATABASE_URL="postgres://vrf_user:vrf_password@localhost:5432/vrf_analytics" \
	cargo run --bin monitoring -- --init-db-only

# Clean up build artifacts
.PHONY: clean
clean:
	@echo "Cleaning build artifacts..."
	cd smartcontracts/contracts && forge clean
	cd fast-vrf/backend && cargo clean
	rm -f deployment.json .env.deployed

# Run end-to-end test (deploy, start backend, make request)
# Note: This runs the backend in the background and may need manual cleanup
.PHONY: e2e-test
e2e-test: deploy-vrf-proxy
	@echo "Starting end-to-end test..."
	$(MAKE) run-backend &
	sleep 5  # Give the backend time to start
	$(MAKE) request
	@echo "End-to-end test complete. Don't forget to stop the backend process!"
