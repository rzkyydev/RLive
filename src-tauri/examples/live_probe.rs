//! Connects to a real TikTok LIVE and prints what arrives, without the desktop app.
//!
//!     cargo run --example live_probe --no-default-features -- <username> [seconds]
//!
//! It uses the same connector, supervisor and event engine as RLive. No API key or account is
//! needed. Press Ctrl+C to stop. Exit code: 0 if a connection was established at least once,
//! 1 if it never was, 2 for bad arguments.

use std::sync::Arc;
use std::time::Duration;

use rlive_lib::connector::supervisor::{ConnectorSupervisor, Timing};
use rlive_lib::connector::tiktok::TikTokAdapter;
use rlive_lib::connector::ConnectionStatus;
use rlive_lib::core::engine::{EngineConfig, EventEngine};
use rlive_lib::core::event::{EventKind, EventLimits, LiveEvent};
use rlive_lib::core::text::normalize_username;
use tokio::sync::broadcast::error::RecvError;

fn describe(event: &LiveEvent) -> String {
    let user = event.user.as_ref().map(|u| format!("@{}", u.username)).unwrap_or_else(|| "room".into());
    let text = match &event.kind {
        EventKind::Chat(p) => p.message.clone(),
        EventKind::Gift(p) => format!("{}x {}", p.count, p.gift_name),
        EventKind::Like(p) => format!("{} like(s)", p.count),
        EventKind::Follow => "followed".into(),
        EventKind::Share => "shared".into(),
        EventKind::Join => "joined".into(),
        EventKind::RoomStatus(p) => format!("{:?}", p.state),
    };
    let secs = event.timestamp_ms / 1000 % 86_400;
    format!("[{:02}:{:02}:{:02} UTC] {:<11} {:<20} {}", secs / 3600, secs / 60 % 60, secs % 60, event.kind.name(), user, text)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(username) = args.first().and_then(|u| normalize_username(u)) else {
        eprintln!("usage: live_probe <tiktok-username> [seconds]");
        std::process::exit(2);
    };
    let run_for = args.get(1).and_then(|s| s.parse::<u64>().ok());

    println!("RLive live probe for @{username}");
    println!("press Ctrl+C to stop\n");

    rlive_lib::core::diagnostics::install_tracing();
    let engine = EventEngine::start(EngineConfig::default());
    let supervisor = ConnectorSupervisor::new(Arc::new(TikTokAdapter::new()), engine.clone(), Timing::default());
    let mut events = engine.subscribe();
    let mut state = supervisor.subscribe();

    if let Err(e) = supervisor.connect(username, EventLimits::default()).await {
        eprintln!("cannot start: {e}");
        std::process::exit(2);
    }

    let deadline = async {
        match run_for {
            Some(s) => tokio::time::sleep(Duration::from_secs(s)).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(deadline);

    let mut ever_connected = false;
    let mut last_status = None;
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Ok(event) => println!("{}", describe(&event)),
                Err(RecvError::Lagged(n)) => println!("(display fell behind, {n} events not shown)"),
                Err(RecvError::Closed) => break,
            },
            changed = state.changed() => {
                if changed.is_err() { break; }
                let s = state.borrow_and_update().clone();
                if last_status != Some(s.status) {
                    last_status = Some(s.status);
                    let mut line = format!("-- {:?}", s.status).to_lowercase();
                    if s.attempt > 1 || s.status == ConnectionStatus::Reconnecting { line += &format!(" (attempt {})", s.attempt); }
                    if let Some(ms) = s.retry_in_ms { line += &format!(", retrying in {:.1}s", ms as f64 / 1000.0); }
                    if let Some(m) = &s.message { line += &format!(": {m}"); }
                    println!("{line}");
                }
                ever_connected |= s.status == ConnectionStatus::Connected;
                if s.status == ConnectionStatus::Failed { break; }
            },
            _ = tokio::signal::ctrl_c() => { println!("\nstopping..."); break; },
            _ = &mut deadline => { println!("\ntime is up"); break; },
        }
    }

    supervisor.disconnect().await;
    println!("\nconnection log (newest last):");
    for line in rlive_lib::core::diagnostics::global().snapshot(60).iter().rev() {
        println!("  {} {}", rlive_lib::core::diagnostics::format_utc(line.at_ms), line.text);
    }
    let (engine_stats, connector_stats) = (engine.stats(), supervisor.stats());
    engine.shutdown().await;
    println!(
        "\nsummary: delivered {} | duplicates {} | dropped {} | connector skipped: unrecognised {}, invalid {}, overflow {}",
        engine_stats.delivered, engine_stats.duplicates, engine_stats.dropped,
        connector_stats.unmapped, connector_stats.invalid, connector_stats.overflow
    );
    std::process::exit(if ever_connected { 0 } else { 1 });
}
