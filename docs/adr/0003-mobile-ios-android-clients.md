---
status: accepted
date: 2026-12-13
---

# ADR-0003：iOS 与 Android 移动客户端架构与跨端 UI 复用方案

## 一、背景与约束（Context & Constraints）

当前 `zniff` 为单 crate 工作区（[app/Cargo.toml](../../app/Cargo.toml)），桌面端（macOS / Windows / Linux）将 NSH 0.9 界面与抓包代理运行在同一进程内，`zniff --web` 则将同一套界面编译为 `wasm32`（`app/.nsh/web`），通过 `/api/*` 与服务端 `Hub` 通信。桌面按进程透明抓包后端分别位于 `macos/transparent-proxy/` 与 `linux/ebpf/`，并结合 `relay.rs` 提供实时快照分享。

将 `zniff` 拓展至 **iOS 与 Android 客户端**，要求同时支持**手机本机独立抓包（本地 VPN）**与**与桌面端协同**，并在 **App Store** 与 **Google Play** 正式上架（同时为 Android 提供 **GitHub Releases 独立 APK 变体**）。现状代码存在以下刚性架构阻塞，必须在引入移动端时同步解决：

1. **iOS 禁 JIT 与重依赖耦合**：[app/Cargo.toml](../../app/Cargo.toml) 在所有 `not(target_arch = "wasm32")` 目标上无条件链接 `rquickjs = { package = "quickjs-jit" }`，违反 iOS App Store 与系统对 W+X 动态代码页的硬性禁令；同时 [app/src/lib.rs](../../app/src/lib.rs) 与 [app/src/main.rs](../../app/src/main.rs) 将非 `wasm32` 默认等价于桌面端，且非 `macos/linux/windows/wasm32` 会直接触发 `compile_error!`。
2. **iOS NetworkExtension 内存硬红线（~50 MB）**：iOS `NEPacketTunnelProvider` 运行在独立沙箱扩展进程中，Jetsam 内存上限约为 **50 MB**，一旦超过即被系统强杀；而当前桌面引擎假设单进程独占充裕内存：[app/src/session.rs](../../app/src/session.rs) 默认 `SESSION_CAP = 256 MB`、`SPILL_SEGMENT_CAP = 64 MB × 8`，[app/src/proxy/mod.rs](../../app/src/proxy/mod.rs) 设定 `MAX_BUFFERED_REQUEST_BODY = 64 MB`、`H2_POOL_CAP = 128`、`HTTP1_POOL_CAP = 128`。
3. **跨进程状态隔离**：桌面 `zniff-spill/` 在 Unix 上打开后立即 `unlink`，仅本进程可见；而 iOS 主 App 退后台挂起、流量完全在独立 VPN Extension 中捕获，需要跨进程、持久、无 SQLite 的共享缓冲介质。
4. **平台路径与证书假设耦合**：[app/src/ca.rs](../../app/src/ca.rs) 通过 `cfg(all(unix, not(target_os = "macos")))` 将非 macOS Unix 全部当作 Linux（读写 `XDG_DATA_HOME`、`~/.pki/nssdb` 并调用 `hostname`），直接引入到 `ios` / `android` 会触发路径与权限错误；[app/build.rs](../../app/build.rs) 亦仅针对 `CARGO_FEATURE_DESKTOP` 与 `wasm32` 处理字体资源。
5. **UI 形态差异与组件复用边界**：桌面端以三区标题栏、10 列 `DataTable`、多窗口与指针悬停/右键菜单为核心，无法靠等比缩放照搬到手机；但全部基础控件与领域检视/规则组件若各端重写，将带来严重的逻辑分裂与维护失真。

---

## 二、核心决策摘要（Decision Summary）

