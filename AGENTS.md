# zniff

桌面与移动端 HTTP(S) 抓包工具。界面基于 NSH 0.11 Rust 根组件：桌面端抓包代理与窗口同进程运行；`zniff --web` 复用同一套界面（编译为 `wasm`），但抓包只在服务端进程执行，仅记录把该进程设为 HTTP 代理的客户端；iOS / Android 移动客户端共享 `crates/` 纯核心、跨端 UI 套件与 TUN 引擎并宿主于原生壳。产品名全小写为 `zniff`。

`zniff-dev-plan.md` 仅为历史早期草案（gpui / hudsucker / 多 crate / SQLite / cyberapi），已废弃；实际实现与约束以 `app/`、`crates/`、`ios/`、`android/` 代码、`.agents/rules/`、`docs/product-spec.md` 与 `docs/known-issues.md` 为准。

---

## 文档与规则索引

- **项目作用域规则（自动加载）**：
  - `.agents/rules/ui-ux.md`：UI 组件、NSH 0.11 陷阱、动效与文案、性能、`ui_zoom` 与 `/zniff` / `/s/{uuid}` 移动端规范
  - `.agents/rules/proxy-core.md`：代理内核、TLS/ALPN、内存与盘溢环、准入/规则、`zniff CA` 与系统代理保护
  - `.agents/rules/web-wasm.md`：`zniff --web` / `--relay` 端口与鉴权隔离、`wasm32` 禁区与测试约束
  - `.agents/rules/scripting-perf.md`：NSH 脚本性能、QuickJS 懒加载池/配额/熔断、热路径隔离与体积红线
- **可迁移通用技能（跨 NSH 项目复用）**：
  - `.agents/skills/nsh-app-craft/SKILL.md`：通用 NSH 应用工程规范、UX 8 原则、Apple 级动效与 `reduce_motion()` 体系、`nsh 0.8 + wasm32` 避坑手册（可经 `npx skills add <repo> --skill nsh-app-craft -g` 安装到任何机器）
  - `.agents/skills/zniff-regression/SKILL.md`：3 层发布与合入前回归流程（Tier 1 静态/单测、Tier 2 实机代理 + MCP 冒烟、Tier 3 桌面 Retina 截图巡检）
- **产品与设计文档（按需查阅）**：
  - `CONTEXT.md`：领域统一术语表（`Script`、`Interceptor`、`Inspector`、`Action`、`Webhook` 及禁用别名）
  - `docs/adr/0001-script-roles-and-declarative-matching.md`：TSX 脚本角色模型与规则解耦架构决策
  - `docs/adr/0002-apple-design-ui-architecture.md`：Apple 设计语言材质分层、防叠加与三区导航 UI 架构决策
  - `docs/adr/0003-mobile-ios-android-clients.md`：iOS / Android 移动客户端架构、TUN/环形日志、桌面协同与跨端 UI 复用决策
  - `docs/design/mobile-ui-modernization.md`：移动端（iOS / Android / Mac Catalyst）UI 现代化改造规格（触控绘制尺寸与命中区分离、分组列表、原生导航栏动作、逐屏规格与验收）
  - `docs/product-spec.md`：完整界面交互、列/过滤语法、详情视图、规则引擎、脚本工作区、分享/中继、`--web` 与自动更新规格明细
  - `docs/known-issues.md`：已接受的能力缺口（新发现的已接受缺口补于此处）
  - `docs/open-questions.md`：产品或架构取舍待决项（记录于此，不因未定而阻塞当前开发）

---

## 工程布局与版本基线

