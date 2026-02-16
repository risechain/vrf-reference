# VRF Request Indexer

This tool indexes and fulfills missed VRF requests that may have occurred when the backend was offline.

## Purpose

The main VRF backend service listens for new `RequestRaised` events in real-time, but if the service goes down, it may miss requests. This indexer script allows you to:

1. Scan a specific block range for any `RequestRaised` events
2. Check if those requests have corresponding `RequestFulfilled` events
3. Generate and submit the appropriate random numbers for any unfulfilled requests

## Usage

```bash
# Run with default settings (last 1000 blocks)
cargo run --bin index_missed_requests

# Specify a custom block range
cargo run --bin index_missed_requests -- --start-block 12345 --end-block 12500

# Dry run (don't submit transactions)
cargo run --bin index_missed_requests -- --dry-run

# View help
cargo run --bin index_missed_requests -- --help
```

## Environment Variables

The script requires the same environment variables as the main VRF backend:

- `INDEXING_RPC`: RPC endpoint for indexing (defaults to https://indexing.testnet.riselabs.xyz/)
- `RPC_URL`: RPC endpoint for submitting transactions
- `PRIVATE_KEY`: Private key for signing transactions
- `VRF_ADDRESS`: Address of the VRF Coordinator contract

## Example

```bash
# Index the last 5000 blocks
cargo run --bin index_missed_requests -- --start-block $(( $(curl -s -X POST -H "Content-Type: application/json" --data '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":1}' https://indexing.testnet.riselabs.xyz/ | jq -r '.result' | sed 's/0x//g' | awk '{printf "%d", "0x"$1}') - 5000 ))
```