| 决策域 | 最终选型与基线 |
| :--- | :--- |
| **产品定位** | 双模式：手机本机独立抓包（本地 VPN）+ 与桌面端协同 |
| **技术栈与壳工程** | Rust 共享内核 + NSH 0.9 移动 UI + 原生 Xcode / Gradle 壳（嵌入 `NativeShell.xcframework` / `nsh.aar`） |
| **流量拦截机制** | 两端统一 TUN + 轻量用户态 TCP/IP 栈（`smoltcp` / `lwip`）接入现有 MITM 内核，UDP 直通 |
| **进程隔离与存储** | 扩展进程极轻量化，元数据与正文直接顺序追加到共享环形分片文件（无 SQLite），主 App 按偏移增量读取，控制面走 IPC 热重载 |
| **v1 功能边界** | 核心调试闭环（过滤/全格式详情 + 纯 Rust 声明式规则 + 单条重放/编辑重发 + HAR/cURL 导出 + 协同）；v1 不包含 QuickJS 脚本与本机交互断点 |
| **桌面 ↔ 手机协同** | 扫码配对 + mDNS 自动发现：① 增量推流到桌面查看、② 规则/预设双向同步、③ 一键 VPN 桥接转发至配对桌面代理 |
| **CA 证书策略** | 默认各端独立生成（私钥不自动跨端）；支持带口令 `.p12` 手动导入/导出；内置 `.mobileconfig` / `KeyChain` 引导安装与 `https://zniff.local/probe` 自动验签 |
| **分发渠道与变体** | App Store + Google Play 正式上架为主；Android 同步在 GitHub Releases 发布独立 APK 变体（Play 版纯非 Root 合规，GitHub 版开放全量包名选择及可选系统证书助手） |
| **Workspace 组织** | 渐进拆分为多 crate workspace（`zniff-core`、`zniff-tun`、`zniff-ui`、`zniff-mobile`、`app`）+ 顶层 `ios/`、`android/` 原生壳目录 |
| **UI 形态与平板适配** | 手机竖屏优先（`TabBar` + `NavStack` + 卡片式 `virtual_list` + 底部 `Sheet`）+ iPad / Android 平板横屏自适应 Master-Detail 双栏 |
| **会话留存语义** | 单活动会话环形缓冲：UI 后台被杀重开或停止抓包后当前环形日志仍保留可读，手动点「清空」重置；长期留档靠导出 HAR 或推流桌面 |
| **多端 UI 复用红线** | **L1 NSH 0.9 原生组件优先 + L2 自定制组件沉入 `zniff-ui` 四端（Desktop / Web / iOS / Android）共用 + L3 薄导航壳按端适配** |
| **推进顺序** | Phase 1 拆核心/TUN/UI 基座与协同协议（同步尽早提交 Apple `NetworkExtension` Entitlement 申请）→ Phase 2 打透 Android 闭环 → Phase 3 攻克 iOS 50 MB 压测与双端上架 |

---

## 三、核心架构决策详解（Detailed Decisions）

### 3.1 多端 UI 复用原则（NSH 原生优先 + 自定制组件四端共用）

为杜绝四端（Desktop、Web `wasm32`、iOS、Android）重复造轮子与行为漂移，UI 层强制遵循**三层复用架构**：

#### L1 · NSH 0.9 原生组件优先

所有界面在新增或重构控件时，必须优先使用 `nsh-base` 与 `nsh-core` 提供的原生组件与跨端原语：

- **交互与表单**：`button`、`input`、`switch`、`checkbox`、`radio_group`/`radio`、`select`、`tabs`/`tab`、`toggle`/`toggle_group`、`collapsible`/`accordion`、`progress`、`link`
- **浮层与列表**：`sheet`、`dialog`、`alert_dialog`、`popover`、`menu`、`toast_stack`、`virtual_list`、`tree`、`data_table`（桌面/Web 表格）
- **富文本与专业视图**：`editor`、`diff_view`、`text_view`、`split_view`
- **移动与安全区原语**：`nav_stack`/`nav_page`、`tab_bar`、`safe_area`、`on_back_press`、`input_accessory_view`、`Haptics`

**硬性禁令**：禁止使用 `view().role(...)` 模拟标准按钮/选项卡/开关等已有原生控件，禁止在移动端另写私有滚动列表或弹窗容器代替 `virtual_list` / `sheet` / `dialog`。

#### L2 · 跨端共享自定制组件层（`zniff-ui`）

当 `nsh-base` 缺少对应组件或需要业务级复合表达时，所构建的自定制组件必须**面向四端统一设计**并沉入独立 crate `zniff-ui`：

1. **统一设计套件（`zniff-ui::kit`）**：
   - 将现有 `app/src/ui/kit/` 抽离为 `zniff-ui::kit`，完整保留并扩展 [ADR-0002](./0002-apple-design-ui-architecture.md) 确立的 `TypeRole`、`MaterialTier`、`InsideModalSurface`、`reduce_transparency()`、`reduce_motion()` 及临界阻尼弹簧曲线（`apple_spring_snappy` / `apple_spring_smooth` / `apple_spring_layout` / `apple_spring_momentum`）。
   - 新增交互密度令牌 `Density`（`Compact` 桌面/Web 指针密度 vs `Touch` 移动触控密度，保证按钮/卡片行最小触控热区 `>= 44pt / 48dp`），结合 `is_desktop()`、容器宽度断点与系统 `font_scale()` 自动映射内边距、字号与圆角；macOS `NSVisualEffectView` 透明材质仅在桌面窗口生效，其他端统一由 `MaterialTier` 走合法回落实现。
