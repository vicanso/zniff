//! Collapsible Runtime CA & Proxy Environment snippet card inside Connect Hub.

use super::*;
use crate::present::{RuntimeEnvSpec, RuntimeSnippetTarget, runtime_ca_env_exports};

fn resolve_listen_port(controls: &Controls, listen: Signal<String>) -> u16 {
    let raw = listen.get();
    raw.rsplit(':')
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or_else(|| lock_port(&controls.listen_port))
}

#[cfg(not(target_arch = "wasm32"))]
fn runtime_cert_and_truststore(controls: &Controls, ensure_truststore: bool) -> (String, String) {
    let cert_path = controls.hub.ca.cert_path().display().to_string();
    let truststore = if ensure_truststore {
        crate::jvm_trust::ensure_jvm_truststore(&controls.hub.ca)
            .unwrap_or_else(|_| crate::jvm_trust::truststore_path(&controls.hub.ca))
            .display()
            .to_string()
    } else {
        crate::jvm_trust::truststore_path(&controls.hub.ca)
            .display()
            .to_string()
    };
    (cert_path, truststore)
}

#[cfg(target_arch = "wasm32")]
fn runtime_cert_and_truststore(controls: &Controls, ensure_truststore: bool) -> (String, String) {
    let _ = (controls, ensure_truststore);
    let cert_path = "./zniff-ca.crt".to_string();
    let truststore = crate::present::jvm_truststore_display_path(&cert_path);
    (cert_path, truststore)
}

fn build_runtime_snippet(
    controls: &Controls,
    listen: Signal<String>,
    proxy_auth: Signal<String>,
    target: RuntimeSnippetTarget,
    ensure_truststore: bool,
) -> String {
    let port = resolve_listen_port(controls, listen);
    let auth = proxy_auth.get();
    let (cert_path, truststore) = runtime_cert_and_truststore(controls, ensure_truststore);
    runtime_ca_env_exports(
        target,
        &RuntimeEnvSpec {
            port,
            cert_path: &cert_path,
            proxy_auth: &auth,
            truststore_path: Some(&truststore),
        },
    )
}

fn runtime_hint(target: RuntimeSnippetTarget, lang: Lang) -> &'static str {
    match target {
        RuntimeSnippetTarget::Jvm => t(
            lang,
            "注入代理与合并 PKCS#12 truststore（密码 changeit），复制时自动生成。",
            "Sets proxy + merged PKCS#12 truststore (password: changeit); built on copy.",
        ),
        RuntimeSnippetTarget::Python => t(
            lang,
            "配置 pip、requests 与 Python 标准库 SSL 的代理与 zniff 根证书变量。",
            "Configures pip, requests, and Python stdlib SSL with proxy + zniff CA.",
        ),
        RuntimeSnippetTarget::Node => t(
            lang,
            "为 Node（NODE_USE_ENV_PROXY=1）、Bun 与 Deno 注入 zniff 根证书。",
            "Configures Node (NODE_USE_ENV_PROXY=1), Bun, and Deno with zniff CA.",
        ),
        RuntimeSnippetTarget::Go => t(
            lang,
            "设置 Go、Ruby、Git 与 libcurl 常用的代理及证书环境变量。",
            "Sets proxy and CA bundle variables for Go, Ruby, Git, and libcurl.",
        ),
        RuntimeSnippetTarget::Curl => t(
            lang,
            "同时导出小写与大写代理变量，以及 cURL / Git / SSL 证书路径。",
            "Exports lower/uppercase proxy vars plus cURL, Git, and SSL CA paths.",
        ),
    }
}

fn runtime_copy_button(
    target: Signal<RuntimeSnippetTarget>,
    copied: Signal<Option<RuntimeSnippetTarget>>,
    copy_timer: Stored<Option<Spawned<()>>>,
    controls: Arc<Controls>,
    listen: Signal<String>,
    proxy_auth: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .tooltip(ui_tooltip(tr(
            "复制当前运行时代理与 CA 环境变量（JVM 自动生成 PKCS#12 truststore）",
            "Copy runtime proxy & CA exports (builds JVM PKCS#12 truststore)",
        )))
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                .h(move || scaled_chrome_px(24.0))
                .accessibility_label(tr_opt("复制运行时环境变量", "Copy runtime env exports"))
                .on_press(move || {
                    let tgt = target.get();
                    let ensure_ts = tgt == RuntimeSnippetTarget::Jvm;
                    let snippet =
                        build_runtime_snippet(&controls, listen, proxy_auth, tgt, ensure_ts);
                    set_clipboard(snippet);
                    copied.set(Some(tgt));
                    copy_timer.replace(Some(set_timeout(Duration::from_millis(1600), move || {
                        let _ = copied.try_set(None);
                    })));
                })
                .child(
                    control_text(move || -> SharedString {
                        let tgt = target.get();
                        let lang = ui_lang(langs);
                        if copied.get() == Some(tgt) {
                            format!("✓ {}", t(lang, "已复制", "Copied")).into()
                        } else {
                            format!(
                                "{} {} {}",
                                t(lang, "复制", "Copy"),
                                tgt.short_label(),
                                t(lang, "变量", "Env")
                            )
                            .into()
                        }
                    })
                    .text_size(move || scaled_chrome_px(TEXT_XS))
                    .text_color(move || {
                        ui_pick(
                            copied.get() == Some(target.get()),
                            status_ok_fg(),
                            fg_primary(),
                        )
                    }),
                ),
        )
}

