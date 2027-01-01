# zniff 产品与功能详细规格说明

本文档承接原 `AGENTS.md` 中沉淀的产品细节与交互规格，供按需查阅。日常开发与架构红线以根目录 [`AGENTS.md`](../AGENTS.md) 与 `.agents/rules/` 为准；已知缺口见 [`known-issues.md`](./known-issues.md)，开放权衡见 [`open-questions.md`](./open-questions.md)。

---

## 1. 界面布局、列表列、过滤与快捷键

- **三区统一顶栏与双布局模式**：支持「左右分栏（`Split`，默认）」与「上下分栏（`TopBottom`，宽屏详情将请求卡片排在左侧、响应卡片排在右侧）」。
  - 顶栏采用桌面三区分布（交互控件均设 `window_drag(false)`，其余空白区可拖窗）：左侧为静默态「侧边栏切换」单图标按钮（`Split` 或含侧边栏的自定义布局下显示；`wasm32` 附轻量 `zniff` 字标）；中间为上下文岛（预设/主过滤一体化胶囊、仅在弱网/离线规则激活时浮现的弱网告警胶囊、桌面端更新胶囊）；右侧为「过滤」「规则」「脚本」「更多」（顶部「视图 → 分栏布局」含左右/上下与自定义布局切换/入口）与分隔线后的「开始 / 停止」。
  - `Split` 左侧默认展示「域名 / 应用分面」侧栏：右缘可拖宽 `176–340`，拖窄至 `< 120px` 自动吸附收起并保留原宽度，标题栏提供收起/展开按钮并记在 `config.toml` 的 `sidebar_collapsed`；当用户手动收起或窗口宽 `< 880px` 自动收起时，切换回列表顶部工具栏的快捷搜索与可折叠分面抽屉（支持根域名子串聚合、整组过滤/屏蔽、错误数红标）。分面抽屉随视口自适应：宽视口（`>= 640px`）锚定左侧，窄视口（`< 640px`）切为底部 `Sheet`（带抓手 `grabber`、`[0.55, 0.88]` 高度档位与下拉关闭）。
  - 左栏列表默认宽 `660`（`Split` 下随窗口宽与侧栏当前显隐宽度实时约束以保留详情区至少 `396px` 空间），松开后记在 `config.toml` 的 `list_width`；`TopBottom` 上半高记在 `list_height`；分割条悬停/按压高亮，且 `320ms` 内双击可弹性复位默认值。
  - 底栏处于正常流布局（不遮挡列表底部最新自动滚动流），常驻弱网条件预设（`Network`）入口收归底栏右侧，启动节流后同步在顶栏上下文岛弹出告警胶囊；Toast 通知支持向右滑动关闭。
- **列模型、排序与展示**：
  - 默认列：`序号、方法、路径、状态、间隔、耗时、大小`，按到达时间从上到下排列，最新在底部（点击表头在 `↑` 升序 / `↓` 降序 / 默认顺序间切换）。
  - 可选隐藏列：`协议`、`主机`、`来源 IP`（本机回环异步识别进程名并记为 `127.0.0.1 (进程名)`）。`show_id`、`show_method`、`show_path`、`show_status`、`show_gap`、`show_elapsed`、`show_size` 默认开；`show_protocol`、`show_host`、`show_client_ip` 默认关。
  - 列顺序支持直接拖拽表头或在列菜单上下调整（固定区「序号、方法、路径」区域内调序，滚动区其余列区域内调序，记入 `column_order`，菜单内可一键恢复默认）；`column_widths` 停半秒记住（路径默认 `300`），藏起的列不占宽度。
  - 间隔列显示距可见列表上一行的间隔（首条 `0 ms`，过滤后按可见行重算），悬停显示本地 `HH:MM:SS.mmm`（与详情摘要绝对时间一致）；耗时列从请求开始到收完响应（未完显示 `—`，`>= 1s` 用警告色）。
  - 列菜单底部可切换路径展示模式（`path_display`：`自动` / `仅展示 Path` / `域名 + Path` / `完整 URL`，兼容旧 `show_full_url`）与省略位置（`ellipsize`：`head` / `middle` / `tail`，默认 `middle`），悬停显示完整全文。
  - 列表滚动距离底部不超过一行时自动跟随新流量，向上翻滚即暂停跟随。
  - **过滤语法与双过滤**：
    - 过滤框常驻（停半秒写入 `config.toml` 的 `filter`），词间 AND、词内 `|` 或 `,` 表示 OR：支持 `host:` / `domain:`（含 `*.` 通配）、`path:`、`ip:` / `client:` / `app:` / `proc:`、方法精确（含 `TCP`/`TLS`）、状态精确或 `1xx`–`5xx`、`失败`、`grpc:`（`0` / `ok` / `err` / 数值或标准状态名如 `NOT_FOUND`）、`type:` / `ct:`、`body:`（搜请求/响应体与 WS 消息）、`header:`（关键词或 `名=值` / `名:值`）、`note:` / `comment:`、`color:`（`red`/`orange`/`yellow`/`green`/`blue`/`purple`/`any`/`*` 与对应中文色名，支持 `-color:` 否定）、`repeat:` / `repeat:<id>`、`op:` / `gql:` / `operation:`（含 `query` / `mutation` / `subscription` 类型过滤、`anonymous` 与批量数组；详情摘要带 `gql:<操作名>` 徽章）、`pin:`、`mute:`、`slow:`（`>= 1s`）、`-词` 及各类 `-前缀:` 否定词；其余匹配主机、路径或备注。
    - 左栏顶部搜索框用于实时过滤（存在生效主过滤时进入「二次过滤」，右侧提供「并入主过滤」一键去重合并并保存；无主过滤时提供「设为主过滤」固定进顶栏主过滤）。