2. **四端 100% 复用的核心业务自定制组件**：
   - **流量详情检查器**：`detail_summary`（摘要与状态徽章）、`detail_timing`（DNS/TCP/TLS/Wait/Download 分段耗时条）、`detail_body`（美化 / 树形 / 原文 / 大文本分页 / 卡片内搜索）、`detail_headers_msgs`（请求/响应头与 WS/SSE 消息帧）、`json_tree`（可折叠 JSON/Proto 树）、`llm_view`（AI/SSE 流聚合视图）、`code_highlight`、`preview_cards`、`rule_badges`。
   - **过滤、规则与工具组件**：`filter_tokens`（多 token DSL 过滤条与补全）、`quick_rules`、`rule_assist`（单行规则辅助条与命中计数）、`rule_groups`、`compose_box`（编辑重发与 cURL 解析）、`redact_preview`（脱敏预览）、`allow_denied_summary`。
3. **自定制组件跨端准入规范**：
   - 组件入参**只允许**依赖 `zniff-core` 纯数据模型、信号/状态切片与动作回调（或抽象后的 `SessionSource` Trait）；
   - **禁止**在共享自定制组件内直接依赖桌面 `proxy::Hub` 具体结构或 `nsh_core::desktop::*`（如独立多窗口、系统托盘）；
   - **禁止**将鼠标 `hover` 作为唯一可达的交互触发途径（移动端需可点击或经 `Sheet`/行动作触达），并需在 `Compact` 与 `Touch` 两种 `Density` 下同时通过排版验证。

#### L3 · 薄平台导航与容器壳层（唯一允许按平台形态分叉）

只有**顶层导航骨架、列表行容器与系统桥接**允许按平台形态差异化实现，且内部直接嵌入 L1 与 L2 组件：

- **桌面 / Web 壳（`app/`）**：三区标题栏、`Split` / `TopBottom` 分栏、10 列 `DataTable`、行悬停浮层与右键菜单、`desktop::window()` 多窗（主窗/设置/脚本）及系统托盘。
- **移动 / 平板壳（`zniff-mobile`）**：
  - **手机竖屏**：原生底部 `TabBar`（4 个一级页签：**抓包** / **规则** / **协同** / **设置**）+ `NavStack`/`NavPage` 推入流量详情与子设置 + 卡片式 `virtual_list`（单行展示方法徽章、状态码、耗时、大小、域名路径与规则命中角标，支持左滑/长按快捷操作）+ 底部 `Sheet` 承载过滤条件、分面与导出菜单；
  - **iPad / Android 平板横屏**：通过 `split_view` 与窗口宽度断点自动切换为 Master-Detail 双栏布局，左侧为卡片式流量列表、右侧直接挂载 L2 共享详情检查器；
  - **原生能力桥接**：启停 VPN、调用扫码器、拉起 `.mobileconfig` / `KeyChain` 安装、调起系统分享（HAR/cURL）、更新桌面协同连接状态，全部经 `nsh_core::host_channel` 与原生壳通信。

---

### 3.2 Workspace 与 Crate 边界重构

将仓库由单 `app/` crate 渐进拆分为多 crate Cargo workspace，并在顶层新增原生壳目录，通过编译期依赖隔离彻底锁死各端边界：

```mermaid
flowchart TD
    Core["zniff-core (纯核心: 代理内核/规则/CA/会话模型/HAR/脱敏/i18n)"]
    Tun["zniff-tun (TUN + smoltcp/lwip + RingLogSink + 协同推流/桥接)"]
    UI["zniff-ui (共享 NSH UI: kit/详情检查器/过滤/规则/编辑重发)"]
    App["app (桌面/Web Wasm/CLI 壳 + quickjs-jit + MCP + sysproxy)"]
    Mobile["zniff-mobile (移动端 NSH 入口 + RingLogReader + 协同客户端)"]
    IosShell["ios/ (Xcode 宿主 + NativeShell.xcframework + PacketTunnel 扩展)"]
    AndroidShell["android/ (Gradle 宿主 + nsh.aar + ZniffVpnService)"]

    Tun --> Core
    UI --> Core
    App --> Core
    App --> UI
    Mobile --> Core
    Mobile --> UI
    IosShell -->|"libzniff_mobile.a"| Mobile
    IosShell -->|"libzniff_tun.a (零 UI/零 QuickJS)"| Tun
    AndroidShell -->|"libnsh.so (zniff-mobile)"| Mobile
    AndroidShell -->|"libzniff_tun.so"| Tun
```

