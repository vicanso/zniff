//! Desktop launcher and device setup actions (Chromium, Terminal, App, iOS Sim, ADB, Linux CA).

use super::*;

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

pub(crate) fn ensure_capture_port_for_launcher(controls: &Controls) -> Option<u16> {
    if !lock_bool(&controls.running) {
        start_capture(controls);
    }
    if !lock_bool(&controls.running) {
        return None;
    }
    let port = lock_port(&controls.listen_port);
    (port > 0).then_some(port)
}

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

pub(crate) fn launch_terminal_action(controls: Arc<Controls>) {
    spawn_with_capture_port(controls, |controls, ca, port| {
        let auth = controls.hub.proxy_auth_text();
        match launcher::launch_proxied_terminal(ca, port, &auth) {
            Ok(name) => StatusMsg::TerminalLaunched { name, port },
            Err(err) => StatusMsg::TerminalLaunchFailed(format!("{err:#}")),
        }
    });
}

pub(crate) fn launch_app_action(controls: Arc<Controls>, app_path: std::path::PathBuf) {
    spawn_with_capture_port(controls, move |controls, ca, port| {
        let auth = controls.hub.proxy_auth_text();
        match launcher::launch_app_with_proxy(ca, port, &auth, &app_path) {
            Ok(name) => StatusMsg::AppLaunched { name, port },
            Err(err) => StatusMsg::AppLaunchFailed(format!("{err:#}")),
        }
    });
}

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

#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub(crate) fn copy_linux_ca_cmd(controls: &Controls) {
    let cmd = ca::linux_system_ca_command(&controls.hub.ca.cert_path());
    set_clipboard(cmd.clone());
    set_status(controls, StatusMsg::CopiedLinuxCaCmd(cmd));
}
