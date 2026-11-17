//! Long-run stability: keep a game idle for a long stretch of emulated time and
//! assert the emulator never decides the game ended.
//!
//! This guards two machine-level behaviours that only show up minutes in:
//!
//! * the OS idle countdown at RAM 0x2028, which would otherwise reach zero and
//!   ask the machine to power off (surfaced as "the game exited");
//! * the minute alarm at RAM 0x230, which the OS arms for every following
//!   minute and which used to run the same shutdown path.
//!
//! Needs the real assets, so it is marked `#[ignore]`:
//!
//! ```text
//! cargo test -p bbkemu-core --release --test long_run -- --ignored --nocapture
//! ```
//!
//! Override the game with `BBK_GAME` (a .gam path) and the directories with
//! `BBK_GAME_DIR` / `BBK_ROM_DIR`, like the smoke test.

use std::path::{Path, PathBuf};

use bbkemu_core::emulator::Emulator;

/// 5 minutes of emulated time is enough to cross the old four-minute shutdown;
/// 20 minutes also crosses many minute-alarm matches.
const FRAMES: u64 = 72_000;

const DEFAULT_GAME: &str = "魔塔.gam";

fn game_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("BBK_GAME_DIR") {
        let p = PathBuf::from(dir);
        return p.is_dir().then_some(p);
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let candidate = manifest
        .parent()
        .and_then(|p| p.parent())
        .map(|root| root.join("tmp").join("bbk_game"));
    candidate.filter(|p| p.is_dir())
}

fn rom_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("BBK_ROM_DIR") {
        let p = PathBuf::from(dir);
        return p.is_dir().then_some(p);
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().and_then(|p| p.parent())?;
    let candidate = root.join("tmp").join("roms").join("bbkemu").join("a4980");
    candidate.is_dir().then_some(candidate)
}

fn game_path(dir: &Path) -> PathBuf {
    if let Ok(path) = std::env::var("BBK_GAME") {
        return PathBuf::from(path);
    }
    dir.join(DEFAULT_GAME)
}

#[test]
#[ignore = "needs the BBK game and ROM assets"]
fn a_game_left_idle_keeps_running() {
    let (Some(games), Some(roms)) = (game_dir(), rom_dir()) else {
        eprintln!("skipping: no game/ROM assets found");
        return;
    };
    let game = game_path(&games);
    let gam = std::fs::read(&game).expect("read .gam");
    let rom8 = std::fs::read(roms.join("8.BIN")).ok();
    let rome = std::fs::read(roms.join("E.BIN")).expect("read E.BIN");

    let mut emu = Emulator::new_default();
    if let Some(rom8) = rom8 {
        emu.load_rom_8(&rom8);
    }
    emu.load_rom_e(&rome);
    emu.load_gam(&gam).expect("load .gam");
    emu.start();

    for frame in 0..FRAMES {
        emu.run_frame();
        assert!(
            emu.is_running(),
            "{} exited at frame {frame} (pc=0x{:04X})",
            game.display(),
            emu.save_state().cpu.pc
        );
    }
    eprintln!("{} stayed up for {FRAMES} frames", game.display());
}
