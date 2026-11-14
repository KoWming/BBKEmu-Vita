//! Per-title, per-model saves. Writes replace one file only after syncing a
//! complete temporary file. Legacy v0.30 envelopes cannot supply a reliable
//! partial machine snapshot. Legacy files are left untouched: v0.30 SRAM
//! captured the wrong backing sector and its state omitted critical registers.
use std::{fs, io::{self, Read, Write}, path::{Path, PathBuf}};

const MAGIC: &[u8; 6] = b"BBKSV1";

pub(crate) fn encode_save(game: &str, payload: &[u8]) -> Vec<u8> {
    let name = game.as_bytes();
    let mut out = Vec::with_capacity(10 + name.len() + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(name.len() as u32).to_le_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(payload);
    out
}

pub(crate) fn decode_save(bytes: &[u8]) -> Option<(&str, &[u8])> {
    if bytes.len() < 10 || &bytes[..6] != MAGIC { return None; }
    let len = u32::from_le_bytes(bytes[6..10].try_into().ok()?) as usize;
    let end = 10usize.checked_add(len)?;
    Some((std::str::from_utf8(bytes.get(10..end)?).ok()?, bytes.get(end..)?))
}

// Stable across builds (unlike DefaultHasher). The full path in the envelope
// is checked as well, so an accidental hash collision cannot load foreign data.
fn save_stem(game: &str, model: &str) -> String {
    let hash = game.as_bytes().iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3));
    format!("{hash:016x}-{model}")
}

pub(crate) fn save_path(root: &Path, game: &str, model: &str, snapshot: bool) -> PathBuf {
    let ext = if snapshot { "state" } else { "sram" };
    root.join(format!("{}.{ext}", save_stem(game, model)))
}

/// Path of one snapshot file.
///
/// `None` is the automatic slot the frontend writes when a game ends: it keeps
/// the historical `.state` name so saves written before the save menu existed
/// still resume. `Some(1..=3)` are the manual slots; each is its own file so
/// saving into one slot can never disturb another.
fn snapshot_path(root: &Path, game: &str, model: &str, slot: Option<u8>) -> PathBuf {
    match slot {
        None => save_path(root, game, model, true),
        Some(n) => root.join(format!("{}.state{n}", save_stem(game, model))),
    }
}

/// Bounds for the two payload kinds, applied before allocating from a file's
/// reported length.
const SRAM_LIMIT: u64 = 64 * 1024;
const SNAPSHOT_LIMIT: u64 = 4 * 1024 * 1024;

fn read_owned(path: PathBuf, game: &str, limit: u64) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit { return None; }
    let (owner, payload) = decode_save(&bytes)?;
    (owner == game && !payload.is_empty()).then(|| payload.to_vec())
}

fn write_owned(path: PathBuf, game: &str, payload: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    atomic_write(&path, &encode_save(game, payload))
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // Single producer (the UI thread), same filesystem for atomic rename.
    let tmp = path.with_extension("tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)
}

pub(crate) fn read_save(root: &Path, game: &str, model: &str, snapshot: bool) -> Option<Vec<u8>> {
    let limit = if snapshot { SNAPSHOT_LIMIT } else { SRAM_LIMIT };
    read_owned(save_path(root, game, model, snapshot), game, limit)
}

pub(crate) fn write_save(root: &Path, game: &str, model: &str, snapshot: bool, payload: &[u8]) -> io::Result<()> {
    write_owned(save_path(root, game, model, snapshot), game, payload)
}

/// Read one manual save slot (`None` would be the automatic slot).
pub(crate) fn read_snapshot(root: &Path, game: &str, model: &str, slot: Option<u8>) -> Option<Vec<u8>> {
    read_owned(snapshot_path(root, game, model, slot), game, SNAPSHOT_LIMIT)
}

/// Write one manual save slot.
pub(crate) fn write_snapshot(root: &Path, game: &str, model: &str, slot: Option<u8>, payload: &[u8]) -> io::Result<()> {
    write_owned(snapshot_path(root, game, model, slot), game, payload)
}

/// Which save files one title owns: the battery-backed SRAM, the automatic
/// snapshot written when a game ends, and the three manual slots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SaveSlots {
    pub battery: bool,
    pub auto: bool,
    pub manual: [bool; 3],
}

