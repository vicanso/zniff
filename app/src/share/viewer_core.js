const RAW_LIVE = "__ZNIFF_LIVE__";
const LIVE = RAW_LIVE
  ? ((typeof location !== "undefined" && location.pathname && /\/s\/[0-9a-fA-F-]{36}\/?$/.test(location.pathname))
      ? `${location.pathname.replace(/\/+$/, "")}/flows.json`
      : RAW_LIVE)
  : "";
const DEFAULT_ZH = __ZNIFF_ZH_BOOL__;
const INITIAL = __ZNIFF_INITIAL_JSON__;
const FIXED_DEF = [
  { key: "id", zh: "序号", en: "ID", width: 44, defOn: true, num: false },
  { key: "method", zh: "方法", en: "Method", width: 78, defOn: true, num: false },
  { key: "path", zh: "路径", en: "Path", width: 220, defOn: true, num: false, flex: true },
];
const SCROLL_DEF = [
  { key: "status", zh: "状态", en: "Status", width: 52, defOn: true, num: false },
  { key: "gap", zh: "间隔", en: "Gap", width: 66, defOn: true, num: true },
  { key: "elapsed", zh: "耗时", en: "Time", width: 68, defOn: true, num: true },
  { key: "size", zh: "大小", en: "Size", width: 66, defOn: true, num: true },
  { key: "protocol", zh: "协议", en: "Proto", width: 80, defOn: false, num: false },
  { key: "host", zh: "主机", en: "Host", width: 156, defOn: false, num: false },
  { key: "client_ip", zh: "来源 IP", en: "Client IP", width: 156, defOn: false, num: false },
];
const ALL_COL_MAP = Object.fromEntries(FIXED_DEF.concat(SCROLL_DEF).map(c => [c.key, c]));

function safeGetLS(k) { try { return localStorage.getItem(k); } catch (_) { return null; } }
function safeSetLS(k, v) { try { localStorage.setItem(k, v); } catch (_) {} }

function defaultColPrefs() {
  const vis = {};
  FIXED_DEF.concat(SCROLL_DEF).forEach(c => { vis[c.key] = c.defOn; });
  return {
    fixedOrder: FIXED_DEF.map(c => c.key),
    scrollOrder: SCROLL_DEF.map(c => c.key),
    vis,
    showFullUrl: false,
    ellipsize: "middle",
  };
}

function loadColPrefs() {
  const base = defaultColPrefs();
  const raw = safeGetLS("zniff_share_cols_v2");
  if (!raw) return base;
  try {
    const p = JSON.parse(raw);
    if (Array.isArray(p.fixedOrder)) {
      const valid = p.fixedOrder.filter(k => FIXED_DEF.some(c => c.key === k));
      FIXED_DEF.forEach(c => { if (!valid.includes(c.key)) valid.push(c.key); });
      base.fixedOrder = valid;
    }
    if (Array.isArray(p.scrollOrder)) {
      const valid = p.scrollOrder.filter(k => SCROLL_DEF.some(c => c.key === k));
      SCROLL_DEF.forEach(c => { if (!valid.includes(c.key)) valid.push(c.key); });
      base.scrollOrder = valid;
    }
    if (p.vis && typeof p.vis === "object") {
      Object.keys(base.vis).forEach(k => { if (typeof p.vis[k] === "boolean") base.vis[k] = p.vis[k]; });
    }
    if (typeof p.showFullUrl === "boolean") base.showFullUrl = p.showFullUrl;
    if (["head", "middle", "tail"].includes(p.ellipsize)) base.ellipsize = p.ellipsize;
  } catch (_) {}
  return base;
}

