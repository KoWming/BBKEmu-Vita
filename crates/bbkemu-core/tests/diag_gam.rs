//! Diagnostic harness for a single .gam: dumps the GAM header, the CPU state
//! and an ASCII rendering of the 159x96 LCD so a wrong picture can be told
//! apart from a wrong *decode*.
//!
//! ```text
//! BBK_GAME=.../七剑.gam BBK_ROM_DIR=.../4980 BBK_FRAMES=600 \
//!   cargo test -p bbkemu-core --test diag_gam -- --ignored --nocapture
//! ```

use std::path::PathBuf;

use bbkemu_core::emulator::Emulator;
use bbkemu_core::model::{detect_model, from_id, MODEL_4980};

fn lcd_ascii(buf: &[bool; 159 * 96]) -> String {
    let mut out = String::with_capacity((159 + 1) * 96);
    for y in 0..96 {
        for x in 0..159 {
            out.push(if buf[y * 159 + x] { '#' } else { '.' });
        }
        out.push('\n');
    }
    out
}

#[test]
#[ignore = "manual diagnostic (set BBK_GAME / BBK_ROM_DIR)"]
fn dump_game() {
    let game = PathBuf::from(std::env::var("BBK_GAME").expect("BBK_GAME"));
    let rom_dir = PathBuf::from(std::env::var("BBK_ROM_DIR").expect("BBK_ROM_DIR"));
    let frames: u64 = std::env::var("BBK_FRAMES")
        .ok()
        .and_then(|f| f.parse().ok())
        .unwrap_or(600);
    let data = std::fs::read(&game).unwrap();

    // GAM header layout used by the core loader.
    let entry = u16::from_le_bytes([data[0x40], data[0x41]]);
    let data_offset = u32::from_le_bytes([data[0x42], data[0x43], data[0x44], data[0x45]]);
    let info = &data[0x06..0x10];
    println!("game          : {}", game.display());
    println!("size          : {} bytes", data.len());
    println!("entry         : {entry:#06X}");
    println!("data_offset   : {data_offset:#X}");
    println!("info[0..10]   : {info:02X?}");
    let sys_d = u16::from_be_bytes([data[0x30], data[0x31]]);
    println!("header[30..32]: {sys_d:#06X} -> model {}", detect_model(sys_d).id);

    let model_id = std::env::var("BBK_MODEL").unwrap_or_else(|_| "a4980".into());
    let model = from_id(&model_id).unwrap_or(&MODEL_4980);

    let mut emu = Emulator::new(model);
    emu.set_fast_step(true);
    if let Ok(rom) = std::fs::read(rom_dir.join("8.BIN")) {
        emu.cpu.memory_mut().load_rom_8(&rom);
    }
    if let Ok(rom) = std::fs::read(rom_dir.join("E.BIN")) {
        emu.cpu.memory_mut().load_rom_e(&rom);
    }
    println!(
        "loaded roms   : 8.BIN={} E.BIN={}",
        rom_dir.join("8.BIN").exists(),
        rom_dir.join("E.BIN").exists()
    );
    emu.load_gam(&data).unwrap();
    println!(
        "after load_gam: pc={:#06X} sp={:#04X} running={}",
        emu.cpu.pc(),
        emu.cpu.sp(),
        emu.is_running()
    );

    let mut pcs: std::collections::BTreeMap<u16, u32> = std::collections::BTreeMap::new();
    for f in 0..frames {
        emu.run_frame();
        // Sample the PC a few times per frame: a game stuck in a tight loop
        // shows one or two addresses, a live one walks all over the ROM.
        for _ in 0..64 {
            *pcs.entry(emu.cpu.pc()).or_default() += 1;
            emu.cpu.step();
        }
        if f % 300 == 0 {
            println!("  frame {f:>5}: pc={:#06X}", emu.cpu.pc());
        }
        if !emu.is_running() {
            println!("stopped at frame {f} (BRK exit)");
            break;
        }
    }
    let mut hot: Vec<(u16, u32)> = pcs.into_iter().collect();
    hot.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("distinct pcs : {}", hot.len());
    println!("hottest pcs  : {:?}", &hot[..hot.len().min(12)]);

    let ram = emu.cpu.memory().ram();
    println!(
        "frame {}   : pc={:#06X} a={:#04X} x={:#04X} y={:#04X} p={:#04X} running={}",
        emu.frame_count(),
        emu.cpu.pc(),
        emu.cpu.a(),
        emu.cpu.x(),
        emu.cpu.y(),
        emu.cpu.status(),
        emu.is_running()
    );
    println!(
        "regs          : SYSCON(200)={:#04X} 240={:#04X} 24E={:#04X} ISR(04)={:#04X} IER(23A)={:#04X}",
        ram[0x200], ram[0x240], ram[0x24E], ram[0x04], ram[0x23A]
    );

    let fb = emu.render_lcd_buffer();
    let ink = fb.iter().filter(|p| **p).count();
    println!("lcd ink       : {ink} / {}", 159 * 96);
    if let Ok(path) = std::env::var("BBK_DUMP") {
        std::fs::write(&path, lcd_ascii(&fb)).unwrap();
        println!("wrote {path}");
    }
    println!("{}", lcd_ascii(&fb));
}

/// Render every .gam in BBK_ALL at BBK_FRAMES frames and write the LCD as
/// ASCII next to the upstream reference screenshots for comparison.
#[test]
#[ignore = "manual diagnostic (set BBK_ALL / BBK_ROM_DIR / BBK_OUT)"]
fn dump_all_games() {
    let dir = PathBuf::from(std::env::var("BBK_ALL").expect("BBK_ALL"));
    let rom_dir = PathBuf::from(std::env::var("BBK_ROM_DIR").expect("BBK_ROM_DIR"));
    let out_dir = PathBuf::from(std::env::var("BBK_OUT").expect("BBK_OUT"));
    let frames: u64 = std::env::var("BBK_FRAMES")
        .ok()
        .and_then(|f| f.parse().ok())
        .unwrap_or(600);
    std::fs::create_dir_all(&out_dir).unwrap();

    let mut games: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e.eq_ignore_ascii_case("gam")).unwrap_or(false))
        .collect();
    games.sort();

    for game in games {
        let data = std::fs::read(&game).unwrap();
        let mut emu = Emulator::new(&MODEL_4980);
        emu.set_fast_step(true);
        if let Ok(rom) = std::fs::read(rom_dir.join("8.BIN")) {
            emu.cpu.memory_mut().load_rom_8(&rom);
        }
        if let Ok(rom) = std::fs::read(rom_dir.join("E.BIN")) {
            emu.cpu.memory_mut().load_rom_e(&rom);
        }
        if emu.load_gam(&data).is_err() {
            println!("SKIP {}", game.display());
            continue;
        }
        for _ in 0..frames {
            if !emu.is_running() {
                break;
            }
            emu.run_frame();
        }
        let fb = emu.render_lcd_buffer();
        let name = game.file_stem().unwrap().to_string_lossy().to_string();
        std::fs::write(out_dir.join(format!("{name}.txt")), lcd_ascii(&fb)).unwrap();
    }
    println!("done");
}
