function closeAllMenus() {
  document.querySelectorAll(".pop-menu.open").forEach(el => el.classList.remove("open"));
}

function positionMenu(menuEl, x, y) {
  menuEl.style.left = "0px";
  menuEl.style.top = "0px";
  menuEl.classList.add("open");
  const rect = menuEl.getBoundingClientRect();
  const maxX = Math.max(8, window.innerWidth - rect.width - 8);
  const maxY = Math.max(8, window.innerHeight - rect.height - 8);
  menuEl.style.left = Math.max(8, Math.min(x, maxX)) + "px";
  menuEl.style.top = Math.max(8, Math.min(y, maxY)) + "px";
}

function selectFlowById(id) {
  state.selectedId = id;
  try {
    if (id == null) {
      if (location.hash.startsWith("#flow=")) history.replaceState(null, "", location.pathname + location.search);
    } else {
      history.replaceState(null, "", "#flow=" + id);
    }
  } catch (_) {}
  renderAll();
}

function countActiveFacets() {
  const parts = state.filter.trim().split(/\s+/).filter(Boolean);
  let n = 0;
  for (const p of parts) {
    const low = p.toLowerCase();
    if (/^(host|domain|mute|app|client|ip|proc):/.test(low)) {
      const val = p.slice(p.indexOf(":") + 1);
      n += val.split(/[|,]/).filter(Boolean).length || 1;
    }
  }
  return n;
}

