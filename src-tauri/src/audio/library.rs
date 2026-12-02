//! Validating and importing sound files. No audio device is needed for any of this.

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rodio::Source;

use super::player::AudioError;
use crate::core::text::clean_text;
use crate::storage::files::SoundEntry;

pub const ALLOWED_EXTENSIONS: [&str; 4] = ["wav", "mp3", "ogg", "flac"];
pub const MAX_SOUND_BYTES: u64 = 25 * 1024 * 1024;

pub struct SoundInfo {
    pub duration_ms: Option<u64>,
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase())
}

/// Checks extension, size, and that the file really decodes. Reads only the header.
pub fn probe(path: &Path) -> Result<SoundInfo, AudioError> {
    let ext = extension_of(path).filter(|e| ALLOWED_EXTENSIONS.contains(&e.as_str()));
    if ext.is_none() {
        return Err(AudioError::Unsupported(format!("Use a {} file.", ALLOWED_EXTENSIONS.join(", ").to_uppercase())));
    }
    let meta = fs::metadata(path).map_err(|e| AudioError::Io(format!("Cannot read the file: {e}")))?;
    if !meta.is_file() {
        return Err(AudioError::Io("That is not a file.".into()));
    }
    if meta.len() > MAX_SOUND_BYTES {
        return Err(AudioError::Unsupported(format!("The file is larger than {} MB.", MAX_SOUND_BYTES / 1024 / 1024)));
    }
    let file = fs::File::open(path).map_err(|e| AudioError::Io(format!("Cannot open the file: {e}")))?;
    let decoder = rodio::Decoder::new(BufReader::new(file))
        .map_err(|e| AudioError::Decode(format!("This is not a playable audio file ({e}).")))?;
    Ok(SoundInfo { duration_ms: decoder.total_duration().map(|d| d.as_millis() as u64) })
}

/// A bare file name: no separators, no `..`, an allowed extension.
pub fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.contains(['/', '\\', ':', '\0'])
        && !name.starts_with('.')
        && !name.contains("..")
        && extension_of(Path::new(name)).is_some_and(|e| ALLOWED_EXTENSIONS.contains(&e.as_str()))
}

fn new_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("snd-{ms:x}-{:x}", SEQ.fetch_add(1, Ordering::Relaxed))
}

fn sanitize_stem(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(40)
        .collect();
    if cleaned.trim_matches('_').is_empty() {
        "sound".into()
    } else {
        cleaned
    }
}

/// Copies `source` into `sounds_dir` under a generated, sanitised name and returns the entry.
/// The original file is never modified.
pub fn import(source: &Path, sounds_dir: &Path) -> Result<SoundEntry, AudioError> {
    let info = probe(source)?;
    let ext = extension_of(source).unwrap_or_default();
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("sound");
    let id = new_id();
    let file = format!("{id}-{}.{ext}", sanitize_stem(stem));
    debug_assert!(is_safe_file_name(&file));

    fs::create_dir_all(sounds_dir).map_err(|e| AudioError::Io(format!("Cannot create the sounds folder: {e}")))?;
    let target: PathBuf = sounds_dir.join(&file);
    fs::copy(source, &target).map_err(|e| AudioError::Io(format!("Cannot copy the file: {e}")))?;

    let mut name = clean_text(stem, 60);
    if name.is_empty() {
        name = "Sound".into();
    }
    Ok(SoundEntry { id, name, file, volume: 100, duration_ms: info.duration_ms })
}

#[cfg(test)]
pub(crate) fn test_wav(millis: u32) -> Vec<u8> {
    // 16-bit mono PCM at 8 kHz, silence.
    let samples = 8 * millis;
    let data_len = samples * 2;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&8000u32.to_le_bytes());
    out.extend_from_slice(&16000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend(std::iter::repeat_n(0u8, data_len as usize));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_file_names() {
        assert!(is_safe_file_name("snd-1-a.wav"));
        assert!(is_safe_file_name("Beep.MP3"));
        for bad in ["", "../x.wav", "a/b.wav", "a\\b.wav", "..wav", ".hidden.wav", "x.exe", "c:evil.wav", "noext"] {
            assert!(!is_safe_file_name(bad), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn probe_accepts_a_real_wav_and_reports_its_duration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("beep.wav");
        fs::write(&path, test_wav(250)).unwrap();
        let info = probe(&path).unwrap();
        let ms = info.duration_ms.expect("wav has a known duration");
        assert!((240..=260).contains(&ms), "duration was {ms} ms");
    }

    #[test]
    fn probe_rejects_wrong_extension_garbage_missing_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let txt = dir.path().join("a.txt");
        fs::write(&txt, "hello").unwrap();
        assert!(matches!(probe(&txt), Err(AudioError::Unsupported(_))));

        let fake = dir.path().join("fake.wav");
        fs::write(&fake, "this is not audio at all, just text pretending").unwrap();
        assert!(matches!(probe(&fake), Err(AudioError::Decode(_))));

        assert!(matches!(probe(&dir.path().join("missing.wav")), Err(AudioError::Io(_))));

        let big = dir.path().join("big.wav");
        fs::File::create(&big).unwrap().set_len(MAX_SOUND_BYTES + 1).unwrap();
        assert!(matches!(probe(&big), Err(AudioError::Unsupported(_))));
    }

    #[test]
    fn import_copies_under_a_sanitised_generated_name() {
        let dir = tempfile::tempdir().unwrap();
        let src_ok = dir.path().join("my evil name!.wav");
        fs::write(&src_ok, test_wav(100)).unwrap();
        let dest = dir.path().join("sounds");
        let entry = import(&src_ok, &dest).unwrap();
        assert!(is_safe_file_name(&entry.file), "{}", entry.file);
        assert!(dest.join(&entry.file).is_file());
        assert!(src_ok.is_file(), "the original must stay untouched");
        assert_eq!(entry.name, "my evil name!");
        assert_eq!(entry.volume, 100);
        let second = import(&src_ok, &dest).unwrap();
        assert_ne!(entry.id, second.id);
    }
}