fn hub_runtime_card_body(props: &ConnectHubProps) -> impl IntoElement {
    let langs = ui_langs();
    let target = signal(RuntimeSnippetTarget::Jvm);
    let copied = signal(None::<RuntimeSnippetTarget>);
    let copy_timer = stored(None::<Spawned<()>>);
    let (controls, listen, proxy_auth) = (props.controls.clone(), props.listen, props.proxy_auth);

    let mut pills = ui_row().w_full().flex_wrap().gap_1();
    for tgt in RuntimeSnippetTarget::ALL {
        pills = pills.child(ui_pill_button(
            tgt.short_label(),
            move || target.get() == tgt,
            move || {
                target.set(tgt);
                copied.set(None);
            },
        ));
    }

    let preview_controls = controls.clone();
    ui_col()
        .w_full()
        .px_3()
        .pb_3()
        .pt_2()
        .gap_2()
        .border_t_1()
        .border_color(border_subtle())
        .child(pills)
        .child(
            text(move || -> SharedString { runtime_hint(target.get(), ui_lang(langs)).into() })
                .text_size(move || scaled_px(TEXT_XS))
                .line_height(move || scaled_px(15.0))
                .text_color(fg_muted()),
        )
        .child(
            view()
                .w_full()
                .p_2()
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(border_subtle())
                .bg(bg_chrome())
                .child(
                    scroll().w_full().max_h(px(148.0)).child(
                        mono(move || -> SharedString {
                            build_runtime_snippet(
                                &preview_controls,
                                listen,
                                proxy_auth,
                                target.get(),
                                false,
                            )
                            .into()
                        })
                        .text_size(move || scaled_px(10.5))
                        .line_height(move || scaled_px(15.0))
                        .text_color(fg_secondary())
                        .select_text(),
                    ),
                ),
        )
        .child(
            ui_row_between()
                .child(
                    ui_muted_xs(move || -> SharedString {
                        let lang = ui_lang(langs);
                        if target.get() == RuntimeSnippetTarget::Jvm {
                            t(
                                lang,
                                "truststore 密码：changeit",
                                "Truststore pass: changeit",
                            )
                            .into()
                        } else {
                            t(lang, "兼容 sh / zsh / bash", "sh / zsh / bash ready").into()
                        }
                    })
                    .flex_1()
                    .min_w(px(0.0)),
                )
                .child(runtime_copy_button(
                    target, copied, copy_timer, controls, listen, proxy_auth,
                )),
        )
}

/// Collapsible Runtime CA & Proxy Environment snippet section inside Connect Hub.
pub(super) fn hub_runtime_env_section(props: &ConnectHubProps) -> impl IntoElement {
    let expanded = signal(false);
    view()
        .w_full()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .overflow_hidden()
        .child(
            ui_collapsible_section(
                move || expanded.get(),
                move || expanded.update(|v| *v = !*v),
                tr_opt("语言运行时 CA 与代理变量", "Runtime CA & Proxy Env"),
                ui_row()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap_1p5()
                    .child(glyph_px(
                        ControlSize::Xs.icon_size(),
                        || Glyph::Prompt,
                        || color(fg_secondary()),
                    ))
                    .child(
                        text(tr("语言运行时 CA 与代理变量", "Runtime CA & Proxy Env"))
                            .text_size(move || scaled_px(TEXT_SM))
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(fg_primary())
                            .flex_1()
                            .min_w(px(0.0))
                            .number_of_lines(1),
                    )
                    .child(ui_muted_xs("JVM · Py · Node")),
                hub_runtime_card_body(props),
            )
            .border_t(px(0.0))
            .bg(bg_code()),
        )
}