- **右键菜单、快捷键、行高亮、手动会话与 Watch 自动动作**：
  - 行右键菜单使用临时 `picked` 行跟踪（不暗改当前选中流或清掉草稿），支持复制 URL / cURL / 给 AI、只看、屏蔽、6 色行高亮标记（`FlowColor`：红/橙/黄/绿/蓝/紫，同步支持命令面板切换）、星标、基准、备注、重放、批量重放、编辑重发（断点队首时为编辑请求/响应）、填入 `break`、本地映射与快速规则（其中 Mock 统一拉起内联 Mock 编辑器）。
  - 快捷键：`↑`/`↓` 切换选中（输入框聚焦时保留光标移动）、`Cmd/Ctrl+S` 手动保存当前会话为无损 `.har` 存档（保留行颜色高亮、备注、标记与精确时间戳）、`Cmd/Ctrl+O` 打开外部 `.har` / `.chlsj` 文件至独立只读标签页并支持一键 **「恢复到主会话（Restore to live session）」**、`Cmd/Ctrl+K` 清空会话（5 秒可撤销）、`Cmd/Ctrl+F` 聚焦列表过滤框、`Cmd/Ctrl+R` 重放（`make dev` 可能拦截）、`Cmd/Ctrl+Shift+P` 打开命令面板、`Esc` 收起弹窗/编辑框或退回列表统计视图。
  - **Watch 告警与自动动作**：`WatchRule` 支持在命中流量时除状态栏/Toast 告警外执行 `auto_pin`（自动星标防淘汰）、`auto_color`（自动染行色）、`auto_comment`（自动写备注）及严格限定本机回环地址的 `webhook_url`（`http://` / `https://` 非阻塞通知）。
- **顶栏「过滤」配置面板与预设**：
  - 右对齐弹出层，`max_h` 随 `window_h - 88` 约束、双栏宽在 `680–1360` 自适应（覆盖左栏约 30% 并保留前 70% 固定列）；左侧为完整过滤与快捷开关，右侧为规则编辑器（`#` 注释 + 单行辅助条）与上游/中继接入；底部一整行固定操作栏含预设下拉、历史、名称、导出 TOML、导入/拖拽、新建配置、保存（严格按脏状态控制禁用/启用）。
  - 选中配置或主过滤后顶栏上下文岛呈现 `[✓ <配置/条件>]` 一体化胶囊，仅主过滤非空时支持一键暂停/恢复；配置按钮仅在未保存、规则/断点关闭或语法错误时显示提醒点；代理认证与 `allow_hosts` 归口底栏「安全」弹出，常驻「弱网」条件预设归口底栏（仅激活时在顶栏浮现告警），中继地址归口顶栏「更多 -> 中继设置」。

---

## 2. 列表统计、详情检查器与编辑器