各模块职责与平台门禁清理清单：

1. **`crates/zniff-core`**：承接与平台 GUI/JS 运行时无关的核心模块（`proxy/`、`session.rs` 数据模型与过滤引擎、`ring_log.rs`、`rules.rs`、`rule_vars.rs`、`ca.rs`、`ca_mobile.rs`、`bypass.rs`、`allow_hosts.rs`、`client_hello.rs`、`decompress.rs`、`ws.rs`、`redact.rs`、`har.rs`、`present.rs`、`llm_stream.rs`、`copy_formats.rs`、`i18n.rs`）。零 UI 依赖、零 `quickjs-jit`。
2. **`crates/zniff-tun`**：仅依赖 `zniff-core`、轻量用户态 TCP/IP 栈与异步 I/O，**彻底隔离 `nsh-core` / `nsh-base` / 字体资源 / `rquickjs` / `qrcode` / `mcp`**，输出 iOS `staticlib`（`libzniff_tun.a`）与 Android `cdylib`（`libzniff_tun.so`），保障 Extension 二进制极小且内存可控。
3. **`crates/zniff-ui`**：仅依赖 `zniff-core`、`nsh-core`、`nsh-base`，承接全部 L2 跨端自定制 UI 与 `kit/`。
4. **`app/`**：保留桌面（macOS / Windows / Linux）、`zniff --web`（`wasm32`）与 headless CLI（`--relay` / `--mcp` / `--reverse`）；`rquickjs`（`quickjs-jit`）收敛至桌面/服务端专属 feature，不参与任何移动端构建。
5. **`crates/zniff-mobile`**：移动端 NSH 根组件、环形日志增量读取器、协同配对/同步客户端。
6. **现有门禁与平台分支清理**：
   - 清理 [app/src/main.rs](../../app/src/main.rs) 对非 `macos/linux/windows/wasm32` 的 `compile_error!`，将移动端启动入口交由原生壳嵌入的 `zniff-mobile`；
   - 清理 [app/build.rs](../../app/build.rs) 字体打包条件，使移动 UI 目标正常获得内嵌等宽字体资源而 `zniff-tun` 完全跳过字体嵌入；
   - 拆分 [app/src/ca.rs](../../app/src/ca.rs) 中 `cfg(all(unix, not(target_os = "macos")))` 隐式分支，显式区分 `target_os = "ios"`、`target_os = "android"` 与 `target_os = "linux"`，由原生壳注入 App Group / `filesDir` 路径，禁用移动端 `hostname` 子进程调用。

---

### 3.3 统一 TUN 拦截内核、低内存 Profile 与跨进程环形存储

#### 1. TUN + 用户态 TCP/IP 栈统一入站
- 两端分别由系统 VPN 接口（iOS `NEPacketTunnelProvider` `packetFlow` / Android `VpnService` TUN fd）读取原始三层 IP 包；
- `zniff-tun` 集成轻量用户态 TCP/IP 栈（`smoltcp` 或 `lwip`）完成 TCP 流重组，UDP 流量（除 FakeDNS / DNS 解析外）默认直接透明转发；
- 对重组后的 TCP 流结合目标端口、FakeDNS 映射表及 `client_hello.rs` SNI 探测还原原始域名，喂入 `zniff-core` MITM 引擎，覆盖系统原生网络栈、Flutter、OkHttp、自定义 Socket 等不遵守系统 HTTP 代理的 App。

#### 2. `RuntimeProfile` / `ProxyLimits` 低内存约束
将当前硬编码常量抽离为可配置档位（`Desktop` 默认档 vs `MobileExtension` 低内存档）：

