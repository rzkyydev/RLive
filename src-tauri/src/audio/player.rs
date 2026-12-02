//! Sound playback on a dedicated thread.
//!
//! - The output device is opened lazily on the first sound and closed again after 30 s without
//!   playback, so an idle RLive holds no audio resources and the thread sleeps (no polling).
//! - Files are opened and decoded *before* the device is touched, so file problems are reported
//!   precisely even on a machine without audio output.
//! - Sounds stream from disk; nothing stays in memory after a sound ends.
//! - At most 16 sounds play at once; further requests are refused rather than piled up.

use std::fs::File;
use std::future::Future;
use std::io::BufReader;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rodio::{DeviceSinkBuilder, Decoder, MixerDeviceSink, Player};
use tokio::sync::oneshot;

const MAX_CONCURRENT_SOUNDS: usize = 16;
const IDLE_CLOSE_AFTER: Duration = Duration::from_secs(30);
const PRUNE_EVERY: Duration = Duration::from_secs(1);

pub type AudioFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AudioError {
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Decode(String),
    #[error("No audio output device is available ({0}).")]
    NoDevice(String),
    #[error("Too many sounds are playing at once.")]
    TooManySounds,
    #[error("The audio system is not running.")]
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayRequest {
    pub path: PathBuf,
    /// Per-sound volume, 0-100 (multiplied by the master volume).
    pub volume: u8,
}

/// What the rest of the app needs from audio, so tests can use a fake.
pub trait SoundPlayer: Send + Sync {
    /// Starts the sound and returns once it is playing (not when it ends).
    fn play(&self, request: PlayRequest) -> AudioFuture<'_, Result<(), AudioError>>;
    fn stop_all(&self);
    fn set_master_volume(&self, percent: u8);
}

enum Command {
    Play { request: PlayRequest, reply: oneshot::Sender<Result<(), AudioError>> },
    StopAll,
    Master(u8),
    Shutdown,
}

#[derive(Default)]
pub struct AudioPlayer {
    tx: Mutex<Option<mpsc::Sender<Command>>>,
    master: Mutex<Option<u8>>,
}

impl AudioPlayer {
    pub fn new(master_volume: u8) -> Self {
        Self { tx: Mutex::new(None), master: Mutex::new(Some(master_volume.min(100))) }
    }

    fn send(&self, command: Command) -> Result<(), AudioError> {
        let mut slot = self.tx.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = slot.as_ref() {
            match tx.send(command) {
                Ok(()) => return Ok(()),
                Err(mpsc::SendError(back)) => {
                    // The thread has ended (it never should); start a new one for this command.
                    *slot = None;
                    return self.spawn_and_send(&mut slot, back);
                }
            }
        }
        self.spawn_and_send(&mut slot, command)
    }

    fn spawn_and_send(&self, slot: &mut Option<mpsc::Sender<Command>>, command: Command) -> Result<(), AudioError> {
        let (tx, rx) = mpsc::channel();
        let master = self.master.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or(100);
        std::thread::Builder::new()
            .name("rlive-audio".into())
            .spawn(move || audio_thread(rx, master))
            .map_err(|e| AudioError::Io(format!("Cannot start the audio thread: {e}")))?;
        tx.send(command).map_err(|_| AudioError::Stopped)?;
        *slot = Some(tx);
        Ok(())
    }
}

impl SoundPlayer for AudioPlayer {
    fn play(&self, request: PlayRequest) -> AudioFuture<'_, Result<(), AudioError>> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            self.send(Command::Play { request, reply })?;
            answer.await.map_err(|_| AudioError::Stopped)?
        })
    }

    fn stop_all(&self) {
        // Nothing is playing if the thread was never started.
        if self.tx.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            let _ = self.send(Command::StopAll);
        }
    }

    fn set_master_volume(&self, percent: u8) {
        let percent = percent.min(100);
        *self.master.lock().unwrap_or_else(|e| e.into_inner()) = Some(percent);
        if self.tx.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            let _ = self.send(Command::Master(percent));
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(Command::Shutdown);
        }
    }
}

struct Playing {
    player: Player,
    sound_volume: u8,
}

fn gain(master: u8, sound: u8) -> f32 {
    f32::from(master) / 100.0 * f32::from(sound) / 100.0
}

