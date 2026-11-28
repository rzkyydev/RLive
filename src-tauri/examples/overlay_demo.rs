//! Runs the real overlay server without the desktop app and keeps sending sample messages, so the
//! overlay pages can be opened in a browser (or OBS) and inspected.
//!
//!     cargo run --example overlay_demo --no-default-features -- [port] [seconds]
//!
//! The URLs are printed on start. Uses a fixed demo token, so do not expose this beyond testing.

use std::time::Duration;

use rlive_lib::overlay::config::OverlayConfig;
use rlive_lib::overlay::router::send_test;
use rlive_lib::overlay::{OverlayHub, OverlayServer};

const DEMO_TOKEN: &str = "abcdef0123456789abcdef0123456789";

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port: u16 = args.first().and_then(|p| p.parse().ok()).unwrap_or(8799);
    let seconds: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(60);

    let mut config = OverlayConfig::default();
    config.validate();
    config.token = DEMO_TOKEN.into();
    let hub = OverlayHub::new(config);
    let server = OverlayServer::new(hub.clone());
    let port = match server.start(port).await {
        Ok(port) => port,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("chat:   http://127.0.0.1:{port}/overlay/chat?token={DEMO_TOKEN}");
    println!("alerts: http://127.0.0.1:{port}/overlay/alerts?token={DEMO_TOKEN}");
    println!("ready");

    let cycle = ["chat", "chat", "gift", "chat", "follow", "chat", "like", "share"];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut i = 0usize;
    while tokio::time::Instant::now() < deadline {
        let _ = send_test(&hub, cycle[i % cycle.len()]);
        i += 1;
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    server.stop().await;
}
