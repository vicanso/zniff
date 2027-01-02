//! Window language. `None` in the preference follows the system locale.
//! Captured error strings stay as the proxy wrote them; [`localize_error`]
//! translates the ones the window shows.

#[path = "i18n_errors.rs"]
mod i18n_errors;
#[path = "i18n_status.rs"]
mod i18n_status;
#[path = "i18n_toast.rs"]
mod i18n_toast;

#[cfg(test)]
#[path = "i18n_tests.rs"]
mod tests;

pub use i18n_errors::localize_error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

pub fn lang_from_tag(tag: &str) -> Lang {
    let primary = tag.trim().split(['-', '_']).next().unwrap_or("").trim();
    if primary.eq_ignore_ascii_case("zh") {
        Lang::Zh
    } else {
        Lang::En
    }
}

pub fn parse_pref(text: &str) -> Option<Lang> {
    match text.trim() {
        "zh" => Some(Lang::Zh),
        "en" => Some(Lang::En),
        _ => None,
    }
}

pub fn t(lang: Lang, zh: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefName {
    Filter,
    Bypass,
    Rules,
    Upstream,
    ProxyAuth,
    AllowHosts,
    SslKeylog,
    Profiles,
    Port,
    Lan,
    List,
    Pretty,
    Tunnel,
    Capture,
    Relay,
    Redact,
    Language,
    Window,
    Font,
    Theme,
    UiZoom,
    ReduceTransparency,
    TransparentProxy,
    ReverseProxy,
    Timeouts,
    MaxBodySize,
    Onboarding,
    Shortcuts,
    UpdateMirror,
    License,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Request,
    Response,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StatusMsg {
    Idle,
    CaUnavailable(String),
    Starting,
    BindFailed {
        port: u16,
        err: String,
    },
    Listening {
        port: u16,
        via_system_proxy: bool,
    },
    PortUnsaved {
        base: Box<StatusMsg>,
        err: String,
    },
    Stopped,
    StoppedRestored,
    StopRestoreFailed(String),
    ProxyOptionUnsaved(String),
    ProxyManual(String),
    ProxyApplyFailed {
        port: u16,
        err: String,
    },
    ProxyRestoreFailed(String),
    PrefUnsaved {
        name: PrefName,
        err: String,
    },
    ConfigBroken {
        err: String,
    },
    ConfigReset {
        backup: String,
    },
    CopiedConfigPath(String),
    InstallFailed(String),
    RemoveFailed(String),
    ExternalCaEnabled {
        tool: String,
    },
    ExternalCaRestored,
    ExternalCaSwitchFailed {
        tool: String,
        err: String,
    },
    ExternalCaFallback {
        tool: String,
    },
    CopiedUrl,
    CopiedHeaders {
        zh: &'static str,
        en: &'static str,
    },
    CopiedCurl {
        binary: bool,
    },
    EmptyCopy(Side),
    CopiedBody {
        side: Side,
        hex: bool,
    },
    CopiedJsonValue,
    CopiedMessage,
    CopiedThinking,
    CopiedToolArgs,
    CopiedMarker,
    CopiedGraphqlSummary,
    EmptyResponse,
    SaveCancelled,
    SaveFailed(String),
    Saved(String),
    FlowGone,
    BreakDone,
    NeedSelection,
    NeedUrl,
    Replayed(u64),
    Repeated {
        id: u64,
        count: u32,
    },
    ReplayFailed(String),
    WsFrameSent,
    WsSendFailed(String),
    ExportCancelled,
    ExportFailed(String),
    Exported(String),
    MockExported {
        files: usize,
        hosts: usize,
    },
    CopiedOpenApi {
        paths: usize,
        operations: usize,
    },
    Shared {
        url: String,
        minutes: u64,
        local_only: bool,
        relay: bool,
    },
    ShareNeedsCapture,
    ShareStopped,
    RelayBadUrl,
    RelayNeedToken,
    RelayAcceptNeedToken,
    RelayViewOnly,
    RelayPushFailed(String),
    RelayConnected(String),
    ImportFailed(String),
    Imported {
        count: usize,
        path: String,
    },
    SessionRestored {
        count: usize,
        name: String,
    },
    CopiedEnv,
    CopiedMcpConfig(u16),
    CopiedFetch,
    CopiedPython,
    CopiedRustReqwest,
    CopiedGoHttp,
    CopiedHttpie,
    CopiedPowerShell,
    CopiedAxios,
    CopiedKotlinOkHttp,
    CopiedSwiftUrlSession,
    CopiedAiContext,
    CopiedInterface,
    CopiedRustStruct,
    InterfaceUnavailable,
    PinLimit,
    BaselineSet,
    BaselineCleared,
    ProfilesExported {
        count: usize,
    },
    ProfilesImported {
        count: usize,
    },
    RulesMigrated {
        source: String,
        converted: usize,
        unmapped: usize,
    },
    ProfileSaved(String),
    ProfileRestored(String),
    ProfileReverted(String),
    MappedLocal(String),
    ReplayHarEnabled {
        pattern: String,
        path: String,
    },
    BreakRuleAdded(String),
    PrimaryFilterPausedForWatch,
    ProtoEditInEditor,
    NetworkPresetApplied {
        name: String,
        re_enabled: bool,
    },
    NetworkPresetCleared {
        kept_custom: bool,
    },
    RuleGroupLimitReached(usize),
    RuleGroupExists(String),
    RuleGroupMissing(String),
    PresetSwitched(String),
    TemplateRuleAdded(String),
    TemplateRuleAlreadyPresent(String),
    CaInstalled,
    CaInstalledNeedsTrust,
    CaRemoved,
    HostAddedToBypass(String),
    #[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
    WebConfigUnsaved(String),
    #[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
    WebOpFailed(String),
    RulesCleared,
    RuleGroupDeleted(String),
    PresetDeleted(String),
    ComposeHistoryCleared,
    SequenceGenerated {
        count: usize,
    },
    CopiedMermaid,
    CopiedMermaidMarkdown,
    UpdateChecking,
    UpdateUpToDate(String),
    UpdateAvailable(String),
    UpdateCheckFailed(String),
    UpdateDownloading {
        version: String,
        progress: String,
    },
    UpdateInstalling(String),
    UpdateRestarting(String),
    UpdateOpenedInstaller(String),
    UpdateFailed {
        version: String,
        err: String,
    },
    IosSimInstalled {
        count: usize,
        port: u16,
    },
    IosSimNoneBooted,
    IosSimFailed(String),
    BrowserLaunched {
        name: String,
        port: u16,
    },
    BrowserLaunchFailed(String),
    TerminalLaunched {
        name: String,
        port: u16,
    },
    TerminalLaunchFailed(String),
    AppLaunched {
        name: String,
        port: u16,
    },
    AppLaunchFailed(String),
    AdbConfigured {
        count: usize,
        port: u16,
        cert_pushed: bool,
    },
    AdbCleared(usize),
    AdbNoneConnected,
    AdbFailed(String),
    CopiedLinuxCaCmd(String),
    CopiedAndroidCertGuide,
    CopiedSystemInfo,
    #[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
    CopiedDiagnostics,
    ClearedFlows {
        count: usize,
    },
    ClearUndone {
        count: usize,
    },
    WatchAlert {
        rule: String,
        target: String,
        count: usize,
    },
    UiZoomChanged(u16),
    ReadOnlyTab,
    TabLimitReached(usize),
    TransparentProxyStarted,
    TransparentProxyNeedsApproval,
    TransparentProxyStopped,
    TransparentProxyFailed(String),
    TransparentProxyNeedsApplications,
    TransparentProxyNeedsTargets,
    ScriptsInitialized {
        path: String,
    },
    ScriptActionCompleted {
        id: String,
        summary: String,
    },
    ScriptActionFailed(String),
    ProFeatureRequiresLicense(crate::license::ProFeature),
    LicenseActivated,
    LicenseDeactivated,
    LicenseInvalid(String),
}

pub fn ws_kind(lang: Lang, kind: &str) -> String {
    let en = match kind {
        "文本" => "text",
        "二进制" => "binary",
        "关闭" => "close",
        "续帧" => "continuation",
        "帧" => "frame",
        other => other,
    };
    match lang {
        Lang::Zh => kind.to_string(),
        Lang::En => en.to_string(),
    }
}

pub fn direction_name(lang: Lang, request: bool) -> &'static str {
    match (lang, request) {
        (Lang::Zh, true) => "客户端",
        (Lang::Zh, false) => "源站",
        (Lang::En, true) => "client",
        (Lang::En, false) => "origin",
    }
}
