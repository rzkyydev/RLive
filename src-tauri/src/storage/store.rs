//! Safe JSON configuration store.
//!
//! Guarantees:
//! - writes go to a temporary file, are flushed, then atomically renamed over the target;
//! - the previous file is backed up (throttled) before it is replaced, and always before a migration;
//! - unreadable, oversized or newer-schema files are moved to `config/corrupt/` (never deleted),
//!   then the newest valid backup is restored, or defaults are used;
//! - every such event is reported as a [`LoadNote`] so the UI can tell the user.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use super::{AppPaths, StorageError};

const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
const BACKUPS_KEPT: usize = 10;
const CORRUPT_KEPT: usize = 20;
const BACKUP_MIN_INTERVAL: Duration = Duration::from_secs(300);
const VERSION_KEY: &str = "schema_version";

/// A configuration file with a typed schema.
pub trait ConfigFile: Serialize + DeserializeOwned + Default + Clone + Send + Sync + 'static {
    const FILE_NAME: &'static str;
    const CURRENT_VERSION: u32;

    /// Upgrades raw JSON from `from_version` to `from_version + 1`.
    fn migrate_step(_value: &mut Value, _from_version: u32) -> Result<(), StorageError> {
        Ok(())
    }

    /// Clamps or repairs values in place and returns a human-readable note per repair.
    fn validate(&mut self) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    Created,
    Migrated,
    Recovered,
    Repaired,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LoadNote {
    pub file: String,
    pub kind: NoteKind,
    pub message: String,
}

pub struct ConfigStore<T: ConfigFile> {
    path: PathBuf,
    backup_dir: PathBuf,
    current: Mutex<T>,
    notes: Vec<LoadNote>,
}

struct Parsed<T> {
    value: T,
    from_version: u32,
    repairs: Vec<String>,
}

impl<T: ConfigFile> ConfigStore<T> {
    /// Loads the file, creating, migrating or recovering it as needed.
    pub fn open(paths: &AppPaths) -> Result<Self, StorageError> {
        let path = paths.config.join(T::FILE_NAME);
        let backup_dir = paths.backups.join(stem(T::FILE_NAME));
        let mut notes = Vec::new();
        let note = |kind: NoteKind, message: String| LoadNote { file: T::FILE_NAME.into(), kind, message };

        let (value, must_write) = if !path.exists() {
            notes.push(note(NoteKind::Created, "Created with default values".into()));
            (default_validated::<T>(), true)
        } else {
            let loaded = read_limited(&path).and_then(|bytes| parse::<T>(&bytes));
            match loaded {
                Ok(parsed) => {
                    let mut must_write = false;
                    if parsed.from_version < T::CURRENT_VERSION {
                        backup_existing(&path, &backup_dir, None)?;
                        notes.push(note(
                            NoteKind::Migrated,
                            format!("Upgraded from schema {} to {}", parsed.from_version, T::CURRENT_VERSION),
                        ));
                        must_write = true;
                    }
                    if !parsed.repairs.is_empty() {
                        notes.push(note(NoteKind::Repaired, parsed.repairs.join("; ")));
                        must_write = true;
                    }
                    (parsed.value, must_write)
                }
                Err(reason) => {
                    let kept = quarantine(&path, &paths.corrupt)?;
                    let kept_name = kept.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    match restore_from_backups::<T>(&backup_dir) {
                        Some((parsed, backup_name)) => {
                            notes.push(note(
                                NoteKind::Recovered,
                                format!("{reason}. Restored from backup {backup_name}; the original was kept as corrupt/{kept_name}"),
                            ));
                            (parsed.value, true)
                        }
                        None => {
                            notes.push(note(
                                NoteKind::Recovered,
                                format!("{reason}. No usable backup; reset to defaults. The original was kept as corrupt/{kept_name}"),
                            ));
                            (default_validated::<T>(), true)
                        }
                    }
                }
            }
        };

        if must_write {
            write_atomic(&path, &encode(&value)?)?;
        }
        Ok(Self { path, backup_dir, current: Mutex::new(value), notes })
    }

