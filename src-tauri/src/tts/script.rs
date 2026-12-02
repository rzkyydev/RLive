//! Speech through the voices built into Windows, offline and free.
//!
//! Two engines, because Windows has two voice families that cannot see each other:
//! - *modern* (WinRT / OneCore): the voices in Windows Settings > Time & language > Speech, including
//!   Indonesian when installed there. Preferred.
//! - *classic* (System.Speech / SAPI5): older desktop voices (David, Zira...), the fallback.
//! [`WindowsSpeech`] tries the modern one and switches to the classic one if it cannot work.
//!
//! One hidden PowerShell process stays alive and speaks one line at a time, so there is no start-up
//! cost per message. RLive never builds PowerShell code from chat text: the script is fixed, and
//! each request is a single line `volume|rate|base64(voice)|base64(text)` that the script decodes
//! and passes to the speech engine as data.
//!
//! The protocol (one reply line per request): `ready` once at start, then `ok` or `err` per line.
//! Stopping an utterance kills the process; the next message starts a new one (about a second).

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, Notify};

use super::{SpeakOptions, TtsCapabilities, TtsError, TtsFuture, TtsProvider, VoiceInfo};
use crate::core::diagnostics::{global as diagnostics, LogLevel};

const SPEAKER_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$default = $synth.Voice.Name
$utf8 = [System.Text.Encoding]::UTF8
function Reply([string]$text) { [Console]::Out.WriteLine($text); [Console]::Out.Flush() }
Reply 'ready'
while ($true) {
  $line = [Console]::In.ReadLine()
  if ($line -eq $null) { break }
  try {
    $parts = $line.Split('|')
    $synth.Volume = [Math]::Max(0, [Math]::Min(100, [int]$parts[0]))
    $synth.Rate = [Math]::Max(-10, [Math]::Min(10, [int]$parts[1]))
    $voice = $utf8.GetString([Convert]::FromBase64String($parts[2]))
    if ($voice.Length -eq 0) { $voice = $default }
    try { $synth.SelectVoice($voice) } catch { }
    $text = $utf8.GetString([Convert]::FromBase64String($parts[3]))
    $synth.Speak($text)
    Reply 'ok'
  } catch { Reply 'err' }
}
"#;

const VOICES_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
foreach ($v in $synth.GetInstalledVoices()) { if ($v.Enabled) { [Console]::Out.WriteLine($v.VoiceInfo.Name + '|' + $v.VoiceInfo.Culture.Name) } }
"#;