- **单一根工作区 + 平台隔离布局**：
  - 根 `Cargo.toml`（`resolver = "3"`）统一管理 `[workspace.package]`、`[workspace.dependencies]`、`[profile.release]` 与单一 `Cargo.lock`，纳入 5 个成员 crate（`app`、`crates/zniff-core`、`crates/zniff-tun`、`crates/zniff-ui`、`crates/zniff-mobile`），同时 `exclude` 独立平台子工程（`linux/ebpf`、`android`、`ios`、`app/.nsh`、`crates/zniff-mobile/.nsh`）。各成员 crate 由依赖隔离规则严格锁定各端边界：
    - `app`（`app/Cargo.toml`，`zniff` 桌面 / Web Wasm / 无界面服务端 CLI 壳；入口 `app/src/main.rs`，根组件 `app/src/lib.rs::App`，清单 `app/nsh.json`）：仅在此处通过 `not(target_arch = "wasm32")` 链接 `quickjs-jit` 与桌面平台 crate，保持 `nsh check` / `nsh package` 兼容。
    - `crates/zniff-core`：跨端共享核心（`proxy/`、`session.rs`、`ring_log.rs`、`rules.rs`、`rule_vars.rs`、`ca.rs`、`ca_mobile.rs`、`bypass.rs`、`allow_hosts.rs`、`client_hello.rs`、`decompress.rs`、`external_ca.rs`、`har.rs`、`present.rs`、`proto_schema.rs`、`redact.rs`、`reverse_proxy.rs`、`copy_formats.rs`、`llm_stream.rs`、`ws.rs`、`config.rs`、`i18n.rs`、`lan_addrs.rs`、`clock.rs`）。**零 `nsh-*` / `quickjs-jit` / 桌面平台依赖**。
    - `crates/zniff-tun`：轻量移动 TUN 拦截引擎（`smoltcp` 用户态 TCP/IP + FakeDNS + 内存压力回落 + `RingLogSink` + `DesktopBridge` + C-ABI `include/zniff_tun.h` 与 Android JNI `jni_bridge.rs`，输出 `rlib`/`staticlib`/`cdylib`）。仅依赖 `zniff-core` 与轻量异步/网络库，**零 `nsh-*` / `quickjs-jit` / `qrcode`**。
    - `crates/zniff-ui`：四端（Desktop / Web `wasm32` / iOS / Android）共享的 L2 NSH 0.11 UI 套件与领域组件（`kit/` 含 `Density` `Compact`/`Touch`、`TypeRole`、`MaterialTier`、`InsideModalSurface`、`tokens.rs`、`button.rs`、`surface.rs`、`modal.rs`、`popup.rs`、`segmented.rs`、`controls.rs`；`detail_cards.rs`、`detail_diff.rs`、`detail_timing.rs`、`json_tree/`、`llm_view.rs`、`code_highlight/`、`filter_tokens.rs`、`filter_autocomplete/`、`body_search.rs`、`allow_denied_summary.rs`、`rule_badges.rs`、`theme.rs`、`appearance.rs`、`a11y.rs`、`font.rs`、`icon.rs`、`primitives.rs`）。**零 `quickjs-jit` / 桌面平台 crate（`nsh-platform-*`）**。
    - `crates/zniff-mobile`：iOS / Android 共享 NSH 0.11 移动/平板薄导航壳与状态桥接（`MobileApp`、`shell.rs`、`capture_tab.rs`、`detail_page.rs`、`rules_tab.rs`、`sync_tab.rs`、`settings_tab.rs`、`session_store.rs`、`sync_client.rs`、`ca_manager.rs`、`replay.rs`、`host_bridge.rs` 12 命令 / 6 事件契约）。**零 `quickjs-jit` / 桌面平台 crate（`nsh-platform-*`）**。
- **移动端原生壳与验证脚本**：
  - `ios/`：XcodeGen 工程（`ios/project.yml`），包含主 App Target `ZniffApp`（`dev.zniff.app`，静态链接 `libzniff_mobile.a`（`zniff-mobile` + `nsh-platform-ios`））与 `ZniffPacketTunnel` 扩展 Target（`dev.zniff.app.tunnel` `NEPacketTunnelProvider`，静态链接 `libzniff_tun.a`，通过 App Group `group.dev.zniff.app` 共享 CA 与环形日志）。
  - `android/`：Gradle Kotlin DSL 工程（`dev.zniff.app`，`minSdk = 26`、`targetSdk = 35`），嵌入 `nsh.aar` + `libnsh.so`（`zniff-mobile`）+ `libzniff_tun.so` + `ZniffVpnService`，拆分 `play`（无 `QUERY_ALL_PACKAGES`、纯非 Root 合规）与 `github`（全量应用选择器与可选 Root/Magisk/Shizuku `/apex/com.android.conscrypt/cacerts` 系统证书助手）双 Product Flavor。
  - `scripts/build-ios.sh`、`scripts/verify-ios-shell.sh`、`scripts/build-android.sh`、`scripts/verify-android-shell.sh`：移动端 Rust 交叉编译、壳工程构建及无外部 runtime/SDK 的静态/契约一致性校验脚本。
