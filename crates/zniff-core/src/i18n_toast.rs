//! Toast notification classification (`Some(false)` success, `Some(true)` warning) and titles.

use super::{Lang, StatusMsg, t};

impl StatusMsg {
    /// `Some(false)` for a normal/success toast, `Some(true)` for a warning/error
    /// toast, or `None` for persistent status updates (e.g. `Idle`, `Listening`).
    pub fn toast_kind(&self) -> Option<bool> {
        if self.is_success_toast() {
            Some(false)
        } else if self.is_warning_toast() {
            Some(true)
        } else {
            None
        }
    }

    fn is_success_toast(&self) -> bool {
        matches!(
            self,
            Self::ProfilesExported { .. }
                | Self::ProfilesImported { .. }
                | Self::RulesMigrated { .. }
                | Self::ProfileSaved(_)
                | Self::ProfileRestored(_)
                | Self::ProfileReverted(_)
                | Self::Exported(_)
                | Self::MockExported { .. }
                | Self::Imported { .. }
                | Self::SessionRestored { .. }
                | Self::Saved(_)
                | Self::CopiedUrl
                | Self::CopiedHeaders { .. }
                | Self::CopiedCurl { .. }
                | Self::CopiedBody { .. }
                | Self::CopiedJsonValue
                | Self::CopiedMessage
                | Self::WsFrameSent
                | Self::CopiedThinking
                | Self::CopiedToolArgs
                | Self::CopiedMarker
                | Self::CopiedGraphqlSummary
                | Self::CopiedEnv
                | Self::CopiedMcpConfig(_)
                | Self::CopiedFetch
                | Self::CopiedPython
                | Self::CopiedRustReqwest
                | Self::CopiedGoHttp
                | Self::CopiedHttpie
                | Self::CopiedPowerShell
                | Self::CopiedAxios
                | Self::CopiedKotlinOkHttp
                | Self::CopiedSwiftUrlSession
                | Self::CopiedAiContext
                | Self::CopiedInterface
                | Self::CopiedRustStruct
                | Self::CopiedMermaid
                | Self::CopiedMermaidMarkdown
                | Self::SequenceGenerated { .. }
                | Self::CopiedLinuxCaCmd(_)
                | Self::CopiedAndroidCertGuide
                | Self::Shared { .. }
                | Self::ShareStopped
                | Self::RelayConnected(_)
                | Self::MappedLocal(_)
                | Self::ReplayHarEnabled { .. }
                | Self::BreakRuleAdded(_)
                | Self::PrimaryFilterPausedForWatch
                | Self::NetworkPresetApplied { .. }
                | Self::NetworkPresetCleared { .. }
                | Self::RuleGroupExists(_)
                | Self::PresetSwitched(_)
                | Self::TemplateRuleAdded(_)
                | Self::CaInstalled
                | Self::CaRemoved
                | Self::HostAddedToBypass(_)
                | Self::RulesCleared
                | Self::RuleGroupDeleted(_)
                | Self::PresetDeleted(_)
                | Self::ComposeHistoryCleared
                | Self::BaselineSet
                | Self::BaselineCleared
                | Self::Replayed(_)
                | Self::Repeated { .. }
                | Self::IosSimInstalled { .. }
                | Self::BrowserLaunched { .. }
                | Self::TerminalLaunched { .. }
                | Self::AppLaunched { .. }
                | Self::AdbConfigured { .. }
                | Self::AdbCleared(_)
                | Self::ExternalCaEnabled { .. }
                | Self::ExternalCaRestored
                | Self::ConfigReset { .. }
                | Self::CopiedConfigPath(_)
                | Self::CopiedOpenApi { .. }
                | Self::CopiedSystemInfo
                | Self::CopiedDiagnostics
                | Self::UpdateUpToDate(_)
                | Self::UpdateAvailable(_)
                | Self::ClearedFlows { .. }
                | Self::UiZoomChanged(_)
                | Self::UpdateOpenedInstaller(_)
                | Self::TransparentProxyStarted
                | Self::TransparentProxyStopped
                | Self::ScriptsInitialized { .. }
                | Self::ScriptActionCompleted { .. }
        )
    }