const MODERN_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName System.Runtime.WindowsRuntime
[void][Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
[void][Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
  $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($operation, [Type]$type) {
  $task = $asTask.MakeGenericMethod($type).Invoke($null, @($operation))
  $task.Wait(-1) | Out-Null
  $task.Result
}
$synth = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
$utf8 = [System.Text.Encoding]::UTF8
function Reply([string]$text) { [Console]::Out.WriteLine($text); [Console]::Out.Flush() }
Reply 'ready'
while ($true) {
  $line = [Console]::In.ReadLine()
  if ($line -eq $null) { break }
  try {
    $parts = $line.Split('|')
    $volume = [Math]::Max(0, [Math]::Min(100, [int]$parts[0])) / 100.0
    $rate = [Math]::Pow(1.1, [Math]::Max(-10, [Math]::Min(10, [int]$parts[1])))
    $name = $utf8.GetString([Convert]::FromBase64String($parts[2]))
    $text = $utf8.GetString([Convert]::FromBase64String($parts[3]))
    $voice = $null
    if ($name.Length -gt 0) {
      $voice = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object { $_.DisplayName -eq $name } | Select-Object -First 1
    }
    if ($voice -eq $null) { $voice = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::DefaultVoice }
    $synth.Voice = $voice
    try { $synth.Options.SpeakingRate = $rate; $synth.Options.AudioVolume = $volume } catch { }
    $stream = Await ($synth.SynthesizeTextToStreamAsync($text)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
    $size = [uint32]$stream.Size
    $reader = [Windows.Storage.Streams.DataReader]::new($stream.GetInputStreamAt(0))
    [void](Await ($reader.LoadAsync($size)) ([uint32]))
    $bytes = New-Object byte[] $size
    $reader.ReadBytes($bytes)
    $reader.Dispose()
    $stream.Dispose()
    $memory = New-Object System.IO.MemoryStream(, $bytes)
    $player = New-Object System.Media.SoundPlayer($memory)
    $player.PlaySync()
    $player.Dispose()
    $memory.Dispose()
    Reply 'ok'
  } catch { Reply 'err' }
}
"#;

const MODERN_VOICES_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[void][Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
foreach ($v in [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices) { [Console]::Out.WriteLine($v.DisplayName + '|' + $v.Language) }
"#;

const START_TIMEOUT: Duration = Duration::from_secs(20);
const VOICES_TIMEOUT: Duration = Duration::from_secs(20);
/// Base time allowed for one utterance plus time per character (a slow voice still finishes).
const SPEAK_BASE: Duration = Duration::from_secs(20);
const SPEAK_PER_CHAR: Duration = Duration::from_millis(250);

/// How to start the speaker process. Tests substitute a small shell script for PowerShell.
#[derive(Debug, Clone)]
pub struct SpeakerCommand {
    pub program: String,
    pub args: Vec<String>,
}

/// PowerShell takes a script as base64 of its UTF-16LE text, which avoids every quoting problem.
fn encoded(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    B64.encode(bytes)
}

impl SpeakerCommand {
    fn powershell(script: &str) -> Self {
        Self {
            program: "powershell.exe".into(),
            args: ["-NoProfile", "-NonInteractive", "-EncodedCommand"].iter().map(|s| s.to_string()).chain([encoded(script)]).collect(),
        }
    }

    fn spawn(&self) -> std::io::Result<Child> {
        #[cfg(windows)]
        let mut command = {
            use std::os::windows::process::CommandExt;
            let mut std_command = std::process::Command::new(&self.program);
            std_command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console window flashes up
            Command::from(std_command)
        };
        #[cfg(not(windows))]
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
    }
}

struct Running {
    /// Held so `kill_on_drop` ends the process when this is dropped.
    _child: Child,
    stdin: ChildStdin,
    replies: Lines<BufReader<ChildStdout>>,
}

pub struct ScriptSpeaker {
    name: &'static str,
    available: bool,
    command: SpeakerCommand,
    voices_command: Option<SpeakerCommand>,
    running: Mutex<Option<Running>>,
    stop: Arc<Notify>,
    start_timeout: Duration,
    speak_timeout: Option<Duration>,
}

impl ScriptSpeaker {
    /// The classic desktop voices (System.Speech). Only available on Windows.
    pub fn classic() -> Self {
        Self {
            name: "windows-classic",
            available: cfg!(windows),
            command: SpeakerCommand::powershell(SPEAKER_SCRIPT),
            voices_command: Some(SpeakerCommand::powershell(VOICES_SCRIPT)),
            running: Mutex::new(None),
            stop: Arc::new(Notify::new()),
            start_timeout: START_TIMEOUT,
            speak_timeout: None,
        }
    }

    /// The modern voices from Windows Settings (WinRT). Only available on Windows.
    pub fn modern() -> Self {
        Self {
            name: "windows-modern",
            available: cfg!(windows),
            command: SpeakerCommand::powershell(MODERN_SCRIPT),
            voices_command: Some(SpeakerCommand::powershell(MODERN_VOICES_SCRIPT)),
            running: Mutex::new(None),
            stop: Arc::new(Notify::new()),
            start_timeout: START_TIMEOUT,
            speak_timeout: None,
        }
    }

    #[cfg(test)]
    fn with_command(command: SpeakerCommand) -> Self {
        Self {
            name: "test",
            available: true,
            command,
            voices_command: None,
            running: Mutex::new(None),
            stop: Arc::new(Notify::new()),
            start_timeout: Duration::from_secs(5),
            speak_timeout: Some(Duration::from_secs(5)),
        }
    }

    async fn start(&self) -> Result<Running, TtsError> {
        let mut child = self
            .command
            .spawn()
            .map_err(|e| TtsError::Failed(format!("Could not start the speech engine ({e}).")))?;
        let (stdin, stdout) = match (child.stdin.take(), child.stdout.take()) {
            (Some(i), Some(o)) => (i, o),
            _ => return Err(TtsError::Failed("Could not talk to the speech engine.".into())),
        };
        let mut replies = BufReader::new(stdout).lines();
        match tokio::time::timeout(self.start_timeout, replies.next_line()).await {
            Ok(Ok(Some(line))) if line.trim() == "ready" => Ok(Running { _child: child, stdin, replies }),
            Ok(_) => Err(TtsError::Failed("The speech engine did not start. Is the Windows speech feature available?".into())),
            Err(_) => Err(TtsError::Failed("The speech engine took too long to start.".into())),
        }
    }

    async fn speak_inner(&self, text: &str, options: &SpeakOptions) -> Result<(), TtsError> {
        let mut slot = self.running.lock().await;
        if slot.is_none() {
            *slot = Some(self.start().await?);
        }
        let Some(running) = slot.as_mut() else { return Err(TtsError::Failed("The speech engine is not running.".into())) };

        let line = format!(
            "{}|{}|{}|{}\n",
            options.volume.min(100),
            options.rate.clamp(-10, 10),
            B64.encode(options.voice.as_bytes()),
            B64.encode(text.as_bytes())
        );
        if running.stdin.write_all(line.as_bytes()).await.is_err() || running.stdin.flush().await.is_err() {
            *slot = None;
            return Err(TtsError::Failed("The speech engine stopped unexpectedly.".into()));
        }

        let wait = self.speak_timeout.unwrap_or(SPEAK_BASE + SPEAK_PER_CHAR * u32::try_from(text.chars().count()).unwrap_or(u32::MAX));
        let outcome = tokio::select! {
            _ = self.stop.notified() => {
                *slot = None; // dropping the process cuts the voice off
                return Err(TtsError::Stopped);
            }
            reply = tokio::time::timeout(wait, running.replies.next_line()) => reply,
        };
        match outcome {
            Ok(Ok(Some(reply))) if reply.trim() == "ok" => Ok(()),
            Ok(Ok(Some(_))) => Err(TtsError::Failed("The speech engine could not speak this text.".into())),
            Ok(_) => {
                *slot = None;
                Err(TtsError::Failed("The speech engine stopped unexpectedly.".into()))
            }
            Err(_) => {
                *slot = None;
                Err(TtsError::Failed("The speech engine took too long to answer.".into()))
            }
        }
    }

    async fn list_voices(&self) -> Result<Vec<VoiceInfo>, TtsError> {
        let Some(command) = &self.voices_command else { return Ok(Vec::new()) };
        let mut child = command
            .spawn()
            .map_err(|e| TtsError::Failed(format!("Could not start the speech engine ({e}).")))?;
        let Some(stdout) = child.stdout.take() else { return Ok(Vec::new()) };
        let read = async {
            let mut voices = Vec::new();
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(voice) = parse_voice(&line) {
                    if voices.len() < 100 {
                        voices.push(voice);
                    }
                }
            }
            voices
        };
        tokio::time::timeout(VOICES_TIMEOUT, read)
            .await
            .map_err(|_| TtsError::Failed("Listing the voices took too long.".into()))
    }
}

impl TtsProvider for ScriptSpeaker {
    fn name(&self) -> &'static str {
        self.name
    }

    fn available(&self) -> bool {
        self.available
    }

    fn capabilities(&self) -> TtsCapabilities {
        TtsCapabilities { volume: true, voices: self.voices_command.is_some() }
    }

    fn speak<'a>(&'a self, text: &'a str, options: &'a SpeakOptions) -> TtsFuture<'a, Result<(), TtsError>> {
        Box::pin(self.speak_inner(text, options))
    }

    fn voices(&self) -> TtsFuture<'_, Result<Vec<VoiceInfo>, TtsError>> {
        Box::pin(self.list_voices())
    }

    fn stop(&self) {
        // Wakes an utterance that is being waited on; does nothing when idle.
        self.stop.notify_waiters();
    }
}

