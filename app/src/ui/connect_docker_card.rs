//! Connect Hub collapsible Docker & Container proxy/CA snippets card (`desktop` + `wasm32`).

#[allow(unused_imports)]
use super::*;
use crate::docker_connect::{
    DockerHostOs, DockerSnippetInput, docker_ca_trust_snippet, docker_compose_snippet,
    docker_run_snippet,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DockerSnippetKind {
    Run,
    Compose,
    CaTrust,
}

impl DockerSnippetKind {
    fn snippet(self, input: &DockerSnippetInput) -> String {
        match self {
            Self::Run => docker_run_snippet(input),
            Self::Compose => docker_compose_snippet(input),
            Self::CaTrust => docker_ca_trust_snippet(input),
        }
    }

    fn copy_label(self, lang: Lang, is_copied: bool) -> SharedString {
        let (prefix, title) = match self {
            Self::Run => ("", "docker run"),
            Self::Compose => ("", "docker-compose.yml"),
            Self::CaTrust => ("", t(lang, "CA 信任", "CA Trust")),
        };
        if is_copied {
            format!("✓ {prefix}{title}").into()
        } else {
            match self {
                Self::Run => t(lang, "复制 docker run", "Copy docker run").into(),
                Self::Compose => t(lang, "复制 Compose", "Copy Compose").into(),
                Self::CaTrust => t(lang, "复制 CA 信任", "Copy CA Trust").into(),
            }
        }
    }
}

fn current_docker_input(
    controls: &Controls,
    listen: Signal<String>,
    proxy_auth: Signal<String>,
    host_os: DockerHostOs,
) -> DockerSnippetInput {
    let port = listen
        .get()
        .rsplit_once(':')
        .and_then(|(_, raw)| raw.parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or_else(|| lock_port(&controls.listen_port));
    let auth_sig = proxy_auth.get();
    let auth = if auth_sig.trim().is_empty() {
        controls.hub.proxy_auth_text()
    } else {
        auth_sig
    };
    #[cfg(not(target_arch = "wasm32"))]
    let ca_cert_path = controls.hub.ca.dir().join("ca.crt").display().to_string();
    #[cfg(target_arch = "wasm32")]
    let ca_cert_path = "./zniff-ca.crt".to_string();
    DockerSnippetInput {
        port,
        proxy_auth: auth,
        ca_cert_path,
        host_os,
    }
}

fn docker_listen_banner(listen_all: Signal<bool>, controls: Arc<Controls>) -> impl IntoElement {
    when(
        move || !listen_all.get(),
        move || {
            let lan_controls = controls.clone();
            ui_col()
                .w_full()
                .gap_1p5()
                .child(
                    ui_banner(
                        BadgeTone::Warn,
                        ui_row()
                            .w_full()
                            .items_center()
                            .gap_1p5()
                            .child(glyph_px(
                                ControlSize::Xs.icon_size(),
                                || Glyph::Alert,
                                || color(status_warn_fg()),
                            ))
                            .child(
                                text(tr(
                                    "当前仅监听本机，容器无法连接 host.docker.internal",
                                    "Localhost-only bind blocks container access via host.docker.internal",
                                ))
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(move || scaled_px(TEXT_XS))
                                .text_color(fg_secondary()),
                            ),
                    )
                    .p_2()
                    .border_color(status_warn_fg()),
                )
                .child(
                    view()
                        .w_full()
                        .tooltip(ui_tooltip(tr(
                            "开启 0.0.0.0 监听以便容器与局域网设备接入（抓包中将自动重绑）",
                            "Bind 0.0.0.0 so containers & LAN clients reach zniff (rebinds live capture)",
                        )))
                        .child(
                            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                                .h(move || scaled_chrome_px(24.0))
                                .w_full()
                                .border_color(accent_blue_border())
                                .bg(accent_blue_soft())
                                .hover(|s| s.bg(accent_blue_soft_hover()))
                                .accessibility_label(tr_opt(
                                    "开启容器可达监听（0.0.0.0）",
                                    "Enable 0.0.0.0 for containers",
                                ))
                                .on_press(move || {
                                    listen_all.set(true);
                                    switch_to_lan(lan_controls.clone());
                                })
                                .child(
                                    control_text(tr(
                                        "一键开启 0.0.0.0 容器监听",
                                        "Enable 0.0.0.0 for Containers",
                                    ))
                                    .text_size(move || scaled_chrome_px(TEXT_XS))
                                    .text_color(accent_blue_text()),
                                ),
                        ),
                )
        },
    )
    .otherwise(move || {
        ui_row()
            .w_full()
            .items_center()
            .gap_1p5()
            .child(ui_status_dot(status_ok_fg))
            .child(
                text(tr(
                    "已监听 0.0.0.0，容器可通过 host.docker.internal 接入",
                    "Listening on 0.0.0.0; host.docker.internal reachable",
                ))
                .flex_1()
                .min_w(px(0.0))
                .text_size(move || scaled_px(TEXT_XS))
                .text_color(fg_muted()),
            )
            .into_element()
    })
}

fn docker_copy_button(
    kind: DockerSnippetKind,
    preview_kind: Signal<DockerSnippetKind>,
    copied: Signal<Option<DockerSnippetKind>>,
    copy_timer: Stored<Option<Spawned<()>>>,
    build_input: Rc<dyn Fn() -> DockerSnippetInput>,
) -> impl IntoElement {
    let langs = ui_langs();
    let tip = match kind {
        DockerSnippetKind::Run => tr(
            "复制含代理环境变量、CA 只读挂载与网关参数的 docker run 命令",
            "Copy docker run command with proxy env vars, CA mount, and gateway flags",
        ),
        DockerSnippetKind::Compose => tr(
            "复制可直接粘贴到 docker-compose.yml 的服务配置",
            "Copy ready-to-paste docker-compose.yml service snippet",
        ),
        DockerSnippetKind::CaTrust => tr(
            "复制容器内安装 zniff 根证书与 CA 环境变量命令",
            "Copy container CA certificate trust installation & env snippet",
        ),
    };
    let a11y = match kind {
        DockerSnippetKind::Run => tr_opt("复制 docker run 命令", "Copy docker run snippet"),
        DockerSnippetKind::Compose => tr_opt("复制 Docker Compose 片段", "Copy Compose snippet"),
        DockerSnippetKind::CaTrust => tr_opt("复制容器 CA 信任命令", "Copy CA trust snippet"),
    };

    view().tooltip(ui_tooltip(tip)).child(
        ui_button(ButtonVariant::Secondary, ControlSize::Xs)
            .h(move || scaled_chrome_px(24.0))
            .px_2()
            .accessibility_label(a11y)
            .on_press(move || {
                let input = build_input();
                set_clipboard(kind.snippet(&input));
                preview_kind.set(kind);
                copied.set(Some(kind));
                copy_timer.replace(Some(set_timeout(Duration::from_millis(1600), move || {
                    let _ = copied.try_set(None);
                })));
            })
            .child(
                control_text(move || {
                    let is_copied = copied.get() == Some(kind);
                    kind.copy_label(ui_lang(langs), is_copied)
                })
                .text_size(move || scaled_chrome_px(TEXT_XS))
                .text_color(move || {
                    ui_pick(copied.get() == Some(kind), status_ok_fg(), fg_primary())
                }),
            ),
    )
}

fn hub_docker_card_body(props: &ConnectHubProps) -> impl IntoElement {
    let host_os = signal(DockerHostOs::detect());
    let preview_kind = signal(DockerSnippetKind::Run);
    let copied = signal(None::<DockerSnippetKind>);
    let copy_timer = stored(None::<Spawned<()>>);
    let (controls, listen, proxy_auth) = (props.controls.clone(), props.listen, props.proxy_auth);
    let build_input: Rc<dyn Fn() -> DockerSnippetInput> =
        Rc::new(move || current_docker_input(&controls, listen, proxy_auth, host_os.get()));
    let build_preview = Rc::clone(&build_input);

    ui_col()
        .w_full()
        .px_2p5()
        .pb_2p5()
        .pt_1p5()
        .gap_2()
        .border_t_1()
        .border_color(border_subtle())
        .child(docker_listen_banner(
            props.listen_all,
            props.controls.clone(),
        ))
        .child(
            ui_row_between()
                .gap_1p5()
                .child(
                    text(tr("宿主机网络模式", "Host Gateway Mode"))
                        .text_size(move || scaled_px(TEXT_XS))
                        .text_color(fg_muted()),
                )
                .child(
                    ui_row()
                        .gap_1()
                        .child(ui_pill_button(
                            tr("macOS / Win", "macOS / Win"),
                            move || !host_os.get().needs_host_gateway(),
                            move || host_os.set(DockerHostOs::MacOs),
                        ))
                        .child(ui_pill_button(
                            tr("Linux (+host-gateway)", "Linux (+host-gateway)"),
                            move || host_os.get().needs_host_gateway(),
                            move || host_os.set(DockerHostOs::Linux),
                        )),
                ),
        )
        .child(
            ui_card().p_2().rounded(px(RADIUS_MD)).child(
                mono(move || -> SharedString {
                    let input = build_preview();
                    preview_kind.get().snippet(&input).into()
                })
                .text_size(move || scaled_px(TEXT_XS))
                .text_color(fg_primary()),
            ),
        )
        .child(
            ui_row()
                .w_full()
                .flex_wrap()
                .gap_1p5()
                .child(docker_copy_button(
                    DockerSnippetKind::Run,
                    preview_kind,
                    copied,
                    copy_timer,
                    Rc::clone(&build_input),
                ))
                .child(docker_copy_button(
                    DockerSnippetKind::Compose,
                    preview_kind,
                    copied,
                    copy_timer,
                    Rc::clone(&build_input),
                ))
                .child(docker_copy_button(
                    DockerSnippetKind::CaTrust,
                    preview_kind,
                    copied,
                    copy_timer,
                    build_input,
                )),
        )
}

/// Collapsible Docker / Container snippet section inside Connect Hub.
pub(super) fn hub_docker_section(props: &ConnectHubProps) -> impl IntoElement {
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
                tr_opt("Docker 与容器抓包", "Docker & Containers"),
                ui_row()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap_1p5()
                    .child(glyph_px(
                        ControlSize::Xs.icon_size(),
                        || Glyph::Code,
                        || color(fg_secondary()),
                    ))
                    .child(
                        ui_xs(tr(
                            "Docker 与容器（host.docker.internal）",
                            "Docker & Containers (host.docker.internal)",
                        ))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_secondary()),
                    ),
                hub_docker_card_body(props),
            )
            .border_t(px(0.0))
            .bg(bg_code()),
        )
}
