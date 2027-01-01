# zniff 已知限制与行为边界

> 返回 [文档索引](./README.md) · 产品取舍决策见 [产品与架构决策记录 (ADR)](./open-questions.md) · 规则语法见 [规则与配置指南](./rules-zh.md)

本文档维护 **zniff（当前基线 `v0.9.0` / `nsh 0.12.0`）** 明确接受的架构边界、平台限制与关键行为约束。核心阶段与演进能力已全部落地，见文末[已落地里程碑速查](#6-已落地里程碑速查)。

---

## 1. 明确不做的边界（Non-Goals）

以下能力超出 `zniff` 的轻量单进程显式 HTTP 代理定位，除非明确提出新需求，否则不纳入实现：

- **HTTP/3 与 QUIC**：UDP 流量不经过显式 HTTP 代理。
- **反向代理仅接明文 HTTP/1.1 + WebSocket 入站**：`zniff --reverse`（默认端口 `8880`）定位为紧跟 Nginx/网关 HTTPS 终结之后的中间人抓包/改包层，不在反代端口直接终结入站 TLS；出站上游完整支持 HTTP/HTTPS 与 WebSocket。
- **透明代理（TUN/TAP）与网卡级随机丢包模拟**：
  - **桌面端**保持显式 HTTP(S)/SOCKS5 代理 + 按进程透明抓包系统扩展（`macos/transparent-proxy/`、`linux/ebpf/`、`windows/transparent-proxy/`）+ 跨平台 **「启动应用抓包」**（`app_launcher.rs`），不引入桌面全局 TUN/TAP 虚拟网卡；
  - **移动端（iOS / Android）**因手机框架常忽略系统 HTTP 代理，采用本地 TUN VPN + 用户态 TCP/IP 栈（`crates/zniff-tun`，基于 `smoltcp`）接入 `zniff-core` MITM 内核 + 跨进程非 `unlink` 共享环形分片日志（`crates/zniff-core/src/ring_log.rs`，依然**零 SQLite**）；UDP 流量（除 FakeDNS / DNS 嗅探外）直通，两端均不做内核层丢包/乱序模拟（应用层带宽限流已由 `throttle` 规则覆盖）。
- **Firefox 证书库**：Firefox 默认不代理 `localhost` 且使用独立证书库；验收浏览器为 Chrome、Safari、Edge（及免证书隔离 Chromium）。
- **SQLite 持久化会话与 cyberapi**：零 SQLite；桌面端会话为内存 + `zniff-spill/` 临时匿名环形分片（重启清空），移动端为共享目录固定配额环形分片日志（`ring_log`，单活动会话留存直到手动清空推进 `epoch` 或被环形覆盖，长期留档靠导出 HAR 或推流桌面）。
- **重型脚本运行时与抓包热路径内嵌脚本（Node / Python / `nsh-engine/js` / `swc` / `oxc`）**：代理转发与 10k/100k 列表热路径不跑未命中脚本（动态改写继续使用纯 Rust `rule_vars.rs` + 本机回环 `webhook`）；轻量沙箱 `quickjs-jit` 懒加载后台池仅存在于非 `wasm32` 的桌面/服务端 `app/`（布局限 `8 MiB / 25 ms`，按需包脚本限 `16 MiB` 内存、Interceptor 默认 `80 ms`、Inspector/Action 默认 `2000 ms`、允许范围 `10..=10000 ms`，连续超时 3 次自动熔断，闲置 60s 或最小化到托盘回收），保持 `wasm32` 与 iOS/Android 移动端（App Store 禁 JIT / `crates/*` 零 `quickjs-jit`）**0 B JS VM**。
- **正则（Regex）过滤与正则替换**：多域名 OR、多 Path 前缀 OR 与 `*` 通配已覆盖绝大多数场景，避免正则转义负担与全量流量匹配开销。
- **非 JSON 任意类型推导与重型树对比编辑**：详情正文支持交互式 JSON 树形视图，**基准对比（Diff）**除 URL / 请求头 / 请求体 / 响应头 / 响应体的行级对比（每边上限 200 行）外已支持结构化 **`JSON 路径`（`JSON Paths` / `json_paths`）** 键路径对比与 MCP `diff_flows`，但仍不做非 JSON 响应的 TypeScript / Rust 类型推导或三方合并编辑器。
- **超限正文的改写与断点缓冲**：默认 `BODY_CAP = 1 MB`（桌面/服务端可通过 `max_body_mb` 配置为 **`1..=16 MB`**，移动 `PacketTunnel` 扩展因 Jetsam 约束固定为 `1 MB`）；超过当前上限的响应体在 `replace` / `json` 改写、响应断点、`webhook` 与脚本 `Interceptor` 中保持流式直通，不做无限内存缓冲。
- **shell 全量 cURL 与 `jsAppend://` 专用语法**：粘贴 cURL 支持行尾 `\`、`$'...'`、`--json`、`-G`/`--get`、`-I`/`--head`、多段 `-d` 以及 **`-F`/`--form`（`multipart/form-data` Text 与 File 分段）**，仍不执行 shell 命令替换或非标准专有注入语法；网页脚本注入请直接使用 `replace ... res </body> -> ...`。
- **完整表格行规则编辑器与拖拽排序**：规则区保持纯文本一行一条（配合行号校验与单行辅助条：单行 `#` 启停、回填快速添加表单、删除），不拆成重型表格行编辑器。

---

## 2. 资源上限与存储边界

| 维度 | 当前上限 / 行为 | 说明 |
| :--- | :--- | :--- |
| **单条正文记录上限 (`BODY_CAP`)** | 默认 `1 MB`（可配 `1..=16 MB`） | 通过 `max_body_mb`（`config.toml` / 设置 / Web `set_max_body_mb`）在 `1..=16 MB` 间调整，超出安全截断；移动 `PacketTunnel` 扩展固定为 `1 MB`；仅未截断的非空图片触发预览。 |
| **大体积正文落盘 (`INLINE_BODY_CAP`)** | `> 16 KB`（已完成且未星标） | 顺序追加至系统临时目录 `zniff-spill/` 环形分片（单分片 `64 MB`，最多 8 分片共 `512 MB`，闲置 30 分钟回收；Unix 打开后立即 `unlink` 确保强杀由内核回收）。 |
| **内存会话上限 (`SESSION_CAP`)** | `256 MB` | 超出时淘汰最旧的未星标流量；线字节与 WebSocket 消息文本不计入该上限。 |
| **星标保护上限 (`PIN_CAP`)** | 最多 `32` 条 | 加星标时若正文已落盘会提回内存并豁免淘汰，因此星标集合可使总内存略超 `256 MB`。 |
| **WebSocket / SSE 消息上限** | `200` 条或 `256 KB` 文本 | 单条流量内超限后停止追加，不切断连接转发。 |
| **正文展示窗口 (`PREVIEW_CAP`)** | UTF-8 `256 KB`/页；二进制 `4 KB` 十六进制 | UTF-8 支持标题栏「往前 / 往后」按字符边界翻阅至 `1 MB`；复制与另存均基于完整记录原文。 |
| **Web 操作台列表 (`MAX_LIST` + 游标分页)** | 首批 `2000` 条 + `before_id` 游标分页 | `/api/flows` 默认返回最近至多 `2000` 条（`?filter=` 服务端全字段过滤），并支持 `?before_id=&limit=`（返回 `next_before_id`）加载更早历史流量；导出支持 `/api/export.har`、`/api/export.html`、`/api/export.pcap`、`/api/export.openapi.json`、`/api/export.openapi.yaml` 及 `/api/flows/{id}/body`。 |
| **实时分享 (`flows.json`)** | 保留最近 `400` 条 | 超过 `16 KB` 的落盘正文在点选详情或基准对比时经 `/s/{uuid}/flows/{id}.json` 按需加载。 |
| **配置预设与历史** | 预设最多 `16` 条；历史 `10` 条 | 分别存储在 `config.toml` 的 `saved_profiles` 与 `profile_history`；主过滤与布局等高频变更防抖半秒落盘。 |
| **规则分组与构造历史** | 规则组最多 `32` 组；构造历史最多 `20` 条 | 分别存储在 `config.toml` 的 `rule_groups` 与 `compose_history`；工作区 `rules` 优先级高于启用的规则组。 |
| **开发模式配置隔离** | `config.dev.toml` / 端口 `8878` | `debug_assertions`（非单测）或 `ZNIFF_DEV=1` 自动隔离配置与代理快照，共用 `ca.crt`/`ca.key`。 |

---

## 3. 平台与环境限制

### 3.1 桌面系统代理与证书

- **系统代理默认关闭**：仅当「更多 → 系统代理」打开时，点击「开始」才改写系统代理；若上次关闭窗口时处于抓包状态，下次启动会自动恢复抓包。
- **外部根证书自动探测与复用（`external_ca.rs`）**：桌面端可自动探测本机已安装且受信任的 **Whistle**、**mitmproxy**、**mkcert**、**Proxyman** 根证书及私钥并在界面一键切换复用（记入 `config.toml` 的 `external_ca`）；未检测到、未受信任或选回内置证书时均回退至本地 `zniff CA`。
- **macOS**：
  - `security add-trusted-cert` 可能需要用户弹窗确认；信任状态结合 `security find-certificate` 与 `security verify-cert -c <ca.crt> -L` 区分「未安装」「已安装但未信任」「已信任」（移除时一并清理旧名 `Snoop CA`）。
  - 带密码认证的系统代理无法经 `networksetup` 读回密码，停止抓包后密码项可能恢复不完整。
  - iOS 模拟器支持通过 `xcrun simctl` 向全部 `Booted` 模拟器写入信任根证书并设置代理（退出或停抓包时自动清理）；模拟器内 App 需重启读取新代理，真机仍需手动安装证书并配置 Wi-Fi 代理。
- **Windows**：系统代理仅修改当前用户的 **WinINET**，不改 **WinHTTP**；证书检测/移除使用 `certutil -user -verifystore / -delstore Root`。
- **Linux**：
  - 仅 GNOME 支持自动改写系统代理；非 GNOME 环境开启「系统代理」时仅启动监听并在状态栏提示手动指向 `127.0.0.1:<端口>`。
  - 证书管理默认操作 Chromium 系 NSS 库（`~/.pki/nssdb`），不直接改写系统 `/etc/ssl/certs`；菜单提供按发行版生成的系统证书命令一键复制。
- **窗口状态恢复**：窗口宽高（默认 `1200×760`）、屏幕坐标（`window_x` / `window_y`）、显示器标识（`window_display_id`）及窗口模式（`window_mode`：normal / maximized / fullscreen）均通过 `nsh_core::element::desktop::window_state()` 防抖半秒持久化，并在启动时由 `MainWindowOptions` 恢复；若上次记录的显示器已拔出，自动居中回落主屏。

### 3.2 Web 操作台（`zniff --web` / `wasm32`）

- Web 端与桌面端共用同一份 `App`（编译为 Wasm，由 `make web` 从 `app/.nsh/web` 提供；缺少产物目录时回落内置最小应急页）。
- 浏览器不直接抓包、不修改系统代理，也不暴露拉起本地外部进程的入口（如免证书浏览器/终端/`adb`/批量本地 Mock 落盘）；抓包端口仅在点击「开始」后由 `zniff --web` 服务端绑定。
- `wasm32` 目标不可直接调用 `std::env::temp_dir()`、`std::process::id()`、`SystemTime::now()` 或 `Instant::now()`；墙钟统一经 `clock::now()` 封装，大正文环形落盘仅在服务端/桌面进程执行。

### 3.3 自动更新（`updater.rs`）

- 仅从 **GitHub Releases** 检测与下载（已移除 Gitee 回退），全平台强制校验 Release 附带的 `SHA256SUMS`——缺失清单、缺少对应安装包条目或哈希不匹配一律拒绝安装并清理临时下载文件。

### 3.4 移动端（iOS / Android）v1 边界与平台约束

- **v1 明确裁剪的能力**：
  - **无 QuickJS TSX 脚本**：遵循 iOS App Store 禁 JIT（W+X 内存页）红线与包体隔离原则，移动端不打包也不运行 `Interceptor` / `Inspector` / `Action` TSX 脚本（`crates/*` 零 `quickjs-jit`），规则改写仅执行纯 Rust 声明式规则引擎。
  - **无本机交互式断点暂停队列**：避免 App 退入后台后断点挂起阻塞系统或其它应用联网；需要交互式断点、TSX 脚本或 MCP 分析时，可在 `规则` 或 `详情概览` 通过桌面桥接引导卡一键前往「协同」开启「**桌面桥接模式**（`DesktopBridge`）」将移动 VPN 流量安全隧道转发至已配对桌面端处理。
  - **无桌面专属服务端工具**：移动端不包含 `--reverse` 反向代理、内置 `mcp` 服务端、外部根证书探测复用及自更新器（应用升级走商店/Release 渠道）。
- **Android `play` vs `github` 双变体权限边界**：
  - **`play` Flavor（Google Play 上架）**：严守 Google Play `VpnService` 政策与最小权限原则，**不申请 `QUERY_ALL_PACKAGES`**，仅支持全设备抓包、手动输入包名或声明可见的调试包名过滤；证书仅提供非 Root `KeyChain.createInstallIntent()` 用户证书安装与 `network_security_config.xml` 引导。
  - **`github` Flavor（GitHub Releases 独立 APK）**：声明 `QUERY_ALL_PACKAGES` 提供完整已安装应用选择器，并开放可选 Root / Magisk / Shizuku 系统证书助手（生成适配 Android 14+ Conscrypt APEX `/apex/com.android.conscrypt/cacerts` 的 `<hash>.0` 挂载脚本）。
- **iOS PacketTunnel（`50 MB`）内存预算与自动直通降级**：
  - `NEPacketTunnelProvider`（`dev.zniff.app.tunnel`）受系统约 **50 MB** Jetsam 内存硬限制。扩展进程启用 `ProxyLimits::mobile_extension()`（`session_cap = 0`、单请求体缓冲上限 `1 MB`、上游连接池上限 `16` 条、默认 `1` worker 线程）与跨进程 `RingLogSink`（默认 `16 MiB` 分片 / `128 MiB` 总配额，`> 16 KiB` 正文分块写盘，`0` 历史会话常驻内存）。
  - 运行时通过 `os_proc_available_memory()` 与 `task_vm_info` RSS 持续上报迟滞监控（默认在 `rss >= 32 MiB` 或可用内存 `< 15 MiB` 时触发内存压力，回落至 `rss < 24 MiB` 且可用内存 `>= 20 MiB` 恢复；`Hub` 阈值 `35 MiB`）：进入压力态后自动将 TCP 缓冲由 `16 KiB` 收紧为 `4 KiB`、减半活跃流上限，并将新连接自动降级为隧道直通（`TUNNEL_NOTICE_MEMORY_PRESSURE`）以防触发 Jetsam 强杀。

---

## 4. 代理内核、TLS 与规则边界

### 4.1 连接池、HTTP/2 与重放

- **上游代理与入站多路复用**：未配 `upstream_proxy`（且未命中单主机 `upstream` 规则）时直连源站（不走系统代理）；支持 HTTP/CONNECT、`socks5://` / `socks5h://`（RFC 1928 + RFC 1929）及 **`ntlm://[DOMAIN\]user:pass@host:port`（纯 Rust NTLMv2 认证）**，且支持在规则中按主机覆盖全局上游。抓包监听端口同一端口按首字节自动多路复用显式 HTTP/CONNECT 与入站 SOCKS5。配置 `proxy_auth`（或 `--proxy-auth` / `ZNIFF_PROXY_AUTH`）后，抓包端口要求 HTTP Basic `Proxy-Authorization` 或 SOCKS5 用户名/密码认证（失败回 `407`/拒绝握手且不写入会话，转发前剥离代理认证头；`/zniff`、`/zniff-ca.crt`、`/proxy.pac`、`/zniff.pac`、`/s/{uuid}`、`/r/{uuid}` 与回环 `/mcp` 豁免）。
- **代理域名准入控制（`allow_hosts.rs`）**：非严格模式下留空放行全部；启用 `--strict-allow-hosts` / `ZNIFF_STRICT_ALLOW_HOSTS=1`（Docker 镜像默认开启）且无正向允许项时拒绝所有代理域名。优先级为 `--allow-hosts` > 非空 `ZNIFF_ALLOW_HOSTS` > `config.toml` 的 `allow_hosts`，由 CLI 或非空环境变量传入时界面与 `/api/hub` 仅只读展示并拒绝写操作（`403`）。全链路覆盖 `CONNECT` 握手前（先于 `200` 与直通名单）、SNI、HTTP/HTTPS/H2、`map-remote` 目标主机与重放（同步过滤 `/proxy.pac`）；被拒绝请求直接回 `403 Forbidden`（不拨号、不写入会话），其有界计数与域名摘要（最多追踪 64 个域名）实时展示在底栏「安全」按钮角标、安全弹窗及设置安全页中（未锁定时支持一键 `+ 允许` 与清零），避免污染会话列表。本地路由 `/zniff`、`/zniff-ca.crt`、`/proxy.pac`、`/zniff.pac`、`/mcp`、`/s/`、`/relay` 豁免。
- **明文 HTTP 连接池**：客户端省略 `Connection` 时补 `Connection: keep-alive`；body 读完、双方未要求关闭且状态非 `101` 时回池（每键最多 4 条，超过 32 键清空）。HTTP/1 TLS 不进此池。
- **HTTP/2 连接复用**：同一客户端连接复用源站连接，另外缓存最多 16 条发送端（空闲超过 45 秒或驱动结束时淘汰）；仅在请求尚未写出时自动换连重试。HTTP/2 传输层不解析底层二进制帧、HPACK 表或 trailer。
- **重放独立建连**：重放/批量重放不走规则和断点、不进入连接池；HTTP/1.1 强制 `Connection: close`，源流为 `HTTP/2` 或新建 HTTPS 请求时宣告 `["h2", "http/1.1"]` ALPN 并按协商结果发送。

### 4.2 TLS 探测、错误推断与 WebSocket

- **TLS 失败退回隧道**：源站 TLS 探测失败会关闭探测连接、另开 TCP 重放 `ClientHello` 转为透明隧道，默认不在列表刷屏（打开「隧道失败」`show_tunnel_failures` 后记录）。`ServerHello` 之后的解析失败只记 `ERR`，无法退回隧道。
- **非 HTTP 自定义 TCP / TLS 透传边界**：仅跟踪实际进入 `zniff`（显式 `CONNECT` 或桌面透明代理）的连接，不做全机 `lsof`/`netstat` 端口扫描；纯 TCP（非 `443`/`8443` 端口保留 `1s` 首包探测以适配服务端先发包协议，`443`/`8443` 维持 `20s` 超时以保护慢速 HTTPS 握手）与已解密非 HTTP TLS 仅各自双向采样前 4 KB 原始首包供确认连接与识别，不做自定义二进制协议字段解析或长连接全量落盘，非 HTTP ALPN 与 `bypass` 隧道则保持端到端密文直通（不采样正文）。`TCP`/`TLS` 连接照常留存在会话中但列表默认隐藏（`show_non_http = false`），开关收纳在列表「列」设置菜单底部、设置页与命令面板中；仅当已捕获非 HTTP 连接或已开启开关时，列表搜索栏旁按需浮现紧凑的 `非 HTTP` / `Non-HTTP` 状态胶囊。
- **证书钉扎与错误原因猜测**：`ServerHello` 后客户端断开会按告警类型与常见钉扎域名给出启发式猜测（非专用钉扎检测）；转发失败会在步骤名后附按错误类型推断的短句，已落盘旧行保持写入时的文案。
- **WebSocket 与 gRPC**：WebSocket 转发握手强制移除 `Sec-WebSocket-Extensions` 避免协商 `permessage-deflate`；遇非法帧或 `RSV1 != 0` 仅停止解析后续帧而不切断对拷，并支持通过详情界面、Web API 与 MCP `send_ws_frame` 注入/重发双向文本/二进制帧及 `ws-replace` 规则改写。gRPC 响应保留并解析 `grpc-status`/`grpc-message` trailers，自动按 5 字节前缀拆解多帧及结合 `.proto` Schema 解码（过滤支持 `grpc:`）。

### 4.3 规则与断点边界

- **21 类规则生效顺序**：
  - 终点规则（`map-local`、`map-remote`、`replay-har`、`break`、`break-res`、`block`）自上而下首条命中生效；
  - 修饰/扩展规则（`replace`、`json`、`ws-replace`、`header`、`query`、`delay`、`throttle`、`cors`、`no-cache`、`webhook`）顺序叠加（后接已启用的 Script **Interceptor**）；
  - 域名级与路由/只读解码规则（`cert`/`client-cert`、`resolve`、`upstream`、`proto`）按主机/路径生效。
  - WebSocket 升级后的数据帧不套用 HTTP 改写规则（帧改写请用 `ws-replace`），`CONNECT` 隧道不套用 HTTP 改写规则；明文在拨号前应用，HTTPS 在源站连接打开后应用。
- **Chunked 改写与冲突**：仅当流量明确命中 `replace` 或 `json` 时，才对无 `Content-Length` 的 `chunked` 报文按需有界缓冲 `<= BODY_CAP` 解压改写并重算 `Content-Length`；未命中改写规则或超限时保持流式直通（超限跳过写入备注）。同时命中响应断点时，该轮不提前执行 `replace`，由断点查看源站原文。
- **动态变量与本地 Webhook**：
  - `{{...}}` 模板变量作用于 `header`、`query`、`replace`、`json`（不作用于 `map-local`）；未识别的 `{{...}}` 原样保留。
  - `webhook` 规则与 `WatchRule.webhook_url` 均严格限定本机回环 HTTP（`127.0.0.1` / `localhost` / `[::1]`，Watch 允许 `http://`/`https://`）直连调用；其中 `webhook` 规则单次超时 `50ms..=30s`（默认 `2000ms`，失败 fail-open 并写备注），Watch 规则同步支持 `auto_pin`、`auto_color` 与 `auto_comment`。旧版规则语法中的 `hook`、`@id` 与 `mode=preview` 已移除。
- **断点队列**：请求与响应断点共用 `BREAK_QUEUE_CAP = 8` 有界 FIFO 队列（满载自动放行队首最旧项）；队首默认 60 秒无操作自动放行（编辑中延长至 5 分钟）。响应断点仅缓冲 `<= BODY_CAP`（默认 `1 MB`，可通过 `max_body_mb` 配置 `1..=16 MB`）；已知 `Content-Length > BODY_CAP` 时跳过暂停并写备注，未知长度读超上限则该条记失败。点击「丢弃」直接关闭连接/重置流，记 `ERR · 断点丢弃`。

---

## 5. 界面、交互与检视边界

- **布局与尺寸约束**：
  - 支持「左右分栏（`Split`，默认，左侧含可拖宽 `176–340 px`、可通过底栏按钮折叠的域名/应用侧栏）」与「上下分栏（`TopBottom`，宽屏详情将请求卡片排在左侧、响应卡片排在右侧）」。
  - 左栏列表默认宽 `660`（范围 `280–1100`）；`Split` 侧栏展开时上限受 `window_w - (sidebar_px + 406)` 约束以保留详情区空间，否则受 `window_w - 340` 约束。
  - 过滤弹出层宽度按 `window_w - list_px * 0.7 - 16` 在 `680–1360` 自适应，规则编辑器高度按 `84–460` 自适应。
  - **macOS 隐藏标题栏输入焦点约束（自 `nsh 0.7.0` 起）**：在 macOS 原生窗口（`TitleBarStyle::Hidden`、`42 pt` 顶部栏）中，当任意单行 `NSTextField`（如侧栏/列表过滤或预设名称输入框）处于焦点编辑态时，AppKit 会拦截落在顶部栏区域内的指针点击（工作区与底栏按钮不受影响），按 `Tab` 或 `Esc` 退出输入框编辑后即可恢复顶栏点击；点击预设弹窗「保存」与快速规则切类已主动调用 `dismiss_keyboard()` 释放焦点。
- **列表列与过滤**：
  - 共 10 列：默认开启 `序号、方法、路径、状态、间隔、耗时、大小`（7 列），默认关闭 `协议、主机、来源 IP`（3 列）；`路径` 默认宽 `300`，`主机` 默认宽 `88`。
  - 路径显示模式（`path_display`）支持 `auto`（默认：未开主机列且无生效正向 `host:`/`domain:` 过滤时显示域名+路径，否则仅显示路径）、`path_only`、`host_and_path`、`full_url`（兼容旧 `show_full_url`）；省略模式（`ellipsize`）支持 `head` / `middle`（默认） / `tail`。
  - `host:` / `domain:` 过滤为**精确（忽略大小写）或通配符（`*.` / `*`）匹配**，非子串匹配；子串查找请用裸词。
  - 方向键 `↑` / `↓` 切换选中行时自动将选中行滚入列表可见视口；`make dev` 热重载可能拦截 `Cmd+R`；全局命令面板快捷键为 `Cmd/Ctrl+Shift+P`（基于 `nsh_base::command`）。
  - 脚本（`<data_dir>/scripts/*.tsx|*.ts`、`zniff-script.d.ts` 与 `[[scripts]]`）与规则彻底解耦，在独立「脚本」窗口（桌面 `1040×700`、Wasm 端自适应弹窗；经顶栏「脚本」、`更多 → 脚本…` 或 `Cmd/Ctrl+Shift+P` 进入；「设置」保留 6 个标签页且不再包含脚本页签）管理：支持初始化/同步 `zniff-script.d.ts`、保留只读旧版 `<data_dir>/hooks/` 迁移提示、在代码内通过 `export const meta` 声明 `name`/`match`/`timeoutMs`、自动推断 **Interceptor**（`onRequest`/`onResponse`）/ **Inspector**（`inspect`）/ **Action**（`onAction`）角色、开关 `enabled`、折叠式 `Vars`、`3` 次超时熔断重置及运行 `onAction`；规则与转发期执行固定为 **Rules / Webhook → Script Interceptor**（均受 `rules_enabled` 控制），而只读 `inspect(ctx)` 槽位（`overview`/`request`/`response`）与 `onAction(ctx)` 独立于 `rules_enabled`（离线及导入 HAR 流量同样生效）；`zniff --web` 经 `/api/scripts` 与 `/api/flows/{id}`（`inspect` 字段）对齐（见 [`open-questions.md` #24](./open-questions.md) 与 [ADR-0001](./adr/0001-script-roles-and-declarative-matching.md)）。
- **字体与编码**：
  - 代码与表格等宽列默认使用随包压缩的 `JetBrains Mono NL`（可在「更多」切回系统等宽）；该字体无中文字形，中文回落系统字体。HTML 快照与 Web 端不内嵌字体。
- **详情预览与图片**：
  - 支持 `美化 | 树形 | 原文`（JSON 含 GraphQL / MsgPack / `.proto` 解码时开启「树形」标签；可在「更多」或命令面板切换 `default_json_tree`），HTML 与 Markdown 各自带独立「预览」开关。
  - 图片预览支持 `png` / `jpeg` / `webp` / `gif` / `ico`（原图尺寸展示，任一边超过 `200 px` 等比缩小），**不预览 SVG**。
  - **详情卡片折叠状态持久化（`folded_cards`）**：6 张内容详情卡片（请求头 `req_headers`、响应头 `res_headers`、查询参数 `query`、请求体 `req_body`、响应体 `res_body`、消息 `messages`）的折叠状态防抖持久化至 `config.toml` 的 `folded_cards`（`--web` 端同步存入浏览器本地偏好）；基准对比卡片（`diff`）折叠状态仅在当前窗口生命周期内保留，不持久化。
- **接入与跨端协同能力**：Windows 新增按进程 `WinDivert` 透明代理助手（[`windows/transparent-proxy/`](../windows/transparent-proxy/)、`transparent_proxy_windows.rs`），桌面接入中心新增 Docker 卡片、JVM PKCS#12 truststore + 5 类语言运行时 CA/代理变量卡（[`jvm_trust.rs`](../app/src/jvm_trust.rs)、[`connect_runtime_card.rs`](../app/src/ui/connect_runtime_card.rs)）及跨平台 **「启动应用抓包」**（[`app_launcher.rs`](../app/src/app_launcher.rs)）；手动会话保存/打开（`Cmd/Ctrl+S`/`O` + `Restore to live session`）、行色标（`FlowColor` / `color:`）、GraphQL AST 检查器、`JSON Paths` 结构对比、`SSLKEYLOGFILE` + `LINKTYPE_RAW` PCAP 导出与移动端桌面桥接引导均已纳入基线。
- **扫码与局域网监听**：
  - 监听默认 `127.0.0.1:8877`，端口被占用直接报错不静默换端口。
  - 仅本机监听模式下底栏「扫码」入口保持可见，点击后提示并支持一键切换至局域网监听（`0.0.0.0`）后展示安装页二维码。

---

## 6. 已落地里程碑速查

以下规划阶段的核心能力均已实现并具备单元/代理往返测试覆盖（源码位于 [`app/src/`](../app/src/) 与 [`crates/`](../crates/)）：

| 阶段 | 核心交付 | 关键模块 |
| :--- | :--- | :--- |
| **核心基线** | 单进程 MITM（HTTP/1.1 + HTTP/2 ALPN 跟随 + WebSocket/SSE，可配 1–16 MB `max_body_mb` 与盘溢 `zniff-spill` 环形分片、入站 SOCKS5 复用、`ntlm://` 上游认证与按域名 `upstream` 路由）、HAR/HTML/`SSLKEYLOGFILE` + 纯 Rust `LINKTYPE_RAW` PCAP 导出与结构化脱敏（含 `multipart/form-data` 与 `redact_strict`）、`/s/{uuid}` 实时分享与 `--relay`、`.har` / `.chlsj` 会话保存/打开与「恢复到主会话（Restore to live session）」及同构 Wasm `--web`（支持 `before_id` 游标分页读取 2000 条以外历史） | `zniff-core/src/proxy/`、`session/`、`ca.rs`、`pcap.rs`、`tls_keylog.rs`、`redact.rs`、`har.rs`、`app/src/share/`、`relay/`、`web/` |
| **P1–P3 调试体验** | 右键一键「本地映射」/「填入断点」、独立「构造请求」（含 cURL 粘贴与 `multipart/form-data`/`-F` 往返解析）、`query` 改参、Body 卡片内搜索与 HTML/Markdown/GraphQL AST（含 `__schema` 与 `gql:`）预览、gRPC 多帧拆包与 Trailers/`grpc:` 过滤、流着色（`color:`）、本地回环进程名归属（`lsof +c 0` / `/proc`）、8 槽位 FIFO 断点队列、备注与「清空未星标」、并发批量重放（含 `replay-har`）、Live WS 帧注入/`ws-replace` 及瀑布/时序/依赖图 | `app/src/local_proc.rs`、`zniff-core/src/rules/`、`grpc.rs`、`graphql_inspect/`、`har_replay.rs`、`multipart_build.rs`、`present/`、`zniff-ui/`、`app/src/ui/` |
| **P4 差异化增强** | 连接阶段耗时分段条（DNS/TCP/TLS/Wait/Download）与复用标记、内置 JSON-RPC 2.0 MCP（`POST /mcp` 与 `--mcp`，现已演进为 **16 个 Tools**〔含 `send_ws_frame` 与 `mock_flow` 别名 `add_rule_from_flow`〕、**2 个 Resources** 与 **1 个 Prompt**）、Rust/Go 代码与类型生成、`no-cache`/`block`/`resolve` 规则、iOS 模拟器一键配置与 Linux 系统证书指引、`Split` 可折叠分面侧栏、JSON 树形视图、JSON Paths 语义差分、单行规则辅助条、全局命令面板与多屏窗口记忆 | `app/src/mcp.rs`、`mcp_tools.rs`、`mcp_resources.rs`、`zniff-core/src/json_diff.rs`、`zniff-ui/src/json_tree/`、`app/src/ui/rule_assist.rs`、`command_palette.rs`、`facet_sidebar.rs` |
| **P5 高阶扩展** | 零配置接入套件（免证书 SPKI 独立 Chromium / 预注入代理终端 / 代理启动外部应用 / Android `adb` 一键反代 / Docker 与 JVM PKCS#12 信任库及环境变量片段）、`{{...}}` 动态模板变量与 `HMAC-SHA256`、Watch 自动动作（`auto_pin`/`auto_color`/`auto_comment`/回环 `webhook_url`）、本地回环 HTTP `webhook`、零依赖 `.proto` Schema 挂载解码、OpenAPI 3.0.3（JSON/YAML/复制）与批量本地 Mock 目录生成 | `app/src/launcher.rs`、`app_launcher.rs`、`docker_connect.rs`、`jvm_trust.rs`、`webhook.rs`、`openapi.rs`、`mock_gen.rs`、`zniff-core/src/rule_vars.rs`、`proto_schema.rs` |
| **v0.4–v0.9 脚本、反代、桌面/移动全平台演进** | 无流量引导卡与底栏「接入中心」、Whistle/Charles 迁移导入、并行多组规则（`[[rule_groups]]`，21 类指令）、`socks5://`/`socks5h://` 上游、动态 `/proxy.pac`、LLM/AI SSE 聚合视图、构造历史、外部根证书探测复用、`allow_hosts`、`TopBottom` 并排详情、纯 HTTP 反向代理（`--reverse` / `/api/reverse`）、桌面按进程透明抓包与非 HTTP TCP/TLS 采样（macOS NE / Linux eBPF / Windows `WinDivert`）、TSX 脚本（`Interceptor`/`Inspector`/`Action`）、独立「脚本」窗口与 MCP 扩展；ADR-0003 多 crate 拆解（`zniff-core`/`zniff-tun`/`zniff-ui`/`zniff-mobile`）、共享环形日志、`smoltcp` TUN 引擎、桌面配对/mDNS/推流/规则同步/桥接、`ios/` / `android/` 双端原生壳（AppIntents、Live Activity、移动端可视化快速建规则、规则/详情页「桌面桥接」引导卡与 CA 守卫/.p12 热重载）、请求条件匹配（`body=`/`header=`/`op=`）与方向性 `delay`，以及 `nsh 0.12.0` 原生组件与自定义快捷键 | `app/src/import_*.rs`、`script_*.rs`、`mcp_tools.rs`、`mcp_resources.rs`、`mobile_sync*.rs`、`mobile_mdns*.rs`、`windows/transparent-proxy/`、`linux/ebpf/`、`zniff-core/src/ring_log.rs`、`ca_mobile.rs`、`reverse_proxy.rs`、`rules/`、`crates/zniff-tun/`、`crates/zniff-ui/`、`crates/zniff-mobile/`、`ios/`、`android/` |