/// `Name|language` as printed by the voice-listing scripts.
fn parse_voice(line: &str) -> Option<VoiceInfo> {
    let line = line.trim();
    let (name, language) = line.rsplit_once('|').unwrap_or((line, ""));
    let name = name.trim();
    (!name.is_empty()).then(|| VoiceInfo { name: name.to_string(), language: language.trim().to_string() })
}

/// The Windows engine used by RLive: modern voices first, classic voices if the modern ones cannot work.
pub struct WindowsSpeech {
    modern: ScriptSpeaker,
    classic: ScriptSpeaker,
    available: bool,
    modern_failed: AtomicBool,
}

impl Default for WindowsSpeech {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsSpeech {
    pub fn new() -> Self {
        Self::from_parts(ScriptSpeaker::modern(), ScriptSpeaker::classic(), cfg!(windows))
    }

    fn from_parts(modern: ScriptSpeaker, classic: ScriptSpeaker, available: bool) -> Self {
        Self { modern, classic, available, modern_failed: AtomicBool::new(false) }
    }

    async fn speak_inner(&self, text: &str, options: &SpeakOptions) -> Result<(), TtsError> {
        if !self.modern_failed.load(Ordering::Relaxed) {
            match self.modern.speak(text, options).await {
                Err(TtsError::Failed(why)) => {
                    diagnostics().log(LogLevel::Warn, &format!("Modern voices failed ({why}); using the classic voices"));
                    self.modern_failed.store(true, Ordering::Relaxed);
                }
                other => return other,
            }
        }
        // The chosen voice may only exist in the modern family; the classic engine then uses its default.
        self.classic.speak(text, options).await
    }