    pub fn get(&self) -> T {
        self.lock().clone()
    }

    /// Validates, backs up the previous file (throttled), writes atomically and swaps the
    /// in-memory value. On failure nothing changes. Returns the stored (possibly repaired) value.
    pub fn update(&self, mut new: T) -> Result<T, StorageError> {
        new.validate();
        let mut guard = self.lock();
        backup_existing(&self.path, &self.backup_dir, Some(BACKUP_MIN_INTERVAL))?;
        write_atomic(&self.path, &encode(&new)?)?;
        *guard = new.clone();
        Ok(new)
    }

    pub fn notes(&self) -> &[LoadNote] {
        &self.notes
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        // A poisoned lock only means another thread panicked mid-read/clone; the value is intact.
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn stem(file_name: &str) -> &str {
    file_name.strip_suffix(".json").unwrap_or(file_name)
}

fn default_validated<T: ConfigFile>() -> T {
    let mut value = T::default();
    value.validate();
    value
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn read_limited(path: &Path) -> Result<Vec<u8>, StorageError> {
    let meta = fs::metadata(path).map_err(StorageError::io("read", path))?;
    if meta.len() > MAX_CONFIG_BYTES {
        return Err(StorageError::Corrupt(format!("File is larger than {} MB", MAX_CONFIG_BYTES / 1024 / 1024)));
    }
    fs::read(path).map_err(StorageError::io("read", path))
}

fn parse<T: ConfigFile>(bytes: &[u8]) -> Result<Parsed<T>, StorageError> {
    let mut raw: Value = serde_json::from_slice(bytes).map_err(|e| StorageError::Corrupt(format!("Invalid JSON ({e})")))?;
    let from_version = {
        let obj = raw
            .as_object()
            .ok_or_else(|| StorageError::Corrupt("Top level must be a JSON object".into()))?;
        match obj.get(VERSION_KEY) {
            None => 1,
            Some(v) => v
                .as_u64()
                .filter(|v| (1..=u64::from(u32::MAX)).contains(v))
                .ok_or_else(|| StorageError::Corrupt("Invalid schema_version".into()))? as u32,
        }
    };
    if from_version > T::CURRENT_VERSION {
        return Err(StorageError::NewerVersion { found: from_version, supported: T::CURRENT_VERSION });
    }
    for version in from_version..T::CURRENT_VERSION {
        T::migrate_step(&mut raw, version)?;
    }
    if let Some(obj) = raw.as_object_mut() {
        obj.remove(VERSION_KEY);
    }
    let mut value: T = serde_json::from_value(raw).map_err(|e| StorageError::Corrupt(format!("Unexpected structure ({e})")))?;
    let repairs = value.validate();
    Ok(Parsed { value, from_version, repairs })
}

fn encode<T: ConfigFile>(value: &T) -> Result<Vec<u8>, StorageError> {
    let mut json = serde_json::to_value(value).map_err(|e| StorageError::Encode(e.to_string()))?;
    json.as_object_mut()
        .ok_or_else(|| StorageError::Encode("configuration must serialise to an object".into()))?
        .insert(VERSION_KEY.into(), T::CURRENT_VERSION.into());
    let mut bytes = serde_json::to_vec_pretty(&json).map_err(|e| StorageError::Encode(e.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Temp file in the same directory -> flush to disk -> rename over the target.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    let tmp = path.with_extension("json.tmp");
    let write = || -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&tmp);
        return Err(StorageError::io("write", &tmp)(e));
    }
    rename_with_retry(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        StorageError::io("replace", path)(e)
    })
}

/// Windows can briefly refuse to replace a file that antivirus or an indexer has open.
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for attempt in 0..5u64 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(40 * (attempt + 1)));
            }
        }
    }
    Err(last.expect("loop runs at least once"))
}

