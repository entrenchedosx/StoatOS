//! Fetch a URL with the real network stack, verifying TCP and TLS.
//!
//! Usage: cargo run --example fetch_live -- https://example.com/

use std::error::Error;

use tigerweb::net::HttpClient;
use tigerweb::security::Policy;

fn main() -> Result<(), Box<dyn Error>> {
    let url = std::env::args().nth(1).unwrap_or_else(|| "https://example.com/".to_string());
    let client = HttpClient::new(Policy::strict());
    let response = client.fetch(&url)?;
    println!(
        "{} {} ({}) - {} bytes, content-type: {}",
        response.status,
        response.reason,
        response.url.as_ref().map(|url| url.to_string()).unwrap_or_default(),
        response.body.len(),
        response.content_type.as_ref().map(|kind| kind.mime.clone()).unwrap_or_else(|| "unknown".to_string())
    );
    let preview = response.text_lossy();
    println!("{}", preview.lines().take(6).collect::<Vec<_>>().join("\n"));
    Ok(())
}
