//! Bilingual status banner and toast message text formatting for [`StatusMsg`].

use super::{Lang, PrefName, Side, StatusMsg, localize_error, t};

fn port_in_use(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("address already in use")
        || lower.contains("os error 48")
        || lower.contains("os error 10048")
        || lower.contains("only one usage of each socket address")
}

fn side_name(lang: Lang, side: Side) -> &'static str {
    match (lang, side) {
        (Lang::Zh, Side::Request) => "请求",
        (Lang::Zh, Side::Response) => "响应",
        (Lang::En, Side::Request) => "Request",
        (Lang::En, Side::Response) => "Response",
    }
}

impl StatusMsg {
    pub fn text(&self, lang: Lang) -> String {
        self.proxy_bind_text(lang)
            .or_else(|| self.proxy_config_and_ca_text(lang))
            .or_else(|| self.copy_text(lang))
            .or_else(|| self.export_and_snippet_text(lang))
            .or_else(|| self.flow_replay_share_text(lang))
            .or_else(|| self.relay_and_import_text(lang))
            .or_else(|| self.profile_and_rule_text(lang))
            .or_else(|| self.group_ca_web_text(lang))
            .or_else(|| self.update_text(lang))
            .or_else(|| self.device_and_launch_text(lang))
            .unwrap_or_else(|| self.transparent_and_script_text(lang))
    }

