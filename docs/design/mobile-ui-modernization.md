# zniff 移动端 UI 现代化改造规格

> 适用范围：`crates/zniff-mobile/`（iOS / Android / Mac Catalyst 共用壳层）以及 `crates/zniff-ui/src/kit/` 里**仅在 `Density::Touch` 下生效**的分支。桌面端 / Web（`Density::Compact`）的视觉与行为**不得改变**。
> 基线：2026-12-18 用 `make catalyst` 运行，并用 `scripts/test-ui-mobile.sh --target catalyst --screenshots <dir>` 截取 11 张基线图（390×844pt 窗口，@2x）。实施前后都要用同一条命令截图对比（见 §13.3）。
> 必读：`nsh-design-guides`（尤其是「Design for the platforms the app targets」中的 Mobile 一节：*Mac Catalyst 算移动端；触控目标至少 44×44pt，**绘制出来的控件可以更小***）、`.agents/rules/ui-ux.md`、`docs/adr/0002-apple-design-ui-architecture.md`、`docs/adr/0003-mobile-ios-android-clients.md`。

## 0. 结论：按钮需要这么大吗？

不需要。**44pt 指的是命中区，不是绘制出来的大小。** 现在 `ControlSize::height_for(Density::Touch, _)` 把绘制高度直接设成 44/48/52pt（`crates/zniff-ui/src/kit/tokens.rs`），于是每个按钮都画成 44pt 高、带描边的方块，里面却只放 12–13.5pt 的字——**块大字小**，这就是“没有现代感”的主要原因。iOS 自己的做法是：导航栏按钮绘制约 17–22pt 的图标、命中区 44pt；胶囊按钮绘制 28/34pt 高；设置页“按钮”其实是 44pt 高的整行，看不到按钮框。

本规格的四个核心改动：
1. **绘制尺寸和命中区分开**：Touch 下按钮绘制成 28/34/44pt，用 NSH 的 `hit_slop` 把命中区补到 ≥ 44pt。
2. **大部分“按钮”不该是按钮**：低频操作放进原生导航栏的 `…` 菜单（`HeaderItem` + `menu`），“刷新”改成下拉刷新，设置/同步类操作改成分组列表里的整行，破坏性操作用系统 `alert_dialog()` 确认。
3. **字号上调、描边减少**：Touch 字号表对齐 iOS（正文 16、次要 13、等宽 13），卡片描边和阴影改成 iOS 风格的分组列表（无描边、无阴影，靠底色对比和细分隔线区分）。
4. **流量列表改成通栏行**：去掉每行独立的描边卡片和 8pt 间距，改成带细分隔线的通栏行；状态码改成着色文字，只有错误态才加底色。

## 1. 现状诊断（基于基线截图实测，单位 pt）

| # | 问题 | 位置 | 实测 |
|---|---|---|---|
| P1 | 所有 Touch 按钮绘制高度 = 44pt，且 Outline 变体带 1pt 描边 + `shadow_2xs`，像网页表单按钮 | `kit/tokens.rs` `ControlSize::height_for`；`kit/button.rs` `style_variant_button` | Start VPN 79×44；Poll 44×44；Clear 52×44 |
| P2 | 字号太小，和 44pt 的框不成比例 | `ui_helpers.rs`、各 tab 里写死的 `scaled_px(11.0..13.5)` | 按钮字 13–13.5；host 12；path 11.5；说明文字 11.5–12 |
| P3 | 抓包页顶部两行工具栏占 122pt，列表从 y=212 才开始 | `capture_tab.rs` `capture_header_bar` | 状态行 44 + 过滤行 44 + 内边距 |
| P4 | 过滤框 placeholder 塞语法提示：「Filter flows… (host: / status: / body:)」 | `capture_filter_trigger_btn` | 一行放不下，读起来吃力 |
| P5 | 每条流量是独立描边卡片 + 8pt 间距；一行最多三个彩色块（方法、LLM、状态码） | `ui_helpers.rs` `mobile_flow_row_card` | 卡片 56 高 + 8 间距；强调色用得太多 |
| P6 | 手机上从详情返回后，上次点开的行一直保持蓝色选中态 | `mobile_flow_row_card` 的 `selected()` | 截图 10 里 llm 那一行 |
| P7 | 规则 / 同步 / 设置页都是“描边卡片里塞标题 + 说明 + 两三个 44pt 按钮” | `ui_card()`（描边 + `shadow_xs`）；`rules_tab.rs`、`sync_tab.rs`、`settings_tab.rs` | 规则页 4 个模板占 150pt 高；同步页三按钮并排挤在一起 |
| P8 | 开发者信息漏到用户界面里 | `settings_tab.rs` `appearance_card` | 「Touch Density: Touch (>= 44pt)」「System font scale … Min target: 44pt」 |
| P9 | 详情页底栏 4 个 44pt 按钮（Pin / Copy cURL / HAR / Edit & Resend），过滤面板底栏 3 个（Reset / Export HAR / Apply） | `detail_page.rs` `detail_bottom_actions`；`capture_tab.rs` `filter_bottom_sheet` | 底栏 44 + 安全区 |
| P10 | 卡片套卡片：时序条自带底色和描边，又包在 section card 里；过滤面板里「Hosts」又套了一层卡片 | `detail_timing.rs` `summary_timing_bar`；`top_host_facets_section` | — |
| P11 | 重放弹窗是居中卡片；手机上应该是页面式 sheet（取消 / 标题 / 发送） | `replay_modal.rs` | — |
| P12 | 深色模式下卡片 `bg_card #1e1e20` 和画布 `#141416` 几乎没有对比，只能靠描边分区 | `theme.rs` | — |

已经做得对、**保持不变**的：原生 Liquid Glass `tab_bar`（`shell.rs`）、原生导航栏标题、`nav_stack` 推入详情、`sheet()` 的 detent 和抓手、`hides_bottom_bar_when_pushed`、各处的 `reduce_motion()` 处理。

## 2. 目标形态与设计原则