function parseInitialHashFlowId() {
  const m = String(location.hash || "").match(/^#flow=(\d+)$/);
  if (!m) return null;
  const id = Number(m[1]);
  const flows = (INITIAL && Array.isArray(INITIAL.flows)) ? INITIAL.flows : [];
  return flows.some(f => f.id === id) ? id : null;
}

const savedLang = safeGetLS("zniff_share_lang");
const savedTheme = safeGetLS("zniff_share_theme");

let state = {
  data: INITIAL || { flows: [] },
  ended: false,
  zh: savedLang === "zh" ? true : (savedLang === "en" ? false : DEFAULT_ZH),
  themePref: ["system", "dark", "light"].includes(savedTheme) ? savedTheme : "system",
  cols: loadColPrefs(),
  filter: "",
  listFilter: "",
  facetOpen: false,
  sortCol: null,
  sortDir: 0,
  selectedId: parseInitialHashFlowId(),
  baselineId: null,
  localPins: new Map(),
  pretty: true,
  folded: {},
  reqBodySearch: "",
  resBodySearch: "",
  reqPreview: false,
  resPreview: false,
  reqExpanded: false,
  resExpanded: false,
  diffChangesOnly: false,
  msgDir: "all",
  msgKind: "all",
  msgSearch: "",
  hexCols: 16,
  seqOpen: false,
  seqTab: "waterfall",
  seqMermaidKind: "sequence",
  seqIncludeRes: true,
  seqIncludeQuery: false,
  seqChecked: new Set(),
};

function tr(zh, en) { return state.zh ? zh : en; }

function applyTheme() {
  let eff = state.themePref;
  if (eff === "system") {
    eff = (window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches) ? "light" : "dark";
  }
  document.documentElement.setAttribute("data-theme", eff);
  document.documentElement.setAttribute("lang", state.zh ? "zh-CN" : "en");
}
applyTheme();
if (window.matchMedia) {
  const mq = window.matchMedia("(prefers-color-scheme: light)");
  if (mq.addEventListener) mq.addEventListener("change", () => { if (state.themePref === "system") applyTheme(); });
}

function esc(text) {
  return String(text ?? "").replace(/[&<>"']/g, ch => ({"&":"&amp;","<":"&lt;",">":"&gt;","\"":"&quot;","'":"&#39;"}[ch]));
}

function showToast(msg) {
  const el = document.getElementById("toast");
  if (!el) return;
  el.textContent = msg;
  el.classList.add("show");
  clearTimeout(showToast._t);
  showToast._t = setTimeout(() => el.classList.remove("show"), 1400);
}

function copyFallback(str) {
  const ta = document.createElement("textarea");
  ta.value = str;
  ta.setAttribute("readonly", "");
  ta.style.position = "fixed";
  ta.style.left = "-9999px";
  ta.style.opacity = "0";
  document.body.appendChild(ta);
  ta.select();
  let ok = false;
  try { ok = document.execCommand("copy"); } catch (_) {}
  document.body.removeChild(ta);
  return ok;
}

async function copyRawText(text, btn) {
  const str = String(text ?? "");
  let copied = false;
  if (navigator.clipboard && navigator.clipboard.writeText) {
    try {
      await navigator.clipboard.writeText(str);
      copied = true;
    } catch (_) {}
  }
  if (!copied) copied = copyFallback(str);
  if (copied) {
    if (btn) {
      const prev = btn.textContent;
      btn.textContent = tr("已复制", "Copied");
      setTimeout(() => { btn.textContent = prev; }, 900);
    } else {
      showToast(tr("已复制到剪贴板", "Copied to clipboard"));
    }
  } else {
    showToast(tr("复制失败", "Copy failed"));
  }
}

function localizeError(err) {
  const s = String(err || "");
  if (!s) return "";
  const map = [
    ["断点丢弃", "Dropped at breakpoint"],
    ["连接被拒绝", "Connection refused"],
    ["连接超时", "Connection timed out"],
    ["DNS 解析失败", "DNS lookup failed"],
    ["TLS 握手失败", "TLS handshake failed"],
    ["客户端断开", "Client disconnected"],
    ["源站关闭连接", "Origin closed connection"],
  ];
  for (const [zh, en] of map) {
    if (state.zh && s.includes(en)) return s.replace(en, zh);
    if (!state.zh && s.includes(zh)) return s.replace(zh, en);
  }
  return s;
}

function formatBytes(b) {
  const n = Number(b || 0);
  if (n < 1024) return n + " B";
  if (n < 1024 * 1024) return (n / 1024).toFixed(1) + " KB";
  return (n / (1024 * 1024)).toFixed(2) + " MB";
}

function formatGapMs(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "0 ms";
  if (ms < 1000) return Math.round(ms) + " ms";
  if (ms < 60000) return (ms / 1000).toFixed(2) + " s";
  return (ms / 60000).toFixed(1) + " m";
}

function ellipsizeText(text, maxLen, mode) {
  const s = String(text || "");
  if (s.length <= maxLen) return s;
  if (mode === "head") return "…" + s.slice(-(maxLen - 1));
  if (mode === "tail") return s.slice(0, maxLen - 1) + "…";
  const half = Math.max(4, Math.floor((maxLen - 1) / 2));
  return s.slice(0, half) + "…" + s.slice(-(maxLen - 1 - half));
}

