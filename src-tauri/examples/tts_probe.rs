//! Speaks through the same engine RLive uses, without the desktop app. Windows only.
//!
//!     cargo run --example tts_probe --no-default-features -- --voices          # modern, then classic
//!     cargo run --example tts_probe --no-default-features -- --classic "text"  # force the classic voices
//!     cargo run --example tts_probe --no-default-features -- "Halo, ini tes suara" ["Voice name"] [rate -10..10]
//!
//! Exit code 0 if the text was spoken, 1 if the engine reported a problem, 2 for bad arguments.

use rlive_lib::tts::script::{ScriptSpeaker, WindowsSpeech};
use rlive_lib::tts::{SpeakOptions, TtsProvider};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let speaker = WindowsSpeech::new();
    if !speaker.available() {
        eprintln!("The built-in speech engine is only available on Windows.");
        std::process::exit(1);
    }
    match args.first().map(String::as_str) {
        None => {
            eprintln!("usage: tts_probe --voices | tts_probe \"text\" [\"voice name\"] [rate -10..10]");
            std::process::exit(2);
        }
        Some("--voices") => match speaker.voices().await {
            Ok(voices) if voices.is_empty() => println!("No voices were reported."),
            Ok(voices) => voices.iter().for_each(|v| println!("{}  [{}]", v.name, v.language)),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        Some("--classic") => {
            let classic = ScriptSpeaker::classic();
            let options = SpeakOptions { volume: 100, voice: String::new(), rate: 0 };
            match classic.speak(args.get(1).map(String::as_str).unwrap_or("Classic voice test"), &options).await {
                Ok(()) => println!("done"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        Some(text) => {
            let options = SpeakOptions {
                volume: 100,
                voice: args.get(1).cloned().unwrap_or_default(),
                rate: args.get(2).and_then(|r| r.parse().ok()).unwrap_or(0),
            };
            println!("speaking (the first message starts the engine, about a second)...");
            match speaker.speak(text, &options).await {
                Ok(()) => println!("done"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
    }
}