- **列表统计与时序/依赖图**：
  - 未选中流量且列表非空时显示当前列表统计（总请求、总流量、平均耗时、状态分布、最慢请求直达及「生成时序图」）；顶栏「更多」同样提供入口。
  - 支持勾选/全选/反选、「含响应」「含查询参数」开关，生成 Mermaid `sequenceDiagram` 与 `flowchart TD`，提供「瀑布图 / 时序图 / 依赖图 / 源码」四视图（预览行使用 `virtual_list`，>200 条仅预览最近 200 条但复制保留全量）。
- **详情卡片、顶部吸顶摘要与消息**：
  - 选中流量后，详情区顶部固定磨砂 **Sticky Summary Bar**（`MaterialTier::StickyBar`，展现方法、状态、主操作与 URL 预览；在 `TopBottom` 布局下自动折叠为紧凑单行，且视口上下边缘附带 `ui_scroll_edge_fade` 柔和过渡）。下方正文滚动流使用分组圆角卡片层级（`bg_card` + `border_subtle` + `shadow_xs`），依次为概览信息、响应 body、响应头、请求 body（非空或有说明才画）、查询参数、请求头、行级对比、消息。除行级对比外的 6 张内容卡片折叠状态持久化在 `folded_cards`。
  - 失败行状态 `ERR` 并附步骤/猜测原因，进行中 `—`。
  - Body 卡片带常驻字节数徽章、`美化 | 树形 | 原文` 切换（对可解析 JSON 启用 `nsh_base::tree`，默认仅展开根 `$`，支持搜索路径展开与双击复制节点值）、**GraphQL AST 结构化检查器**（[`graphql_inspect/`](../crates/zniff-core/src/graphql_inspect/) 展示 Query / Mutation / Subscription 操作名、变量/实参与 `__schema` 内省摘要卡片）、**gRPC Trailers 与长度前缀多帧解码**（[`grpc.rs`](../crates/zniff-core/src/grpc.rs) 自动保留 `grpc-status`/`grpc-message`、按 5 字节前缀拆解多帧并解压结合 `.proto` 解码）、正文分页（UTF-8 单页 256 KiB「往前/往后」、Hex 4 位行号前 4 KiB 16/32 字节自适应）、内容搜索、`editor` 自动换行高度估算（最多 15 行）、图片原尺寸预览（超 200px 等比缩小）及独立 HTML/Markdown「预览」开关。
  - Head / Query / WS/SSE 消息卡片支持单行悬停透明占位复制（1.4s ✓ 本地确认）+「复制全部」+ 方向/帧类型/关键字筛选，活跃 WebSocket 连接支持**实时发送/重发自定义 WS 帧**（桌面详情消息面板、Web `POST /api/hub` 与 MCP `send_ws_frame`）；Cookie `;` 拆分（`Set-Cookie` 不拆）、头按名称升序美化、原文保序；附带 JWT/时间戳/Base64 解码、5 段耗时拆解条、`diff_view` 行级对比及 **结构化 `JSON 路径`（`JSON Paths` / `json_paths`）** 对比视图。
- **重放、构造、脱敏分享与接入中心**：
  - 「批量重放」支持次数（1–100）、并发（1–20）、间隔 ms，结果带 `repeat:<id> (i/N)` 备注。
  - 「构造请求 / 编辑重发」支持 **`multipart/form-data`（Text / File 分段构建器）** 与含 `-F`/`--form` 在内的 `curl` 命令智能解析粘贴、`Cmd/Ctrl+Enter` 发送、`Enter` 发单行 URL；停在断点时可改请求/响应后「放行」，支持队列点击置顶（`BREAK_QUEUE_CAP = 8`，队首 60s 超时放行）或「丢弃」（`ERR · 断点丢弃`）。
  - 详情「更多」内置 11 种代码/结构体片段导出；列表顶部工具栏右侧常驻显示 `统计 <过滤数 / 总数>`（点击退回列表统计视图）；顶栏「更多」提供导出 `[HAR][HTML][PCAP]`（[`pcap.rs`](../crates/zniff-core/src/pcap.rs) 纯 Rust 生成 `LINKTYPE_RAW (101)` `.pcap`）、`OpenAPI [JSON][YAML][复制]`、脱敏开关与 `diff_view` 预览、实时分享 `[15m][1h][8h]`、免配 `[浏览器][终端][ADB]`、`SSLKEYLOGFILE` 开关（`--ssl-keylog` / `ZNIFF_SSLKEYLOGFILE`）、复制配置 `[代理环境][MCP]`、证书、`检查更新`、`导出诊断包`、`清空未星标`（置灰 + 二次确认）与语言/等宽字体切换。
  - **接入中心（Connect Hub）**：集中收口桌面免配三件套、**按进程透明抓包**（macOS `NETransparentProxyProvider` / Linux `eBPF` / Windows `WinDivert`）、跨平台桌面 **「启动应用抓包 / Launch App with Proxy」**（无需驱动，选择任意可执行文件或 macOS `.app` 并注入代理环境变量、`zniff-jvm-truststore.p12` 与 Chromium SPKI 参数）、**Docker 容器抓包卡片**（`docker run` / `docker-compose.yml` / CA 信任，支持一键开启 `0.0.0.0` 与 Linux `host-gateway`）、**语言运行时 CA 与代理变量卡片**（`JVM` / `Python` / `Node` / `Go` / `cURL`，复制 `JVM` 或打开代理终端时由 [`jvm_trust.rs`](../app/src/jvm_trust.rs) 自动构建/缓存合并 `cacerts` 与 `zniff CA` 的 `zniff-jvm-truststore.p12`，缺失 JDK 时无缝回落纯 Rust PKCS#12），以及移动端扫码 / ADB / iOS 模拟器接入。

