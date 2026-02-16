# VRF Backend Architecture

## Overview

The Fast VRF backend is a high-performance, low-latency system designed to provide verifiable random numbers to blockchain applications. The architecture is built around the Shred API integration, which enables near-instant transaction monitoring and randomness generation with millisecond-level latency instead of waiting for full block confirmations.

The backend has been refactored into a modular design with clear separation of concerns, allowing for better maintainability, testability, and performance. The primary component is the `shred_backend` which leverages websockets to receive and process transaction data before block confirmation.

## System Components

### Core Components

1. **ShredApiClient (`websocket.rs`)**
   - Connects to Rise Chain's WebSocket API to receive transaction data
   - Filters events specifically for VRF-related requests
   - Enables near-instant processing of requests (milliseconds instead of seconds)
   - Handles connection management with automatic reconnection and error recovery

2. **RequestProcessor (`processor.rs`)**
   - Processes VRF requests in parallel using a semaphore to control concurrency
   - Implements robust error handling and retry mechanisms
   - Uses the NonceManager for reliable transaction nonce handling
   - Tracks metrics for monitoring system performance

3. **Fulfillment (`fulfillment.rs`)**
   - Handles the cryptographic operations for generating random numbers
   - Implements ECDSA-based proof verification
   - Signs messages containing requestId, clientSeed, and randomNumbers
   - Ensures authenticity and prevents tampering or replay attacks

4. **NonceManager (`nonce_manager.rs`)**
   - Manages transaction nonces centrally to avoid conflicts
   - Provides concurrent nonce allocation for parallel transaction processing
   - Handles nonce recovery in case of transaction failures

5. **HealthServer (`health.rs`)**
   - Provides a simple HTTP endpoint for health checking
   - Enables monitoring systems to verify service availability

6. **VrfConfig (`config.rs`)**
   - Centralizes configuration management
   - Loads settings from environment variables

### Architecture Flow

```mermaid
graph TD
    A[Blockchain Contract] -->|Emits VRF Request Event| B[Shred API]
    B -->|Low-Latency Event Stream| C[ShredApiClient]
    C -->|Event Data| D[RequestProcessor]
    D -->|Process Request| E[Fulfillment]
    E -->|Generate Random Numbers + Proof| F[Transaction Submission]
    F -->|Submit Transaction| G[Blockchain]
    
    H[NonceManager] <-->|Manage Nonces| E
    I[HealthServer] -->|Health & Metrics| D
    K[VrfConfig] -->|Configuration| C
    K -->|Configuration| D
    
    D -->|VRF Metrics| L[VrfMetrics]
    L -->|Reports Events| M[VRF Monitoring Service]
    M -->|Stores Data| N[PostgreSQL]
    M -->|Sends Alerts| O[Discord Webhooks]
    M -->|Exposes Metrics| P[Prometheus]
    
    P -->|Scrapes Data| Q[Prometheus Service]
    R[Loki Service] -->|Aggregates Logs| S[Log Storage]
    Q -->|Data Source| T[Grafana Cloud]
    R -->|Data Source| T
    
    style M fill:#e1f5fe
    style Q fill:#f3e5f5
    style R fill:#fff3e0
    style T fill:#e8f5e8
```

## Request Processing Flow

1. **Event Detection**:
   - The ShredApiClient connects to the Shred API via WebSocket
   - It subscribes to events from the VRF contract address
   - When a VRF request is detected, the event data is sent to the RequestProcessor

2. **Parallel Processing**:
   - The RequestProcessor uses a semaphore to limit concurrent processing to avoid overwhelming the network
   - Each request is processed in a separate async task for maximum throughput
   - The processor checks if a request has already been processed to avoid duplicates

3. **Nonce Management**:
   - The NonceManager provides the next available nonce for each transaction
   - It handles nonce conflicts and recovery in case of transaction failures

4. **Random Number Generation and Verification**:
   - Random numbers are generated deterministically based on the request ID and client seed
   - An ECDSA signature is created as proof that the backend generated the numbers
   - This proof is verified on-chain to ensure authenticity

5. **Transaction Submission with Retry Logic**:
   - Transactions are submitted with appropriate gas prices
   - Failed transactions are retried with exponential backoff
   - Specific error handling for nonce-related issues

## Performance and Reliability Features

1. **Parallel Request Processing**:
   - Uses tokio tasks for concurrent request handling
   - Implements a semaphore to control the degree of parallelism

2. **Robust Error Handling**:
   - Detects and recovers from common transaction errors
   - Implements exponential backoff for retries
   - Tracks failed requests for later recovery

3. **Connection Reliability**:
   - Automatic WebSocket reconnection with exponential backoff
   - Tracks disconnection time for monitoring purposes

4. **Performance Metrics**:
   - Tracks success and error rates
   - Measures latency for each request
   - Exports metrics for monitoring

## Observability Stack

The Fast VRF system includes a comprehensive, production-ready observability stack with separated services for optimal performance and scalability:

### **Deployed Services**

1. **VRF Monitoring Service** (`vrf-monitoring.fly.dev`)
   - Rust-based metrics collection and alerting service
   - PostgreSQL integration for long-term analytics storage
   - Discord webhook integration for real-time alerts
   - Prometheus metrics exposition at `/metrics`
   - Comprehensive health checking and SLA monitoring

2. **Prometheus** (`vrf-prometheus.fly.dev`)
   - Time-series metrics storage and querying
   - Scrapes metrics from VRF backend and monitoring service
   - 30-day retention with efficient storage
   - MetricsQL query language support

3. **Loki** (`vrf-loki.fly.dev`)
   - Log aggregation and storage service
   - Filesystem-based storage with BoltDB indexing
   - Ready for log collection from all VRF services

4. **Grafana Cloud Integration**
   - Production dashboards and visualization
   - Connects to Prometheus and Loki data sources
   - Pre-configured VRF performance dashboard
   - Free tier supports up to 10k metrics series

### **Metrics Tracking**

The system tracks comprehensive performance metrics:
- **Request Counters**: Total requests, successes, errors
- **Latency Metrics**: P50, P95, P99 percentiles for:
  - End-to-end request processing
  - Request-to-fulfillment time
  - Fulfillment-to-confirmation time
- **System Health**: Component status monitoring
- **Success Rates**: Real-time SLA compliance tracking

### **Alerting System**

Fully implemented alert system:
- Response time alerts for > 100ms (95th percentile)
- Success rate alerts for < 99.8% in 5-minute windows
- Discord webhook notifications for immediate response
- Component health monitoring with automatic recovery

## Testing and Validation

Recommended testing phases:

1. **Load Testing**:
   - 24-hour continuous operation tests
   - 10 TPS sustained throughput validation
   - 10,000+ requests per day capacity testing

2. **Latency Validation**:
   - Sub-100ms response time verification
   - Network latency impact analysis
   - Performance optimization validation

3. **Reliability Testing**:
   - 99.8% uptime validation over 7-day periods
   - Failure injection and recovery testing
   - Connection stability and reconnection testing

## Conclusion

The Fast VRF backend architecture has been significantly improved with the Shred API integration, which reduces latency by ~99% compared to waiting for on-chain confirmations. The modular design provides clean separation of concerns, better error handling, and enhanced performance through parallel processing.

With the addition of a comprehensive observability stack, the system will be able to meet the stringent performance requirements of sub-100ms latency and 99.8% uptime for the Fast VRF service.