| 配额项 | 桌面默认（现状） | 移动 VPN 扩展档（目标 RSS `< 20–25 MB`） |
| :--- | :--- | :--- |
| 内存会话上限 | `SESSION_CAP = 256 MB` | `0 MB`（Extension 进程不囤积历史会话） |
| 单请求/改写体缓冲 | `MAX_BUFFERED_REQUEST_BODY = 64 MB` | `<= 1 MB`（超出直接流式直通，跳过缓冲区） |
| 上游连接池上限 | `H2_POOL_CAP = 128` / `HTTP1_POOL_CAP = 128` | `8–16` 条，空闲快速回收 |
| Tokio Runtime | `multi_thread`（全核） | `current_thread` 或固定 `1–2` worker |
| 内存压力自保 | 无 | 监测进程物理占用，接近警戒线（如 `35 MB`）自动触发连接反压与直通降级，防止 Jetsam 强杀 |

#### 3. 解耦 `FlowSink` 与跨进程共享环形日志
- 抽象 `FlowSink` Trait，把 `Hub` 的事件落盘从内存 `Mutex<Session>` 解耦：
  - **桌面 / CLI 端**：维持现有内存 `Session` + Unix 匿名 `unlink` 的 `zniff-spill/` 环形分片；
  - **移动端**：`zniff-tun` 使用 `RingLogSink` 向共享目录（iOS App Group Container / Android `filesDir/capture-ring/`）顺序写入**非 `unlink` 的固定大小环形分片文件**（如单分片 `16 MB`、默认总配额 `128–256 MB`），帧内按序记录元数据摘要、状态更新事件及超过内联阈值的正文切片；
- **主 App 增量消费与单活动会话留存**：
  - `zniff-mobile` 运行 `RingLogReader`，按分片序列号与字节偏移增量 tail 消费新记录并在主 App 内存构建虚拟列表索引（主 App 享有比 Extension 宽松数倍的内存配额）；
  - 遵循**单活动会话环形缓冲**语义：UI 退后台被系统回收重开或用户停止 VPN 抓包后，环形分片内未满覆盖的流量继续保留可读；仅当用户主动点击「清空」时推进 `epoch` 并清理分片；长期留档通过导出 HAR 或推流到桌面端完成；
- **控制面热同步**：主 App 修改规则、开关 bridge 模式或触发清空时，经平台 IPC（iOS `NETunnelProviderSession.sendProviderMessage` / Android Binder 或本地受保护 Unix Socket）通知扩展热重载规则快照。

---

### 3.4 移动端 v1 功能范围与刻意裁剪

- **v1 纳入核心闭环**：
  - 本机独立 VPN 抓包控制（含 Android 按 App 包名分流）；
  - 全字段过滤（复用 `session.rs` 过滤语法 + L2 `filter_tokens`）、分面聚合；
  - 全格式详情检视（摘要、分段耗时、Headers、JSON 树、图片预览、HTML/Markdown 预览、WebSocket/SSE 消息、LLM/AI 流聚合）；
  - 纯 Rust 声明式规则与规则组（改头/改参/替换/JSON/Local Mock/Remote/阻断/延迟/限速/CORS/去缓存等，复用 `rules.rs` 引擎）；
  - 单条重放与编辑重发（复用 `compose_box` 逻辑）；
  - HAR 导出、复制 cURL 与系统分享；
  - 桌面端配对协同（推流、同步、桥接）。
- **v1 明确裁剪（不纳入首版）**：
  - 不打包或运行 QuickJS TSX 脚本（`Interceptor`/`Inspector`/`Action`）；
  - 不做手机本机交互式断点暂停队列（避免后台切出阻塞用户网络；有断点需求时一键开启「桥接桌面模式」在桌面端断点放行）；
  - 不包含桌面专属能力（`mcp` 服务端、`--reverse` 反向代理、外部 CA 探测、免证书浏览器/终端启动器、自动更新器，改由应用商店渠道升级）。

---

### 3.5 桌面 ↔ 手机双端协同协议

延续桌面端现有 `relay.rs`、`web.rs` 与 `footer_qr.rs` 基础设施，同时严守既有四端鉴权隔离边界（协同配对凭据独立管理，不与 `web_auth` / `proxy_auth` / `relay_token` / `view_auth` 混用）：

1. **配对与局域网发现**：
   - 桌面端「接入中心 / 扫码」展示配对二维码（载荷含局域网候选 IP、配对服务端口、一次性短期交换 Token、设备名称及桌面实例 ID）；
   - 桌面端广播 mDNS/Bonjour 服务（`_zniff._tcp.local.`），手机端可通过扫码或局域网服务列表发现配对并换取设备级长期会话 Token（支持在桌面端随时吊销）。
