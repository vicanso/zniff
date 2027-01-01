use super::*;

#[test]
fn transpiles_responsive_tsx_arrow_with_less_than_comparison() {
    let src = r#"
import type { LayoutContext } from "zniff/layout";
import { Layout, Row, Col, Pane } from "zniff/layout";

interface LocalPrefs { wide: boolean; }
type Dock = "top" | "bottom";

export default ({ width, target }: LayoutContext): LayoutSpec => (
  <Layout name="Focus" footer={"top" as Dock}>
    {width < 900 || target === "web" ? (
      <Col>
        <Pane name="flow_list" size="45%" />
        <Pane name="detail" size="1fr" />
      </Col>
    ) : (
      <Row>
        <Pane name="sidebar" size={220} />
        <Pane name="flow_list" size="1fr" />
        <Pane name="detail" size="48%" />
      </Row>
    )}
  </Layout>
);
"#;
    let js = transpile_layout_tsx(src).expect("transpile responsive TSX");
    assert!(js.contains("globalThis.__zniff_layout_export ="));
    assert!(js.contains("__zniff_h(Layout"));
    assert!(js.contains("__zniff_h(Col"));
    assert!(js.contains("__zniff_h(Row"));
    assert!(js.contains("__zniff_h(Pane, { name: \"sidebar\", size: (220) })"));
    assert!(js.contains("width < 900"));
    assert!(!js.contains("import "));
    assert!(!js.contains("interface LocalPrefs"));
    assert!(!js.contains("type Dock"));
    assert!(!js.contains(": LayoutContext"));
    assert!(!js.contains(": LayoutSpec"));
    assert!(!js.contains("as Dock"));
}

#[test]
fn transpiles_named_function_and_conditional_and_template() {
    let src = r#"
export default function MyLayout(ctx: LayoutContext): LayoutSpec {
  const wide: boolean = ctx.width >= 1000;
  const tag = `w-${ctx.width}`;
  return (
    <Layout name={tag} footer="bottom">
      <Row>
        {wide && <Pane name="sidebar" size={240} />}
        <Pane name="flow_list" size="1fr" />
        <Pane name="detail" size="50%" />
      </Row>
    </Layout>
  );
}
"#;
    let js = transpile_layout_tsx(src).expect("transpile named fn");
    assert!(js.contains("globalThis.__zniff_layout_export = function MyLayout(ctx)"));
    assert!(js.contains("const wide = ctx.width >= 1000;"));
    assert!(js.contains("`w-${ctx.width}`"));
    assert!(js.contains("(wide && __zniff_h(Pane"));
}

#[test]
fn transpiles_pure_ts_helper_and_rejects_external_imports() {
    let pure_ts = r#"
import { row, pane } from "zniff/layout";
export default ({ width }: LayoutContext) => ({
  name: "Helper",
  footer: "hidden",
  root: row(pane("flow_list", width > 1000 ? "60%" : "1fr"), pane("detail", "1fr")),
});
"#;
    let js = transpile_layout_tsx(pure_ts).expect("transpile pure TS");
    assert!(js.contains("row(pane(\"flow_list\""));

    let bad_import = r#"
import fs from "fs";
export default () => ({ root: { type: "row", children: [{ type: "pane", name: "flow_list" }] } });
"#;
    let err = transpile_layout_tsx(bad_import).expect_err("reject external import");
    assert!(err.contains("unsupported import"));
}