function isPinned(flow) {
  if (state.localPins.has(flow.id)) return state.localPins.get(flow.id);
  return !!flow.pinned;
}

const COLOR_ALIASES = {
  red: "red", "红": "red", "红色": "red",
  orange: "orange", "橙": "orange", "橙色": "orange",
  yellow: "yellow", "黄": "yellow", "黄色": "yellow",
  green: "green", "绿": "green", "绿色": "green",
  blue: "blue", "蓝": "blue", "蓝色": "blue",
  purple: "purple", "紫": "purple", "紫色": "purple",
};

function flowColorKey(raw) {
  const s = String(raw || "").trim().toLowerCase();
  return COLOR_ALIASES[s] || "";
}

function togglePin(flow) {
  state.localPins.set(flow.id, !isPinned(flow));
  renderAll();
}

function isSlow(flow) {
  return !!flow.slow || (flow.total_ms != null && Number(flow.total_ms) >= 1000);
}

function relayShort(src) {
  return String(src || "").replace(/[^0-9a-fA-F]/g, "").slice(0, 8);
}

function flowClientIp(flow) {
  if (flow.client_ip) return flow.client_ip;
  if (flow.relay_source) return (state.zh ? "中继 " : "Relay ") + relayShort(flow.relay_source);
  return "";
}

function extractAppFacet(flow) {
  const raw = flowClientIp(flow).trim();
  if (!raw || raw === "—") return null;
  let label = raw;
  if (raw.endsWith(")")) {
    const idx = raw.lastIndexOf("(");
    if (idx >= 0) {
      const inner = raw.slice(idx + 1, -1).trim();
      if (inner) label = inner;
    }
  }
  const token = label.split(/\s+/).filter(Boolean).join("_");
  return token ? { label, token } : null;
}

function statusClass(flow) {
  const failed = !!flow.error && flow.status == null;
  if (failed || (flow.status != null && flow.status >= 400)) return "s-err";
  if (flow.status != null && flow.status >= 300) return "s-warn";
  if (flow.status != null && flow.status >= 100) return "s-ok";
  return "muted-cell";
}

function statusBadgeClass(flow) {
  const failed = !!flow.error && flow.status == null;
  if (failed || (flow.status != null && flow.status >= 400)) return "s-badge err";
  if (flow.status != null && flow.status >= 300) return "s-badge warn";
  if (flow.status != null && flow.status >= 200) return "s-badge ok";
  if (flow.status != null && flow.status >= 100) return "s-badge info";
  return "proto-badge";
}

function extractGraphqlOps(flow) {
  const ops = [];
  if (flow.graphql_op) {
    String(flow.graphql_op).split(",").map(s => s.trim().toLowerCase()).filter(Boolean).forEach(op => {
      if (!ops.includes(op)) ops.push(op);
    });
  }
  const addFromQuery = (q) => {
    const cleaned = String(q || "").replace(/#[^\r\n]*/g, " ").trim();
    if (!cleaned) return;
    const m = cleaned.match(/^(?:query|mutation|subscription)\b\s*([_A-Za-z][_0-9A-Za-z]*)?/);
    if (m) {
      const name = (m[1] || "anonymous").toLowerCase();
      if (!ops.includes(name)) ops.push(name);
      return;
    }
    if (cleaned.startsWith("{") && !ops.includes("anonymous")) ops.push("anonymous");
  };
  const addFromObj = (obj) => {
    if (!obj || typeof obj !== "object") return;
    if (typeof obj.operationName === "string" && obj.operationName.trim()) {
      const name = obj.operationName.trim().toLowerCase();
      if (!ops.includes(name)) ops.push(name);
      return;
    }
    if (typeof obj.query === "string") addFromQuery(obj.query);
  };
  const raw = (flow.request_body || "").trim();
  if (raw.startsWith("{") || raw.startsWith("[")) {
    try {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) parsed.forEach(addFromObj);
      else addFromObj(parsed);
    } catch (_) {
      if (raw.startsWith("{")) addFromQuery(raw);
    }
  } else if (raw && (flow.request_body_kind === "graphql" || String(flow.path || "").toLowerCase().includes("graphql"))) {
    addFromQuery(raw);
  }
  if (!ops.length && Array.isArray(flow.query)) {
    const opPair = flow.query.find(p => String(p[0]).toLowerCase() === "operationname");
    const qPair = flow.query.find(p => String(p[0]).toLowerCase() === "query");
    if (opPair && String(opPair[1]).trim()) ops.push(String(opPair[1]).trim().toLowerCase());
    else if (qPair) addFromQuery(qPair[1]);
  }
  return ops;
}

