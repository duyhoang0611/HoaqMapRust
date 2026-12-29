mod aim;
mod app;
mod assets;
mod audio;
mod ffmpeg;
mod ios;
mod keymap;
mod paths;
mod qt_usb;
mod raw_input;
mod theme;
mod ui_editor;

use crate::paths::RuntimePaths;

fn run_smoke_test() -> i32 {
    let paths = RuntimePaths::discover();
    println!("app_dir={}", paths.app_dir.display());
    println!("assets_dir={}", paths.assets_dir.display());
    let summary = paths.validate_summary();
    let mut ok_all = true;
    for (name, ok, p) in summary {
        println!("[{}] {} -> {}", if ok { "OK" } else { "MISS" }, name, p);
        if !ok {
            ok_all = false;
        }
    }

    match ffmpeg::FfmpegLibs::load(&paths.ffmpeg_dir) {
        Ok(libs) => {
            let hevc = ffmpeg::VideoDecoder::new(libs.clone(), "hevc");
            let h264 = ffmpeg::VideoDecoder::new(libs, "h264");
            println!("decoders: hevc={} h264={}", hevc.is_ok(), h264.is_ok());
            if hevc.is_err() || h264.is_err() {
                ok_all = false;
            }
        }
        Err(e) => {
            eprintln!("ffmpeg load error: {e}");
            ok_all = false;
        }
    }

    let ios_cnt = ios::list_ios_devices(&paths).len();
    println!("ios_devices={ios_cnt}");

    if ok_all {
        println!("SMOKE_TEST_OK");
        0
    } else {
        1
    }
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--smoke-test") {
        let code = run_smoke_test();
        std::process::exit(code);
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("HoaqMapRust")
            .with_inner_size([1360.0, 800.0])
            .with_min_inner_size([960.0, 620.0]),
        renderer: eframe::Renderer::Glow,
        vsync: false,
        ..Default::default()
    };

    eframe::run_native(
        "HoaqMapRust",
        options,
        Box::new(|cc| Ok(Box::new(app::HoaqMapRustApp::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    use super::ffmpeg::{FfmpegLibs, VideoDecoder};
    use super::keymap::{map_orientation, InputMapper, TouchProfile};
    use super::paths::{RuntimePaths, DEFAULT_FREEFIRE_JSON};
    use std::collections::HashSet;

    #[test]
    fn test_profile_roundtrip() {
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        assert_eq!(p.orientation, "landscape-a");
        assert!(p.buttons.len() >= 10);
        let j = serde_json::to_string(&p).unwrap();
        let p2: TouchProfile = serde_json::from_str(&j).unwrap();
        assert_eq!(p2.toggle_key, p.toggle_key);
        assert_eq!(p2.look.smoothing, p.look.smoothing);
    }

    #[test]
    fn test_unlocked_click_and_release() {
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        let mut m = InputMapper::new(&p);
        m.update_unlocked_pointer(Some((0.25, 0.75)));
        assert_eq!(m.slots[4], Some((0.25, 0.75)));
        assert_eq!(m.to_ios_contacts("portrait"), vec![(4, true, 16384, 49151)]);
        m.update_unlocked_pointer(None);
        assert_eq!(m.slots[4], None);
        assert!(m.to_ios_contacts("portrait").is_empty());
    }

    #[test]
    fn test_lock_unlock_lifts_all_fingers() {
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        let mut m = InputMapper::new(&p);
        m.set_locked(true, &p);
        // MSI ImapPan style: thumb is immediately DOWN at safe Look center upon lock
        assert_eq!(m.slots[1], Some((p.look.x, p.look.y)));
        let mut keys = HashSet::new();
        keys.insert("w".to_string());
        keys.insert("mouse_left".to_string());
        m.update_keys(&p, &keys, (12.0, 0.0));
        // Phase 1 touches joystick center; Look moves immediately with zero lost tick!
        assert_eq!(m.slots[0], Some((p.joystick.x, p.joystick.y)));
        assert!(m.slots[1].unwrap().0 > p.look.x);
        assert!(m.slots[2].is_some());

        // Phase 2 after >=55ms (Free Fire.cfg ActivationTime=50ms) moves joystick out to rim and drags look
        std::thread::sleep(std::time::Duration::from_millis(58));
        m.update_keys(&p, &keys, (25.0, 0.0));
        assert!(m.slots[0].unwrap().1 < p.joystick.y - 0.04);
        assert!(m.slots[1].unwrap().0 > p.look.x + 0.015);

        m.set_locked(false, &p);
        assert_eq!(m.slots, [None; 5]);
        assert!(m.to_ios_contacts(&p.orientation).is_empty());
    }

    #[test]
    fn test_ping_pong_infinite_virtual_pan_zero_gap() {
        use super::aim::BASE_SCREEN_SPAN_PER_COUNT;
        use super::keymap::aim_params_for_profile;
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        let zone = aim_params_for_profile(&p, false).camera_zone();
        let mut m = InputMapper::new(&p);
        m.set_locked(true, &p);
        let mut keys = HashSet::new();

        // Tick 1: move right inside safe camera zone
        let start_x = m.slots[1].unwrap().0;
        assert_eq!(m.active_look_slot(), 1);
        let step_dx = 200.0; // 200 * 0.0005 = 0.10
        let expected_dx = step_dx * p.look.sens_x * BASE_SCREEN_SPAN_PER_COUNT;
        m.update_keys(&p, &keys, (step_dx, 0.0));
        let p1 = m.slots[1].expect("slot 1 must remain DOWN");
        assert!((p1.0 - (start_x + expected_dx)).abs() < 1e-9);
        assert!(m.slots[3].is_none());
        assert!(!m.has_pending_aim());

        // Hold LMB (exclusive slot 2) and sweep across zone.max_x
        keys.insert("mouse_left".to_string());
        let mut swapped = false;
        for _ in 0..10 {
            m.update_keys(&p, &keys, (200.0, 0.0));
            if m.active_look_slot() == 3 {
                swapped = true;
                break;
            }
        }
        assert!(swapped, "crossing camera zone boundary must perform atomic swap 1 -> 3");
        // Atomic 1-packet swap: slot 1 is lifted AND slot 3 is immediately DOWN at opposite side of zone
        assert!(m.slots[1].is_none());
        let reset_pos = m.slots[3].expect("slot 3 must be DOWN immediately on swap");
        assert!(zone.contains(reset_pos.0, reset_pos.1));
        assert!(reset_pos.0 < p.look.x, "rightward edge swap must reset toward left side of zone");
        assert!(m.has_pending_aim(), "must retain carry for immediate continuation");
        assert_eq!(
            m.slots[2],
            Some((0.14, 0.58)),
            "fire button must stay uninterrupted on exclusive slot 2 during edge swap"
        );

        // Very next tick continues smoothly on slot 3 with zero dead frames
        m.update_keys(&p, &keys, (0.0, 0.0));
        assert_eq!(m.active_look_slot(), 3);
        assert!(
            m.slots[3].unwrap().0 > reset_pos.0 + 0.01 && m.slots[3].unwrap().0 <= zone.max_x,
            "next tick must flush carried delta cleanly on slot 3"
        );
        assert_eq!(m.slots[2], Some((0.14, 0.58)));
        assert!(m.look_virtual_pos().0 > 0.35);
    }

    #[test]
    fn test_color32_rgba_layout_matches_sws() {
        assert_eq!(std::mem::size_of::<egui::Color32>(), 4);
        // Opaque video frames (alpha = 255) match sws_scale AV_PIX_FMT_RGBA byte-for-byte
        let opaque = egui::Color32::from_rgba_unmultiplied(11, 22, 33, 255);
        let raw_opaque: [u8; 4] = unsafe { std::mem::transmute(opaque) };
        assert_eq!(raw_opaque, [11, 22, 33, 255]);
        let pre = egui::Color32::from_rgba_premultiplied(11, 22, 33, 44);
        assert_eq!(pre.to_array(), [11, 22, 33, 44]);
        let raw_pre: [u8; 4] = unsafe { std::mem::transmute(pre) };
        assert_eq!(raw_pre, [11, 22, 33, 44]);
    }

    #[test]
    fn test_touch_mailbox_overwrites_moves_and_preserves_edges() {
        use super::ios::{OutCmd, TouchMailbox};
        use std::time::Duration;
        let mb = TouchMailbox::new();
        mb.push_touch(vec![(1, true, 1000, 1000)]);
        mb.push_touch(vec![(1, true, 1100, 1000)]);
        mb.push_touch(vec![(1, true, 1300, 1000)]); // overwrites 1100
        mb.push_touch(vec![(1, true, 1300, 1000), (2, true, 5000, 5000)]); // edge -> flushes 1300 then edge
        mb.push_touch(vec![(1, true, 1500, 1000), (2, true, 5000, 5000)]); // latest move
        mb.push_touch(vec![(1, true, 1600, 1000), (2, true, 5000, 5000)]); // overwrites 1500

        let mut seq = Vec::new();
        while let Some(OutCmd::TouchSnapshot(s)) = mb.pop_next(Duration::from_millis(1)) {
            seq.push(s);
        }
        assert_eq!(seq.len(), 4);
        assert_eq!(seq[0], vec![(1, true, 1000, 1000)]);
        assert_eq!(seq[1], vec![(1, true, 1300, 1000)]);
        assert_eq!(seq[2], vec![(1, true, 1300, 1000), (2, true, 5000, 5000)]);
        assert_eq!(seq[3], vec![(1, true, 1600, 1000), (2, true, 5000, 5000)]);
    }

    #[test]
    fn test_win32_key_mask_covers_all_profile_keys() {
        use super::keymap::WIN32_KEY_TABLE;
        let known: HashSet<&str> = WIN32_KEY_TABLE.iter().map(|&(_, n)| n).collect();
        let paths = RuntimePaths::discover();
        for entry in std::fs::read_dir(&paths.profiles_dir).unwrap().flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let prof = TouchProfile::load(&p).expect("profile JSON must parse cleanly");
            for k in [
                &prof.joystick.up,
                &prof.joystick.down,
                &prof.joystick.left,
                &prof.joystick.right,
                &prof.toggle_key,
            ] {
                let kl = k.to_lowercase();
                assert!(known.contains(kl.as_str()), "missing key {kl} in WIN32_KEY_TABLE");
            }
            for btn in &prof.buttons {
                let kl = btn.key.to_lowercase();
                if kl == "wheel_up" || kl == "wheel_down" {
                    continue;
                }
                assert!(known.contains(kl.as_str()), "missing button key {kl} in WIN32_KEY_TABLE");
            }
        }
    }

    #[test]
    fn test_ios_coalesce_preserves_fire_edges() {
        use super::ios::coalesce_touch_edges;
        let batch = vec![
            vec![(1, true, 1000, 1000)],
            vec![(1, true, 1200, 1000)], // same mask -> collapses into previous
            vec![(1, true, 1200, 1000), (2, true, 5000, 5000)], // LMB DOWN -> MUST preserve!
            vec![(1, true, 1400, 1000), (2, true, 5000, 5000)], // move while firing -> collapses
            vec![(1, true, 1400, 1000)], // LMB UP -> MUST preserve!
        ];
        let out = coalesce_touch_edges(batch);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0][0].2, 1200);
        assert_eq!(out[1].len(), 2);
        assert_eq!(out[1][0].2, 1400);
        assert_eq!(out[2].len(), 1);
    }

    #[test]
    fn test_qt_afmt_reply_and_hpa1_clock() {
        use super::qt_usb::{build_afmt_reply, build_hpa1_packet, parse_afmt_payload};
        let rply = build_afmt_reply(0x1234);
        assert_eq!(rply.len(), 0x3e); // Exact CastKeyDesktop.exe 62-byte afmt reply!
        assert_eq!(&rply[4..8], b"ylpr");
        let hpa1 = build_hpa1_packet(0x7cd1_193340);
        assert_eq!(u64::from_le_bytes(hpa1[8..16].try_into().unwrap()), 0x7cd1_193340);

        // Verify CoreAudio ASBD scan matching CastKeyDesktop.exe (0x141d75880)
        let mut asbd = Vec::new();
        asbd.extend_from_slice(&[0u8; 4]); // leading header bytes
        asbd.extend_from_slice(&48_000.0f64.to_le_bytes()); // mSampleRate
        asbd.extend_from_slice(b"mcpl"); // 'lpcm' LE
        asbd.extend_from_slice(&0x0Cu32.to_le_bytes()); // flags (signed int)
        asbd.extend_from_slice(&4u32.to_le_bytes()); // bytesPerPacket
        asbd.extend_from_slice(&1u32.to_le_bytes()); // framesPerPacket
        asbd.extend_from_slice(&4u32.to_le_bytes()); // bytesPerFrame
        asbd.extend_from_slice(&2u32.to_le_bytes()); // channels
        asbd.extend_from_slice(&16u32.to_le_bytes()); // bits
        asbd.extend_from_slice(&0u32.to_le_bytes()); // reserved
        let fmt = parse_afmt_payload(&asbd).expect("should parse lpcm ASBD");
        assert_eq!(fmt.sample_rate, 48_000);
        assert_eq!(fmt.channels, 2);
        assert_eq!(fmt.bits_per_channel, 16);
        assert!(!fmt.is_float);
    }

    #[test]
    fn test_qt_go_reply_is_24_bytes() {
        use super::qt_usb::build_go_reply;
        let rply = build_go_reply(0xABCD);
        assert_eq!(rply.len(), 24);
        assert_eq!(u32::from_le_bytes(rply[0..4].try_into().unwrap()), 24);
        assert_eq!(&rply[4..8], b"ylpr");
        assert_eq!(u64::from_le_bytes(rply[8..16].try_into().unwrap()), 0xABCD);
        assert_eq!(u32::from_le_bytes(rply[16..20].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(rply[20..24].try_into().unwrap()), 0);
    }

    #[test]
    fn test_profile_legacy_json_upgrade_ignores_old_keys() {
        let legacy = r#"{
            "aspect": 2.165,
            "buttons": [],
            "joystick": { "up": "w", "down": "s", "left": "a", "right": "d", "x": 0.18, "y": 0.75, "radius": 0.1 },
            "look": { "x": 0.6, "y": 0.5, "radius": 0.5, "sensitivity": 0.0005211, "sensitivityRatioY": 1.0, "smoothing": 0.0, "invertY": false }
        }"#;
        let p: TouchProfile = serde_json::from_str(legacy).expect("legacy profile should upgrade cleanly");
        assert!((p.look.sens_x - 1.0).abs() < 1e-12);
        assert!((p.look.sens_y - 0.65).abs() < 1e-12);
    }

    #[test]
    fn test_fire_button_priority_over_duplicate_keys() {
        let mut p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        p.buttons.clear();
        // 3 duplicate "f" buttons: in locked mode non-fire buttons may ONLY use slot 4!
        // Slot 2 MUST stay 100% exclusive to `mouse_left` fire.
        for i in 0..3 {
            p.buttons.push(super::keymap::KeyButton {
                key: "f".to_string(),
                name: format!("Dup F {i}"),
                x: 0.2 + i as f64 * 0.1,
                y: 0.2,
            });
        }
        p.buttons.push(super::keymap::KeyButton {
            key: "mouse_left".to_string(),
            name: "Fire".to_string(),
            x: 0.14,
            y: 0.58,
        });
        let mut m = InputMapper::new(&p);
        m.set_locked(true, &p);
        let mut keys = HashSet::new();
        keys.insert("f".to_string());
        m.update_buttons_only(&p, &keys);
        assert!(m.slots[2].is_none(), "slot 2 must stay exclusively reserved for mouse_left");
        assert!(m.slots[4].is_some());
        assert!(m.slots[3].is_none(), "slot 3 must stay reserved for camera look");

        // Press LMB while "f" is held on slot 4 -> mouse_left immediately claims exclusive slot 2 without eviction!
        keys.insert("mouse_left".to_string());
        m.update_buttons_only(&p, &keys);
        assert_eq!(m.slots[2], Some((0.14, 0.58)));
        assert!(m.slots[4].is_some(), "holding LMB must not disrupt non-fire button on slot 4");
        assert!(m.slots[3].is_none(), "slot 3 must stay reserved for camera look");
    }

    #[test]
    fn test_fire_and_camera_zone_strictly_separated_in_freefire_profile() {
        use super::keymap::aim_params_for_profile;
        let paths = RuntimePaths::discover();
        let prof = TouchProfile::load(&paths.profiles_dir.join("freefire.json"))
            .expect("load freefire.json");
        let params = aim_params_for_profile(&prof, false);
        let zone = params.camera_zone();
        let fire = prof
            .buttons
            .iter()
            .find(|b| b.key.eq_ignore_ascii_case("mouse_left"))
            .expect("freefire.json must contain mouse_left");
        assert!(
            !zone.is_valid_point(fire.x, fire.y),
            "fire button ({}, {}) must stay excluded from camera zone {:?}",
            fire.x,
            fire.y,
            zone
        );

        let mut m = InputMapper::new(&prof);
        m.set_locked(true, &prof);
        let mut keys = HashSet::new();
        keys.insert("mouse_left".to_string());
        // Sweep aggressively in both directions while firing -> camera stays in zone & never enters fire hitbox
        for dx in [300.0, 300.0, 300.0, -500.0, -500.0, 600.0] {
            m.update_keys(&prof, &keys, (dx, 0.0));
            let look_slot = m.active_look_slot();
            let (lx, ly) = m.slots[look_slot].expect("look slot active");
            assert!(
                zone.is_valid_point(lx, ly),
                "look ({lx}, {ly}) escaped camera zone or entered fire hitbox {:?}",
                zone
            );
            assert_eq!(m.slots[2], Some((fire.x, fire.y)), "fire button must remain pressed on slot 2");
        }
    }

    #[test]
    fn test_audio_resample_48k_to_96k_and_odd_guard() {
        use super::audio::resample_stereo_linear;
        assert!(resample_stereo_linear(&[], 48_000, 96_000).is_empty());
        assert!(resample_stereo_linear(&[0.5], 48_000, 96_000).is_empty());
        // Passthrough truncates trailing odd sample without panicking
        let same = resample_stereo_linear(&[0.1, 0.2, 0.3, 0.4, 0.9], 48_000, 48_000);
        assert_eq!(same, vec![0.1, 0.2, 0.3, 0.4]);
        // 48 kHz -> 96 kHz doubles frame count smoothly
        let up = resample_stereo_linear(&[0.0, 0.0, 1.0, -1.0], 48_000, 96_000);
        assert_eq!(up.len(), 8);
        assert!((up[0] - 0.0).abs() < 1e-6);
        assert!((up[2] - 0.5).abs() < 1e-6 && (up[3] + 0.5).abs() < 1e-6);
        assert!((up[4] - 1.0).abs() < 1e-6 && (up[5] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_scroll_hold_duration_persists() {
        use super::raw_input::SharedInputState;
        use std::time::{Duration, Instant};
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        let mut st = SharedInputState {
            profile: std::sync::Arc::new(p.clone()),
            mapper: InputMapper::new(&p),
            active: true,
            focused: true,
            controls_enabled: true,
            unlocked_pointer: None,
            scroll_holds: std::collections::HashMap::new(),
            touch_tx: None,
            last_sent: Vec::new(),
        };
        st.trigger_scroll_key("wheel_up");
        let mut out1 = HashSet::new();
        st.collect_active_scroll_keys(Instant::now(), &mut out1);
        assert!(out1.contains("wheel_up"));
        // Still active immediately on a second tick (not drained after 1 frame!)
        let mut out2 = HashSet::new();
        st.collect_active_scroll_keys(Instant::now(), &mut out2);
        assert!(out2.contains("wheel_up"));
        // Expires cleanly after hold duration
        std::thread::sleep(Duration::from_millis(40));
        let mut out3 = HashSet::new();
        st.collect_active_scroll_keys(Instant::now(), &mut out3);
        assert!(!out3.contains("wheel_up"));
    }

    #[test]
    fn test_all_profile_jsons_valid_and_no_mojibake() {
        let paths = RuntimePaths::discover();
        let mut count = 0usize;
        for entry in std::fs::read_dir(&paths.profiles_dir).unwrap().flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let prof = TouchProfile::load(&p).expect("profile JSON must parse cleanly");
            for btn in &prof.buttons {
                assert!(
                    !btn.name.contains('Ã') && !btn.name.contains("áº") && !btn.name.contains("Ä‘"),
                    "mojibake in {:?}: {}",
                    p.file_name(),
                    btn.name
                );
            }
            count += 1;
        }
        assert!(count >= 1);
    }

    #[test]
    fn test_linear_1to1_immediate_reversal() {
        use super::aim::BASE_SCREEN_SPAN_PER_COUNT;
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        let mut m = InputMapper::new(&p);
        m.set_locked(true, &p);
        let keys = HashSet::new();
        let x0 = m.slots[1].unwrap().0;
        // Normal flick: exact 1:1 on tick 1
        m.update_keys(&p, &keys, (100.0, 0.0));
        let x1 = m.slots[1].unwrap().0;
        assert!((x1 - x0 - 100.0 * p.look.sens_x * BASE_SCREEN_SPAN_PER_COUNT).abs() < 1e-12);
        // Immediate reversal left responds with exact 1:1 displacement and zero carry lag
        m.update_keys(&p, &keys, (-20.0, 0.0));
        let x2 = m.slots[1].unwrap().0;
        assert!(x2 < x1);
        assert!((x2 - x1 - (-20.0 * p.look.sens_x * BASE_SCREEN_SPAN_PER_COUNT)).abs() < 1e-12);

        // Fast edge-crossing flick triggers atomic swap with carry; reversing clears carry immediately!
        m.update_keys(&p, &keys, (900.0, 0.0));
        assert_eq!(m.active_look_slot(), 3);
        let swapped_x = m.slots[3].unwrap().0;
        assert!(m.has_pending_aim());
        m.update_keys(&p, &keys, (-30.0, 0.0));
        assert!(m.slots[3].unwrap().0 < swapped_x);
        assert!(!m.has_pending_aim());
    }

    #[test]
    fn test_raw_mouse_button_bits_match_table() {
        use super::keymap::{
            fill_keys_from_mask, merge_raw_mouse_buttons, KEY_BIT_MOUSE_LEFT,
            KEY_BIT_MOUSE_MIDDLE, KEY_BIT_MOUSE_RIGHT, KEY_BIT_MOUSE_X1, KEY_BIT_MOUSE_X2,
            WIN32_KEY_TABLE,
        };
        assert_eq!(WIN32_KEY_TABLE[KEY_BIT_MOUSE_LEFT as usize].1, "mouse_left");
        assert_eq!(WIN32_KEY_TABLE[KEY_BIT_MOUSE_RIGHT as usize].1, "mouse_right");
        assert_eq!(WIN32_KEY_TABLE[KEY_BIT_MOUSE_MIDDLE as usize].1, "mouse_middle");
        assert_eq!(WIN32_KEY_TABLE[KEY_BIT_MOUSE_X1 as usize].1, "mouse_x1");
        assert_eq!(WIN32_KEY_TABLE[KEY_BIT_MOUSE_X2 as usize].1, "mouse_x2");

        // Keep keyboard bit 0 ("a") intact while replacing mouse buttons
        let base_mask = 1u64 | (1u64 << KEY_BIT_MOUSE_RIGHT);
        let merged = merge_raw_mouse_buttons(base_mask, 0b0_0101); // LMB + MMB
        let mut keys = HashSet::new();
        fill_keys_from_mask(merged, &mut keys);
        assert!(keys.contains("a"));
        assert!(keys.contains("mouse_left"));
        assert!(keys.contains("mouse_middle"));
        assert!(!keys.contains("mouse_right"));
    }

    #[test]
    fn test_raw_mouse_accumulator_button_flags() {
        use super::raw_input::RawMouseAccumulator;
        let acc = RawMouseAccumulator::default();
        assert_eq!(acc.mouse_buttons_if_seen(), None);
        assert!(!acc.apply_button_flags(0x0400)); // wheel only
        assert_eq!(acc.mouse_buttons_if_seen(), None);
        assert!(acc.apply_button_flags(0x0001)); // LMB down
        assert_eq!(acc.mouse_buttons_if_seen(), Some(0b0_0001));
        assert!(!acc.apply_button_flags(0x0001)); // duplicate down
        assert!(acc.apply_button_flags(0x0004 | 0x0100)); // RMB + X2 down
        assert_eq!(acc.mouse_buttons_if_seen(), Some(0b1_0011));
        acc.clear(); // clear() must NOT erase live held hardware button state
        assert_eq!(acc.mouse_buttons_if_seen(), Some(0b1_0011));
        assert!(acc.apply_button_flags(0x0002)); // LMB up
        assert_eq!(acc.mouse_buttons_if_seen(), Some(0b1_0010));
        assert!(acc.apply_button_flags(0x0008 | 0x0200)); // RMB + X2 up
        assert_eq!(acc.mouse_buttons_if_seen(), Some(0));
    }

    #[test]
    fn test_lmb_drag_shot_never_stutters_look() {
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        let mut m = InputMapper::new(&p);
        m.set_locked(true, &p);
        let mut keys = HashSet::new();
        let start_y = m.slots[1].unwrap().1;
        m.update_keys(&p, &keys, (0.0, -40.0));
        let y1 = m.slots[1].unwrap().1;
        assert!(y1 < start_y);

        // Press LMB via update_buttons_only: slot 1 MUST remain identical and DOWN
        keys.insert("mouse_left".to_string());
        m.update_buttons_only(&p, &keys);
        assert_eq!(m.slots[1].unwrap().1, y1);
        assert!(m.slots[2].is_some());

        // Continue pulling UP while holding LMB: smooth continuous motion, zero lifts!
        m.update_keys(&p, &keys, (0.0, -40.0));
        let y2 = m.slots[1].unwrap().1;
        assert!(y2 < y1);
        assert!(m.slots[2].is_some());

        // Release LMB via update_buttons_only: slot 1 STILL untouched!
        keys.remove("mouse_left");
        m.update_buttons_only(&p, &keys);
        assert_eq!(m.slots[1].unwrap().1, y2);
        assert!(m.slots[2].is_none());
    }

    #[test]
    fn test_orientation_transforms() {
        assert_eq!(map_orientation(0.25, 0.75, "portrait"), (16384, 49151));
        assert_eq!(map_orientation(0.25, 0.75, "portrait-u"), (49151, 16384));
        assert_eq!(map_orientation(0.25, 0.75, "landscape-a"), (16384, 16384));
        assert_eq!(map_orientation(0.25, 0.75, "landscape-b"), (49151, 49151));
    }

    #[test]
    fn test_unlocked_keymap_bluestacks5_mode() {
        let p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        let mut m = InputMapper::new(&p);
        let mut keys = HashSet::new();
        keys.insert("mouse_left".to_string());
        keys.insert("r".to_string());
        keys.insert("w".to_string());
        m.update_unlocked_pointer(Some((0.2, 0.3)));
        m.update_keys(&p, &keys, (10.0, 5.0));
        assert!(m.slots[0].is_some());
        assert!(m.slots[1].is_none());
        assert!(m.slots[2].is_some());
        assert_eq!(m.slots[4], Some((0.2, 0.3)));
    }

    #[test]
    fn test_duplicate_keys_simultaneous_slots() {
        let mut p: TouchProfile = serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap();
        p.buttons.push(super::keymap::KeyButton {
            key: "g".to_string(),
            name: "Dup 1".to_string(),
            x: 0.1,
            y: 0.1,
        });
        p.buttons.push(super::keymap::KeyButton {
            key: "g".to_string(),
            name: "Dup 2".to_string(),
            x: 0.9,
            y: 0.9,
        });
        let mut m = InputMapper::new(&p);
        let mut keys = HashSet::new();
        keys.insert("g".to_string());
        m.update_keys(&p, &keys, (0.0, 0.0));
        assert!(m.slots[2].is_some());
        assert!(m.slots[3].is_some());
    }

    #[test]
    fn test_ffmpeg_dll_decoders_open() {
        let paths = RuntimePaths::discover();
        if !paths.ffmpeg_dir.join("avcodec-62.dll").exists() {
            return;
        }
        let libs = FfmpegLibs::load(&paths.ffmpeg_dir).expect("load ffmpeg libs");
        assert!(VideoDecoder::new(libs.clone(), "hevc").is_ok());
        assert!(VideoDecoder::new(libs, "h264").is_ok());
    }

    #[test]
    fn test_ffmpeg_d3d11va_decoder_opens() {
        let paths = RuntimePaths::discover();
        if !paths.ffmpeg_dir.join("avcodec-62.dll").exists() {
            return;
        }
        let libs = FfmpegLibs::load(&paths.ffmpeg_dir).expect("load ffmpeg libs");
        let dec = VideoDecoder::new(libs, "h264").expect("open h264 decoder");
        println!("h264 is_hw_accelerated={}", dec.is_hw_accelerated());
    }

    #[test]
    fn test_configure_vietnamese_fonts() {
        let ctx = egui::Context::default();
        super::theme::configure_vietnamese_fonts(&ctx);
    }
}
