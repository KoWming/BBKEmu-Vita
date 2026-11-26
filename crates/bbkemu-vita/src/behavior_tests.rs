//! Frontend lifecycle regressions: exercise the same handlers as the frame
//! loop, not just menu labels or save headers. No platform thread is started.
use super::*;
use persistence::tests::TempDir;

pub(super) fn app(root: &Path) -> AppState {
    let mut emu = Emulator::new_boxed(&bbkemu_core::model::MODEL_4980);
    emu.set_fast_step(true);
    emu.cpu.memory_mut().set_bank(5, 0x20D);
    emu.cpu.memory_mut().flash[0xD500..0xD503].copy_from_slice(&[0x4C, 0x00, 0x55]);
    emu.cpu.set_pc(0x5500);
    emu.start();
    let keys = touch_keyboard();
    AppState {
        emu, cfg: Config { last_game: "A.gam".into(), ..Config::default() },
        ui: Ui::new(&keys), buttons: ButtonMap::default(),
        frame_fb: FrameBuffer::new().unwrap(), fb_front: FrameBuffer::new().unwrap(),
        gpu: None,
        audio_ring: Arc::new(Pcm16Ring::new(4096)),
        audio_stop: Arc::new(AtomicBool::new(false)), audio_paused: Arc::new(AtomicBool::new(true)), audio_thread: None,
        audio_scratch: Box::new([0i16; 735 * 2]),
        touch_keys: keys,
        power_cb: -1,
        sram_flushed_writes: 0,
        sram_last_flush_us: 0,
        last_frame_us: 0, frame_dt_us: FRAME_US, lcd_buf: vec![0u16; 159 * 96],
        keyboard_visible: false,
        perf_hud_visible: false,
        menu_open: false, menu_index: 0, menu_page: MenuPage::Games, settings_index: 0,
        save_index: 0, save_game: None, save_slots: [None; SAVE_SLOTS],
        fps: 0.0, file_browser: None, prev_buttons: 0, prev_menu_buttons: 0,
        prev_select: false, prev_start: false, quit_hold_since: None,
        running_game: true, frames: 0, probe: ProbeCache::default(), save_dir: root.to_owned(),
        held_key: None, input_blocked: 0, next_key_repeat_us: 0,
        menu_repeat_dir: 0, menu_repeat_next_us: 0,
        prev_touch_down: false, menu_primary: String::new(),
        blit: Box::new(BlitScratch::default()), perf: Perf::default(), clocks: (0, 0),
        overlay_rows: Vec::new(), save_from_game: false,
        frame_shown: Box::new(Shown::default()), front_shown: Box::new(Shown::default()),
        hud_cache: HudCache::default(),
    }
}

/// The `存` badge costs one stat per row. Only the rows that will be painted
/// are probed, so a 152-title folder does not issue 152 syscalls per menu frame.
#[test]
fn list_badges_probe_only_the_rows_on_screen() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    let entries: Vec<FileEntry> = (0..40)
        .map(|i| FileEntry { name: format!("G{i:02}.gam"), is_dir: false, size: 1024 })
        .collect();
    let browser = FileBrowser { cwd: GAMES_DIR.to_string(), entries };
    write_save(&dir.0, &format!("{GAMES_DIR}/G03.gam"), "a4980", false, b"sram").unwrap();

    let items = browser_items(&mut state, &browser);
    assert_eq!(items.len(), 40);
    assert!(items[3].saved, "a stored save must mark the row");
    assert!(!items[4].saved);
    // One stat per visible row, plus the once-per-session firmware probe that
    // resolves the save file names.
    let page = ui::list_rows();
    assert!(page < 40, "fixture must be longer than one page");
    assert_eq!(
        state.probe.probes as usize,
        page + 1,
        "badges must cost one stat per visible row, not per title"
    );

    // Next frame serves the memo; scrolling to a new page probes just that page.
    let _ = browser_items(&mut state, &browser);
    assert_eq!(state.probe.probes as usize, page + 1, "memo was ignored");
    state.menu_index = 30;
    let _ = browser_items(&mut state, &browser);
    assert_eq!(
        state.probe.probes as usize,
        page * 2 + 1,
        "the newly visible page was not probed"
    );
}