function graphqlDisplayLabel(flow) {
  if (flow.graphql_op) return flow.graphql_op;
  const ops = extractGraphqlOps(flow);
  return ops.length ? ops.join(", ") : "";
}

function matchWildcard(pat, val) {
  if (!pat.includes("*")) return val === pat;
  const parts = pat.split("*");
  let pos = 0;
  for (let i = 0; i < parts.length; i++) {
    const seg = parts[i];
    if (!seg) continue;
    const idx = val.indexOf(seg, pos);
    if (idx < 0) return false;
    if (i === 0 && !pat.startsWith("*") && idx !== 0) return false;
    pos = idx + seg.length;
  }
  return pat.endsWith("*") || val.endsWith(parts[parts.length - 1]);
}

function matchHostTerm(host, pat) {
  if (!pat) return true;
  if (pat.startsWith("*.")) {
    const bare = pat.slice(2);
    return host === bare || host.endsWith("." + bare);
  }
  if (pat.includes("*")) return matchWildcard(pat, host);
  return host.includes(pat);
}

function unquoteHeaderPart(s) {
  return s.length >= 2 && s.startsWith("\"") && s.endsWith("\"") ? s.slice(1, -1) : s;
}

function isHeaderNameToken(s) {
  return /^[a-z0-9_-]+$/i.test(s) && /[a-z]/i.test(s);
}

function matchHeaderTerm(allH, raw) {
  const k = unquoteHeaderPart(String(raw || "").trim());
  if (!k) return false;
  const splitPair = (sep, rejectSlash) => {
    const idx = k.indexOf(sep);
    if (idx <= 0) return null;
    const name = unquoteHeaderPart(k.slice(0, idx).trim());
    const val = unquoteHeaderPart(k.slice(idx + 1).trim());
    if (!isHeaderNameToken(name) || (rejectSlash && val.startsWith("//"))) return null;
    return [name, val];
  };
  const pair = splitPair("=", false) || splitPair(":", true);
  if (pair) {
    const [name, val] = pair;
    return allH.some(h => {
      const hn = String(h[0] || "").toLowerCase();
      const hv = String(h[1] || "").toLowerCase();
      return hn === name && (!val || hv.includes(val));
    });
  }
  return allH.some(h => {
    const hn = String(h[0] || "").toLowerCase();
    const hv = String(h[1] || "").toLowerCase();
    return hn.includes(k) || hv.includes(k);
  });
}

