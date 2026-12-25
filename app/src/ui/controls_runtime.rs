#[allow(unused_imports)]
use super::*;

struct ControlsSeed {
    status: StatusMsg,
    ca_status: ca::CaStatus,
    active_external_ca: Option<ca::ExternalCaSummary>,
    use_system_proxy: bool,
    listen_all: bool,
    update_state: UpdateState,
    saved: config::Config,
    config_error: Option<String>,
    config_path: String,
}

fn build_controls(hub: Arc<Hub>, seed: ControlsSeed) -> Arc<Controls> {
    Arc::new(Controls {
        hub,
        capture: Mutex::new(None),
        status: Mutex::new(seed.status),
        running: Mutex::new(false),
        listen: Mutex::new(String::new()),
        listen_port: Mutex::new(load_listen_port()),
        ca_status: Mutex::new(seed.ca_status),
        active_external_ca: Mutex::new(seed.active_external_ca),
        external_cas: Mutex::new(Vec::new()),
        use_system_proxy: Mutex::new(seed.use_system_proxy),
        proxy_applied: Mutex::new(false),
        ops: Mutex::new(()),
        listen_all: Mutex::new(seed.listen_all),
        update_state: Mutex::new(seed.update_state),
        redact_export: Mutex::new(seed.saved.redact_export),
        redact_strict: Mutex::new(seed.saved.redact_strict),
        redact_fields: Mutex::new(seed.saved.redact_fields),
        relay_url: Mutex::new(seed.saved.relay_url),
        relay_token: Mutex::new(seed.saved.relay_token),
        #[cfg(not(target_arch = "wasm32"))]
        relay_push: Mutex::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        reverse_capture: Mutex::new(None),
        #[cfg(not(target_arch = "wasm32"))]
        reverse_error: Mutex::new(String::new()),
        toast_seq: std::sync::atomic::AtomicU64::new(0),
        toast_queue: Mutex::new(Vec::new()),
        config_error: Mutex::new(seed.config_error),
        config_path: Mutex::new(seed.config_path),
        pending_replay_diff: Mutex::new(None),
        pending_action_run: Mutex::new(None),
        session_tabs: Mutex::new(SessionTabsStore::new()),
    })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn open_controls() -> Arc<Controls> {
    let hub = Arc::new(new_desktop_hub(Arc::new(Ca::unavailable())).expect("hub"));
    build_controls(
        hub,
        ControlsSeed {
            status: StatusMsg::Idle,
            ca_status: ca::CaStatus::NotInstalled,
            active_external_ca: None,
            use_system_proxy: false,
            listen_all: false,
            update_state: UpdateState::default(),
            saved: config::Config::default_for(false),
            config_error: None,
            config_path: String::new(),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn apply_startup_external_ca(hub: &Hub, saved: &config::Config) -> Option<String> {
    if saved.external_ca.is_empty() {
        return None;
    }
    let res = external_ca::load_trusted_candidate(&saved.external_ca)
        .and_then(|ext| hub.ca.switch_to_external(ext));
    match res {
        Ok(()) => None,
        Err(err) => {
            let tool = external_ca::ExternalCaKind::from_id(&saved.external_ca)
                .map(|k| k.tool_name().to_string())
                .unwrap_or_else(|| saved.external_ca.clone());
            eprintln!("zniff: 启动时无法复用 {tool} 根证书，已自动切回内置证书: {err:#}");
            let _ = save_config(|cfg| cfg.external_ca.clear());
            Some(tool)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_controls() -> Arc<Controls> {
    let saved = saved_config();
    let cfg_err = config::last_load_error_for(&ca::data_dir(), config::is_dev_mode());
    let cfg_path = config::config_path_for(&ca::data_dir(), config::is_dev_mode())
        .display()
        .to_string();
    let seed_desktop = |status, ca_status, active_external_ca| ControlsSeed {
        status,
        ca_status,
        active_external_ca,
        use_system_proxy: load_use_system_proxy(),
        listen_all: load_listen_all(),
        update_state: UpdateState::from_disk(),
        saved: saved.clone(),
        config_error: cfg_err.clone(),
        config_path: cfg_path.clone(),
    };
    match Ca::open_default().and_then(|ca| new_desktop_hub(Arc::new(ca))) {
        Ok(hub) => {
            apply_saved_prefs(&hub);
            let fallback_tool = apply_startup_external_ca(&hub, &saved);
            let (ca_status, active_ext) = (hub.ca.trust_status(), hub.ca.external_source());
            let controls = build_controls(
                Arc::new(hub),
                seed_desktop(StatusMsg::Idle, ca_status, active_ext),
            );
            if let Some(tool) = fallback_tool {
                set_status(&controls, StatusMsg::ExternalCaFallback { tool });
            }
            refresh_external_cas(controls.clone());
            controls
        }
        Err(err) => {
            // A hub is required for the view. If the CA cannot be created, build one in a temp
            // directory so the window can still explain the failure.
            let dir = std::env::temp_dir().join("zniff-fallback");
            let ca = Arc::new(Ca::open(&dir).expect("临时证书目录"));
            let hub = Arc::new(new_desktop_hub(ca).expect("hub"));
            apply_saved_prefs(&hub);
            build_controls(
                hub,
                seed_desktop(
                    StatusMsg::CaUnavailable(format!("{err:#}")),
                    ca::CaStatus::NotInstalled,
                    None,
                ),
            )
        }
    }
}

pub(crate) fn lock_config_error(controls: &Controls) -> Option<String> {
    lock_get(&controls.config_error)
}

pub(crate) fn sync_locked_val<T: PartialEq + Clone + 'static>(
    slot: &Mutex<T>,
    sig: Signal<T>,
) -> bool {
    let guard = slot.lock().unwrap_or_else(|err| err.into_inner());
    if sig.with_untracked(|cur| cur != &*guard) {
        let next = guard.clone();
        drop(guard);
        sig.set(next);
        true
    } else {
        false
    }
}

pub(crate) fn sync_config_error(
    controls: &Controls,
    sig: Signal<Option<String>>,
    dismissed: Signal<bool>,
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))] probe_at: &mut SystemTime,
) {
    #[cfg(not(target_arch = "wasm32"))]
    if clock::elapsed(*probe_at) >= Duration::from_millis(500) {
        *probe_at = clock::now();
        let err = config::last_load_error_for(&ca::data_dir(), config::is_dev_mode());
        let mut guard = controls
            .config_error
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *guard != err {
            *guard = err;
        }
    }
    if sync_locked_val(&controls.config_error, sig) && sig.with_untracked(Option::is_some) {
        dismissed.set(false);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn current_config_error(controls: &Controls) -> Option<String> {
    let err = config::last_load_error_for(&ca::data_dir(), config::is_dev_mode());
    lock_set(&controls.config_error, err.clone());
    err
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn current_config_error(controls: &Controls) -> Option<String> {
    lock_config_error(controls)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn redact_options(controls: &Controls) -> redact::RedactOptions {
    let enabled = lock_bool(&controls.redact_export);
    let strict = lock_bool(&controls.redact_strict);
    let extra = lock_string(&controls.redact_fields);
    redact::RedactOptions::new(enabled, &extra).with_strict(strict)
}

pub(crate) fn lock_update_state(controls: &Controls) -> UpdateState {
    lock_get(&controls.update_state)
}

pub(crate) fn with_update_state(controls: &Controls, f: impl FnOnce(&mut UpdateState)) {
    lock_with(&controls.update_state, f);
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_update_nudge(st: &mut UpdateState) {
    st.nudge = updater::nudge();
    st.ignored = updater::ignored();
    st.notes = updater::nudge_notes();
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn auto_check_update(controls: Arc<Controls>) {
    if lock_update_state(&controls).is_busy() {
        return;
    }
    std::thread::spawn(move || {
        let outcome = updater::check_with_skipped();
        updater::record_outcome(clock::now(), &outcome);
        with_update_state(&controls, sync_update_nudge);
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_update_manual(controls: Arc<Controls>) {
    let started = lock_with(&controls.update_state, |st| {
        if st.is_busy() {
            return false;
        }
        st.phase = UpdatePhase::Checking;
        st.last_check = None;
        true
    });
    if !started {
        return;
    }
    set_status(&controls, StatusMsg::UpdateChecking);
    std::thread::spawn(move || {
        let outcome = updater::check_with_skipped();
        updater::record_outcome(clock::now(), &outcome);
        let check_notice = match &outcome {
            updater::UpdateCheck::UpToDate => {
                let ver = updater::version().to_string();
                set_status(&controls, StatusMsg::UpdateUpToDate(ver.clone()));
                UpdateCheckNotice::UpToDate(ver)
            }
            updater::UpdateCheck::Newer { version, .. } => {
                updater::unignore();
                set_status(&controls, StatusMsg::UpdateAvailable(version.clone()));
                UpdateCheckNotice::Available(version.clone())
            }
            updater::UpdateCheck::Failed(err) => {
                set_status(&controls, StatusMsg::UpdateCheckFailed(err.clone()));
                UpdateCheckNotice::Failed(err.clone())
            }
        };
        with_update_state(&controls, |st| {
            st.phase = UpdatePhase::Idle;
            sync_update_nudge(st);
            st.last_check = Some(check_notice);
        });
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn skip_update(controls: &Controls, version: &str) {
    updater::ignore(version);
    with_update_state(controls, sync_update_nudge);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn unskip_update(controls: &Controls) {
    updater::unignore();
    with_update_state(controls, sync_update_nudge);
}

#[cfg(not(target_arch = "wasm32"))]
fn set_update_phase(controls: &Controls, phase: UpdatePhase, msg: StatusMsg) {
    with_update_state(controls, |st| st.phase = phase);
    set_status(controls, msg);
}

#[cfg(not(target_arch = "wasm32"))]
fn install_downloaded_upgrade(controls: &Controls, version: String, path: std::path::PathBuf) {
    set_update_phase(
        controls,
        UpdatePhase::Installing {
            version: version.clone(),
        },
        StatusMsg::UpdateInstalling(version.clone()),
    );
    match updater::install(&path) {
        Ok(updater::Delivery::Replaced) => {
            set_update_phase(
                controls,
                UpdatePhase::ReadyToRestart {
                    version: version.clone(),
                },
                StatusMsg::UpdateRestarting(version),
            );
            relaunch_and_exit(controls);
        }
        Ok(updater::Delivery::OpenedForDrag) => set_update_phase(
            controls,
            UpdatePhase::OpenedInstaller {
                version: version.clone(),
            },
            StatusMsg::UpdateOpenedInstaller(version),
        ),
        Err(err) => set_update_phase(
            controls,
            UpdatePhase::Idle,
            StatusMsg::UpdateFailed { version, err },
        ),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn start_upgrade(controls: Arc<Controls>, version: String) {
    let started = lock_with(&controls.update_state, |st| {
        if st.is_busy() {
            return false;
        }
        st.phase = UpdatePhase::Downloading {
            version: version.clone(),
            received: 0,
            total: 0,
        };
        true
    });
    if !started {
        return;
    }
    set_status(
        &controls,
        StatusMsg::UpdateDownloading {
            version: version.clone(),
            progress: "0 B".into(),
        },
    );
    std::thread::spawn(move || {
        let controls_progress = controls.clone();
        let ver_progress = version.clone();
        let mut last_step = u64::MAX;
        let downloaded = updater::download(&version, move |received, total| {
            let step = received / (256 * 1024);
            if step == last_step && !(total > 0 && received == total) {
                return;
            }
            last_step = step;
            let progress = if total > 0 {
                format!(
                    "{} / {}",
                    format_bytes(received as usize),
                    format_bytes(total as usize)
                )
            } else {
                format_bytes(received as usize)
            };
            set_update_phase(
                &controls_progress,
                UpdatePhase::Downloading {
                    version: ver_progress.clone(),
                    received,
                    total,
                },
                StatusMsg::UpdateDownloading {
                    version: ver_progress.clone(),
                    progress,
                },
            );
        });
        match downloaded {
            Ok(path) => install_downloaded_upgrade(&controls, version, path),
            Err(err) => set_update_phase(
                &controls,
                UpdatePhase::Idle,
                StatusMsg::UpdateFailed { version, err },
            ),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn stop_capture_slot(controls: &Controls) {
    if let Some(capture) = lock_with(&controls.capture, Option::take) {
        capture.stop();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn cleanup_external_proxies() {
    ca::clear_ios_simulator_proxies();
    launcher::clear_android_adb_proxies();
    transparent_proxy::cleanup_on_exit();
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn shutdown_capture_for_exit(controls: &Controls) {
    let _ops = lock_ops(controls);
    stop_capture_slot(controls);
    if let Some(handle) = lock_with(&controls.relay_push, Option::take) {
        handle.stop_and_wait(Duration::from_secs(3));
    }
    relay::shutdown_relay_push();
    controls.hub.end_share();
    cleanup_external_proxies();
    if lock_bool(&controls.proxy_applied) {
        set_bool(&controls.proxy_applied, false);
        let _ = sysproxy::disable();
    } else {
        let _ = sysproxy::restore_if_dirty();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn relaunch_and_exit(controls: &Controls) {
    shutdown_capture_for_exit(controls);
    updater::relaunch();
    std::process::exit(0);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn quit_for_manual_install(controls: &Controls) {
    shutdown_capture_for_exit(controls);
    std::process::exit(0);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn install_ca(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        let ca = controls.hub.ca.clone();
        if ca.is_external() {
            if let Err(err) = ca.switch_to_builtin() {
                set_status(&controls, StatusMsg::InstallFailed(format!("{err:#}")));
                return;
            }
            set_active_external_ca(&controls, None);
            let _ = save_config(|cfg| cfg.external_ca.clear());
        }
        match ca::install(&ca) {
            Ok(_) => {
                let status = ca::trust_status(&ca);
                set_ca_status(&controls, status);
                if status == ca::CaStatus::Trusted {
                    set_status(&controls, StatusMsg::CaInstalled);
                } else {
                    set_status(&controls, StatusMsg::CaInstalledNeedsTrust);
                }
            }
            Err(err) => {
                set_ca_status(&controls, ca::trust_status(&ca));
                set_status(&controls, StatusMsg::InstallFailed(format!("{err:#}")));
            }
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn refresh_external_cas(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        lock_set(
            &controls.external_cas,
            external_ca::detect_trusted_external_cas(),
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn use_external_ca(controls: Arc<Controls>, id: String) {
    std::thread::spawn(move || {
        let tool = external_ca::ExternalCaKind::from_id(&id)
            .map(|k| k.tool_name().to_string())
            .unwrap_or_else(|| id.clone());
        let ca = controls.hub.ca.clone();
        match external_ca::load_trusted_candidate(&id)
            .and_then(|loaded| ca.switch_to_external(loaded))
        {
            Ok(()) => {
                let source = ca.external_source();
                let next_tool = source
                    .as_ref()
                    .map(|item| item.tool_name.clone())
                    .unwrap_or(tool);
                set_active_external_ca(&controls, source);
                set_ca_status(&controls, ca::trust_status(&ca));
                let _ = save_config(|cfg| cfg.external_ca = id);
                set_status(&controls, StatusMsg::ExternalCaEnabled { tool: next_tool });
            }
            Err(err) => {
                set_status(
                    &controls,
                    StatusMsg::ExternalCaSwitchFailed {
                        tool,
                        err: format!("{err:#}"),
                    },
                );
                refresh_external_cas(controls);
            }
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn use_builtin_ca(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        let ca = controls.hub.ca.clone();
        match ca.switch_to_builtin() {
            Ok(()) => {
                set_active_external_ca(&controls, None);
                set_ca_status(&controls, ca::trust_status(&ca));
                let _ = save_config(|cfg| cfg.external_ca.clear());
                set_status(&controls, StatusMsg::ExternalCaRestored);
                refresh_external_cas(controls);
            }
            Err(err) => set_status(&controls, StatusMsg::CaUnavailable(format!("{err:#}"))),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn remove_ca(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        let ca = controls.hub.ca.clone();
        match ca::remove(&ca) {
            Ok(_) => {
                set_ca_status(&controls, ca::trust_status(&ca));
                set_status(&controls, StatusMsg::CaRemoved);
            }
            Err(err) => {
                set_ca_status(&controls, ca::trust_status(&ca));
                set_status(&controls, StatusMsg::RemoveFailed(format!("{err:#}")));
            }
        }
    });
}

#[cfg(target_os = "macos")]
pub(crate) fn platform_ca_extra_menu_item(controls: &Arc<Controls>) -> impl IntoElement {
    let controls = controls.clone();
    ui_menu_action(
        Glyph::Badge,
        tr("安装证书到 iOS 模拟器", "Install on iOS Simulator"),
        move || install_ca_ios_sim(controls.clone()),
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn platform_ca_extra_menu_item(controls: &Arc<Controls>) -> impl IntoElement {
    let controls = controls.clone();
    ui_menu_action(
        Glyph::Prompt,
        tr("复制系统证书命令", "Copy system CA command"),
        move || copy_linux_ca_cmd(&controls),
    )
}

#[cfg(not(unix))]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn platform_ca_extra_menu_item(_controls: &Arc<Controls>) -> impl IntoElement {
    view().w(px(0.0)).h(px(0.0))
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_with_capture_port(
    controls: Arc<Controls>,
    work: impl FnOnce(&Controls, &Arc<Ca>, u16) -> StatusMsg + Send + 'static,
) {
    std::thread::spawn(move || {
        let Some(port) = ensure_capture_port_for_launcher(&controls) else {
            return;
        };
        let ca = controls.hub.ca.clone();
        let msg = work(&controls, &ca, port);
        set_status(&controls, msg);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn install_ca_ios_sim(controls: Arc<Controls>) {
    spawn_with_capture_port(controls, |_, ca, port| {
        match ca::install_ios_simulators(ca, port) {
            Ok(ca::IosSimOutcome::Installed { count, port }) => {
                StatusMsg::IosSimInstalled { count, port }
            }
            Ok(ca::IosSimOutcome::NoneBooted) => StatusMsg::IosSimNoneBooted,
            Err(err) => StatusMsg::IosSimFailed(format!("{err:#}")),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn ensure_capture_port_for_launcher(controls: &Controls) -> Option<u16> {
    if !lock_bool(&controls.running) {
        start_capture(controls);
    }
    if !lock_bool(&controls.running) {
        return None;
    }
    let port = lock_port(&controls.listen_port);
    (port > 0).then_some(port)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn launch_browser_action(controls: Arc<Controls>, initial_url: Option<String>) {
    spawn_with_capture_port(
        controls,
        move |_, ca, port| match launcher::launch_isolated_browser(ca, port, initial_url.as_deref())
        {
            Ok(name) => StatusMsg::BrowserLaunched { name, port },
            Err(err) => StatusMsg::BrowserLaunchFailed(format!("{err:#}")),
        },
    );
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn launch_terminal_action(controls: Arc<Controls>) {
    spawn_with_capture_port(controls, |controls, ca, port| {
        let auth = controls.hub.proxy_auth_text();
        match launcher::launch_proxied_terminal(ca, port, &auth) {
            Ok(name) => StatusMsg::TerminalLaunched { name, port },
            Err(err) => StatusMsg::TerminalLaunchFailed(format!("{err:#}")),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn toggle_adb_action(controls: Arc<Controls>) {
    if launcher::configured_adb_count() > 0 {
        std::thread::spawn(move || {
            let cleared = launcher::clear_android_adb_proxies();
            if cleared > 0 {
                set_status(&controls, StatusMsg::AdbCleared(cleared));
            }
        });
        return;
    }
    configure_adb_action(controls);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn configure_adb_action(controls: Arc<Controls>) {
    spawn_with_capture_port(
        controls,
        |_, ca, port| match launcher::configure_android_adb(ca, port) {
            Ok(launcher::AdbOutcome::Configured {
                count,
                port,
                cert_pushed,
            }) => StatusMsg::AdbConfigured {
                count,
                port,
                cert_pushed,
            },
            Ok(launcher::AdbOutcome::NoneConnected) => StatusMsg::AdbNoneConnected,
            Err(err) => StatusMsg::AdbFailed(format!("{err:#}")),
        },
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub(crate) fn copy_linux_ca_cmd(controls: &Controls) {
    let cmd = ca::linux_system_ca_command(&controls.hub.ca.cert_path());
    set_clipboard(cmd.clone());
    set_status(controls, StatusMsg::CopiedLinuxCaCmd(cmd));
}

pub(crate) fn set_ca_status(controls: &Controls, status: ca::CaStatus) {
    lock_set(&controls.ca_status, status);
}

pub(crate) fn lock_ca_status(controls: &Controls) -> ca::CaStatus {
    lock_get(&controls.ca_status)
}

#[cfg(not(target_arch = "wasm32"))]
fn set_active_external_ca(controls: &Controls, active: Option<ca::ExternalCaSummary>) {
    lock_set(&controls.active_external_ca, active);
}

pub(crate) fn lock_active_external_ca(controls: &Controls) -> Option<ca::ExternalCaSummary> {
    lock_get(&controls.active_external_ca)
}

pub(crate) fn lock_external_cas(controls: &Controls) -> Vec<ca::ExternalCaSummary> {
    lock_get(&controls.external_cas)
}

pub(crate) fn set_status(controls: &Controls, message: StatusMsg) {
    if message.toast_kind().is_some() {
        let id = controls
            .toast_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        lock_with(&controls.toast_queue, |q| q.push((id, message.clone())));
    }
    lock_set(&controls.status, message);
}

pub(crate) fn lock_status(controls: &Controls) -> StatusMsg {
    lock_get(&controls.status)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn install_ca(_controls: Arc<Controls>) {}

#[cfg(target_arch = "wasm32")]
pub(crate) fn remove_ca(_controls: Arc<Controls>) {}

#[cfg(target_arch = "wasm32")]
pub(crate) fn toggle_system_proxy(_controls: Arc<Controls>) {}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn toggle_capture(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        if lock_bool(&controls.running) {
            stop_capture(&controls);
        } else {
            start_capture(&controls);
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn restart_capture(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        if lock_bool(&controls.running) {
            stop_capture(&controls);
        }
        start_capture(&controls);
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn set_bound_capture(controls: &Controls, capture: Capture) -> u16 {
    let port = capture.addr.port();
    set_port(&controls.listen_port, port);
    lock_set(&controls.listen, capture.addr.to_string());
    lock_set(&controls.capture, Some(capture));
    port
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn start_capture(controls: &Controls) {
    let _ops = lock_ops(controls);
    start_capture_locked(controls);
}

#[cfg(not(target_arch = "wasm32"))]
fn start_capture_locked(controls: &Controls) {
    if lock_bool(&controls.running) {
        return;
    }
    set_status(controls, StatusMsg::Starting);
    let port = lock_port(&controls.listen_port);
    let reverse_conflict = lock_with(&controls.reverse_capture, |cap| {
        cap.as_ref().is_some_and(|c| c.addr.port() == port)
    });
    if reverse_conflict {
        set_status(
            controls,
            StatusMsg::BindFailed {
                port,
                err: "端口已被反向代理占用".into(),
            },
        );
        return;
    }
    let ip = if lock_bool(&controls.listen_all) {
        [0, 0, 0, 0]
    } else {
        [127, 0, 0, 1]
    };
    let capture = match Capture::spawn(controls.hub.clone(), SocketAddr::from((ip, port))) {
        Ok(capture) => capture,
        Err(err) => {
            set_status(
                controls,
                StatusMsg::BindFailed {
                    port,
                    err: format!("{err:#}"),
                },
            );
            return;
        }
    };
    let port = set_bound_capture(controls, capture);
    let remembered = store_listen_port(port);
    set_bool(&controls.running, true);
    if lock_bool(&controls.use_system_proxy) {
        apply_system_proxy(controls);
    } else {
        set_bool(&controls.proxy_applied, false);
        set_status(
            controls,
            StatusMsg::Listening {
                port,
                via_system_proxy: false,
            },
        );
    }
    if let Err(err) = remembered {
        let base = Box::new(lock_status(controls));
        set_status(
            controls,
            StatusMsg::PortUnsaved {
                base,
                err: err.to_string(),
            },
        );
    }
    remember_capturing(controls, true);
    if transparent_proxy::cached_status().is_on_or_starting() {
        sync_transparent_proxy_config(controls);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn stop_capture(controls: &Controls) {
    let _ops = lock_ops(controls);
    stop_capture_slot(controls);
    stop_relay_push(controls);
    controls.hub.end_share();
    cleanup_external_proxies();
    lock_set(&controls.listen, String::new());
    let applied = lock_bool(&controls.proxy_applied);
    set_bool(&controls.proxy_applied, false);
    set_bool(&controls.running, false);
    if !applied {
        set_status(controls, StatusMsg::Stopped);
    } else {
        match sysproxy::disable() {
            Ok(()) => set_status(controls, StatusMsg::StoppedRestored),
            Err(err) => set_status(controls, StatusMsg::StopRestoreFailed(format!("{err:#}"))),
        }
    }
    remember_capturing(controls, false);
}

#[cfg(not(target_arch = "wasm32"))]
fn handle_lan_bind_failure(controls: &Controls, port: u16, err: anyhow::Error) {
    set_bool(&controls.listen_all, false);
    let _ = store_listen_all(false);
    let local_addr = SocketAddr::from(([127, 0, 0, 1], port));
    if let Ok(rollback) = Capture::spawn(controls.hub.clone(), local_addr) {
        set_bound_capture(controls, rollback);
        set_status(
            controls,
            StatusMsg::BindFailed {
                port,
                err: format!("{err:#}"),
            },
        );
        return;
    }
    cleanup_external_proxies();
    lock_set(&controls.listen, String::new());
    let applied = lock_bool(&controls.proxy_applied);
    set_bool(&controls.proxy_applied, false);
    set_bool(&controls.running, false);
    if applied {
        let _ = sysproxy::disable();
    }
    set_status(
        controls,
        StatusMsg::BindFailed {
            port,
            err: format!("{err:#}"),
        },
    );
    remember_capturing(controls, false);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn switch_to_lan(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        let _ops = lock_ops(&controls);
        set_bool(&controls.listen_all, true);
        if let Err(err) = store_listen_all(true) {
            set_status(
                &controls,
                StatusMsg::PrefUnsaved {
                    name: PrefName::Lan,
                    err: err.to_string(),
                },
            );
        }
        if !lock_bool(&controls.running) {
            return;
        }
        stop_capture_slot(&controls);
        let port = lock_port(&controls.listen_port);
        match Capture::spawn(controls.hub.clone(), SocketAddr::from(([0, 0, 0, 0], port))) {
            Ok(capture) => {
                set_bound_capture(&controls, capture);
            }
            Err(err) => handle_lan_bind_failure(&controls, port, err),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn remember_capturing(controls: &Controls, on: bool) {
    if let Err(err) = save_config(|config| config.capturing = on) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::Capture,
                err: err.to_string(),
            },
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn toggle_system_proxy(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        let _ops = lock_ops(&controls);
        let on = !lock_bool(&controls.use_system_proxy);
        set_bool(&controls.use_system_proxy, on);
        let running = lock_bool(&controls.running);
        if let Err(err) = store_use_system_proxy(on)
            && !running
        {
            set_status(&controls, StatusMsg::ProxyOptionUnsaved(err.to_string()));
            return;
        }
        if !running {
            if on {
                start_capture_locked(&controls);
            }
            return;
        }
        if on {
            apply_system_proxy(&controls);
        } else {
            clear_system_proxy(&controls);
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn set_listening_status(controls: &Controls, port: u16, via_system_proxy: bool) {
    set_status(
        controls,
        StatusMsg::Listening {
            port,
            via_system_proxy,
        },
    );
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn apply_system_proxy(controls: &Controls) {
    let Some(port) = capture_port(controls) else {
        set_bool(&controls.proxy_applied, false);
        return;
    };
    match sysproxy::enable(port) {
        Ok(sysproxy::EnableOutcome::Applied) => {
            set_bool(&controls.proxy_applied, true);
            set_listening_status(controls, port, true);
        }
        Ok(sysproxy::EnableOutcome::Manual { reason }) => {
            set_bool(&controls.proxy_applied, false);
            set_status(controls, StatusMsg::ProxyManual(reason));
        }
        Err(err) => {
            set_bool(&controls.proxy_applied, false);
            set_status(
                controls,
                StatusMsg::ProxyApplyFailed {
                    port,
                    err: format!("{err:#}"),
                },
            );
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn clear_system_proxy(controls: &Controls) {
    let port = capture_port(controls);
    if !lock_bool(&controls.proxy_applied) {
        if let Some(port) = port {
            set_listening_status(controls, port, false);
        }
        return;
    }
    match sysproxy::disable() {
        Ok(()) => {
            set_bool(&controls.proxy_applied, false);
            if let Some(port) = port {
                set_listening_status(controls, port, false);
            }
        }
        Err(err) => {
            set_bool(&controls.use_system_proxy, true);
            let _ = store_use_system_proxy(true);
            set_status(controls, StatusMsg::ProxyRestoreFailed(format!("{err:#}")));
        }
    }
}

pub(crate) fn capture_port(controls: &Controls) -> Option<u16> {
    lock_with(&controls.capture, |c| c.as_ref().map(|cap| cap.addr.port()))
}

pub(crate) fn lock_ops(controls: &Controls) -> std::sync::MutexGuard<'_, ()> {
    controls.ops.lock().unwrap_or_else(|err| err.into_inner())
}

#[cfg(all(not(target_arch = "wasm32"), test))]
thread_local! {
    static TEST_CONFIG_SLOT: std::cell::RefCell<config::Config> =
        std::cell::RefCell::new(config::Config::default_for(false));
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn reset_test_config() {
    TEST_CONFIG_SLOT.with(|slot| *slot.borrow_mut() = config::Config::default_for(false));
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn saved_config() -> config::Config {
    TEST_CONFIG_SLOT.with(|slot| slot.borrow().clone())
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn saved_config() -> config::Config {
    config::load_mode(&ca::data_dir(), config::is_dev_mode())
}

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn save_config(change: impl FnOnce(&mut config::Config)) -> std::io::Result<()> {
    TEST_CONFIG_SLOT.with(|slot| change(&mut slot.borrow_mut()));
    Ok(())
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) fn save_config(change: impl FnOnce(&mut config::Config)) -> std::io::Result<()> {
    config::update_mode(&ca::data_dir(), config::is_dev_mode(), change)
}

pub(crate) fn save_config_or_notify(
    controls: &Controls,
    name: PrefName,
    change: impl FnOnce(&mut config::Config),
) -> bool {
    match save_config(change) {
        Ok(()) => true,
        Err(err) => {
            set_status(
                controls,
                StatusMsg::PrefUnsaved {
                    name,
                    err: err.to_string(),
                },
            );
            false
        }
    }
}

pub(crate) fn load_use_system_proxy() -> bool {
    saved_config().use_system_proxy
}

pub(crate) fn store_use_system_proxy(on: bool) -> std::io::Result<()> {
    save_config(|config| config.use_system_proxy = on)
}

pub(crate) fn load_listen_port() -> u16 {
    saved_config().listen_port
}

pub(crate) fn store_listen_port(port: u16) -> std::io::Result<()> {
    save_config(|config| config.listen_port = port)
}

pub(crate) fn current_listen_port(controls: &Controls) -> u16 {
    capture_port(controls).unwrap_or_else(|| lock_port(&controls.listen_port))
}

pub(crate) fn lock_port(slot: &Mutex<u16>) -> u16 {
    lock_get(slot)
}

pub(crate) fn set_port(slot: &Mutex<u16>, port: u16) {
    lock_set(slot, port);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn transparent_proxy_config_from(
    controls: &Controls,
) -> transparent_proxy::TransparentProxyConfig {
    let cfg = saved_config();
    transparent_proxy::TransparentProxyConfig {
        port: current_listen_port(controls),
        proxy_auth: controls.hub.proxy_auth_text(),
        capture_all: cfg.tp_capture_all,
        targets: transparent_proxy::parse_targets(&cfg.tp_targets),
        block_quic: cfg.tp_block_quic,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sync_transparent_proxy_config(controls: &Controls) {
    let status = transparent_proxy::cached_status();
    if !status.embedded || !status.is_on_or_starting() {
        return;
    }
    let tp_cfg = transparent_proxy_config_from(controls);
    std::thread::spawn(move || {
        let _ = transparent_proxy::update_config(&tp_cfg);
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn toggle_transparent_proxy(controls: Arc<Controls>) {
    std::thread::spawn(move || {
        let st = transparent_proxy::refresh_status();
        if st.is_on_or_starting() {
            match transparent_proxy::stop() {
                Ok(()) => set_status(&controls, StatusMsg::TransparentProxyStopped),
                Err(err) => set_status(&controls, StatusMsg::TransparentProxyFailed(err)),
            }
            return;
        }
        if !st.embedded {
            set_status(
                &controls,
                StatusMsg::TransparentProxyFailed("当前构建未内嵌系统扩展".to_string()),
            );
            return;
        }
        if !st.in_applications {
            set_status(&controls, StatusMsg::TransparentProxyNeedsApplications);
            return;
        }
        let tp_cfg = transparent_proxy_config_from(&controls);
        if !tp_cfg.capture_all && tp_cfg.targets.is_empty() {
            set_status(&controls, StatusMsg::TransparentProxyNeedsTargets);
            return;
        }
        if ensure_capture_port_for_launcher(&controls).is_none() {
            return;
        }
        match transparent_proxy::start(&tp_cfg) {
            Ok(transparent_proxy::StartOutcome::Started) => {
                set_status(&controls, StatusMsg::TransparentProxyStarted);
            }
            Ok(transparent_proxy::StartOutcome::NeedsApproval) => {
                set_status(&controls, StatusMsg::TransparentProxyNeedsApproval);
            }
            Err(err) => {
                set_status(&controls, StatusMsg::TransparentProxyFailed(err));
            }
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn refresh_transparent_proxy_state_async() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        let st = transparent_proxy::refresh_status();
        if st.embedded {
            let _ = transparent_proxy::refresh_running_apps();
        }
        BUSY.store(false, Ordering::Release);
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn poll_transparent_proxy_if_pending(last_poll: &std::cell::Cell<SystemTime>) {
    if clock::elapsed(last_poll.get()) < Duration::from_secs(2) {
        return;
    }
    last_poll.set(clock::now());
    refresh_transparent_proxy_state_async();
}
