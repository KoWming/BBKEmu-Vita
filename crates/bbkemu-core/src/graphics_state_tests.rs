//! Execute real source loads, IRQ entry/RTI, and snapshots inside a picture call.
use super::*;
use crate::graphics_compat::{self, tests::{enter_picture, fixture}};

fn drawing_machine(fast: bool) -> Emulator {
    let mut emu = Emulator::new_default();
    emu.cpu = fixture();
    graphics_compat::prepare(&mut emu.cpu);
    enter_picture(&mut emu.cpu, 0xe957e2);
    let mem = emu.cpu.memory_mut();
    // LDA ($2F),Y; NOP; JMP $6A2C. This is a verified source-read site.
    mem.rom_e.as_mut().unwrap()[0x95a2c..0x95a32]
        .copy_from_slice(&[0xb1,0x2f,0xea,0x4c,0x2c,0x6a]);
    mem.ram[0x2f..0x31].copy_from_slice(&[0x3c,0x2e]);
    mem.ram[0x2e3c] = 1;
    emu.cpu.set_pc(0x6a2c);
    emu.cpu.set_status(0x20);
    emu.cpu.inner.registers.index_y = 0;
    emu.set_fast_step(fast);
    emu.start();
    emu
}

#[test]
fn snapshot_inside_firmware_draw_continues_identically_in_fast_and_debug_paths() {
    for fast in [false,true] {
        let mut original = drawing_machine(fast);
        for phase in 0..3 {
            original.step();
            assert!(!original.cpu.memory().picture_read_enabled);
            let decoded = SaveState::from_bytes(&original.save_state().to_bytes()).unwrap();
            assert!(decoded.runtime.picture_read.is_some());
            let mut restored = drawing_machine(fast);
            restored.load_save_state(&decoded).unwrap();
            for _ in 0..40 {
                original.step(); restored.step();
                assert_eq!(original.save_state().to_bytes(), restored.save_state().to_bytes(), "phase {phase}");
            }
        }
        assert_eq!(original.cpu.memory().ram[0x2e3c],1);
    }
}

#[test]
fn actual_irq_reads_raw_source_keeps_its_write_and_resumes_live_picture_view() {
    for fast in [false,true] {
        let mut emu = drawing_machine(fast);
        let mem = emu.cpu.memory_mut();
        // ST2 vector JMP $0600. Handler reads RAW source, stores a diagnostic,
        // modifies a second source column, acknowledges TISR, then RTI.
        mem.rom_e.as_mut().unwrap()[0x1fff10..0x1fff13].copy_from_slice(&[0x4c,0x00,0x06]);
        let handler = [0xad,0x3c,0x2e,0x8d,0x00,0x07,0xa9,0x01,0x8d,0x3d,0x2e,0xa9,0x00,0x85,0x05,0x40];
        mem.ram[0x600..0x600 + handler.len()].copy_from_slice(&handler);
        mem.ram[0x05] = 2; mem.ram[0x23b] = 2;
        emu.step(); // source LDA -> horizontal 0x80, followed by real IRQ entry
        assert_eq!(emu.cpu.a(),0x80);
        assert_eq!(emu.cpu.pc(),0x0310);
        assert!(!emu.cpu.memory().picture_read_enabled);
        for _ in 0..20 {
            if emu.cpu.pc() == 0x6a2e { break; }
            emu.step();
            assert!(!emu.cpu.memory().picture_read_enabled);
        }
        assert_eq!(emu.cpu.pc(),0x6a2e);
        assert_eq!(emu.cpu.memory().ram[0x700],1, "IRQ read must not see 0x80");
        assert_eq!(&emu.cpu.memory().ram[0x2e3c..0x2e3e],&[1,1]);
        emu.cpu.set_pc(0x6a2c); emu.step();
        assert_eq!(emu.cpu.a(),0xc0, "resumed picture must see the live IRQ write");
        assert_eq!(&emu.cpu.memory().ram[0x2e3c..0x2e3e],&[1,1]);
    }
}

#[test]
fn incompatible_pending_firmware_is_rejected_before_machine_mutation() {
    let original = drawing_machine(true);
    let state = original.save_state();
    for offset in [0x957e2,0x882f6] {
        let mut restored = drawing_machine(true);
        restored.cpu.memory_mut().rom_e.as_mut().unwrap()[offset] ^= 1;
        let before = restored.save_state().to_bytes();
        assert!(restored.load_save_state(&state).is_err());
        assert_eq!(restored.save_state().to_bytes(),before);
    }
}