#[test]
fn strips_generic_type_args_on_as_and_satisfies_while_keeping_comparisons() {
    let src = r#"
const obj = val as Record<string, unknown>;
const nested = val as Map<string, Array<number>>;
const deep = val as Array<Map<string, number>>;
const unionVal = ctx.json() as Record<string, unknown> | null;
const fallback = ctx.json() as Record<string, unknown> || {};
const parenFallback = (ctx.json() as Record<string, unknown>) || {};
const cfg = { ok: true } satisfies Record<string, unknown>;
const nestedCfg = raw satisfies Map<string, Array<number>>;
const noSemi = val as Record<string, unknown>
const afterNoSemi = 1;
const propAccess = obj.as + obj.satisfies;
const literalObj = { as: 1, satisfies: 2 };
if (x as number < 10 && a as number > 0) {}
if (x as number <= 10 || a as number >= 0) {}
if (x as MyNum < 10 && y > 0) {}
if (x as Box<number> < 10 && y as Box<number> > 0) {}
if (x as number !== 0 && x as unknown instanceof Error) {}
const arr = [a as MyType < b, c > d];
const minusCmp = x as number - 1;
const negLit = x as -1 | 0;
const tplAs = x as `id-${string}`;
const tripleAs = x as Foo<Bar<Baz>>;
"#;
    let js = compile_tsx_program(src, TsxScriptKind::Hook).expect("transpile assertions");
    assert!(js.contains("const obj = val ;"));
    assert!(js.contains("const nested = val ;"));
    assert!(js.contains("const deep = val ;"));
    assert!(js.contains("const unionVal = ctx.json() ;"));
    assert!(js.contains("const fallback = ctx.json() || {};"));
    assert!(js.contains("const parenFallback = (ctx.json() ) || {};"));
    assert!(js.contains("const cfg = { ok: true } ;"));
    assert!(js.contains("const nestedCfg = raw ;"));
    assert!(js.contains("const noSemi = val \nconst afterNoSemi = 1;"));
    assert!(js.contains("const propAccess = obj.as + obj.satisfies;"));
    assert!(js.contains("const literalObj = { as: 1, satisfies: 2 };"));
    assert!(js.contains("if (x < 10 && a > 0) {}"));
    assert!(js.contains("if (x <= 10 || a >= 0) {}"));
    assert!(js.contains("if (x < 10 && y > 0) {}"));
    assert!(js.contains("if (x < 10 && y > 0) {}"));
    assert!(js.contains("if (x !== 0 && x instanceof Error) {}"));
    assert!(js.contains("const arr = [a < b, c > d];"));
    assert!(js.contains("const minusCmp = x - 1;"));
    assert!(js.contains("const negLit = x ;"));
    assert!(js.contains("const tplAs = x ;"));
    assert!(js.contains("const tripleAs = x ;"));
    assert!(!js.contains("Record<"));
    assert!(!js.contains("Map<"));
    assert!(!js.contains("Box<"));
    assert!(!js.contains("Foo<"));
    assert!(!js.contains("satisfies "));
}

#[test]
fn strips_call_site_generics_without_breaking_jsx_or_comparisons() {
    let src = r#"
import type { PreviewHookContext } from "zniff/hook";
import { Section, Badge, KeyValue } from "zniff/hook";

export function onPreview(ctx: PreviewHookContext) {
  const parsed = ctx.json<Record<string, unknown>>() || {};
  const anyVal = ctx.json<any>() || {};
  const map = new Map<string, number>();
  const nestedMap = new Map<string, Array<number>>();
  const picked = pick<User, "id">(u);
  const multi = foo<A, B>(x);
  const inlineObj = ctx.json<{ id: number; tags?: string[] }>();
  const fnArg = make<(x: number) => boolean>((n: number) => n > 0);
  const optCall = fn?.<string>("hi");
  const delCall = client.delete<Record<string, unknown>>("/items/1");
  const idxCall = fns[0]<number>(1);
  const chainCall = getFn()<string>() as Record<string, unknown>;
  const multiline = ctx.json<
    Record<string, unknown>
  >();
  const cmp1 = a < b && c > d;
  const cmp2 = x < y();
  const cmp3 = count < items.length;
  const cmp4 = a < b && c > (d + 1);
  const cmp5 = a < b || c > (d);
  const cmp6 = a < b ? c > (d) : false;
  const cmp7 = foo<number>(1) < bar<number>(2);
  const cmp8 = a < (b > c);
  const cmp9 = a < b<number>(1);
  const cmp10 = a < b
  const cmp11 = d > (1);
  const shift = a << 2;
  const adv1 = fn<`id-${string}`>("x");
  const adv2 = fn<readonly [string, number]>(p);
  const adv3 = fn<keyof User>("id");
  const adv4 = fn<typeof obj>(obj);
  const adv5 = fn<string | null>(null);
  const adv6 = fn<A & B>(ab);
  const adv7 = fn<-1 | 0 | 1>(0);
  const adv8 = fn<T extends string ? number : boolean>(v);
  const adv9 = fn<Record<string, /* comment */ unknown>>();
  return {
    parsed, anyVal, map, nestedMap, picked, multi, inlineObj, fnArg,
    optCall, delCall, idxCall, chainCall, multiline,
    cmp1, cmp2, cmp3, cmp4, cmp5, cmp6, cmp7, cmp8, cmp9, cmp10, cmp11, shift,
    adv1, adv2, adv3, adv4, adv5, adv6, adv7, adv8, adv9,
    cards: (
      <Section title="Summary">
        <Badge />
        <KeyValue label="Host" value={ctx.json<Record<string, unknown>>()?.host as string} />
      </Section>
    ),
  };
}
"#;
    let js = compile_tsx_program(src, TsxScriptKind::Hook).expect("transpile call generics");
    assert!(js.contains("const parsed = ctx.json() || {};"));
    assert!(js.contains("const anyVal = ctx.json() || {};"));
    assert!(js.contains("const map = new Map();"));
    assert!(js.contains("const nestedMap = new Map();"));
    assert!(js.contains("const picked = pick(u);"));
    assert!(js.contains("const multi = foo(x);"));
    assert!(js.contains("const inlineObj = ctx.json();"));
    assert!(js.contains("const fnArg = make((n) => n > 0);"));
    assert!(js.contains("const optCall = fn?.(\"hi\");"));
    assert!(js.contains("const delCall = client.delete(\"/items/1\");"));
    assert!(js.contains("const idxCall = fns[0](1);"));
    assert!(js.contains("const chainCall = getFn()() ;"));
    assert!(js.contains("const multiline = ctx.json();"));
    assert_call_site_generic_comparisons_and_jsx(&js);
}

