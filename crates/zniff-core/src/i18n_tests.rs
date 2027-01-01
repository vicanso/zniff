use super::*;

#[test]
fn tags_and_prefs() {
    assert_eq!(lang_from_tag("zh-Hans-CN"), Lang::Zh);
    assert_eq!(lang_from_tag("zh_CN"), Lang::Zh);
    assert_eq!(lang_from_tag("en-US"), Lang::En);
    assert_eq!(lang_from_tag(""), Lang::En);
    assert_eq!(parse_pref(" zh\n"), Some(Lang::Zh));
    assert_eq!(parse_pref("en"), Some(Lang::En));
    assert_eq!(parse_pref(""), None);
}

#[test]
fn status_and_errors_follow_the_language() {
    let busy = StatusMsg::BindFailed {
        port: 8877,
        err: "Address already in use (os error 48)".into(),
    };
    assert!(busy.text(Lang::Zh).contains("另一个 zniff"));
    assert!(busy.text(Lang::En).contains("already in use"));
    assert!(!busy.text(Lang::Zh).contains("os error"));
    let other = StatusMsg::BindFailed {
        port: 8877,
        err: "permission denied".into(),
    };
    assert!(other.text(Lang::Zh).contains("没有绑上"));
    assert_eq!(StatusMsg::Idle.text(Lang::En), "Idle");
    assert_eq!(StatusMsg::Idle.text(Lang::Zh), "未开始");
    assert_eq!(StatusMsg::BaselineCleared.text(Lang::Zh), "已取消对比基准");
    assert_eq!(
        StatusMsg::BaselineCleared.text(Lang::En),
        "Cleared the comparison baseline"
    );
    let listening = StatusMsg::Listening {
        port: 8877,
        via_system_proxy: false,
    };
    assert!(listening.text(Lang::En).contains("system proxy unchanged"));
    assert_eq!(localize_error(Lang::Zh, "断点丢弃"), "断点丢弃");
    assert_eq!(localize_error(Lang::En, "断点丢弃"), "Dropped at the break");
    assert_eq!(
        localize_error(Lang::En, "客户端 TLS 失败: eof"),
        "Client TLS failed: eof"
    );
    let guessed =
        "HTTP/2 上游。猜测：复用的 HTTP/2 连接已经关掉，请求还没送到源站。下一次会重新连接。";
    assert_eq!(localize_error(Lang::Zh, guessed), guessed);
    assert_eq!(
        localize_error(Lang::En, guessed),
        "HTTP/2 upstream. Guess: the reused HTTP/2 connection was already closed, so the request never reached the origin. The next request opens a new one."
    );
    assert_eq!(ws_kind(Lang::En, "文本"), "text");
    assert!(
        StatusMsg::ProfilesExported { count: 2 }
            .text(Lang::Zh)
            .contains("已导出 2 个预设到剪贴板")
    );
    assert_eq!(
        StatusMsg::ProfilesImported { count: 3 }.text(Lang::En),
        "Imported 3 presets"
    );
    assert_export_and_share_i18n();
}