1. **平台优先**：iOS 上标题、返回、导航栏按钮、确认弹窗、下拉刷新都用系统原生控件；只有桌面预览和无头测试才画 `mobile_nav_header`。
2. **命中区 44、绘制尺寸看语义**：胶囊按钮 28（Xs，标签/小操作）/ 34（Sm，默认）/ 44（Md，整宽主操作、表单输入框）；整行列表项 ≥ 44。
3. **一屏只有一个焦点**：每屏最多一个实心强调色按钮（Primary）。其余操作用灰色填充胶囊（Secondary）、强调色文字行（Accent row）或菜单。
4. **分组列表代替描边卡片**：分组标题放在分组外面（13pt 次要色），分组里是无描边、无阴影的圆角容器，行与行之间用左侧缩进 16pt 的细分隔线。
5. **颜色只表达状态**：方法名用着色文字，不加底色；2xx/3xx 状态码只用文字色；4xx/5xx/失败才加浅底色胶囊。
6. **说明文字放到分组脚注**，不放在卡片标题下面。

## 3. 基础层（`crates/zniff-ui`，只动 Touch 分支）

### 3.1 新增主题色（`crates/zniff-ui/src/theme.rs`，加在 `rgb_tokens!` 里）

| 名称 | 浅色 | 深色 | 用途 |
|---|---|---|---|
| `bg_plain` | `0xffffff` | `0x000000` | 抓包页（通栏列表）的页面底色 |
| `bg_grouped` | `0xf2f2f7` | `0x000000` | 分组列表页（规则 / 同步 / 设置 / 详情）的页面底色 |
| `bg_grouped_cell` | `0xffffff` | `0x1c1c1e` | 分组容器、sheet 底色 |
| `bg_cell_pressed` | `0xd1d1d6` | `0x2c2c2e` | 行按下态 |
| `separator_hairline` | `0xc6c6c8` | `0x38383a` | 行分隔线（0.5pt） |

画面代码里只能引用这些 token，不能写原始色值。

### 3.2 Touch 字号表（`kit/tokens.rs`）

新增 `pub const fn touch_font_size_pt(self) -> f32` 和 `touch_line_height_pt(self)`；`apply_type_role` 改成按 `current_density().is_touch()` 选取 Touch 或现有（Compact）数值。Compact 数值**不变**。Touch 下字距一律为 0（不对小字加正字距，CJK 友好）。

| TypeRole | Touch 字号 / 行高 | 字重 | 典型用途 |
|---|---|---|---|
| Title | 20 / 25 | SEMIBOLD | sheet / 弹窗标题 |
| Heading | 17 / 22 | SEMIBOLD | 空状态标题、主机名 hero |
| Body | 16 / 21 | NORMAL | 行标题、输入框文字、设置项 |
| Label | 15 / 20 | `UI_WEIGHT_MEDIUM` | 按钮文字、分段控件、主机名（列表行里用 SEMIBOLD） |
| Caption | 13 / 18 | NORMAL | 次要信息、脚注、行副标题 |
| Mono | 13 / 18 | NORMAL | path、header 值、指纹 |

新增 `pub fn ui_group_header(label) -> Text`：Caption 字号 13、SEMIBOLD、`fg_muted()`，不转大写。
`zniff-mobile` 里所有写死的 `.text_size(move || scaled_px(11.0 | 11.5 | 12.0 | 12.5 | 13.0 | 13.5))` 都要换成 `apply_type_role(.., TypeRole::X)`，或换成 §3.4 的组件。验收：`grep -n "scaled_px(1[0-3]" crates/zniff-mobile/src/*.rs` 只允许出现在 `tests*.rs` 里。

### 3.3 Touch 控件尺寸 + 命中区补齐（`kit/tokens.rs`、`kit/button.rs`）

`ControlSize` 枚举**不加变体**，只改 Touch 下的取值：

| (Touch, size) | 绘制高度 | 水平内边距 | 字号 | 图标 | 间距 | 圆角 |
|---|---|---|---|---|---|---|
| Xs | 28 | 12 | 13 MEDIUM | 14 | 4 | 胶囊 `rounded_full` |
| Sm | 34 | 14 | 15 MEDIUM | 16 | 6 | 胶囊 |
| Md | 44 | 20 | 16 SEMIBOLD | 18 | 8 | 胶囊（输入框用 12） |

- `control_height_for(size, Touch)` 改为返回 `scaled_px(绘制高度)`，**去掉** `.max(TOUCH_TARGET_MIN_PT)`。
- 新增 `pub fn touch_hit_slop(drawn_h: f32, drawn_w: Option<f32>) -> EdgeInsets`：Compact 返回全 0；Touch 下垂直方向补 `max(0, (44 − drawn_h) / 2)`；传入宽度时水平方向同理。`EdgeInsets::all(Points(v))` / 字段构造参见 `nsh-core` `hit_slop` 的测试。
- `ui_button`、`ui_icon_button`、`ui_toggle_button`、`ui_chip_button`、`ui_pill_button`、`ui_confirm_danger_button`、`ui_timed_confirm_danger_button` 都加 `.hit_slop(move || touch_hit_slop(control_height_px(size).0, ..))`。`hit_slop` 是元素 builder 方法，**不能**写进 `style_with`。
- `apply_touch_control_chrome`：去掉 `min_w(44)`；圆角改为 `rounded_full`；内边距、间距按上表。
- 变体在 Touch 下的外观：
  - `Primary`：`accent_blue()` 实心，白字。不加阴影。
  - `Secondary` 和 `Outline`：**都**画成灰色填充胶囊（`bg_control()`，按下 `bg_control_active()`），**无描边、无阴影**（iOS 没有描边按钮）。Compact 下的 Outline 不变。
  - `Ghost`：透明，文字用 `accent_blue_text()`。
  - `Danger`：实心红，仅用于不可撤销操作的最终确认按钮；列表里的破坏性操作用 §3.4 的 destructive 行。
  - 按下反馈：按钮保持 `PRESS_SCALE`；**列表行不缩放**，只换底色。
- 坑：`hit_slop` 会被开启 `overflow_hidden` 的祖先裁掉。凡是放进 `ui_inset_group`（带 `overflow_hidden`）里的按钮，离分组边缘的距离必须 ≥ 自身的 slop（Sm 是 5pt，Xs 是 8pt）。行内边距 16/10 能满足。

### 3.4 新组件：`crates/zniff-ui/src/kit/touch_list.rs`（新建，≤ 450 行，在 `kit/mod.rs` 里重导出）

