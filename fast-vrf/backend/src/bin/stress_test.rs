use std::process;
use vrf_backend::testing::stress_test;

fn main() {
    // Default parameters - more conservative to avoid rate limiting
    let default_rps = 10; 
    let default_duration_secs = 10; // Increase duration for more meaningful test
    // Simply call the main function from the stress test module
    if let Err(e) = stress_test::main() {
        eprintln!("Error running stress test: {}", e);
        process::exit(1);
    }
}