    fn is_warning_toast(&self) -> bool {
        matches!(
            self,
            Self::ExportFailed(_)
                | Self::ImportFailed(_)
                | Self::SaveFailed(_)
                | Self::PrefUnsaved { .. }
                | Self::PortUnsaved { .. }
                | Self::ProxyOptionUnsaved(_)
                | Self::WebConfigUnsaved(_)
                | Self::WebOpFailed(_)
                | Self::ProxyManual(_)
                | Self::ReplayFailed(_)
                | Self::WsSendFailed(_)
                | Self::InstallFailed(_)
                | Self::RemoveFailed(_)
                | Self::ExternalCaSwitchFailed { .. }
                | Self::ExternalCaFallback { .. }
                | Self::BindFailed { .. }
                | Self::CaUnavailable(_)
                | Self::StopRestoreFailed(_)
                | Self::ProxyApplyFailed { .. }
                | Self::ProxyRestoreFailed(_)
                | Self::EmptyCopy(_)
                | Self::EmptyResponse
                | Self::InterfaceUnavailable
                | Self::PinLimit
                | Self::ShareNeedsCapture
                | Self::RelayBadUrl
                | Self::RelayNeedToken
                | Self::RelayAcceptNeedToken
                | Self::RelayViewOnly
                | Self::RelayPushFailed(_)
                | Self::NeedSelection
                | Self::NeedUrl
                | Self::FlowGone
                | Self::BreakDone
                | Self::IosSimNoneBooted
                | Self::IosSimFailed(_)
                | Self::BrowserLaunchFailed(_)
                | Self::TerminalLaunchFailed(_)
                | Self::AppLaunchFailed(_)
                | Self::AdbNoneConnected
                | Self::AdbFailed(_)
                | Self::UpdateCheckFailed(_)
                | Self::UpdateFailed { .. }
                | Self::WatchAlert { .. }
                | Self::ConfigBroken { .. }
                | Self::ReadOnlyTab
                | Self::TabLimitReached(_)
                | Self::TransparentProxyNeedsApproval
                | Self::TransparentProxyFailed(_)
                | Self::TransparentProxyNeedsApplications
                | Self::TransparentProxyNeedsTargets
                | Self::CaInstalledNeedsTrust
                | Self::ProtoEditInEditor
                | Self::RuleGroupLimitReached(_)
                | Self::RuleGroupMissing(_)
                | Self::TemplateRuleAlreadyPresent(_)
                | Self::ScriptActionFailed(_)
        )
    }