- **NSH 版本联动**：依赖 `nsh 0.11`（`0.11.0`）与 `quickjs-jit =0.15.3`，Edition `2024`（`gen` 为保留字）。升级根 `Cargo.toml` `[workspace.dependencies]` 中的 `nsh-*` 版本时，必须同步核对并对齐 `nsh-testing` / `nsh-js` 锁定的 `quickjs-jit`（`rquickjs`）精确版本（`nsh package` 生成的 `.nsh/rust-describe` 会同时解析两者），并同步更新 `Makefile` 的 `NSH_VERSION`、`Dockerfile` 的 `ARG NSH_VERSION`、`.github/workflows/*.yml` 的 `NSH_VERSION`、`scripts/build-ios.sh` 中的 `nsh-platform-ios` 等 `nsh-*` 版本及 `scripts/build-android.sh` 中的 `nsh-platform-android` 版本。
- **桌面 / Web / 服务端专属模块分布（`app/src/`）**：
  - `app/src/ui/` 与 `app/src/ui/kit/`：桌面/Web 壳层界面（`app_shell.rs`、`toolbar.rs`、`flow_table.rs`、`facet_sidebar.rs`、`settings_window.rs`、`scripts_*.rs`、`mobile_pair_qr.rs`、`connect_hub.rs` 等；`ui/kit/` 重导出 `zniff_ui::kit::*` 并叠加桌面窗口材质与配置持久化）。
  - `app/src/local_proc.rs`、`desktop_hub*.rs`、`desktop_routes.rs`、`macos/transparent-proxy/`、`linux/ebpf/`、`app/src/transparent_proxy*.rs`：桌面回环进程识别、桌面端 Hub/本地路由与按进程透明抓包后端。
  - `app/src/script_worker.rs`、`script_dts.rs`、`script_spec.rs`、`script_store.rs`、`script_runtime.rs`、`script_action.rs`、`script_inspect.rs`、`layout_runtime.rs`、`layout_spec.rs`、`layout_tsx.rs`、`layout_jsx.rs`、`hook_*.rs`：沙箱化 QuickJS 懒加载后台工作池、ADR-0001 脚本角色运行时/元数据/缓存、布局 IR 与轻量 TSX 转译器（仅 `app/` 非 `wasm32` 链接 `quickjs-jit`；`script_dts.rs`/`script_spec.rs` 跨端共用）。
  - `app/src/web.rs`、`web_scripts_api.rs`、`web_reverse_api.rs`、`web_mobile_sync.rs`、`mobile_sync*.rs`、`mobile_mdns*.rs`、`webhook.rs`、`openapi.rs`、`mock_gen.rs`、`launcher.rs`、`mcp*.rs`、`relay.rs`、`share.rs`、`updater.rs`、`sysproxy.rs`、`ios_guide.rs`、`android_guide.rs`、`cli.rs`、`collections.rs`、`diagnostics.rs`、`sample_har.rs`、`watch.rs`
  - `app/src/hub_web.rs`、`app/src/ca_web.rs`：仅 `wasm32` 替代本地 `proxy`/`ca`，经 `/api` 读写服务端
  - `app/src/config.rs`、`app/src/icon.rs`（配置与双语核心已下沉 `zniff_core::config`/`zniff_core::i18n`；桌面正式版读 `config.toml`，开发模式 `debug_assertions` 或 `ZNIFF_DEV=1` 隔离读写 `config.dev.toml` 默认端口 `8878` 与 `proxy-snapshot.dev.toml`；CA 共用）

---

## 架构红线与代码复杂度门禁

- **明确非目标（除非用户明确要求，禁止新增）**：`HTTP/3`、`QUIC`、`SQLite`、`cyberapi`、`Firefox` 证书库、`hudsucker`；桌面窗口坚持使用原生 NSH，不另写一套独立 GUI。
- **单文件与函数复杂度红线**：
  - **拆分原则**：新增面板、弹窗、子视图或业务域必须拆为职责单一的独立子模块，根模块只做壳层组装与重导出。
  - **文件行数**：新增模块目标 `<= 600` 行，建议上限 `800` 行，**硬性上限 `1200` 行**（不含 `#[cfg(test)]`；测试超 `400` 行拆为独立 `tests.rs`）。
  - **函数复杂度**：单函数目标 `<= 80` 行，**硬性上限 `120` 行**；嵌套 `<= 4` 层；参数 `<= 7` 个（禁止继续为新函数加 `#[allow(clippy::too_many_arguments)]`）。
  - **历史大文件治理**：改动已超 1200 行的文件（`present.rs`、`share.rs`、`session.rs`、`rules.rs`、`web.rs`）时，禁止继续追加成块新系统，优先顺手抽离内聚子模块。
