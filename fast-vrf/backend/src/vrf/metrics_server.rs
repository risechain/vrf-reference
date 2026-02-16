use anyhow::Result;
use hyper::{Body, Request, Response, Server, Method, StatusCode};
use hyper::service::{make_service_fn, service_fn};
use prometheus::{Encoder, TextEncoder, register_counter, register_histogram, register_gauge};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::RwLock;
use tracing::{info, error};

lazy_static::lazy_static! {
    static ref VRF_REQUESTS_TOTAL: prometheus::Counter = register_counter!(
        "vrf_requests_total",
        "Total number of VRF requests processed"
    ).unwrap();
    
    static ref VRF_REQUEST_DURATION: prometheus::Histogram = register_histogram!(
        "vrf_request_duration_seconds",
        "VRF request processing duration in seconds"
    ).unwrap();
    
    static ref VRF_SUCCESS_RATE: prometheus::Gauge = register_gauge!(
        "vrf_success_rate",
        "VRF request success rate (0-1)"
    ).unwrap();
    
    static ref VRF_ERRORS_TOTAL: prometheus::Counter = register_counter!(
        "vrf_errors_total",
        "Total number of VRF request errors"
    ).unwrap();
    
    static ref VRF_NONCE_USAGE: prometheus::Gauge = register_gauge!(
        "vrf_nonce_usage",
        "Current nonce value being used"
    ).unwrap();
    
    static ref VRF_GAS_USED: prometheus::Histogram = register_histogram!(
        "vrf_gas_used",
        "Gas used for VRF fulfillment transactions"
    ).unwrap();
}

pub struct MetricsServer {
    port: u16,
}

impl MetricsServer {
    pub fn new(port: u16) -> Self {
        Self { port }
    }
    
    pub async fn start(&self) -> Result<()> {
        let addr = SocketAddr::from(([0, 0, 0, 0], self.port));
        
        let make_svc = make_service_fn(|_conn| async {
            Ok::<_, Infallible>(service_fn(handle_metrics_request))
        });
        
        info!("Metrics server listening on port {}", self.port);
        
        let server = Server::bind(&addr).serve(make_svc);
        server.await?;
        
        Ok(())
    }
}

async fn handle_metrics_request(req: Request<Body>) -> Result<Response<Body>, Infallible> {
    match (req.method(), req.uri().path()) {
        (&Method::GET, "/metrics") => {
            let encoder = TextEncoder::new();
            let metric_families = prometheus::gather();
            let mut buffer = Vec::new();
            
            match encoder.encode(&metric_families, &mut buffer) {
                Ok(_) => {
                    Ok(Response::builder()
                        .header("content-type", "text/plain; version=0.0.4; charset=utf-8")
                        .body(Body::from(buffer))
                        .unwrap())
                }
                Err(e) => {
                    error!("Failed to encode metrics: {}", e);
                    Ok(Response::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .body(Body::from("Failed to encode metrics"))
                        .unwrap())
                }
            }
        }
        (&Method::GET, "/health") => {
            Ok(Response::new(Body::from("VRF metrics server is healthy")))
        }
        _ => {
            Ok(Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Body::from("Not found"))
                .unwrap())
        }
    }
}

// Helper functions to record metrics
pub fn record_request() {
    VRF_REQUESTS_TOTAL.inc();
}

pub fn record_request_duration(duration_secs: f64) {
    VRF_REQUEST_DURATION.observe(duration_secs);
}

pub fn update_success_rate(rate: f64) {
    VRF_SUCCESS_RATE.set(rate);
}

pub fn record_error() {
    VRF_ERRORS_TOTAL.inc();
}

pub fn update_nonce(nonce: u64) {
    VRF_NONCE_USAGE.set(nonce as f64);
}

pub fn record_gas_used(gas: u64) {
    VRF_GAS_USED.observe(gas as f64);
}