fn assert_call_site_generic_comparisons_and_jsx(js: &str) {
    assert!(js.contains("const cmp1 = a < b && c > d;"));
    assert!(js.contains("const cmp2 = x < y();"));
    assert!(js.contains("const cmp3 = count < items.length;"));
    assert!(js.contains("const cmp4 = a < b && c > (d + 1);"));
    assert!(js.contains("const cmp5 = a < b || c > (d);"));
    assert!(js.contains("const cmp6 = a < b ? c > (d) : false;"));
    assert!(js.contains("const cmp7 = foo(1) < bar(2);"));
    assert!(js.contains("const cmp8 = a < (b > c);"));
    assert!(js.contains("const cmp9 = a < b(1);"));
    assert!(js.contains("const cmp10 = a < b\n  const cmp11 = d > (1);"));
    assert!(js.contains("const shift = a << 2;"));
    assert!(js.contains("const adv1 = fn(\"x\");"));
    assert!(js.contains("const adv2 = fn(p);"));
    assert!(js.contains("const adv3 = fn(\"id\");"));
    assert!(js.contains("const adv4 = fn(obj);"));
    assert!(js.contains("const adv5 = fn(null);"));
    assert!(js.contains("const adv6 = fn(ab);"));
    assert!(js.contains("const adv7 = fn(0);"));
    assert!(js.contains("const adv8 = fn(v);"));
    assert!(js.contains("const adv9 = fn();"));
    assert!(js.contains("__zniff_h(Section, { title: \"Summary\" }"));
    assert!(js.contains("__zniff_h(Badge, null)"));
    assert!(js.contains("value: (ctx.json()?.host )"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn evaluates_generic_calls_and_assertions_end_to_end_in_quickjs() {
    let hook_src = r#"
import type { RequestHookContext } from "zniff/hook";
import { Section, Badge } from "zniff/hook";

function pick<T, K extends keyof T>(obj: T, key: K): T[K] {
  return obj[key];
}

export function onRequest(ctx: RequestHookContext) {
  const parsed = ctx.json<Record<string, unknown>>() || {};
  const anyVal = ctx.json<any>() || {};
  const obj = parsed as Record<string, unknown>;
  const nested = new Map<string, Array<number>>();
  nested.set("nums", [1, 2, 3]);
  const asNested = nested as Map<string, Array<number>>;
  const cfg = { ok: true, count: obj.count } satisfies Record<string, unknown>;
  const id = pick<{ id: string; count: number }, "id">(
    anyVal as { id: string; count: number },
    "id",
  );
  const y = () => 10;
  const cmpOk = (obj.count as number < 10) && (obj.count as number > 0) && (3 < 5 && 9 > 2) && (4 < y());
  const card = (
    <Section title={id}>
      <Badge />
    </Section>
  );
  return {
    id,
    ok: cfg.ok,
    cmpOk,
    numsLen: asNested.get("nums")?.length ?? 0,
    cardTag: card.tag,
    cardTitle: card.props.title,
  };
}
"#;
    let js = compile_tsx_program(hook_src, TsxScriptKind::Hook).expect("transpile hook");
    let rt = rquickjs::Runtime::new().expect("quickjs runtime");
    let ctx = rquickjs::Context::full(&rt).expect("quickjs context");
    let out: String = ctx.with(|cx| {
        let runner = format!(
            r#"(() => {{
              const Section = "Section";
              const Badge = "Badge";
              const __zniff_h = (tag, props, ...children) => ({{ tag, props, children }});
              {js}
              const res = onRequest({{ json: () => ({{ id: "u-42", count: 7 }}) }});
              return JSON.stringify(res);
            }})()"#
        );
        cx.eval::<String, _>(runner)
            .expect("evaluate transpiled hook JS")
    });
    let val: serde_json::Value = serde_json::from_str(&out).expect("parse result JSON");
    assert_eq!(val["id"], "u-42");
    assert_eq!(val["ok"], true);
    assert_eq!(val["cmpOk"], true);
    assert_eq!(val["numsLen"], 3);
    assert_eq!(val["cardTag"], "Section");
    assert_eq!(val["cardTitle"], "u-42");

    let layout_src = r#"
import type { LayoutContext, LayoutSpec } from "zniff/layout";
import { Layout, Row, Col, Pane } from "zniff/layout";

function identity<T>(v: T): T { return v; }

export default (ctx: LayoutContext): LayoutSpec => {
  const widths = new Map<string, number>();
  widths.set("side", 220);
  const w = identity<number>(ctx.width) as number;
  const spec = (
    <Layout name="GenericTest" footer={"bottom" as "bottom" | "top"}>
      {w < 900 ? (
        <Col>
          <Pane name="flow_list" size="50%" />
          <Pane name="detail" size="1fr" />
        </Col>
      ) : (
        <Row>
          <Pane name="sidebar" size={widths.get("side") as number} />
          <Pane name="flow_list" size="1fr" />
          <Pane name="detail" size="48%" />
        </Row>
      )}
    </Layout>
  ) satisfies LayoutSpec;
  return spec;
};
"#;
    let spec = crate::layout_runtime::eval_layout_tsx(
        layout_src,
        crate::layout_spec::LayoutContext {
            width: 1200.0,
            height: 800.0,
            target: crate::layout_spec::LayoutTarget::Desktop,
        },
    )
    .expect("eval layout with generics");
    assert_eq!(spec.name, "GenericTest");
}