- **nsh 组件与设计规范优先原则**：新增或重构任何 UI 组件前，**必须先确认 `nsh`（`nsh_base` / `nsh_core` 本机源码或 `https://nsh.dev/elements/{name}.md`）是否已有对应原生组件**（如 `button`、`tabs`/`tab`、`select`、`sheet`、`resize_handle`、`collapsible`/`accordion`、`checkbox`、`radio_group`/`radio`、`switch`、`link`、`popover`、`menu`、`tooltip`、`data_table`、`command` 等），优先直接复用原生组件，不重复造轮子，也不用 `view().role(...)` 模拟标准控件（`popover()` / `menu()` 的 `.trigger(...)` 等要求 `View` 的宿主除外）；设计布局、间距密度、交互动效与键盘/无障碍规范时尽量参考 `nsh-design-guides` 与 `nsh` 官方设计/编码指南（查全局 `nsh` / `nsh-design-guides` skill 及本机源码），再叠加项目自身主题与桌面/Web 约束；窗口尺寸/坐标/模式经 `window_state()` 停半秒写入配置并在启动恢复（显示器消失时居中回落主屏）。

---

## 开发与验证命令

仓库根目录常用命令：

```bash
make fmt                # cargo fmt --all
make lint               # cargo clippy --workspace --all-targets -- -D warnings
make check              # wasm32 + workspace 全目标检查
make check-crates       # cargo check -p zniff-core -p zniff-tun -p zniff-ui -p zniff-mobile --all-targets
make check-wasm         # wasm32-unknown-unknown 构建检查（zniff、zniff-core、zniff-ui）
make test               # cargo test --workspace
make verify-ios-shell   # macOS 校验 ios/ plists、Swift 5/6 类型及 C-ABI/HostBridge 契约
make verify-android-shell # 校验 android/ XML、Flavor 权限及 JNI/HostBridge 契约
make verify-mobile      # 运行 Android/iOS 壳校验与 crates/ 依赖隔离检查
make build-ios-rust     # 编译 iOS Rust 静态库并暂存 ios/Frameworks/（默认 --simulator）
make build-android-rust # 仅编译 Android Rust JNI 动态库（scripts/build-android.sh --rust-only）
make web                # 增量编译 app/.nsh/web 并以 ZNIFF_DEV=1 启动 --web
make dev-app            # nsh run 启动桌面开发窗口
make catalyst           # macOS 启动移动端 Mac Catalyst 实时预览窗口
```

- **强制检查门禁**：每次改完 Rust 代码，必须跑 `make fmt` 与 `make lint`；若改动涉及 `app/src/ui/`、`crates/zniff-ui/`、`crates/zniff-core/` 或 `#[cfg(target_arch = "wasm32")]` 代码，必须加跑 `cargo clippy -p zniff --lib --no-default-features --target wasm32-unknown-unknown -- -D warnings`、`cargo clippy -p zniff-core -p zniff-ui --lib --target wasm32-unknown-unknown -- -D warnings` 与 `make check-wasm` 并确认全部 0 警告；涉及 CLI/`proxy`/`web`/`updater` 变动时加跑 `cargo check -p zniff --no-default-features`；涉及 `crates/`、`ios/`、`android/` 或依赖变更时加跑 `make check-crates` 与 `make verify-mobile`（含 `cargo tree` 依赖隔离检查，确保 `zniff-core`/`zniff-tun` 零 `nsh-*`/`quickjs-jit`，`zniff-ui`/`zniff-mobile` 零 `quickjs-jit`/桌面平台 crate）；提交前必须确保 `fmt`、双端与全工作区 `clippy` 及 `make test` 全绿。
- **测试域名与环境纪律**：
  - 凡涉及域名的高亮/规则/过滤测试，统一使用 `vicanso.dev` 子域（如 `api.vicanso.dev`、`*.vicanso.dev`、`test.vicanso.dev`）。
  - 测试只绑 `127.0.0.1:0` 与临时 `--data-dir`；严禁在测试或自动化检查中执行 `networksetup`/`security` 或修改真实 `config.toml`、`ca.crt` 与系统代理。
  - 修改 UI 布局或视口逻辑后（除非用户不需要 GUI 截图），按 `zniff-regression` Tier 3 用临时 `--data-dir` 启动并检查对齐、对比度、窄窗与弹窗底部操作栏完整性；未被要求测试真实抓包时不要点「开始」，退出后核对无残留 `zniff` 进程且系统代理未被修改。