/// The save page used to exist only behind "a game is running, press START,
/// then □" - so from the list it looked as if there was no save menu at all.
/// □ now opens it for the highlighted title.
#[test]
fn square_on_the_list_opens_the_save_page_for_that_game() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.running_game = false;
    state.menu_open = true;
    state.cfg.last_game = "old.gam".into();
    state.file_browser = Some(FileBrowser {
        cwd: GAMES_DIR.to_string(),
        entries: vec![
            FileEntry { name: "A.gam".into(), is_dir: false, size: 1024 },
            FileEntry { name: "B.gam".into(), is_dir: false, size: 2048 },
        ],
    });
    state.menu_index = 1;
    let target = format!("{GAMES_DIR}/B.gam");
    let slot = |bytes: &[u8]| persistence::write_snapshot(&dir.0, &target, "a4980", Some(2), bytes);

    // Nothing written: the page opens on an empty set of slots.
    handle_menu_input(&mut state, SCE_CTRL_SQUARE, 0);
    assert_eq!(state.menu_page, MenuPage::Save, "□ must open the save page");
    assert_eq!(state.save_game.as_deref(), Some(target.as_str()));
    assert_eq!(state.save_slots, [None; SAVE_SLOTS]);

    // A slot written for that title shows up the next time the page opens.
    slot(b"slot two");
    state.menu_page = MenuPage::Games;
    state.prev_menu_buttons = 0;
    handle_menu_input(&mut state, SCE_CTRL_SQUARE, 0);
    assert!(state.save_slots[1].is_some(), "slot 2 was not listed");
    assert!(state.save_slots[0].is_none() && state.save_slots[2].is_none());
}

/// Saving snapshots the *running* machine, so it can only be allowed when the
/// page's title is the game that machine belongs to.
#[test]
fn saving_into_another_games_slots_is_refused() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    assert!(state.running_game);
    let running = state.cfg.last_game.clone();
    state.save_game = Some(running.clone());

    assert_eq!(save_to_slot(&mut state, 1), Ok(ui_text::saved_message(1)));
    let model = state.emu.model().id;
    assert!(persistence::snapshot_size(&dir.0, &running, model, Some(1)).is_some());

    state.save_game = Some(format!("{GAMES_DIR}/other.gam"));
    assert_eq!(save_to_slot(&mut state, 1), Err(ui_text::MSG_SAVE_NEEDS_GAME.into()));
}

/// Reading a slot drops that machine state over the running one.
#[test]
fn reading_a_slot_restores_the_running_machine() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    let game = state.cfg.last_game.clone();
    let model = state.emu.model().id;
    let bytes = state.emu.save_state().to_bytes();
    persistence::write_snapshot(&dir.0, &game, model, Some(2), &bytes).unwrap();

    state.emu.cpu.memory_mut().ram[0x0123] = 0x77;
    state.save_game = Some(game);
    assert_eq!(load_from_slot(&mut state, 2), Ok(ui_text::loaded_message(2)));
    assert_eq!(state.emu.cpu.memory().ram[0x0123], 0, "slot was not applied");
}

/// A missing slot is rejected before anything is launched, so asking for one
/// from the list cannot leave a half-started game behind.
#[test]
fn reading_an_empty_slot_does_not_start_the_game() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.running_game = false;
    state.cfg.last_game = String::new();
    state.save_game = Some(format!("{GAMES_DIR}/B.gam"));
    assert_eq!(load_from_slot(&mut state, 3), Err(ui_text::empty_slot_message(3)));
    assert!(!state.running_game, "an empty slot must not launch anything");
}