function renderToolbar(filteredCount, totalCount, allFlows) {
  const dot = document.getElementById("status-dot");
  const meta = document.getElementById("meta");
  const countPill = document.getElementById("count-pill");
  const summaryBtn = document.getElementById("summary-btn");
  const seqTopBtn = document.getElementById("seq-top-btn");
  const prettyBtn = document.getElementById("pretty-btn");
  const themeSeg = document.getElementById("theme-seg");
  const langSeg = document.getElementById("lang-seg");

  summaryBtn.textContent = tr("统计", "Summary");
  summaryBtn.classList.toggle("active", state.selectedId == null && filteredCount > 0);
  seqTopBtn.textContent = tr("生成时序图", "Sequence");
  prettyBtn.textContent = state.pretty ? tr("美化", "Pretty") : tr("原文", "Raw");
  prettyBtn.classList.toggle("active", state.pretty);

  const themes = [
    ["system", tr("系统", "Auto")],
    ["dark", tr("深色", "Dark")],
    ["light", tr("浅色", "Light")],
  ];
  themeSeg.innerHTML = themes.map(([k, lbl]) =>
    `<button class="seg-btn${state.themePref === k ? " active" : ""}" data-theme="${k}" type="button">${esc(lbl)}</button>`
  ).join("");
  themeSeg.querySelectorAll(".seg-btn").forEach(btn => {
    btn.onclick = () => {
      state.themePref = btn.dataset.theme;
      safeSetLS("zniff_share_theme", state.themePref);
      applyTheme();
      renderAll();
    };
  });

  langSeg.innerHTML = `<button class="seg-btn${state.zh ? " active" : ""}" data-lang="zh" type="button">中文</button>`
    + `<button class="seg-btn${!state.zh ? " active" : ""}" data-lang="en" type="button">EN</button>`;
  langSeg.querySelectorAll(".seg-btn").forEach(btn => {
    btn.onclick = () => {
      state.zh = btn.dataset.lang === "zh";
      safeSetLS("zniff_share_lang", state.zh ? "zh" : "en");
      applyTheme();
      renderAll();
    };
  });

  const filterInput = document.getElementById("filter-input");
  const filterClear = document.getElementById("filter-clear");
  const subInput = document.getElementById("sub-filter-input");
  const subClear = document.getElementById("sub-filter-clear");
  const mergeBtn = document.getElementById("merge-sub-btn");
  const facetBtn = document.getElementById("facet-btn");
  const colBtn = document.getElementById("col-btn");

  filterInput.placeholder = tr(
    "过滤域名、路径、状态码、方法、type:json、body:、header:、note:、op:、app:、-词…",
    "Filter host, path, status, method, type:json, body:, header:, note:, op:, app:, -term…"
  );
  subInput.placeholder = tr("在当前结果中再次过滤…", "Filter within current results…");
  mergeBtn.textContent = tr("并入主过滤", "Merge");
  const hasSub = !!state.listFilter.trim();
  mergeBtn.style.display = hasSub ? "inline-flex" : "none";
  subClear.style.display = hasSub ? "inline-flex" : "none";
  filterClear.style.display = state.filter ? "inline-flex" : "none";

  const activeFacets = countActiveFacets();
  facetBtn.innerHTML = esc(tr("导航", "Facets")) + (activeFacets ? ` <span class="count-badge mono">${activeFacets}</span>` : "");
  facetBtn.classList.toggle("active", state.facetOpen || activeFacets > 0);
  colBtn.textContent = tr("列设置", "Columns");

  document.getElementById("footer-left").textContent = tr(
    "↑ / ↓ 切换请求 · Esc 返回统计 · Cmd/Ctrl+F 搜索 · 右键行或表头打开菜单",
    "↑ / ↓ navigate · Esc summary · Cmd/Ctrl+F search · Right-click row or header"
  );

  if (state.ended || !state.data || !state.data.flows) {
    dot.className = "status-dot ended";
    meta.textContent = tr("分享已结束或已过期", "This share has ended or expired");
    countPill.textContent = "0";
    return;
  }
  dot.className = LIVE ? "status-dot" : "status-dot snapshot";
  const parts = [LIVE ? tr("实时分享", "Live share") : tr("快照归档", "Snapshot")];
  if (LIVE && state.data.expires) {
    const when = new Date(state.data.expires * 1000);
    parts.push(tr("有效期至 ", "Expires ") + when.toLocaleTimeString());
  }
  if (state.data.redacted) parts.push(tr("已脱敏", "Redacted"));
  if (state.data.filter) parts.push(tr("分享过滤: ", "Share filter: ") + state.data.filter);
  if (state.data.omitted) parts.push(tr("已省略较早记录 ", "Omitted ") + "(" + state.data.omitted + ")");
  meta.textContent = parts.join(" · ");

  const hasAnyFilter = !!(state.filter.trim() || state.listFilter.trim());
  countPill.textContent = hasAnyFilter ? `${filteredCount} / ${totalCount}` : String(totalCount);
  countPill.title = tr("点击查看当前列表统计", "Click to view current list summary");

  const chips = [
    { token: "type:json", aliases: ["ct:json"], label: "JSON" },
    {
      token: "status:4xx|5xx|err",
      aliases: ["status:4xx,5xx,err", "4xx|5xx|err", "4xx,5xx,err"],
      label: tr("出错", "Errors"),
    },
    { token: "pin:", label: tr("星标", "Starred") },
    { token: "slow:", label: tr("慢请求", "Slow") },
  ];
  const chipsRow = document.getElementById("chips-row");
  chipsRow.innerHTML = chips.map((c, idx) => {
    const all = [c.token].concat(c.aliases || []);
    const on = all.some(t => hasToken(state.filter, t)) ? " active" : "";
    return `<button class="chip${on}" data-chip="${idx}" data-token="${esc(c.token)}" type="button"><span class="chip-dot"></span>${esc(c.label)}</button>`;
  }).join("");
  chipsRow.querySelectorAll(".chip").forEach(btn => {
    const chip = chips[Number(btn.dataset.chip)];
    btn.onclick = () => toggleToken(chip.token, chip.aliases || []);
  });

  renderFacetDrawer(allFlows);
}