/// Backup file names sort chronologically, newest last.
fn list_files_sorted(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    files.sort();
    files
}

fn prune(dir: &Path, keep: usize) {
    let files = list_files_sorted(dir);
    let excess = files.len().saturating_sub(keep);
    for old in files.into_iter().take(excess) {
        let _ = fs::remove_file(old);
    }
}

fn backup_existing(path: &Path, backup_dir: &Path, min_interval: Option<Duration>) -> Result<(), StorageError> {
    if !path.exists() {
        return Ok(());
    }
    fs::create_dir_all(backup_dir).map_err(StorageError::io("create directory", backup_dir))?;
    if let Some(min) = min_interval {
        let newest_age = list_files_sorted(backup_dir)
            .last()
            .and_then(|p| fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok());
        if newest_age.is_some_and(|age| age < min) {
            return Ok(());
        }
    }
    let name = format!("{}-{:016}.json", stem(&file_name(path)), now_ms());
    let target = backup_dir.join(name);
    fs::copy(path, &target).map_err(StorageError::io("back up to", &target))?;
    prune(backup_dir, BACKUPS_KEPT);
    Ok(())
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Moves an unusable file out of the way, keeping it for inspection.
fn quarantine(path: &Path, corrupt_dir: &Path) -> Result<PathBuf, StorageError> {
    fs::create_dir_all(corrupt_dir).map_err(StorageError::io("create directory", corrupt_dir))?;
    let target = corrupt_dir.join(format!("{}-{:016}.json", stem(&file_name(path)), now_ms()));
    if fs::rename(path, &target).is_err() {
        fs::copy(path, &target).map_err(StorageError::io("preserve", &target))?;
        fs::remove_file(path).map_err(StorageError::io("remove", path))?;
    }
    prune(corrupt_dir, CORRUPT_KEPT);
    Ok(target)
}

fn restore_from_backups<T: ConfigFile>(backup_dir: &Path) -> Option<(Parsed<T>, String)> {
    list_files_sorted(backup_dir).into_iter().rev().find_map(|candidate| {
        let parsed = read_limited(&candidate).and_then(|b| parse::<T>(&b)).ok()?;
        Some((parsed, file_name(&candidate)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Cfg {
        name: String,
        volume: u32,
    }

    impl ConfigFile for Cfg {
        const FILE_NAME: &'static str = "test.json";
        const CURRENT_VERSION: u32 = 2;

        fn migrate_step(value: &mut Value, from: u32) -> Result<(), StorageError> {
            if from == 1 {
                if let Some(obj) = value.as_object_mut() {
                    if let Some(old) = obj.remove("title") {
                        obj.insert("name".into(), old);
                    }
                }
            }
            Ok(())
        }

        fn validate(&mut self) -> Vec<String> {
            if self.volume > 100 {
                self.volume = 100;
                vec!["volume clamped".into()]
            } else {
                Vec::new()
            }
        }
    }

    fn setup() -> (tempfile::TempDir, AppPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        (dir, paths)
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn creates_default_file_when_missing() {
        let (_d, paths) = setup();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.get(), Cfg::default());
        assert_eq!(store.notes()[0].kind, NoteKind::Created);
        assert_eq!(read_json(store.path())["schema_version"], 2);
    }

    #[test]
    fn update_persists_and_survives_reopen_without_leaving_temp_files() {
        let (_d, paths) = setup();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        let saved = store.update(Cfg { name: "a".into(), volume: 500 }).unwrap();
        assert_eq!(saved.volume, 100);
        let reopened = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(reopened.get(), Cfg { name: "a".into(), volume: 100 });
        assert!(reopened.notes().is_empty());
        assert!(!paths.config.join("test.json.tmp").exists());
    }

    #[test]
    fn backups_are_throttled_and_pruned() {
        let (_d, paths) = setup();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        for i in 0..5 {
            store.update(Cfg { name: format!("v{i}"), volume: 1 }).unwrap();
        }
        assert_eq!(list_files_sorted(&paths.backups.join("test")).len(), 1);
        let dir = paths.backups.join("test");
        for i in 0..15 {
            fs::write(dir.join(format!("test-{i:016}.json")), "{}").unwrap();
        }
        prune(&dir, BACKUPS_KEPT);
        assert_eq!(list_files_sorted(&dir).len(), BACKUPS_KEPT);
    }

    #[test]
    fn migrates_old_schema_and_backs_up_first() {
        let (_d, paths) = setup();
        let path = paths.config.join("test.json");
        fs::write(&path, r#"{"schema_version":1,"title":"old","volume":7}"#).unwrap();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.get(), Cfg { name: "old".into(), volume: 7 });
        assert_eq!(store.notes()[0].kind, NoteKind::Migrated);
        assert_eq!(read_json(&path)["schema_version"], 2);
        let backups = list_files_sorted(&paths.backups.join("test"));
        assert_eq!(backups.len(), 1);
        assert_eq!(read_json(&backups[0])["title"], "old");
    }

    #[test]
    fn missing_schema_version_is_treated_as_v1() {
        let (_d, paths) = setup();
        fs::write(paths.config.join("test.json"), r#"{"title":"hand edited"}"#).unwrap();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.get().name, "hand edited");
    }

    #[test]
    fn corrupt_file_is_quarantined_and_restored_from_backup() {
        let (_d, paths) = setup();
        let dir = paths.backups.join("test");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("test-0000000000000001.json"), r#"{"schema_version":2,"name":"older","volume":1}"#).unwrap();
        fs::write(dir.join("test-0000000000000002.json"), r#"{"schema_version":2,"name":"newest","volume":2}"#).unwrap();
        fs::write(paths.config.join("test.json"), "{ not json").unwrap();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.get().name, "newest");
        assert_eq!(store.notes()[0].kind, NoteKind::Recovered);
        let kept = list_files_sorted(&paths.corrupt);
        assert_eq!(kept.len(), 1);
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), "{ not json");
        assert_eq!(read_json(store.path())["name"], "newest");
    }

    #[test]
    fn corrupt_file_without_backup_falls_back_to_defaults() {
        let (_d, paths) = setup();
        fs::write(paths.config.join("test.json"), r#"{"volume":"loud"}"#).unwrap();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.get(), Cfg::default());
        assert!(store.notes()[0].message.contains("reset to defaults"));
        assert_eq!(list_files_sorted(&paths.corrupt).len(), 1);
    }

    #[test]
    fn newer_schema_is_preserved_not_silently_overwritten() {
        let (_d, paths) = setup();
        let original = r#"{"schema_version":9,"name":"from the future"}"#;
        fs::write(paths.config.join("test.json"), original).unwrap();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.get(), Cfg::default());
        assert!(store.notes()[0].message.contains("newer version"));
        let kept = list_files_sorted(&paths.corrupt);
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), original);
    }

    #[test]
    fn invalid_values_are_repaired_and_persisted_on_load() {
        let (_d, paths) = setup();
        fs::write(paths.config.join("test.json"), r#"{"schema_version":2,"volume":900}"#).unwrap();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.get().volume, 100);
        assert_eq!(store.notes()[0].kind, NoteKind::Repaired);
        assert_eq!(read_json(store.path())["volume"], 100);
    }

    #[test]
    fn oversized_file_is_treated_as_corrupt() {
        let (_d, paths) = setup();
        fs::write(paths.config.join("test.json"), vec![b' '; (MAX_CONFIG_BYTES + 1) as usize]).unwrap();
        let store = ConfigStore::<Cfg>::open(&paths).unwrap();
        assert_eq!(store.notes()[0].kind, NoteKind::Recovered);
    }
}
