//! Regression tests use real instructions and synthetic ROMs, not external assets.
use bbkemu_core::{emulator::Emulator, model::MODEL_4980, save::SaveState};

#[test]
fn malformed_ram_is_rejected_without_panicking_or_mutating() {
    let mut emu = Emulator::new_default();
    emu.cpu.set_pc(0x4567);
    let before = emu.save_state().to_bytes();
    let mut state = emu.save_state();
    state.ram.pop();
    assert!(emu.load_save_state(&state).is_err());
    assert_eq!(before, emu.save_state().to_bytes());
}

#[test]
fn snapshot_restores_execution_not_just_pc_and_ram() {
    for fast in [false, true] {
        let mut original = Emulator::new(&MODEL_4980);
        original.set_fast_step(fast);
        original.cpu.memory_mut().init();
        original.cpu.memory_mut().bank_switch.set(5, 0x240);
        original.cpu.memory_mut().bank_switch.set_selected(9);
        // CLC; ADC #3; INX; INY; STA $0600; STX $0601; STY $0602; JMP $5500
        original.cpu.memory_mut().flash[0x40500..0x40512].copy_from_slice(&[
            0x18, 0x69, 3, 0xE8, 0xC8, 0x8D, 0, 6, 0x8E, 1, 6, 0x8C, 2, 6,
            0x4C, 0, 0x55, 0xEA,
        ]);
        original.cpu.set_a(17);
        original.cpu.set_status(0x24);
        original.cpu.set_pc(0x5500);
        original.cpu.set_sp(0xEF);
        original.cpu.memory_mut().ram[0x226] = 1; // ST1 enabled
        original.cpu.memory_mut().ram[0x227] = 11;
        original.cpu.memory_mut().ram[0x22E] = 0x40; // RTC enabled
        original.set_timer_rate(1.25);
        original.start();
        for _ in 0..3 { original.run_frame(); }
        let bytes = original.save_state().to_bytes();
        let decoded = SaveState::from_bytes(&bytes).unwrap();
        let mut resumed = Emulator::new_default();
        resumed.load_save_state(&decoded).unwrap();
        assert!(resumed.is_running());
        for _ in 0..70 { original.run_frame(); resumed.run_frame(); }
        assert!(original.save_state().to_bytes() == resumed.save_state().to_bytes(), "resumed machine diverged");
        assert!(resumed.cpu.memory().ram[0x600..0x603].iter().any(|&x| x != 0));
    }
}

#[test]
fn invalid_snapshot_fields_are_rejected_transactionally() {
    let mut emu = Emulator::new_default();
    let good = emu.save_state();
    let before = good.to_bytes();
    let mutations: &[fn(&mut SaveState)] = &[
        |s| s.version += 1,
        |s| s.flash.truncate(0x14000), // old incomplete snapshots are not resumable
        |s| s.flash.push(0),
        |s| s.bank_switch.banks.pop().map(|_| ()).unwrap(),
        |s| s.bank_switch.selected = 16,
        |s| s.bank_switch.banks[5] = u32::MAX,
        |s| s.bank_sys_d = 0x0E88,
        |s| s.flash_cmd = 4,
        |s| s.flash_cycles = 255,
        |s| s.cpu.cycles = u64::MAX,
        |s| s.runtime.frame_count = u64::MAX,
        |s| s.runtime.timer_rate = f32::NAN,
        |s| s.runtime.cpu_rate = f32::INFINITY,
        |s| s.runtime.timer_cycle_remainder = 1600,
        |s| s.runtime.timer_counters[0] = 256,
        |s| s.runtime.timer_counters[4] = 4096,
    ];
    for mutate in mutations {
        let mut bad = good.clone();
        mutate(&mut bad);
        assert!(emu.load_save_state(&bad).is_err());
        assert!(before == emu.save_state().to_bytes(), "rejection mutated machine");
    }
}

#[test]
fn binary_decoder_bounds_lengths_rejects_legacy_and_accepts_libretro_padding() {
    let bytes = Emulator::new_default().save_state().to_bytes();
    for len in [0, 7, 8, 12, 19, bytes.len() - 1] {
        assert!(SaveState::from_bytes(&bytes[..len]).is_err());
    }
    assert!(SaveState::from_bytes(&bytes[8..]).is_err(), "unversioned legacy format");
    let mut hostile = bytes.clone();
    // magic (8) + version (4), followed by RAM's fixed-width length prefix.
    hostile[12..20].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(SaveState::from_bytes(&hostile).is_err());
    hostile = bytes.clone();
    hostile[8..12].copy_from_slice(&99u32.to_le_bytes());
    assert!(SaveState::from_bytes(&hostile).is_err());
    let mut padded = bytes.clone();
    padded.resize(bbkemu_core::save::MAX_SAVE_STATE_BYTES, 0);
    assert!(SaveState::from_bytes(&padded).is_ok());
    padded.push(0);
    assert!(SaveState::from_bytes(&padded).is_err());
}

#[test]
fn game_without_os_rom_is_an_error_not_a_fake_hle_success() {
    let mut emu = Emulator::new_default();
    let before = emu.save_state().to_bytes();
    assert!(emu.load_gam(&synthetic_game()).is_err());
    assert!(before == emu.save_state().to_bytes());
}

fn synthetic_game() -> Vec<u8> {
    let mut gam = vec![0; 0x47];
    gam[0x40..0x42].copy_from_slice(&0x5046u16.to_le_bytes());
    gam[0x46] = 0x00; // genuine game exit BRK
    gam
}
fn install_init_rom(emu: &mut Emulator) {
    let mut rom = vec![0; 0x200000];
    // OS init vector: LDA #$FE; STA $022B
    rom[0x1FFF50..0x1FFF55].copy_from_slice(&[0xA9, 0xFE, 0x8D, 0x2B, 0x02]);
    emu.load_rom_e(&rom);
}

#[test]
fn reloading_game_resets_stale_machine_state_but_preserves_sram() {
    let mut clean = Emulator::new_default();
    install_init_rom(&mut clean);
    clean.cpu.memory_mut().flash[4] = 0x5A;
    clean.load_gam(&synthetic_game()).unwrap();
    let mut dirty = Emulator::new_default();
    install_init_rom(&mut dirty);
    dirty.cpu.memory_mut().flash[4] = 0x5A;
    dirty.cpu.memory_mut().ram.fill(0xA5);
    dirty.cpu.memory_mut().flash[0x8000..].fill(0x99);
    dirty.cpu.memory_mut().bank_switch.set(15, 0x999);
    dirty.cpu.set_a(0x42);
    dirty.cpu.set_sp(0x30);
    dirty.load_gam(&synthetic_game()).unwrap();
    assert!(clean.save_state().to_bytes() == dirty.save_state().to_bytes(), "new game inherited stale machine state");
    assert_eq!(dirty.cpu.memory().flash[4], 0x5A);
    dirty.run_frame();
    assert!(!dirty.is_running(), "loaded BRK must really execute and stop");
}