function renderFacetDrawer(allFlows) {
  const drawer = document.getElementById("facet-drawer");
  drawer.classList.toggle("open", state.facetOpen);
  if (!state.facetOpen) return;

  const domainMap = new Map();
  const appMap = new Map();
  for (const f of allFlows) {
    const isErr = (!!f.error && f.status == null) || (f.status != null && f.status >= 400);
    const h = String(f.host || "").trim();
    if (h) {
      const k = h.toLowerCase();
      let e = domainMap.get(k);
      if (!e) { e = { label: h, token: h, count: 0, err: 0 }; domainMap.set(k, e); }
      e.count++;
      if (isErr) e.err++;
    }
    const app = extractAppFacet(f);
    if (app) {
      const k = app.token.toLowerCase();
      let e = appMap.get(k);
      if (!e) { e = { label: app.label, token: app.token, count: 0, err: 0 }; appMap.set(k, e); }
      e.count++;
      if (isErr) e.err++;
    }
  }
  const domains = Array.from(domainMap.values()).sort((a, b) => b.count - a.count || a.token.localeCompare(b.token)).slice(0, 24);
  const apps = Array.from(appMap.values()).sort((a, b) => b.count - a.count || a.token.localeCompare(b.token)).slice(0, 24);

  const fParts = state.filter.toLowerCase().trim().split(/\s+/).filter(Boolean);
  const isOrActive = (pre, val) => fParts.some(p => p.startsWith(pre) && p.slice(pre.length).split(/[|,]/).includes(val.toLowerCase()));

  let html = `<div><div class="facet-sec-head"><span>${esc(tr("域名", "Domains"))} (${domains.length})</span>`
    + (countActiveFacets() > 0 ? `<button class="mini-btn" id="clear-facets-btn" type="button" style="height:18px;font-size:10px">${esc(tr("清除导航筛选", "Clear"))}</button>` : "")
    + `</div><div class="facet-pills">`;
  if (!domains.length) {
    html += `<span class="muted-cell" style="font-size:11px">${esc(tr("暂无域名", "No domains"))}</span>`;
  } else {
    for (const d of domains) {
      const on = isOrActive("host:", d.token) || isOrActive("domain:", d.token);
      const muted = isOrActive("mute:", d.token);
      const cls = muted ? " muted" : (on ? " active" : "");
      html += `<span class="facet-pill${cls}">`
        + `<button class="facet-main mono" data-host="${esc(d.token)}" type="button" title="${esc(d.label)}">`
        + `<span class="facet-lbl">${esc(d.label)}</span>`
        + `<span class="facet-cnt">${d.count}</span>`
        + (d.err ? `<span class="facet-err">${d.err}!</span>` : "")
        + `</button>`
        + `<button class="facet-mute" data-mute="${esc(d.token)}" type="button" title="${esc(tr("屏蔽此域名 (mute:)", "Mute domain (mute:)"))}">×</button>`
        + `</span>`;
    }
  }
  html += `</div></div>`;

  html += `<div><div class="facet-sec-head"><span>${esc(tr("应用 / 来源", "Apps / Sources"))} (${apps.length})</span></div><div class="facet-pills">`;
  if (!apps.length) {
    html += `<span class="muted-cell" style="font-size:11px">${esc(tr("暂无来源进程信息", "No client attribution"))}</span>`;
  } else {
    for (const a of apps) {
      const on = isOrActive("app:", a.token) || isOrActive("client:", a.token);
      html += `<span class="facet-pill${on ? " active" : ""}">`
        + `<button class="facet-main mono" data-app="${esc(a.token)}" type="button">`
        + `<span class="facet-lbl">${esc(a.label)}</span>`
        + `<span class="facet-cnt">${a.count}</span>`
        + (a.err ? `<span class="facet-err">${a.err}!</span>` : "")
        + `</button></span>`;
    }
  }
  html += `</div></div>`;

  drawer.innerHTML = html;
  const clr = document.getElementById("clear-facets-btn");
  if (clr) {
    clr.onclick = () => {
      const rest = state.filter.trim().split(/\s+/).filter(p => p && !/^(host|domain|mute|app|client|ip|proc):/i.test(p));
      setMainFilter(rest.join(" "));
    };
  }
  drawer.querySelectorAll("[data-host]").forEach(btn => {
    btn.onclick = () => togglePrefixOrToken("host:", btn.dataset.host);
  });
  drawer.querySelectorAll("[data-mute]").forEach(btn => {
    btn.onclick = () => togglePrefixOrToken("mute:", btn.dataset.mute);
  });
  drawer.querySelectorAll("[data-app]").forEach(btn => {
    btn.onclick = () => togglePrefixOrToken("app:", btn.dataset.app);
  });
}

function saveColsAndRender() {
  safeSetLS("zniff_share_cols_v2", JSON.stringify(state.cols));
  renderAll();
}