function evalSingleToken(flow, rawTok, ctx) {
  const { host, path, comment, method, failed, ct, clientIp, gqlLabel } = ctx;
  let neg = false;
  let tok = rawTok;
  if (tok.startsWith("-") && tok.length > 1) {
    neg = true;
    tok = tok.slice(1);
  }
  const apply = (matched) => neg ? !matched : matched;

  if (tok === "pin:") return apply(isPinned(flow));
  if (tok === "slow:") return apply(isSlow(flow));
  if (tok.startsWith("mute:")) {
    const ex = tok.slice(5).split(/[|,]/).filter(Boolean);
    if (!ex.length) return true;
    const hit = ex.some(p => matchHostTerm(host, p));
    return neg ? hit : !hit;
  }
  if (tok.startsWith("host:") || tok.startsWith("domain:")) {
    const terms = tok.replace(/^(host|domain):/, "").split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => matchHostTerm(host, p)));
  }
  if (tok.startsWith("path:")) {
    const terms = tok.slice(5).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => path.includes(p) || path.startsWith(p) || path.replace(/^\//, "").startsWith(p)));
  }
  if (tok.startsWith("ip:") || tok.startsWith("client:") || tok.startsWith("app:") || tok.startsWith("proc:")) {
    const terms = tok.replace(/^(ip|client|app|proc):/, "").split(/[|,]/).filter(Boolean);
    if (!terms.length) return apply(!!clientIp);
    const normIp = clientIp.replace(/\s+/g, "_");
    return apply(terms.some(p => clientIp.includes(p) || normIp.includes(p) || clientIp.includes(p.replace(/_/g, " "))));
  }
  if (tok.startsWith("method:")) {
    const terms = tok.slice(7).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => p.toUpperCase() === method));
  }
  if (tok.startsWith("status:")) {
    const terms = tok.slice(7).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => {
      if (["fail", "failed", "err", "error", "失败"].includes(p)) return failed;
      if (/^[1-5]xx$/.test(p)) return flow.status != null && Math.floor(flow.status / 100) === Number(p[0]);
      return /^\d{3}$/.test(p) && flow.status === Number(p);
    }));
  }
  if (tok.startsWith("type:") || tok.startsWith("ct:")) {
    const terms = tok.replace(/^(type|ct):/, "").split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    const proto = String(flow.protocol || "").toLowerCase();
    const kinds = (flow.request_body_kind || "") + " " + (flow.response_body_kind || "");
    return apply(terms.some(k => {
      if (k === "ws" || k === "websocket") return proto.includes("websocket");
      if (k === "gql" || k === "graphql") return kinds.includes("graphql") || extractGraphqlOps(flow).length > 0;
      return ct.includes(k) || kinds.includes(k) || proto.includes(k);
    }));
  }
  if (tok.startsWith("header:")) {
    const terms = tok.slice(7).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    const allH = (flow.request_headers || []).concat(flow.response_headers || []);
    return apply(terms.some(k => matchHeaderTerm(allH, k)));
  }
  if (tok.startsWith("note:") || tok.startsWith("comment:")) {
    const val = tok.replace(/^(note|comment):/, "");
    if (!val) return apply(comment.length > 0);
    const terms = val.split(/[|,]/).filter(Boolean);
    return apply(terms.some(k => comment.includes(k)));
  }
  if (tok.startsWith("color:")) {
    const val = tok.slice(6);
    const cur = flowColorKey(flow.color);
    const rawCol = String(flow.color || "").trim().toLowerCase();
    const hasAny = !!cur || !!rawCol;
    if (!val) return apply(hasAny);
    const terms = val.split(/[|,]/).filter(Boolean);
    return apply(terms.some(k => {
      if (k === "any" || k === "*" || k === "任意" || k === "全部") return hasAny;
      const want = flowColorKey(k);
      return want ? cur === want : false;
    }));
  }
  if (tok.startsWith("repeat:")) {
    const val = tok.slice(7).trim();
    if (!val) return apply(comment.includes("repeat:"));
    const terms = val.split(/[|,]/).filter(Boolean);
    return apply(terms.some(k => comment.includes("repeat:" + k) || String(flow.id) === k));
  }
  if (tok.startsWith("op:") || tok.startsWith("gql:") || tok.startsWith("operation:")) {
    const val = tok.replace(/^(op|gql|operation):/, "");
    const ops = extractGraphqlOps(flow);
    if (!val) return apply(ops.length > 0);
    const terms = val.split(/[|,]/).filter(Boolean);
    return apply(terms.some(pat => ops.some(op => matchWildcard(pat, op) || (!pat.includes("*") && op.includes(pat)))));
  }
  if (tok.startsWith("body:")) {
    const terms = tok.slice(5).split(/[|,]/).filter(Boolean);
    if (!terms.length) return apply(!!(flow.request_body || flow.response_body));
    const reqB = ((flow.request_body || "") + "\n" + (flow.request_body_pretty || "")).toLowerCase();
    const resB = ((flow.response_body || "") + "\n" + (flow.response_body_pretty || "")).toLowerCase();
    const msgs = (flow.messages || []).map(m => String(m).toLowerCase())
      .concat((flow.message_items || []).map(m => String(m.text || "").toLowerCase()));
    return apply(terms.some(k => reqB.includes(k) || resB.includes(k) || msgs.some(m => m.includes(k))));
  }

  const ors = tok.split(/[|,]/).filter(Boolean);
  if (!ors.length) return true;
  if (ors.every(p => ["get","post","put","patch","delete","head","options","connect"].includes(p))) {
    return apply(ors.some(p => p.toUpperCase() === method));
  }
  if (ors.every(p => ["fail","failed","err","error","失败"].includes(p) || /^[1-5]xx$/.test(p) || /^\d{3}$/.test(p))) {
    return apply(ors.some(p => {
      if (["fail","failed","err","error","失败"].includes(p)) return failed || (flow.status != null && flow.status >= 400);
      if (/^[1-5]xx$/.test(p)) return flow.status != null && Math.floor(flow.status / 100) === Number(p[0]);
      return flow.status === Number(p);
    }));
  }
  return apply(ors.some(p => host.includes(p) || path.includes(p) || comment.includes(p) || clientIp.includes(p) || gqlLabel.includes(p)));
}