---

## 3. 证书管理、配色、语言与字体

- **证书与环境注入**：
  - 根 CA 名 `zniff CA`（移除时同时清理旧名 `Snoop CA`）；区分 `NotInstalled` / `InstalledUntrusted` / `Trusted`，自动探测本机外部代理根证书并支持一键复用。
  - macOS 支持 `xcrun simctl` 向全部运行中 `Booted` 模拟器注入证书与代理并在停抓包/退出时恢复；Linux 提供发行版 `trust anchor` / `update-ca-*` 复制命令。
- **材质分层、配色、设置窗口、双语与字体**：
  - 所有表面通过 `AdaptiveColor::rgb` 分层（背景、Chrome、列表、斑马纹、选中行、卡片、代码框），满足 WCAG AA 对比度门禁；方法徽章与状态码使用独立语义色。
  - **桌面材质与无障碍透明度**：macOS 上 `main`、`settings`、`scripts` 三个桌面窗口启用透明窗口属性及原生 `BehindWindow` `NSVisualEffectView`（`Sidebar` / `Titlebar`）材质；主列表 `DataTable`、详情卡片、编辑器与底栏保持实底；浮层按 `MaterialTier`（`Tooltip`/`Popover`/`Sheet`/`Modal`/`StickyBar`）分级并经 `InsideModalSurface` 禁止弹窗内叠加磨砂。设置窗口采用 macOS 系统设置风格（`TitleBarStyle::Hidden`、全高侧栏材质、无边框 `.follow` 滑动导航与 Grouped Inset 卡片），「通用」提供持久化 `reduce_transparency`「降低透明度」开关以一键退化为高对比度实底，参见 [ADR-0002](./adr/0002-apple-design-ui-architecture.md)。
  - **光学字号与双因子缩放**：通过 `TypeRole`（`Title`/`Heading`/`Body`/`Label`/`Caption`/`Mono`）绑定字号、逆行高与字距；`scaled_px` 融合应用内 `ui_zoom` 与系统 `font_scale()`（总倍率限幅 `0.8–1.6x`，`0.5pt` 网格对齐），顶栏/控制条使用 `scaled_chrome_px`（限幅 `0.85–1.15x` 防工具栏拥挤溢出）。
  - **物理动效体系**：点击与导航切换使用严格临界阻尼弹簧（`damping = 1.0` 无过冲），手势惯性使用轻弹弹簧（`0.82`）；`Popover`/`Menu` 按 `(placement, align)` 边缘锚定 + `5pt` 方向位移；弹窗支持 110ms 可打断对称退场（`reduce_motion()` 下同步卸载）；分段控件使用 `.follow` 滑动指示胶囊。
  - 文案一律使用 `tr(zh, en)`（持有 `Lang` 的非 UI 路径用 `t(lang, zh, en)`）；错误原因经 `localize_error` 展示；`/zniff` 依据 `Accept-Language` 选择中文/英文。
  - 默认打包 JetBrains Mono NL（4 字重，`app/assets/fonts/` zlib 压缩嵌入，无头 `--no-default-features` 不嵌入），通过 `font_mono` token 全局下发；「系统」开关记入 `system_mono_font = true`。

---

## 4. 抓包内核、会话管理、规则与旁路处理