```rust
pub fn ui_grouped_page_column() -> View            // flex_col, w_full, gap_6 (24pt 分组间距), pt_2
pub fn ui_group_section(header: Option<SharedString>, footer: Option<SharedString>, body: impl IntoElement) -> View
    // flex_col gap_1p5；header/footer 用 Caption 13 fg_muted，px_4（和行文字左对齐）
pub fn ui_inset_group(rows: Vec<AnyElement>) -> View
    // w_full flex_col rounded(px(RADIUS_GROUP_TOUCH)) bg(bg_grouped_cell) overflow_hidden
    // 行与行之间插入 view().h(px(0.5)).ml_4().bg(separator_hairline())（0.5pt 是允许的细线字面量）
pub fn ui_list_separator() -> View                 // 给 each() 动态行用，由调用方按 idx>0 插入
pub fn ui_value_row(title, value) -> View          // min_h scaled 44, px_4 py_2p5；左 Body fg_primary flex_1；右 Body fg_muted 右对齐、1 行省略
pub fn ui_value_row_mono(title, value) -> View     // 右侧 Mono 13，最多 2 行
pub fn ui_stacked_row(title, value) -> View        // 上 Caption fg_muted，下 Mono 13 fg_primary 可选中，多行；py_2p5 gap_0p5
pub enum RowTone { Default, Accent, Destructive }
pub enum RowTrailing { None, Chevron, Busy(Rc<dyn Fn() -> bool>), Value(SharedString) }
pub fn ui_action_row(label, tone: RowTone, leading: Option<Glyph>, trailing: RowTrailing) -> nsh_base::ButtonElement
    // 整行可点；min_h 44；文字 Body；颜色 Default=fg_primary / Accent=accent_blue_text / Destructive=status_err_fg
    // 按下 bg(bg_cell_pressed)，不缩放，duration motion_ms(MOTION_PRESS_MS)；禁用 opacity 0.45
    // Busy 为 true 时尾部显示 nsh_base::progress 的不定进度（或 ui_pulse_animation 点），并自动 disabled
pub fn ui_chip(label, selected: impl Fn()->bool, mono: bool) -> nsh_base::ButtonElement
    // Xs 28 胶囊；未选中 bg_control + fg_primary；选中 accent_blue_soft + accent_blue_text + 前置 Glyph::Check 12；hit_slop 补齐
pub fn ui_search_trigger(text: impl Fn()->SharedString, active: impl Fn()->bool, on_open, on_clear) -> View
    // 绘制高度 scaled 36（新常量 TOUCH_SEARCH_H = 36.0），胶囊，bg_control，无描边
    // 左 Glyph::Search 15 fg_muted；文字 Body（未激活 fg_muted；激活时 Mono 14 accent_blue_text）
    // 激活时右侧 Close 图标按钮（Ghost Xs，透明，slop 补齐，a11y "清除过滤"/"Clear filter"）
pub fn ui_status_code(label, tone: StatusTone) -> View
    // Mono 14 SEMIBOLD tabular；Ok/Redirect 只着色文字；ClientErr/ServerErr/Failed 额外加浅色底胶囊 h 20 px_1p5
```
新常量：`RADIUS_GROUP_TOUCH: f32 = 14.0`、`TOUCH_SEARCH_H: f32 = 36.0`、`TOUCH_ROW_MIN_PT: f32 = 44.0`、`FLOW_ROW_MIN_PT: f32 = 60.0`。
`ui_switch_row` 的 Touch 分支：`px_4()`（目前是 `px_0`），标签用 Body 16；新增可选副标题版本 `ui_switch_row_subtitle(label, subtitle, checked, on_toggle)`（副标题 Caption fg_muted）。Touch 下开关绘制 51×31pt、拇指 27pt（对齐 UISwitch），Compact 保持 28×16。
`ui_tone_badge` 的 Touch 分支：h 20、px_2、胶囊、字号 12 SEMIBOLD。
`kit/segmented.rs` 的 Touch 分支：轨道绘制高度 34、圆角 `rounded_full`，滑块用 `rounded_full`，标签 Label 15→13 MEDIUM（5 段时用 13），每段通过 `hit_slop` 补到 44。

`icon.rs` 新增 `Glyph`：`Copy`、`Plus`、`Minus`、`Ellipsis`、`Refresh`（与现有图标同风格的描边，1.5pt 线宽）。

### 3.5 原生导航栏动作：`crates/zniff-mobile/src/header_actions.rs`（新建，≤ 250 行）

同一份数据生成三种呈现，避免各端分叉：
```rust
pub struct MobileHeaderAction { pub key: &'static str, pub symbol: &'static str, pub label: (&'static str, &'static str),
                                pub destructive: bool, pub on_select: Rc<dyn Fn()> }
pub enum MobileHeaderButton { Symbol(MobileHeaderAction), Text { key, label: (zh,en), prominent: bool, on_press: Rc<dyn Fn()> },
                              Menu { key, symbol: "ellipsis.circle", items: Vec<MobileHeaderAction> } }
pub fn native_header_items(buttons: &[MobileHeaderButton], lang: Lang) -> Vec<HeaderItem>
    // HeaderItem::symbol(..).key(..).label(..).on_press(..)；Menu → HeaderItem::symbol(..).menu(items→desktop::MenuItem::new(..).destructive(..).on_select(..))
pub fn fallback_header_buttons(buttons: Vec<MobileHeaderButton>) -> impl IntoElement
    // 给桌面预览、无头测试、Android 用：Ghost Sm 图标/文字按钮 + nsh_base::menu()（弹层样式用 ui_popup_style_for 那组）
    // 每个按钮 .test_id(key)，a11y 名和原生一致
```
接入方式（`shell.rs` 里 root 页和详情页）：`nav_page().header_right_items(move || native_header_items(&buttons_for(active_tab), lang))`，`.header_right(fallback_header_buttons(..))`（Android 工具栏），`.header(mobile_nav_header(title, back, Some(fallback_header_buttons(..))))`（桌面 / 无头）。按 tab 变化时用 `dynamic(...)` / 响应式闭包。另外对 root 页和详情页都加 `.header_shadow_visible(false)`（iOS 26 的滚动边缘效果）。

破坏性确认：新增 `pub fn confirm_destructive(title:(zh,en), desc:(zh,en), confirm:(zh,en), on_confirm: impl FnOnce()+'static)`，用 `nsh_base::alert_dialog().title(..).description(..).cancel("cancel", 取消).destructive("ok", ..).show()` 并在 `spawn` 里根据 `action == Some("ok")` 执行。它同时满足项目里“破坏性操作必须二次确认”的规则。

## 4. 壳层（`crates/zniff-mobile/src/shell.rs`、`ui_helpers.rs`）