function openColumnsMenu(x, y) {
  closeAllMenus();
  const menu = document.getElementById("col-menu");
  const renderContent = () => {
    const groupHtml = (title, arrName) => {
      const arr = state.cols[arrName];
      return `<div class="menu-sec">${esc(title)}</div>` + arr.map((k, idx) => {
        const def = ALL_COL_MAP[k];
        const checked = state.cols.vis[k] ? "checked" : "";
        return `<div class="col-row">`
          + `<label><input type="checkbox" data-col-vis="${k}" ${checked}> <span>${esc(tr(def.zh, def.en))}</span></label>`
          + `<span class="col-ord-btns">`
          + `<button class="col-ord-btn" data-grp="${arrName}" data-idx="${idx}" data-dir="-1" type="button" ${idx === 0 ? "disabled" : ""}>↑</button>`
          + `<button class="col-ord-btn" data-grp="${arrName}" data-idx="${idx}" data-dir="1" type="button" ${idx === arr.length - 1 ? "disabled" : ""}>↓</button>`
          + `</span></div>`;
      }).join("");
    };

    const ellModes = [
      ["head", tr("开头", "Head")],
      ["middle", tr("中间", "Middle")],
      ["tail", tr("结尾", "Tail")],
    ];

    menu.innerHTML = groupHtml(tr("固定列", "Pinned columns"), "fixedOrder")
      + `<div class="menu-sep"></div>`
      + groupHtml(tr("滚动列", "Scrollable columns"), "scrollOrder")
      + `<div class="menu-sep"></div>`
      + `<div class="menu-sec">${esc(tr("路径显示", "Path display"))}</div>`
      + `<button class="menu-item" id="toggle-full-url" type="button"><span>${esc(state.cols.showFullUrl ? tr("显示: 完整 URL", "Mode: Full URL") : tr("显示: 仅路径", "Mode: Path only"))}</span><span>⇄</span></button>`
      + `<div class="menu-sec">${esc(tr("省略位置", "Ellipsize"))}</div>`
      + `<div style="display:flex;gap:4px;padding:2px 6px 4px">`
      + ellModes.map(([m, lbl]) => `<button class="mini-btn${state.cols.ellipsize === m ? " active" : ""}" data-ell="${m}" type="button" style="flex:1;justify-content:center">${esc(lbl)}</button>`).join("")
      + `</div>`
      + `<div class="menu-sep"></div>`
      + `<button class="menu-item" id="reset-cols-btn" type="button"><span>${esc(tr("恢复默认列", "Reset columns"))}</span></button>`;

    menu.querySelectorAll("[data-col-vis]").forEach(cb => {
      cb.onchange = () => {
        const key = cb.dataset.colVis;
        const visCount = Object.values(state.cols.vis).filter(Boolean).length;
        if (!cb.checked && visCount <= 1) { cb.checked = true; return; }
        state.cols.vis[key] = cb.checked;
        saveColsAndRender();
      };
    });
    menu.querySelectorAll(".col-ord-btn").forEach(btn => {
      btn.onclick = (e) => {
        e.stopPropagation();
        const grp = state.cols[btn.dataset.grp];
        const i = Number(btn.dataset.idx);
        const j = i + Number(btn.dataset.dir);
        if (j < 0 || j >= grp.length) return;
        const tmp = grp[i]; grp[i] = grp[j]; grp[j] = tmp;
        saveColsAndRender();
        renderContent();
      };
    });
    menu.querySelector("#toggle-full-url").onclick = (e) => {
      e.stopPropagation();
      state.cols.showFullUrl = !state.cols.showFullUrl;
      saveColsAndRender();
      renderContent();
    };
    menu.querySelectorAll("[data-ell]").forEach(btn => {
      btn.onclick = (e) => {
        e.stopPropagation();
        state.cols.ellipsize = btn.dataset.ell;
        saveColsAndRender();
        renderContent();
      };
    });
    menu.querySelector("#reset-cols-btn").onclick = () => {
      state.cols = defaultColPrefs();
      saveColsAndRender();
      closeAllMenus();
    };
  };
  renderContent();
  positionMenu(menu, x, y);
}