- **传输、TLS 与会话存储**：
  - 不使用 `hudsucker`，直接使用 `hyper` + `rustls` + `tokio`；跟随 ClientHello ALPN；TLS 探测失败关闭原连接并新开 TCP 放行原始 ClientHello，ServerHello 前失败转 TCP 隧道（开启「隧道失败」开关后入列表），ServerHello 后仅报错。
  - **非 HTTP 自定义 TCP / TLS 透传可观测性**：对直通白名单（`method = CONNECT`）、明文/服务端先发包 TCP（非 `443`/`8443` 端口 `1s` 空闲探测回退，`method = TCP`）、非 HTTP ALPN（直接加密透传、`method = TLS`、不采正文样本）以及已解密但首包非 HTTP/1.1 的 TLS 连接（`method = TLS`，可一键 `Bypass TLS` 加入直通）统一以 `Protocol::Tunnel` 透明转发并记录实时字节计数与耗时；其中纯 TCP 与已解密非 HTTP TLS 按双向各采样前 4 KB（不写入 `zniff-spill`），列表展示中性「隧道…」/「隧道」状态并支持 `method:TCP,TLS` 过滤。此类 `TCP`/`TLS` 连接照常记录在会话中但默认不在列表展示（`show_non_http = false`），开关收纳在列表「列」设置菜单底部、设置页「网络与上游」与命令面板中；仅当会话实际捕获到非 HTTP 连接或开关处于开启态时，列表过滤栏旁按需浮现紧凑的 `非 HTTP` / `Non-HTTP` 状态胶囊（带隐藏计数角标）。
  - 旁路反序解压记录：单条正文上限可在 `1..=16 MB` 间配置（`max_body_mb`，默认 `1 MB`，移动 `PacketTunnel` 扩展固定为 `1 MB`；记入 `config.toml` 并支持 `--web` `set_max_body_mb` 热更新）；未星标 >16 KB（`INLINE_BODY_CAP`）顺序落盘至临时 `zniff-spill/` 环形分片（单分片 64 MB `SPILL_SEGMENT_CAP`，最多 8 片 `SPILL_MAX_SEGMENTS` 共 512 MB，闲置 30m `SPILL_SEGMENT_TTL` 回收，Unix 启动即 unlink 匿名化），点详情/导出/重放/`body:` 时 `pread` 读取。内存上限 256 MB（`SESSION_CAP`），星标最多 32 条（`PIN_CAP`）且不参与淘汰。
  - WebSocket 旁路解析（剥离 `Sec-WebSocket-Extensions`，支持实时注入帧与 `ws-replace` 改写），WS/SSE 消息上限 200 条或 256 KB；清空会话不重置单调递增 `id`。
  - **统一抓包监听器（HTTP + SOCKS5 多路复用）**：默认监听 `127.0.0.1:8877`（`listen_port` 禁 `0`），`listen_all` 开启绑 `0.0.0.0`；同一抓包端口依据首字节 `0x05` 自动识别并多路复用 **入站 SOCKS5（RFC 1928 + RFC 1929 `proxy_auth`）** 与显式 HTTP/CONNECT。桌面按进程透明抓包跨三端覆盖 **macOS `NETransparentProxyProvider`**（`macos/transparent-proxy/`）、**Linux cgroup v2 `eBPF`**（`linux/ebpf/`）与 **Windows `WinDivert`**（`windows/transparent-proxy/` `zniff-win-helper`，需管理员权限与 `WinDivert.dll` / `WinDivert64.sys`）。底栏「扫码」弹框展示网卡选择（优先公网 IPv4，避开隧道与 `198.18.0.0/15`）、二维码与 iOS/Android 同步步骤。