fn assert_export_and_share_i18n() {
    assert_eq!(StatusMsg::ExportCancelled.text(Lang::Zh), "已取消导出");
    assert_eq!(
        StatusMsg::ExportCancelled.text(Lang::En),
        "Export cancelled"
    );
    assert_eq!(StatusMsg::SaveCancelled.text(Lang::Zh), "已取消保存");
    assert_eq!(StatusMsg::SaveCancelled.text(Lang::En), "Save cancelled");
    assert_eq!(
        StatusMsg::Repeated { id: 7, count: 5 }.text(Lang::Zh),
        "已批量重放 #7 ×5"
    );
    assert_eq!(
        StatusMsg::Repeated { id: 7, count: 5 }.text(Lang::En),
        "Repeated #7 ×5"
    );
    assert_eq!(
        StatusMsg::SequenceGenerated { count: 4 }.text(Lang::Zh),
        "已生成 4 条流量的时序图并复制 Mermaid"
    );
    assert_eq!(
        StatusMsg::SequenceGenerated { count: 4 }.text(Lang::En),
        "Generated sequence diagram for 4 flows and copied Mermaid"
    );
    assert_eq!(
        StatusMsg::CopiedMermaid.text(Lang::Zh),
        "已复制 Mermaid 时序图"
    );
    assert_eq!(
        StatusMsg::CopiedMermaidMarkdown.text(Lang::En),
        "Copied Markdown sequence diagram"
    );
    assert_eq!(
        StatusMsg::IosSimInstalled {
            count: 2,
            port: 8877
        }
        .text(Lang::Zh),
        "已向 2 台运行中的 iOS 模拟器安装并信任根证书，HTTP/HTTPS 代理设为 127.0.0.1:8877"
    );
    assert_eq!(
        StatusMsg::IosSimInstalled {
            count: 2,
            port: 8877
        }
        .text(Lang::En),
        "Installed and trusted the root CA on 2 booted iOS simulator(s); HTTP/HTTPS proxy is 127.0.0.1:8877"
    );
    assert_eq!(
        StatusMsg::IosSimInstalled { count: 1, port: 0 }.text(Lang::Zh),
        "已向 1 台运行中的 iOS 模拟器安装并信任根证书"
    );
    assert_eq!(
        StatusMsg::IosSimNoneBooted.text(Lang::En),
        "No booted iOS Simulator found; launch Simulator first"
    );
    assert_eq!(
        StatusMsg::CopiedLinuxCaCmd("sudo update-ca-certificates".into()).text(Lang::Zh),
        "已复制系统证书安装命令 · sudo update-ca-certificates"
    );
    assert_eq!(
        StatusMsg::Shared {
            url: "http://10.0.0.1:9/s/abc".into(),
            minutes: 15,
            local_only: false,
            relay: true,
        }
        .text(Lang::Zh),
        "已复制分享地址，15 分钟内有效 · http://10.0.0.1:9/s/abc · 对方打开这个中继地址即可。"
    );
    assert_eq!(
        StatusMsg::RelayPushFailed("HTTP 401".into()).text(Lang::En),
        "Relay push failed: HTTP 401"
    );
    assert_eq!(
        StatusMsg::RelayConnected("http://10.0.0.1:9/s/abc".into()).text(Lang::Zh),
        "中继已恢复 · http://10.0.0.1:9/s/abc"
    );
    assert_eq!(
        StatusMsg::RelayNeedToken.text(Lang::En),
        "Fill in the relay token before sharing"
    );
    assert_eq!(
        StatusMsg::RelayViewOnly.text(Lang::Zh),
        "中继来的流量只能查看、过滤和复制"
    );
    assert_eq!(
        StatusMsg::RelayAcceptNeedToken.text(Lang::En),
        "Fill in the relay token before accepting uploads"
    );
}

#[test]
fn test_config_broken_toast_formatting() {
    let msg = StatusMsg::ConfigBroken {
        err: "invalid TOML syntax at line 2 col 4".to_string(),
    };
    assert_eq!(msg.toast_kind(), Some(true));
    assert_eq!(msg.toast_title(Lang::Zh), "配置错误");
    assert_eq!(msg.toast_title(Lang::En), "Configuration Error");
    let zh = msg.text(Lang::Zh);
    assert!(zh.contains("配置文件格式错误"));
    assert!(zh.contains("invalid TOML syntax at line 2 col 4"));
    let en = msg.text(Lang::En);
    assert!(en.contains("Config format error"));
    assert!(en.contains("invalid TOML syntax at line 2 col 4"));
}

#[test]
fn localize_error_translates_client_cert_errors_and_save_failure_toasts() {
    let cases = [
        "客户端证书加载失败: 加载源站 mTLS 客户端证书 (client.badssl.com): 读取客户端证书 /tmp/c.pem: 解析合并 PEM 私钥 /tmp/c.pem: 私钥已加密（ENCRYPTED PRIVATE KEY），zniff 暂不支持加密私钥；请先解密后再配置（例如：openssl pkcs8 -in encrypted.key -out decrypted.key）",
        "客户端证书加载失败: 加载源站 mTLS 客户端证书 (client.badssl.com): 读取客户端证书 /tmp/c.crt（私钥 /tmp/c.key）: 解析私钥 /tmp/c.key: 私钥已加密（Proc-Type: 4,ENCRYPTED），zniff 暂不支持加密私钥；请先解密后再配置（例如：openssl rsa -in encrypted.key -out decrypted.key）",
        "客户端证书加载失败: 加载源站 mTLS 客户端证书 (client.badssl.com): 读取客户端证书 /tmp/c.pem: 解析合并 PEM 私钥 /tmp/c.pem: PEM 中未找到私钥块（PRIVATE KEY / RSA PRIVATE KEY / EC PRIVATE KEY）",
        "客户端证书加载失败: 加载源站 mTLS 客户端证书 (client.badssl.com): 读取客户端证书 /tmp/c.crt: 证书文件 /tmp/c.crt 中未找到 CERTIFICATE",
        "客户端证书加载失败: 配置源站 mTLS 客户端证书 (mtls.example.com, cert=/tmp/a.crt, key=/tmp/b.key): invalid peer certificate: KeyMismatch",
        "客户端证书加载失败，已改为隧道: 配置源站 mTLS 客户端证书 (mtls.example.com, pem=/tmp/a.pem): invalid peer certificate: KeyMismatch",
    ];
    for raw in cases {
        let en = localize_error(Lang::En, raw);
        assert!(
            en.starts_with("Failed to load client certificate"),
            "unexpected translation: {en}"
        );
        assert!(
            !en.chars().any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)),
            "Chinese characters leaked into English error: {en}"
        );
        assert_eq!(localize_error(Lang::Zh, raw), raw);
    }

    let pref_unsaved = StatusMsg::PrefUnsaved {
        name: PrefName::Filter,
        err: "config.toml 格式错误".into(),
    };
    assert_eq!(pref_unsaved.toast_kind(), Some(true));
    assert!(
        pref_unsaved
            .text(Lang::En)
            .contains("Filter was not saved:")
    );

    let port_unsaved = StatusMsg::PortUnsaved {
        base: Box::new(StatusMsg::Listening {
            port: 8877,
            via_system_proxy: false,
        }),
        err: "read-only".into(),
    };
    assert_eq!(port_unsaved.toast_kind(), Some(true));
    assert_eq!(
        StatusMsg::ProxyOptionUnsaved("perm".into()).toast_kind(),
        Some(true)
    );
    assert_eq!(
        StatusMsg::ConfigReset {
            backup: "/tmp/config.toml.broken".into()
        }
        .toast_kind(),
        Some(false)
    );
    assert_eq!(
        StatusMsg::CopiedConfigPath("/tmp/config.toml".into()).toast_kind(),
        Some(false)
    );
}