function matchesFlow(flow, rawFilter) {
  const trimmed = String(rawFilter || "").trim().toLowerCase();
  if (!trimmed) return true;
  const tokens = trimmed.replace(/\s*\|\s*/g, "|").split(/\s+/).filter(Boolean);
  const ctx = {
    host: String(flow.host || "").toLowerCase(),
    path: String(flow.path || "").toLowerCase(),
    comment: String(flow.comment || "").toLowerCase(),
    method: String(flow.method || "").toUpperCase(),
    failed: !!flow.error && flow.status == null,
    ct: (flow.response_headers || []).concat(flow.request_headers || []).filter(h => String(h[0]).toLowerCase() === "content-type").map(h => h[1]).join(" ").toLowerCase(),
    clientIp: flowClientIp(flow).toLowerCase(),
    gqlLabel: String(flow.graphql_op || "").toLowerCase(),
  };
  for (const tok of tokens) {
    if (!evalSingleToken(flow, tok, ctx)) return false;
  }
  return true;
}

function hasToken(filter, token) {
  return String(filter || "").toLowerCase().trim().split(/\s+/).includes(token.toLowerCase());
}

function setMainFilter(next) {
  state.filter = String(next || "").trim();
  const el = document.getElementById("filter-input");
  if (el && el.value !== state.filter) el.value = state.filter;
  renderAll();
}

function toggleToken(token, aliases) {
  const parts = state.filter.trim().split(/\s+/).filter(Boolean);
  const targets = new Set([token].concat(aliases || []).map(t => t.toLowerCase()));
  const next = parts.filter(p => !targets.has(p.toLowerCase()));
  if (next.length === parts.length) next.push(token);
  setMainFilter(next.join(" "));
}

function mergeSecondaryFilter() {
  const sec = state.listFilter.trim();
  if (!sec) return;
  const mainParts = state.filter.trim().split(/\s+/).filter(Boolean);
  const seen = new Set(mainParts.map(t => t.toLowerCase()));
  sec.split(/\s+/).filter(Boolean).forEach(t => {
    if (!seen.has(t.toLowerCase())) {
      seen.add(t.toLowerCase());
      mainParts.push(t);
    }
  });
  state.listFilter = "";
  const subEl = document.getElementById("sub-filter-input");
  if (subEl) subEl.value = "";
  setMainFilter(mainParts.join(" "));
}

function togglePrefixOrToken(prefix, value) {
  const lowPre = prefix.toLowerCase();
  const lowVal = value.toLowerCase();
  const parts = state.filter.trim().split(/\s+/).filter(Boolean);
  const out = [];
  let foundGroup = false;
  let removed = false;
  for (const p of parts) {
    if (p.toLowerCase().startsWith(lowPre)) {
      foundGroup = true;
      const items = p.slice(prefix.length).split("|").filter(Boolean);
      const idx = items.findIndex(x => x.toLowerCase() === lowVal);
      if (idx >= 0) {
        items.splice(idx, 1);
        removed = true;
      } else {
        items.push(value);
      }
      if (items.length) out.push(prefix + items.join("|"));
    } else {
      out.push(p);
    }
  }
  if (!foundGroup && !removed) out.push(prefix + value);
  setMainFilter(out.join(" "));
}

function onlyHostFilter(host) {
  if (!host) return;
  const parts = state.filter.trim().split(/\s+/).filter(p => p && !/^(host|domain|mute):/i.test(p));
  parts.unshift("host:" + host);
  setMainFilter(parts.join(" "));
}

function shellQuote(s) { return "'" + String(s ?? "").replace(/'/g, "'\\''") + "'"; }

function buildCurl(flow) {
  const parts = ["curl -X " + shellQuote(flow.method || "GET") + " " + shellQuote(flow.url || "")];
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length)$/i.test(k)) continue;
    parts.push("-H " + shellQuote(k + ": " + v));
  }
  if (flow.request_body && !flow.request_body.startsWith("[")) {
    parts.push("--data-raw " + shellQuote(flow.request_body));
  }
  return parts.join(" \\\n  ");
}

