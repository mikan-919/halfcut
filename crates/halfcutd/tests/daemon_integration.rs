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
            assert_eq!(committed.as_deref(), Some("しんじゅく"));
            assert!(!view.composing);
        }
        other => panic!("unexpected response: {other:?}"),
    }

    match client2.call(&IpcRequest::GetStats).unwrap() {
        IpcResponse::Stats {
            state_bytes,
            committed_clauses,
            zbt_updates,
            ..
        } => {
            assert!(state_bytes > 0);
            assert_eq!(committed_clauses, 1);
            assert_eq!(zbt_updates, 1);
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