    fn proxy_bind_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::Idle => t(lang, "未开始", "Idle").into(),
            Self::CaUnavailable(err) => format!(
                "{} {err}",
                t(
                    lang,
                    "证书目录不可用:",
                    "Certificate directory unavailable:"
                )
            ),
            Self::Starting => t(lang, "正在启动代理…", "Starting the proxy…").into(),
            Self::BindFailed { port, err } => {
                if port_in_use(err) {
                    match lang {
                        Lang::Zh => format!(
                            "端口 {port} 已被占用。多半是另一个 zniff 窗口还在抓包。关掉那个窗口，或在底栏改一个端口再按开始。"
                        ),
                        Lang::En => format!(
                            "Port {port} is already in use. Another zniff window is probably still capturing. Close that window, or change the port in the footer and press Start."
                        ),
                    }
                } else {
                    format!(
                        "{} {port} {}: {err}",
                        t(lang, "端口", "Port"),
                        t(lang, "没有绑上", "did not bind")
                    )
                }
            }
            Self::Listening {
                port,
                via_system_proxy,
            } => {
                if *via_system_proxy {
                    format!("{} · 127.0.0.1:{port}", t(lang, "抓包中", "Capturing"))
                } else {
                    format!(
                        "{} · 127.0.0.1:{port} · {}",
                        t(lang, "抓包中", "Capturing"),
                        t(lang, "未改系统代理", "system proxy unchanged")
                    )
                }
            }
            Self::PortUnsaved { base, err } => format!(
                "{} · {} {err}",
                base.text(lang),
                t(lang, "端口没有记住:", "Port was not saved:")
            ),
            _ => return None,
        })
    }

    fn proxy_config_and_ca_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::Stopped => t(lang, "已停止", "Stopped").into(),
            Self::StoppedRestored => t(
                lang,
                "已停止，系统代理已恢复",
                "Stopped, system proxy restored",
            )
            .into(),
            Self::StopRestoreFailed(err) => format!(
                "{} {err}",
                t(
                    lang,
                    "代理已停，恢复系统代理失败:",
                    "Proxy stopped, restoring the system proxy failed:"
                )
            ),
            Self::ProxyOptionUnsaved(err) => format!(
                "{} {err}",
                t(
                    lang,
                    "系统代理选项没有记住:",
                    "System proxy option was not saved:"
                )
            ),
            Self::ProxyManual(reason) => reason.clone(),
            Self::ProxyApplyFailed { port, err } => format!(
                "{} · 127.0.0.1:{port} · {} {err}",
                t(lang, "抓包中", "Capturing"),
                t(lang, "系统代理没有改成:", "system proxy was not changed:")
            ),
            Self::ProxyRestoreFailed(err) => format!(
                "{} {err}",
                t(
                    lang,
                    "恢复系统代理失败:",
                    "Restoring the system proxy failed:"
                )
            ),
            Self::PrefUnsaved { name, err } => pref_unsaved_text(*name, err, lang),
            Self::ConfigBroken { err } => match lang {
                Lang::Zh => format!("配置文件格式错误，已使用默认配置（更改不会保存）：{err}"),
                Lang::En => {
                    format!("Config format error, using defaults (changes will not save): {err}")
                }
            },
            Self::ConfigReset { backup } => match lang {
                Lang::Zh => format!("已备份原配置至 {backup} 并重置为当前配置"),
                Lang::En => format!("Backed up broken config to {backup} and reset configuration"),
            },
            Self::CopiedConfigPath(path) => match lang {
                Lang::Zh => format!("已复制配置文件路径 · {path}"),
                Lang::En => format!("Copied config file path · {path}"),
            },
            Self::InstallFailed(err) => {
                format!("{} {err}", t(lang, "安装失败:", "Install failed:"))
            }
            Self::RemoveFailed(err) => {
                format!("{} {err}", t(lang, "移除失败:", "Remove failed:"))
            }
            Self::ExternalCaEnabled { tool } => match lang {
                Lang::Zh => format!("已复用 {tool} 根证书"),
                Lang::En => format!("Now reusing {tool} root CA"),
            },
            Self::ExternalCaRestored => t(
                lang,
                "已切回 zniff 根证书",
                "Switched back to zniff root CA",
            )
            .into(),
            Self::ExternalCaSwitchFailed { tool, err } => match lang {
                Lang::Zh => format!("复用 {tool} 证书失败: {err}"),
                Lang::En => format!("Failed to reuse {tool} CA: {err}"),
            },
            Self::ExternalCaFallback { tool } => match lang {
                Lang::Zh => format!("{tool} 证书不可用，已自动切回 zniff 根证书"),
                Lang::En => format!("{tool} CA unavailable; fell back to zniff root CA"),
            },
            _ => return None,
        })
    }

    fn copy_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::CopiedUrl => t(lang, "已复制 URL", "Copied the URL").into(),
            Self::CopiedHeaders { zh, en } => match lang {
                Lang::Zh => format!("已复制全部{zh}"),
                Lang::En => format!("Copied all {}", en.to_lowercase()),
            },
            Self::CopiedCurl { binary } => {
                if *binary {
                    t(
                        lang,
                        "已复制 cURL，二进制正文未写入命令",
                        "Copied cURL; the binary body was left out",
                    )
                    .into()
                } else {
                    t(lang, "已复制 cURL", "Copied cURL").into()
                }
            }
            Self::EmptyCopy(side) => match lang {
                Lang::Zh => format!("{}正文为空，已复制空文本", side_name(lang, *side)),
                Lang::En => {
                    format!(
                        "{} body is empty; copied an empty string",
                        side_name(lang, *side)
                    )
                }
            },
            Self::CopiedBody { side, hex } => {
                let side = side_name(lang, *side);
                match (lang, *hex) {
                    (Lang::Zh, true) => format!("{side}正文已按十六进制复制"),
                    (Lang::Zh, false) => format!("已复制{side}正文"),
                    (Lang::En, true) => format!("{side} body copied as hex"),
                    (Lang::En, false) => format!("Copied {} body", side.to_ascii_lowercase()),
                }
            }
            Self::CopiedJsonValue => t(lang, "已复制 JSON 值", "Copied JSON value").into(),
            Self::CopiedMessage => t(lang, "已复制消息", "Copied message").into(),
            Self::WsFrameSent => t(lang, "已发送 WebSocket 帧", "Sent WebSocket frame").into(),
            Self::WsSendFailed(err) => format!(
                "{} {}",
                t(lang, "发送失败:", "Send failed:"),
                localize_error(lang, err)
            ),
            Self::CopiedThinking => t(lang, "已复制思考过程", "Copied thinking").into(),
            Self::CopiedToolArgs => t(lang, "已复制工具参数", "Copied tool arguments").into(),
            Self::CopiedMarker => t(lang, "已复制标记名称", "Copied marker label").into(),
            Self::CopiedGraphqlSummary => {
                t(lang, "已复制 GraphQL 摘要", "Copied GraphQL summary").into()
            }
            Self::EmptyResponse => t(lang, "响应正文为空", "Response body is empty").into(),
            Self::SaveCancelled => t(lang, "已取消保存", "Save cancelled").into(),
            Self::SaveFailed(err) => format!(
                "{} {}",
                t(lang, "没有写成文件:", "Could not write the file:"),
                localize_error(lang, err)
            ),
            Self::Saved(path) => format!("{} {path}", t(lang, "已保存", "Saved")),
            _ => return None,
        })
    }

    fn export_and_snippet_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::ExportCancelled => t(lang, "已取消导出", "Export cancelled").into(),
            Self::ExportFailed(err) => format!("{} {err}", t(lang, "导出失败:", "Export failed:")),
            Self::Exported(path) => format!("{} {path}", t(lang, "已导出", "Exported")),
            Self::MockExported { files, hosts } => match lang {
                Lang::Zh => {
                    format!("已生成 {files} 个本地 Mock 文件并添加 {hosts} 条 map-local 规则")
                }
                Lang::En => {
                    format!("Exported {files} mock file(s) and added {hosts} map-local rule(s)")
                }
            },
            Self::CopiedOpenApi { paths, operations } => match lang {
                Lang::Zh => {
                    format!("已复制 OpenAPI 3.0 YAML · {paths} 个路径 / {operations} 个接口")
                }
                Lang::En => {
                    format!("Copied OpenAPI 3.0 YAML · {paths} path(s), {operations} operation(s)")
                }
            },
            Self::CopiedEnv => t(lang, "已复制代理环境变量", "Copied the proxy environment").into(),
            Self::CopiedMcpConfig(port) => match lang {
                Lang::Zh => format!("已复制 MCP 配置 · http://127.0.0.1:{port}/mcp"),
                Lang::En => format!("Copied MCP config · http://127.0.0.1:{port}/mcp"),
            },
            Self::CopiedFetch => t(lang, "已复制 fetch", "Copied fetch").into(),
            Self::CopiedPython => {
                t(lang, "已复制 Python requests", "Copied Python requests").into()
            }
            Self::CopiedRustReqwest => t(lang, "已复制 Rust reqwest", "Copied Rust reqwest").into(),
            Self::CopiedGoHttp => t(lang, "已复制 Go net/http", "Copied Go net/http").into(),
            Self::CopiedHttpie => t(lang, "已复制 HTTPie", "Copied HTTPie").into(),
            Self::CopiedPowerShell => t(lang, "已复制 PowerShell", "Copied PowerShell").into(),
            Self::CopiedAxios => t(lang, "已复制 axios", "Copied axios").into(),
            Self::CopiedKotlinOkHttp => {
                t(lang, "已复制 Kotlin OkHttp", "Copied Kotlin OkHttp").into()
            }
            Self::CopiedSwiftUrlSession => {
                t(lang, "已复制 Swift URLSession", "Copied Swift URLSession").into()
            }
            Self::CopiedAiContext => t(
                lang,
                "已复制脱敏 AI 上下文 (Markdown)",
                "Copied redacted AI context (Markdown)",
            )
            .into(),
            Self::CopiedInterface => t(
                lang,
                "已复制 TypeScript interface",
                "Copied the TypeScript interface",
            )
            .into(),
            Self::CopiedRustStruct => {
                t(lang, "已复制 Rust 结构体", "Copied the Rust struct").into()
            }
            Self::InterfaceUnavailable => t(
                lang,
                "响应不是 JSON 对象或数组",
                "Response is not a JSON object or array",
            )
            .into(),
            Self::CopiedLinuxCaCmd(cmd) => match lang {
                Lang::Zh => format!("已复制系统证书安装命令 · {cmd}"),
                Lang::En => format!("Copied system CA install command · {cmd}"),
            },
            Self::CopiedAndroidCertGuide => t(
                lang,
                "已复制 Android 7+ 证书配置",
                "Copied Android 7+ certificate config",
            )
            .into(),
            Self::CopiedSystemInfo => t(lang, "已复制系统与环境信息", "Copied system info").into(),
            Self::CopiedDiagnostics => t(
                lang,
                "已复制诊断包 (JSON)",
                "Copied diagnostics bundle (JSON)",
            )
            .into(),
            _ => return None,
        })
    }

    fn flow_replay_share_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::FlowGone => t(lang, "这条记录已经不在了", "That flow is gone").into(),
            Self::BreakDone => t(lang, "这个断点已经结束", "That break already finished").into(),
            Self::NeedSelection => t(lang, "先选一条流量", "Select a flow first").into(),
            Self::NeedUrl => t(
                lang,
                "请输入请求 URL（或粘贴 cURL 命令）",
                "Enter a request URL (or paste a cURL command)",
            )
            .into(),
            Self::Replayed(id) => format!("{} #{id}", t(lang, "已重放为", "Replayed as")),
            Self::Repeated { id, count } => {
                format!("{} #{id} ×{count}", t(lang, "已批量重放", "Repeated"))
            }
            Self::ReplayFailed(err) => format!(
                "{} {}",
                t(lang, "重放失败:", "Replay failed:"),
                localize_error(lang, err)
            ),
            Self::Shared {
                url,
                minutes,
                local_only,
                relay,
            } => {
                let base = match lang {
                    Lang::Zh => format!("已复制分享地址，{minutes} 分钟内有效 · {url}"),
                    Lang::En => format!("Copied the share link, valid for {minutes} min · {url}"),
                };
                if *relay {
                    format!(
                        "{base} · {}",
                        t(
                            lang,
                            "对方打开这个中继地址即可。",
                            "The other person opens this relay address."
                        )
                    )
                } else if *local_only {
                    format!(
                        "{base} · {}",
                        t(
                            lang,
                            "只在本机可打开。打开局域网后，别人才能访问。",
                            "This computer only. Turn on LAN for other people."
                        )
                    )
                } else {
                    base
                }
            }
            Self::RelayBadUrl => t(
                lang,
                "中继地址要写成 http(s)://主机:端口[/前缀]",
                "Relay address must look like http(s)://host:port[/prefix]",
            )
            .into(),
            Self::RelayNeedToken => t(
                lang,
                "先填写中继密钥，再分享",
                "Fill in the relay token before sharing",
            )
            .into(),
            Self::RelayAcceptNeedToken => t(
                lang,
                "先填写中继密钥，再接收上传",
                "Fill in the relay token before accepting uploads",
            )
            .into(),
            Self::RelayViewOnly => t(
                lang,
                "中继来的流量只能查看、过滤和复制",
                "Relay flows can only be viewed, filtered, and copied",
            )
            .into(),
            Self::RelayPushFailed(err) => format!(
                "{} {}",
                t(lang, "中继推送失败:", "Relay push failed:"),
                localize_error(lang, err)
            ),
            Self::RelayConnected(url) => format!(
                "{} · {url}",
                t(lang, "中继已恢复", "Relay is receiving again")
            ),
            _ => return None,
        })
    }

    fn relay_and_import_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::ShareNeedsCapture => t(
                lang,
                "先按开始，分享地址才打得开",
                "Press Start first. The share link needs the proxy.",
            )
            .into(),
            Self::ShareStopped => t(lang, "已停止分享", "Sharing stopped").into(),
            Self::ImportFailed(err) => format!("{} {err}", t(lang, "导入失败:", "Import failed:")),
            Self::Imported { count, path } => format!(
                "{} {count} {} · {path}",
                t(lang, "已导入", "Imported"),
                t(lang, "条", "flows")
            ),
            Self::SessionRestored { count, name } => match lang {
                Lang::Zh => format!("已恢复 {count} 条流量到主会话 · {name}"),
                Lang::En if *count == 1 => format!("Restored 1 flow to live session · {name}"),
                Lang::En => format!("Restored {count} flows to live session · {name}"),
            },
            Self::PinLimit => t(lang, "星标已满 32 条", "The star list is full at 32").into(),
            Self::BaselineSet => t(lang, "已设为对比基准", "Set as the comparison baseline").into(),
            Self::BaselineCleared => {
                t(lang, "已取消对比基准", "Cleared the comparison baseline").into()
            }
            Self::SequenceGenerated { count } => match lang {
                Lang::Zh => format!("已生成 {count} 条流量的时序图并复制 Mermaid"),
                Lang::En => {
                    format!("Generated sequence diagram for {count} flows and copied Mermaid")
                }
            },
            Self::CopiedMermaid => t(
                lang,
                "已复制 Mermaid 时序图",
                "Copied Mermaid sequence diagram",
            )
            .into(),
            Self::CopiedMermaidMarkdown => t(
                lang,
                "已复制 Markdown 时序图",
                "Copied Markdown sequence diagram",
            )
            .into(),
            Self::ClearedFlows { count } => match lang {
                Lang::Zh => format!("已清空 {count} 条流量"),
                Lang::En if *count == 1 => "Cleared 1 flow".to_string(),
                Lang::En => format!("Cleared {count} flows"),
            },
            Self::ClearUndone { count } => match lang {
                Lang::Zh => format!("已恢复 {count} 条流量"),
                Lang::En if *count == 1 => "Restored 1 flow".to_string(),
                Lang::En => format!("Restored {count} flows"),
            },
            Self::WatchAlert {
                rule,
                target,
                count,
            } => {
                if *count > 1 {
                    format!("{rule} (+{count}) · {target}")
                } else {
                    format!("{rule} · {target}")
                }
            }
            Self::UiZoomChanged(pct) => match lang {
                Lang::Zh => format!("界面缩放 {pct}%"),
                Lang::En => format!("UI zoom {pct}%"),
            },
            Self::ReadOnlyTab => t(
                lang,
                "当前为只读导入标签，请切换回「实时会话」执行此操作",
                "Imported tab is read-only; switch to Live to modify",
            )
            .into(),
            Self::TabLimitReached(limit) => match lang {
                Lang::Zh => format!("最多同时打开 {limit} 个导入标签，请先关闭旧标签"),
                Lang::En => {
                    format!("Up to {limit} imported tabs can be open at once; close one first")
                }
            },
            _ => return None,
        })
    }

    fn profile_and_rule_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::ProfilesExported { count } => match lang {
                Lang::Zh => {
                    if *count == 1 {
                        "已导出当前预设到剪贴板".into()
                    } else {
                        format!("已导出 {count} 个预设到剪贴板")
                    }
                }
                Lang::En => {
                    if *count == 1 {
                        "Exported current preset to clipboard".into()
                    } else {
                        format!("Exported {count} presets to clipboard")
                    }
                }
            },
            Self::ProfilesImported { count } => match lang {
                Lang::Zh => format!("已导入 {count} 个预设"),
                Lang::En => format!("Imported {count} presets"),
            },
            Self::RulesMigrated {
                source,
                converted,
                unmapped,
            } => match (lang, *unmapped) {
                (Lang::Zh, 0) => format!("已从 {source} 转换并应用 {converted} 条规则"),
                (Lang::Zh, u) => {
                    format!("已从 {source} 转换 {converted} 条规则（{u} 条未映射已保留为注释）")
                }
                (Lang::En, 0) => format!("Converted {converted} rules from {source}"),
                (Lang::En, u) => {
                    format!(
                        "Converted {converted} rules from {source} ({u} unmapped kept as # comments)"
                    )
                }
            },
            Self::ProfileSaved(name) => match lang {
                Lang::Zh => format!("已保存预设「{name}」"),
                Lang::En => format!("Saved preset \"{name}\""),
            },
            Self::ProfileRestored(name) => match lang {
                Lang::Zh => format!("已恢复历史预设「{name}」"),
                Lang::En => format!("Restored preset \"{name}\" from history"),
            },
            Self::ProfileReverted(name) => match lang {
                Lang::Zh => format!("已丢弃修改，还原预设「{name}」"),
                Lang::En => format!("Discarded changes and restored preset \"{name}\""),
            },
            Self::MappedLocal(target) => match lang {
                Lang::Zh => format!("已添加本地映射规则 · {target}"),
                Lang::En => format!("Added map-local rule · {target}"),
            },
            Self::ReplayHarEnabled { pattern, path } => match lang {
                Lang::Zh => format!("已为 {pattern} 启用 HAR 回放 · {path}"),
                Lang::En => format!("Enabled replay-har for {pattern} · {path}"),
            },
            Self::BreakRuleAdded(target) => match lang {
                Lang::Zh => format!("已添加断点规则: {target}"),
                Lang::En => format!("Added break rule: {target}"),
            },
            Self::PrimaryFilterPausedForWatch => t(
                lang,
                "主过滤与提醒规则冲突，已自动暂停主过滤",
                "Paused primary filter so Watch hits are visible",
            )
            .into(),
            Self::ProtoEditInEditor => t(
                lang,
                "请在上方纯文本编辑器中修改 proto 规则",
                "Edit proto rules in the text editor above",
            )
            .into(),
            Self::RulesCleared => t(lang, "已清空当前规则内容", "Cleared rules editor").into(),
            _ => return None,
        })
    }

    fn group_ca_web_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::RuleGroupDeleted(name) => match lang {
                Lang::Zh => format!("已删除规则分组「{name}」"),
                Lang::En => format!("Deleted rule group \"{name}\""),
            },
            Self::PresetDeleted(name) => match lang {
                Lang::Zh => format!("已删除预设「{name}」"),
                Lang::En => format!("Deleted preset \"{name}\""),
            },
            Self::ComposeHistoryCleared => {
                t(lang, "已清空最近构造记录", "Cleared recent compose history").into()
            }
            Self::NetworkPresetApplied { name, re_enabled } => match (lang, re_enabled) {
                (Lang::Zh, true) => format!("已开启规则引擎并应用网络预设 · {name}"),
                (Lang::Zh, false) => format!("已应用网络预设 · {name}"),
                (Lang::En, true) => format!("Enabled rules engine and applied preset · {name}"),
                (Lang::En, false) => format!("Applied network preset · {name}"),
            },
            Self::NetworkPresetCleared { kept_custom } => match (lang, kept_custom) {
                (Lang::Zh, true) => "已停用自定义 Network 规则分组（保留原规则）".to_string(),
                (Lang::Zh, false) => "已恢复正常网络（无限制）".to_string(),
                (Lang::En, true) => "Paused custom Network rule group (rules kept)".to_string(),
                (Lang::En, false) => "Network throttling cleared".to_string(),
            },
            Self::RuleGroupLimitReached(limit) => match lang {
                Lang::Zh => format!("最多支持 {limit} 个规则分组"),
                Lang::En => format!("Maximum {limit} rule groups reached"),
            },
            Self::RuleGroupExists(name) => match lang {
                Lang::Zh => format!("规则分组「{name}」已存在，已切换"),
                Lang::En => format!("Switched to existing rule group \"{name}\""),
            },
            Self::RuleGroupMissing(name) => match lang {
                Lang::Zh => format!("规则分组「{name}」已被删除"),
                Lang::En => format!("Rule group \"{name}\" was deleted"),
            },
            Self::PresetSwitched(name) => match lang {
                Lang::Zh => format!("已切换预设「{name}」"),
                Lang::En => format!("Switched to preset \"{name}\""),
            },
            Self::TemplateRuleAdded(line) => match lang {
                Lang::Zh => format!("已添加规则 · {line}"),
                Lang::En => format!("Added rule · {line}"),
            },
            Self::TemplateRuleAlreadyPresent(line) => match lang {
                Lang::Zh => format!("规则已存在 · {line}"),
                Lang::En => format!("Rule already present · {line}"),
            },
            Self::CaInstalled => t(
                lang,
                "已安装并信任 zniff 根证书",
                "Installed and trusted zniff root CA",
            )
            .into(),
            Self::CaInstalledNeedsTrust => t(
                lang,
                "根证书已写入系统，但尚未被信任；请在钥匙串/证书库设为「始终信任」",
                "Root CA installed, but not yet trusted; set it to Always Trust in Keychain/store",
            )
            .into(),
            Self::CaRemoved => t(
                lang,
                "已从系统移除 zniff 根证书",
                "Removed zniff root CA from system trust",
            )
            .into(),
            Self::HostAddedToBypass(host) => match lang {
                Lang::Zh => format!("已将 {host} 加入直通名单，新连接将直接隧道转发"),
                Lang::En => {
                    format!("Added {host} to bypass list; new connections will tunnel directly")
                }
            },
            Self::WebConfigUnsaved(err) => format!(
                "{} {}",
                t(lang, "服务端配置没有保存:", "Server config was not saved:"),
                localize_error(lang, err)
            ),
            Self::WebOpFailed(err) => format!(
                "{} {}",
                t(lang, "Web 操作失败:", "Web action failed:"),
                localize_error(lang, err)
            ),
            _ => return None,
        })
    }

    fn update_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::UpdateChecking => t(lang, "正在检查更新…", "Checking for updates…").into(),
            Self::UpdateUpToDate(ver) => match lang {
                Lang::Zh => format!("当前已是最新版本 v{ver}"),
                Lang::En => format!("Already up to date (v{ver})"),
            },
            Self::UpdateAvailable(ver) => match lang {
                Lang::Zh => format!("发现新版本 {ver}，可在顶栏或更多菜单中点击升级"),
                Lang::En => {
                    format!("New version {ver} available; click Upgrade in toolbar or More")
                }
            },
            Self::UpdateCheckFailed(err) => match lang {
                Lang::Zh => format!("检查更新失败: {err}"),
                Lang::En => format!("Update check failed: {err}"),
            },
            Self::UpdateDownloading { version, progress } => match lang {
                Lang::Zh => format!("正在下载 {version} ({progress})…"),
                Lang::En => format!("Downloading {version} ({progress})…"),
            },
            Self::UpdateInstalling(ver) => match lang {
                Lang::Zh => format!("正在安装 {ver}…"),
                Lang::En => format!("Installing {ver}…"),
            },
            Self::UpdateRestarting(ver) => match lang {
                Lang::Zh => format!("已安装 {ver}，正在重启应用…"),
                Lang::En => format!("Installed {ver}, restarting…"),
            },
            Self::UpdateOpenedInstaller(ver) => match lang {
                Lang::Zh => format!("已打开 {ver} 安装镜像，拖入 Applications 后重启"),
                Lang::En => format!("Opened {ver} installer; drag to Applications and restart"),
            },
            Self::UpdateFailed { version, err } => match lang {
                Lang::Zh => format!("升级 {version} 失败: {err}"),
                Lang::En => format!("Failed to update to {version}: {err}"),
            },
            _ => return None,
        })
    }

    fn device_and_launch_text(&self, lang: Lang) -> Option<String> {
        Some(match self {
            Self::IosSimInstalled { count, port } => match (lang, *port) {
                (Lang::Zh, 0) => format!("已向 {count} 台运行中的 iOS 模拟器安装并信任根证书"),
                (Lang::En, 0) => {
                    format!("Installed and trusted root CA on {count} booted iOS simulator(s)")
                }
                (Lang::Zh, port) => format!(
                    "已向 {count} 台运行中的 iOS 模拟器安装并信任根证书，HTTP/HTTPS 代理设为 127.0.0.1:{port}"
                ),
                (Lang::En, port) => format!(
                    "Installed and trusted the root CA on {count} booted iOS simulator(s); HTTP/HTTPS proxy is 127.0.0.1:{port}"
                ),
            },
            Self::IosSimNoneBooted => t(
                lang,
                "未检测到运行中的 iOS 模拟器，请先启动 Simulator",
                "No booted iOS Simulator found; launch Simulator first",
            )
            .into(),
            Self::IosSimFailed(err) => match lang {
                Lang::Zh => format!("iOS 模拟器配置失败: {err}"),
                Lang::En => format!("iOS Simulator setup failed: {err}"),
            },
            Self::BrowserLaunched { name, port } => match lang {
                Lang::Zh => {
                    format!("已启动隔离 {name}，代理 127.0.0.1:{port}（免改系统代理与证书）")
                }
                Lang::En => format!(
                    "Launched isolated {name} via 127.0.0.1:{port} (no OS proxy/CA changes)"
                ),
            },
            Self::BrowserLaunchFailed(err) => match lang {
                Lang::Zh => format!("启动隔离浏览器失败: {err}"),
                Lang::En => format!("Failed to launch isolated browser: {err}"),
            },
            Self::TerminalLaunched { name, port } => match lang {
                Lang::Zh => format!("已在 {name} 中打开预注入代理终端（127.0.0.1:{port}）"),
                Lang::En => format!("Opened proxied {name} terminal (127.0.0.1:{port})"),
            },
            Self::TerminalLaunchFailed(err) => match lang {
                Lang::Zh => format!("启动代理终端失败: {err}"),
                Lang::En => format!("Failed to launch proxied terminal: {err}"),
            },
            Self::AppLaunched { name, port } => match lang {
                Lang::Zh => format!("已通过代理 127.0.0.1:{port} 启动 {name}"),
                Lang::En => format!("Launched {name} via proxy 127.0.0.1:{port}"),
            },
            Self::AppLaunchFailed(err) => match lang {
                Lang::Zh => format!("启动应用抓包失败: {err}"),
                Lang::En => format!("Failed to launch app with proxy: {err}"),
            },
            Self::AdbConfigured {
                count,
                port,
                cert_pushed,
            } => match (lang, *cert_pushed) {
                (Lang::Zh, true) => format!(
                    "已为 {count} 台 Android 设备配置 adb 反向代理 127.0.0.1:{port}，并推送根证书至 /sdcard/Download/zniff-ca.crt"
                ),
                (Lang::Zh, false) => {
                    format!("已为 {count} 台 Android 设备配置 adb 反向代理 127.0.0.1:{port}")
                }
                (Lang::En, true) => format!(
                    "Configured adb proxy 127.0.0.1:{port} on {count} Android device(s) and pushed CA to /sdcard/Download/zniff-ca.crt"
                ),
                (Lang::En, false) => {
                    format!("Configured adb proxy 127.0.0.1:{port} on {count} Android device(s)")
                }
            },
            Self::AdbCleared(count) => match lang {
                Lang::Zh => format!("已还原 {count} 台 Android 设备的 adb 代理"),
                Lang::En => format!("Cleared adb proxy on {count} Android device(s)"),
            },
            Self::AdbNoneConnected => t(
                lang,
                "未检测到已授权的 Android 设备，请先连接 USB/模拟器并开启调试",
                "No authorized Android device found; connect a device/emulator with USB debugging",
            )
            .into(),
            Self::AdbFailed(err) => match lang {
                Lang::Zh => format!("Android adb 配置失败: {err}"),
                Lang::En => format!("Android adb setup failed: {err}"),
            },
            _ => return None,
        })
    }

    fn transparent_and_script_text(&self, lang: Lang) -> String {
        match self {
            Self::TransparentProxyStarted => t(
                lang,
                "已开启透明按进程抓包（未改系统代理）",
                "Transparent per-process capture enabled (system proxy unchanged)",
            )
            .into(),
            Self::TransparentProxyNeedsApproval => t(
                lang,
                "请在系统设置 → 隐私与安全性 / 登录项与扩展中允许 zniff 网络扩展",
                "Allow zniff network extension in System Settings → Privacy & Security / Login Items & Extensions",
            )
            .into(),
            Self::TransparentProxyStopped => {
                t(lang, "已关闭透明按进程抓包", "Transparent capture stopped").into()
            }
            Self::TransparentProxyFailed(err) => match lang {
                Lang::Zh => format!("透明按进程抓包失败: {err}"),
                Lang::En => format!("Transparent capture failed: {}", localize_error(lang, err)),
            },
            Self::TransparentProxyNeedsApplications => if cfg!(target_os = "linux") {
                t(
                    lang,
                    "需要 Linux 5.12+ 且启用 cgroup v2 (/sys/fs/cgroup) 才能开启透明按进程抓包",
                    "Linux 5.12+ with cgroup v2 (/sys/fs/cgroup) is required for Transparent Proxy",
                )
            } else if cfg!(target_os = "windows") {
                t(
                    lang,
                    "请以管理员身份运行 zniff 并随附 WinDivert.dll / WinDivert64.sys 后再开启透明按进程抓包",
                    "Run zniff as Administrator with WinDivert.dll / WinDivert64.sys to enable Transparent Proxy",
                )
            } else {
                t(
                    lang,
                    "请先将 zniff.app 拖入 /Applications 目录后再开启透明按进程抓包",
                    "Move zniff.app into /Applications first to activate Transparent Proxy",
                )
            }
            .into(),
            Self::TransparentProxyNeedsTargets => t(
                lang,
                "请先选择至少一个目标应用，或切换为「全部应用」后再开启透明抓包",
                "Select at least one target app or switch to All Apps before starting Transparent Proxy",
            )
            .into(),
            Self::ScriptsInitialized { path } => match lang {
                Lang::Zh => format!("已初始化脚本目录并复制路径 · {path}"),
                Lang::En => format!("Initialized scripts dir & copied path · {path}"),
            },
            Self::ScriptActionCompleted { id, summary } => {
                if summary.trim().is_empty() {
                    match lang {
                        Lang::Zh => format!("脚本 @{id} 执行完成"),
                        Lang::En => format!("Script @{id} completed"),
                    }
                } else {
                    format!("@{id} · {summary}")
                }
            }
            Self::ScriptActionFailed(err) => match lang {
                Lang::Zh => format!("脚本执行失败: {err}"),
                Lang::En => format!("Script failed: {err}"),
            },
            Self::ProFeatureRequiresLicense(feature) => match lang {
                Lang::Zh => format!(
                    "14 天试用已结束，{}需要 zniff Pro 许可证，已打开「许可证」设置。",
                    feature.label_zh()
                ),
                Lang::En => format!(
                    "14-day Pro trial ended — {} requires zniff Pro (opened License settings).",
                    feature.label_en()
                ),
            },
            Self::LicenseActivated => {
                t(lang, "已激活 zniff Pro 许可证", "zniff Pro license activated").into()
            }
            Self::LicenseDeactivated => t(
                lang,
                "已从此设备移除许可证",
                "License removed from this device",
            )
            .into(),
            Self::LicenseInvalid(err) => match lang {
                Lang::Zh => format!("许可证无效: {err}"),
                Lang::En => format!("Invalid license: {err}"),
            },
            _ => String::new(),
        }
    }
}