function buildFetch(flow) {
  const hdrs = {};
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length|connection)$/i.test(k)) continue;
    hdrs[k] = v;
  }
  const opts = { method: flow.method || "GET" };
  if (Object.keys(hdrs).length) opts.headers = hdrs;
  if (flow.request_body && !["GET", "HEAD"].includes((flow.method || "").toUpperCase())) {
    opts.body = flow.request_body;
  }
  return `const res = await fetch(${JSON.stringify(flow.url || "")}, ${JSON.stringify(opts, null, 2)});\nconst text = await res.text();`;
}

function buildPythonRequests(flow) {
  const hdrs = (flow.request_headers || []).filter(([k]) => !/^(host|content-length)$/i.test(k));
  const hLines = hdrs.map(([k, v]) => `    ${JSON.stringify(k)}: ${JSON.stringify(v)},`).join("\n");
  let call = `resp = requests.request(\n    ${JSON.stringify(flow.method || "GET")},\n    ${JSON.stringify(flow.url || "")},`;
  if (hdrs.length) call += `\n    headers={\n${hLines}\n    },`;
  if (flow.request_body) call += `\n    data=${JSON.stringify(flow.request_body)},`;
  call += "\n)\nprint(resp.status_code, resp.text)";
  return "import requests\n\n" + call;
}

function buildRustReqwest(flow) {
  const m = (flow.method || "GET").toUpperCase();
  const lines = [
    "let client = reqwest::Client::new();",
    `let resp = client.request(reqwest::Method::from_bytes(b${JSON.stringify(m)})?, ${JSON.stringify(flow.url || "")})`,
  ];
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length)$/i.test(k)) continue;
    lines.push(`    .header(${JSON.stringify(k)}, ${JSON.stringify(v)})`);
  }
  if (flow.request_body) lines.push(`    .body(${JSON.stringify(flow.request_body)})`);
  lines.push("    .send()", "    .await?;");
  return lines.join("\n");
}

function buildGoHttp(flow) {
  const hasBody = !!flow.request_body;
  const bodyExpr = hasBody ? `strings.NewReader(${JSON.stringify(flow.request_body)})` : "nil";
  const lines = [
    `req, err := http.NewRequest(${JSON.stringify(flow.method || "GET")}, ${JSON.stringify(flow.url || "")}, ${bodyExpr})`,
    "if err != nil { panic(err) }",
  ];
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length)$/i.test(k)) continue;
    lines.push(`req.Header.Set(${JSON.stringify(k)}, ${JSON.stringify(v)})`);
  }
  lines.push("resp, err := http.DefaultClient.Do(req)");
  return lines.join("\n");
}

function sampleJsonForTypes(flow) {
  for (const candidate of [flow.response_body, flow.response_body_pretty, flow.request_body]) {
    if (!candidate) continue;
    try {
      const v = JSON.parse(candidate);
      if (v && typeof v === "object") return Array.isArray(v) ? (v[0] && typeof v[0] === "object" ? v[0] : null) : v;
    } catch (_) {}
  }
  return null;
}

function tsTypeOf(v) {
  if (v === null) return "null";
  if (Array.isArray(v)) return v.length ? `${tsTypeOf(v[0])}[]` : "unknown[]";
  if (typeof v === "object") return "Record<string, unknown>";
  return typeof v;
}

function buildTsInterface(flow) {
  const obj = sampleJsonForTypes(flow);
  if (!obj) return "// No JSON object body";
  const fields = Object.entries(obj).map(([k, v]) => {
    const safeK = /^[$_a-zA-Z][$_a-zA-Z0-9]*$/.test(k) ? k : JSON.stringify(k);
    return `  ${safeK}: ${tsTypeOf(v)};`;
  });
  return `export interface RootPayload {\n${fields.join("\n")}\n}`;
}

function rustTypeOf(v) {
  if (v === null) return "Option<serde_json::Value>";
  if (typeof v === "boolean") return "bool";
  if (typeof v === "number") return Number.isInteger(v) ? "i64" : "f64";
  if (typeof v === "string") return "String";
  if (Array.isArray(v)) return v.length ? `Vec<${rustTypeOf(v[0])}>` : "Vec<serde_json::Value>";
  return "serde_json::Value";
}

