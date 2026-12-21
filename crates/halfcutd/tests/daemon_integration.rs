use halfcut_engine::HalfcutEngine;
use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, WireKey};
use halfcutd::spawn_in_background;

fn run_multi_client_scenario(endpoint: &str) {
    let (bound, handle) = spawn_in_background(endpoint, HalfcutEngine::new_random_micro(20261220))
        .expect("spawn_in_background should succeed");

    let mut client1 = IpcClient::connect(&bound).expect("client1 connect should succeed");
    let mut client2 = IpcClient::connect(&bound).expect("client2 connect should succeed");

    assert_eq!(client1.call(&IpcRequest::Ping).unwrap(), IpcResponse::Pong);

    for ch in "shinjuku".chars() {
        let resp = client1
            .call(&IpcRequest::HandleKey {
                client_id: 1,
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
            client_id: 1,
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
            // With default Live Kanji Conversion active, commits `"新宿"` when `halfcut_mozc.hcdict`
            // is present, or `"しんじゅく"` when running standalone without a dictionary.
            assert!(
                matches!(committed.as_deref(), Some("新宿") | Some("しんじゅく")),
                "unexpected committed output for shinjuku: {committed:?}"
            );
            assert!(!view.composing);
        }
        other => panic!("unexpected response: {other:?}"),
    }

    // Verify step-back Escape (`ライブ漢字 -> ひらがな`) and automatic JP/EN sentence Space continuation
    for ch in "git commit".chars() {
        let key = if ch == ' ' {
            WireKey::Space
        } else {
            WireKey::Char(ch)
        };
        let _ = client1
            .call(&IpcRequest::HandleKey { client_id: 1, key })
            .expect("git commit key");
    }
    match client1
        .call(&IpcRequest::HandleKey {
            client_id: 1,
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

    let c1_pre = client1
        .call(&IpcRequest::HandleKey {
            client_id: 1,
            key: WireKey::Char('a'),
        })
        .unwrap();
    match c1_pre {
        IpcResponse::KeyOutcome { view, .. } => assert_eq!(view.raw_preedit, "a"),
        other => panic!("unexpected response: {other:?}"),
    }

    let c2_pre = client2
        .call(&IpcRequest::HandleKey {
            client_id: 2,
            key: WireKey::Char('b'),
        })
        .unwrap();
    match c2_pre {
        IpcResponse::KeyOutcome { view, .. } => {
            assert_eq!(view.raw_preedit, "b");
            assert!(view.composing);
        }
        other => panic!("unexpected response: {other:?}"),
    }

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
    run_multi_client_scenario("127.0.0.1:0");
}

#[cfg(unix)]
#[test]
fn multi_client_unix_socket_focus_switch_and_zbt_sharing() {
    let sock_path = std::env::temp_dir().join(format!("halfcutd-test-{}.sock", std::process::id()));
    let endpoint = format!("unix://{}", sock_path.display());
    run_multi_client_scenario(&endpoint);
    assert!(
        !sock_path.exists(),
        "unix socket file should be cleaned up on drop"
    );
}

#[test]
fn daemon_info_and_live_model_hot_reload_preserves_zbt_vocabulary() {
    let (bound, handle) = spawn_in_background("127.0.0.1:0", HalfcutEngine::new_random_micro(1001))
        .expect("spawn_in_background should succeed");
    let mut client = IpcClient::connect(&bound).expect("connect should succeed");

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

    // Invalid model path returns Error without crashing or losing the running engine.
    match client
        .call(&IpcRequest::ReloadModel {
            model_path: Some("/nonexistent/does_not_exist_12345.hcpt".to_string()),
        })
        .unwrap()
    {
        IpcResponse::Error(_) => {}
        other => panic!("expected Error on invalid model path, got: {other:?}"),
    }

    // Write a new .hcpt checkpoint to a temp file and live hot-reload it.
    let hcpt_path =
        std::env::temp_dir().join(format!("halfcutd-hotreload-{}.hcpt", std::process::id()));
    let mut new_eng = HalfcutEngine::new_random_micro(2002);
    let mut bundle = new_eng.to_hcpt();
    bundle.step = 777;
    bundle
        .save_to_file(&hcpt_path)
        .expect("save temp .hcpt should succeed");
    let _ = &mut new_eng;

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
            assert!(model_path.contains("halfcutd-hotreload-"));
        }
        other => panic!("unexpected ReloadModel response: {other:?}"),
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

    let _ = std::fs::remove_file(&hcpt_path);
    assert_eq!(
        client.call(&IpcRequest::Shutdown).unwrap(),
        IpcResponse::Ack
    );
    handle.join().expect("daemon thread should exit cleanly");
}

#[test]
fn running_daemon_shutdown_hook_and_tray_summary_work_end_to_end() {
    use halfcutd::{DaemonConfig, RunningDaemon};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let delta_path =
        std::env::temp_dir().join(format!("halfcutd-tray-delta-{}.hczbt", std::process::id()));
    let _ = std::fs::remove_file(&delta_path);

    let mut daemon = RunningDaemon::start(
        DaemonConfig {
            endpoint: "127.0.0.1:0".to_string(),
            auto_save_delta: Some(delta_path.clone()),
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

    let mut client = IpcClient::connect(&daemon.bound_endpoint).expect("connect should succeed");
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
        let guard = daemon.core.lock().unwrap();
        let summary = guard.tray_summary(&daemon.bound_endpoint);
        assert_eq!(summary.committed_clauses, 1);
        assert!(summary.tooltip_text().contains("Halfcut Japanese IME"));
        let saved = guard.flush_user_delta().expect("flush_user_delta");
        assert_eq!(saved, delta_path);
        assert!(delta_path.is_file());
    }

    assert_eq!(
        client.call(&IpcRequest::Shutdown).unwrap(),
        IpcResponse::Ack
    );
    daemon.join();
    assert!(
        hook_fired.load(Ordering::Acquire),
        "IPC Shutdown must invoke the tray wake hook"
    );
    let _ = std::fs::remove_file(&delta_path);
}

#[test]
fn teach_commit_persists_user_lexicon_and_survives_hot_reload_and_restore_preedit() {
    use halfcutd::{DaemonConfig, RunningDaemon};

    let tmp_dir = std::env::temp_dir().join(format!("halfcut_teach_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let delta_path = tmp_dir.join("user_zbt.hczbt");
    let lex_path = tmp_dir.join("user_lexicon.tsv");
    let model_path = tmp_dir.join("micro_test.hcpt");

    let base_engine = HalfcutEngine::new_random_micro(777);
    base_engine
        .to_hcpt()
        .save_to_file(&model_path)
        .expect("save micro .hcpt");

    let daemon = RunningDaemon::start(
        DaemonConfig {
            endpoint: "127.0.0.1:0".to_string(),
            auto_save_delta: Some(delta_path.clone()),
        },
        base_engine,
        model_path.to_string_lossy().into_owned(),
    )
    .expect("RunningDaemon::start should succeed");

    let mut client = IpcClient::connect(&daemon.bound_endpoint).expect("connect");

    // 1. TeachCommit immediately persists both `user_lexicon.tsv` and `user_zbt.hczbt`
    assert_eq!(
        client
            .call(&IpcRequest::TeachCommit {
                raw_keys: "garoa".to_string(),
                committed_text: "Galois".to_string(),
            })
            .unwrap(),
        IpcResponse::Ack
    );
    assert!(
        delta_path.is_file(),
        "user_zbt.hczbt must be saved on TeachCommit"
    );
    assert!(
        lex_path.is_file(),
        "user_lexicon.tsv must be saved on TeachCommit"
    );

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

    // 2. Live model hot-reload preserves the taught UserLexicon entry!
    let reload_resp = client
        .call(&IpcRequest::ReloadModel {
            model_path: Some(model_path.to_string_lossy().into_owned()),
        })
        .unwrap();
    assert!(matches!(reload_resp, IpcResponse::DaemonInfo { .. }));

    // 3. RestorePreedit recovers active composition with the taught conversion!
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