function openRowContextMenu(flow, x, y) {
  closeAllMenus();
  const menu = document.getElementById("ctx-menu");
  const pinned = isPinned(flow);
  const isBase = state.baselineId === flow.id;
  menu.innerHTML = [
    `<button class="menu-item" data-act="url" type="button"><span>${esc(tr("复制 URL", "Copy URL"))}</span></button>`,
    `<button class="menu-item" data-act="curl" type="button"><span>${esc(tr("复制 cURL", "Copy cURL"))}</span></button>`,
    `<div class="menu-sep"></div>`,
    `<button class="menu-item" data-act="only-host" type="button" ${flow.host ? "" : "disabled"}><span>${esc(tr("只看此域名", "Only this host"))}</span><span class="muted-cell mono" style="font-size:10.5px">${esc(ellipsizeText(flow.host || "", 16, "middle"))}</span></button>`,
    `<button class="menu-item" data-act="mute-host" type="button" ${flow.host ? "" : "disabled"}><span>${esc(tr("屏蔽此域名", "Mute this host"))}</span></button>`,
    `<div class="menu-sep"></div>`,
    `<button class="menu-item" data-act="pin" type="button"><span>${esc(pinned ? tr("取消星标", "Unstar") : tr("星标", "Star"))}</span><span>${pinned ? "★" : "☆"}</span></button>`,
    `<button class="menu-item" data-act="base" type="button"><span>${esc(isBase ? tr("取消基准", "Clear baseline") : tr("设为基准", "Set as baseline"))}</span></button>`,
  ].join("");

  menu.querySelectorAll("[data-act]").forEach(btn => {
    btn.onclick = () => {
      closeAllMenus();
      const act = btn.dataset.act;
      if (act === "url") copyRawText(flow.url || flow.path || "");
      else if (act === "curl") copyRawText(buildCurl(flow));
      else if (act === "only-host") onlyHostFilter(flow.host);
      else if (act === "mute-host") togglePrefixOrToken("mute:", flow.host);
      else if (act === "pin") togglePin(flow);
      else if (act === "base") {
        state.baselineId = isBase ? null : flow.id;
        if (state.baselineId != null) ensureFlowBody(flow);
        renderAll();
      }
    };
  });
  positionMenu(menu, x, y);
}

function getVisibleColumnList(availW) {
  const fixed = state.cols.fixedOrder.filter(k => state.cols.vis[k]).map(k => ({ ...ALL_COL_MAP[k], fixed: true }));
  const scroll = state.cols.scrollOrder.filter(k => state.cols.vis[k]).map(k => ({ ...ALL_COL_MAP[k], fixed: false }));
  const all = fixed.concat(scroll);
  const nonFlexSum = all.filter(c => !c.flex).reduce((acc, c) => acc + c.width, 0);
  const flexCol = all.find(c => c.flex);
  if (flexCol) {
    const minFlex = flexCol.width || 220;
    flexCol.width = (availW && availW > nonFlexSum + minFlex) ? Math.floor(availW - nonFlexSum) : minFlex;
  }
  let leftAcc = 0;
  fixed.forEach((col, i) => {
    col.left = leftAcc;
    leftAcc += col.width;
    col.lastFixed = i === fixed.length - 1 && scroll.length > 0;
  });
  const totalW = all.reduce((acc, c) => acc + c.width, 0);
  return { cols: all, totalW };
}

function sortValue(flow, col) {
  switch (col) {
    case "id": return Number(flow.id || 0);
    case "method": return String(flow.method || "");
    case "path": return String(state.cols.showFullUrl ? (flow.url || flow.path) : (flow.path || flow.url) || "");
    case "status": return flow.status == null ? (flow.error ? 999 : 0) : Number(flow.status);
    case "gap": return Number(flow._dynGapMs || 0);
    case "elapsed": return flow.total_ms == null ? -1 : Number(flow.total_ms);
    case "size": return Number(flow.response_bytes || 0);
    case "protocol": return String(flow.protocol || "");
    case "host": return String(flow.host || "");
    case "client_ip": return flowClientIp(flow);
    default: return Number(flow.id || 0);
  }
}

function computeVisibleFlows(allFlows) {
  let list = allFlows.filter(f => matchesFlow(f, state.filter));
  if (state.listFilter.trim()) {
    list = list.filter(f => matchesFlow(f, state.listFilter));
  }
  for (let i = 0; i < list.length; i++) {
    const cur = list[i];
    if (i === 0) {
      cur._dynGapMs = 0;
      cur._dynGapStr = "0 ms";
    } else {
      const prev = list[i - 1];
      if (cur.started_ms && prev.started_ms) {
        const diff = Math.max(0, cur.started_ms - prev.started_ms);
        cur._dynGapMs = diff;
        cur._dynGapStr = formatGapMs(diff);
      } else {
        cur._dynGapMs = 0;
        cur._dynGapStr = cur.gap || "0 ms";
      }
    }
  }
  if (state.sortCol && state.sortDir !== 0) {
    const col = state.sortCol;
    const dir = state.sortDir;
    list = list.slice().sort((a, b) => {
      const va = sortValue(a, col);
      const vb = sortValue(b, col);
      if (typeof va === "number" && typeof vb === "number") return (va - vb) * dir || (a.id - b.id);
      return String(va).localeCompare(String(vb)) * dir || (a.id - b.id);
    });
  }
  return list;
}

