use super::*;
use crate::rules::{
    Action, AttributedRule, QuickRule, QuickRuleExtra, ReqMatchCtx, Rule,
    append_quick_rule_with_cond, append_replay_har_line, effect_with_req, hit_details_with_req,
    invalid_rule_lines, parse_rules,
};
use crate::rules_portable::filter_portable_rules;

#[test]
fn parses_and_evaluates_replay_har_rule_with_conditions_and_fallback() {
    let text = r#"
replay-har api.vicanso.dev/v1 "/tmp/my cap/session.har" fallback op=GetOrder header=X-Env:dev body=cart
replay-har *.vicanso.dev ./strict.har
replay-har bad.vicanso.dev
"#;
    let invalid = invalid_rule_lines(text);
    assert_eq!(invalid, vec![4]);

    let rules = parse_rules(text);
    assert_eq!(rules.len(), 2);
    assert_eq!(
        rules[0],
        Rule::ReplayHar {
            host: "api.vicanso.dev".into(),
            path_prefix: "/v1".into(),
            file: PathBuf::from("/tmp/my cap/session.har"),
            cond: ReqCond {
                op: Some("GetOrder".into()),
                header: Some(("X-Env".into(), "dev".into())),
                body: Some("cart".into()),
            },
            fallback: true,
        }
    );
    assert_eq!(
        rules[1],
        Rule::ReplayHar {
            host: "*.vicanso.dev".into(),
            path_prefix: "/".into(),
            file: PathBuf::from("./strict.har"),
            cond: ReqCond::default(),
            fallback: false,
        }
    );

    let headers = vec![("X-Env".into(), "dev".into())];
    let ops = vec!["GetOrder".into()];
    let ctx = ReqMatchCtx {
        host: "api.vicanso.dev",
        path: "/v1/rpc",
        headers: &headers,
        body: Some(br#"{"cart":1}"#),
        ops: &ops,
    };
    let eff = effect_with_req(&rules, &ctx);
    assert_eq!(
        eff.action,
        Some(Action::ReplayHar {
            path_prefix: "/v1".into(),
            file: PathBuf::from("/tmp/my cap/session.har"),
            fallback: true,
        })
    );

    let attr = vec![AttributedRule {
        group_name: Some("vicanso".into()),
        line_no: 2,
        rule: rules[0].clone(),
    }];
    let (summary, hits) = hit_details_with_req(&attr, &ctx, true);
    assert_eq!(summary, "replay-har");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].verb, "replay-har");
    assert_eq!(hits[0].group_name.as_deref(), Some("vicanso"));
    assert_eq!(hits[0].line_no, 2);
}

#[test]
fn replay_har_quick_builders_and_portable_filter_work() {
    let quick = append_quick_rule_with_cond(
        "",
        QuickRule::ReplayHar,
        "api.vicanso.dev/v2",
        true,
        "/tmp/vicanso session.har",
        "",
        QuickRuleExtra {
            op: "CreateOrder",
            req_body: "",
            req_header: "",
        },
    )
    .expect("quick replay-har rule");
    assert_eq!(
        quick.trim(),
        r#"replay-har api.vicanso.dev/v2 "/tmp/vicanso session.har" fallback op=CreateOrder"#
    );

    let once = append_replay_har_line("", "api.vicanso.dev", "/tmp/a.har", true).unwrap();
    assert_eq!(
        once.trim(),
        "replay-har api.vicanso.dev /tmp/a.har fallback"
    );
    let twice = append_replay_har_line(&once, "api.vicanso.dev", "/tmp/a.har", true).unwrap();
    assert_eq!(twice, once, "must not duplicate identical replay-har rule");

    let (kept, warnings) = filter_portable_rules(&once, "mobile", Some("g"), false);
    assert!(kept.is_empty());
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].verb, "replay-har");
    assert_eq!(warnings[0].reason, "host_filesystem_path");
}