/// The details card used to ask a different question than the badge (does the
/// automatic snapshot decode?) so a title could carry `存` and still read
/// `存档 无`. Both now read the same probe and name the files that exist.
#[test]
fn details_card_lists_the_save_slots_the_badge_promises() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    let entries = vec![FileEntry {
        name: "B.gam".into(),
        is_dir: false,
        size: 4096,
    }];
    let browser = FileBrowser { cwd: GAMES_DIR.to_string(), entries };
    let game = format!("{GAMES_DIR}/B.gam");

    // Nothing on disk: no badge, no slot.
    assert!(!browser_items(&mut state, &browser)[0].saved);
    assert_eq!(save_field(&mut state, &browser), ui_text::SAVE_MISSING);

    // Only a battery save - what the badge saw and the card used to miss.
    write_save(&dir.0, &game, "a4980", false, b"sram").unwrap();
    state.probe.forget_save();
    let items = browser_items(&mut state, &browser);
    assert!(items[0].saved, "badge lit by the SRAM file");
    assert_eq!(save_field(&mut state, &browser), ui_text::SAVE_BATTERY);

    // A manual slot is named, and the badge and card agree again.
    emu_snapshot(&state, &game);
    state.probe.forget_save();
    assert!(browser_items(&mut state, &browser)[0].saved);
    assert_eq!(save_field(&mut state, &browser), ui_text::SAVE_AUTO);
}

/// The `存档` value of the details card for the first row.
fn save_field(state: &mut AppState, browser: &FileBrowser) -> String {
    let panel = info_panel(state, browser);
    panel
        .fields
        .into_iter()
        .find(|(name, _)| name == ui_text::FIELD_SAVE)
        .map(|(_, value)| value)
        .expect("details card always carries the save field")
}

/// Write a decodable snapshot into the automatic slot, like an exited game.
fn emu_snapshot(state: &AppState, game: &str) {
    let bytes = state.emu.save_state().to_bytes();
    persistence::write_snapshot(&state.save_dir, game, "a4980", None, &bytes).unwrap();
}

#[test]
#[ignore = "requires BBK_GAME_DIR and BBK_ROM_DIR; real ROM continuation check"]
fn real_rom_continuation_after_serialized_restore() {
    let games = std::env::var("BBK_GAME_DIR").expect("BBK_GAME_DIR");
    let roms = std::env::var("BBK_ROM_DIR").expect("BBK_ROM_DIR");
    for name in ["七剑.gam", "五子棋.gam", "魔塔.gam"] {
        let make = || {
            let mut emu = Emulator::new(&bbkemu_core::model::MODEL_4980);
            emu.set_fast_step(true);
            emu.load_rom_e(&fs::read(format!("{roms}/E.BIN")).unwrap());
            emu.load_rom_8(&fs::read(format!("{roms}/8.BIN")).unwrap());
            emu.load_gam(&fs::read(format!("{games}/{name}")).unwrap()).unwrap();
            emu
        };
        let mut original = make();
        for _ in 0..120 { original.run_frame(); }
        assert!(original.is_running(), "{name}: valid running control required");
        let bytes = original.save_state().to_bytes();
        let mut restored = make();
        restored.load_save_state(&SaveState::from_bytes(&bytes).unwrap()).unwrap();
        for frame in 0..60 {
            original.run_frame(); restored.run_frame();
            assert_eq!(original.save_state().to_bytes(), restored.save_state().to_bytes(), "{name} divergence at frame {frame}");
            assert_eq!(original.lcd.pixels(), restored.lcd.pixels(), "{name} LCD divergence at frame {frame}");
        }
        eprintln!("RESTORE PASS {name}: 120-frame control + 60 identical continuation frames, {} bytes", bytes.len());
    }
}

#[test]
fn physical_hold_and_no_touch_do_not_release_key_until_pad_released() {
    let dir = TempDir::new(); let mut s = app(&dir.0);
    s.keyboard_visible = true;
    process_input(&mut s, SCE_CTRL_UP, None, 0);
    assert_eq!(s.emu.cpu.memory().ram[0x24E], BbkKey::Up as u8 | 0x80);
    process_input(&mut s, SCE_CTRL_UP, None, 16_666);
    assert_eq!(s.held_key, Some(BbkKey::Up));
    assert_ne!(s.emu.cpu.memory().ram[0x24E] & 0x80, 0);
    process_input(&mut s, 0, None, 33_332);
    assert_eq!(s.held_key, None);
    assert_eq!(s.emu.cpu.memory().ram[0x24E] & 0x80, 0);
}