const RUST_KEYWORDS = new Set([
  "as", "async", "await", "box", "break", "const", "continue", "crate", "dyn", "else",
  "enum", "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "macro",
  "match", "mod", "move", "mut", "priv", "pub", "ref", "return", "self", "Self", "static",
  "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "yield"
]);

function rustFieldIdent(key) {
  let snake = "";
  let prevLowerOrDigit = false;
  for (const ch of String(key)) {
    if (/^[a-zA-Z0-9]$/.test(ch)) {
      if (ch >= "A" && ch <= "Z") {
        if (prevLowerOrDigit && !snake.endsWith("_")) snake += "_";
        snake += ch.toLowerCase();
        prevLowerOrDigit = false;
      } else {
        snake += ch;
        prevLowerOrDigit = true;
      }
    } else {
      if (snake && !snake.endsWith("_")) snake += "_";
      prevLowerOrDigit = false;
    }
  }
  const clean = snake.replace(/^_+|_+$/g, "");
  let ident = !clean ? "field" : (/^\d/.test(clean) ? `f_${clean}` : clean);
  let renameNeeded = ident !== key;
  if (RUST_KEYWORDS.has(ident)) {
    if (ident === "self" || ident === "Self" || ident === "super" || ident === "crate") {
      return { ident: ident + "_", renameNeeded: true };
    }
    ident = `r#${ident}`;
  }
  return { ident, renameNeeded };
}

function buildRustStruct(flow) {
  const obj = sampleJsonForTypes(flow);
  if (!obj) return "// No JSON object body";
  const lines = [
    "use serde::{Deserialize, Serialize};",
    "",
    "#[derive(Debug, Clone, Serialize, Deserialize)]",
    "pub struct RootPayload {"
  ];
  const seen = new Set();
  for (const [k, v] of Object.entries(obj)) {
    let { ident, renameNeeded } = rustFieldIdent(k);
    const base = ident.replace(/^r#/, "");
    let n = 2;
    while (seen.has(ident)) {
      ident = `${base}_${n++}`;
      renameNeeded = true;
    }
    seen.add(ident);
    if (renameNeeded) lines.push(`    #[serde(rename = ${JSON.stringify(k)})]`);
    lines.push(`    pub ${ident}: ${rustTypeOf(v)},`);
  }
  lines.push("}");
  return lines.join("\n");
}

function decodeBase64Utf8(b64) {
  const norm = b64.replace(/-/g, "+").replace(/_/g, "/");
  const pad = norm + "=".repeat((4 - (norm.length % 4)) % 4);
  const bin = atob(pad);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
}

function annotateValue(rawVal) {
  const s = String(rawVal ?? "").trim();
  if (!s || s.includes("[REDACTED]")) return "";
  const tokenCandidate = s.replace(/^(Bearer|JWT)\s+/i, "").trim();
  const jwtParts = tokenCandidate.split(".");
  if (jwtParts.length === 3 && jwtParts[0].startsWith("eyJ") && jwtParts[1].length >= 4) {
    try {
      const hdr = JSON.parse(decodeBase64Utf8(jwtParts[0]));
      const pay = JSON.parse(decodeBase64Utf8(jwtParts[1]));
      let expNote = "";
      if (typeof pay.exp === "number") {
        expNote = ` · exp ${new Date(pay.exp * 1000).toISOString()}`;
      }
      return `JWT (${hdr.alg || "?"})${expNote}\n` + JSON.stringify(pay);
    } catch (_) {}
  }
  if (/^\d{10}$/.test(s)) {
    const sec = Number(s);
    if (sec >= 946684800 && sec <= 4102444800) return `Unix s → ${new Date(sec * 1000).toISOString()}`;
  }
  if (/^\d{13}$/.test(s)) {
    const ms = Number(s);
    if (ms >= 946684800000 && ms <= 4102444800000) return `Unix ms → ${new Date(ms).toISOString()}`;
  }
  if (s.length >= 16 && s.length <= 512 && s.length % 4 === 0 && /^[A-Za-z0-9+/]+={0,2}$/.test(s)) {
    try {
      const dec = decodeBase64Utf8(s);
      if (dec && dec.length >= 8 && /^[\x09\x0A\x0D\x20-\x7E\u00A0-\uFFFF]+$/.test(dec)) {
        return "Base64 → " + (dec.length > 180 ? dec.slice(0, 180) + "…" : dec);
      }
    } catch (_) {}
  }
  return "";
}