2. **三大协同能力**：
   - **增量推流到大屏（升级 `relay.rs`）**：新增基于 WebSocket 或 HTTP NDJSON 的增量推流通道，扩展在捕获完成/状态变更时按批次推送轻量 Flow 摘要，大体积正文在桌面端点击查看时按需向手机拉取（避免原有全量 400 条快照反复序列化耗电爆内存）；桌面列表清晰标注设备来源标签（如 `iPhone · 协同`）。
   - **规则 / 预设双向同步**：提供结构化规则、规则组与预设同步接口；桌面规则同步至手机时，自动识别并跳过移动端不支持的条款（如本地磁盘路径 `map-local`、Loopback `webhook`），并在手机端给出非阻塞提示。
   - **一键 VPN 桥接桌面代理**：手机在已配对状态打开「桥接桌面」后，`zniff-tun` 不在本地终结业务数据（或仅做域名识别），直接把出站连接通过配对安全隧道转发至桌面端抓包端口，使测试机**无需手动配置 Wi-Fi HTTP 代理**即可享受桌面端的交互断点、TSX 脚本与 MCP 分析能力；转发严格受桌面 `allow_hosts` 与配对鉴权约束。

---

### 3.6 MITM 根证书（`zniff CA`）与信任流程

1. **默认隔离、显式互通**：桌面端、iOS 端、Android 端各自在本地首次初始化时独立生成本地 `zniff CA`，**私钥默认严禁通过网络配对自动跨设备发送**。
2. **可选 `.p12` 复用**：为满足跨端免装多张证书的高级诉求，提供带用户口令保护的 PKCS#12（`.p12`）导出与导入功能，允许用户主动把桌面 CA 或统一测试 CA 导入手机。
3. **内置安装与自动验签**：
   - **iOS**：应用内嵌本地轻量配置服务器动态生成 `.mobileconfig`（包含 `ca.crt` 负载），一键唤醒 Safari 下载安装，并引导至「设置 → 通用 → 关于本机 → 证书信任设置」开启完全信任；
   - **Android**：一键调用 `KeyChain.createInstallIntent()` 安装用户证书，同时把现有 `android_guide.rs` 的 `network_security_config.xml` 与 Android 14+ APEX 说明内嵌到端内引导页；
   - **自动探测闭环**：复用 `proxy/local_routes.rs::serve_tls_probe`（`https://zniff.local/probe`），手机 App 内在用户返回前台时自动探测该地址，确认 TLS MITM 解密生效后才将证书状态标记为「已完全信任」。

---

### 3.7 原生壳工程与双端分发合规（`ios/` & `android/`）

1. **`ios/`（Xcode 工程）**：
   - **主 App Target（`dev.zniff.app`）**：嵌入 `NativeShell.xcframework`（承载 `zniff-mobile` UI）及轻量 Swift 桥接层（实现 `NETunnelProviderManager` 启停、`sendProviderMessage`、相机扫码、本地网络发现、`UIActivityViewController` 导出分享与 `.mobileconfig` 本地 HTTP 托管）。
   - **PacketTunnel Extension Target（`dev.zniff.app.tunnel`）**：实现 `NEPacketTunnelProvider`，静态链接 `libzniff_tun.a`，仅处理 `packetFlow` 收发与内存警戒回调；主 App 与扩展通过 App Group（`group.dev.zniff.app`）共享配置、CA 与环形日志目录。
   - **Entitlements 与声明**：主 App 与扩展均需独立配置 `com.apple.developer.networking.networkextension`（`packet-tunnel-provider`）及 `App Groups`；主 App `Info.plist` 声明 `NSCameraUsageDescription`、`NSLocalNetworkUsageDescription` 与 `NSBonjourServices`（`_zniff._tcp`）。