- **准入、直通、上游池与规则引擎**：
  - `bypass` 支持 `*` 与 `only:`；`allow_hosts` 支持 `--strict-allow-hosts` / `ZNIFF_STRICT_ALLOW_HOSTS=1`（Docker 默认开启），优先级 `--allow-hosts` > 非空环境变量 > `config.toml`（CLI/Env 锁定只读，拦截 `CONNECT`/SNI/HTTP/`map-remote`/重放及 `/proxy.pac`，豁免 `/zniff` 等本地路由）。
  - `upstream_proxy` 支持 HTTP/HTTPS、`socks5://`/`socks5h://` 及 **`ntlm://[DOMAIN\]user:pass@host:port` NTLMv2 认证**（凭据自动脱敏并注入认证头）；配合单主机 `upstream` 规则可按域名覆盖全局上游或显式 `direct` 直连；HTTP/1 明文 & HTTP/2（每源站最多 16 条缓存，45s 空闲过期）连接池；重放独立建连，支持按源协议或构造请求 ALPN 协商 H2/H1。
  - **21 类规则生效顺序**：终点规则（`map-local`、`map-remote`、`replay-har`、`break`、`break-res`、`block`）按首次命中执行；叠加/域名规则（`delay`、`<30s>`、`throttle`、`cert`、`client-cert`、`resolve`/`dns`/`hosts`、`upstream`、`header`、`query`、`cors`、`no-cache`、`replace`、`json`、`ws-replace`、`webhook`、`proto`）可累加；支持 `op=` GraphQL 操作名过滤与 `{{...}}` 动态模板变量（含 `HMAC-SHA256` 等）；支持目录静态 `map-local` + `fallback`、`replay-har <host[/path]> "<file.har>" [fallback]` 离线 HAR 自动响应、本机回环 `webhook`（转发期改写，严格使用 `webhook` 关键词）、零依赖 `.proto` 解码与 OpenAPI 3.0.3 导出。
  - **TypeScript / TSX 脚本（`<data_dir>/scripts/*.tsx|*.ts`、`zniff-script.d.ts`、`[[scripts]]`）**：与规则彻底解耦，提供独立可调尺寸的「脚本」窗口（桌面 `desktop::window().id("scripts")` 默认 `1040×700`，`wasm32` 为约 92% 视口自适应弹窗；经顶栏「脚本」、`更多 → 脚本…` 或命令面板 `open_scripts` / `init_scripts` / `run_script:<id>` 进入）。脚本在源码中通过 `export const meta = { name?, match?, timeoutMs? }` 声明匹配范围（复用 `rules/` 主机/路径匹配语义）与超时（`10..=10000 ms`），`config.toml`（`[[scripts]]`）仅持久化 `id`、`enabled`、`vars`（静默忽略旧版 `[[script_hooks]]`；检测到非空旧 `<data_dir>/hooks/` 时仅显示非阻塞迁移提示）。职责由导出函数自动推断，三类角色经后台沙箱化 QuickJS 工作池按需执行：
    - **改包器（Interceptor）**：导出 `onRequest(ctx)` / `onResponse(ctx)`，受 `rules_enabled` 统一门控并在固定顺序（**Rules / Webhook → Script Interceptor**）执行；支持 `ctx.header(name)` / `ctx.query` / `.text()` / `.json()` / `.form()` 与 `method` / `path` / `query` / `headers` / `setHeaders` / `body` / `json` / `form` / `comment` / `respondWith` 增量改包，不生成详情 `view`。
    - **解析器（Inspector）**：导出单次全流量 `inspect(ctx)`（含 `ctx.req` 与 `ctx.res`，均提供大小写无关 `header(name)`），**独立于 `rules_enabled`**（关闭规则、离线查看与导入 HAR 同样执行），经旁路 LRU 缓存（`<= 64` 条 / `<= 4 MiB`）输出 `{ overview?, request?, response? }`（每槽位仅用 `{ view }`，无 `cards` 别名），分别只读插入在详情概览、请求正文正下方与响应正文正下方，不隐藏任何原始报文；`zniff --web` 经 `GET /api/flows/{id}` 的 `inspect` 字段同步渲染，`wasm32` 浏览器端零 JS 引擎增量。
    - **动作（Action）**：导出 `onAction(ctx)`（`{ filter, selectedId, flowIds?, vars }`），在「脚本」窗口、命令面板、Web `POST /api/scripts`（`op: "run"`）或 MCP `run_script` 按需运行，返回 `{ summary?, view }` 并弹出原生 `dialog()` 报告或输出给 Web/MCP。
    - 复用 `"zniff/script"` 声明的 `14` 个 TSX 声明式组件（`<Section>`/`<KeyValue>`/`<Badge>`/`<Code>`/`<View>`/`<Row>`/`<Col>`/`<Text>`/`<Divider>`/`<Callout>`/`<Table>`/`<Collapsible>`/`<Tabs>`/`<Tab>`，零 JS 常驻交互 `copyValue`/`selectFlowId`/`setFilter`）与内置冻结对象 `$` / `zniff`（`$.flows.*` ID-first 读写与 `zniff-spill` 按需 `pread`、`$.codec.*` UTF-8/Base64/Base64URL/Hex/URL/Form-URL/`gzip`/`deflate`/`zlib`/`zstd`/`brotliDecompress`/`crc32`/`jwtDecode`/`protobufDecodeWire`、`$.crypto.*` MD5/SHA-1/256/384/512 及 HMAC `*Hex`、AES-GCM/ChaCha20-Poly1305、AES-CBC PKCS#7、PBKDF2/HKDF、`timingSafeEqual`/`randomBytes`/`uuidV4`）。

