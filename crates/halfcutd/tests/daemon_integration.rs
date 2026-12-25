use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use halfcut_engine::HalfcutEngine;
use halfcut_ipc::{
    IpcClient, IpcRequest, IpcResponse, WireImeConfig, WireInputMethod, WireKey, WireKeymapPreset,
    WirePunctuationStyle, WireSpaceWidth, WireUserPos,
};
use halfcutd::{
    DaemonConfig, DaemonCore, MAX_CLIENT_SNAPSHOTS, RunningDaemon, spawn_in_background_with_token,
};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "halfcutd-{label}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn run_multi_client_scenario(endpoint: &str, check_unix_mode: bool) {
    let token = [0x3Cu8; 32];
    let (bound, handle) = spawn_in_background_with_token(
        endpoint,
        HalfcutEngine::new_random_micro(20261220),
        Some(token),
    )
    .expect("spawn_in_background_with_token should succeed");

    #[cfg(unix)]
    if check_unix_mode {
        use std::os::unix::fs::PermissionsExt;
        let raw_path = bound.strip_prefix("unix://").unwrap_or(&bound);
        let mode = std::fs::metadata(raw_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "unix socket must be owner-only (0600)");
    }
    let _ = check_unix_mode;

    let mut client1 = IpcClient::connect_authenticated(&bound, token)
        .expect("client1 authenticated connect should succeed");
    let mut client2 = IpcClient::connect_authenticated(&bound, token)
        .expect("client2 authenticated connect should succeed");

    assert_eq!(client1.call(&IpcRequest::Ping).unwrap(), IpcResponse::Pong);

    // Use large 64-bit client IDs (HWND/TSF style)
    let c1_id: u64 = (1u64 << 36) | 1;
    let c2_id: u64 = (1u64 << 36) | 2;

    for ch in "shinjuku".chars() {
        let resp = client1
            .call(&IpcRequest::HandleKey {
                client_id: c1_id,
                key: WireKey::Char(ch),
            })
            .expect("handle_key char");
        match resp {
            IpcResponse::KeyOutcome {
                pass_through,
                committed,
                view,
            } => {
                assert!(!pass_through);
                assert!(committed.is_none());
                assert!(view.composing);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    let commit_resp = client1
        .call(&IpcRequest::HandleKey {
            client_id: c1_id,
            key: WireKey::Enter,
        })
        .expect("handle_key enter");
    match commit_resp {
        IpcResponse::KeyOutcome {
            pass_through,
            committed,
            view,
        } => {
            assert!(!pass_through);
            assert!(
                matches!(committed.as_deref(), Some("新宿") | Some("しんじゅく")),
                "unexpected committed output for shinjuku: {committed:?}"
            );
            assert!(!view.composing);
        }
        other => panic!("unexpected response: {other:?}"),
    }

    for ch in "git commit".chars() {
        let key = if ch == ' ' {
            WireKey::Space
        } else {
            WireKey::Char(ch)
        };
        let _ = client1
            .call(&IpcRequest::HandleKey {
                client_id: c1_id,
                key,
            })
            .expect("git commit key");
    }
    match client1
        .call(&IpcRequest::HandleKey {
            client_id: c1_id,
            key: WireKey::Enter,
        })
        .expect("enter git commit")
    {
        IpcResponse::KeyOutcome { committed, .. } => {
            assert_eq!(committed.as_deref(), Some("git commit"));
        }
        other => panic!("unexpected response: {other:?}"),
    }

    assert_eq!(
        client2.call(&IpcRequest::GetImeMode).unwrap(),
        IpcResponse::ImeMode {
            live_conversion: true,
            auto_jpen: true,
        }
    );

    match client2.call(&IpcRequest::GetStats).unwrap() {
        IpcResponse::Stats {
            state_bytes,
            committed_clauses,
            zbt_updates,
            ..
        } => {
            assert!(state_bytes > 0);
            assert_eq!(committed_clauses, 2);
            assert_eq!(zbt_updates, 2);
        }
        other => panic!("unexpected stats response: {other:?}"),
    }

    // Multi-client independent preedit: type in client1 ("a"), switch to client2 ("b"),
    // then return to client1 ("k") and verify client1 STILL has "ak" intact!
    match client1
        .call(&IpcRequest::HandleKey {
            client_id: c1_id,
            key: WireKey::Char('a'),
        })
        .unwrap()
    {
        IpcResponse::KeyOutcome { view, .. } => assert_eq!(view.raw_preedit, "a"),
        other => panic!("unexpected response: {other:?}"),
    }

    match client2
        .call(&IpcRequest::HandleKey {
            client_id: c2_id,
            key: WireKey::Char('b'),
        })
        .unwrap()
    {
        IpcResponse::KeyOutcome { view, .. } => {
            assert_eq!(view.raw_preedit, "b");
            assert!(view.composing);
        }
        other => panic!("unexpected response: {other:?}"),
    }

    match client1
        .call(&IpcRequest::HandleKey {
            client_id: c1_id,
            key: WireKey::Char('k'),
        })
        .unwrap()
    {
        IpcResponse::KeyOutcome { view, .. } => {
            assert_eq!(
                view.raw_preedit, "ak",
                "switching to client2 and back must preserve client1 preedit"
            );
            assert!(view.composing);
        }
        other => panic!("unexpected response: {other:?}"),
    }

    match client2
        .call(&IpcRequest::HandleKey {
            client_id: c2_id,
            key: WireKey::Char('a'),
        })
        .unwrap()
    {
        IpcResponse::KeyOutcome { view, .. } => {
            assert_eq!(
                view.raw_preedit, "ba",
                "client2 preedit must remain independent from client1"
            );
        }
        other => panic!("unexpected response: {other:?}"),
    }

    // Shared ZBT vocabulary learned by client2 is immediately visible to client1
    assert_eq!(
        client2
            .call(&IpcRequest::CommitExplicit {
                raw_keys: "shibuya".to_string(),
                committed_text: "渋谷".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );

    match client1
        .call(&IpcRequest::ConvertOnce {
            raw_keys: "shibuya".to_string(),
            top_k: 2,
        })
        .unwrap()
    {
        IpcResponse::Candidates(cands) => {
            assert_eq!(cands.first().map(String::as_str), Some("渋谷"));
        }
        other => panic!("unexpected candidates response: {other:?}"),
    }

    assert_eq!(
        client2.call(&IpcRequest::Shutdown).unwrap(),
        IpcResponse::Ack
    );
    handle.join().expect("daemon thread should exit cleanly");
}

#[test]
fn multi_client_tcp_focus_switch_and_zbt_sharing() {
    run_multi_client_scenario("127.0.0.1:0", false);
}

#[cfg(windows)]
#[test]
fn multi_client_windows_named_pipe_focus_switch_and_zbt_sharing() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let endpoint = format!(
        r"pipe://\\.\pipe\halfcutd-test-{}-{nanos}",
        std::process::id()
    );
    run_multi_client_scenario(&endpoint, false);
}

#[cfg(unix)]
#[test]
fn multi_client_unix_socket_focus_switch_and_zbt_sharing() {
    let dir = PathBuf::from(format!("/tmp/hcd-u-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create short unix socket dir");
    let sock_path = dir.join("d.sock");
    let endpoint = format!("unix://{}", sock_path.display());
    run_multi_client_scenario(&endpoint, true);
    assert!(
        !sock_path.exists(),
        "unix socket file should be cleaned up on drop"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "unix socket parent dir must be 0700");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auth_enforcement_and_save_delta_path_traversal_protection() {
    let dir = unique_temp_dir("auth-save");
    let delta_path = dir.join("user_zbt.hczbt");
    let token = [0x5Au8; 32];

    let daemon = RunningDaemon::start(
        DaemonConfig {
            endpoint: "127.0.0.1:0".to_string(),
            auto_save_delta: Some(delta_path.clone()),
            auth_token: Some(token),
        },
        HalfcutEngine::new_random_micro(4040),
        "<auth-test>",
    )
    .expect("start daemon");

    // 1. Unauthenticated connection: Ping allowed, everything else denied
    let mut raw = IpcClient::connect_raw(&daemon.bound_endpoint).expect("raw connect");
    assert_eq!(raw.call(&IpcRequest::Ping).unwrap(), IpcResponse::Pong);
    assert!(matches!(
        raw.call(&IpcRequest::GetConfig).unwrap(),
        IpcResponse::Error(_)
    ));
    assert!(matches!(
        raw.call(&IpcRequest::HandleKey {
            client_id: 1,
            key: WireKey::Char('a'),
        })
        .unwrap(),
        IpcResponse::Error(_)
    ));
    assert!(matches!(
        raw.call(&IpcRequest::Shutdown).unwrap(),
        IpcResponse::Error(_)
    ));

    // 2. Wrong token rejected
    let mut wrong_tok = token;
    wrong_tok[0] ^= 0xFF;
    assert!(matches!(
        raw.call(&IpcRequest::Authenticate { token: wrong_tok }).unwrap(),
        IpcResponse::Error(_)
    ));
    assert!(matches!(
        raw.call(&IpcRequest::Shutdown).unwrap(),
        IpcResponse::Error(_)
    ));

    // 3. Valid token succeeds
    assert_eq!(
        raw.call(&IpcRequest::Authenticate { token }).unwrap(),
        IpcResponse::Ack
    );

    // 4. Path traversal / arbitrary path SaveDelta MUST be rejected
    let outside_path = std::env::temp_dir().join(format!("halfcut-evil-{}.hczbt", std::process::id()));
    let _ = std::fs::remove_file(&outside_path);
    for bad in [
        outside_path.to_string_lossy().into_owned(),
        "../evil.hczbt".to_string(),
        "sub/evil.hczbt".to_string(),
        r"C:\evil.hczbt".to_string(),
        r"sub\evil.hczbt".to_string(),
    ] {
        assert!(
            matches!(
                raw.call(&IpcRequest::SaveDelta { path: bad.clone() }).unwrap(),
                IpcResponse::Error(_)
            ),
            "SaveDelta must reject unsafe path: {bad}"
        );
    }
    assert!(!outside_path.exists());

    // 5. Empty path saves to default `user_zbt.hczbt`, plain filename saves under `user_data_dir`
    assert_eq!(
        raw.call(&IpcRequest::SaveDelta {
            path: String::new(),
        })
        .unwrap(),
        IpcResponse::Ack
    );
    assert!(delta_path.is_file());

    assert_eq!(
        raw.call(&IpcRequest::SaveDelta {
            path: "manual_backup.hczbt".to_string(),
        })
        .unwrap(),
        IpcResponse::Ack
    );
    assert!(dir.join("manual_backup.hczbt").is_file());

    assert_eq!(raw.call(&IpcRequest::Shutdown).unwrap(), IpcResponse::Ack);
    daemon.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn daemon_info_and_live_model_hot_reload_preserves_zbt_and_preedit() {
    let dir = unique_temp_dir("hotreload");
    let token = [0x11u8; 32];
    let (bound, handle) = spawn_in_background_with_token(
        "127.0.0.1:0",
        HalfcutEngine::new_random_micro(1001),
        Some(token),
    )
    .expect("spawn_in_background_with_token should succeed");
    let mut client = IpcClient::connect_authenticated(&bound, token).expect("connect");

    match client.call(&IpcRequest::GetDaemonInfo).unwrap() {
        IpcResponse::DaemonInfo {
            version,
            preset,
            state_bytes,
            ..
        } => {
            assert!(!version.is_empty());
            assert!(!preset.is_empty());
            assert!(state_bytes > 0);
        }
        other => panic!("unexpected GetDaemonInfo response: {other:?}"),
    }

    // Learn a user proper noun in ZBT before hot-reloading weights.
    assert_eq!(
        client
            .call(&IpcRequest::CommitExplicit {
                raw_keys: "kamakuradaibutsu".to_string(),
                committed_text: "鎌倉大仏".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );

    // Start an uncommitted preedit before hot-reloading.
    assert!(matches!(
        client
            .call(&IpcRequest::HandleKey {
                client_id: 99,
                key: WireKey::Char('k'),
            })
            .unwrap(),
        IpcResponse::KeyOutcome { .. }
    ));

    // Invalid model path or bad extension or `..` returns Error without crashing.
    for bad in [
        "/nonexistent/does_not_exist_12345.hcpt".to_string(),
        dir.join("model.bin").to_string_lossy().into_owned(),
        dir.join("..").join("evil.hcpt").to_string_lossy().into_owned(),
    ] {
        assert!(matches!(
            client
                .call(&IpcRequest::ReloadModel {
                    model_path: Some(bad),
                })
                .unwrap(),
            IpcResponse::Error(_)
        ));
    }

    // Write a new .hcpt checkpoint and live hot-reload it.
    let hcpt_path = dir.join("halfcutd-hotreload.hcpt");
    let new_eng = HalfcutEngine::new_random_micro(2002);
    let mut bundle = new_eng.to_hcpt();
    bundle.step = 777;
    bundle.save_to_file(&hcpt_path).expect("save temp .hcpt");

    match client
        .call(&IpcRequest::ReloadModel {
            model_path: Some(hcpt_path.to_string_lossy().into_owned()),
        })
        .unwrap()
    {
        IpcResponse::DaemonInfo {
            model_path, step, ..
        } => {
            assert_eq!(step, 777);
            assert!(model_path.contains("halfcutd-hotreload"));
        }
        other => panic!("unexpected ReloadModel response: {other:?}"),
    }

    // Active client preedit survived hot-reload!
    match client
        .call(&IpcRequest::HandleKey {
            client_id: 99,
            key: WireKey::Char('a'),
        })
        .unwrap()
    {
        IpcResponse::KeyOutcome { view, .. } => {
            assert_eq!(view.raw_preedit, "ka");
        }
        other => panic!("unexpected KeyOutcome after reload: {other:?}"),
    }

    // Previously committed ZBT proper noun survives the live model hot-reload!
    match client
        .call(&IpcRequest::ConvertOnce {
            raw_keys: "kamakuradaibutsu".to_string(),
            top_k: 2,
        })
        .unwrap()
    {
        IpcResponse::Candidates(cands) => {
            assert_eq!(cands.first().map(String::as_str), Some("鎌倉大仏"));
        }
        other => panic!("unexpected ConvertOnce response: {other:?}"),
    }

    assert_eq!(client.call(&IpcRequest::Shutdown).unwrap(), IpcResponse::Ack);
    handle.join().expect("daemon thread should exit cleanly");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn running_daemon_shutdown_hook_and_tray_summary_work_end_to_end() {
    let dir = unique_temp_dir("tray");
    let delta_path = dir.join("user_zbt.hczbt");
    let token = [0x22u8; 32];

    let mut daemon = RunningDaemon::start(
        DaemonConfig {
            endpoint: "127.0.0.1:0".to_string(),
            auto_save_delta: Some(delta_path.clone()),
            auth_token: Some(token),
        },
        HalfcutEngine::new_random_micro(3030),
        "<tray-test-micro>",
    )
    .expect("RunningDaemon::start should succeed");

    let hook_fired = Arc::new(AtomicBool::new(false));
    let hook_fired_clone = Arc::clone(&hook_fired);
    daemon.set_on_shutdown_hook(Box::new(move || {
        hook_fired_clone.store(true, Ordering::Release);
    }));

    let mut client = IpcClient::connect_authenticated(&daemon.bound_endpoint, token)
        .expect("connect should succeed");
    assert_eq!(
        client
            .call(&IpcRequest::CommitExplicit {
                raw_keys: "shibuya".to_string(),
                committed_text: "渋谷".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );

    {
        let mut guard = daemon.core.lock().unwrap();
        guard.set_incognito_mode(true).expect("toggle incognito");
        let summary = guard.tray_summary(&daemon.bound_endpoint);
        assert_eq!(summary.committed_clauses, 1);
        assert!(summary.incognito_mode);
        assert!(summary.tooltip_text().contains("シークレット"));
        let saved = guard.flush_user_delta().expect("flush_user_delta");
        assert_eq!(saved, delta_path);
        assert!(delta_path.is_file());
        assert!(dir.join("config.toml").is_file());
    }

    assert_eq!(client.call(&IpcRequest::Shutdown).unwrap(), IpcResponse::Ack);
    daemon.join();
    assert!(
        hook_fired.load(Ordering::Acquire),
        "IPC Shutdown must invoke the tray wake hook"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn teach_commit_persists_user_lexicon_and_survives_hot_reload_and_restore_preedit() {
    let tmp_dir = unique_temp_dir("teach");
    let delta_path = tmp_dir.join("user_zbt.hczbt");
    let lex_path = tmp_dir.join("user_lexicon.tsv");
    let hist_path = tmp_dir.join("user_history.tsv");
    let model_path = tmp_dir.join("micro_test.hcpt");
    let token = [0x33u8; 32];

    let base_engine = HalfcutEngine::new_random_micro(777);
    base_engine
        .to_hcpt()
        .save_to_file(&model_path)
        .expect("save micro .hcpt");

    let daemon = RunningDaemon::start(
        DaemonConfig {
            endpoint: "127.0.0.1:0".to_string(),
            auto_save_delta: Some(delta_path.clone()),
            auth_token: Some(token),
        },
        base_engine,
        model_path.to_string_lossy().into_owned(),
    )
    .expect("RunningDaemon::start should succeed");

    let mut client = IpcClient::connect_authenticated(&daemon.bound_endpoint, token).expect("connect");

    assert_eq!(
        client
            .call(&IpcRequest::TeachCommit {
                raw_keys: "garoa".to_string(),
                committed_text: "Galois".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );
    assert!(delta_path.is_file());
    assert!(lex_path.is_file());
    assert!(hist_path.is_file());

    let IpcResponse::Candidates(cands) = client
        .call(&IpcRequest::ConvertOnce {
            raw_keys: "garoa".to_string(),
            top_k: 4,
        })
        .unwrap()
    else {
        panic!("expected Candidates");
    };
    assert_eq!(cands.first().map(String::as_str), Some("Galois"));

    let reload_resp = client
        .call(&IpcRequest::ReloadModel {
            model_path: Some(model_path.to_string_lossy().into_owned()),
        })
        .unwrap();
    assert!(matches!(reload_resp, IpcResponse::DaemonInfo { .. }));

    let IpcResponse::KeyOutcome { view, .. } = client
        .call(&IpcRequest::RestorePreedit {
            client_id: 1,
            raw_keys: "garoa".to_string(),
        })
        .unwrap()
    else {
        panic!("expected KeyOutcome from RestorePreedit");
    };
    assert!(view.composing);
    assert_eq!(view.display_preedit, "Galois");

    let _ = client.call(&IpcRequest::Shutdown).unwrap();
    daemon.join();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn config_user_lexicon_crud_mozc_io_reconvert_delete_history_and_reset_learning() {
    let dir = unique_temp_dir("full-ipc");
    let delta_path = dir.join("user_zbt.hczbt");
    let token = [0x77u8; 32];

    let daemon = RunningDaemon::start(
        DaemonConfig {
            endpoint: "127.0.0.1:0".to_string(),
            auto_save_delta: Some(delta_path.clone()),
            auth_token: Some(token),
        },
        HalfcutEngine::new_random_micro(5050),
        "<full-ipc-test>",
    )
    .expect("start daemon");
    let mut client = IpcClient::connect_authenticated(&daemon.bound_endpoint, token).expect("connect");

    // 1. GetConfig / SetConfig + config.toml persistence
    let new_cfg = WireImeConfig {
        live_conversion: false,
        auto_jpen: true,
        prediction_enabled: false,
        special_convert_enabled: true,
        incognito_mode: false,
        initial_ime_enabled: true,
        ctrl_double_tap_teach: false,
        input_method: WireInputMethod::JisKana,
        keymap_preset: WireKeymapPreset::Atok,
        punctuation_style: WirePunctuationStyle::CommaPeriod,
        space_width: WireSpaceWidth::Full,
        show_annotations: false,
        candidates_per_page: 7,
        excluded_apps: vec!["KeePassXC.exe".to_string()],
    };
    assert_eq!(
        client.call(&IpcRequest::SetConfig(new_cfg.clone())).unwrap(),
        IpcResponse::Ack
    );
    assert_eq!(
        client.call(&IpcRequest::GetConfig).unwrap(),
        IpcResponse::Config(new_cfg.clone())
    );
    assert!(dir.join("config.toml").is_file());

    // 2. User lexicon CRUD + Mozc import/export
    assert_eq!(
        client
            .call(&IpcRequest::AddUserLexiconEntry {
                raw_key: "halfcut".to_string(),
                reading_hira: "はーふかっと".to_string(),
                surface: "Halfcut".to_string(),
                pos: WireUserPos::ProperNoun,
                comment: "IME".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );

    let mozc_tsv = "みかん\t蜜柑\t名詞\tfruit\nてすと\t試験\tサ変名詞\t\n";
    assert_eq!(
        client
            .call(&IpcRequest::ImportUserLexicon {
                content: mozc_tsv.to_string(),
            })
            .unwrap(),
        IpcResponse::ImportedCount(2)
    );

    match client.call(&IpcRequest::ListUserLexicon).unwrap() {
        IpcResponse::UserLexicon(entries) => {
            assert_eq!(entries.len(), 3);
            assert!(entries.iter().any(|e| e.surface == "Halfcut"));
            assert!(entries.iter().any(|e| e.surface == "蜜柑"));
            assert!(entries.iter().any(|e| e.surface == "試験"));
        }
        other => panic!("unexpected ListUserLexicon response: {other:?}"),
    }

    match client
        .call(&IpcRequest::ExportUserLexicon {
            format: "mozc".to_string(),
        })
        .unwrap()
    {
        IpcResponse::ExportedText(text) => {
            assert!(text.contains("はーふかっと\tHalfcut\t固有名詞"));
            assert!(text.contains("てすと\t試験\t名詞サ変"));
        }
        other => panic!("unexpected ExportUserLexicon response: {other:?}"),
    }

    assert_eq!(
        client
            .call(&IpcRequest::RemoveUserLexiconEntry {
                reading_or_raw: "みかん".to_string(),
                surface: "蜜柑".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );
    match client.call(&IpcRequest::ListUserLexicon).unwrap() {
        IpcResponse::UserLexicon(entries) => {
            assert_eq!(entries.len(), 2);
            assert!(!entries.iter().any(|e| e.surface == "蜜柑"));
        }
        other => panic!("unexpected ListUserLexicon response: {other:?}"),
    }

    // 3. Reconvert using user lexicon reverse lookup
    match client
        .call(&IpcRequest::Reconvert {
            client_id: 77,
            surface: "Halfcut".to_string(),
        })
        .unwrap()
    {
        IpcResponse::KeyOutcome { view, .. } => {
            assert!(view.selecting);
            assert_eq!(view.raw_preedit, "はーふかっと");
            assert!(!view.candidates.is_empty());
        }
        other => panic!("unexpected Reconvert response: {other:?}"),
    }

    // 4. DeleteCandidateHistory and ResetLearning
    assert_eq!(
        client
            .call(&IpcRequest::TeachCommit {
                raw_keys: "neko".to_string(),
                committed_text: "猫".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );
    assert_eq!(
        client
            .call(&IpcRequest::DeleteCandidateHistory {
                reading: "ねこ".to_string(),
                surface: "猫".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );

    assert_eq!(
        client
            .call(&IpcRequest::CommitExplicit {
                raw_keys: "toukyou".to_string(),
                committed_text: "東京".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );
    assert_eq!(
        client.call(&IpcRequest::ResetLearning).unwrap(),
        IpcResponse::Ack
    );
    // ResetLearning clears ZBT updates while preserving registered user lexicon entries
    match client.call(&IpcRequest::GetStats).unwrap() {
        IpcResponse::Stats { zbt_updates, .. } => assert_eq!(zbt_updates, 0),
        other => panic!("unexpected Stats response: {other:?}"),
    }
    match client.call(&IpcRequest::ListUserLexicon).unwrap() {
        IpcResponse::UserLexicon(entries) => {
            assert!(entries.iter().any(|e| e.surface == "Halfcut"));
        }
        other => panic!("unexpected ListUserLexicon response: {other:?}"),
    }

    // 5. Client incognito and surrounding text
    assert_eq!(
        client
            .call(&IpcRequest::SetClientIncognito {
                client_id: 55,
                incognito: true,
            })
            .unwrap(),
        IpcResponse::Ack
    );
    assert_eq!(
        client
            .call(&IpcRequest::SetSurroundingText {
                client_id: 55,
                before: "今日は".to_string(),
                after: "です。".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );

    assert_eq!(client.call(&IpcRequest::Shutdown).unwrap(), IpcResponse::Ack);
    daemon.join();

    // 6. Restart daemon from same directory and verify config + user lexicon persisted
    let daemon2 = RunningDaemon::start(
        DaemonConfig {
            endpoint: "127.0.0.1:0".to_string(),
            auto_save_delta: Some(delta_path),
            auth_token: Some(token),
        },
        HalfcutEngine::new_random_micro(5050),
        "<full-ipc-test-restart>",
    )
    .expect("restart daemon");
    let mut client2 =
        IpcClient::connect_authenticated(&daemon2.bound_endpoint, token).expect("connect2");
    assert_eq!(
        client2.call(&IpcRequest::GetConfig).unwrap(),
        IpcResponse::Config(new_cfg)
    );
    match client2.call(&IpcRequest::ListUserLexicon).unwrap() {
        IpcResponse::UserLexicon(entries) => {
            assert!(entries.iter().any(|e| e.surface == "Halfcut"));
        }
        other => panic!("unexpected ListUserLexicon response: {other:?}"),
    }
    assert_eq!(client2.call(&IpcRequest::Shutdown).unwrap(), IpcResponse::Ack);
    daemon2.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_zbt_delta_recovers_from_backup_or_quarantines_without_crashing() {
    // Case A: valid `.bak`, corrupt main `user_zbt.hczbt`
    let dir_a = unique_temp_dir("corrupt-bak");
    let delta_a = dir_a.join("user_zbt.hczbt");
    let bak_a = dir_a.join("user_zbt.hczbt.bak");

    let mut eng = HalfcutEngine::new_random_micro(8080);
    eng.commit_clause(b"kamakuradaibutsu", "鎌倉大仏");
    let good_delta = eng.export_zbt_delta();
    assert!(good_delta.commit_count > 0);
    good_delta.save_to_file(&bak_a).expect("write good .bak");
    std::fs::write(&delta_a, b"CORRUPTED_GARBAGE_BYTES").expect("write corrupt main");

    let mut core_a = DaemonCore::new(HalfcutEngine::new_random_micro(8080), Some(delta_a));
    match core_a.handle_request(IpcRequest::ConvertOnce {
        raw_keys: "kamakuradaibutsu".to_string(),
        top_k: 2,
    }) {
        (IpcResponse::Candidates(cands), false) => {
            assert_eq!(
                cands.first().map(String::as_str),
                Some("鎌倉大仏"),
                "DaemonCore must recover ZBT vocabulary from .bak when main file is corrupt"
            );
        }
        other => panic!("unexpected ConvertOnce response: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir_a);

    // Case B: corrupt main file with no `.bak` -> quarantines to `.corrupt` and starts cleanly
    let dir_b = unique_temp_dir("corrupt-nobak");
    let delta_b = dir_b.join("user_zbt.hczbt");
    let corrupt_b = dir_b.join("user_zbt.hczbt.corrupt");
    std::fs::write(&delta_b, b"NOT_A_VALID_HCZBT").expect("write corrupt main");

    let core_b = DaemonCore::new(HalfcutEngine::new_random_micro(8080), Some(delta_b));
    match core_b.daemon_info_response() {
        IpcResponse::DaemonInfo { zbt_updates, .. } => {
            assert_eq!(zbt_updates, 0);
        }
        other => panic!("unexpected DaemonInfo: {other:?}"),
    }
    assert!(
        corrupt_b.is_file(),
        "corrupted user_zbt.hczbt without valid .bak must be quarantined to .corrupt"
    );
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn multi_client_lru_is_bounded() {
    let mut core = DaemonCore::new(HalfcutEngine::new_random_micro(9090), None);
    for id in 1u64..=80 {
        let _ = core.handle_request(IpcRequest::HandleKey {
            client_id: id,
            key: WireKey::Char('a'),
        });
    }
    assert!(
        core.cached_client_count() <= MAX_CLIENT_SNAPSHOTS,
        "cached snapshots must stay bounded at {MAX_CLIENT_SNAPSHOTS}, got {}",
        core.cached_client_count()
    );
}
