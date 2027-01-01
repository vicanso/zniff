#![cfg_attr(not(windows), allow(dead_code))]

mod bridge;
mod protocol;
mod routing;
mod windivert;

#[cfg(windows)]
use std::io::BufRead;
use std::io::{self, Write};

fn emit_event(evt: &protocol::HelperEvent) {
    if let Ok(line) = serde_json::to_string(evt) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

#[cfg(windows)]
#[tokio::main(flavor = "current_thread")]
async fn main() {
    use std::sync::{Arc, RwLock};
    use tokio::sync::mpsc;

    let runtime_cfg = Arc::new(RwLock::new(bridge::BridgeRuntimeConfig::default()));
    let filter_cfg = Arc::new(RwLock::new(routing::TargetFilter::default()));
    let redirect_table = Arc::new(routing::RedirectTable::default());

    let table_lookup = Arc::clone(&redirect_table);
    let lookup: bridge::LookupFn =
        Arc::new(move |family, src_port| table_lookup.lookup(family, src_port));

    let bridge = match bridge::BridgeServer::start(Arc::clone(&runtime_cfg), lookup).await {
        Ok(b) => b,
        Err(err) => {
            emit_event(&protocol::HelperEvent::Error {
                message: format!("failed to bind Windows transparent proxy bridge: {err:#}"),
            });
            std::process::exit(1);
        }
    };

    let mut engine = match windivert::native::WinDivertEngine::start(
        bridge.port_v4,
        bridge.port_v6,
        Arc::clone(&filter_cfg),
        Arc::clone(&redirect_table),
    ) {
        Ok(e) => e,
        Err(err) => {
            emit_event(&protocol::HelperEvent::Error {
                message: format!("{err:#}"),
            });
            bridge.stop();
            std::process::exit(1);
        }
    };

    emit_event(&protocol::HelperEvent::Ready {
        bridge_port_v4: bridge.port_v4,
        bridge_port_v6: bridge.port_v6,
    });

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Option<protocol::HelperCommand>>();
    std::thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let Ok(raw) = line else { break };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<protocol::HelperCommand>(trimmed) {
                Ok(cmd) => {
                    let is_stop = matches!(cmd, protocol::HelperCommand::Stop);
                    let _ = cmd_tx.send(Some(cmd));
                    if is_stop {
                        break;
                    }
                }
                Err(err) => {
                    emit_event(&protocol::HelperEvent::Error {
                        message: format!("invalid helper command: {err}"),
                    });
                }
            }
        }
        let _ = cmd_tx.send(None);
    });

    let helper_pid = std::process::id();
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            msg = cmd_rx.recv() => {
                match msg {
                    Some(Some(protocol::HelperCommand::Update(cfg))) => {
                        if let Ok(mut rt) = runtime_cfg.write() {
                            rt.proxy_port = cfg.proxy_port;
                            rt.proxy_auth = cfg.proxy_auth.clone();
                        }
                        if let Ok(mut f) = filter_cfg.write() {
                            *f = routing::TargetFilter::from_config(&cfg, helper_pid);
                        }
                        emit_event(&protocol::HelperEvent::Updated);
                    }
                    Some(Some(protocol::HelperCommand::Ping)) => {
                        emit_event(&protocol::HelperEvent::Pong);
                    }
                    Some(Some(protocol::HelperCommand::Stop)) | Some(None) | None => break,
                }
            }
        }
    }

    engine.stop();
    bridge.stop();
}

#[cfg(not(windows))]
fn main() {
    emit_event(&protocol::HelperEvent::Error {
        message: "zniff-win-helper only runs on Windows hosts".to_string(),
    });
    std::process::exit(1);
}