#[test]
fn transpiles_function_inline_object_and_union_return_types() {
    let src = r#"
import type { PreviewHookContext } from "zniff/hook";

function truncateUtf8(text: string, maxBytes: number): { text: string; truncated: boolean } {
  if (text.length <= maxBytes) return { text, truncated: false };
  return { text: text.slice(0, maxBytes), truncated: true };
}

function findCfg(ok: boolean): { flowId: number; cfg: { key: string } } | null {
  return ok ? { flowId: 7, cfg: { key: "k" } } : null;
}

function listPairs(): { a: number }[] {
  return [{ a: 1 }, { a: 2 }];
}

function merge(): { a: number } & { b: string } {
  return { a: 1, b: "ok" };
}

function maker(): () => { ok: boolean } {
  return () => ({ ok: true });
}

function isCfg(v: unknown): v is { key: string } {
  return Boolean(v && typeof v === "object" && "key" in (v as Record<string, unknown>));
}

export function onPreview(_ctx: PreviewHookContext) {
  const t = truncateUtf8("abcdef", 3);
  const c = findCfg(true);
  const p = listPairs();
  const m = merge();
  const f = maker()();
  return { t, c, pLen: p.length, m, fOk: f.ok, isCfgOk: isCfg(c && c.cfg) };
}
"#;
    let js = compile_tsx_program(src, TsxScriptKind::Hook).expect("transpile fn return types");
    assert!(js.contains("function truncateUtf8(text, maxBytes)"));
    assert!(js.contains("function findCfg(ok)"));
    assert!(js.contains("function listPairs()"));
    assert!(js.contains("function merge()"));
    assert!(js.contains("function maker()"));
    assert!(js.contains("function isCfg(v)"));

    #[cfg(not(target_arch = "wasm32"))]
    {
        let rt = rquickjs::Runtime::new().expect("quickjs runtime");
        let ctx = rquickjs::Context::full(&rt).expect("quickjs context");
        let out: String = ctx.with(|cx| {
            let runner = format!("(() => {{ {js}; return JSON.stringify(onPreview({{}})); }})()");
            cx.eval::<String, _>(runner)
                .expect("evaluate fn return type JS")
        });
        let val: serde_json::Value = serde_json::from_str(&out).expect("parse result JSON");
        assert_eq!(val["t"]["text"], "abc");
        assert_eq!(val["t"]["truncated"], true);
        assert_eq!(val["c"]["flowId"], 7);
        assert_eq!(val["c"]["cfg"]["key"], "k");
        assert_eq!(val["pLen"], 2);
        assert_eq!(val["m"]["a"], 1);
        assert_eq!(val["m"]["b"], "ok");
        assert_eq!(val["fOk"], true);
        assert_eq!(val["isCfgOk"], true);
    }
}
