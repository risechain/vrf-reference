# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

VRF (Verifiable Random Function) system for Rise Chain L2. Provides cryptographically verified random numbers to smart contracts with millisecond-level latency via Rise Chain's Shreds API (pre-confirmation WebSocket data).

**Flow:** User contract calls `VRFCoordinator.requestRandomNumbers()` → emits `RequestRaised` event → Rust backend detects via Shreds API WebSocket → generates deterministic random numbers (SHA-256 seed → ChaCha20Rng) → creates ECDSA proof → submits `fulfillRequest()` → coordinator verifies via `ecrecover` → callbacks to consumer.

## Build & Test Commands

```bash
make build                    # Build both contracts and Rust backend
make build-contracts          # forge build --via-ir (in smartcontracts/contracts/)
make build-backend            # cargo build --release (in fast-vrf/backend/)
make test                     # forge test -vv (Solidity contract tests)
make stress-test              # Rust stress test binary (10 RPS for 10s)
make e2e-script               # End-to-end Forge script (request + fulfill)
make clean                    # Clean all build artifacts
```

**Run the backend:**
```bash
make run-shred-staging        # Recommended: Shred API backend against staging
make run-shred-backend        # Shred backend against testnet
make run-backend              # Standard backend (non-Shred)
```

**Missed request recovery:**
```bash
make catch-up                 # Dry-run scan for missed requests
make catch-up-fulfill         # Scan and fulfill missed requests
make check-request REQUEST_ID=123
make index-missed ARGS="--start-block 1000 --end-block 2000"
```

**Local development:**
```bash
make start-anvil              # Start local blockchain (anvil --block-time 2)
make local-setup              # Deploy contracts to local anvil
```

**CI** (`.github/workflows/test.yml`): runs `forge fmt --check`, `forge build --sizes`, `forge test -vvv`.

## Architecture

### Rust Backend (`fast-vrf/backend/`)

Default binary is `shred_backend`. Key modules in `src/vrf/`:

- **websocket.rs** — `ShredApiClient`: WebSocket connection to Rise Shreds API for pre-confirmation events. Reconnects with exponential backoff.
- **processor.rs** — `RequestProcessor`: Parallel request processing with `Arc<Semaphore>` (32 max concurrency). Contains `GasPriceCache` with atomic access and background ticker.
- **fulfillment.rs** — Deterministic random number generation and ECDSA proof. Up to 10 retries with 50% gas escalation per attempt.
- **nonce_manager.rs** — Three-tier nonce management: `UltraFastNonceTracker` (lock-free atomics), `FastNonceTracker` (atomic + background sync), legacy `NonceTracker` (mutex-based).
- **events.rs** — Dual-path event parsing: fast path with `simd-json` zero-copy, traditional `serde_json` fallback.
- **config.rs** — Loads from env vars with staging/testnet mode switching (`USE_STAGING`). Falls back to `config.json`.
- **recovery.rs** — Post-disconnection missed request recovery by scanning historical blocks.
- **metrics.rs** — Per-request lifecycle latency tracking with p50/p95/p99, reported every 15 seconds.
- **monitoring.rs** — Fire-and-forget HTTP client for external monitoring (never blocks VRF operations).

Other binaries: `index_missed_requests` (recovery tool), `stress_test`, `test_recovery`.

### Smart Contracts (`smartcontracts/contracts/`)

Solidity 0.8.24, built with Foundry. Uses `--via-ir` for builds.

- **VRFCoordinator.sol** — V1 non-upgradeable coordinator
- **VRFCoordinatorV2.sol** — V2 with UUPS proxy upgradeability (OpenZeppelin). Adds `maxGasPerFulfillment`, `version()`, owner access control.
- **DiceGame.sol** — Example consumer implementing `IVRFConsumer` callback interface
- **test/VRFCoordinatorTest.t.sol** — Foundry tests
- **script/** — Deployment, upgrade, and interaction scripts

Consumer contracts implement `IVRFConsumer` with `vrfFulfill(uint256 requestId, uint256[] calldata randomNumbers)`.

### Configuration

- **Environments:** staging (chain ID 11155008) vs testnet (chain ID 11155931), controlled by `USE_STAGING` env var
- **Config chain:** env vars → `config.json` → defaults
- **Required env vars:** `PRIVATE_KEY`, `VRF_ADDRESS`, `RPC_URL`, `INDEXING_RPC`, `SHREDS_WS_URL` (see `fast-vrf/backend/.env.example`)

## Key Patterns

- Performance-first: `simd-json`, lock-free atomics, `#[inline]` on hot paths, pre-confirmation processing
- Error classification in `FulfillmentError` with automatic nonce reset on nonce errors
- Fire-and-forget for metrics/monitoring (never blocks VRF fulfillment)
- `ethers` 2.0 for all Ethereum interactions
- `tokio` async runtime with `spawn` for parallel request handling