- 根容器底色：手机上抓包页用 `bg_plain()`，其余 tab 和详情页用 `bg_grouped()`；`mobile_root_shell` 的 `.bg(bg_canvas())` 改成按当前 tab 选择（平板分栏的侧栏用 `bg_plain()`，详情栏用 `bg_grouped()`）。
- `mobile_tab_scroll_body` / `mobile_page_scroll_body`：水平内边距改为 `max(16, 左右安全区)`；内容改用 `ui_grouped_page_column()`。
- `mobile_nav_header`（只在桌面预览 / 无头测试出现）：`min_h` 改为 scaled 44；返回按钮改成 Ghost Sm，文字为「‹ 返回 / ‹ Back」；保留 right_slot。
- `mobile_primary_button` / `mobile_outline_button`：尺寸改为 `ControlSize::Sm`，去掉写死的字号（由按钮内部的 Label 角色决定）。新增 `mobile_cta_button(label, on_press)`：Primary + Md（44），整宽，只用于 sheet / 底栏 / 空状态里的唯一主操作。
- tab 标题、图标（`waveform`、`slider.horizontal.3`、`arrow.triangle.2.circlepath`、`gearshape`）保持不变。

## 5. 抓包页（`capture_tab.rs` 拆为 `capture_tab.rs` + 新建 `capture_toolbar.rs` + 新建 `flow_row.rs` + 新建 `filter_sheet.rs`）

### 5.1 布局（从导航栏下沿往下）
```
[pt 8]
[ 搜索胶囊 ui_search_trigger（flex_1，36） ][gap 8][ 开始/停止 胶囊按钮 Sm 34 ]     px 16
[gap 6]
[ ● 状态说明行：Caption 13 fg_muted，h 20 ]                                    px 16
[gap 4]
[ 通栏流量列表 list()，行间无间距，有分隔线 ]
```
- 列表顶部目标位置 ≤ 170pt（现在 212pt）。工具栏和列表之间**不画**分隔线，底色都是 `bg_plain`。
- **开始/停止按钮**：未抓包时 Primary，`Glyph::Play` 14 + 「开始抓包 / Start」；抓包中 Secondary（灰），`Glyph::Stop` 14 着 `status_err_fg()` 色 + 「停止 / Stop」（文字 `status_err_fg()`）。仍调用 `toggle_vpn_capture()`。
- **状态说明行**：8pt 圆点 +（空格）+ 文案。未抓包：`fg_muted` 灰点 +「未在抓包 · 本机 MITM · 6 条流量」；抓包中：`status_ok_fg` 绿点，透明度用 `ui_pulse_animation(MOTION_PULSE_MS)` 做脉动（`reduce_motion()` 时静止）+「抓包中 · 本机 MITM · 6 条流量」。桥接模式把「本机 MITM」换成「桌面桥接」。有过滤时数量写成「2 / 6 条流量」。数字用 `.tabular_nums()` 和 `present::format_thousands`。
- **搜索胶囊**：未激活 placeholder「过滤请求 / Filter flows」（不再塞语法提示，语法提示移到 sheet）；点击调用 `open_filter_sheet()`；激活时显示过滤表达式（Mono 14 accent）和清除按钮（调用 `clear_filter_and_close_sheet()`）。
- **删掉** Poll 和 Clear 按钮：
  - Poll → 列表加下拉刷新：`list(..).on_refresh(move || { refreshing.set(true); st.poll_ring(); refreshing.set(false); })` 和 `.refreshing(move || refreshing.get())`（`refreshing` 是本地 `signal(false)`；如果 `poll_ring` 是同步的，在下一帧或 300ms 后清零，保证转圈可见）。
  - 导航栏右侧（仅抓包 tab）：`Menu { key: "capture-more", symbol: "ellipsis.circle", items: [刷新（arrow.clockwise）→ poll_ring, 导出 HAR（square.and.arrow.up）→ export_har_via_host, 清空会话…（trash, destructive）→ confirm_destructive(..) → trigger_clear_session] }`。
  - 原来用来做两次点击确认的 `clear_confirm_armed` 状态，在抓包页不再使用（设置页同样改成 alert 确认）；如果 `state.rs` 里已经没有其他引用就删掉，同时删掉相关测试。

### 5.2 流量行（`flow_row.rs`，替换 `ui_helpers.rs` 里的 `mobile_flow_row_card`）
```
nsh_base::button  w_full  min_h scaled 60  px_4  py_2p5  gap_1  flex_col
  bg：按下 bg_cell_pressed；选中态只在 is_tablet_split() 时显示 accent_blue_soft（修 P6）；其他情况透明
  底部分隔线：除最后一行外，最后一个子元素是 view().h(px(0.5)).ml(px(56)).bg(separator_hairline())（与主机名左缘对齐），
             或由 list 的 row_gap(0) + 行内 absolute 分隔线实现，二选一，但左缩进必须等于主机名起点
第 1 行 ui_row items_center gap_2：
  [方法名 Mono 12 SEMIBOLD，method_fg 着色，无底色；固定宽度 w 40，左对齐]
  [主机名 Label 15 SEMIBOLD fg_primary flex_1 单行省略（无主机名时显示协议名）]
  [尾部 gap_1p5：星标 StarFilled 12 accent → 规则命中 RuleRewrite 12 accent → LLM 标签（ui_tone_badge Accent，Touch h 20）→ ui_status_code]
第 2 行 ui_row gap_2，左侧 pl 48（= 40 + gap 8，和主机名对齐）：
  [path Mono 13 fg_secondary flex_1 单行省略]
  [「114 ms · 114 B」Caption 12 tabular fg_muted，不缩小]
```
- `list()`：`.row_gap(px(0.0))`、`.content_padding_x(px(0.0))`、`.content_padding_top(px(0.0))`、`.estimated_item_size(px(FLOW_ROW_MIN_PT))`；底部留白保持 `mobile_tab_bottom_clearance`。
- 无障碍名称保持「方法 状态 主机 路径」。
- 状态码颜色：沿用 `http_status_pill_palette`（前景色给文字，背景色只给 4xx/5xx/失败）。

### 5.3 空状态
垂直居中，gap_3：`Glyph::Play` 28 fg_muted → Heading 17「还没有抓到请求 / No flows yet」→ Caption 15 fg_muted「开始抓包后，本机 HTTP(S) 请求会显示在这里。/ Start capturing to see this device's HTTP(S) traffic here.」→ 未抓包时显示 `mobile_primary_button`「开始抓包 / Start」。过滤后为空：标题「没有匹配的请求 / No matching flows」，说明「当前过滤：{f}」，按钮 Secondary「清除过滤 / Clear Filter」。

