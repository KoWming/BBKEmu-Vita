//! Content-correctness regression, not a "some pixels are on" smoke test.
//! Reference PBMs were generated with an independent C gam4980 instruction-
//! scoped read-view fixture and visually checked before running this Rust fix.
use bbkemu_core::Emulator;
use std::{fs, path::Path};

const SPLASH: &[u8] = include_bytes!("fixtures/qijian-splash-reference.pbm");
const TITLE: &[u8] = include_bytes!("fixtures/qijian-title-reference.pbm");
const MENU: &[u8] = include_bytes!("fixtures/qijian-menu-reference.pbm");

fn check_frame(actual: &[bool; 159 * 96], reference: &[u8], allow_blink: bool, frame: usize) {
    let header = b"P4\n159 96\n";
    assert!(reference.starts_with(header));
    assert_eq!(reference.len(), header.len() + 20 * 96);
    let mut compared = 0;
    for y in 0..96 {
        for x in 0..159 {
            // Different emulated interrupt phasing moves the blinking selection
            // arrow. All title, Chinese glyphs, borders and other pixels must match.
            if allow_blink && (111..126).contains(&x) && (34..47).contains(&y) {
                continue;
            }
            let expected = reference[header.len() + y * 20 + x / 8] & (0x80 >> (x % 8)) != 0;
            assert_eq!(actual[y * 159 + x], expected, "frame {frame}: pixel ({x},{y})");
            compared += 1;
        }
    }
    assert!(compared > 15_000);
}

#[test]
#[ignore = "requires BBK_GAME_DIR and BBK_ROM_DIR; checks independently verified 七剑 pixels"]
fn qijian_intro_title_and_chinese_menu_match_independent_reference() {
    let games = std::env::var("BBK_GAME_DIR").expect("BBK_GAME_DIR");
    let roms = std::env::var("BBK_ROM_DIR").expect("BBK_ROM_DIR");
    let mut dirs = vec![roms];
    if let Ok(other) = std::env::var("BBK_ALT_ROM_DIR") { dirs.push(other); }
    for roms in dirs {
        let mut emu = Emulator::new_default();
        emu.load_rom_e(&fs::read(Path::new(&roms).join("E.BIN")).unwrap());
        emu.load_rom_8(&fs::read(Path::new(&roms).join("8.BIN")).unwrap());
        emu.load_gam(&fs::read(Path::new(&games).join("七剑.gam")).unwrap()).unwrap();
        for frame in 1..=1800 {
            emu.run_frame();
            let pixels = emu.render_lcd_buffer();
            match frame {
                300 => check_frame(&pixels, SPLASH, false, frame),
                600 => check_frame(&pixels, TITLE, false, frame),
                1800 => check_frame(&pixels, MENU, true, frame),
                _ => {}
            }
            assert!(emu.is_running(), "stopped at frame {frame}");
        }
        eprintln!("PICTURE PASS {roms}: frames 300/600 exact, frame 1800 Chinese menu exact outside blinking arrow");
    }
}
