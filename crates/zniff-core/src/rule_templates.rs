//! Shared rule template catalog and per-kind examples for Desktop, Web, and Mobile.

use crate::i18n::{Lang, t};

/// A built-in rule snippet that can be appended directly or pre-filled into a rule builder form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleTemplate {
    pub id: &'static str,
    pub open_in_form: bool,
    pub label_zh: &'static str,
    pub label_en: &'static str,
    pub desc_zh: &'static str,
    pub desc_en: &'static str,
    pub rule_line: &'static str,
}

impl RuleTemplate {
    pub fn label(self, lang: Lang) -> &'static str {
        t(lang, self.label_zh, self.label_en)
    }

    pub fn description(self, lang: Lang) -> &'static str {
        t(lang, self.desc_zh, self.desc_en)
    }
}

const fn rt(
    id: &'static str,
    open_in_form: bool,
    label_zh: &'static str,
    label_en: &'static str,
    desc_zh: &'static str,
    desc_en: &'static str,
    rule_line: &'static str,
) -> RuleTemplate {
    RuleTemplate {
        id,
        open_in_form,
        label_zh,
        label_en,
        desc_zh,
        desc_en,
        rule_line,
    }
}

/// Everyday examples shown at the top of Desktop/Web `+ Add rule`.
/// Zero-config rules append immediately; parameterized examples pre-fill and open the form.
pub const QUICK_RULE_PRESETS: &[RuleTemplate] = &[
    rt(
        "dev-cors",
        false,
        "开发期 CORS",
        "Dev CORS",
        "一键为全部请求补全跨域响应头",
        "Inject permissive CORS headers for all hosts",
        "cors *",
    ),
    rt(
        "no-cache",
        false,
        "禁用缓存",
        "No cache",
        "一键清除条件请求头并强制 no-cache",
        "Strip conditional headers and force no-cache",
        "no-cache *",
    ),
    rt(
        "slow-endpoint",
        false,
        "慢接口 2s",
        "Slow 2s",
        "一键为全部请求注入 2000ms 延迟",
        "Add 2000ms latency to all requests",
        "delay * 2000ms",
    ),
    rt(
        "throttle-3g",
        false,
        "弱网限速（3G）",
        "Throttle (3G)",
        "一键按 3G 带宽上限模拟弱网环境",
        "Simulate a slow mobile connection using 3G limits",
        "throttle * 3g",
    ),
    rt(
        "force-500",
        true,
        "强制 500",
        "Force 500",
        "回填表单并指定域名，模拟服务端 500 异常",
        "Pre-fill form to return HTTP 500 for an endpoint",
        "map-local api.example.com/v1 status=500",
    ),
    rt(
        "rewrite-base-url",
        true,
        "替换 baseURL",
        "Rewrite baseURL",
        "回填表单将线上接口前缀转发到本地服务",
        "Pre-fill form to forward an API prefix to localhost",
        "map-remote api.example.com/v1 http://127.0.0.1:3000/v1",
    ),
    rt(
        "hmac-signature",
        true,
        "HMAC 签名头",
        "HMAC signature",
        "回填表单按请求正文动态计算 HMAC-SHA256 签名",
        "Pre-fill form with dynamic HMAC-SHA256 header signing",
        r#"header api.example.com/v1 req set X-Signature {{hmac_sha256("dev-secret", req.body)}}"#,
    ),
];

/// Protobuf/gRPC schema mount template appended directly under Advanced (no quick form).
pub const PROTO_RULE_TEMPLATE: RuleTemplate = rt(
    "proto",
    false,
    "Protobuf 解码",
    "Protobuf schema",
    "挂载 .proto 文件解析二进制消息体",
    "Mount a .proto schema for binary decoding",
    "proto api.example.com/grpc /path/to/schema.proto",
);