fn pref_unsaved_text(name: PrefName, err: &str, lang: Lang) -> String {
    let label = match name {
        PrefName::Filter => t(lang, "过滤条件没有记住:", "Filter was not saved:"),
        PrefName::Bypass => t(lang, "直通名单没有记住:", "Bypass list was not saved:"),
        PrefName::Rules => t(lang, "规则没有记住:", "Rules were not saved:"),
        PrefName::Upstream => t(lang, "上游代理没有记住:", "Upstream proxy was not saved:"),
        PrefName::ProxyAuth => t(lang, "代理认证没有记住:", "Proxy auth was not saved:"),
        PrefName::AllowHosts => t(lang, "允许域名没有记住:", "Allowed hosts were not saved:"),
        PrefName::SslKeylog => t(
            lang,
            "TLS 密钥日志没有记住:",
            "TLS key log path was not saved:",
        ),
        PrefName::Profiles => t(lang, "预设没有记住:", "Presets were not saved:"),
        PrefName::Port => t(lang, "端口没有记住:", "Port was not saved:"),
        PrefName::Lan => t(lang, "局域网开关没有记住:", "LAN switch was not saved:"),
        PrefName::List => t(lang, "列表设置没有记住:", "List layout was not saved:"),
        PrefName::Pretty => t(lang, "默认展示没有记住:", "Default view was not saved:"),
        PrefName::Tunnel => t(
            lang,
            "隧道失败开关没有记住:",
            "Tunnel failure switch was not saved:",
        ),
        PrefName::Capture => t(lang, "抓包开关没有记住:", "Capture switch was not saved:"),
        PrefName::Relay => t(lang, "中继设置没有记住:", "Relay settings were not saved:"),
        PrefName::Redact => t(
            lang,
            "脱敏设置没有记住:",
            "Redaction settings were not saved:",
        ),
        PrefName::Language => t(lang, "界面语言没有记住:", "Language setting was not saved:"),
        PrefName::Window => t(lang, "窗口尺寸没有记住:", "Window size was not saved:"),
        PrefName::Font => t(lang, "字体设置没有记住：", "Font settings were not saved:"),
        PrefName::Theme => t(lang, "主题模式没有记住:", "Theme mode was not saved:"),
        PrefName::UiZoom => t(lang, "界面缩放没有记住:", "UI zoom was not saved:"),
        PrefName::ReduceTransparency => t(
            lang,
            "降低透明度设置没有记住:",
            "Reduce transparency setting was not saved:",
        ),
        PrefName::TransparentProxy => t(
            lang,
            "透明代理设置没有记住:",
            "Transparent proxy settings were not saved:",
        ),
        PrefName::ReverseProxy => t(
            lang,
            "反向代理配置没有记住:",
            "Reverse proxy settings were not saved:",
        ),
        PrefName::Timeouts => t(
            lang,
            "转发超时设置没有记住:",
            "Forwarding timeout settings were not saved:",
        ),
        PrefName::MaxBodySize => t(
            lang,
            "最大抓取体上限没有记住:",
            "Max body size limit was not saved:",
        ),
        PrefName::Onboarding => t(
            lang,
            "引导提示状态没有记住:",
            "Onboarding banner preference was not saved:",
        ),
        PrefName::Shortcuts => t(
            lang,
            "快捷键配置没有记住:",
            "Keyboard shortcut preferences were not saved:",
        ),
        PrefName::UpdateMirror => t(
            lang,
            "更新镜像源设置没有记住:",
            "Update mirror preference was not saved:",
        ),
        PrefName::License => t(
            lang,
            "许可证设置没有记住:",
            "License preferences were not saved:",
        ),
    };
    let err = localize_error(lang, err);
    format!("{label} {err}")
}
