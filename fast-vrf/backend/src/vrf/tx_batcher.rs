use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};
use tracing::{info, error, debug};
use serde_json::{json, Value};
use super::rpc_rate_limiter::RpcRateLimiter;

/// A pending transaction waiting to be batched
struct PendingTx {
    raw_tx: String, // hex-encoded signed transaction
    result_tx: tokio::sync::oneshot::Sender<Result<Value, String>>,
}

/// Result of submitting a transaction through the batcher
pub type BatchResult = Result<Value, String>;

/// Batches multiple eth_sendRawTransaction calls into a single JSON-RPC batch request.
/// This dramatically reduces the number of HTTP connections to the RPC endpoint,
/// avoiding rate limiting under high load.
#[derive(Clone)]
pub struct TransactionBatcher {
    sender: mpsc::Sender<PendingTx>,
}

impl TransactionBatcher {
    /// Create a new transaction batcher that sends batches to the given RPC URL.
    /// `batch_interval_ms` controls how often pending transactions are flushed.
    /// `max_batch_size` is the maximum number of transactions per batch.
    pub fn new(
        rpc_url: String,
        rate_limiter: Arc<RpcRateLimiter>,
        batch_interval_ms: u64,
        max_batch_size: usize,
    ) -> Self {
        let (sender, receiver) = mpsc::channel::<PendingTx>(1024);

        // Spawn the background batch processor
        tokio::spawn(Self::batch_loop(
            receiver,
            rpc_url,
            rate_limiter,
            batch_interval_ms,
            max_batch_size,
        ));

        Self { sender }
    }

    /// Submit a signed raw transaction for batched sending.
    /// Returns the JSON-RPC result for this specific transaction.
    pub async fn submit(&self, raw_tx_hex: String) -> BatchResult {
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();

        let pending = PendingTx {
            raw_tx: raw_tx_hex,
            result_tx,
        };

        self.sender.send(pending).await
            .map_err(|_| "Batcher channel closed".to_string())?;

        result_rx.await
            .map_err(|_| "Batcher result channel closed".to_string())?
    }

    /// Background loop that collects and sends batched transactions
    async fn batch_loop(
        mut receiver: mpsc::Receiver<PendingTx>,
        rpc_url: String,
        rate_limiter: Arc<RpcRateLimiter>,
        batch_interval_ms: u64,
        max_batch_size: usize,
    ) {
        let client = reqwest::Client::new();
        let mut pending: Vec<PendingTx> = Vec::new();

        loop {
            // Wait for either: a new transaction, or the batch interval to expire
            let timeout = tokio::time::sleep(
                tokio::time::Duration::from_millis(batch_interval_ms)
            );

            tokio::select! {
                Some(tx) = receiver.recv() => {
                    pending.push(tx);

                    // If we've reached max batch size, send immediately
                    if pending.len() >= max_batch_size {
                        let batch: Vec<PendingTx> = pending.drain(..).collect();
                        Self::send_batch(&client, &rpc_url, &rate_limiter, batch).await;
                    }
                }
                _ = timeout => {
                    // Timer expired - send whatever we have
                    if !pending.is_empty() {
                        let batch: Vec<PendingTx> = pending.drain(..).collect();
                        Self::send_batch(&client, &rpc_url, &rate_limiter, batch).await;
                    }
                }
            }
        }
    }

    /// Send a batch of transactions as a single JSON-RPC batch request
    async fn send_batch(
        client: &reqwest::Client,
        rpc_url: &str,
        rate_limiter: &RpcRateLimiter,
        batch: Vec<PendingTx>,
    ) {
        let batch_size = batch.len();
        if batch_size == 0 {
            return;
        }

        info!("Sending batch of {} transactions", batch_size);

        // Build JSON-RPC batch request
        let requests: Vec<Value> = batch.iter().enumerate().map(|(i, tx)| {
            json!({
                "jsonrpc": "2.0",
                "id": i + 1,
                "method": "eth_sendRawTransaction",
                "params": [&tx.raw_tx]
            })
        }).collect();

        // Acquire rate limiter permit (one permit for the whole batch)
        let _permit = rate_limiter.acquire().await;

        // Send the batch request
        let result = client
            .post(rpc_url)
            .json(&requests)
            .send()
            .await;

        match result {
            Ok(response) => {
                let status = response.status();
                if !status.is_success() {
                    let body = response.text().await.unwrap_or_default();
                    let err_msg = format!("HTTP {} - {}", status, body);
                    error!("Batch request failed: {}", err_msg);

                    // Notify all senders of the error
                    for tx in batch {
                        let _ = tx.result_tx.send(Err(err_msg.clone()));
                    }
                    return;
                }

                // Parse the batch response
                match response.json::<Value>().await {
                    Ok(Value::Array(responses)) => {
                        // Match responses to pending transactions by id
                        let mut response_map: std::collections::HashMap<usize, &Value> =
                            std::collections::HashMap::new();
                        for resp in &responses {
                            if let Some(id) = resp.get("id").and_then(|v| v.as_u64()) {
                                response_map.insert(id as usize, resp);
                            }
                        }

                        for (i, tx) in batch.into_iter().enumerate() {
                            let id = i + 1;
                            if let Some(resp) = response_map.get(&id) {
                                if let Some(error) = resp.get("error") {
                                    let _ = tx.result_tx.send(Err(format!("{}", error)));
                                } else {
                                    let _ = tx.result_tx.send(Ok((*resp).clone()));
                                }
                            } else {
                                let _ = tx.result_tx.send(Err("Missing response in batch".to_string()));
                            }
                        }

                        debug!("Batch of {} transactions processed successfully", batch_size);
                    }
                    Ok(single_response) => {
                        // Sometimes a single response comes back (e.g., if it was a single-element batch)
                        if batch_size == 1 {
                            let tx = batch.into_iter().next().unwrap();
                            if let Some(error) = single_response.get("error") {
                                let _ = tx.result_tx.send(Err(format!("{}", error)));
                            } else {
                                let _ = tx.result_tx.send(Ok(single_response));
                            }
                        } else {
                            let err_msg = format!("Expected array response for batch of {}, got: {}", batch_size, single_response);
                            error!("{}", err_msg);
                            for tx in batch {
                                let _ = tx.result_tx.send(Err(err_msg.clone()));
                            }
                        }
                    }
                    Err(e) => {
                        let err_msg = format!("Failed to parse batch response: {}", e);
                        error!("{}", err_msg);
                        for tx in batch {
                            let _ = tx.result_tx.send(Err(err_msg.clone()));
                        }
                    }
                }
            }
            Err(e) => {
                let err_msg = format!("Batch HTTP request failed: {}", e);
                error!("{}", err_msg);
                for tx in batch {
                    let _ = tx.result_tx.send(Err(err_msg.clone()));
                }
            }
        }
    }
}