### 5.4 过滤面板（`filter_sheet.rs`）
- `sheet()` 的 detent、抓手、滑动关闭保持不变；`popup_style` 改为 `bg(bg_grouped_cell())`，**去掉** `border_t_1`，顶部圆角改为 `RADIUS_LG`（12）→ 16（新常量 `RADIUS_SHEET_TOUCH = 16.0`）。
- 头部行（h 44，px_4）：左「重置 / Reset」（Ghost Sm；草稿为空时禁用）；居中 Heading 17「过滤 / Filter」；右「应用 / Apply」（Ghost Sm，SEMIBOLD，accent）。**删除**底栏和关闭按钮 ✕（滑动、点背景、Esc 都能关闭；Esc 仍由 `bind_escape_while` 管理）。「导出 HAR」移到抓包页 `…` 菜单。
- 内容（px_4，gap_5）：
  1. 表达式输入框：`filter_assist_input` 的 Touch 外观改为 44 高、圆角 12、`bg_control` 无描边、Mono 15；聚焦时 2pt `focus_ring`。下方一行 Caption 13 fg_muted 语法提示：「支持 host:、status:、method:、body: 等，用空格组合」。语法错误提示保留在原位置。
  2. `ui_group_header`「快捷条件 / Quick Presets」+ 横向换行的 `ui_chip`（JSON / 错误 / 星标 / 慢请求…，用 `QUICK_FILTER_PRESETS`）；去掉圆点；`toggle_group` 语义保留。
  3. `ui_group_header`「域名 / Hosts」+ `ui_chip(mono=true)`，文字「api.vicanso.dev  2」（数量用 fg_muted、tabular）；**去掉**外层的 `mobile_section_card`。

## 6. 详情页（`detail_page.rs` 拆为 `detail_page.rs` + 新建 `detail_panels.rs`；`replay_modal.rs` 改成 sheet）

- 导航栏标题保持「GET api.vicanso.dev」。右侧按钮：`Symbol { key: "detail-pin", symbol: 星标状态 ? "star.fill" : "star" }`（`toggle_selected_pin`）+ `Menu { key: "detail-more", items: [复制 cURL（doc.on.doc）, 复制 URL（link）, 导出 HAR（square.and.arrow.up）] }`。「复制 URL」调用 `set_clipboard(url)` + `notify("已复制 URL","Copied URL")`。
- 底栏：只保留 `mobile_cta_button`「编辑并重放 / Edit & Resend」（整宽 44 胶囊）；容器 px_4、pt_2、pb = max(安全区下边距, 12)、底色 `bg_grouped()`，**无**顶部分隔线。
- 分段切换：Touch 尺寸见 §3.4；容器 px_4 py_2。没有 WS/SSE 消息时隐藏「消息」段，没有 LLM 摘要时隐藏「LLM」段；如果当前段被隐藏，回到「概览」（收口在 `state.rs` 的单一转换函数里，例如 `set_detail_flow` 中复位，遵守 ui-ux 规则的“单一状态转换口”）。
- **概览**：
  - 分组 1（无标题）：`ui_value_row` 状态（`ui_status_code` 放在行尾，例如「200」）、`ui_stacked_row` URL（Mono 13，可选中，最多 4 行）、`ui_value_row` 协议、`ui_value_row` 耗时「114 ms」、`ui_value_row` 大小。
  - 分组「时序 / Timing」：`summary_timing_bar`。在 `crates/zniff-ui/src/detail_timing.rs` 里，Touch 下去掉它自己的内层底色和描边（Compact 不变），由分组单元格提供底色，内边距 px_4 py_3。
  - 分组「命中的规则 / Matched Rules」：`rule_badges_strip`，放在单元格里，内边距 px_4 py_3。
- **头部**：两个分组，标题为「请求头 · 2 / Request Headers · 2」。每个 header 用 `ui_stacked_row(name, value)`（name 用 Caption Mono SEMIBOLD fg_muted，value 用 Mono 13 可选中），代替左右分栏的 kv 行。为空时显示 Caption「无 / None」。
- **正文**：第 1 行「请求 / 响应」分段（Sm 34，整宽）；第 2 行 `body_search_view` 整宽（在 Touch 下用 `ui_search_trigger` 的外观：36 胶囊）；下面是内容。JSON 树、代码查看器在 Touch 下去掉外层 1pt 描边，用 `bg_grouped_cell` 加 `RADIUS_GROUP_TOUCH` 圆角；代码查看器字号 13/19，高度改为 `max(280, window().height * 0.5)`。
- **消息**：分组；每帧用 `ui_stacked_row("发送 · text", 内容)`。
- **LLM**：保持 `llm_stream_panel`，只换外层分组样式。
- **重放（`replay_modal.rs`）**：从 `ui_modal` 改成 `sheet().side(Placement::Bottom).detents(vec![SheetDetent::Large])`，带抓手。头部 h 44：左「取消」（Ghost Sm）/ 中 Heading 17「编辑并重放」/ 右「发送」（Ghost Sm SEMIBOLD accent；URL 为空时禁用）。内容用分组：「请求」分组里方法（`select` 或 Xs 胶囊组 GET/POST/PUT/PATCH/DELETE）和 URL 输入框（Md 44，Mono 15）；「请求头」分组里多行输入（最小高度 120，Mono 14，每行一个）；「正文」分组里多行输入（最小高度 160）。**删除**「Single-flow replay」脚注。保留现有 Esc、点背景关闭、草稿保留的行为。
- p12 弹窗（设置页）用同样的 sheet 改法，见 §9。

## 7. 规则页（`rules_tab.rs`）

- 导航栏右侧（仅规则 tab）：`Text { key: "rules-apply", label: ("应用","Apply"), prominent: true }`（调用 `reload_rules_on_vpn`，并 `notify("已应用规则","Rules applied")`）+ `Menu { key: "rules-more", items: [清空规则…（trash, destructive）→ confirm_destructive → rules_text 清空 + reload_rules_on_vpn] }`。
- 页面（`bg_grouped`，`ui_grouped_page_column`）：
  1. 分组「规则分组 / Rule Groups」：每个分组一行 `ui_switch_row_subtitle(标题, 副标题=规则文本(Mono), ..)`，例如标题「跨域响应头」、副标题「cors *」（不要再写成「CORS Headers (cors *)」）。
  2. 分组「快捷插入 / Quick Insert」：单元格里放一行**横向滚动**的 `scroll().horizontal()`，里面是 `ui_chip(mono=true)`，前面加 `Glyph::Plus` 12，chip 之间 gap_2，单元格内边距 px_4 py_3。点击行为不变（在末尾追加一行）。
  3. 分组「规则 / Rules」：单元格内放编辑器（去掉独立的 1pt 描边，错误态改为单元格内左侧 3pt `status_err_fg` 竖条，或单元格描边 1pt `status_err_fg` 二选一），高度改为 `max(200, window().height * 0.32)`，字号 14/20 Mono；编辑器下方、单元格内一行 Caption：有效时「✓ 3 条规则 · 语法有效」（`status_ok_fg`），有错误时「2 行有误：第 3、7 行」（`status_err_fg`）。
  - 分组脚注：「每行一条规则，例如 header api.vicanso.dev res set X-Debug 1。移动端不支持 map-local 和断点。」