fn audio_thread(rx: mpsc::Receiver<Command>, initial_master: u8) {
    let mut master = initial_master;
    let mut device: Option<MixerDeviceSink> = None;
    let mut playing: Vec<Playing> = Vec::new();
    let mut idle_since = Instant::now();

    loop {
        // With the device closed there is nothing to maintain: block until a command arrives.
        let command = if device.is_none() {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.recv_timeout(PRUNE_EVERY) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };

        match command {
            Some(Command::Shutdown) => return,
            Some(Command::StopAll) => {
                for p in playing.drain(..) {
                    p.player.stop();
                }
            }
            Some(Command::Master(v)) => {
                master = v;
                for p in &playing {
                    p.player.set_volume(gain(master, p.sound_volume));
                }
            }
            Some(Command::Play { request, reply }) => {
                playing.retain(|p| !p.player.empty());
                let result = start_sound(&request, master, &mut device, &mut playing);
                let _ = reply.send(result);
            }
            None => {}
        }

        playing.retain(|p| !p.player.empty());
        if !playing.is_empty() {
            idle_since = Instant::now();
        } else if device.is_some() && idle_since.elapsed() >= IDLE_CLOSE_AFTER {
            device = None; // closes the output device
        }
    }
}

fn start_sound(
    request: &PlayRequest,
    master: u8,
    device: &mut Option<MixerDeviceSink>,
    playing: &mut Vec<Playing>,
) -> Result<(), AudioError> {
    if playing.len() >= MAX_CONCURRENT_SOUNDS {
        return Err(AudioError::TooManySounds);
    }
    // File and decoder first: these errors are the same on every machine.
    let file = File::open(&request.path).map_err(|e| AudioError::Io(format!("Cannot open the sound file: {e}")))?;
    let source = Decoder::new(BufReader::new(file))
        .map_err(|e| AudioError::Decode(format!("This sound cannot be played ({e}).")))?;

    if device.is_none() {
        let mut sink = DeviceSinkBuilder::open_default_sink().map_err(|e| AudioError::NoDevice(e.to_string()))?;
        sink.log_on_drop(false);
        *device = Some(sink);
    }
    let sink = device.as_ref().ok_or_else(|| AudioError::NoDevice("device missing".into()))?;
    let player = Player::connect_new(sink.mixer());
    player.set_volume(gain(master, request.volume.min(100)));
    player.append(source);
    playing.push(Playing { player, sound_volume: request.volume.min(100) });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::library::test_wav;

    #[test]
    fn gain_combines_master_and_sound_volume() {
        assert_eq!(gain(100, 100), 1.0);
        assert_eq!(gain(50, 100), 0.5);
        assert!((gain(50, 50) - 0.25).abs() < f32::EPSILON);
        assert_eq!(gain(0, 100), 0.0);
    }

    #[tokio::test]
    async fn file_problems_are_reported_without_needing_an_audio_device() {
        let dir = tempfile::tempdir().unwrap();
        let player = AudioPlayer::new(100);

        let missing = player.play(PlayRequest { path: dir.path().join("nope.wav"), volume: 100 }).await;
        assert!(matches!(missing, Err(AudioError::Io(_))), "{missing:?}");

        let bad = dir.path().join("bad.wav");
        std::fs::write(&bad, "not audio, just some text bytes").unwrap();
        let garbage = player.play(PlayRequest { path: bad, volume: 100 }).await;
        assert!(matches!(garbage, Err(AudioError::Decode(_))), "{garbage:?}");
    }

    #[tokio::test]
    async fn a_valid_sound_plays_or_reports_that_no_device_exists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ok.wav");
        std::fs::write(&path, test_wav(100)).unwrap();
        let player = AudioPlayer::new(100);
        // On a machine with speakers this plays 100 ms of silence; in CI there is no device.
        let result = player.play(PlayRequest { path, volume: 100 }).await;
        assert!(matches!(result, Ok(()) | Err(AudioError::NoDevice(_))), "{result:?}");
        player.stop_all();
        player.set_master_volume(30);
    }

    #[test]
    fn stopping_or_changing_volume_before_any_sound_starts_no_thread() {
        let player = AudioPlayer::new(80);
        player.stop_all();
        player.set_master_volume(40);
        assert!(player.tx.lock().unwrap().is_none());
    }
}