#[test]
fn menus_do_not_inject_keys_and_cancel_is_blocked_until_release() {
    let dir = TempDir::new(); let mut s = app(&dir.0);
    open_menu(&mut s);
    process_input(&mut s, SCE_CTRL_DOWN, None, 0);
    assert_eq!(s.emu.cpu.memory().ram[0x24E] & 0x80, 0);
    process_input(&mut s, SCE_CTRL_CIRCLE, None, 16_666);
    assert!(!s.menu_open);
    process_input(&mut s, SCE_CTRL_CIRCLE, None, 33_332);
    assert!(s.held_key.is_none(), "menu cancel must not become game Exit");
    process_input(&mut s, 0, None, 50_000);
    process_input(&mut s, SCE_CTRL_CROSS, None, 66_666);
    assert_eq!(s.held_key, Some(BbkKey::Enter));
    process_input(&mut s, SCE_CTRL_START, None, 83_333);
    assert!(s.menu_open);
    assert!(s.held_key.is_none());
}

#[test]
fn soft_exit_invalidates_old_state_and_returns_to_browser() {
    let dir = TempDir::new(); let mut s = app(&dir.0);
    s.emu.cpu.memory_mut().flash[7] = 0x42;
    s.emu.cpu.memory_mut().flash[0x1F8007] = 0x99;
    save_progress(&mut s).unwrap();
    assert!(read_save(&dir.0, "A.gam", "a4980", true).is_some());
    // Execute a real BRK, rather than merely clearing a frontend flag.
    s.emu.cpu.memory_mut().flash[0xD500] = 0;
    s.emu.run_frame();
    assert!(!s.emu.is_running());
    quit_game(&mut s);
    assert!(s.menu_open && !s.running_game);
    assert!(s.menu_page == MenuPage::Games);
    assert!(read_save(&dir.0, "A.gam", "a4980", true).is_none());
    let bytes = read_save(&dir.0, "A.gam", "a4980", false).unwrap();
    assert_eq!(bytes[7], 0x42, "battery save is flash[..0x8000], not its last sector");
}

#[test]
fn frontend_restores_complete_same_title_state_and_rejects_foreign() {
    let dir = TempDir::new(); let mut s = app(&dir.0);
    s.emu.cpu.set_a(0x5A);
    s.emu.cpu.memory_mut().ram[0x1234] = 0xA5;
    save_progress(&mut s).unwrap();
    s.emu.cpu.set_a(0); s.emu.cpu.memory_mut().ram[0x1234] = 0;
    assert!(try_load_state(&mut s));
    assert_eq!(s.emu.cpu.a(), 0x5A);
    assert_eq!(s.emu.cpu.memory().ram[0x1234], 0xA5);
    s.cfg.last_game = "B.gam".into();
    assert!(!try_load_state(&mut s));
    assert_eq!(s.emu.cpu.a(), 0x5A);
}

#[test]
fn failed_game_load_preserves_paused_machine_and_identity() {
    let dir = TempDir::new(); let mut s = app(&dir.0);
    open_menu(&mut s);
    s.emu.cpu.set_a(0x47);
    let bad = dir.0.join("broken.gam"); fs::write(&bad, b"not a GAM").unwrap();
    assert!(load_game(&mut s, bad.to_str().unwrap()).is_err());
    assert_eq!(s.cfg.last_game, "A.gam");
    assert_eq!(s.emu.cpu.a(), 0x47);
    assert!(s.running_game && s.menu_open && s.emu.is_running());
}

#[test]
fn action_rows_ignore_left_right_and_idle_back_has_own_description() {
    let dir = TempDir::new(); let mut s = app(&dir.0);
    s.menu_open = true; s.menu_page = MenuPage::Settings;
    for index in SETTING_LABELS.len()..settings_rows(&s.cfg, true).len() {
        s.settings_index = index;
        for button in [SCE_CTRL_LEFT, SCE_CTRL_RIGHT] {
            s.prev_menu_buttons = 0;
            handle_settings_input(&mut s, button);
            assert!(s.running_game && s.menu_page == MenuPage::Settings);
        }
    }
    let idle = settings_rows(&s.cfg, false);
    assert_eq!(idle.last().unwrap().desc, ui_text::SETTING_DESCS[14]);
    s.prev_menu_buttons = 0;
    handle_settings_input(&mut s, SCE_CTRL_CIRCLE);
    assert!(s.menu_page == MenuPage::Games);
}