impl SaveSlots {
    /// Any file at all - what the list badge asks.
    pub(crate) fn any(&self) -> bool {
        self.battery || self.auto || self.manual.iter().any(|filled| *filled)
    }
}

/// Cheap probe: stats the files instead of reading them. The list badge runs
/// it for every row on screen, and decoding whole snapshots to answer it would
/// mean megabytes of ux0 traffic per menu frame.
pub(crate) fn save_slots(root: &Path, game: &str, model: &str) -> SaveSlots {
    SaveSlots {
        battery: save_path(root, game, model, false).is_file(),
        auto: snapshot_path(root, game, model, None).is_file(),
        manual: [1u8, 2, 3].map(|slot| snapshot_path(root, game, model, Some(slot)).is_file()),
    }
}

pub(crate) fn save_exists(root: &Path, game: &str, model: &str) -> bool {
    save_slots(root, game, model).any()
}

/// Envelope size of a slot, shown by the save menu. `None` when nothing has
/// been written there yet.
pub(crate) fn snapshot_size(root: &Path, game: &str, model: &str, slot: Option<u8>) -> Option<u64> {
    let meta = fs::metadata(snapshot_path(root, game, model, slot)).ok()?;
    meta.is_file().then_some(meta.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ID: AtomicUsize = AtomicUsize::new(0);
    pub(crate) struct TempDir(pub PathBuf);
    impl TempDir {
        pub(crate) fn new() -> Self {
            let path = std::env::temp_dir().join(format!("bbk-audit-{}-{}", std::process::id(), ID.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir_all(&path).unwrap(); Self(path)
        }
    }
    impl Drop for TempDir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    #[test]
    fn alternating_titles_and_models_keeps_independent_progress() {
        let dir = TempDir::new();
        for snapshot in [false, true] {
            write_save(&dir.0, "七剑.gam", "a4980", snapshot, b"A").unwrap();
            write_save(&dir.0, "五子棋.gam", "a4980", snapshot, b"B").unwrap();
            write_save(&dir.0, "七剑.gam", "a4988", snapshot, b"C").unwrap();
            assert_eq!(read_save(&dir.0, "七剑.gam", "a4980", snapshot).unwrap(), b"A");
            assert_eq!(read_save(&dir.0, "五子棋.gam", "a4980", snapshot).unwrap(), b"B");
            assert_eq!(read_save(&dir.0, "七剑.gam", "a4988", snapshot).unwrap(), b"C");
        }
    }
    /// The details card names the slots, so each file must be reported
    /// separately - and a title that only owns an SRAM file still counts.
    #[test]
    fn save_slots_report_each_file_separately() {
        let dir = TempDir::new();
        assert_eq!(save_slots(&dir.0, "A.gam", "a4980"), SaveSlots::default());
        assert!(!save_exists(&dir.0, "A.gam", "a4980"));

        write_save(&dir.0, "A.gam", "a4980", false, b"sram").unwrap();
        let battery_only = save_slots(&dir.0, "A.gam", "a4980");
        assert_eq!(battery_only, SaveSlots { battery: true, auto: false, manual: [false; 3] });

        write_snapshot(&dir.0, "A.gam", "a4980", Some(2), b"slot two").unwrap();
        let with_slot = save_slots(&dir.0, "A.gam", "a4980");
        assert!(with_slot.auto == false && with_slot.manual == [false, true, false]);
        assert!(with_slot.any());
        assert!(save_exists(&dir.0, "A.gam", "a4980"));
    }

    /// The list badge asks "any save at all", which includes the manual
    /// slots: a title saved only into slot 2 must still be marked.
    #[test]
    fn save_exists_counts_battery_auto_and_manual_saves() {
        let dir = TempDir::new();
        assert!(!save_exists(&dir.0, "A.gam", "a4980"));
        write_save(&dir.0, "A.gam", "a4980", false, b"sram").unwrap();
        assert!(save_exists(&dir.0, "A.gam", "a4980"));
        assert!(!save_exists(&dir.0, "B.gam", "a4980"), "badges are per title");
        let other = TempDir::new();
        write_snapshot(&other.0, "C.gam", "a4980", Some(2), b"slot").unwrap();
        assert!(save_exists(&other.0, "C.gam", "a4980"));
        assert!(!save_exists(&other.0, "C.gam", "a4988"), "and per model");
    }

    #[test]
    fn soft_exit_tombstone_replaces_stale_snapshot() {
        let dir = TempDir::new();
        write_save(&dir.0, "A.gam", "a4980", true, b"old snapshot").unwrap();
        write_save(&dir.0, "A.gam", "a4980", true, b"").unwrap();
        assert!(read_save(&dir.0, "A.gam", "a4980", true).is_none());
    }
    #[test]
    fn legacy_incomplete_state_and_wrong_sector_sram_are_never_imported() {
        let dir = TempDir::new();
        fs::write(dir.0.join("sram.bin"), encode_save("A.gam", &vec![7; 0x8000])).unwrap();
        fs::write(dir.0.join("state.bin"), encode_save("A.gam", b"partial state")).unwrap();
        assert!(read_save(&dir.0, "A.gam", "a4980", false).is_none());
        assert!(read_save(&dir.0, "B.gam", "a4980", false).is_none());
        assert!(read_save(&dir.0, "A.gam", "a4980", true).is_none());
        fs::write(dir.0.join("sram.bin"), b"unidentified raw legacy data").unwrap();
        assert!(read_save(&dir.0, "A.gam", "a4980", false).is_none());
    }
    #[test]
    fn malformed_and_foreign_envelopes_do_not_load() {
        let dir = TempDir::new();
        let path = save_path(&dir.0, "A.gam", "a4980", true);
        fs::write(&path, encode_save("B.gam", b"foreign")).unwrap();
        assert!(read_save(&dir.0, "A.gam", "a4980", true).is_none());
        let good = encode_save("中文.gam", b"state");
        for end in 0..10 + "中文.gam".len() { assert!(decode_save(&good[..end]).is_none()); }
        assert_eq!(decode_save(&good).unwrap(), ("中文.gam", &b"state"[..]));
    }
    #[test]
    fn manual_slots_are_independent_of_each_other_and_of_the_auto_slot() {
        let dir = TempDir::new();
        write_snapshot(&dir.0, "A.gam", "a4980", Some(1), b"one").unwrap();
        write_snapshot(&dir.0, "A.gam", "a4980", Some(3), b"three").unwrap();
        write_save(&dir.0, "A.gam", "a4980", true, b"auto").unwrap();
        assert_eq!(read_snapshot(&dir.0, "A.gam", "a4980", Some(1)).unwrap(), b"one");
        assert_eq!(read_snapshot(&dir.0, "A.gam", "a4980", Some(2)), None);
        assert_eq!(read_snapshot(&dir.0, "A.gam", "a4980", Some(3)).unwrap(), b"three");
        assert_eq!(read_save(&dir.0, "A.gam", "a4980", true).unwrap(), b"auto");
        // Overwriting one slot must not touch another slot or the auto save.
        write_snapshot(&dir.0, "A.gam", "a4980", Some(1), b"one again").unwrap();
        assert_eq!(read_snapshot(&dir.0, "A.gam", "a4980", Some(3)).unwrap(), b"three");
        assert_eq!(read_save(&dir.0, "A.gam", "a4980", true).unwrap(), b"auto");
        // Size lookups drive the save page: empty vs written.
        assert_eq!(snapshot_size(&dir.0, "A.gam", "a4980", Some(2)), None);
        assert!(snapshot_size(&dir.0, "A.gam", "a4980", Some(1)).unwrap() > 0);
    }

    #[test]
    fn slots_are_scoped_to_the_game_and_model_that_wrote_them() {
        let dir = TempDir::new();
        write_snapshot(&dir.0, "A.gam", "a4980", Some(1), b"a").unwrap();
        assert_eq!(read_snapshot(&dir.0, "B.gam", "a4980", Some(1)), None);
        assert_eq!(read_snapshot(&dir.0, "A.gam", "a4988", Some(1)), None);
    }

    #[test]
    fn failed_atomic_replace_leaves_previous_save_intact() {
        let dir = TempDir::new();
        let path = dir.0.join("saved.state");
        atomic_write(&path, b"valid").unwrap();
        fs::create_dir(path.with_extension("tmp")).unwrap();
        assert!(atomic_write(&path, b"new").is_err());
        assert_eq!(fs::read(path).unwrap(), b"valid");
    }
}