/// Pure-Rust portable quick templates for mobile/tablet rule workspaces.
pub const MOBILE_QUICK_RULE_TEMPLATES: &[RuleTemplate] = &[
    rt(
        "mobile-cors",
        false,
        "开发期 CORS",
        "Dev CORS",
        "为子域请求补全跨域响应头",
        "Inject permissive CORS headers for *.vicanso.dev",
        "cors *.vicanso.dev",
    ),
    rt(
        "mobile-no-cache",
        false,
        "禁用缓存",
        "No Cache",
        "清除条件请求头并强制 no-cache",
        "Strip conditional headers and force no-cache",
        "no-cache *.vicanso.dev",
    ),
    rt(
        "mobile-map-remote",
        false,
        "转发测试环境",
        "Map Remote",
        "将线上 API 前缀转发到测试环境域名",
        "Forward API path prefix to a staging endpoint",
        "map-remote api.vicanso.dev/v1 https://staging.vicanso.dev/v1",
    ),
    rt(
        "mobile-force-500",
        false,
        "模拟 500 错误",
        "Force 500",
        "直接返回 HTTP 500 状态以联调容错逻辑",
        "Return HTTP 500 directly for an endpoint",
        "map-local api.vicanso.dev/v1 status=500",
    ),
    rt(
        "mobile-replace",
        false,
        "替换响应文本",
        "Replace Body",
        "将响应正文中的指定文本替换为新内容",
        "Replace matching text inside response bodies",
        r#"replace api.vicanso.dev/v1 res "old" -> "new""#,
    ),
    rt(
        "mobile-json-patch",
        false,
        "改写 JSON 字段",
        "Patch JSON",
        "按 JSON Pointer 路径直接写入字段值",
        "Set a JSON field by pointer path in responses",
        "json api.vicanso.dev/v1 res set /data/debug true",
    ),
    rt(
        "mobile-header",
        false,
        "注入调试响应头",
        "Debug Header",
        "为响应自动写入 X-Mobile 调试标识头",
        "Inject X-Mobile header into responses",
        "header api.vicanso.dev res set X-Mobile 1",
    ),
    rt(
        "mobile-hmac-header",
        false,
        "HMAC 签名头",
        "HMAC Signature",
        "按请求正文动态计算 HMAC-SHA256 请求头",
        "Compute dynamic HMAC-SHA256 signature header",
        r#"header api.vicanso.dev/v1 req set X-Signature {{hmac_sha256("dev-secret", req.body)}}"#,
    ),
    rt(
        "mobile-query",
        false,
        "改写 URL 参数",
        "Rewrite Query",
        "为匹配请求的 URL 自动注入或覆盖查询参数",
        "Inject or overwrite a query parameter on matching URLs",
        "query api.vicanso.dev/v1 set debug=1",
    ),
    rt(
        "mobile-delay",
        false,
        "慢接口 500ms",
        "Delay 500ms",
        "为 API 域名注入 500ms 网络延迟",
        "Inject 500ms latency for api.vicanso.dev",
        "delay api.vicanso.dev 500ms",
    ),
    rt(
        "mobile-throttle-3g",
        false,
        "弱网限速（3G）",
        "Throttle (3G)",
        "按 3G 带宽上限模拟移动端弱网环境",
        "Simulate slow mobile bandwidth using 3G limits",
        "throttle *.vicanso.dev 3g",
    ),
    rt(
        "mobile-block",
        false,
        "拦截域名 403",
        "Block 403",
        "直接返回 403 状态阻断指定域名请求",
        "Block matching host requests with HTTP 403",
        "block ads.vicanso.dev 403",
    ),
    rt(
        "mobile-resolve",
        false,
        "自定义 DNS 指向",
        "Custom Resolve",
        "将域名直连指向指定的局域网 IP 与端口",
        "Route a host directly to a specific IP and port",
        "resolve api.vicanso.dev 192.168.1.10 8080",
    ),
];

/// Categorized grouping of [`MOBILE_QUICK_RULE_TEMPLATES`] for the All Examples sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleTemplateGroup {
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub template_ids: &'static [&'static str],
}

pub const MOBILE_RULE_TEMPLATE_GROUPS: &[RuleTemplateGroup] = &[
    RuleTemplateGroup {
        title_zh: "内容改写",
        title_en: "Content Rewrite",
        template_ids: &[
            "mobile-cors",
            "mobile-no-cache",
            "mobile-replace",
            "mobile-json-patch",
            "mobile-header",
            "mobile-hmac-header",
            "mobile-query",
        ],
    },
    RuleTemplateGroup {
        title_zh: "映射与阻断",
        title_en: "Map & Block",
        template_ids: &["mobile-map-remote", "mobile-force-500", "mobile-block"],
    },
    RuleTemplateGroup {
        title_zh: "弱网与解析",
        title_en: "Network & DNS",
        template_ids: &["mobile-delay", "mobile-throttle-3g", "mobile-resolve"],
    },
];

/// Looks up a portable mobile rule template by its stable identifier.
pub fn mobile_template_by_id(id: &str) -> Option<RuleTemplate> {
    MOBILE_QUICK_RULE_TEMPLATES
        .iter()
        .copied()
        .find(|tpl| tpl.id == id)
}