2. **`android/`（Gradle 工程）**：
   - **主 App**：嵌入 `nsh.aar` + `libzniff_tun.so` + `libnsh.so`（链接 `zniff-mobile` 与 `nsh-platform-android`，覆盖 `arm64-v8a`、`armeabi-v7a`、`x86_64`），Kotlin 层负责 CameraX/MLKit 扫码、`NsdManager` 局域网发现、`KeyChain` 证书安装及 `FileProvider` 分享。
   - **`ZniffVpnService`（继承 `VpnService`）**：建立前景常驻服务通知（展示实时抓包数与快捷停止动作），通过 `VpnService.Builder` 默认 `addDisallowedApplication(packageName)` 防止回环，并支持 `addAllowedApplication` 按目标 App 包名精细分流，将 `ParcelFileDescriptor` 移交 Rust `zniff-tun` 驱动。
   - **双 Product Flavor 分发策略**：
     - **`play` Flavor（Google Play 上架）**：严格遵守 Google Play `VpnService` 政策与权限最小化（纯非 Root、不申请 `QUERY_ALL_PACKAGES` 等高敏全量扫描权限，默认抓全局流量或由用户输入包名/选择声明调试可见的 App）；
     - **`github` Flavor（GitHub Releases 独立 APK）**：面向高级开发者与内网测试场景，开放 `QUERY_ALL_PACKAGES` 完整应用分流选择器，并提供可选 Root / Magisk / Shizuku 系统证书注入助手（适配 Android 14+ `/apex/com.android.conscrypt/cacerts`）。

---

## 四、备选方案与权衡（Considered Options）

1. **纯伴侣端（仅遥测/远程控制桌面）或纯本机端（不做桌面协同）**：
   - 否决理由：纯伴侣端无法解决户外/移动网络真机抓包刚需；纯本机端则浪费了桌面端的大屏分析、交互断点和 TSX 脚本能力，双模式协同才能最大化单品生态价值。
2. **只共享 Rust 内核、iOS 用 SwiftUI + Android 用 Jetpack Compose 分写三套 UI**：
   - 否决理由：虽然能贴近各自原生风格，但 `zniff` 的详情检查器（JSON 树、分段耗时条、SSE/LLM 聚合、过滤 DSL 补全、规则辅助）逻辑极复杂，分写三套会导致特性不同步且维护成本倍增。采用「NSH 原生控件 + `zniff-ui` 跨端共享自定制组件 + 薄移动导航壳」在保留原生手感（`TabBar`/`NavStack`/`Sheet`/`Haptics`）的同时实现了业务组件四端单源复用。
3. **完全托管给 `nsh package --target ios/android`，不建 `ios/` 与 `android/` 原生壳**：
   - 否决理由：iOS `NEPacketTunnelProvider` 需要独立 Extension Target、双 Provisioning Profile、App Group 与私有 `packetFlow` Swift 回调；Android 需要定制 `VpnService` 生命周期、前景通知服务与 `play`/`github` 双 Flavor，必须由 `NativeShell.xcframework` / `nsh.aar` 嵌入标准原生壳工程承载。
4. **仅使用 VPN 系统 HTTP Proxy 挂载而不做 TUN + 用户态 TCP/IP 栈**：
   - 否决理由：移动端大量跨平台框架（Flutter、Unity、部分 Go/Rust SDK）不读取系统 HTTP 代理，仅挂代理会导致关键流量彻底漏抓；统一 TUN + 用户态 TCP/IP 栈一步到位覆盖全量 TCP 流量且两端逻辑一致。
5. **在 VPN Extension 中运行缩水版 `Session` 并通过本地 HTTP 给主 App 拉流**：
   - 否决理由：在 50 MB 硬内存上限内，Extension 同时维持 Rustls 握手、TCP 状态机、HTTP 解析与内存会话缓冲极易在并发图片/媒体流下 OOM；共享环形分片日志让 Extension 只做“解析 + 顺序写盘”，把索引构建与搜索压力完全转移到内存充裕的主 App 进程。
6. **移动端引入 SQLite WAL 储存抓包会话**：
   - 否决理由：违背 `zniff` 长期坚持的零 SQLite 轻量原则（见 [已知限制与行为边界](../known-issues.md)），增加跨 ABI C 依赖体积及数据库迁移复杂度；固定分片环形二进制日志读写更快、空间严格有界、天然抗掉电。
7. **扫码配对时自动把桌面 `ca.key` 同步到手机**：
   - 否决理由：根证书私钥属于高敏安全资产，任何自动网络传输都会放大中间人或配对泄露风险；默认隔离 + 高级用户显式带口令 `.p12` 导入是更审慎的安全边界。

---

## 五、影响与规范演进（Consequences）

### 5.1 对现有模块与规则的影响