#[test]
fn cleared_flows_and_undo_messages_are_bilingual() {
    let cleared = StatusMsg::ClearedFlows { count: 5 };
    assert_eq!(cleared.toast_kind(), Some(false));
    assert_eq!(cleared.toast_title(Lang::Zh), "已清空会话");
    assert_eq!(cleared.toast_title(Lang::En), "Session Cleared");
    assert_eq!(cleared.text(Lang::Zh), "已清空 5 条流量");
    assert_eq!(cleared.text(Lang::En), "Cleared 5 flows");
    assert_eq!(
        StatusMsg::ClearedFlows { count: 1 }.text(Lang::En),
        "Cleared 1 flow"
    );

    let undone = StatusMsg::ClearUndone { count: 5 };
    assert_eq!(undone.toast_kind(), None);
    assert_eq!(undone.text(Lang::Zh), "已恢复 5 条流量");
    assert_eq!(undone.text(Lang::En), "Restored 5 flows");
    assert_eq!(
        StatusMsg::ClearUndone { count: 1 }.text(Lang::En),
        "Restored 1 flow"
    );

    let watch = StatusMsg::WatchAlert {
        rule: "API 5xx".into(),
        target: "GET api.x.com/pay 502".into(),
        count: 2,
    };
    assert_eq!(watch.toast_kind(), Some(true));
    assert_eq!(watch.toast_title(Lang::Zh), "匹配提醒命中");
    assert_eq!(watch.toast_title(Lang::En), "Watch Alert");
    assert!(watch.text(Lang::En).contains("(+2)"));

    let bypass_added = StatusMsg::HostAddedToBypass("api.example.com".into());
    assert_eq!(bypass_added.toast_kind(), Some(false));
    assert!(bypass_added.text(Lang::Zh).contains("api.example.com"));
    assert!(bypass_added.text(Lang::En).contains("api.example.com"));

    let web_unsaved = StatusMsg::WebConfigUnsaved("请求失败".into());
    assert_eq!(web_unsaved.toast_kind(), Some(true));
    assert!(web_unsaved.text(Lang::En).contains("Request failed"));

    let web_err = StatusMsg::WebOpFailed("未授权 (401)".into());
    assert_eq!(web_err.toast_kind(), Some(true));
    assert!(web_err.text(Lang::En).contains("Unauthorized (401)"));

    assert_eq!(localize_error(Lang::En, "请求失败"), "Request failed");
    assert_eq!(
        localize_error(Lang::En, "未授权 (401)"),
        "Unauthorized (401)"
    );
    assert_eq!(
        localize_error(Lang::En, "禁止访问 (403)"),
        "Forbidden (403)"
    );

    let copied_diag = StatusMsg::CopiedDiagnostics;
    assert_eq!(copied_diag.toast_kind(), Some(false));
    assert_eq!(copied_diag.text(Lang::Zh), "已复制诊断包 (JSON)");
    assert_eq!(
        copied_diag.text(Lang::En),
        "Copied diagnostics bundle (JSON)"
    );

    let body_ok = StatusMsg::CopiedBody {
        side: Side::Response,
        hex: false,
    };
    assert_eq!(body_ok.text(Lang::Zh), "已复制响应正文");
    assert_eq!(body_ok.text(Lang::En), "Copied response body");
}