function renderList(flows) {
  const tableEl = document.getElementById("flow-table");
  const colgroup = document.getElementById("table-colgroup");
  const thead = document.getElementById("table-head");
  const tbody = document.getElementById("table-body");
  const scrollWrap = document.getElementById("table-scroll");
  const leftPane = document.getElementById("left-pane");
  const availW = scrollWrap.clientWidth || (leftPane ? parseFloat(leftPane.style.width) || leftPane.clientWidth : 660) || 660;
  const { cols, totalW } = getVisibleColumnList(availW);

  tableEl.style.width = totalW <= availW ? "100%" : (totalW + "px");
  if (colgroup) {
    colgroup.innerHTML = cols.map(c => `<col style="width:${c.width}px">`).join("");
  }

  thead.innerHTML = `<tr>` + cols.map(c => {
    const arrow = state.sortCol === c.key ? (state.sortDir === 1 ? " ↑" : (state.sortDir === -1 ? " ↓" : "")) : "";
    const cls = [c.fixed ? "sticky-col" : "", c.lastFixed ? "sticky-edge" : "", c.num ? "num" : ""].filter(Boolean).join(" ");
    const st = `width:${c.width}px;min-width:${c.width}px;max-width:${c.width}px;` + (c.fixed ? `left:${c.left}px;` : "");
    return `<th class="${cls}" style="${st}" data-sort="${c.key}">${esc(tr(c.zh, c.en) + arrow)}</th>`;
  }).join("") + `</tr>`;

  thead.oncontextmenu = (e) => {
    e.preventDefault();
    openColumnsMenu(e.clientX, e.clientY);
  };
  thead.querySelectorAll("th[data-sort]").forEach(th => {
    th.onclick = () => {
      const k = th.dataset.sort;
      if (state.sortCol !== k) { state.sortCol = k; state.sortDir = 1; }
      else if (state.sortDir === 1) state.sortDir = -1;
      else { state.sortCol = null; state.sortDir = 0; }
      renderAll();
    };
  });

  if (!flows.length) {
    tbody.innerHTML = `<tr><td colspan="${cols.length}" style="height:180px;text-align:center;color:var(--fg-muted);border:none">${esc(tr("暂无匹配的抓包记录", "No matching flows"))}</td></tr>`;
    return;
  }

  const nearBottom = scrollWrap.scrollHeight - scrollWrap.scrollTop - scrollWrap.clientHeight < 36;
  const ellMode = state.cols.ellipsize;

  tbody.innerHTML = flows.map(flow => {
    if (flow.is_marker) {
      const label = flow.path || tr("标记", "Marker");
      const at = flow.started || "";
      return `<tr class="marker-row" data-id="${flow.id}"><td colspan="${cols.length}" style="background:rgba(37,99,235,0.08);color:var(--accent,#2563eb);font-weight:600;border-top:1px solid rgba(37,99,235,0.22);border-bottom:1px solid rgba(37,99,235,0.22);padding:5px 10px"><span class="mono" style="margin-right:8px;opacity:0.85">[MARK]</span>${esc(label)}${at ? `<span class="mono" style="float:right;font-weight:400;opacity:0.75">${esc(at)}</span>` : ""}</td></tr>`;
    }
    const isSel = flow.id === state.selectedId;
    const isBase = flow.id === state.baselineId;
    const flowColor = flowColorKey(flow.color);
    const rowCls = [isSel ? "selected" : "", isBase ? "baseline" : "", flowColor ? `hl-${flowColor}` : ""].filter(Boolean).join(" ");
    const failed = !!flow.error && flow.status == null;
    const statusText = flow.status == null ? (failed ? "ERR" : "—") : String(flow.status);
    const sCls = statusClass(flow);
    const pinned = isPinned(flow);
    const slow = isSlow(flow);

    const cells = cols.map((c, idx) => {
      const baseCls = [
        idx === 0 ? "lead-cell" : "",
        c.fixed ? "sticky-col" : "",
        c.lastFixed ? "sticky-edge" : "",
        c.num ? "num" : "",
      ];
      const st = `width:${c.width}px;min-width:${c.width}px;max-width:${c.width}px;` + (c.fixed ? `left:${c.left}px;` : "");
      if (c.key === "id") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${flow.id}</td>`;
      }
      if (c.key === "method") {
        baseCls.push("method-cell");
        const pinHtml = pinned ? `<span class="pin-dot"></span>` : "";
        const colorHtml = flowColor ? `<span class="color-dot c-${flowColor}"></span>` : "";
        return `<td class="${baseCls.join(" ")}" style="${st}"><span class="method-wrap"><span class="base-bar"></span><span class="pin-slot">${pinHtml}</span>${colorHtml}<span class="m-badge mono m-${esc(flow.method)}">${esc(flow.method)}</span></span></td>`;
      }
      if (c.key === "path") {
        baseCls.push("mono", "path-cell");
        if (failed) baseCls.push("failed");
        const rawTarget = failed ? localizeError(flow.error || "ERR") : (state.cols.showFullUrl ? (flow.url || flow.path || "/") : (flow.path || flow.url || "/"));
        const maxPathChars = Math.max(24, Math.floor((c.width - 14) / 7));
        const shownTarget = ellipsizeText(rawTarget, maxPathChars, ellMode);
        const relayHtml = flow.relay_source ? `<span class="relay-tag mono">${esc(tr("中继 ", "Relay ") + relayShort(flow.relay_source))}</span>` : "";
        const noteHtml = flow.comment ? `<span class="row-note">#${esc(ellipsizeText(flow.comment, 22, "tail"))}</span>` : "";
        const fullHover = (flow.url || rawTarget) + (flow.comment ? ` · #${flow.comment}` : "");
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(fullHover)}">${relayHtml}${esc(shownTarget)}${noteHtml}</td>`;
      }
      if (c.key === "status") {
        baseCls.push("mono", sCls);
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(statusText)}</td>`;
      }
      if (c.key === "gap") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(flow.started || "")}">${esc(flow._dynGapStr || flow.gap || "0 ms")}</td>`;
      }
      if (c.key === "elapsed") {
        baseCls.push("mono", slow ? "slow" : "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(flow.elapsed || "—")}</td>`;
      }
      if (c.key === "size") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(flow.size || "0 B")}</td>`;
      }
      if (c.key === "protocol") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(flow.protocol || "HTTP/1.1")}</td>`;
      }
      if (c.key === "host") {
        baseCls.push("mono", "muted-cell");
        const h = flow.host || "—";
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(h)}">${esc(ellipsizeText(h, 24, ellMode))}</td>`;
      }
      if (c.key === "client_ip") {
        baseCls.push("mono", "muted-cell");
        const ip = flowClientIp(flow) || "—";
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(ip)}">${esc(ip)}</td>`;
      }
      return `<td style="${st}"></td>`;
    });

    return `<tr class="${rowCls}" data-id="${flow.id}">${cells.join("")}</tr>`;
  }).join("");

  tbody.querySelectorAll("tr[data-id]").forEach(trEl => {
    const id = Number(trEl.dataset.id);
    trEl.onclick = () => selectFlowById(id);
    trEl.oncontextmenu = (e) => {
      e.preventDefault();
      state.selectedId = id;
      renderAll();
      const picked = flows.find(f => f.id === id);
      if (picked) openRowContextMenu(picked, e.clientX, e.clientY);
    };
  });

  if (LIVE && nearBottom) {
    scrollWrap.scrollTop = scrollWrap.scrollHeight;
  }
}
function renderSummaryView(visibleFlows) {
  const pane = document.getElementById("right-pane");
  if (!visibleFlows.length) {
    pane.innerHTML = `<div class="empty-state">${esc(tr("暂无匹配的抓包记录", "No matching flows"))}</div>`;
    return;
  }
  let s1 = 0, s2 = 0, s3 = 0, s4 = 0, s5 = 0, sErr = 0, sPend = 0;
  let reqSum = 0, resSum = 0, elapsedSum = 0, elapsedCnt = 0;
  let slowest = null;

  for (const f of visibleFlows) {
    if (f.is_marker) continue;
    reqSum += Number(f.request_bytes || 0);
    resSum += Number(f.response_bytes || 0);
    const st = f.status;
    if (st != null && st >= 100 && st < 200) s1++;
    else if (st != null && st >= 200 && st < 300) s2++;
    else if (st != null && st >= 300 && st < 400) s3++;
    else if (st != null && st >= 400 && st < 500) s4++;
    else if (st != null && st >= 500 && st < 600) s5++;
    else if (f.error) sErr++;
    else if (st == null) sPend++;

    if (f.total_ms != null) {
      const ms = Number(f.total_ms);
      elapsedSum += ms;
      elapsedCnt++;
      if (!slowest || ms > slowest.ms) slowest = { flow: f, ms };
    }
  }
  const avgStr = elapsedCnt ? Math.round(elapsedSum / elapsedCnt) + " ms" : "—";
  const statusPills = [
    { tok: "1xx", lbl: `1xx · ${s1}`, cnt: s1, cls: "info" },
    { tok: "2xx", lbl: `2xx · ${s2}`, cnt: s2, cls: "ok" },
    { tok: "3xx", lbl: `3xx · ${s3}`, cnt: s3, cls: "warn" },
    { tok: "4xx", lbl: `4xx · ${s4}`, cnt: s4, cls: "err" },
    { tok: "5xx", lbl: `5xx · ${s5}`, cnt: s5, cls: "err" },
    { tok: "失败", lbl: `${tr("失败", "ERR")} · ${sErr}`, cnt: sErr, cls: "err" },
  ].filter(p => p.cnt > 0);

  let html = `<div class="card summary-card">`
    + `<div class="summary-top">`
    + `<div style="font-size:13px;font-weight:700">${esc(tr("当前列表统计", "Current list summary"))}</div>`
    + `<button class="mini-btn primary" id="open-seq-btn" type="button">${esc(tr("生成时序图", "Sequence diagram"))}</button>`
    + `</div>`
    + `<div class="stats-grid">`
    + `<div class="stat-tile"><div class="stat-lbl">${esc(tr("总请求", "Requests"))}</div><div class="stat-val mono">${visibleFlows.length}</div><div class="stat-sub">${sPend ? esc(tr(`进行中 ${sPend}`, `${sPend} pending`)) : esc(tr("已完成", "Completed"))}</div></div>`
    + `<div class="stat-tile"><div class="stat-lbl">${esc(tr("总流量", "Transfer"))}</div><div class="stat-val mono">${esc(formatBytes(reqSum + resSum))}</div><div class="stat-sub mono">↑ ${esc(formatBytes(reqSum))} · ↓ ${esc(formatBytes(resSum))}</div></div>`
    + `<div class="stat-tile"><div class="stat-lbl">${esc(tr("平均耗时", "Avg time"))}</div><div class="stat-val mono">${esc(avgStr)}</div><div class="stat-sub">${esc(tr(`${elapsedCnt} 条已结束`, `${elapsedCnt} finished`))}</div></div>`
    + `</div>`;

  if (statusPills.length) {
    html += `<div class="summary-badges">` + statusPills.map(p =>
      `<button class="s-badge ${p.cls} mono" data-st-tok="${esc(p.tok)}" type="button" style="border:none;cursor:pointer">${esc(p.lbl)}</button>`
    ).join("") + `</div>`;
  }

  if (slowest) {
    const sf = slowest.flow;
    const target = (sf.host || "") + (sf.path || "");
    html += `<div class="slowest-row" id="jump-slowest-row" title="${esc(sf.url || target)}">`
      + `<div style="display:flex;align-items:center;gap:6px;min-width:0">`
      + `<span class="muted-cell" style="font-size:11px;flex-shrink:0">${esc(tr("最慢请求", "Slowest"))}</span>`
      + `<span class="mono muted-cell">#${sf.id}</span>`
      + `<span class="m-badge mono m-${esc(sf.method)}">${esc(sf.method)}</span>`
      + `<span class="mono" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(ellipsizeText(target || sf.url, 54, "middle"))}</span>`
      + `</div>`
      + `<span class="mono ${slowest.ms >= 1000 ? "slow" : "muted-cell"}" style="flex-shrink:0">${slowest.ms} ms →</span>`
      + `</div>`;
  }
  html += `</div>`
    + `<div class="empty-state" style="margin:12px auto">${esc(tr("从左侧列表点击一条请求查看请求头、正文、时序与消息", "Select a request on the left to inspect headers, body, timing, and frames"))}</div>`;

  pane.innerHTML = html;
  const seqBtn = document.getElementById("open-seq-btn");
  if (seqBtn) seqBtn.onclick = () => openSequenceModal(visibleFlows);
  pane.querySelectorAll("[data-st-tok]").forEach(btn => {
    btn.onclick = () => toggleToken(btn.dataset.stTok);
  });
  const jumpRow = document.getElementById("jump-slowest-row");
  if (jumpRow && slowest) jumpRow.onclick = () => selectFlowById(slowest.flow.id);
}