    async fn voices_inner(&self) -> Result<Vec<VoiceInfo>, TtsError> {
        match self.modern.voices().await {
            Ok(list) if !list.is_empty() => Ok(list),
            _ => self.classic.voices().await,
        }
    }
}

impl TtsProvider for WindowsSpeech {
    fn name(&self) -> &'static str {
        if self.modern_failed.load(Ordering::Relaxed) {
            "windows-classic"
        } else {
            "windows"
        }
    }

    fn available(&self) -> bool {
        self.available
    }

    fn capabilities(&self) -> TtsCapabilities {
        TtsCapabilities { volume: true, voices: true }
    }

    fn speak<'a>(&'a self, text: &'a str, options: &'a SpeakOptions) -> TtsFuture<'a, Result<(), TtsError>> {
        Box::pin(self.speak_inner(text, options))
    }

    fn voices(&self) -> TtsFuture<'_, Result<Vec<VoiceInfo>, TtsError>> {
        Box::pin(self.voices_inner())
    }

    fn note(&self) -> Option<String> {
        self.modern_failed
            .load(Ordering::Relaxed)
            .then(|| "The modern Windows voices could not start, so the older voices are used. Restart RLive to try again.".to_string())
    }

    fn stop(&self) {
        self.modern.stop();
        self.classic.stop();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::Path;

    /// A stand-in for the PowerShell script: same protocol, driven by `sh`.
    fn fake(log: &Path, behaviour: &str) -> ScriptSpeaker {
        let script = format!(
            r#"echo "pid:$$" >> '{log}'
{behaviour}"#,
            log = log.display(),
            behaviour = behaviour
        );
        ScriptSpeaker::with_command(SpeakerCommand { program: "sh".into(), args: vec!["-c".into(), script] })
    }

    const WELL_BEHAVED: &str = r#"echo ready
while IFS= read -r line; do
  echo "$line" >> "$LOG"
  case "$line" in *c2xvdw*) sleep 30;; esac
  echo ok