---

## 5. 分享、中继、`zniff --web` 与发布更新

- **本地分享与中继**：
  - 「实时分享」生成 `/s/{uuid}`（仅同时存在一条，支持 `15m`/`1h`/`8h`，`flows.json` 按 `Accept-Encoding` gzip 压缩）。
  - 配置合法 `relay_url` + 单词 `relay_token` 后每秒向中继推流（单份 <= 32 MiB，最长 8h），`zniff --relay`（可配 `--view-auth`）或另一端「接收中继」通过本监听端口 origin-form / exact absolute-form 接收并在列表中标注 `中继 <8位hex>`。只读查看器 HTML 与「导出 HTML」共用同一套前端查看器。
  - **伴生 HTML 视觉与手势对齐**：`/zniff` 安装向导与 `/s/{uuid}` / 导出 HTML 查看器同步 Apple 中性色阶、磨砂顶栏/摘要卡/弹出菜单（`backdrop-filter`）、`:active` 微缩反馈、`prefers-reduced-motion` / `prefers-reduced-transparency` / `prefers-contrast: more` 响应式媒体查询，以及基于 Pointer Events 1:1 跟手、`rubberband` 阻尼与 `project(v, 0.998)` 惯性投射的移动端底部抽屉关闭手势。
- **Web 操作台与无头部署**：
  - `zniff --web`（默认 `127.0.0.1:8080`）不开窗、不改系统代理，抓包端口仅在操作台点击开始后绑定；通过 `nsh package --target web` 编译 `app/.nsh/web` 提供完整界面；`/api/flows` 支持 `?before_id=&limit=` 游标分页（返回 `next_before_id`）向历史加载超出首批 `2000` 条的记录，并开放 `/api/export.pcap`、`send_ws_frame` 与 `set_max_body_mb`；内置 JSON-RPC 2.0 `POST /mcp` 与 `--mcp` 现提供 **16 个 Tools**（含 `send_ws_frame`、`diff_flows`、`mock_flow` 等）、**2 个 Resources** 与 **1 个 Prompt**；支持 `--relay` 伴生中继端口（默认 `8879`）、`--no-capture` 及 4 端口隔离认证（`web_auth` / `proxy_auth` / `relay_token` / `relay_view_auth`）；Docker 镜像以 `--no-default-features` 构建（默认 `ZNIFF_DATA_DIR=/data`）。
- **反向代理中间人模式（`--reverse` / `/api/reverse`）**：
  - 面向客户端无法配置系统代理或受限于证书绑定的场景（`Client -> 前置 Nginx/网关 TLS 终结 -> zniff 反向代理 -> 上游 HTTP/HTTPS`）。
  - 通过 `--reverse <route>`（可重复，支持 `https://...` 默认上游、`host -> url`、`* -> url`、`*.domain -> url`，可选 `preserve-host` 保留入站 `Host` 与源站 TLS SNI 并拨号目标 `host:port`）、`--reverse-port <port>`（默认 `8880`，独立于 `8080`/`8877`/`8879`）、`--reverse-bind <ip>`（对应环境变量 `ZNIFF_REVERSE` / `ZNIFF_REVERSE_PORT` / `ZNIFF_REVERSE_BIND`）启动即监听，亦可在桌面端与 `--web` 的 **设置 → 网络与上游** 卡片或 `GET/POST /api/reverse` 热更新路由（无需重启）与启停/改端口。
  - 入站仅接受明文 HTTP/1.1 与 WebSocket Upgrade；不走 `/zniff` / `/proxy.pac` 本地路由劫持，也不触发正向 `proxy_auth`；非 `101` 响应统一以 `Connection: close` 返回给前置网关，并完整经过全部规则、断点、脚本（Interceptor 改包与 Inspector TSX 解析）、HAR/HTML 导出与重放链路。
