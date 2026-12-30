#!/bin/sh
set -eu

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <web_dir> <fonts_dir>" >&2
  exit 1
fi

web_dir="$1"
fonts_dir="$2"

digest10() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print substr($1, 1, 10)}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print substr($1, 1, 10)}'
  else
    echo "error: neither sha256sum nor shasum found" >&2
    exit 1
  fi
}

compress_sidecars() {
  target="$1"
  gzip -9 -c "$target" > "${target}.gz"
  if command -v brotli >/dev/null 2>&1; then
    brotli -f -q 11 -o "${target}.br" "$target"
  else
    rm -f "${target}.br"
  fi
}

mkdir -p "$web_dir/fonts"
rm -f "$web_dir"/fonts/JetBrainsMonoNL-*
for stem in \
  JetBrainsMonoNL-Regular \
  JetBrainsMonoNL-Bold
do
  src="${fonts_dir}/${stem}.ttf"
  if [ ! -f "$src" ]; then
    echo "error: missing font $src" >&2
    exit 1
  fi
  digest="$(digest10 "$src")"
  dst="${web_dir}/fonts/${stem}.${digest}.ttf"
  cp "$src" "$dst"
  compress_sidecars "$dst"
done

if command -v wasm-opt >/dev/null 2>&1; then
  wflags="--enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-reference-types --enable-multivalue --enable-simd --enable-gc --enable-tail-call --enable-extended-const"
  if wasm-opt --help | grep -q -- '--enable-bulk-memory-opt'; then
    wflags="$wflags --enable-bulk-memory-opt"
  fi
  for w in "$web_dir"/*.wasm; do
    [ -f "$w" ] || continue
    old_base="$(basename "$w")"
    wasm-opt -Oz $wflags "$w" -o "${w}.opt"
    new_digest="$(digest10 "${w}.opt")"
    stem="${old_base%.wasm}"
    prefix="${stem%.*}"
    if [ "$prefix" != "$stem" ]; then
      new_base="${prefix}.${new_digest}.wasm"
    else
      new_base="${stem}.${new_digest}.wasm"
    fi
    rm -f "$w" "${w}.gz" "${w}.br"
    mv "${w}.opt" "${web_dir}/${new_base}"
    compress_sidecars "${web_dir}/${new_base}"
    if [ "$old_base" != "$new_base" ] && [ -f "$web_dir/index.html" ]; then
      old_escaped="$(printf '%s' "$old_base" | sed 's/\./\\./g')"
      sed "s|${old_escaped}|${new_base}|g" "$web_dir/index.html" > "${web_dir}/index.html.tmp"
      mv "${web_dir}/index.html.tmp" "$web_dir/index.html"
      grep -q "$new_base" "$web_dir/index.html"
    fi
  done
fi

# Find the single primary non-sidecar asset matching $1/<prefix>*.<ext>.
find_primary_asset() {
  prefix="$1"
  ext="$2"
  found=""
  for candidate in "$web_dir"/${prefix}*."${ext}"; do
    [ -f "$candidate" ] || continue
    if [ -n "$found" ]; then
      echo "error: expected single ${prefix}*.${ext} in $web_dir, found multiple" >&2
      exit 1
    fi
    found="$candidate"
  done
  if [ -z "$found" ]; then
    echo "error: missing ${prefix}*.${ext} in $web_dir" >&2
    exit 1
  fi
  printf '%s' "$found"
}

rotate_hashed_asset() {
  old_path="$1"
  stem="$2"
  ext="$3"
  old_base="$(basename "$old_path")"
  new_digest="$(digest10 "${old_path}.tmp")"
  new_base="${stem}.${new_digest}.${ext}"
  rm -f "$old_path" "${old_path}.gz" "${old_path}.br"
  mv "${old_path}.tmp" "${web_dir}/${new_base}"
  compress_sidecars "${web_dir}/${new_base}"
  if [ "$old_base" != "$new_base" ]; then
    old_escaped="$(printf '%s' "$old_base" | sed 's/\./\\./g')"
    sed "s|${old_escaped}|${new_base}|g" "$web_dir/index.html" > "${web_dir}/index.html.tmp"
    mv "${web_dir}/index.html.tmp" "$web_dir/index.html"
    grep -q "$new_base" "$web_dir/index.html"
  fi
}

inject_boot_progress() {
  index_html="$web_dir/index.html"
  [ -f "$index_html" ] || return 0

  # 1. Inject exact uncompressed wasm byte length into #nsh-app so progress stays
  # accurate even when the server sends .br / .gz compressed payloads.
  wasm_rel="$(sed -n 's/.*id="nsh-app"[^>]*>.*"wasm":"\([^"]*\)".*/\1/p' "$index_html" | head -n 1)"
  if [ -z "$wasm_rel" ] || [ ! -f "$web_dir/$wasm_rel" ]; then
    echo "error: unable to resolve main wasm asset from $index_html" >&2
    exit 1
  fi
  wasm_bytes="$(wc -c < "$web_dir/$wasm_rel" | tr -d '[:space:]')"
  if [ -z "$wasm_bytes" ] || [ "$wasm_bytes" -le 0 ] 2>/dev/null; then
    echo "error: invalid byte count '$wasm_bytes' for $web_dir/$wasm_rel" >&2
    exit 1
  fi
  if grep -q '"wasmBytes":' "$index_html"; then
    sed "s|\"wasmBytes\":[0-9][0-9]*|\"wasmBytes\":${wasm_bytes}|g" "$index_html" > "${index_html}.tmp"
    mv "${index_html}.tmp" "$index_html"
  else
    wasm_escaped="$(printf '%s' "$wasm_rel" | sed 's/[&|\\]/\\&/g; s/\./\\./g')"
    sed "s|\"wasm\":\"${wasm_escaped}\",|\"wasm\":\"${wasm_escaped}\",\"wasmBytes\":${wasm_bytes},|" "$index_html" > "${index_html}.tmp"
    mv "${index_html}.tmp" "$index_html"
  fi
  grep -q "\"wasmBytes\":${wasm_bytes}," "$index_html"

  # 2. Enhance nsh-page.<hash>.css with CyberAPI-style boot card & progress bar styles
  # aligned to zniff_ui::theme tokens, then rotate its content hash.
  css_file="$(find_primary_asset 'nsh-page.' 'css')"
  if ! grep -q 'zniff-boot-progress' "$css_file"; then
    cat "$css_file" > "${css_file}.tmp"
    cat <<'EOF' >> "${css_file}.tmp"

