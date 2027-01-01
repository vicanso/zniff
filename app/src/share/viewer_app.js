function createDiffCard(flow) {
  if (state.baselineId == null || state.baselineId === flow.id) return null;
  const all = (state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
  const baseFlow = all.find(f => f.id === state.baselineId);
  if (!baseFlow) return null;
  ensureFlowBody(baseFlow);

  const foldKey = "diff";
  const diffRows = computeLineDiff(flowCanonicalSnapshot(baseFlow), flowCanonicalSnapshot(flow));
  let adds = 0, dels = 0;
  for (const r of diffRows) {
    if (r.kind === "add") adds++;
    else if (r.kind === "del") dels++;
  }
  const shown = state.diffChangesOnly ? diffRows.filter(r => r.kind !== "ctx") : diffRows;

  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");
  const head = document.createElement("div");
  head.className = "card-head";
  head.innerHTML = `<div class="card-title-wrap">`
    + `<span class="card-arrow">▾</span>`
    + `<span class="card-title">${esc(tr(`行级对比 #${baseFlow.id} (基准) ↔ #${flow.id} (当前)`, `Diff #${baseFlow.id} (Base) ↔ #${flow.id} (Current)`))}</span>`
    + `<span class="count-badge mono">+${adds} / -${dels}</span>`
    + `</div>`
    + `<div class="card-actions">`
    + `<button class="mini-btn${state.diffChangesOnly ? " active" : ""}" data-act="changes" type="button">${esc(tr("仅看差异", "Changes only"))}</button>`
    + `<button class="mini-btn" data-act="clear-base" type="button">${esc(tr("取消基准", "Clear baseline"))}</button>`
    + `</div>`;

  head.onclick = (e) => {
    if (e.target.closest("button")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  head.querySelector('[data-act="changes"]').onclick = (e) => {
    e.stopPropagation();
    state.diffChangesOnly = !state.diffChangesOnly;
    renderAll();
  };
  head.querySelector('[data-act="clear-base"]').onclick = (e) => {
    e.stopPropagation();
    state.baselineId = null;
    renderAll();
  };

  const body = document.createElement("div");
  body.className = "card-body";
  if (adds === 0 && dels === 0) {
    body.innerHTML = `<div style="padding:10px 12px;color:var(--fg-muted);font-size:12px">${esc(tr("与基准请求完全一致", "Identical to baseline flow"))}</div>`;
  } else {
    body.innerHTML = `<div class="diff-viewer mono">` + shown.map(r => {
      const sign = r.kind === "del" ? "-" : (r.kind === "add" ? "+" : " ");
      return `<div class="diff-line ${r.kind}"><span class="diff-sign">${sign}</span><span>${esc(r.text)}</span></div>`;
    }).join("") + `</div>`;
  }
  card.appendChild(head);
  card.appendChild(body);
  return card;
}

function normalizeMessageItems(flow) {
  if (Array.isArray(flow.message_items) && flow.message_items.length) return flow.message_items;
  const raw = Array.isArray(flow.messages) ? flow.messages : [];
  return raw.map(line => {
    const s = String(line || "");
    if (s.startsWith("SSE")) {
      const idx = s.indexOf("·");
      return { dir: "down", kind: "sse", label: idx > 0 ? s.slice(0, idx).trim() : "SSE", text: idx > 0 ? s.slice(idx + 1).trim() : s };
    }
    const sseLegacy = s.match(/^←\s*\[([^\]]+)\]\s*([\s\S]*)$/);
    if (sseLegacy) {
      return { dir: "down", kind: "sse", label: sseLegacy[1] || "message", text: sseLegacy[2] || "" };
    }
    const up = s.startsWith("↑") || s.startsWith("→");
    const rest = s.replace(/^[↑↓→←]\s*/, "");
    let lbl = "text", txt = rest;
    const dotIdx = rest.indexOf("·");
    const spIdx = rest.indexOf(" ");
    if (dotIdx > 0 && (spIdx < 0 || dotIdx < spIdx + 8)) {
      lbl = rest.slice(0, dotIdx).trim();
      txt = rest.slice(dotIdx + 1).trim();
    } else if (spIdx > 0) {
      lbl = rest.slice(0, spIdx).trim();
      txt = rest.slice(spIdx + 1);
    }
    const low = lbl.toLowerCase();
    const kind = (low.includes("二进制") || low.includes("bin")) ? "binary"
      : ((low.includes("ping") || low.includes("pong") || low.includes("close") || low.includes("关闭")) ? "control" : "text");
    return { dir: up ? "up" : "down", kind, label: lbl, text: txt };
  });
}

function createMessagesCard(flow) {
  const items = normalizeMessageItems(flow);
  if (!items.length) return null;
  const foldKey = "messages";
  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");

  const head = document.createElement("div");
  head.className = "card-head";
  const badgeStr = String(items.length) + (flow.messages_truncated ? "+" : "");

  const dirs = [
    ["all", tr("全部", "All")],
    ["up", tr("↑ 客户端", "↑ Client")],
    ["down", tr("↓ 源站", "↓ Server")],
  ];
  const kinds = [
    ["all", tr("全部", "All")],
    ["text", tr("文本", "Text")],
    ["binary", tr("二进制", "Bin")],
    ["control", tr("控制", "Ctrl")],
  ];

  head.innerHTML = `<div class="card-title-wrap">`
    + `<span class="card-arrow">▾</span>`
    + `<span class="card-title">${esc(tr("消息", "Messages"))}</span>`
    + `<span class="count-badge mono">${esc(badgeStr)}</span>`
    + `</div>`
    + `<div class="card-actions">`
    + `<div class="seg-group">` + dirs.map(([k, l]) => `<button class="seg-btn${state.msgDir === k ? " active" : ""}" data-mdir="${k}" type="button">${esc(l)}</button>`).join("") + `</div>`
    + `<div class="seg-group">` + kinds.map(([k, l]) => `<button class="seg-btn${state.msgKind === k ? " active" : ""}" data-mkind="${k}" type="button">${esc(l)}</button>`).join("") + `</div>`
    + `<input class="mini-input" data-role="msearch" type="text" value="${esc(state.msgSearch)}" placeholder="${esc(tr("搜索消息…", "Search frames…"))}" autocomplete="off" spellcheck="false" style="width:110px">`
    + `<button class="mini-btn" data-act="copy-all" type="button">${esc(tr("复制全部", "Copy all"))}</button>`
    + `</div>`;

  const bodyEl = document.createElement("div");
  bodyEl.className = "card-body";
  let filteredCopyText = "";

  const renderInner = () => {
    const q = state.msgSearch.trim().toLowerCase();
    const filtered = items.filter(it => {
      if (state.msgDir !== "all" && it.dir !== state.msgDir) return false;
      if (state.msgKind !== "all") {
        if (state.msgKind === "text" && it.kind !== "text" && it.kind !== "sse") return false;
        if (state.msgKind !== "text" && it.kind !== state.msgKind) return false;
      }
      if (q && !String(it.text || "").toLowerCase().includes(q) && !String(it.label || "").toLowerCase().includes(q)) return false;
      return true;
    });
    filteredCopyText = filtered.map(it => `${it.kind === "sse" ? "SSE" : (it.dir === "up" ? "↑" : "↓")} [${it.label}] ${it.text}`).join("\n");

    let html = flow.messages_truncated
      ? `<div class="body-note">${esc(tr("消息较多，仅展示前 200 条帧", "Showing first 200 message frames"))}</div>`
      : "";
    if (!filtered.length) {
      html += `<div style="padding:10px 12px;color:var(--fg-muted);font-size:12px">${esc(tr("无匹配消息帧", "No matching frames"))}</div>`;
    } else {
      html += `<div class="msg-list">` + filtered.map((it, idx) => {
        const dirBadge = it.kind === "sse"
          ? `<span class="msg-dir down mono">SSE</span>`
          : `<span class="msg-dir ${it.dir === "up" ? "up" : "down"} mono">${it.dir === "up" ? "↑" : "↓"}</span>`;
        return `<div class="msg-row">`
          + dirBadge
          + `<span class="msg-kind mono">${esc(it.label || it.kind)}</span>`
          + `<div class="msg-text mono">${highlightEscaped(String(it.text || ""), q)}</div>`
          + `<button class="mini-btn" data-mcopy="${idx}" type="button" style="flex-shrink:0">${esc(tr("复制", "Copy"))}</button>`
          + `</div>`;
      }).join("") + `</div>`;
    }
    bodyEl.innerHTML = html;
    bodyEl.querySelectorAll("[data-mcopy]").forEach(btn => {
      btn.onclick = () => {
        const it = filtered[Number(btn.dataset.mcopy)];
        if (it) copyRawText(it.text || "", btn);
      };
    });
  };

  renderInner();

  head.onclick = (e) => {
    if (e.target.closest("button") || e.target.closest("input")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  head.querySelectorAll("[data-mdir]").forEach(btn => {
    btn.onclick = (e) => { e.stopPropagation(); state.msgDir = btn.dataset.mdir; renderAll(); };
  });
  head.querySelectorAll("[data-mkind]").forEach(btn => {
    btn.onclick = (e) => { e.stopPropagation(); state.msgKind = btn.dataset.mkind; renderAll(); };
  });
  const mSearch = head.querySelector('[data-role="msearch"]');
  mSearch.onclick = (e) => e.stopPropagation();
  mSearch.oninput = () => { state.msgSearch = mSearch.value; renderInner(); };
  head.querySelector('[data-act="copy-all"]').onclick = (e) => {
    e.stopPropagation();
    copyRawText(filteredCopyText, e.currentTarget);
  };

  card.appendChild(head);
  card.appendChild(bodyEl);
  return card;
}

function renderDetail(flow, visibleFlows) {
  const pane = document.getElementById("right-pane");
  if (state.ended || !state.data || !state.data.flows) {
    pane.innerHTML = `<div class="empty-state">${esc(tr("分享已结束或已过期", "This share has ended or expired"))}</div>`;
    return;
  }
  if (!flow) {
    renderSummaryView(visibleFlows);
    return;
  }
  ensureFlowBody(flow);
  pane.innerHTML = "";

  const failed = !!flow.error && flow.status == null;
  const statusText = flow.status == null ? (failed ? "ERR" : "—") : String(flow.status);
  const pinned = isPinned(flow);
  const isBase = state.baselineId === flow.id;
  const gql = graphqlDisplayLabel(flow);
  const clientIp = flowClientIp(flow);
  const ci = flow.conn_info || null;

  let timingHtml = "";
  if (ci) {
    const connMeta = [];
    if (ci.reused != null) connMeta.push(`<span class="proto-badge">${esc(ci.reused ? tr("复用连接", "Reused") : tr("新建连接", "New conn"))}</span>`);
    if (ci.tls_version) connMeta.push(`<span class="proto-badge mono">${esc(ci.tls_version)}</span>`);
    if (ci.client_cert) {
      const certBase = String(ci.client_cert).split(/[\\/]/).pop() || ci.client_cert;
      connMeta.push(`<span class="proto-badge mono" title="${esc(ci.client_cert)}">mTLS ${esc(certBase)}</span>`);
    }
    if (ci.server_addr) connMeta.push(`<span class="mono muted-cell">${esc(ci.server_addr)}</span>`);

    const phases = [
      { lbl: "DNS", ms: ci.dns_ms, color: "var(--t-dns)" },
      { lbl: "TCP", ms: ci.tcp_ms, color: "var(--t-tcp)" },
      { lbl: "TLS", ms: ci.tls_ms, color: "var(--t-tls)" },
      { lbl: tr("等待", "Wait"), ms: ci.wait_ms, color: "var(--t-wait)" },
      { lbl: tr("下载", "Download"), ms: ci.download_ms, color: "var(--t-dl)" },
    ].filter(p => p.ms != null && Number(p.ms) >= 0);

    const sumMs = phases.reduce((a, p) => a + Math.max(0, Number(p.ms || 0)), 0);
    const barHtml = sumMs > 0
      ? `<div class="timing-bar">` + phases.filter(p => Number(p.ms) > 0).map(p =>
          `<span class="timing-seg" style="width:${((Number(p.ms) / sumMs) * 100).toFixed(2)}%;background:${p.color}" title="${esc(p.lbl)}: ${p.ms} ms"></span>`
        ).join("") + `</div>`
      : "";
    const legHtml = phases.length
      ? `<div class="timing-legend mono">` + phases.map(p =>
          `<span><span class="t-dot" style="background:${p.color}"></span>${esc(p.lbl)} ${p.ms} ms</span>`
        ).join("") + `</div>`
      : "";

    if (connMeta.length || barHtml || legHtml) {
      timingHtml = `<div class="timing-box">`
        + (connMeta.length ? `<div class="timing-meta">${connMeta.join("")}</div>` : "")
        + barHtml + legHtml
        + `</div>`;
    }
  }

  const summary = document.createElement("div");
  summary.className = "card summary-card";
  summary.innerHTML = `<div class="summary-top">`
    + `<div class="summary-badges">`
    + (flowColorKey(flow.color) ? `<span class="color-dot c-${flowColorKey(flow.color)}" title="${esc(flowColorKey(flow.color))}"></span>` : "")
    + `<span class="m-badge mono m-${esc(flow.method)}">${esc(flow.method)}</span>`
    + `<span class="${statusBadgeClass(flow)} mono">${esc(statusText)}</span>`
    + `<span class="proto-badge mono">${esc(flow.protocol || "HTTP/1.1")}</span>`
    + (flow.relay_source ? `<span class="proto-badge mono">${esc(tr("中继 ", "Relay ") + relayShort(flow.relay_source))}</span>` : "")
    + (gql ? `<span class="gql-badge mono">gql:${esc(gql)}</span>` : "")
    + (flow.rule_hit ? `<span class="rule-badge">${esc(flow.rule_hit)}</span>` : "")
    + `</div>`
    + `<div class="card-actions">`
    + `<button class="mini-btn${pinned ? " active" : ""}" id="sum-pin-btn" type="button">${esc(pinned ? tr("★ 已星标", "★ Starred") : tr("☆ 星标", "☆ Star"))}</button>`
    + `<button class="mini-btn${isBase ? " active" : ""}" id="sum-base-btn" type="button">${esc(isBase ? tr("取消基准", "Clear base") : tr("基准", "Baseline"))}</button>`
    + `<button class="mini-btn" id="sum-more-btn" type="button">${esc(tr("更多 ▾", "More ▾"))}</button>`
    + `</div>`
    + `</div>`
    + `<div class="url-box mono">${esc(flow.url || flow.path || "/")}</div>`
    + (flow.comment ? `<div class="note-box"># ${esc(flow.comment)}</div>` : "")
    + (flow.error ? `<div class="err-box">${esc(localizeError(flow.error))}</div>` : "")
    + `<div class="meta-grid mono">`
    + `<span class="meta-item">${esc(tr("时间", "Time"))}: <b>${esc(flow.started || "—")}</b></span>`
    + (clientIp ? `<span class="meta-item">${esc(tr("来源", "Client"))}: <b>${esc(clientIp)}</b></span>` : "")
    + (flow.ttfb_ms != null ? `<span class="meta-item">TTFB: <b>${flow.ttfb_ms} ms</b></span>` : "")
    + `<span class="meta-item">${esc(tr("耗时", "Elapsed"))}: <b class="${isSlow(flow) ? "slow" : ""}">${esc(flow.elapsed || "—")}</b></span>`
    + `<span class="meta-item">${esc(tr("请求 / 响应", "Req / Res"))}: <b>${esc(formatBytes(flow.request_bytes || 0))} / ${esc(formatBytes(flow.response_bytes || 0))}</b></span>`
    + `</div>`
    + timingHtml;

  summary.querySelector("#sum-pin-btn").onclick = () => togglePin(flow);
  summary.querySelector("#sum-base-btn").onclick = () => {
    state.baselineId = isBase ? null : flow.id;
    if (state.baselineId != null) ensureFlowBody(flow);
    renderAll();
  };
  summary.querySelector("#sum-more-btn").onclick = (e) => {
    e.stopPropagation();
    openDetailMoreMenu(flow, e.currentTarget);
  };
  pane.appendChild(summary);

  const resBodyCard = createBodyCard("res", flow);
  if (resBodyCard) pane.appendChild(resBodyCard);

  if ((flow.response_headers || []).length) {
    const disp = formatHeadersForCard(flow.response_headers, state.pretty, false);
    const raw = flow.response_headers.map(([k, v]) => `${k}: ${v}`).join("\n");
    pane.appendChild(createKvCard("res_headers", tr("响应头", "Response Headers"), disp, raw));
  }

  const reqBodyCard = createBodyCard("req", flow);
  if (reqBodyCard) pane.appendChild(reqBodyCard);

  if ((flow.query || []).length) {
    const raw = flow.query.map(([k, v]) => `${k}=${v}`).join("&");
    pane.appendChild(createKvCard("query", tr("查询参数", "Query Params"), flow.query, raw));
  }

  if ((flow.request_headers || []).length) {
    const disp = formatHeadersForCard(flow.request_headers, state.pretty, true);
    const raw = flow.request_headers.map(([k, v]) => `${k}: ${v}`).join("\n");
    pane.appendChild(createKvCard("req_headers", tr("请求头", "Request Headers"), disp, raw));
  }

  const diffCard = createDiffCard(flow);
  if (diffCard) pane.appendChild(diffCard);

  const msgCard = createMessagesCard(flow);
  if (msgCard) pane.appendChild(msgCard);
}

function renderAll() {
  const all = (!state.ended && state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
  const visible = computeVisibleFlows(all);
  renderToolbar(visible.length, all.length, all);
  renderList(visible);
  const selected = state.selectedId != null ? (visible.find(f => f.id === state.selectedId) || null) : null;
  renderDetail(selected, visible);
  if (state.seqOpen) renderSequenceModal();
}

function initSplitter() {
  const leftPane = document.getElementById("left-pane");
  const splitter = document.getElementById("splitter");
  const clampW = (w) => Math.max(280, Math.min(w, Math.min(1100, Math.max(280, window.innerWidth - 340))));
  const savedW = Number(safeGetLS("zniff_share_list_w"));
  let curW = clampW(Number.isFinite(savedW) && savedW >= 280 ? savedW : 660);
  leftPane.style.width = curW + "px";

  let dragging = false;
  splitter.addEventListener("mousedown", (e) => {
    e.preventDefault();
    dragging = true;
    splitter.classList.add("dragging");
    document.body.style.cursor = "col-resize";
  });
  window.addEventListener("mousemove", (e) => {
    if (!dragging) return;
    curW = clampW(e.clientX);
    leftPane.style.width = curW + "px";
    renderList(currentVisibleFlows());
  });
  window.addEventListener("mouseup", () => {
    if (!dragging) return;
    dragging = false;
    splitter.classList.remove("dragging");
    document.body.style.cursor = "";
    safeSetLS("zniff_share_list_w", String(Math.round(curW)));
    renderList(currentVisibleFlows());
  });
  window.addEventListener("resize", () => {
    curW = clampW(curW);
    leftPane.style.width = curW + "px";
    renderList(currentVisibleFlows());
  });
}

function initHexWidthObserver() {
  const rightPane = document.getElementById("right-pane");
  const leftPane = document.getElementById("left-pane");
  const calcHexCols = (w) => w >= 980 ? 32 : 16;
  const initW = (rightPane && rightPane.clientWidth)
    || Math.max(340, window.innerWidth - ((leftPane && parseFloat(leftPane.style.width)) || 660) - 5);
  state.hexCols = calcHexCols(initW);
  if (!window.ResizeObserver || !rightPane) return;
  const ro = new window.ResizeObserver(entries => {
    for (const ent of entries) {
      const nextCols = calcHexCols(ent.contentRect.width);
      if (nextCols !== state.hexCols) {
        state.hexCols = nextCols;
        if (state.selectedId != null) renderAll();
      }
    }
  });
  ro.observe(rightPane);
}

document.getElementById("count-pill").onclick = () => selectFlowById(null);
document.getElementById("summary-btn").onclick = () => selectFlowById(null);
document.getElementById("seq-top-btn").onclick = () => openSequenceModal();
document.getElementById("pretty-btn").onclick = () => { state.pretty = !state.pretty; renderAll(); };

const mainInput = document.getElementById("filter-input");
mainInput.oninput = () => { state.filter = mainInput.value; renderAll(); };
document.getElementById("filter-clear").onclick = () => setMainFilter("");

const subInput = document.getElementById("sub-filter-input");
subInput.oninput = () => { state.listFilter = subInput.value; renderAll(); };
document.getElementById("sub-filter-clear").onclick = () => {
  state.listFilter = "";
  subInput.value = "";
  renderAll();
};
document.getElementById("merge-sub-btn").onclick = () => mergeSecondaryFilter();

document.getElementById("facet-btn").onclick = () => {
  state.facetOpen = !state.facetOpen;
  renderAll();
};
document.getElementById("col-btn").onclick = (e) => {
  e.stopPropagation();
  const rect = e.currentTarget.getBoundingClientRect();
  openColumnsMenu(rect.right - 210, rect.bottom + 4);
};

["col-menu", "ctx-menu", "more-menu"].forEach(id => {
  document.getElementById(id).addEventListener("click", e => e.stopPropagation());
});
document.addEventListener("click", () => closeAllMenus());
document.getElementById("seq-modal").addEventListener("click", (e) => {
  if (e.target.id === "seq-modal") {
    state.seqOpen = false;
    e.currentTarget.classList.remove("open");
  }
});

window.addEventListener("keydown", (e) => {
  const tag = document.activeElement ? document.activeElement.tagName : "";
  const inInput = tag === "INPUT" || tag === "TEXTAREA";
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
    e.preventDefault();
    mainInput.focus();
    mainInput.select();
    return;
  }
  if (e.key === "Escape") {
    if (document.querySelector(".pop-menu.open")) { closeAllMenus(); return; }
    if (state.seqOpen) {
      state.seqOpen = false;
      document.getElementById("seq-modal").classList.remove("open");
      return;
    }
    if (inInput) { document.activeElement.blur(); return; }
    if (state.selectedId != null) { selectFlowById(null); return; }
    return;
  }
  if (inInput || state.seqOpen) return;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const all = (!state.ended && state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
    const vis = computeVisibleFlows(all);
    if (!vis.length) return;
    e.preventDefault();
    const idx = vis.findIndex(f => f.id === state.selectedId);
    const nextIdx = idx < 0
      ? (e.key === "ArrowDown" ? 0 : vis.length - 1)
      : Math.max(0, Math.min(vis.length - 1, idx + (e.key === "ArrowDown" ? 1 : -1)));
    selectFlowById(vis[nextIdx].id);
    const row = document.querySelector(`#table-body tr[data-id="${vis[nextIdx].id}"]`);
    if (row) row.scrollIntoView({ block: "nearest" });
  }
});

function sameIdList(a, b) {
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function mergeLoadedSides(oldFlow, f) {
  if (!oldFlow || !oldFlow._bodyLoaded) return;
  if (f.request_body_spilled) {
    const reqKeys = [
      "request_body", "request_body_pretty", "request_body_kind", "request_form_rows",
      "request_hex_b64", "request_raw_len", "request_truncated", "request_expired",
      "request_encoding_error", "graphql_op"
    ];
    for (const k of reqKeys) {
      if (oldFlow[k] !== undefined) f[k] = oldFlow[k];
    }
    f.request_body_spilled = false;
  }
  if (f.response_body_spilled) {
    const resKeys = [
      "response_body", "response_body_pretty", "response_body_kind",
      "response_hex_b64", "response_raw_len", "response_truncated", "response_expired",
      "response_encoding_error", "response_image_data_url", "response_image_dims",
      "messages", "message_items", "messages_truncated"
    ];
    for (const k of resKeys) {
      if (oldFlow[k] !== undefined) f[k] = oldFlow[k];
    }
    f.response_body_spilled = false;
  }
  f._bodyLoaded = !f.request_body_spilled && !f.response_body_spilled;
}

function applyShareUpdate(prevData, next) {
  const prev = (prevData && Array.isArray(prevData.flows)) ? prevData : null;
  const prevIds = prev ? (Array.isArray(prev.ids) ? prev.ids : prev.flows.map(f => f.id)) : [];
  const nextIds = Array.isArray(next.ids) ? next.ids : (Array.isArray(next.flows) ? next.flows.map(f => f.id) : []);

  if (prev && next.incremental && (!next.flows || next.flows.length === 0)
      && sameIdList(prevIds, nextIds) && (next.omitted || 0) === (prev.omitted || 0)
      && !!next.redacted === !!prev.redacted) {
    if (next.rev != null) prev.rev = next.rev;
    if (next.expires != null) prev.expires = next.expires;
    return { data: prev, changed: false, needFullSync: false };
  }
  if (prev && !next.incremental && next.rev != null && next.rev === prev.rev
      && sameIdList(prevIds, nextIds) && (next.omitted || 0) === (prev.omitted || 0)
      && !!next.redacted === !!prev.redacted) {
    if (next.expires != null) prev.expires = next.expires;
    return { data: prev, changed: false, needFullSync: false };
  }

  let mergedFlows = [];
  let needFullSync = false;
  if (next.incremental && prev) {
    const map = new Map(prev.flows.map(f => [f.id, f]));
    for (const f of (next.flows || [])) {
      mergeLoadedSides(map.get(f.id), f);
      map.set(f.id, f);
    }
    if (Array.isArray(next.ids)) {
      needFullSync = next.ids.some(id => !map.has(id));
      mergedFlows = next.ids.map(id => map.get(id)).filter(Boolean);
    } else {
      mergedFlows = Array.from(map.values()).sort((a, b) => a.id - b.id);
    }
  } else {
    const prevMap = new Map(prev ? prev.flows.map(f => [f.id, f]) : []);
    const inFlows = Array.isArray(next.flows) ? next.flows : [];
    for (const f of inFlows) mergeLoadedSides(prevMap.get(f.id), f);
    if (Array.isArray(next.ids)) {
      const inMap = new Map(inFlows.map(f => [f.id, f]));
      mergedFlows = next.ids.map(id => inMap.get(id)).filter(Boolean);
    } else {
      mergedFlows = inFlows;
    }
  }

  const liveIds = new Set(mergedFlows.map(f => f.id));
  if (state.selectedId != null && !liveIds.has(state.selectedId)) state.selectedId = null;
  if (state.baselineId != null && !liveIds.has(state.baselineId)) state.baselineId = null;
  for (const k of Array.from(state.localPins.keys())) {
    if (!liveIds.has(k)) state.localPins.delete(k);
  }

  const outData = Object.assign({}, next, {
    ids: Array.isArray(next.ids) ? next.ids : mergedFlows.map(f => f.id),
    flows: mergedFlows
  });
  return { data: outData, changed: true, needFullSync };
}

function initTouchSheetGestures() {
  const modalBackdrop = document.getElementById("seq-modal");
  const modalBox = document.getElementById("seq-modal-box");
  const drawer = document.getElementById("facet-drawer");
  const isMobile = () => window.matchMedia && window.matchMedia("(max-width: 860px)").matches;
  const reducedMotion = () => window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const rubberband = (offset, dim) => {
    const c = 0.55;
    const d = Math.max(120, dim || 280);
    const abs = Math.abs(offset);
    return Math.sign(offset) * ((abs * d * c) / (d + abs * c));
  };
  const project = (velocity, decelRate) => (velocity / 1000) * decelRate / (1 - decelRate);

  const attachSheetDrag = (target, opts) => {
    if (!target) return;
    let active = null;
    target.addEventListener("pointerdown", (e) => {
      if (!isMobile() || (e.pointerType !== "touch" && e.pointerType !== "pen" && e.button !== 0)) return;
      if (opts.canStart && !opts.canStart(e)) return;
      active = {
        id: e.pointerId,
        startY: e.clientY,
        startX: e.clientX,
        lastY: e.clientY,
        lastT: e.timeStamp || Date.now(),
        vy: 0,
        dragging: false,
      };
      opts.element().style.transition = "none";
    });
    target.addEventListener("pointermove", (e) => {
      if (!active || e.pointerId !== active.id) return;
      const dx = e.clientX - active.startX;
      const dy = e.clientY - active.startY;
      if (!active.dragging) {
        if (Math.abs(dy) < 8 || Math.abs(dy) < Math.abs(dx)) return;
        if (opts.canDrag && !opts.canDrag(dy)) {
          active = null;
          return;
        }
        active.dragging = true;
      }
      const now = e.timeStamp || Date.now();
      const dt = Math.max(1, now - active.lastT);
      active.vy = ((e.clientY - active.lastY) / dt) * 1000;
      active.lastY = e.clientY;
      active.lastT = now;
      const el = opts.element();
      const dim = el.offsetHeight || 280;
      const offset = opts.mapOffset(dy, dim, rubberband);
      el.style.transform = `translate3d(0, ${offset.toFixed(1)}px, 0)`;
    });
    const finish = (e) => {
      if (!active || e.pointerId !== active.id) return;
      const wasDragging = active.dragging;
      const dy = e.clientY - active.startY;
      const vy = active.vy;
      active = null;
      const el = opts.element();
      if (!wasDragging) {
        el.style.transition = "";
        return;
      }
      const proj = project(vy, 0.998);
      if (opts.shouldDismiss(dy, dy + proj)) {
        el.style.transform = "";
        el.style.transition = "";
        opts.dismiss();
      } else {
        el.style.transition = reducedMotion() ? "none" : "transform 260ms cubic-bezier(0.22, 1, 0.36, 1)";
        el.style.transform = "translate3d(0, 0, 0)";
        window.setTimeout(() => {
          el.style.transform = "";
          el.style.transition = "";
        }, reducedMotion() ? 0 : 270);
      }
    };
    target.addEventListener("pointerup", finish);
    target.addEventListener("pointercancel", finish);
  };

  if (modalBox) {
    attachSheetDrag(modalBox, {
      element: () => modalBox,
      canStart: (e) => {
        if (!state.seqOpen) return false;
        const head = e.target && e.target.closest ? e.target.closest(".modal-head") : null;
        return Boolean(head && !e.target.closest("button, input, select, a"));
      },
      canDrag: (dy) => dy > 0 || modalBox.scrollTop <= 0,
      mapOffset: (dy, dim, rb) => (dy < 0 ? rb(dy, dim) : dy),
      shouldDismiss: (dy, projected) => dy > 72 || projected > 160,
      dismiss: () => {
        state.seqOpen = false;
        if (modalBackdrop) modalBackdrop.classList.remove("open");
      },
    });
  }

  if (drawer) {
    attachSheetDrag(drawer, {
      element: () => drawer,
      canStart: (e) => {
        if (!state.facetOpen) return false;
        return !(e.target && e.target.closest && e.target.closest("input, select, a"));
      },
      canDrag: (dy) => dy < 0 && drawer.scrollTop + drawer.clientHeight >= drawer.scrollHeight - 4,
      mapOffset: (dy, dim, rb) => (dy > 0 ? rb(dy, dim) : dy),
      shouldDismiss: (dy, projected) => dy < -56 || projected < -130,
      dismiss: () => {
        state.facetOpen = false;
        renderAll();
      },
    });
  }
}

initSplitter();
initTouchSheetGestures();
initHexWidthObserver();
renderAll();

if (LIVE) {
  let timer = null;
  const poll = async (forceFull) => {
    try {
      const sep = LIVE.includes("?") ? "&" : "?";
      const curRev = (!forceFull && state.data && state.data.rev) ? state.data.rev : 0;
      const url = curRev ? `${LIVE}${sep}since=${curRev}` : LIVE;
      const res = await fetch(url, { cache: "no-store" });
      if (res.status === 404 || res.status === 410) {
        if (!state.ended) {
          state.ended = true;
          renderAll();
        }
        clearInterval(timer);
        return;
      }
      if (!res.ok) return;
      const next = await res.json();
      const upd = applyShareUpdate(state.data, next);
      state.data = upd.data;
      if (upd.needFullSync && !forceFull) {
        await poll(true);
        return;
      }
      if (upd.changed) renderAll();
    } catch (_) {}
  };
  timer = setInterval(() => poll(false), 2000);
}
