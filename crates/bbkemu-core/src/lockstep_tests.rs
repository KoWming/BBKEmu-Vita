//! Whole-game lockstep: the hand-written core against the reference `mos6502`.
//!
//! Two emulators load the same ROMs and game and receive identical input:
//! Enter presses while booting, then hold-to-move direction keys re-sent every
//! seven frames. One of them steps every instruction through the reference
//! core (its `Memory` is swapped in for that one instruction, so timers,
//! interrupts, HLE and the picture-compat view are shared code).
//!
//! Both keep a running hash of all registers and the cycle counter after
//! every instruction. The hash and all of RAM must agree at the end of every
//! frame, which pins any divergence to the frame it happened in.

use super::*;
use crate::input::BbkKey;

const DEFAULT_GAMES: &str = "tmp/bbk_game";
const DEFAULT_ROMS: &str = "system/bbkemu/a4980";
const FRAMES: u32 = 3600;

fn machine(game: &[u8], rom8: &[u8], rome: &[u8], reference: bool) -> Emulator {
    let mut emu = Emulator::new(&MODEL_4980);
    if reference {
        emu.reference_cpu = Some(Box::new(mos6502::cpu::CPU::new(
            Memory::new(),
            mos6502::instruction::Nmos6502,
        )));
    }
    emu.set_fast_step(true);
    emu.load_rom_8(rom8);
    emu.load_rom_e(rome);
    emu.load_gam(game).expect("load game");
    emu.start();
    emu
}

/// Input script: boot through the menus, then walk in all four directions.
fn drive(emu: &mut Emulator, frame: u32) {
    const DIRS: [BbkKey; 4] = [BbkKey::Right, BbkKey::Down, BbkKey::Left, BbkKey::Up];
    if frame < 1200 {
        match frame % 120 {
            60 => emu.key_down(BbkKey::Enter),
            64 => emu.key_up(),
            _ => {}
        }
    } else {
        let phase = (frame - 1200) / 300;
        let within = (frame - 1200) % 300;
        if within < 240 {
            if within % 7 == 0 {
                emu.key_down(DIRS[phase as usize % 4]);
            }
        } else if within == 240 {
            emu.key_up();
        } else if within == 270 {
            emu.key_down(BbkKey::Enter);
        } else if within == 274 {
            emu.key_up();
        }
    }
}

#[test]
fn real_games_run_identically_on_both_cores() {
    let roms_dir = std::env::var("BBK_ROM_DIR").unwrap_or_else(|_| DEFAULT_ROMS.to_string());
    let games_dir = std::env::var("BBK_GAME_DIR").unwrap_or_else(|_| DEFAULT_GAMES.to_string());
    let (Ok(rom8), Ok(rome)) = (
        std::fs::read(format!("{roms_dir}/8.BIN")),
        std::fs::read(format!("{roms_dir}/E.BIN")),
    ) else {
        eprintln!("lockstep: firmware not present, skipped");
        return;
    };
    let mut total = 0u64;
    let mut games = 0;
    for name in ["七剑.gam", "魔塔.gam", "伏魔记.gam", "五子棋.gam"] {
        let Ok(game) = std::fs::read(format!("{games_dir}/{name}")) else {
            eprintln!("lockstep: {name} not present, skipped");
            continue;
        };
        let mut new = machine(&game, &rom8, &rome, false);
        let mut old = machine(&game, &rom8, &rome, true);
        assert_eq!(new.trace_hash, old.trace_hash, "{name}: diverged during OS init");
        for frame in 0..FRAMES {
            drive(&mut new, frame);
            drive(&mut old, frame);
            new.run_frame();
            old.run_frame();
            assert_eq!(new.trace_steps, old.trace_steps, "{name}: instruction count differs by frame {frame}");
            assert_eq!(new.trace_hash, old.trace_hash, "{name}: register trace diverged in frame {frame}");
            assert!(new.cpu.memory().ram == old.cpu.memory().ram, "{name}: RAM differs after frame {frame}");
            assert!(new.cpu.memory().flash == old.cpu.memory().flash, "{name}: flash differs after frame {frame}");
            assert_eq!(new.is_running(), old.is_running(), "{name}: running state differs at frame {frame}");
            if !new.is_running() {
                break;
            }
        }
        eprintln!("lockstep: {name}: {} instructions identical over {FRAMES} frames", new.trace_steps);
        total += new.trace_steps;
        games += 1;
    }
    eprintln!("lockstep: {games} games, {total} instructions compared");
}