- **需要重点重构/补齐的现有代码路径**：
  - `app/Cargo.toml`、`app/src/lib.rs`、`app/src/main.rs`、`app/build.rs`：拆出 `zniff-core`、`zniff-tun`、`zniff-ui`、`zniff-mobile` 成员 crate 并隔离 `quickjs-jit`。
  - `app/src/proxy/hub.rs`、`app/src/proxy/mod.rs`、`app/src/session.rs`：引入 `FlowSink` 后端抽象与 `RuntimeProfile` 低内存限幅。
  - `app/src/ca.rs`：显式区分 iOS / Android 路径与证书操作，补充带口令 `.p12` 导入/导出与 `.mobileconfig` 生成。
  - `app/src/relay.rs`、`app/src/web.rs`、`app/src/ui/footer_qr.rs`：新增配对 Token 交换、mDNS 发现、增量流推送、规则同步及桥接路由。
  - `app/src/ui/`：把 `kit/` 与可跨端领域检查器/规则视图迁入 `zniff-ui`，剥离对桌面 `Hub` 与多窗口 API 的硬绑定。
- **随 Phase 1 落地同步修订的文档与基线**（当前暂不提前修改桌面构建规则，待 workspace 拆分实际合入时同步生效）：
  - 更新 [AGENTS.md](../../AGENTS.md) 的工程布局（从“单 crate 工作区”演进为“多 crate workspace + `ios/`、`android/` 壳”）与验证门禁（纳入新 crate 与移动端交叉编译检查）；
  - 更新 [已知限制与行为边界](../known-issues.md) 中“不做 TUN/TAP 透明代理”的描述，明确**桌面端维持显式代理 + 透明扩展，移动端采用本地 TUN VPN**，以及移动端 v1 裁剪 QuickJS 与本机交互断点的正式边界；
  - 更新根目录 `Makefile` 与 `.github/workflows/`，补充移动端构建、打包与双变体发布流水线。

---

## 六、分阶段实施路线图（Phased Rollout）

### Phase 1：底座拆解、桌面协同协议与 Apple 权限前置

1. **前置合规动作（零代码阻塞，立即启动）**：向 Apple Developer 提交 `NetworkExtension`（`packet-tunnel-provider`）Entitlement 申请并准备 App Store VPN 用途说明材料（审批周期通常较长，必须与代码拆解并行）。
2. **Workspace 渐进拆解**：从现有 `app/` 抽出 `zniff-core`、`zniff-ui` 与 `zniff-tun` 骨架，确保已有桌面 `make fmt`、`make lint`、`make check-wasm`、`make test` 与 `make test-app` 全量通过、桌面与 `--web` 行为零回退。
3. **TUN 引擎与跨进程环形日志原型**：完成 `zniff-tun`（TUN + 用户态 TCP/IP + `RingLogSink` / `RingLogReader` + 低内存 `RuntimeProfile`），并在主机/本地环回编写高并发吞吐与内存封顶压测用例。
4. **桌面端协同就绪**：在桌面 `zniff` 完成 mDNS 广播、配对二维码、增量推流通道、规则双向同步与桥接接入端点。

### Phase 2：Android 客户端闭环（优先验证端到端体验）

1. **搭建 `zniff-mobile` 与 `android/` 壳**：集成 `nsh.aar` + `libzniff_tun.so` + `ZniffVpnService`，跑通 L1/L3 移动导航骨架与平板双栏自适应。
2. **打通端到端调试链路**：真机验证本机独立抓包（含按包名分流）、L2 共享详情检视与规则改包、`KeyChain` 证书引导与 `https://zniff.local/probe` 验签、HAR/cURL 导出分享。
3. **打通桌面协同**：验证 Android 与桌面端的扫码/mDNS 配对、增量大屏推流、规则同步及 VPN 一键桥接桌面断点/TSX 脚本。
4. **拆分双构建变体**：分离 `play`（合规提交审核）与 `github`（全量包名分流与高级系统证书助手）产物并完成真机多机型兼容性测试。

### Phase 3：iOS 客户端闭环、50 MB 极限压测与双端上架

1. **搭建 `ios/` 壳与 PacketTunnel 扩展**：集成 `NativeShell.xcframework` + `libzniff_tun.a`、App Groups 共享容器、`.mobileconfig` 本地托管与 `sendProviderMessage` IPC。
2. **50 MB 扩展内存红线压测**：在 iOS 真机针对高并发图片/视频/大 JSON 响应与弱网环境持续压测，校验内存反压降级与 Jetsam 零强杀稳定性，验证后台切换与系统杀掉主 App 后从环形日志无损恢复会话。
3. **双端正式发布**：完善 App Store / Google Play 隐私声明、录屏审核说明与商店元数据，并在 CI 落地 iOS（App Store / TestFlight）与 Android（Play AAB + GitHub Releases APK）自动化发布流。