- **删除**顶部「Rewrite & Filter Rules」卡片、「Syntax OK」徽标、Apply / Clear Workspace 两个大按钮，以及右上角单独的 ✓/! 字符。

## 8. 同步页（`sync_tab.rs`）

**未配对：**
1. Hero 分组（单元格内 px_5 py_6，居中，gap_3）：`Glyph::DeviceDesktop` 28 accent → Heading 17「连接桌面 zniff / Connect to zniff Desktop」→ Caption 15 fg_muted 居中「在桌面端打开「连接手机」，扫描二维码即可配对。/ Open Connect Phone in zniff Desktop and scan the QR code.」→ `mobile_cta_button`「扫码配对 / Scan QR Code」（`Glyph::QrCode`，发送 `HostCommand::SyncScanQr`）。
2. 分组「局域网中的桌面 / Desktops on This Network」：第一行 `ui_action_row("搜索局域网 / Search Network", Accent, Some(Glyph::Search), Busy(发现中))` → `request_mdns_discovery()`；发现到的每台桌面一行：标题 Body「zniff-mac.local」，副标题 Mono 13「192.168.1.42:8877」，行尾「填入 / Use」（accent Label）；点击行为不变（填入配对链接）。
3. 分组「手动配对 / Pair Manually」：单元格内一行 = `ui_text_input`（Md 44，Mono 14，flex_1，placeholder「zniff://pair?…」）+ gap_2 + Primary Sm「连接 / Connect」（输入为空时禁用；忙时禁用）→ `trigger_pair_exchange`。

**已配对：**
1. 分组「已配对桌面 / Paired Desktop」：`ui_value_row` 桌面名、`ui_value_row_mono` 控制地址、`ui_switch_row_subtitle("经桌面转发抓包 / Forward via Desktop", "VPN 流量通过桌面代理 / Route VPN traffic through the desktop proxy", ..)`。
2. 分组「同步 / Sync」：`ui_action_row` × 3，Accent，Busy(sync_busy)：「推送新增流量 / Push New Flows」（Glyph::Download 旋转 180° 或用 Replay）、「从桌面拉取规则 / Pull Rules from Desktop」（Download）、「推送规则到桌面 / Push Rules to Desktop」。同步警告横幅保留，放在这个分组的脚注位置。
3. 分组（无标题）：`ui_action_row("解除配对 / Unpair", Destructive, None, None)` → `confirm_destructive`，确认后执行现有的解除逻辑。
- Allow-Hosts 拒绝汇总（`allow_denied_summary_view`）放到最后一个分组里，组件内部只套用 Touch token，不重做。
- 未配对时**不显示**同步分组（不再展示三个禁用按钮）。

## 9. 设置页（`settings_tab.rs` 拆为 `settings_tab.rs` + 新建 `settings_ca.rs` + 新建 `settings_p12.rs`）

1. 分组「HTTPS 证书 / HTTPS Certificate」：
   - `ui_value_row` 状态：行尾 8pt 圆点 + 文字（未安装 fg_muted / 已安装待信任 status_warn_fg / 已信任 status_ok_fg）。
   - `ui_value_row_mono` 证书名称「zniff CA」。
   - 指纹行：`ui_stacked_row("SHA-256 指纹", 两行指纹 Mono 12)`，整行可点击复制；行尾 `Glyph::Copy` 16 accent，复制后 1.8s 内换成 `Glyph::Check` 16 `status_ok_fg`（沿用现有 timer）；a11y 名保持「复制 SHA-256 指纹 / Copy SHA-256 Fingerprint」，复制后「✓ 已复制 / ✓ Copied」。
   - `ui_value_row_mono` TLS 探针。
   - `ui_action_row`：「安装描述文件 / Install CA Profile」（Accent）、「验证 HTTPS / Verify HTTPS」（Accent，Busy=探测中）、「导入 / 导出 .p12 / Import / Export .p12」（Default + Chevron → 打开 p12 sheet）、「重新载入证书 / Reload CA」（Accent）。
   - 分组脚注：`trust_guidance_in(..)`（原文不变）。
2. 分组「会话 / Session」：`ui_action_row("导出 HAR / Export HAR", Accent, ..)`、`ui_action_row("清空会话… / Clear Session…", Destructive)` → `confirm_destructive("清空当前会话？/ Clear this session?", "所有未星标的请求都会被删除，无法恢复。/ All unpinned flows will be removed. This can't be undone.", "清空 / Clear")`。脚注：「只保留当前会话；超过内存上限时自动覆盖最早的记录。/ Keeps only the current session; the oldest flows are overwritten when memory is full.」
3. 分组「外观 / Appearance」：
   - 主题：单元格内两行——标题 Body「主题 / Theme」，下面是整宽 `theme_mode_segmented_control`（Touch 34 高）。
   - `ui_switch_row("降低透明度 / Reduce Transparency", ..)`。
   - 语言：`ui_action_row("语言 / Language", Default, None, Value(当前语言名))` → `alert_dialog().action_sheet()`，选项「简体中文」「English」「取消」；选中后调用 `toggle_language()`（只有当选择和当前语言不同时才调用）。
   - 文字大小：一行，左 Body「文字大小 / Text Size」，右「100%」（fg_muted，tabular）+ 两个 Secondary Xs 图标按钮 `Glyph::Minus` / `Glyph::Plus`（行为不变：`next_zoom_percent(±10)`），a11y「减小文字 / Smaller Text」「增大文字 / Larger Text」。
   - **删除**「触控密度」行和「系统字体倍率 … 最小触控热区：44pt」脚注（P8）。
