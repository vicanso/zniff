//! Collapsible "Launch App with Proxy" desktop launcher inside Connect Hub.

use std::path::Path;

use super::*;

fn launch_selected_app(
    controls: &Arc<Controls>,
    open: Signal<bool>,
    app_path: Signal<String>,
    validation_msg: Signal<String>,
    lang: Lang,
) {
    let raw = app_path.get_untracked();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        validation_msg.set(
            t(
                lang,
                "请先选择或输入应用路径",
                "Select or enter an application path first",
            )
            .to_string(),
        );
        return;
    }
    if let Err(err) = launcher::resolve_app_launch_target_in(Path::new(trimmed), lang) {
        validation_msg.set(format!("{err}"));
        return;
    }
    validation_msg.set(String::new());
    open.set(false);
    launch_app_action(controls.clone(), std::path::PathBuf::from(trimmed));
}

fn hub_app_launcher_body(controls: Arc<Controls>, open: Signal<bool>) -> impl IntoElement {
    let langs = ui_langs();
    let app_path = signal(String::new());
    let validation_msg = signal(String::new());
    let launch_controls = controls.clone();
    let is_empty = move || app_path.with(|s| s.trim().is_empty());

    ui_col()
        .w_full()
        .px_2p5()
        .pb_2p5()
        .pt_1p5()
        .gap_1p5()
        .border_t_1()
        .border_color(border_subtle())
        .child(
            text(tr(
                "免内核驱动，直接携带代理、JVM PKCS#12 与 Chromium SPKI 参数启动指定程序或 .app。",
                "Launch any executable or .app with proxy env, JVM PKCS#12 truststore, and Chromium SPKI flags.",
            ))
            .text_size(move || scaled_px(TEXT_XS))
            .line_height(move || scaled_px(15.0))
            .text_color(fg_muted()),
        )
        .child(
            ui_text_input(
                app_path,
                tr("目标应用路径", "Target application path"),
                tr(
                    "输入可执行文件、.app 路径或命令名",
                    "Executable, .app bundle path, or command",
                ),
                move |next| {
                    app_path.set(next.to_string());
                    validation_msg.set(String::new());
                },
            )
            .px_2()
            .bg(bg_chrome())
            .text_size(move || scaled_px(11.5)),
        )
        .child(when(
            move || validation_msg.with(|m| !m.is_empty()),
            move || {
                ui_xs(move || SharedString::from(validation_msg.get()))
                    .line_height(move || scaled_px(15.0))
                    .text_color(status_warn_fg())
            },
        ))
        .child(
            ui_row_between()
                .gap_1p5()
                .child(
                    view()
                        .tooltip(ui_tooltip(tr(
                            "从本机选择可执行文件或 .app 应用包",
                            "Pick an executable file or .app bundle",
                        )))
                        .child(
                            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                                .h(move || scaled_chrome_px(24.0))
                                .accessibility_label(tr_opt("选择应用文件", "Browse application"))
                                .on_press(move || {
                                    spawn(async move {
                                        if let DialogOutcome::Picked(path) =
                                            pick_file_after_paint(open_files_dialog()).await
                                        {
                                            let _ = app_path.try_set(path.display().to_string());
                                            let _ = validation_msg.try_set(String::new());
                                        }
                                    });
                                })
                                .child(
                                    control_text(tr("选择应用…", "Browse…"))
                                        .text_size(move || scaled_chrome_px(TEXT_XS))
                                        .text_color(fg_secondary()),
                                ),
                        ),
                )
                .child(
                    view()
                        .tooltip(ui_tooltip(tr(
                            "携带代理环境变量与 CA 证书启动目标应用",
                            "Launch target app with proxy env & CA certificates",
                        )))
                        .child(
                            ui_button(ButtonVariant::Primary, ControlSize::Xs)
                                .h(move || scaled_chrome_px(24.0))
                                .disabled(is_empty)
                                .disabled_style(|s| s.opacity(0.5))
                                .accessibility_label(tr_opt("启动应用抓包", "Launch App with Proxy"))
                                .on_press(move || {
                                    if is_empty() {
                                        return;
                                    }
                                    launch_selected_app(
                                        &launch_controls,
                                        open,
                                        app_path,
                                        validation_msg,
                                        ui_lang(langs),
                                    );
                                })
                                .child(
                                    control_text(tr("启动抓包", "Launch"))
                                        .text_size(move || scaled_chrome_px(TEXT_XS))
                                        .text_color(fg_on_accent()),
                                ),
                        ),
                ),
        )
}

/// Collapsible cross-platform desktop application proxy launcher section inside Connect Hub.
pub(super) fn hub_app_launcher_section(
    controls: Arc<Controls>,
    open: Signal<bool>,
) -> impl IntoElement {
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
                tr_opt("启动应用抓包", "Launch App with Proxy"),
                ui_row()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap_1p5()
                    .child(glyph_px(
                        ControlSize::Xs.icon_size(),
                        || Glyph::AppWindow,
                        || color(fg_secondary()),
                    ))
                    .child(
                        text(tr("启动应用抓包", "Launch App with Proxy"))
                            .text_size(move || scaled_px(TEXT_SM))
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(fg_primary())
                            .flex_1()
                            .min_w(px(0.0))
                            .number_of_lines(1),
                    )
                    .child(ui_muted_xs(tr("免驱动", "Direct"))),
                hub_app_launcher_body(controls, open),
            )
            .border_t(px(0.0))
            .bg(bg_code()),
        )
}