#[test]
fn failed_model_switch_rolls_back_selected_model_and_keeps_running_machine() {
    let dir = TempDir::new(); let mut s = app(&dir.0);
    s.menu_open = true; s.menu_page = MenuPage::Settings; s.settings_index = SET_MODEL;
    let old = s.cfg.model;
    handle_settings_input(&mut s, SCE_CTRL_RIGHT);
    assert!(s.cfg.model == old);
    assert_eq!(s.emu.model().id, "a4980");
    assert!(s.running_game && s.emu.is_running() && s.menu_open);
}

#[test]
fn square_opens_save_page_and_a_slot_round_trips_through_input() {
    let dir = TempDir::new();
    let mut s = app(&dir.0);
    open_menu(&mut s);

    // □ opens the page while a machine exists, with nothing selected yet.
    process_input(&mut s, SCE_CTRL_SQUARE, None, 0);
    assert!(matches!(s.menu_page, MenuPage::Save), "square must open the save page");
    assert_eq!(s.save_index, 0);
    process_input(&mut s, 0, None, 16_666);

    // Row 0 writes slot 1.
    s.emu.cpu.memory_mut().ram[0x1234] = 0x5A;
    process_input(&mut s, SCE_CTRL_CROSS, None, 33_332);
    assert!(s.save_slots[0].is_some(), "slot 1 must be reported as occupied");
    assert!(matches!(s.menu_page, MenuPage::Save), "saving stays on the page");
    process_input(&mut s, 0, None, 50_000);

    // Row 1 reads slot 1 back over the live machine.
    s.emu.cpu.memory_mut().ram[0x1234] = 0x00;
    s.save_index = 1;
    process_input(&mut s, SCE_CTRL_CROSS, None, 66_666);
    assert_eq!(s.emu.cpu.memory().ram[0x1234], 0x5A, "slot must restore RAM");
    assert!(!s.menu_open, "a successful load resumes the game");
    assert!(matches!(s.menu_page, MenuPage::Games));
}

#[test]
fn reading_an_empty_slot_reports_it_and_keeps_the_page_open() {
    let dir = TempDir::new();
    let mut s = app(&dir.0);
    open_menu(&mut s);
    process_input(&mut s, SCE_CTRL_SQUARE, None, 0);
    process_input(&mut s, 0, None, 16_666);
    s.save_index = 1;
    process_input(&mut s, SCE_CTRL_CROSS, None, 20_000);
    assert!(s.menu_open && matches!(s.menu_page, MenuPage::Save));
    process_input(&mut s, 0, None, 25_000);
    // The last row goes back to the list.
    s.save_index = SAVE_SLOTS * 2;
    process_input(&mut s, SCE_CTRL_CROSS, None, 30_000);
    assert!(matches!(s.menu_page, MenuPage::Games));
}

#[test]
fn save_page_stays_hidden_without_a_running_game() {
    let dir = TempDir::new();
    let mut s = app(&dir.0);
    s.running_game = false;
    open_menu(&mut s);
    process_input(&mut s, SCE_CTRL_SQUARE, None, 0);
    assert!(matches!(s.menu_page, MenuPage::Games), "no machine, no save page");
}

#[test]
fn host_frame_length_cannot_change_the_rendered_picture() {
    let dir = TempDir::new();
    let mut steady = app(&dir.0);
    let mut stutter = app(&dir.0);
    // Same machine, but this host claims it took 45 ms for every frame.
    stutter.frame_dt_us = 45_000;
    for frame in 0..6 {
        // A moving picture: the trail only differs if the two runs advance the
        // fade by different amounts, so a flat picture would hide the bug.
        for k in 0..0x400usize {
            let on = ((k / 20) + frame) % 3 == 0;
            let byte = if on { 0xFF } else { 0x00 };
            steady.emu.cpu.memory_mut().ram[0x400 + k] = byte;
            stutter.emu.cpu.memory_mut().ram[0x400 + k] = byte;
        }
        render(&mut steady);
        render(&mut stutter);
        assert_eq!(
            &steady.frame_fb[..],
            &stutter.frame_fb[..],
            "frame {frame}: measured host frame time changed the picture"
        );
    }
}