- p12：从 `ui_modal` 改成和 §6 重放一样的 Large sheet；头部左「取消」，中「证书 .p12」，右无。内容分组：口令输入（`ui_validated_input`，Md 44）+ 错误提示 → 「导出 .p12」（Primary Sm）、「从文件导入 / Pick .p12 File」（Secondary Sm）→ 「Base64 导入」分组（输入框 + Secondary Sm「导入 / Import」）。

## 10. 文案对照表（全部用 `tr(zh, en)`；中文用全角标点）

| 位置 | 中文 | English |
|---|---|---|
| 开始 / 停止 | 开始抓包 / 停止 | Start / Stop |
| 状态说明 | 未在抓包 · 本机 MITM · {n} 条流量 | Not capturing · Local MITM · {n} flows |
| 状态说明（抓包中） | 抓包中 · 桌面桥接 · {m} / {n} 条流量 | Capturing · Bridge · {m} / {n} flows |
| 搜索 placeholder | 过滤请求 | Filter flows |
| 抓包页菜单 | 刷新 / 导出 HAR / 清空会话… | Refresh / Export HAR / Clear Session… |
| 清空确认 | 清空当前会话？ / 所有未星标的请求都会被删除，无法恢复。 / 取消 / 清空 | Clear this session? / All unpinned flows will be removed. This can't be undone. / Cancel / Clear |
| 过滤面板 | 重置 / 过滤 / 应用 / 快捷条件 / 域名 | Reset / Filter / Apply / Quick Presets / Hosts |
| 详情菜单 | 复制 cURL / 复制 URL / 导出 HAR | Copy cURL / Copy URL / Export HAR |
| 重放 | 取消 / 编辑并重放 / 发送 | Cancel / Edit & Resend / Send |
| 规则页 | 应用 / 清空规则… / 规则分组 / 快捷插入 / 规则 | Apply / Clear Rules… / Rule Groups / Quick Insert / Rules |
| 同步页 | 连接桌面 zniff / 扫码配对 / 搜索局域网 / 手动配对 / 连接 / 解除配对 | Connect to zniff Desktop / Scan QR Code / Search Network / Pair Manually / Connect / Unpair |
| 设置页 | HTTPS 证书 / 安装描述文件 / 验证 HTTPS / 重新载入证书 / 会话 / 外观 / 文字大小 / 语言 | HTTPS Certificate / Install CA Profile / Verify HTTPS / Reload CA / Session / Appearance / Text Size / Language |

术语遵守 `CONTEXT.md` 和 ui-ux 规则：用「过滤」，不用「筛选」。

## 11. 动效清单（写进各文件顶部的 `//! Motion Inventory` 注释）

| 变化 | 做法 | 时长 / 曲线 | reduce_motion |
|---|---|---|---|
| 按钮按下 | scale `PRESS_SCALE` + 底色加深 | `MOTION_PRESS_MS` | 不缩放，只换底色 |
| 列表行按下 | 只换底色 `bg_cell_pressed` | `MOTION_PRESS_MS` | 同左 |
| 开始↔停止 | 图标交叉淡入淡出（旧图标缩到 0.8 并淡出，新图标从 0.8 放大淡入），按钮底色过渡 | 240ms / `apple_spring_snappy` | 直接切换 |
| 抓包中状态点 | 透明度脉动 | `MOTION_PULSE_MS` | 静止 |
| chip 选中 | 底色、文字色过渡 + 勾号淡入 | `MOTION_INSTANT_MS` | 直接切换 |
| 分段切换 | 现有 `ui_sliding_indicator` | 现状 | 现状 |
| sheet / 推入 / 返回 / 下拉刷新 / alert | 全部用系统原生 | — | 系统处理 |
| 首次进入页面列表 | 不做入场波浪动画（抓包列表数据频繁变化，避免干扰） | — | — |

## 12. 实施阶段（每个阶段单独一个 PR，单独可回归）

| 阶段 | 内容 | 主要文件 |
|---|---|---|
| S0 先验证（不合入） | 在 Catalyst 上确认 4 件事：① `hit_slop`：在 34pt 按钮绘制边缘外 4pt 处 `app.press(sel, {position})` 能触发；② `header_right_items` + `menu` 能显示并通过 `id:<key>` 点击；③ `list().on_refresh` 有原生下拉刷新；④ `alert_dialog()` 在 Catalyst 显示，且 attach 测试能操作。结果写进 PR 描述 | 临时分支 |
| S1 基础层 | §3.1–§3.4、`Glyph` 新图标、`touch_list.rs`；kit 单测更新 | `zniff-ui/src/theme.rs`、`kit/tokens.rs`、`kit/button.rs`、`kit/surface.rs`、`kit/controls.rs`、`kit/segmented.rs`、`kit/touch_list.rs`（新建）、`icon.rs`、`kit/tests.rs` |
| S2 壳层 + 导航栏动作 | §3.5、§4 | `zniff-mobile/src/header_actions.rs`（新建）、`shell.rs`、`ui_helpers.rs` |
| S3 抓包页 | §5 | `capture_tab.rs`、`capture_toolbar.rs`（新建）、`flow_row.rs`（新建）、`filter_sheet.rs`（新建）、`zniff-ui/src/filter_autocomplete/`（只改 Touch 外观） |
| S4 详情 + 重放 | §6 | `detail_page.rs`、`detail_panels.rs`（新建）、`replay_modal.rs`、`zniff-ui/src/detail_timing.rs`、`json_tree/`、`body_search.rs`（只改 Touch 分支） |
| S5 规则 + 同步 + 设置 | §7–§9 | `rules_tab.rs`、`sync_tab.rs`、`settings_tab.rs`、`settings_ca.rs`（新建）、`settings_p12.rs`（新建） |
| S6 收尾 | 更新 `.agents/rules/ui-ux.md`：在「统一材质、光学字号与 Kit」下加一条：“Touch 下控件绘制尺寸为 28/34/44pt，命中区经 `touch_hit_slop` 补足 44pt；移动端低频操作进原生导航栏菜单；破坏性确认用 `confirm_destructive`”；更新 `docs/product-spec.md` 里移动端相关描述 | 文档 |

约束：新文件 ≤ 600 行，函数 ≤ 80 行（硬上限 120），参数 ≤ 7 个；不要给新函数加 `#[allow(clippy::too_many_arguments)]`（参数多就用结构体，例如 `RowSpec`）。**不得**用 `view().role(...)` 模拟按钮或开关，整行可点击一律用 `nsh_base::button()`，开关用 `switch()`。