- **系统代理、更新与打包**：
  - 默认不改系统代理；仅 `use_system_proxy` 开启且主动抓包期间改动并在 `proxy-snapshot.toml` 留存现场，异常退出后启动时通过 `restore_if_dirty()` 恢复。
  - 自动更新每 2 天（`AUTO_CHECK_EVERY`）检查 Releases、强制校验 `SHA256SUMS` 并执行 macOS DMG / Linux tar.gz / Windows zip 原地替换重启；macOS 由 `sign_and_package_macos.sh --embed-sysext` 打包 Universal `.app`（含 `NETransparentProxyProvider` System Extension），CLI 由 `make release-cli` 构建。

---

## 6. iOS / Android 移动客户端（zniff-mobile）

- **跨端架构与自适应壳层**：
  - iOS / Android / Mac Catalyst 共用 `crates/zniff-mobile`（`MobileApp`）与 `crates/zniff-ui` `Density::Touch` 设计语言；`< 768pt` 手机/紧凑宽度走原生 `TabBar` + `NavStack`，`>= 768pt` 平板宽屏走 `SplitView` 双栏布局。
  - Touch 控件绘制高度分层：`Xs 28pt` / `Sm 34pt` / `Md 44pt` 胶囊按钮与 `44pt` 输入框（`12pt` 圆角），小胶囊与分段控件经 `touch_hit_slop` 补足 `>= 44pt` 命中区；页面严格区分普通列表（纯白/纯黑 `bg_plain` 满宽行 + 缩进 `0.5pt` 分隔线）与分组设置（`bg_grouped` + `14pt` 无描边 `ui_inset_group`）。
- **四大一级标签页与原生交互**：
  - **抓包（Capture）**：顶部 36pt 搜索触发胶囊 + 34pt「开始抓包 / 停止」按钮与 `8pt` 脉动状态行；全宽两行流量列表（无卡片、无外描边、`2xx/3xx` 无底色纯色状态码、仅平板分栏保留选中底色）支持下拉刷新与状态感知空态；右上角 `…` 原生导航菜单收容「刷新」「导出 HAR」「清空会话…」（走系统 `confirm_destructive` 确认）；过滤使用系统 Grabber 底部 Sheet（`Medium` / `Large`），顶部「重置 / 过滤 / 应用」，正文为语法自动补全框、`Quick Presets` toggle group 胶囊与直接铺放的 `Hosts` chips。
  - **请求详情（Detail）与重放（Edit & Resend）**：顶部分段按流能力动态隐藏不适用的「消息」或「LLM」（切到不含 LLM/消息的流时自动复位至「概览」）；`Overview` / `Headers` / `Body`（整宽 Req/Res 切换 + 36pt 搜索胶囊 + JSON 树/只读代码视图）/ `Messages` / `LLM` 全采用原生分组卡片；右上角导航栏放「星标」与 `…`（「复制 cURL」「复制 URL」「导出 HAR」），底栏仅保留单个整宽 `44pt`「编辑并重放」按钮，打开 `Large` 高度底部重放 Sheet（横向 HTTP 方法胶囊 + URL/Headers/Body 分组表单 + 右上「发送」）。
  - **规则（Rules）与桌面桥接引导**：移除重复说明卡与大按钮，聚焦「规则分组」开关列表、**TSX 脚本与交互式断点桌面桥接引导卡**（`ui_inset_group`，实时显示 `Bridge Active / 桌面桥接已开启` 状态或提供一键 `Open Sync / 前往协同开启` 跳转 `协同` 页；同步展示在 `Detail -> Overview` 中）、横向滚动 `Quick Insert`（带 `+` 图标胶囊）与内联语法提示的纯 Rust 规则编辑器；右上角原生导航「应用」按钮下发规则，`…` 菜单提供带确认的「清空规则…」。
  - **协同（Sync）与设置（Settings）**：未配对时展示居中引导 Hero（「扫码配对」单一蓝底主按钮）+「局域网内的桌面」mDNS 发现列表 +「手动配对」卡片；已配对后切换为实例信息、「桌面桥接抓包」开关、双向同步行组与独立红色「解除配对」。设置页含「HTTPS 证书」（状态点、CA 名称、整行可点击复制的两行 SHA-256 指纹 + `Glyph::Check` 确认、探针与 4 项动作行及 `.p12` `Large` Sheet）、「会话」与「外观」（整宽主题切换、降低透明度、`Language` 弹出 Action Sheet、`-`/`+` 字体缩放）。