/// Holding a direction must keep the character walking: the pad reports only
/// "held", so the frame loop has to re-send the press at the configured pace.
#[test]
fn holding_a_direction_keeps_moving() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.cfg.key_repeat_ms = 120;
    let mut now_us = 0u64;
    let step = 16_667u64;

    // Press and hold Up for 500 ms.
    let mut presses = 0u32;
    let mut last_next = 0u64;
    for frame in 0..30 {
        process_input(&mut state, SCE_CTRL_UP, None, now_us);
        if frame > 0 && state.next_key_repeat_us != last_next {
            presses += 1;
        }
        last_next = state.next_key_repeat_us;
        now_us += step;
    }
    // 500 ms at 120 ms per repeat is four presses after the initial one.
    assert_eq!(state.held_key, Some(BbkKey::Up), "the key must stay held");
    assert_eq!(
        presses, 4,
        "phase-locked 120 ms repeat should fire 4 times in 500 ms, got {presses}"
    );

    // Releasing the pad releases the guest key and stops the repeat.
    process_input(&mut state, 0, None, now_us);
    assert_eq!(state.held_key, None, "releasing the pad must release the key");
    let next_after_release = state.next_key_repeat_us;
    for _ in 0..10 {
        now_us += step;
        process_input(&mut state, 0, None, now_us);
    }
    assert_eq!(
        state.next_key_repeat_us, next_after_release,
        "a released key must not keep repeating"
    );
}

/// With the repeat turned off a held direction is still one step per press.
#[test]
fn repeat_off_keeps_one_step_per_press() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.cfg.key_repeat_ms = 0;
    let mut now_us = 0u64;
    process_input(&mut state, SCE_CTRL_UP, None, now_us);
    let first = state.next_key_repeat_us;
    for _ in 0..30 {
        now_us += 16_667;
        process_input(&mut state, SCE_CTRL_UP, None, now_us);
    }
    assert_eq!(
        state.next_key_repeat_us, first,
        "repeat disabled must not schedule another press"
    );
}

/// Holding up/down on the game list scrolls it, after a short hold delay.
#[test]
fn holding_a_direction_scrolls_the_game_list() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.cfg.key_repeat_ms = 120;
    let entries: Vec<FileEntry> = (0..40)
        .map(|i| FileEntry { name: format!("G{i:02}.gam"), is_dir: false, size: 1024 })
        .collect();
    state.file_browser = Some(FileBrowser { cwd: GAMES_DIR.to_string(), entries });
    state.menu_open = true;
    state.menu_index = 0;

    let mut now_us = 0u64;
    // First frame: the edge moves one row.
    process_input(&mut state, SCE_CTRL_DOWN, None, now_us);
    assert_eq!(state.menu_index, 1, "the press itself must move one row");
    // Holding: nothing for the first 320 ms, then it keeps scrolling.
    for _ in 0..18 {
        now_us += 16_667;
        process_input(&mut state, SCE_CTRL_DOWN, None, now_us);
    }
    assert_eq!(state.menu_index, 1, "the hold delay must not scroll yet");
    for _ in 0..30 {
        now_us += 16_667;
        process_input(&mut state, SCE_CTRL_DOWN, None, now_us);
    }
    assert!(
        state.menu_index > 3,
        "holding down must keep scrolling, index stayed at {}",
        state.menu_index
    );
}

#[test]
fn repeat_due_only_after_the_interval_and_never_when_disabled() {
    assert!(!key_repeat_due(0, 10_000, 0), "0 must disable the repeat");
    assert!(!key_repeat_due(120, 119_999, 120_000), "not before the interval");
    assert!(key_repeat_due(120, 120_000, 120_000), "due on the interval");
    assert!(key_repeat_due(120, 400_000, 120_000), "overdue still fires");
}

#[test]
fn square_in_game_opens_the_save_page_and_circle_returns_to_play() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.cfg.last_game = format!("{GAMES_DIR}/A.gam");
    let t = 1_000_000;
    process_input(&mut state, 0, None, t);
    process_input(&mut state, SCE_CTRL_SQUARE, None, t + 16_000);
    assert!(state.menu_open, "Square must pause the game on a menu page");
    assert_eq!(state.menu_page, MenuPage::Save);
    assert_eq!(state.save_game.as_deref(), Some(state.cfg.last_game.as_str()));
    assert_eq!(state.held_key, None, "Square must not reach the game as a key");

    process_input(&mut state, 0, None, t + 32_000);
    process_input(&mut state, SCE_CTRL_CIRCLE, None, t + 48_000);
    assert!(!state.menu_open, "Circle on a save page opened from play resumes the game");
    assert_eq!(state.menu_page, MenuPage::Games);

    // Still held after resuming: the blocked button must not leak in.
    process_input(&mut state, SCE_CTRL_CIRCLE, None, t + 64_000);
    assert_eq!(state.held_key, None);
}