/// Returns a valid single-line example rule for the selected form kind (`0..=18`).
pub fn quick_rule_example(kind: u8) -> &'static str {
    const EXAMPLES: [&str; 19] = [
        r#"replace api.example.com/v1 res "old" -> "new""#,
        "map-remote api.example.com/v1 http://127.0.0.1:3000/v1",
        "map-local api.example.com/v1 status=500",
        "delay api.example.com/v1 2000ms",
        "break api.example.com/v1 header=X-Debug:1",
        "break-res api.example.com/v1 body=error",
        r#"header api.example.com/v1 req set X-Signature {{hmac_sha256("dev-secret", req.body)}}"#,
        "query api.example.com/v1 set debug=1",
        "cors api.example.com/v1",
        "throttle api.example.com/v1 3g",
        "cert api.example.com /path/to/cert.pem /path/to/key.pem",
        "json api.example.com/v1 res set /data/enabled true",
        "no-cache api.example.com/v1",
        "block ads.example.com 403",
        "resolve api.example.com 127.0.0.1 8080",
        "webhook api.vicanso.dev/v1 http://127.0.0.1:9000/webhook",
        "upstream api.example.com socks5h://127.0.0.1:1080",
        r#"ws-replace api.vicanso.dev/ws both "old" -> "new""#,
        r#"replay-har api.vicanso.dev "/path/to/session.har" fallback"#,
    ];
    EXAMPLES.get(kind as usize).copied().unwrap_or(EXAMPLES[0])
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::rules::{invalid_rule_lines, parse_rules};
    use crate::rules_portable::filter_portable_rules;

    #[test]
    fn all_rule_templates_parse_cleanly_with_zero_errors() {
        assert_eq!(QUICK_RULE_PRESETS.len(), 7);
        let mut ids = BTreeSet::new();
        for tpl in QUICK_RULE_PRESETS
            .iter()
            .chain(std::iter::once(&PROTO_RULE_TEMPLATE))
            .chain(MOBILE_QUICK_RULE_TEMPLATES.iter())
        {
            assert!(ids.insert(tpl.id), "duplicate template id `{}`", tpl.id);
            let parsed = parse_rules(tpl.rule_line);
            assert_eq!(
                parsed.len(),
                1,
                "template `{}` should parse into exactly one rule: {}",
                tpl.id,
                tpl.rule_line
            );
            let invalid = invalid_rule_lines(tpl.rule_line);
            assert!(
                invalid.is_empty(),
                "template `{}` reported syntax errors {:?}: {}",
                tpl.id,
                invalid,
                tpl.rule_line
            );
            assert!(!tpl.label_zh.is_empty() && !tpl.label_en.is_empty());
            assert!(!tpl.desc_zh.is_empty() && !tpl.desc_en.is_empty());
        }
    }

    #[test]
    fn mobile_templates_are_all_portable() {
        assert_eq!(MOBILE_QUICK_RULE_TEMPLATES.len(), 13);
        let mut grouped_ids = BTreeSet::new();
        for group in MOBILE_RULE_TEMPLATE_GROUPS {
            assert!(!group.title_zh.is_empty() && !group.title_en.is_empty());
            assert!(!group.template_ids.is_empty());
            for id in group.template_ids {
                assert!(grouped_ids.insert(*id), "duplicate grouped id `{id}`");
                let tpl = mobile_template_by_id(id)
                    .unwrap_or_else(|| panic!("missing template `{id}` referenced by group"));
                assert_eq!(tpl.id, *id);
            }
        }
        assert_eq!(grouped_ids.len(), MOBILE_QUICK_RULE_TEMPLATES.len());

        for tpl in MOBILE_QUICK_RULE_TEMPLATES {
            let (kept, skipped) = filter_portable_rules(tpl.rule_line, "mobile", None, false);
            assert!(
                skipped.is_empty(),
                "mobile template `{}` must be portable, got skipped: {:?}",
                tpl.id,
                skipped
            );
            assert_eq!(kept, tpl.rule_line);
        }
    }

    #[test]
    fn all_quick_rule_examples_parse_cleanly_for_all_kinds() {
        for kind in 0_u8..19 {
            let line = quick_rule_example(kind);
            assert_eq!(
                parse_rules(line).len(),
                1,
                "quick_rule_example({kind}) failed to parse: {line}"
            );
            assert!(
                invalid_rule_lines(line).is_empty(),
                "quick_rule_example({kind}) reported syntax error: {line}"
            );
        }
    }

    #[test]
    fn template_labels_and_descriptions_are_localized() {
        let tpl = QUICK_RULE_PRESETS[0];
        assert_eq!(tpl.label(Lang::Zh), tpl.label_zh);
        assert_eq!(tpl.label(Lang::En), tpl.label_en);
        assert_eq!(tpl.description(Lang::Zh), tpl.desc_zh);
        assert_eq!(tpl.description(Lang::En), tpl.desc_en);
    }
}