done"#;

    fn options() -> SpeakOptions {
        SpeakOptions { volume: 80, rate: -2, voice: "Microsoft Zira".into() }
    }

    fn well_behaved(log: &Path) -> ScriptSpeaker {
        fake(log, &WELL_BEHAVED.replace("\"$LOG\"", &format!("'{}'", log.display())))
    }

    fn lines(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log).unwrap_or_default().lines().map(str::to_string).collect()
    }

    #[tokio::test]
    async fn text_travels_as_data_and_one_process_serves_many_utterances() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        let speaker = well_behaved(&log);
        let nasty = "Hi \"there\" $(rm -rf /) `x` ; | & <b> kata Indonesia: é ñ 日本語 😀";
        speaker.speak(nasty, &options()).await.unwrap();
        speaker.speak("second", &options()).await.unwrap();

        let log_lines = lines(&log);
        assert_eq!(log_lines.iter().filter(|l| l.starts_with("pid:")).count(), 1, "the process is reused");
        let requests: Vec<&String> = log_lines.iter().filter(|l| !l.starts_with("pid:")).collect();
        assert_eq!(requests.len(), 2);
        let parts: Vec<&str> = requests[0].split('|').collect();
        assert_eq!(parts.len(), 4, "text can never add a field: {requests:?}");
        assert_eq!((parts[0], parts[1]), ("80", "-2"));
        assert_eq!(String::from_utf8(B64.decode(parts[2]).unwrap()).unwrap(), "Microsoft Zira");
        assert_eq!(String::from_utf8(B64.decode(parts[3]).unwrap()).unwrap(), nasty);
        assert!(requests[0].is_ascii(), "the wire format is plain ASCII");
    }

    #[tokio::test]
    async fn stopping_cuts_the_utterance_and_the_next_one_starts_a_fresh_process() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        let speaker = Arc::new(well_behaved(&log));
        speaker.speak("warm up", &options()).await.unwrap();

        let slow = {
            let speaker = speaker.clone();
            // "slow" encodes to a string containing c2xvdw, which makes the fake script sleep.
            tokio::spawn(async move { speaker.speak("slow", &options()).await })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        let started = std::time::Instant::now();
        speaker.stop();
        let result = tokio::time::timeout(Duration::from_secs(3), slow).await.expect("stop must end the utterance").unwrap();
        assert!(matches!(result, Err(TtsError::Stopped)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(2));

        speaker.speak("after", &options()).await.unwrap();
        assert_eq!(lines(&log).iter().filter(|l| l.starts_with("pid:")).count(), 2, "a new process after stop");
    }

    #[tokio::test]
    async fn a_failure_reply_is_an_error_but_the_process_keeps_running() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        let speaker = fake(&log, "echo ready\nwhile IFS= read -r line; do echo err; done");
        let result = speaker.speak("hello", &options()).await;
        assert!(matches!(result, Err(TtsError::Failed(m)) if m.contains("could not speak")));
        assert!(speaker.speak("again", &options()).await.is_err());
        assert_eq!(lines(&log).iter().filter(|l| l.starts_with("pid:")).count(), 1);
    }

    #[tokio::test]
    async fn a_process_that_dies_is_reported_and_replaced_on_the_next_message() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        let speaker = fake(&log, "echo ready\nread -r line\nexit 3");
        assert!(speaker.speak("one", &options()).await.is_err());
        assert!(speaker.speak("two", &options()).await.is_err());
        assert_eq!(lines(&log).iter().filter(|l| l.starts_with("pid:")).count(), 2, "restarted for the second message");
    }

    #[tokio::test]
    async fn an_engine_that_never_gets_ready_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        let mut speaker = fake(&log, "echo 'Add-Type failed'\nexit 1");
        speaker.start_timeout = Duration::from_secs(2);
        let result = speaker.speak("hello", &options()).await;
        assert!(matches!(&result, Err(TtsError::Failed(m)) if m.contains("did not start")), "{result:?}");

        let missing = ScriptSpeaker::with_command(SpeakerCommand { program: "/definitely/not/here".into(), args: vec![] });
        assert!(matches!(missing.speak("x", &options()).await, Err(TtsError::Failed(m)) if m.contains("Could not start")));
    }

    #[tokio::test]
    async fn an_utterance_that_never_finishes_is_cut_off() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        let mut speaker = fake(&log, "echo ready\nwhile IFS= read -r line; do sleep 30; done");
        speaker.speak_timeout = Some(Duration::from_millis(400));
        let started = std::time::Instant::now();
        let result = speaker.speak("hello", &options()).await;
        assert!(matches!(result, Err(TtsError::Failed(m)) if m.contains("too long")));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn voice_lines_carry_a_name_and_a_language() {
        assert_eq!(parse_voice("Microsoft Andika|id-ID\r"), Some(VoiceInfo { name: "Microsoft Andika".into(), language: "id-ID".into() }));
        assert_eq!(parse_voice("Old Voice"), Some(VoiceInfo { name: "Old Voice".into(), language: String::new() }));
        assert_eq!(parse_voice("  |en-US"), None);
        assert_eq!(parse_voice(""), None);
    }

    fn speaker_in(script: &str, log: &Path) -> ScriptSpeaker {
        fake(log, script)
    }

    #[tokio::test]
    async fn the_modern_voices_are_used_first_and_the_classic_ones_take_over_if_they_cannot_start() {
        let dir = tempfile::tempdir().unwrap();
        let (good_log, bad_log) = (dir.path().join("good.txt"), dir.path().join("bad.txt"));
        let mut broken = speaker_in("echo 'type load failed'\nexit 1", &bad_log);
        broken.start_timeout = Duration::from_secs(2);

        // Modern works: the classic engine is never started.
        let engine = WindowsSpeech::from_parts(well_behaved(&good_log), well_behaved(&bad_log), true);
        engine.speak("hello", &options()).await.unwrap();
        assert!(lines(&bad_log).is_empty());
        assert!(engine.note().is_none());

        // Modern cannot start: classic speaks, the reason is noted, and modern is not retried every time.
        let classic_log = dir.path().join("classic.txt");
        let good = well_behaved(&classic_log);
        let engine = WindowsSpeech::from_parts(broken, good, true);
        engine.speak("hello", &options()).await.unwrap();
        engine.speak("again", &options()).await.unwrap();
        assert!(engine.note().unwrap().contains("older voices"));
        assert_eq!(engine.name(), "windows-classic");
        assert_eq!(lines(&classic_log).iter().filter(|l| !l.starts_with("pid:")).count(), 2, "classic spoke both");
    }

    #[tokio::test]
    async fn stopping_is_not_treated_as_a_broken_engine() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        let engine = Arc::new(WindowsSpeech::from_parts(well_behaved(&log), well_behaved(&dir.path().join("c.txt")), true));
        let speaking = {
            let engine = engine.clone();
            tokio::spawn(async move { engine.speak("slow", &options()).await })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        engine.stop();
        assert!(matches!(speaking.await.unwrap(), Err(TtsError::Stopped)));
        assert!(engine.note().is_none(), "a stop must not switch engines");
    }

    #[test]
    fn the_powershell_command_is_encoded_and_the_windows_engine_is_only_available_on_windows() {
        let c = SpeakerCommand::powershell("Write-Output 'é'");
        assert_eq!(c.program, "powershell.exe");
        assert_eq!(&c.args[..3], &["-NoProfile", "-NonInteractive", "-EncodedCommand"]);
        let decoded = B64.decode(&c.args[3]).unwrap();
        let text: Vec<u16> = decoded.chunks(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(String::from_utf16(&text).unwrap(), "Write-Output 'é'");
        assert_eq!(WindowsSpeech::new().available(), cfg!(windows));
        for script in [SPEAKER_SCRIPT, MODERN_SCRIPT] {
            assert!(!script.contains("Invoke-Expression") && !script.contains("iex "), "scripts never evaluate text");
        }
    }
}
