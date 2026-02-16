use std::convert::Infallible;
use std::net::SocketAddr;
use hyper::{Body, Request, Response, Server};
use hyper::service::{make_service_fn, service_fn};
use anyhow::Result;
use tracing::info;

/// Simple health check server for the VRF backend
pub struct HealthServer {
    port: u16,
}

impl HealthServer {
    /// Create a new health server on the specified port
    pub fn new(port: u16) -> Self {
        Self { port }
    }
    
    /// Start the health check server
    pub async fn start(&self) -> Result<()> {
        let addr = SocketAddr::from(([0, 0, 0, 0], self.port));
        
        let make_svc = make_service_fn(|_conn| async {
            Ok::<_, Infallible>(service_fn(Self::handle_request))
        });
        
        info!("Health check server listening on port {}", self.port);
        
        let server = Server::bind(&addr).serve(make_svc);
        server.await?;
        
        Ok(())
    }
    
    /// Handle incoming health check requests
    async fn handle_request(_req: Request<Body>) -> Result<Response<Body>, Infallible> {
        Ok(Response::new(Body::from("VRF service is healthy")))
    }
}