#[test]
fn opening_menu_flushes_dirty_battery_sram() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.cfg.last_game = format!("{GAMES_DIR}/RPG.gam");
    state.emu.cpu.memory_mut().flash[0..8].copy_from_slice(b"SAVE1234");
    // Simulate a guest flash write having happened since load.
    state.sram_flushed_writes = state.emu.flash_write_count().wrapping_sub(1);

    open_menu(&mut state);

    let saved = read_save(&dir.0, &state.cfg.last_game, state.emu.model().id, false)
        .expect("opening menu must flush dirty battery SRAM");
    assert_eq!(&saved[..8], b"SAVE1234");
    assert_eq!(state.sram_flushed_writes, state.emu.flash_write_count());
}

#[test]
fn os_exit_keys_never_inject_into_guest_and_triangle_sends_space() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    state.keyboard_visible = true;
    let mut t = 1_000_000u64;

    for blocked in [BbkKey::OnOff, BbkKey::HomeMenu, BbkKey::EcSj, BbkKey::EcSw] {
        process_input(&mut state, 0, Some(blocked), t);
        assert_eq!(state.emu.cpu.memory().ram[0x24E], 0, "{blocked:?} must not reach guest");
        assert!(state.ui.message_visible(t / 1000), "{blocked:?} should notify user");
        // Holding past key_repeat_ms must still never inject the code.
        t += 200_000;
        process_input(&mut state, 0, Some(blocked), t);
        assert_eq!(state.emu.cpu.memory().ram[0x24E], 0);
        // Release.
        t += 20_000;
        process_input(&mut state, 0, None, t);
        t += 3_000_000;
    }

    // Physical Triangle must send Space, not HomeMenu.
    process_input(&mut state, SCE_CTRL_TRIANGLE, None, t);
    assert_eq!(state.emu.cpu.memory().ram[0x24E], BbkKey::Space as u8 | 0x80);
    process_input(&mut state, 0, None, t + 20_000);
    assert_eq!(state.emu.cpu.memory().ram[0x24E], 0);
}

#[test]
fn lr_chord_toggles_perf_hud_without_leaking_shoulder_keys() {
    let dir = TempDir::new();
    let mut state = app(&dir.0);
    assert!(!state.perf_hud_visible, "perf HUD must be off by default");

    // Pressing L + R turns the HUD on without leaking PgUp/PgDn to the game.
    let lr = SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER;
    process_input(&mut state, lr, None, 100_000);
    assert!(state.perf_hud_visible);
    assert_eq!(state.held_key, None);
    assert_eq!(state.emu.cpu.memory().ram[0x24E], 0);

    // Holding L + R must not re-toggle; releasing one trigger first must not leak the other.
    process_input(&mut state, lr, None, 116_667);
    assert!(state.perf_hud_visible);
    process_input(&mut state, SCE_CTRL_LTRIGGER, None, 133_334);
    assert!(state.perf_hud_visible);
    assert_eq!(state.held_key, None);
    assert_eq!(state.emu.cpu.memory().ram[0x24E], 0);

    // After full release, L + R toggles the HUD back off.
    process_input(&mut state, 0, None, 150_000);
    process_input(&mut state, lr, None, 166_667);
    assert!(!state.perf_hud_visible);
    process_input(&mut state, 0, None, 183_334);

    // Normal single L press still sends PgUp afterwards.
    process_input(&mut state, SCE_CTRL_LTRIGGER, None, 200_000);
    assert_eq!(state.held_key, Some(BbkKey::PgUp));
    process_input(&mut state, 0, None, 216_667);

    // Works in menus too without turning the list page.
    open_menu(&mut state);
    state.menu_index = 5;
    process_input(&mut state, lr, None, 233_334);
    assert!(state.perf_hud_visible);
    assert_eq!(state.menu_index, 5);
}