**需要用户拍板的决策（实施前确认，默认按左侧方案）：**
- D1：Touch 按钮全部胶囊化（默认）还是用 10pt 圆角矩形。
- D2：深色模式页面底色用纯黑 `#000`（默认，和 iOS 一致）还是保留 `#141416`。
- D3：详情页隐藏不适用的「消息 / LLM」分段（默认）还是一直显示 5 段。

## 13. 测试与验收

### 13.1 命令门禁（每个阶段都要跑）
```bash
make fmt && make lint
cargo clippy --manifest-path app/Cargo.toml --target wasm32-unknown-unknown -- -D warnings
cargo clippy --manifest-path crates/Cargo.toml -p zniff-core -p zniff-ui --target wasm32-unknown-unknown -- -D warnings
make check-wasm && make check-crates && make verify-mobile && make test
scripts/test-ui-mobile.sh --target catalyst --screenshots /tmp/zniff-mobile-shots-after
```
桌面不回归：`make test` 中 zniff-ui 的 Compact 断言必须原样通过；Compact 下的 `ControlSize` 数值不能有任何变化（在 `kit/tests.rs` 里加一个快照断言：Compact 的 Xs/Sm/Md = 22/28/32）。

### 13.2 需要改的测试
- `crates/zniff-ui/src/kit/tests.rs`：原来断言 `height_for(Touch) >= 44` / `control_height_for(.., Touch) >= 44` 的地方，改成断言 `绘制高度 + 上下 slop >= 44`（用 `touch_hit_slop` 计算），并加一条：Touch Xs/Sm/Md 绘制高度 = 28/34/44。
- `crates/zniff-mobile/src/tests_ui.rs:31` 和 `kit/tests.rs:230-256` 里按布局帧断言 ≥ 44 的地方：整行（列表行、开关行）仍然断言帧 ≥ 44；胶囊按钮改为断言帧 ≥ 28 且 `帧高 + 2 × slop >= 44`。
- `crates/zniff-mobile/e2e/mobile_catalyst.test.tsx`：
  - 文案更新：`"Start VPN"` → `"Start"`，`"Stop VPN"` → `"Stop"`，`"Filter flows… (host: / status: / body:)"` → `"Filter flows"`，`"6 flows"` 改为匹配状态说明行（`text:/6 flows/`），`"Filter & Facets"` → `"Filter"`（sheet 标题），`"Pair With Desktop"` → `"Connect to zniff Desktop"`，`"Discover LAN"` → `"Search Network"`，`"HTTPS Root CA & Trust"` → `"HTTPS Certificate"`，`"Lang: 中 / EN"` → 点击「Language」后在 action sheet 里选「简体中文」，`"Rewrite & Filter Rules"` → `"Rule Groups"`，`"Single-flow replay"` → `"Edit & Resend"`（sheet 标题）。
  - 关闭按钮 / 主题单选的 `>= 44` 断言改为 `>= 28`，并新增一条 slop 测试：`app.press(selector, { position: { x: w/2, y: -4 } })` 能触发（S0 验证过才加）。
  - 新增：抓包页 `id:capture-more` 菜单 → 「Clear Session…」→ alert →「Clear」后列表为空；详情页 `id:detail-pin` 切换星标；规则页 `id:rules-apply` 出现 toast「Rules applied」。
- 按 ui-ux 规则补“带前置脏态的 A→B 转移测试”（无头）：① 过滤草稿已输入 + 已选 chip → 点「重置」→ 草稿清空，sheet 仍开；② 详情停在「LLM」段 → 切换到一条没有 LLM 的流 → 回到「概览」；③ 手机模式点开一行再返回 → 该行没有选中底色。

### 13.3 截图验收（Catalyst，@2x：1pt = 2px；暗色 + 亮色 + 中文各一组）
| 屏幕 | 可量化标准 |
|---|---|
| 抓包 | 开始按钮绘制高度 68±2px（34pt）；搜索胶囊 72±2px；第一行流量的顶边 ≤ 340px（170pt）；行与行之间没有空隙；2xx 状态码没有底色块；屏幕上只有一个实心蓝色元素 |
| 过滤面板 | 没有底栏；chip 高度 56±2px；没有「卡片里套卡片」 |
| 详情 | 底栏只有 1 个按钮；导航栏右侧有星标和 `…`；时序条外面只有一层容器 |
| 规则 | 快捷插入一行高度 ≤ 120px（含内边距）；页面上没有 44pt 的描边按钮 |
| 同步（未配对） | 只有一个实心按钮（扫码配对）；没有禁用的同步按钮 |
| 设置 | 不出现「Touch Density」「Min target」；指纹行可点击复制 |
| 全部 | 字号最小 12pt（24px），正文 ≥ 16pt；`grep -n "border_1()" crates/zniff-mobile/src/*.rs`（测试文件除外）只剩输入框聚焦 / 错误态的用法 |

退出后执行 `ps aux | grep -E "nsh-ios-host|zniff"` 确认没有残留进程，`scutil --proxy` 确认系统代理没有变化。

### 13.4 风险与回退
- `hit_slop` 在 Catalyst/iOS 原生宿主上不生效 → 回退方案：外层 `nsh_base::button()` 保持 44pt 透明帧，内层 `view()` 画 28/34pt 的胶囊；水平方向用负外边距抵消多出来的视觉间距。
- `header_right_items` 在 Catalyst 上不显示或点不到 → 把同样的按钮放在 `header_right(view)` 里（S2 的回退按钮已经覆盖这种情况）。
- `alert_dialog()` 在 attach 测试里没法操作 → 破坏性确认改用现有的 `ui_timed_confirm_danger_button`（3.5 秒两次点击）作为整行 destructive 按钮，规则同样合规。
- 下拉刷新不可用 → 在 `…` 菜单里保留「刷新」（本来就有）。

## 14. 非目标
- 不改桌面 / Web（`Density::Compact`）的任何外观和行为。
- 不改原生 tab bar、导航栈结构、平板分栏的列宽逻辑。
- 不改代理、VPN、同步协议、规则引擎的任何逻辑；所有按钮背后调用的 `MobileAppState` 方法保持不变（只是入口位置变化）。
- 不引入新的第三方依赖；`zniff-ui` / `zniff-mobile` 仍然零 `quickjs-jit`、零桌面平台 crate。
- 大标题（`header_large_title`）这一版不做（root 页由 4 个 tab 共用一个 `nav_page`，接入大标题风险高），以后单独评估。
