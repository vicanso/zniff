# zniff 文档索引

本目录收录 **zniff** 的使用指南、架构与行为边界说明、产品决策记录以及历史测试/审计报告。

---

## 架构概览

Desktop、Web 与移动端（iOS / Android）共用 `crates/` 中的纯 Rust 核心（[`crates/zniff-core/`](../crates/zniff-core/)）与跨端 NSH 0.12 组件库（[`crates/zniff-ui/`](../crates/zniff-ui/)）：桌面端（[`app/`](../app/)）为单进程原生应用；Web 模式将界面编为 WebAssembly 运行在浏览器中，通过 HTTP `/api` 与 `zniff --web` 进程内的 `Hub` 通信（浏览器本身不监听、不解密、不内置 JS 引擎，也不修改系统代理）；移动端通过 [`crates/zniff-tun/`](../crates/zniff-tun/)（本地 TUN VPN + `smoltcp` + 跨进程环形日志）与 [`crates/zniff-mobile/`](../crates/zniff-mobile/) 嵌入 [`ios/`](../ios/README.md) 与 [`android/`](../android/README.md) 原生壳。

![zniff 架构：桌面端与 Web 端代码共享示意图](./zniff-architecture.svg)

---

## 1. 用户指南

| 文档 | 语言 | 内容摘要 |
| :--- | :--- | :--- |
| **[使用指南](./guide-zh.md)** | 简体中文 | 完整功能导览、安装、客户端与根证书配置（桌面 / iOS 模拟器 / 移动真机）、Charles / Whistle 迁移对照、规则速览、快捷键、数据目录与内存上限、本地构建。 |
| **[User Guide](./guide.md)** | English | Feature tour, install, client & root CA setup, Charles / Whistle migration, rules at a glance, shortcuts, data directory, building from source. |
| **[命令行、Web 控制台与 MCP](./cli-web-mcp-zh.md)** | 简体中文 | 运行模式（`--web` / `--relay` / `--mcp`）、全局参数、Docker 与严格域名准入、端口安全控制、MCP 配置及工具 / 资源 / 提示词。 |
| **[CLI, Web Console & MCP](./cli-web-mcp.md)** | English | Run modes, global flags, Docker & strict allow-hosts, access control, MCP config, tools, resources and prompts. |
| **[规则与配置指南](./rules-zh.md)** | 简体中文 | 数据目录与配置隔离、流量过滤语法、TLS 直通名单、代理域名准入控制（`allow_hosts`）、17 类转发/改写/扩展规则、`{{...}}` 动态模板变量与签名、本地 HTTP `webhook`、TSX 脚本边界、`.proto` Schema 解码、上游代理/外部根证书与本机设置、配置预设导入导出。 |
| **[Rules & Configuration Guide](./rules.md)** | English | Complete English counterpart of the Rules & Configuration Guide. |

---

## 2. 行为边界、决策与演进

