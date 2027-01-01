function mermaidSafeId(host, idx) { return "P" + idx + "_" + String(host || "origin").replace(/[^a-zA-Z0-9]/g, "_").slice(0, 18); }
function mermaidEsc(s) { return String(s || "").replace(/["#;\r\n]/g, " ").trim(); }

function detectDependencies(flows) {
  const capped = flows.slice(-200);
  const produced = new Map();
  const addToken = (val, flow, source) => {
    const s = String(val ?? "").trim();
    if (s.length < 4 || s.length > 256 || /^(true|false|null|undefined|\d{1,2}|\[REDACTED\])$/i.test(s)) return;
    if (!produced.has(s)) produced.set(s, { flow, source });
  };

  const edges = [];
  const seenEdge = new Set();

  for (const f of capped) {
    const checkConsume = (val, via) => {
      const s = String(val ?? "").trim();
      const hit = produced.get(s);
      if (hit && hit.flow.id !== f.id) {
        const key = `${hit.flow.id}->${f.id}:${via}`;
        if (!seenEdge.has(key)) {
          seenEdge.add(key);
          edges.push({ from: hit.flow, to: f, via, source: hit.source });
        }
      }
    };

    for (const [qk, qv] of (f.query || [])) checkConsume(qv, `query.${qk}`);
    for (const [hk, hv] of (f.request_headers || [])) {
      const low = hk.toLowerCase();
      if (low === "authorization") checkConsume(hv.replace(/^Bearer\s+/i, "").trim(), "Authorization");
      else if (low === "cookie") {
        hv.split(";").forEach(seg => {
          const eq = seg.indexOf("=");
          if (eq > 0) checkConsume(seg.slice(eq + 1).trim(), `Cookie.${seg.slice(0, eq).trim()}`);
        });
      } else if (/token|key|session|csrf|id/i.test(low)) {
        checkConsume(hv, hk);
      }
    }
    for (const [fk, fv] of (f.request_form_rows || [])) checkConsume(fv, `form.${fk}`);
    if (f.request_body && f.request_body.trim().startsWith("{")) {
      try {
        const obj = JSON.parse(f.request_body);
        const walkReq = (o, pre) => {
          if (!o || typeof o !== "object") return;
          for (const [k, v] of Object.entries(o)) {
            if (typeof v === "string" || typeof v === "number") checkConsume(v, pre ? `${pre}.${k}` : k);
            else if (v && typeof v === "object" && !Array.isArray(v)) walkReq(v, k);
          }
        };
        walkReq(obj, "");
      } catch (_) {}
    }

    for (const [hk, hv] of (f.response_headers || [])) {
      const low = hk.toLowerCase();
      if (low === "set-cookie") {
        const first = hv.split(";")[0] || "";
        const eq = first.indexOf("=");
        if (eq > 0) addToken(first.slice(eq + 1).trim(), f, `Set-Cookie.${first.slice(0, eq).trim()}`);
      } else if (low === "location") {
        addToken(hv, f, "Location");
      }
    }
    if (f.response_body && f.response_body.trim().startsWith("{")) {
      try {
        const obj = JSON.parse(f.response_body);
        const walkRes = (o, depth) => {
          if (!o || typeof o !== "object" || depth > 3) return;
          for (const [k, v] of Object.entries(o)) {
            if ((typeof v === "string" || typeof v === "number") && /(^id$|_id$|Id$|token|Token|code|cursor|session|key)/i.test(k)) {
              addToken(v, f, `json.${k}`);
            } else if (v && typeof v === "object") {
              if (Array.isArray(v)) { if (v[0]) walkRes(v[0], depth + 1); }
              else walkRes(v, depth + 1);
            }
          }
        };
        walkRes(obj, 0);
      } catch (_) {}
    }
  }
  return edges;
}

function buildMermaidSequence(flows, includeRes, includeQuery) {
  const lines = ["sequenceDiagram", "  autonumber", "  participant Client"];
  const hostIds = new Map();
  flows.forEach(f => {
    const h = f.host || "origin";
    if (!hostIds.has(h)) {
      const pid = mermaidSafeId(h, hostIds.size + 1);
      hostIds.set(h, pid);
      lines.push(`  participant ${pid} as ${mermaidEsc(h)}`);
    }
  });
  for (const f of flows) {
    const pid = hostIds.get(f.host || "origin");
    let p = f.path || "/";
    if (!includeQuery) p = p.split("?")[0] || "/";
    const gql = graphqlDisplayLabel(f);
    const reqLbl = `${f.method} ${mermaidEsc(ellipsizeText(p, 56, "middle"))}${gql ? " [" + mermaidEsc(gql) + "]" : ""}`;
    lines.push(`  Client->>${pid}: #${f.id} ${reqLbl}`);
    if (includeRes) {
      const st = f.status == null ? (f.error ? "ERR" : "...") : String(f.status);
      lines.push(`  ${pid}-->>Client: ${st} (${mermaidEsc(f.elapsed || "—")})`);
    }
  }
  return lines.join("\n");
}

function buildMermaidFlowchart(flows, edges) {
  const lines = ["flowchart TD"];
  for (const f of flows) {
    const p = (f.path || "/").split("?")[0];
    const st = f.status == null ? (f.error ? "ERR" : "...") : String(f.status);
    lines.push(`  F${f.id}["#${f.id} ${mermaidEsc(f.method)} ${mermaidEsc(ellipsizeText((f.host || "") + p, 42, "middle"))} (${st})"]`);
  }
  if (edges.length) {
    for (const e of edges) {
      lines.push(`  F${e.from.id} -->|${mermaidEsc(e.via)}| F${e.to.id}`);
    }
  } else {
    for (let i = 1; i < Math.min(flows.length, 60); i++) {
      lines.push(`  F${flows[i - 1].id} -.-> F${flows[i].id}`);
    }
  }
  return lines.join("\n");
}

function currentVisibleFlows() {
  const all = (!state.ended && state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
  return computeVisibleFlows(all);
}

function openSequenceModal(visibleFlows) {
  if (!Array.isArray(visibleFlows)) visibleFlows = currentVisibleFlows();
  state.seqChecked = new Set(visibleFlows.map(f => f.id));
  state.seqOpen = true;
  renderSequenceModal(visibleFlows);
}

function closeSequenceModal() {
  state.seqOpen = false;
  document.getElementById("seq-modal").classList.remove("open");
}

function renderSequenceModal(visibleFlows) {
  const backdrop = document.getElementById("seq-modal");
  const box = document.getElementById("seq-modal-box");
  backdrop.classList.toggle("open", state.seqOpen);
  if (!state.seqOpen) return;
  if (!Array.isArray(visibleFlows)) visibleFlows = currentVisibleFlows();

  const checkedFlows = visibleFlows.filter(f => state.seqChecked.has(f.id));
  const previewFlows = checkedFlows.slice(-200);
  const cappedNotice = checkedFlows.length > 200
    ? `<div class="body-note">${esc(tr(`已勾选 ${checkedFlows.length} 条，预览仅展示最近 200 条；复制 Mermaid / Markdown 包含全部勾选流量。`, `${checkedFlows.length} checked; preview shows latest 200. Copying Mermaid / Markdown includes all checked flows.`))}</div>`
    : "";
  const edges = (state.seqTab === "dependency" || (state.seqTab === "mermaid" && state.seqMermaidKind === "flowchart"))
    ? detectDependencies(previewFlows)
    : [];

  const tabs = [
    ["waterfall", tr("瀑布图", "Waterfall")],
    ["sequence", tr("时序图", "Sequence")],
    ["dependency", tr("依赖图", "Dependency")],
    ["mermaid", tr("源码", "Mermaid")],
  ];

  const mermaidSrc = state.seqMermaidKind === "flowchart"
    ? buildMermaidFlowchart(checkedFlows, edges)
    : buildMermaidSequence(checkedFlows, state.seqIncludeRes, state.seqIncludeQuery);

  let previewBody = "";
  if (!checkedFlows.length) {
    previewBody = `<div class="empty-state">${esc(tr("请在左侧至少勾选一条流量", "Check at least one flow on the left"))}</div>`;
  } else if (state.seqTab === "waterfall") {
    const validStarts = previewFlows.map(f => f.started_ms).filter(Boolean);
    const minStart = validStarts.length ? Math.min(...validStarts) : 0;
    let maxEnd = minStart + 1;
    previewFlows.forEach((f, idx) => {
      const s = f.started_ms || (minStart + idx * 25);
      const dur = Math.max(2, Number(f.total_ms || 20));
      if (s + dur > maxEnd) maxEnd = s + dur;
    });
    const span = Math.max(1, maxEnd - minStart);
    previewBody = `<div class="timing-legend" style="padding:2px 4px 6px">`
      + `<span><i class="t-dot" style="background:var(--t-dns)"></i>DNS</span>`
      + `<span><i class="t-dot" style="background:var(--t-tcp)"></i>TCP</span>`
      + `<span><i class="t-dot" style="background:var(--t-tls)"></i>TLS</span>`
      + `<span><i class="t-dot" style="background:var(--t-wait)"></i>${esc(tr("等待", "Wait"))}</span>`
      + `<span><i class="t-dot" style="background:var(--t-dl)"></i>${esc(tr("下载", "Download"))}</span>`
      + `</div>` + previewFlows.map((f, idx) => {
        const s = f.started_ms || (minStart + idx * 25);
        const dur = Math.max(2, Number(f.total_ms || 15));
        const leftPct = Math.min(96, Math.max(0, ((s - minStart) / span) * 100));
        const widthPct = Math.max(1.2, Math.min(100 - leftPct, (dur / span) * 100));
        const ci = f.conn_info || {};
        const phases = [
          [ci.dns_ms, "var(--t-dns)"],
          [ci.tcp_ms, "var(--t-tcp)"],
          [ci.tls_ms, "var(--t-tls)"],
          [ci.wait_ms, "var(--t-wait)"],
          [ci.download_ms, "var(--t-dl)"],
        ].filter(([v]) => v != null && v > 0);
        const pSum = phases.reduce((a, [v]) => a + v, 0);
        const segHtml = pSum > 0
          ? phases.map(([v, col]) => `<span style="width:${(v / pSum) * 100}%;background:${col}"></span>`).join("")
          : `<span style="width:100%;background:var(--accent)"></span>`;
        const p = state.seqIncludeQuery ? (f.path || "/") : (f.path || "/").split("?")[0];
        return `<div class="wf-row" data-jump="${f.id}">`
          + `<span class="mono muted-cell" style="width:36px">#${f.id}</span>`
          + `<span class="m-badge mono m-${esc(f.method)}">${esc(f.method)}</span>`
          + `<span class="mono" style="width:220px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" title="${esc(f.url || "")}">${esc(ellipsizeText((f.host || "") + p, 34, "middle"))}</span>`
          + `<div class="wf-track"><div class="wf-bar" style="left:${leftPct.toFixed(2)}%;width:${widthPct.toFixed(2)}%">${segHtml}</div></div>`
          + `<span class="mono ${isSlow(f) ? "slow" : "muted-cell"}" style="width:68px;text-align:right">${esc(f.elapsed || "—")}</span>`
          + `</div>`;
      }).join("");
  } else if (state.seqTab === "sequence") {
    const baseMs = (previewFlows[0] && previewFlows[0].started_ms) || 0;
    previewBody = previewFlows.map(f => {
      const off = (baseMs && f.started_ms) ? `+${Math.max(0, f.started_ms - baseMs)} ms` : (f.started || "");
      const p = state.seqIncludeQuery ? (f.path || "/") : (f.path || "/").split("?")[0];
      const st = f.status == null ? (f.error ? "ERR" : "…") : String(f.status);
      return `<div class="seq-step-row" data-jump="${f.id}">`
        + `<span class="mono muted-cell" style="width:72px">${esc(off)}</span>`
        + `<span class="mono muted-cell">#${f.id}</span>`
        + `<span class="m-badge mono m-${esc(f.method)}">${esc(f.method)}</span>`
        + `<span class="mono" style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">Client → <b>${esc(f.host || "origin")}</b>${esc(ellipsizeText(p, 48, "middle"))}</span>`
        + (state.seqIncludeRes ? `<span class="${statusBadgeClass(f)} mono">${esc(st)}</span><span class="mono muted-cell">${esc(f.elapsed || "—")}</span>` : "")
        + `</div>`;
    }).join("");
  } else if (state.seqTab === "dependency") {
    if (edges.length) {
      previewBody = edges.map(e =>
        `<div class="dep-card" data-jump="${e.to.id}">`
        + `<span class="mono">#${e.from.id} ${esc(e.from.host || "")}${esc(ellipsizeText((e.from.path || "").split("?")[0], 24, "tail"))}</span>`
        + `<span class="rule-badge mono">${esc(e.source)} → ${esc(e.via)}</span>`
        + `<span class="mono">▶ #${e.to.id} <b>${esc(e.to.method)}</b> ${esc(e.to.host || "")}${esc(ellipsizeText((e.to.path || "").split("?")[0], 24, "tail"))}</span>`
        + `</div>`
      ).join("");
    } else {
      const byHost = new Map();
      previewFlows.forEach(f => { const h = f.host || "origin"; byHost.set(h, (byHost.get(h) || []).concat(f)); });
      previewBody = `<div class="muted-cell" style="font-size:12px;padding:4px">${esc(tr("未检测到跨请求显式 Token/ID 传递，按源站调用链聚合：", "No explicit cross-flow token/ID edges detected; grouped by host call chain:"))}</div>`
        + Array.from(byHost.entries()).map(([h, list]) =>
          `<div class="dep-card" data-jump="${list[0].id}"><b class="mono">${esc(h)}</b><span class="count-badge mono">${list.length}</span><span class="mono muted-cell" style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${list.map(x => "#" + x.id + " " + x.method).join(" → ")}</span></div>`
        ).join("");
    }
  } else {
    previewBody = `<div class="card"><div class="code-viewer expanded mono">${renderCodeLines(mermaidSrc, "").html}</div></div>`;
  }

  box.innerHTML = `<div class="modal-head">`
    + `<div style="display:flex;align-items:center;gap:10px">`
    + `<b style="font-size:14px">${esc(tr("生成时序图", "Sequence & Dependency Diagram"))}</b>`
    + `<div class="seg-group">` + tabs.map(([k, lbl]) => `<button class="seg-btn${state.seqTab === k ? " active" : ""}" data-seq-tab="${k}" type="button">${esc(lbl)}</button>`).join("") + `</div>`
    + `</div>`
    + `<div style="display:flex;align-items:center;gap:6px">`
    + `<button class="mini-btn" id="copy-mermaid-btn" type="button">${esc(tr("复制 Mermaid", "Copy Mermaid"))}</button>`
    + `<button class="mini-btn" id="copy-md-btn" type="button">${esc(tr("复制 Markdown", "Copy Markdown"))}</button>`
    + `<button class="mini-btn" id="close-seq-btn" type="button">✕</button>`
    + `</div></div>`
    + `<div class="modal-sub">`
    + `<div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap">`
    + `<button class="mini-btn" id="seq-all-btn" type="button">${esc(tr("全选", "All"))}</button>`
    + `<button class="mini-btn" id="seq-none-btn" type="button">${esc(tr("全不选", "None"))}</button>`
    + `<button class="mini-btn" id="seq-inv-btn" type="button">${esc(tr("反选", "Invert"))}</button>`
    + `<span class="muted-cell mono">${checkedFlows.length} / ${visibleFlows.length}</span>`
    + `</div>`
    + `<div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap">`
    + (state.seqTab === "mermaid" ? `<div class="seg-group"><button class="seg-btn${state.seqMermaidKind === "sequence" ? " active" : ""}" data-mk="sequence" type="button">sequenceDiagram</button><button class="seg-btn${state.seqMermaidKind === "flowchart" ? " active" : ""}" data-mk="flowchart" type="button">flowchart TD</button></div>` : "")
    + `<label style="display:inline-flex;align-items:center;gap:4px;cursor:pointer"><input type="checkbox" id="seq-inc-res" ${state.seqIncludeRes ? "checked" : ""}> ${esc(tr("含响应", "Responses"))}</label>`
    + `<label style="display:inline-flex;align-items:center;gap:4px;cursor:pointer"><input type="checkbox" id="seq-inc-q" ${state.seqIncludeQuery ? "checked" : ""}> ${esc(tr("含查询参数", "Query params"))}</label>`
    + `</div></div>`
    + cappedNotice
    + `<div class="modal-body">`
    + `<div class="seq-pick-list">` + visibleFlows.map(f =>
      `<label class="seq-pick-item"><input type="checkbox" data-seq-id="${f.id}" ${state.seqChecked.has(f.id) ? "checked" : ""}><span class="mono muted-cell">#${f.id}</span><span class="m-badge mono m-${esc(f.method)}">${esc(f.method)}</span><span class="mono" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(ellipsizeText((f.path || "/").split("?")[0], 20, "tail"))}</span></label>`
    ).join("") + `</div>`
    + `<div class="seq-preview">${previewBody}</div>`
    + `</div>`;

  box.querySelector("#close-seq-btn").onclick = closeSequenceModal;
  box.querySelector("#copy-mermaid-btn").onclick = function() { copyRawText(mermaidSrc, this); };
  box.querySelector("#copy-md-btn").onclick = function() { copyRawText("```mermaid\n" + mermaidSrc + "\n```", this); };
  box.querySelector("#seq-all-btn").onclick = () => { visibleFlows.forEach(f => state.seqChecked.add(f.id)); renderSequenceModal(visibleFlows); };
  box.querySelector("#seq-none-btn").onclick = () => { state.seqChecked.clear(); renderSequenceModal(visibleFlows); };
  box.querySelector("#seq-inv-btn").onclick = () => {
    visibleFlows.forEach(f => { if (state.seqChecked.has(f.id)) state.seqChecked.delete(f.id); else state.seqChecked.add(f.id); });
    renderSequenceModal(visibleFlows);
  };
  box.querySelector("#seq-inc-res").onchange = (e) => { state.seqIncludeRes = e.target.checked; renderSequenceModal(visibleFlows); };
  box.querySelector("#seq-inc-q").onchange = (e) => { state.seqIncludeQuery = e.target.checked; renderSequenceModal(visibleFlows); };
  box.querySelectorAll("[data-seq-tab]").forEach(btn => {
    btn.onclick = () => { state.seqTab = btn.dataset.seqTab; renderSequenceModal(visibleFlows); };
  });
  box.querySelectorAll("[data-mk]").forEach(btn => {
    btn.onclick = () => { state.seqMermaidKind = btn.dataset.mk; renderSequenceModal(visibleFlows); };
  });
  box.querySelectorAll("[data-seq-id]").forEach(cb => {
    cb.onchange = () => {
      const id = Number(cb.dataset.seqId);
      if (cb.checked) state.seqChecked.add(id); else state.seqChecked.delete(id);
      renderSequenceModal(visibleFlows);
    };
  });
  box.querySelectorAll("[data-jump]").forEach(row => {
    row.onclick = () => {
      const id = Number(row.dataset.jump);
      closeSequenceModal();
      selectFlowById(id);
    };
  });
}

function b64ToBytes(b64) {
  if (!b64) return new Uint8Array(0);
  try {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch (_) {
    return new Uint8Array(0);
  }
}

function formatHexDump(b64, cols) {
  const bytes = b64ToBytes(b64);
  if (!bytes.length) return { html: "", cleanHex: "" };
  const perLine = cols === 32 ? 32 : 16;
  const linesHtml = [];
  let rowIdx = 0;
  for (let off = 0; off < bytes.length; off += perLine) {
    const slice = bytes.subarray(off, Math.min(bytes.length, off + perLine));
    const hexParts = [];
    let ascii = "";
    for (let i = 0; i < perLine; i++) {
      if (i === 16 && perLine === 32) hexParts.push("");
      if (i < slice.length) {
        const h = slice[i].toString(16).padStart(2, "0");
        hexParts.push(h);
        ascii += (slice[i] >= 0x20 && slice[i] <= 0x7e) ? String.fromCharCode(slice[i]) : ".";
      } else {
        hexParts.push("  ");
      }
    }
    rowIdx++;
    const ln = String(rowIdx).padStart(4, "0");
    linesHtml.push(`<div class="code-line"><span class="ln">${ln}</span><span class="lc">${esc(hexParts.join(" "))}  ${esc(ascii)}</span></div>`);
  }
  const cleanLines = [];
  for (let off = 0; off < bytes.length; off += 16) {
    const slice = bytes.subarray(off, Math.min(bytes.length, off + 16));
    const row = [];
    for (let i = 0; i < slice.length; i++) row.push(slice[i].toString(16).padStart(2, "0"));
    cleanLines.push(row.join(" "));
  }
  return { html: linesHtml.join(""), cleanHex: cleanLines.join("\n") };
}

function highlightEscaped(line, needleLower) {
  if (!needleLower) return esc(line);
  const low = line.toLowerCase();
  let out = "";
  let pos = 0;
  while (pos < line.length) {
    const idx = low.indexOf(needleLower, pos);
    if (idx < 0) { out += esc(line.slice(pos)); break; }
    out += esc(line.slice(pos, idx));
    out += `<mark class="hl">${esc(line.slice(idx, idx + needleLower.length))}</mark>`;
    pos = idx + needleLower.length;
  }
  return out;
}

function renderCodeLines(text, query) {
  const raw = String(text ?? "");
  const lines = raw.split("\n");
  const q = String(query || "").trim().toLowerCase();
  if (!q) {
    const html = lines.map((line, i) =>
      `<div class="code-line"><span class="ln">${String(i + 1).padStart(4, "0")}</span><span class="lc">${esc(line)}</span></div>`
    ).join("");
    return { hits: 0, html };
  }
  let hits = 0;
  const matched = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const low = line.toLowerCase();
    let pos = 0, c = 0;
    while ((pos = low.indexOf(q, pos)) >= 0) { c++; pos += q.length; }
    if (c > 0) {
      hits += c;
      matched.push(`<div class="code-line"><span class="ln">[L${i + 1}]</span><span class="lc">${highlightEscaped(line, q)}</span></div>`);
    }
  }
  const html = matched.length
    ? matched.join("")
    : `<div style="padding:10px 12px;color:var(--fg-muted)">${esc(tr("无匹配行", "No matching lines"))}</div>`;
  return { hits, html };
}

function renderSafeMarkdown(md) {
  const lines = String(md || "").replace(/\r\n/g, "\n").split("\n");
  let out = "";
  let inCode = false;
  let codeBuf = [];
  const fmtInline = (s) => {
    let e = esc(s);
    e = e.replace(/`([^`]+)`/g, "<code>$1</code>");
    e = e.replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
    e = e.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>');
    return e;
  };
  for (const line of lines) {
    if (line.trim().startsWith("```")) {
      if (inCode) { out += `<pre class="mono">${esc(codeBuf.join("\n"))}</pre>`; codeBuf = []; inCode = false; }
      else inCode = true;
      continue;
    }
    if (inCode) { codeBuf.push(line); continue; }
    if (/^###\s+/.test(line)) out += `<h3>${fmtInline(line.replace(/^###\s+/, ""))}</h3>`;
    else if (/^##\s+/.test(line)) out += `<h2>${fmtInline(line.replace(/^##\s+/, ""))}</h2>`;
    else if (/^#\s+/.test(line)) out += `<h1>${fmtInline(line.replace(/^#\s+/, ""))}</h1>`;
    else if (/^[-*]\s+/.test(line)) out += `<div>• ${fmtInline(line.replace(/^[-*]\s+/, ""))}</div>`;
    else if (!line.trim()) out += `<div style="height:6px"></div>`;
    else out += `<div>${fmtInline(line)}</div>`;
  }
  if (inCode && codeBuf.length) out += `<pre class="mono">${esc(codeBuf.join("\n"))}</pre>`;
  return out;
}

function flowCanonicalSnapshot(flow) {
  const lines = [`${flow.method || "GET"} ${flow.url || flow.path || "/"}`];
  const reqH = (flow.request_headers || []).slice().sort((a, b) => a[0].toLowerCase().localeCompare(b[0].toLowerCase()));
  reqH.forEach(([k, v]) => lines.push(`${k}: ${v}`));
  if (flow.request_body_pretty || flow.request_body) {
    lines.push("", "--- request body ---");
    String(flow.request_body_pretty || flow.request_body).split("\n").forEach(l => lines.push(l));
  }
  lines.push("", `HTTP ${flow.status != null ? flow.status : (flow.error ? "ERR" : "—")}`);
  const resH = (flow.response_headers || []).slice().sort((a, b) => a[0].toLowerCase().localeCompare(b[0].toLowerCase()));
  resH.forEach(([k, v]) => lines.push(`${k}: ${v}`));
  if (flow.response_body_pretty || flow.response_body) {
    lines.push("", "--- response body ---");
    String(flow.response_body_pretty || flow.response_body).split("\n").forEach(l => lines.push(l));
  }
  return lines;
}

function computeLineDiff(a, b) {
  const maxLines = 400;
  const left = a.slice(0, maxLines);
  const right = b.slice(0, maxLines);
  const n = left.length, m = right.length;
  const dp = Array.from({ length: n + 1 }, () => new Uint16Array(m + 1));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = left[i] === right[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const out = [];
  let i = 0, j = 0;
  while (i < n && j < m) {
    if (left[i] === right[j]) { out.push({ kind: "ctx", text: left[i] }); i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) { out.push({ kind: "del", text: left[i++] }); }
    else { out.push({ kind: "add", text: right[j++] }); }
  }
  while (i < n) out.push({ kind: "del", text: left[i++] });
  while (j < m) out.push({ kind: "add", text: right[j++] });
  return out;
}
async function ensureFlowBody(flow) {
  if (!LIVE || !flow || flow._bodyLoading || flow._bodyLoaded) return;
  if (!flow.request_body_spilled && !flow.response_body_spilled) return;
  flow._bodyLoading = true;
  try {
    const base = LIVE.replace(/\/flows\.json.*$/, "");
    const res = await fetch(`${base}/flows/${flow.id}.json`, { cache: "no-store" });
    if (res.ok) {
      const b = await res.json();
      const keys = [
        "request_body", "request_body_pretty", "request_body_kind", "request_form_rows",
        "request_hex_b64", "request_raw_len", "request_truncated", "request_expired", "request_encoding_error",
        "response_body", "response_body_pretty", "response_body_kind",
        "response_hex_b64", "response_raw_len", "response_truncated", "response_expired", "response_encoding_error",
        "response_image_data_url", "response_image_dims",
        "graphql_op", "messages", "message_items", "messages_truncated"
      ];
      for (const k of keys) {
        if (b[k] !== undefined) flow[k] = b[k];
      }
      flow.request_body_spilled = false;
      flow.response_body_spilled = false;
      flow._bodyLoaded = true;
      renderAll();
    }
  } catch (_) {
  } finally {
    flow._bodyLoading = false;
  }
}

function downloadResponseBody(flow) {
  let blob = null;
  let ext = "bin";
  const kind = flow.response_body_kind || "text";
  if (flow.response_image_data_url && flow.response_image_data_url.startsWith("data:")) {
    const comma = flow.response_image_data_url.indexOf(",");
    if (comma > 0) {
      const meta = flow.response_image_data_url.slice(5, comma);
      const mime = meta.split(";")[0] || "application/octet-stream";
      const bytes = b64ToBytes(flow.response_image_data_url.slice(comma + 1));
      blob = new Blob([bytes], { type: mime });
      const sub = (mime.split("/")[1] || "bin").replace("jpeg", "jpg").replace("x-icon", "ico");
      ext = sub.replace(/[^a-z0-9]/gi, "") || "img";
    }
  }
  if (!blob && flow.response_body) {
    const extMap = { json: "json", graphql: "graphql", html: "html", xml: "xml", markdown: "md", text: "txt" };
    ext = extMap[kind] || "txt";
    blob = new Blob([flow.response_body], { type: "text/plain;charset=utf-8" });
  }
  if (!blob && flow.response_hex_b64) {
    blob = new Blob([b64ToBytes(flow.response_hex_b64)], { type: "application/octet-stream" });
    ext = "bin";
  }
  if (!blob) return;
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `flow-${flow.id}.${ext}`;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function openDetailMoreMenu(flow, anchorBtn) {
  closeAllMenus();
  const menu = document.getElementById("more-menu");
  const hasJson = !!sampleJsonForTypes(flow);
  const reqCopy = state.pretty && flow.request_body_pretty ? flow.request_body_pretty : (flow.request_body || "");
  const resCopy = state.pretty && flow.response_body_pretty ? flow.response_body_pretty : (flow.response_body || "");
  const canDl = !!(flow.response_image_data_url || flow.response_body || flow.response_hex_b64);
  const pinned = isPinned(flow);
  const isBase = state.baselineId === flow.id;

  const items = [
    { lbl: tr("复制 URL", "Copy URL"), fn: () => copyRawText(flow.url || flow.path || "") },
    { lbl: tr("复制 cURL", "Copy cURL"), fn: () => copyRawText(buildCurl(flow)) },
    { lbl: tr("复制 fetch", "Copy fetch"), fn: () => copyRawText(buildFetch(flow)) },
    { lbl: tr("复制 Python requests", "Copy Python requests"), fn: () => copyRawText(buildPythonRequests(flow)) },
    { lbl: tr("复制 Rust reqwest", "Copy Rust reqwest"), fn: () => copyRawText(buildRustReqwest(flow)) },
    { lbl: tr("复制 Go net/http", "Copy Go net/http"), fn: () => copyRawText(buildGoHttp(flow)) },
    { lbl: tr("复制 TS 类型", "Copy TS interface"), dis: !hasJson, fn: () => copyRawText(buildTsInterface(flow)) },
    { lbl: tr("复制 Rust 结构体", "Copy Rust struct"), dis: !hasJson, fn: () => copyRawText(buildRustStruct(flow)) },
    { sep: true },
    { lbl: tr("复制请求正文", "Copy request body"), dis: !reqCopy, fn: () => copyRawText(reqCopy) },
    { lbl: tr("复制响应正文", "Copy response body"), dis: !resCopy, fn: () => copyRawText(resCopy) },
    { lbl: tr("另存响应正文", "Download response"), dis: !canDl, fn: () => downloadResponseBody(flow) },
    { sep: true },
    { lbl: tr("只看此域名", "Only this host"), dis: !flow.host, fn: () => onlyHostFilter(flow.host) },
    { lbl: tr("屏蔽此域名", "Mute this host"), dis: !flow.host, fn: () => togglePrefixOrToken("mute:", flow.host) },
    { lbl: pinned ? tr("取消星标", "Unstar") : tr("星标", "Star"), fn: () => togglePin(flow) },
    { lbl: isBase ? tr("取消基准", "Clear baseline") : tr("设为基准", "Set as baseline"), fn: () => { state.baselineId = isBase ? null : flow.id; if (state.baselineId != null) ensureFlowBody(flow); renderAll(); } },
    { lbl: state.pretty ? tr("切换原文", "Switch to Raw") : tr("切换美化", "Switch to Pretty"), fn: () => { state.pretty = !state.pretty; renderAll(); } },
  ];

  menu.innerHTML = items.map((it, i) => it.sep
    ? `<div class="menu-sep"></div>`
    : `<button class="menu-item" data-mi="${i}" type="button" ${it.dis ? "disabled" : ""}><span>${esc(it.lbl)}</span></button>`
  ).join("");

  menu.querySelectorAll("button[data-mi]").forEach(btn => {
    btn.onclick = () => {
      const it = items[Number(btn.dataset.mi)];
      closeAllMenus();
      if (it && !it.dis && it.fn) it.fn();
    };
  });

  const rect = anchorBtn.getBoundingClientRect();
  positionMenu(menu, rect.right - 200, rect.bottom + 4);
}

function formatHeadersForCard(rows, pretty, splitCookie) {
  const src = Array.isArray(rows) ? rows.slice() : [];
  if (pretty) {
    src.sort((a, b) => String(a[0]).toLowerCase().localeCompare(String(b[0]).toLowerCase()));
  }
  if (!pretty || !splitCookie) return src;
  const out = [];
  for (const [k, v] of src) {
    if (String(k).toLowerCase() === "cookie") {
      const parts = String(v || "").split(";").map(s => s.trim()).filter(Boolean);
      if (parts.length > 1) {
        for (const p of parts) {
          const eq = p.indexOf("=");
          if (eq > 0) out.push([`Cookie · ${p.slice(0, eq).trim()}`, p.slice(eq + 1).trim()]);
          else out.push(["Cookie", p]);
        }
        continue;
      }
    }
    out.push([k, v]);
  }
  return out;
}

function createKvCard(foldKey, title, displayRows, rawCopyText) {
  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");
  const head = document.createElement("div");
  head.className = "card-head";
  head.innerHTML = `<div class="card-title-wrap"><span class="card-arrow">▾</span><span class="card-title">${esc(title)}</span><span class="count-badge mono">${displayRows.length}</span></div>`
    + `<div class="card-actions"><button class="mini-btn" data-act="copy" type="button">${esc(tr("复制", "Copy"))}</button></div>`;
  head.onclick = (e) => {
    if (e.target.closest("button")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  head.querySelector('[data-act="copy"]').onclick = (e) => {
    e.stopPropagation();
    copyRawText(rawCopyText, e.currentTarget);
  };
  const body = document.createElement("div");
  body.className = "card-body mono";
  body.innerHTML = displayRows.map(([k, v]) => {
    const hint = annotateValue(v);
    const hintHtml = hint ? `<div class="kv-hint mono">${esc(hint)}</div>` : "";
    return `<div class="kv-row"><div class="kv-key">${esc(k)}</div><div class="kv-val">${esc(v)}${hintHtml}</div></div>`;
  }).join("");
  card.appendChild(head);
  card.appendChild(body);
  return card;
}

function createBodyCard(side, flow) {
  const isRes = side === "res";
  const foldKey = isRes ? "res_body" : "req_body";
  const rawText = isRes ? (flow.response_body || "") : (flow.request_body || "");
  const prettyText = isRes ? (flow.response_body_pretty || "") : (flow.request_body_pretty || "");
  const kind = (isRes ? flow.response_body_kind : flow.request_body_kind) || "text";
  const formRows = !isRes ? (flow.request_form_rows || []) : [];
  const imgUrl = isRes ? (flow.response_image_data_url || "") : "";
  const imgDims = isRes ? flow.response_image_dims : null;
  const hexB64 = isRes ? (flow.response_hex_b64 || "") : (flow.request_hex_b64 || "");
  const spilled = isRes ? !!flow.response_body_spilled : !!flow.request_body_spilled;
  const truncated = isRes ? !!flow.response_truncated : !!flow.request_truncated;
  const expired = isRes ? flow.response_expired : flow.request_expired;
  const encErr = isRes ? (flow.response_encoding_error || "") : (flow.request_encoding_error || "");
  const rawLen = Number((isRes ? flow.response_raw_len : flow.request_raw_len) || (isRes ? flow.response_bytes : flow.request_bytes) || 0);

  if (!rawText && !prettyText && !formRows.length && !imgUrl && !hexB64 && !spilled && !truncated && expired == null && !encErr) {
    return null;
  }

  const canPreview = (kind === "html" || kind === "markdown") && !!rawText;
  const previewOn = canPreview && (isRes ? state.resPreview : state.reqPreview);
  const expanded = isRes ? state.resExpanded : state.reqExpanded;
  const title = isRes ? tr("响应正文", "Response Body") : tr("请求正文", "Request Body");
  const kindBadge = kind.toUpperCase() + (rawLen ? ` · ${formatBytes(rawLen)}` : "");

  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");
  const head = document.createElement("div");
  head.className = "card-head";

  const searchValInit = isRes ? state.resBodySearch : state.reqBodySearch;
  head.innerHTML = `<div class="card-title-wrap">`
    + `<span class="card-arrow">▾</span>`
    + `<span class="card-title">${esc(title)}</span>`
    + `<span class="count-badge mono">${esc(kindBadge)}</span>`
    + `<span class="count-badge mono" data-role="hits" style="display:none"></span>`
    + `</div>`
    + `<div class="card-actions">`
    + `<input class="mini-input" data-role="search" type="text" value="${esc(searchValInit)}" placeholder="${esc(tr("正文内搜索…", "Search body…"))}" autocomplete="off" spellcheck="false">`
    + (canPreview ? `<button class="mini-btn${previewOn ? " active" : ""}" data-act="preview" type="button">${esc(tr("预览", "Preview"))}</button>` : "")
    + `<button class="mini-btn${expanded ? " active" : ""}" data-act="expand" type="button">${esc(expanded ? tr("收起高度", "Compact") : tr("展开高度", "Expand"))}</button>`
    + `<button class="mini-btn${state.pretty ? " active" : ""}" data-act="pretty" type="button">${esc(state.pretty ? tr("美化", "Pretty") : tr("原文", "Raw"))}</button>`
    + `<button class="mini-btn" data-act="copy" type="button">${esc(tr("复制", "Copy"))}</button>`
    + (isRes && (imgUrl || rawText || hexB64) ? `<button class="mini-btn" data-act="dl" type="button">${esc(tr("另存", "Save"))}</button>` : "")
    + `</div>`;

  const bodyEl = document.createElement("div");
  bodyEl.className = "card-body";
  let currentCopyPayload = "";

  const renderInner = () => {
    const q = (isRes ? state.resBodySearch : state.reqBodySearch).trim();
    const hitsBadge = head.querySelector('[data-role="hits"]');
    let notesHtml = "";

    if (spilled) {
      bodyEl.innerHTML = `<div class="body-note">${esc(LIVE ? tr("正在按需加载大体积正文…", "Loading spilled body…") : tr("大体积正文未内联", "Large body omitted"))}</div>`;
      hitsBadge.style.display = "none";
      currentCopyPayload = "";
      return;
    }
    if (expired != null) {
      notesHtml += `<div class="body-note">${esc(tr(`大体积正文（${formatBytes(expired)}）已从溢出缓冲区回收`, `Large body (${formatBytes(expired)}) reclaimed from spill ring`))}</div>`;
    }
    if (encErr) {
      notesHtml += `<div class="body-note">${esc(tr(`解压失败，按原文展示：${encErr}`, `Decompression failed, showing raw: ${encErr}`))}</div>`;
    }
    if (truncated) {
      notesHtml += `<div class="body-note">${esc(tr(`正文超过记录上限已截断（总计 ${formatBytes(rawLen)}）`, `Body truncated at capture cap (${formatBytes(rawLen)} total)`))}</div>`;
    }

    const showPrettyImage = isRes && state.pretty && !!imgUrl && !previewOn;
    if (showPrettyImage) {
      hitsBadge.style.display = "none";
      const dimStr = Array.isArray(imgDims) ? `${imgDims[0]} × ${imgDims[1]} px · ` : "";
      currentCopyPayload = imgUrl;
      bodyEl.innerHTML = notesHtml
        + `<div class="img-preview-wrap">`
        + `<div class="img-checker"><img src="${esc(imgUrl)}" alt="response image"></div>`
        + `<div class="muted-cell mono" style="font-size:11px">${esc(dimStr + formatBytes(rawLen))}</div>`
        + `</div>`;
      return;
    }

    if (previewOn && kind === "html") {
      hitsBadge.style.display = "none";
      currentCopyPayload = rawText;
      bodyEl.innerHTML = notesHtml + `<iframe class="html-preview-frame" sandbox="" referrerpolicy="no-referrer" srcdoc="${esc(rawText)}"></iframe>`;
      return;
    }
    if (previewOn && kind === "markdown") {
      hitsBadge.style.display = "none";
      currentCopyPayload = rawText;
      bodyEl.innerHTML = notesHtml + `<div class="md-preview">${renderSafeMarkdown(rawText)}</div>`;
      return;
    }

    if (!isRes && state.pretty && formRows.length > 0) {
      const qLow = q.toLowerCase();
      const filteredRows = qLow ? formRows.filter(([k, v]) => k.toLowerCase().includes(qLow) || v.toLowerCase().includes(qLow)) : formRows;
      if (qLow) {
        hitsBadge.style.display = "inline-flex";
        hitsBadge.textContent = tr(`${filteredRows.length} 项命中`, `${filteredRows.length} hits`);
      } else {
        hitsBadge.style.display = "none";
      }
      currentCopyPayload = rawText || formRows.map(([k, v]) => `${k}=${v}`).join("&");
      bodyEl.innerHTML = notesHtml + `<div class="mono">` + (filteredRows.length
        ? filteredRows.map(([k, v]) => {
            const hint = annotateValue(v);
            return `<div class="kv-row"><div class="kv-key">${highlightEscaped(k, qLow)}</div><div class="kv-val">${highlightEscaped(v, qLow)}${hint ? `<div class="kv-hint mono">${esc(hint)}</div>` : ""}</div></div>`;
          }).join("")
        : `<div style="padding:10px 12px;color:var(--fg-muted)">${esc(tr("无匹配表单项", "No matching fields"))}</div>`
      ) + `</div>`;
      return;
    }

    const useHex = !!hexB64 && (kind === "binary" || (!state.pretty && ["image", "protobuf", "msgpack"].includes(kind)));
    if (useHex) {
      if (rawLen > 4096) {
        notesHtml += `<div class="body-note">${esc(tr(`十六进制只画前 4096 字节（共 ${formatBytes(rawLen)}）`, `Hex view shows first 4096 bytes (${formatBytes(rawLen)} total)`))}</div>`;
      }
      const hexRes = formatHexDump(hexB64, state.hexCols);
      currentCopyPayload = hexRes.cleanHex;
      if (q) {
        const codeRes = renderCodeLines(hexRes.cleanHex, q);
        hitsBadge.style.display = "inline-flex";
        hitsBadge.textContent = tr(`${codeRes.hits} 处命中`, `${codeRes.hits} hits`);
        bodyEl.innerHTML = notesHtml + `<div class="code-viewer hex-dump mono${expanded ? " expanded" : ""}">${codeRes.html}</div>`;
      } else {
        hitsBadge.style.display = "none";
        bodyEl.innerHTML = notesHtml + `<div class="code-viewer hex-dump mono${expanded ? " expanded" : ""}">${hexRes.html}</div>`;
      }
      return;
    }

    const shownText = (state.pretty && prettyText) ? prettyText : (rawText || prettyText);
    currentCopyPayload = shownText;
    if (!shownText) {
      hitsBadge.style.display = "none";
      bodyEl.innerHTML = notesHtml;
      return;
    }
    const codeRes = renderCodeLines(shownText, q);
    if (q) {
      hitsBadge.style.display = "inline-flex";
      hitsBadge.textContent = tr(`${codeRes.hits} 处命中`, `${codeRes.hits} hits`);
    } else {
      hitsBadge.style.display = "none";
    }
    bodyEl.innerHTML = notesHtml + `<div class="code-viewer mono${expanded ? " expanded" : ""}">${codeRes.html}</div>`;
  };

  renderInner();

  head.onclick = (e) => {
    if (e.target.closest("button") || e.target.closest("input")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  const searchInput = head.querySelector('[data-role="search"]');
  searchInput.onclick = (e) => e.stopPropagation();
  searchInput.oninput = () => {
    if (isRes) state.resBodySearch = searchInput.value;
    else state.reqBodySearch = searchInput.value;
    renderInner();
  };
  const prevBtn = head.querySelector('[data-act="preview"]');
  if (prevBtn) {
    prevBtn.onclick = (e) => {
      e.stopPropagation();
      if (isRes) state.resPreview = !state.resPreview;
      else state.reqPreview = !state.reqPreview;
      renderAll();
    };
  }
  head.querySelector('[data-act="expand"]').onclick = (e) => {
    e.stopPropagation();
    if (isRes) state.resExpanded = !state.resExpanded;
    else state.reqExpanded = !state.reqExpanded;
    renderAll();
  };
  head.querySelector('[data-act="pretty"]').onclick = (e) => {
    e.stopPropagation();
    state.pretty = !state.pretty;
    renderAll();
  };
  head.querySelector('[data-act="copy"]').onclick = (e) => {
    e.stopPropagation();
    copyRawText(currentCopyPayload, e.currentTarget);
  };
  const dlBtn = head.querySelector('[data-act="dl"]');
  if (dlBtn) {
    dlBtn.onclick = (e) => {
      e.stopPropagation();
      downloadResponseBody(flow);
    };
  }

  card.appendChild(head);
  card.appendChild(bodyEl);
  return card;
}