/* zniff-boot-progress */
:root {
  --zniff-bg: #f5f5f7;
  --zniff-surface: #ffffff;
  --zniff-fg: #1d1d1f;
  --zniff-muted: #4d4d52;
  --zniff-line: #dddde2;
  --zniff-track: #efeff4;
  --zniff-accent: #0071e3;
  --zniff-shadow: 0 1px 3px rgba(0, 0, 0, .06), 0 8px 24px rgba(0, 0, 0, .05);
}
@media (prefers-color-scheme: dark) {
  :root {
    --zniff-bg: #141416;
    --zniff-surface: #1e1e20;
    --zniff-fg: #f5f5f7;
    --zniff-muted: #b4b4ba;
    --zniff-line: #2e2e32;
    --zniff-track: #28282b;
    --zniff-accent: #2997ff;
    --zniff-shadow: inset 0 1px 0 rgba(255, 255, 255, .06), 0 8px 28px rgba(0, 0, 0, .42);
  }
}
html, body { background: var(--zniff-bg); color: var(--zniff-fg); height: 100%; height: 100dvh; }
#status {
  padding:
    max(24px, env(safe-area-inset-top))
    max(24px, env(safe-area-inset-right))
    max(24px, env(safe-area-inset-bottom))
    max(24px, env(safe-area-inset-left));
}
.zniff-boot {
  width: min(100%, 22rem);
  background: var(--zniff-surface);
  border: 1px solid var(--zniff-line);
  border-radius: 14px;
  padding: 20px 22px;
  box-shadow: var(--zniff-shadow);
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  gap: 12px;
  text-align: left;
  animation: zniff-boot-appear .18s .12s both;
}
.zniff-boot-brand {
  display: flex;
  align-items: center;
  gap: 10px;
}
.zniff-boot-icon { border-radius: 6px; flex: none; display: block; }
.zniff-boot-name {
  font-size: 14px;
  font-weight: 600;
  letter-spacing: -0.01em;
  color: var(--zniff-fg);
}
.zniff-boot-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  min-height: 18px;
}
.zniff-boot-stage { font-size: 13px; font-weight: 500; color: var(--zniff-fg); }
.zniff-boot-meta {
  font-size: 12px;
  color: var(--zniff-muted);
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.zniff-boot-track {
  position: relative;
  height: 6px;
  width: 100%;
  border-radius: 999px;
  background: var(--zniff-track);
  border: 1px solid var(--zniff-line);
  box-sizing: border-box;
  overflow: hidden;
}
.zniff-boot-fill {
  height: 100%;
  width: 100%;
  border-radius: inherit;
  background: var(--zniff-accent);
  transform-origin: 0 50%;
  transform: scaleX(0);
  transition: transform .14s cubic-bezier(.22, 1, .36, 1);
  will-change: transform;
}
.zniff-boot-track.indeterminate .zniff-boot-fill {
  position: absolute;
  top: 0;
  left: 0;
  width: 38%;
  transform: translateX(-110%);
  transition: none;
  animation: zniff-indeterminate 1.2s cubic-bezier(.4, 0, .2, 1) infinite;
}
@keyframes zniff-boot-appear {
  from { opacity: 0; transform: translateY(4px); }
  to { opacity: 1; transform: none; }
}
@keyframes zniff-indeterminate {
  0% { transform: translateX(-110%); }
  100% { transform: translateX(280%); }
}
@media (prefers-reduced-motion: reduce) {
  .zniff-boot { animation-duration: 1ms; }
  .zniff-boot-fill { transition: none; }
  .zniff-boot-track.indeterminate .zniff-boot-fill {
    animation: none;
    width: 100%;
    transform: none;
    opacity: .35;
  }
}
@media (prefers-contrast: more) {
  :root { --zniff-line: #b8b8c0; }
  .zniff-boot, .zniff-boot-track { border-width: 1.5px; }
}
@media (prefers-contrast: more) and (prefers-color-scheme: dark) {
  :root { --zniff-line: #48484f; }
}
EOF
    rotate_hashed_asset "$css_file" 'nsh-page' 'css'
  fi

  # 3. Wrap `take(app.wasm)` with a ReadableStream progress tracker in nsh-start.<hash>.js
  # while keeping `Content-Type: application/wasm` and dropping `Content-Length`/
  # `Content-Encoding` so `WebAssembly.compileStreaming` streams decompressed bytes cleanly.
  js_file="$(find_primary_asset 'nsh-start.' 'js')"
  if ! grep -q 'zniff-boot-progress' "$js_file"; then
    for anchor in \
      'let player;' \
      'const { createPlayer } = await import(url(app.runtime));' \
      'wasm: take(app.wasm),'
    do
      if ! grep -Fq "$anchor" "$js_file"; then
        echo "error: expected anchor '$anchor' missing in $js_file" >&2
        exit 1
      fi
    done

    awk '
      {
        if (!done_helper && $0 == "let player;") {
          print $0
          print "/* zniff-boot-progress */"
          print "const ZNIFF_ZH = (navigator.languages?.length ? navigator.languages : [navigator.language]).some((l) => /^zh/i.test(l));"
          print "document.documentElement.lang = ZNIFF_ZH ? \"zh-CN\" : \"en\";"
          print "const ZNIFF_STAGES = ZNIFF_ZH"
          print "  ? { loading: \"正在加载…\", downloading: \"正在下载 WebAssembly 模块…\", starting: \"正在启动界面…\" }"
          print "  : { loading: \"Loading…\", downloading: \"Downloading WebAssembly bundle…\", starting: \"Starting workspace…\" };"
          print "const formatMb = (bytes) => `${(bytes / 1048576).toFixed(1)} MB`;"
          print "function setBootProgress(stageKey, received = 0, total = 0) {"
          print "  const stageEl = document.getElementById(\"zniff-boot-stage\");"
          print "  const metaEl = document.getElementById(\"zniff-boot-meta\");"
          print "  const trackEl = document.getElementById(\"zniff-boot-track\");"
          print "  const fillEl = document.getElementById(\"zniff-boot-fill\");"
          print "  if (!stageEl || !metaEl || !trackEl || !fillEl) return;"
          print "  stageEl.textContent = ZNIFF_STAGES[stageKey] || ZNIFF_STAGES.loading;"
          print "  if (total > 0 && (received > 0 || stageKey === \"starting\")) {"
          print "    const ratio = stageKey === \"starting\" ? 1 : Math.max(0, Math.min(1, received / total));"
          print "    const pct = Math.round(ratio * 100);"
          print "    trackEl.classList.remove(\"indeterminate\");"
          print "    trackEl.setAttribute(\"aria-valuenow\", String(pct));"
          print "    fillEl.style.transform = `scaleX(${ratio})`;"
          print "    metaEl.textContent = stageKey === \"downloading\" ? `${pct}% · ${formatMb(received)} / ${formatMb(total)}` : `${pct}%`;"
          print "  } else {"
          print "    trackEl.classList.add(\"indeterminate\");"
          print "    trackEl.removeAttribute(\"aria-valuenow\");"
          print "    fillEl.style.transform = \"\";"
          print "    metaEl.textContent = received > 0 ? formatMb(received) : (total > 0 ? formatMb(total) : \"\");"
          print "  }"
          print "}"
          print "setBootProgress(\"loading\");"
          print "async function trackWasm(responsePromise, expectedBytes) {"
          print "  const expected = Number.isFinite(expectedBytes) && expectedBytes > 0 ? expectedBytes : 0;"
          print "  setBootProgress(\"downloading\", 0, expected);"
          print "  const response = await responsePromise;"
          print "  if (!response.ok) throw new Error(`${app.wasm}: HTTP ${response.status}`);"
          print "  const encoding = (response.headers.get(\"content-encoding\") || \"\").trim().toLowerCase();"
          print "  const hasEncoding = Boolean(encoding && encoding !== \"identity\");"
          print "  const rawLen = Number(response.headers.get(\"content-length\"));"
          print "  const knownTotal = expected > 0 ? expected : (!hasEncoding && Number.isFinite(rawLen) && rawLen > 0 ? rawLen : 0);"
          print "  if (!response.body || typeof response.body.getReader !== \"function\" || typeof ReadableStream === \"undefined\") {"
          print "    setBootProgress(\"starting\", knownTotal, knownTotal);"
          print "    return response;"
          print "  }"
          print "  const reader = response.body.getReader();"
          print "  let received = 0;"
          print "  let lastPaint = 0;"
          print "  const stream = new ReadableStream({"
          print "    async pull(controller) {"
          print "      while (true) {"
          print "        const { done, value } = await reader.read();"
          print "        if (done) {"
          print "          const finalTotal = received > 0 ? received : knownTotal;"
          print "          setBootProgress(\"starting\", finalTotal, finalTotal);"
          print "          controller.close();"
          print "          return;"
          print "        }"
          print "        if (value && value.byteLength > 0) {"
          print "          received += value.byteLength;"
          print "          const now = typeof performance !== \"undefined\" ? performance.now() : Date.now();"
          print "          const total = knownTotal > 0 && received <= knownTotal ? knownTotal : 0;"
          print "          if (now - lastPaint >= 32 || (total > 0 && received >= total)) {"
          print "            lastPaint = now;"
          print "            setBootProgress(\"downloading\", received, total);"
          print "          }"
          print "          controller.enqueue(value);"
          print "          return;"
          print "        }"
          print "      }"
          print "    },"
          print "    cancel(reason) {"
          print "      return reader.cancel(reason);"
          print "    }"
          print "  });"
          print "  const headers = new Headers(response.headers);"
          print "  headers.set(\"content-type\", \"application/wasm\");"
          print "  headers.delete(\"content-length\");"
          print "  headers.delete(\"content-encoding\");"
          print "  return new Response(stream, { status: response.status, statusText: response.statusText, headers });"
          print "}"
          done_helper = 1
          next
        }
        if (!done_import && index($0, "const { createPlayer } = await import(url(app.runtime));") > 0) {
          print "  const wasmResponse = trackWasm(take(app.wasm), app.wasmBytes);"
          print "  wasmResponse.catch(() => {});"
          print $0
          done_import = 1
          next
        }
        if (!done_wasm && index($0, "wasm: take(app.wasm),") > 0) {
          sub(/wasm: take\(app\.wasm\),/, "wasm: wasmResponse,")
          print $0
          done_wasm = 1
          next
        }
        print $0
      }
      END {
        if (!done_helper || !done_import || !done_wasm) exit 1
      }
    ' "$js_file" > "${js_file}.tmp"
    rotate_hashed_asset "$js_file" 'nsh-start' 'js'
  fi

  # 4. Replace spinner markup inside #status with the zniff boot progress card
  # and align theme-color meta tags with zniff light/dark backgrounds.
  if ! grep -q 'zniff-boot' "$index_html"; then
    icon_rel=""
    for candidate in "$web_dir"/icons/180.*.png "$web_dir"/icons/32.*.png; do
      [ -f "$candidate" ] || continue
      icon_rel="icons/$(basename "$candidate")"
      break
    done
    if [ -n "$icon_rel" ]; then
      icon_html="<img class=\"zniff-boot-icon\" src=\"${icon_rel}\" alt=\"\" width=\"24\" height=\"24\">"
    else
      icon_html=""
    fi
    card_html="<div class=\"zniff-boot\"><div class=\"zniff-boot-brand\">${icon_html}<span class=\"zniff-boot-name\">zniff</span></div><div class=\"zniff-boot-head\"><span id=\"zniff-boot-stage\" class=\"zniff-boot-stage\">Loading…</span><span id=\"zniff-boot-meta\" class=\"zniff-boot-meta\"></span></div><div id=\"zniff-boot-track\" class=\"zniff-boot-track indeterminate\" role=\"progressbar\" aria-valuemin=\"0\" aria-valuemax=\"100\" aria-labelledby=\"zniff-boot-stage\"><div id=\"zniff-boot-fill\" class=\"zniff-boot-fill\"></div></div></div>"

    awk -v card="$card_html" '
      {
        gsub(/<meta name="theme-color" content="#ffffff" media="\(prefers-color-scheme: light\)">/, "<meta name=\"theme-color\" content=\"#f5f5f7\" media=\"(prefers-color-scheme: light)\">")
        gsub(/<meta name="theme-color" content="#000000" media="\(prefers-color-scheme: dark\)">/, "<meta name=\"theme-color\" content=\"#141416\" media=\"(prefers-color-scheme: dark)\">")
        if (index($0, "<div class=\"spinner\" aria-label=\"Loading\"></div>") > 0) {
          sub(/<div class="spinner" aria-label="Loading"><\/div>/, card)
          replaced = 1
        }
        print $0
      }
      END {
        if (!replaced) exit 1
      }
    ' "$index_html" > "${index_html}.tmp"
    mv "${index_html}.tmp" "$index_html"
  fi

  compress_sidecars "$index_html"
}

inject_boot_progress