| 文档 | 定位 | 内容摘要 |
| :--- | :--- | :--- |
| **[领域术语表 (`CONTEXT.md`)](../CONTEXT.md)** | 统一语言 | 定义流量扩展核心术语（`Script`、`Interceptor`、`Inspector`、`Action`、`Webhook`）及禁用别名。 |
| **[ADR-0001：脚本职责与声明式匹配](./adr/0001-script-roles-and-declarative-matching.md)** | 架构决策 | 规则（`webhook`）与 TSX 脚本（`<data_dir>/scripts/`、`[[scripts]]`、独立「脚本」窗口、`export const meta` 与导出角色推断）解耦方案。 |
| **[ADR-0002：Apple 设计体系与三区导航 UI 架构](./adr/0002-apple-design-ui-architecture.md)** | 架构决策 | macOS 三窗原生材质分层、防叠加规则 `InsideModalSurface`、`reduce_transparency` 与三区标题栏交互布局基线。 |
| **[ADR-0003：iOS 与 Android 移动客户端架构](./adr/0003-mobile-ios-android-clients.md)** | 架构决策 | 移动双模式定位、多 crate workspace 边界、TUN + 共享环形日志、桌面协同协议，以及 NSH 原生优先 + `zniff-ui` 四端共用 UI 复用模型。 |
| **[产品与功能详细规格说明](./product-spec.md)** | 实时规格基线 | 界面布局、列表列与过滤语法、详情检查器、脚本角色与工作区、代理内核/规则、分享/中继、`--web` 与自动更新明细。 |
| **[UI 设计规范 (`Design System`)](./design-system.md)** | 界面规范 | NSH 设计基线、字体/圆角/尺寸刻度、自适应色彩语义、焦点/无障碍与动效词表。 |
| **[移动端 UI 现代化改造规格](./design/mobile-ui-modernization.md)** | 移动端设计规格 | iOS / Android / Mac Catalyst `Density::Touch` 规范：绘制尺寸与 `>= 44pt` 命中区分离、分组列表、`header_right_items` 与逐屏验收基线。 |
| **[已知限制与行为边界](./known-issues.md)** | 实时维护的权威基线（`v0.9.0`） | 明确不做的边界（Non-Goals）、平台差异（macOS / Windows / Linux / Wasm / iOS / Android）、代理与协议细节、界面/内存上限及已落地能力索引。修改代码前应以此与 `app/`、`crates/`、`ios/`、`android/` 源码为准。 |
| **[产品与架构决策记录 (ADR)](./open-questions.md)** | 决策档案 | 第 1–24 项已落地交互习惯、协议语义边界、独立脚本工作区与产品复杂度取舍结论。 |
| **[iOS 原生壳工程说明](../ios/README.md)** | 移动端工程指引 | `ZniffApp` / `ZniffPacketTunnel` Target、App Group 共享目录、Swift/C-ABI 静态校验与 XcodeGen 构建说明。 |
| **[Android 原生壳工程说明](../android/README.md)** | 移动端工程指引 | `ZniffVpnService`、`play` / `github` 双 Flavor 权限边界、JNI 契约校验与 Gradle 构建说明。 |
| **[v0.5 易用性与功能增强规划](./usability-roadmap-v0.5.md)** | 演进档案（已收口） | 「可见与收敛」演进记录：除 E7 / E9 明确暂缓外，信息架构收敛、规则命中可视化、出错自救、内联 Mock、API 集合导出、MCP 扩展与托盘接入等已全部落地至 `v0.9.0`。 |
| **[竞品横评与演进路线图](./competitive-gap-roadmap.md)** | 架构与演进总览 | 与主流工具对比、Phase 1–3b 及 v0.4 Wave 1–4 落地记录，以及更新至 `v0.9.0 / nsh 0.12.0` 的基线演进注（15 个 MCP Tools + 2 Resources + 1 Prompt、ADR-0001 TSX 脚本、ADR-0003 iOS/Android `zniff-tun`、`--reverse` 反代）。 |

---

## 3. 历史测试与审计报告（归档）

以下文档为特定历史版本的只读实机测试或审计快照，仅作演进留档，不再作为当前行为规范：

| 文档 | 基线版本 | 说明 |
| :--- | :--- | :--- |
| [功能审视与体验优化分析报告](./feature-optimization-analysis.md) | `v0.2.1` (2026-11-18) | 实机多布局审视报告；报告中的 P0 缺陷与三栏挤压问题已于 `v0.3.0+` 修复（布局统一为 `Split` 可折叠侧栏 + `TopBottom`）。 |
| [完整功能测试与 Issue 记录报告](./functional-test-issues.md) | `v0.1.0` (2026-11-13) | Milestone 1 的 56 场景端到端功能测试基线报告。 |
| [全功能与界面细节实机检视与测试报告](./test-and-ui-inspection-report.md) | `v0.1.0` (2026-11-09) | 早期 `nsh 0.4` 阶段的实机截屏与链路检视报告。 |