    pub fn toast_title(&self, lang: Lang) -> &'static str {
        match self {
            Self::ProfilesExported { .. } | Self::Exported(_) | Self::MockExported { .. } => {
                t(lang, "导出成功", "Export Succeeded")
            }
            Self::ProfilesImported { .. } | Self::Imported { .. } | Self::RulesMigrated { .. } => {
                t(lang, "导入成功", "Import Succeeded")
            }
            Self::SessionRestored { .. } => t(lang, "已恢复到实时会话", "Restored to Live Session"),
            Self::ProfileSaved(_)
            | Self::Saved(_)
            | Self::MappedLocal(_)
            | Self::BreakRuleAdded(_) => t(lang, "保存成功", "Saved Successfully"),
            Self::ReplayHarEnabled { .. } => t(lang, "已启用 HAR 回放", "HAR Replay Enabled"),
            Self::PrimaryFilterPausedForWatch => t(lang, "已暂停主过滤", "Primary Filter Paused"),
            Self::PresetSwitched(_) => t(lang, "已切换预设", "Preset Switched"),
            Self::CaInstalled => t(lang, "证书已安装", "CA Installed"),
            Self::CaInstalledNeedsTrust => t(lang, "需要信任证书", "Trust Required"),
            Self::CaRemoved => t(lang, "证书已移除", "CA Removed"),
            Self::RulesCleared | Self::ComposeHistoryCleared => t(lang, "已清空", "Cleared"),
            Self::RuleGroupDeleted(_) | Self::PresetDeleted(_) => t(lang, "已删除", "Deleted"),
            Self::ProfileRestored(_) => t(lang, "已恢复历史版本", "History Restored"),
            Self::ProfileReverted(_) => t(lang, "已还原预设", "Preset Restored"),
            Self::CopiedUrl
            | Self::CopiedHeaders { .. }
            | Self::CopiedCurl { .. }
            | Self::CopiedBody { .. }
            | Self::CopiedJsonValue
            | Self::CopiedMessage
            | Self::CopiedThinking
            | Self::CopiedToolArgs
            | Self::CopiedMarker
            | Self::CopiedGraphqlSummary
            | Self::CopiedEnv
            | Self::CopiedMcpConfig(_)
            | Self::CopiedFetch
            | Self::CopiedPython
            | Self::CopiedRustReqwest
            | Self::CopiedGoHttp
            | Self::CopiedHttpie
            | Self::CopiedPowerShell
            | Self::CopiedAxios
            | Self::CopiedKotlinOkHttp
            | Self::CopiedSwiftUrlSession
            | Self::CopiedAiContext
            | Self::CopiedInterface
            | Self::CopiedRustStruct
            | Self::CopiedMermaid
            | Self::CopiedMermaidMarkdown
            | Self::SequenceGenerated { .. }
            | Self::CopiedLinuxCaCmd(_)
            | Self::CopiedAndroidCertGuide
            | Self::CopiedConfigPath(_)
            | Self::CopiedOpenApi { .. }
            | Self::CopiedSystemInfo
            | Self::CopiedDiagnostics
            | Self::Shared { .. } => t(lang, "已复制到剪贴板", "Copied to Clipboard"),
            Self::RelayConnected(_) => t(lang, "中继已恢复", "Relay Reconnected"),
            Self::ConfigReset { .. } => t(lang, "配置已重置", "Config Reset"),
            Self::PrefUnsaved { .. }
            | Self::PortUnsaved { .. }
            | Self::ProxyOptionUnsaved(_)
            | Self::WebConfigUnsaved(_) => t(lang, "保存失败", "Save Failed"),
            Self::Replayed(_) | Self::Repeated { .. } => t(lang, "重放已发送", "Replay Sent"),
            Self::WsFrameSent => t(lang, "已发送", "Frame Sent"),
            Self::UpdateUpToDate(_) | Self::UpdateAvailable(_) => {
                t(lang, "检查更新", "Update Check")
            }
            Self::ClearedFlows { .. } => t(lang, "已清空会话", "Session Cleared"),
            Self::UiZoomChanged(_) => t(lang, "界面缩放", "UI Zoom"),
            Self::NeedUrl => t(lang, "缺少 URL", "Missing URL"),
            Self::WatchAlert { .. } => t(lang, "匹配提醒命中", "Watch Alert"),
            Self::ExportFailed(_)
            | Self::ImportFailed(_)
            | Self::SaveFailed(_)
            | Self::ReplayFailed(_)
            | Self::WsSendFailed(_)
            | Self::InstallFailed(_)
            | Self::RemoveFailed(_)
            | Self::ExternalCaSwitchFailed { .. }
            | Self::IosSimFailed(_)
            | Self::BrowserLaunchFailed(_)
            | Self::TerminalLaunchFailed(_)
            | Self::AppLaunchFailed(_)
            | Self::AdbFailed(_)
            | Self::UpdateCheckFailed(_)
            | Self::UpdateFailed { .. }
            | Self::TransparentProxyFailed(_)
            | Self::WebOpFailed(_)
            | Self::ScriptActionFailed(_) => t(lang, "操作失败", "Action Failed"),
            Self::ConfigBroken { .. } => t(lang, "配置错误", "Configuration Error"),
            _ if self.toast_kind() == Some(true) => t(lang, "操作提示", "Notice"),
            _ => t(lang, "操作成功", "Action Completed"),
        }
    }
}
