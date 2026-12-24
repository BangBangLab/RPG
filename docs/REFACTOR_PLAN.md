# RPG 全面重构实施方案与阶段路线图

本文档是基于全栈深度审计（UI/Chrome、核心阅读引擎、编辑与内容流管线、人机交互 HCI 及 `Rabbit-Markdown` 对照）制定的**可执行分阶段重构方案**。所有阶段必须严格遵循 [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md)、[CODE_HEALTH.md](CODE_HEALTH.md) 与 [REVIEW_PROTOCOL.md](REVIEW_PROTOCOL.md)。

---

## 1. 总体架构决策摘要

详见 [ADR 0003：极简 UI 架构、真所见即所得编辑与 GUI 技术栈选型](adr/0003-minimalist-ui-wysiwyg-and-gui-stack.md)：
- **GUI 框架**：继续基于 `eframe 0.38.1` + `egui-phosphor 0.15`，不迁移至 `gpui`（保护零外部依赖、无头离屏 CI 回归、稳定中文 IME 与可控动态瓦片显存池，并直接吸收 `Rabbit-Markdown` 生产验证过的自绘 UI 与 `Mapped` 原位编辑范式）。
- **核心产品定位**：极简 Acrobat 绯红主题、左侧文档/导航栏、常驻底部翻页与缩放栏、全域右键菜单、以及 Acrobat 级不丢原排版的所见即所得 PDF 直接编辑。
- **架构红线不变**：Layer 0–3（11 个核心 crate）与 Layer 4 `rpg-cli` 共 **12 个无头 crate** 保持零 GUI 依赖、全仓 13 个 crate 零网络依赖、`rpg-io` `#![deny(unsafe_code)]`（仅 `src/mmap.rs` 审计放行）其余 12 个 crate `#![forbid(unsafe_code)]`；生产 `src/` 理想 `< 350` 行、新增/修改文件硬上限 `<= 500` 行（详见 [CODE_HEALTH.md](CODE_HEALTH.md) §4）。

---

## 2. 分阶段实施路线图（4 Phases）

每个子里程碑（例如 Phase 1.1、Phase 1.2 等独立逻辑单元，而非拖延到整 Phase 数千行收尾时）均可独立编译、独立通过自动化测试与视觉验收，并**必须逐个子里程碑**通过 [REVIEW_PROTOCOL.md](REVIEW_PROTOCOL.md) 的多路 Subagent 审查门禁。

---

### Phase 1：止血 P0 稳定性缺陷 + 极简 Acrobat 绯红 UI 骨架重塑

**目标**：彻底根治最影响稳定性和第一眼观感的 P0 缺陷，加固自动化架构护栏，落地全新 `Rabbit-Markdown` 级极简自绘 UI 框架并有序退役旧原型 UI 代码。

#### 1.1 引擎/生命周期 P0 止血与工程护栏加固
- **瓦片缓存与错误态修复**（`rpg-render/src/scheduler.rs`, `rpg-app/src/canvas/render.rs`, `app/mod.rs`）：
  - `TileKey.revision` 仅绑定实际底层 `PdfDocument` 文档版本（`doc_revision`），彻底与覆盖层打字/批注/OCR 的 `overlay.revision` 解耦，根治每敲一字全页白屏闪烁与缓存打爆；
  - 瓦片光栅失败时缓存失败标记并在页内展示优雅占位提示，彻底根治 100% CPU 无限重试死循环；
  - 缩放切换时保留上一缩放级别的降采样纹理做底图回退，消除缩放白闪。
- **跨标签 OCR 污染、OCR 显式落盘与关闭保护**（`rpg-ocr/src/pipeline.rs`, `rpg-app/src/app/mod.rs`, `actions.rs`, `main.rs`）：
  - `OcrEvent` 与队列键携带 `doc_id` / `Weak<PdfDocument>`，结果严格按文档匹配投递；关闭标签仅取消该文档队列；
  - Auto-OCR 结果作为会话检索层安装，**不再**把纯阅读打开的扫描 PDF 标记为未保存脏状态或污染撤销栈；同时提供显式操作（点击底栏 OCR 徽章或文件菜单「嵌入 OCR 文字层并保存」）将本次会话 OCR 层提升至 `overlay`，保证增量写回 `3 Tr` 可搜索层能力畅通；
  - 关闭脏标签与退出窗口（拦截 `ctx.input(|i| i.viewport().close_requested())` → `ViewportCommand::CancelClose`）统一弹出「保存 / 不保存 / 取消」确认对话框；修复关闭标签后 `active_tab` 偏移问题；
  - 启动时设置 `ctx.options_mut(|o| o.zoom_with_keyboard = false)`。
- **安全面板与基础表单 Bug 立即清理**：
  - 删除 `chrome/security.rs` 中 4 处复制粘贴的重复警告块（同时将该 564 行文件拆分至 `<= 500` 行）；
  - 修复 `chrome/form_designer.rs` 单选框导出值完全不可输入与复选框导出值不可清空的 Bug；
  - 修复 `chrome/organizer_insert.rs` 取消后残留幽灵文件名 Bug；
  - 修正 `pdfa.rs` 错别字 `"运行合规模检"` → `"运行合规预检"` 及 `modals.rs` 文档属性全中文/双语化。
- **工程护栏机械化加固**（`Cargo.toml`, `crates/rpg-io/Cargo.toml`, `crates/rpg-cli/tests/arch_guard.rs`）：
  - 在 `[workspace.lints.clippy]` 与 `crates/rpg-io/Cargo.toml` 正式启用 `too_many_lines = "warn"` 与 `cognitive_complexity = "warn"`（让 `clippy.toml` 的 `90` / `28` 阈值真实生效，对极少数存量待拆函数施加带 TODO 的精确局部 `#[allow(...)]` 棘轮）；
  - 升级 `arch_guard.rs` 增加：空白归一化 `allow(unsafe_code)` 检查、`[workspace.dependencies]` 集中声明检查、生产 `src/` 行数红线与存量只降不升棘轮、以及 `crates/rpg-app/src/` 除 `theme/` 外禁止硬编码 `Color32::from_rgb`/`from_rgba*` 与禁止 UI 内部术语字符串检查。

#### 1.2 极简 Acrobat 绯红设计系统与自绘 Chrome（`crates/rpg-app/src/theme/`, `chrome/`）
- **拆分模块化的 `theme/` 与全仓 `.ttc` SC 面索引修复**：
  - `rpg-io/Cargo.toml` 引入 `ttf-parser.workspace = true`，`rpg-io/src/fonts.rs` 统一返回 `(Arc<Vec<u8>>, u32)`（SC 简体子面索引）并同步传播到全仓 4 个消费方：`rpg-app/src/theme/`、`rpg-render/src/fonts.rs`、`rpg-pdf/src/content_edit/font_embed.rs`、`rpg-convert/src/pdf_out/fonts.rs`；
  - `theme/palette.rs`：实现 Acrobat 绯红默认配色（Light/Dark）、扩展主题色及**画布纸张自适应 Token**，附带 **4 类 WCAG 自动化单元测试**（Chrome 56 对 + 主按钮 + `Normal`/`Sepia`/`DarkInvert` `SrcOver` + 描边）；
  - `theme/fonts.rs`：4 条 Chrome 字体通道（`Proportional` / `Bold` / `Monospace` / `Icon`），共享 `Arc` 零克隆；
  - `theme/widgets.rs`：自绘极简控件原语（`stroke_inside`, `icon_button`, `pill_button`, `segmented_control`, `toggle_switch`, `stepper`, `short_text`）。
- **全新自绘主壳布局（`chrome/shell.rs`, `header.rs`, `sidebar/`, `status.rs`, `menu/`）**：
  - 左侧栏（可拖拽 `220..=360px`，`<860px` 自动收敛）：品牌区 + 「打开 / 新建」 + **打开的文档 / 最近文件列表**（未保存红点、悬停 `×`、中键关、右键菜单）+ 4 图标导航分页（缩略图 / 目录 / 批注 / 搜索）+ 底部工具区；
  - `52px` 极简顶栏：文档名下拉文件菜单 + 中央 5 模式动画分段切换器（`阅读 | 编辑 | 批注 | 页面 | 表单`）+ 右侧 `查找`、`保存`、`导出 ▾`、`工具箱 ▾`、`⋯`；
  - `32px` 常驻底部导航与状态栏：左侧状态点/进度+取消/可点徽章，右侧全模式常驻页码跳转、前进后退（`Alt+←`/`Alt+→`）、视图切换、缩放 `− 100% +` 与专注模式；**清除所有 `Cache | GPU` 与 `MemoryMapped` 调试文本**；
  - 居中极简欢迎页（含最近文件 + 拖放蒙层）、重构统一 `Overlays::modal` 遮罩弹窗（修复全部弹窗 `Esc` 失效 + 自动聚焦）、底部居中悬浮 Toast（带 `request_repaint_after` 与错误/成功语义色）。
- **用户偏好持久化**（`crates/rpg-app/src/prefs.rs`，`rpg-app/Cargo.toml` 启用 workspace `serde`/`serde_json`）：防抖 800ms 持久化主题、强调色、语言、侧栏宽/显隐、默认缩放、最近打开文件列表。
- **`rpg-app` 模块替换与旧文件退役预算**（杜绝新旧两套 UI 并存和超限文件）：
  - **Phase 1 退役**：删除旧 `theme.rs`、`chrome/bars.rs`、`chrome/toolbar.rs`、`chrome/ribbons.rs`、`chrome/sidebar.rs`，由 `theme/*`、`chrome/shell.rs`、`chrome/header.rs`、`chrome/sidebar/*`、`chrome/status.rs`、`chrome/menu/*` 完全替代；拆分超长测试文件 `tests/visual_scenarios.rs`（959 行）为按场景独立模块（单文件 `< 400` 行）；拆分 `app/mod.rs`（468 行）与 `app/actions.rs`（463 行）至 `< 350` 行；
  - **Phase 3 退役**：删除旧 `chrome/edit_ui.rs`（481 行）与 `canvas/edit_overlay.rs`（430 行），由 `canvas/wysiwyg/*` 替代；
  - **Phase 4 拆分**：将 `chrome/batch.rs`（534 行）与 `chrome/diff.rs`（495 行）拆分至 `<= 400` 行。

#### Phase 1 验收标准
- 实机 Xvfb 截图对比：欢迎页、亮/暗色阅读页、目录/缩略图侧栏、菜单下拉、设置弹窗、编辑/批注/页面/表单模式切换；
- 同步更新 `docs/ARCHITECTURE.md` §3 中的 `rpg-app` 模块映射表；
- 视觉上达到 `Rabbit-Markdown` 同等级别极简克制感；4 类 WCAG 单测、`arch_guard`、全量 `cargo test --release` & `clippy -D warnings` 全部零警告通过。

---

### Phase 2：核心阅读、导航、检索与 HCI 肌肉记忆闭环

**目标**：把 RPG 的基础阅读器体验打磨到不输 Acrobat / Chrome / macOS Preview。

- **视口、滚动条与缩放引擎**（`canvas/scrollbar.rs`, `canvas/layout.rs`, `canvas/mod.rs`, `tab.rs`）：
  - 新增纤细悬浮垂直/水平滚动条（先于画布消费拖拽事件）；
  - 面板开关与模式切换时严格保持当前阅读页与相对偏移锚定，彻底根治视口“瞬移”；
  - 光标/视口中心锚定缩放（同步更新 `scroll.x`/`scroll.y`）+ `Ctrl+滚轮` 指数平滑阻尼；
  - 修复双页对开模式 `NextPage`/`PageDown` 卡在第 1 页的 Bug；支持非连续单页、封面双页（第 1 页单页，2-3 对开）、阅读视图顺时针旋转（并在 `canvas/layout.rs` 建立统一的临时 `view_rotation` `PagePoint <-> Screen` 变换管线，保证选区、链接、批注、表单与 WYSIWYG 原位编辑在任意旋转视图下命中与绘制 100% 精确）；
  - 支持中键拖拽平移、按住 `Space` 临时抓手平移、`Shift+滚轮` 横滚、方向键/`Space`/`Home`/`End` 键盘导航、前进/后退导航历史栈（`Alt+Left/Right`）。
- **Named Destinations、大纲与链接**（`rpg-pdf/src/outline.rs`, `links.rs`, `document.rs`）：
  - 完整解析 Catalog `/Names -> /Dests` 与 `/Dests` 字典，修复 LaTeX/Word/Chrome/InDesign 书签与页内链接失效；
  - 修复旋转页目标 Y 坐标换算；缓存 `page_object_map` 消除 O(N) UI 线程卡顿；
  - 链接悬停显示底部轻胶囊目标预览（URL 或目标页）+ URI 协议安全过滤；拖选文本可穿透链接；
  - 侧栏目录支持父节点单击直跳 + 独立折叠三角 + 稳定路径 ID + 当前章节高亮；缩略图自动跟随当前页并实时反映 `PagePlan` 旋转/增删。
- **异步防抖全文搜索与完整 `Ctrl+F` 工作流**（`rpg-text/src/search.rs`, `index.rs`, `chrome/find.rs`）：
  - 搜索全面迁出 UI 线程（带 150ms 防抖与 `JobToken` 取消，打字零卡顿）；
  - `Ctrl+F` 自动聚焦并全选，支持 `Enter`/`F3` 下一个、`Shift+Enter`/`Shift+F3` 上一个、`Esc` 退出并还焦点，不再劫持侧栏页签；
  - 修复跨行短语匹配与 CJK 整词匹配；命中时同步横向滚入视野。
- **文本选区、全域右键菜单与保存闭环**（`rpg-text/src/layout.rs`, `selection.rs`, `chrome/menu/`, `app/file_ops.rs`）：
  - 改进多栏检测避免双栏串行；支持跨页选区、`Shift+Click` 扩展、双击 CJK 合理分词、三击选段、`Ctrl+A` 全选、边缘自动滚屏；
  - 补全全部 9 类场景的上下文右键菜单；
  - 实现真正分离的 **保存（原地原子写盘 + `FileStamp` 冲突检测）** 与 **另存为**：异步保存绑定 `saved_rev = tab.overlay.revision()` 并在完成时校验相等后才无缝重载 `tab.doc` 与清空 `tab.overlay`（防止保存期间新编辑被吞）；含数字签名的文档需重写结构时 `Ctrl+S` 自动分流为另存为；Windows 下针对活跃 `mmap` 大文件原地写盘前安全释放/切回 `SafePaged`（失败则优雅回退另存为）；修复密文脱敏静默丢弃其他编辑；新增外部文件变更检测条（支持重载/另存）与打印入口。
- **命令面板与焦点路由升级**：真正模糊匹配、方向键自动滚屏、全行可点击、点击外部关闭、IME 组合安全保护。

---

### Phase 3：Acrobat 级真所见即所得（WYSIWYG）内容直编引擎重构（核心重点）

**目标**：点击页面上的段落即可像 Adobe Acrobat 一样直接所见即所得修改，且**绝不丢失原段落的字体、字号、粗细、斜体、颜色、行距、对齐、混合行内样式与自动重排**。

#### 3.1 富文本段落模型、高保真抽取与跨 Crate 契约（`rpg-model`, `rpg-pdf`, `rpg-text`, `rpg-edit`, `rpg-cli`）
- **基于 `TypedIter` + `PageFontCatalog` 的 PDF 字体元数据提取**（`rpg-pdf/src/stream_fonts.rs`, `text_meta.rs` + `rpg-text/src/structured/collector.rs`）：
  - 在 `PdfDocument` 侧建立按页缓存的 `PageFontCatalog`（解析 `/Resources /Font` 的 `/BaseFont`、`/Subtype`、`/Encoding`、`/ToUnicode`、`/FontDescriptor` 中的 `/Flags`、`/FontWeight`、`/ItalicAngle`、`/StemV`、`/Ascent`、`/Descent` 与字体流 `ObjectId`）；
  - 鉴于 `hayro-font 0.6.0` 对 Type1 / Standard-14 固定返回 `font_data() == None` 且 `hayro-interpret` 不暴露 `/Font` 资源键，使用基于 `hayro_syntax::content::TypedIter` 的轻量内容流文本状态遍历（跟踪 `Tf`/`Tr`/`Tc`/`Tw`/`Ts`/`Tm`/CTM/Form XObject）直接关联 `PageFontCatalog` 并预先跳过 `3 Tr` 不可见 OCR 层，再与 `hayro-interpret` 字形几何对齐；
  - 保持 Layer 1 无耦合：不让 `rpg-text` 依赖 `rpg-render`（避免引入 `hayro`/`vello_cpu` 光栅化器），将共享的 `hayro_interpret::InterpreterSettings` 字体解析构建下沉为薄公共工具（由 `rpg-io::fonts` 驱动）。
- **模型与编辑栈升级**（`rpg-model/src/content_edit.rs`, `rpg-edit/src/history.rs`, `content_cmds.rs`, `content_state.rs`, `rpg-cli/src/edit_cmds.rs`）：
  - 升级为统一命名的 `EditableTextBlock` + `Vec<RichTextRun>`（每段 Run 携带 `text`、`font_ref`、`family: Sans/Serif/Mono`、`weight: u16`、`italic: bool`、`font_size_pt: f32`、`color: AnnotColor`、`underline: bool`、`char_spacing_pt: f32`、`baseline_shift_pt: f32`）；段落级保留 `first_baseline_y`、`line_height_pt`、`align`、`first_line_indent_pt` 与逐行紧致剥离矩形 `orig_line_rects: Vec<PageRect>`；
  - 同步更新 `rpg-edit`（`history.rs` 实现 `700ms` 时间窗 + 操作类别感知的撤销合并，统一 `content_cmds.rs`/`content_state.rs`）与 `rpg-cli/src/edit_cmds.rs`；
  - **受限文档编辑守卫**：进入「编辑」模式时检测 `doc.is_encrypted()` / `!can_modify()` / 已签名文档，立即展示非阻塞只读顶部提示条并提供一键「解密并解锁编辑」或「另存副本以编辑」。
- **智能版面分段与软换行还原**：
  - 在 `lines.rs` / `editable.rs` 中先按列间隙、表格规则线与目录引导符切分独立单元格/列块，彻底避免合并表格列和目录页码；
  - 基于行尾填充度、标点与缩进识别软换行 vs 硬换行：软换行合并为连续文本流（中英文按规则决定是否插空格），实现真正的段落重排（Reflow）；
  - 检测段落内嵌非文本对象（矢量公式/小图标）区间，标记受保护边界，避免盲目白底抹除或叠字重影。

#### 3.2 原字体优先复用与后端无关子集字体嵌入（`rpg-io/src/fonts.rs`, `rpg-pdf/src/content_edit/`）
- **扩展系统/内置字体库**：在 `FontRole` 补齐 `SerifRegular/Bold/Italic/BoldItalic`、`SansItalic/BoldItalic`、`MonoBold`、`CjkSerifRegular/Bold`（宋体/明朝），统一返回 `(Arc<Vec<u8>>, u32)` 简体中文索引；彻底修复 `Serif` 掉进无衬线 CJK 的致命 Bug。
- **双层回写策略与严格准入门禁**：
  1. **Tier 1 原字体直复用**：仅当该 `RichTextRun` 原 PDF 字体具备确定性可逆编码（可逆 `/ToUnicode` 或标准简单 `/Encoding`+`/Differences`、无连字歧义、编辑后所有字符均位于原字形集与字宽表内，且 Form XObject 局部字体已安全提升至页级 `/Resources /Font`）时直接复用原 `/Font`，实现像素级零差异；
  2. **Tier 2 高保真子集嵌入**：任一字符或编码不满足 Tier 1 条件时无缝降级，按原字体名/风格精确匹配并子集嵌入 Type0 `Identity-H` + `/ToUnicode`，写入真实的 `BaseFont` 风格后缀、`Flags`（Serif/FixedPitch/Italic 位）、`ItalicAngle` 与 `StemV`，确保二次打开编辑仍 100% 还原样式；
  3. **抽离后端无关子集构建器**：将 `font_embed.rs` 的核心子集打包（SFNT 子集字节、字宽数组、`/ToUnicode` CMap 与 `FontDescriptor` 元数据）解耦为后端无关结构，同时服务 `lopdf::Document`（`content_edit`）与 `IncrementalWriter`（Phase 4 的 `annot_ap.rs` / `form_ap.rs`）。
- **多 Run 排版发射器（`text_layout.rs`）**：支持段内混合字体/字号/颜色/粗斜体折行、保留手动前导缩进、支持 `Justify` 两端对齐与精确首行基线定位，不再出现 `0.85 vs 0.88` 垂直跳位。

#### 3.3 内容流剥离引擎修复（`rpg-pdf/src/stream_ops.rs`, `stream_fonts.rs`, `stream_geom.rs`）
- 修复 Form XObject 自身 `/Resources /Font` 解析与真正有界多层递归；
- 同一 Form XObject 多次 `Do` 按实例独立写时复制，使用 `alloc_unique_resource_name`；
- 修复 `TJ` 全剥离不保留累计位移；
- 使用 `orig_line_rects` 逐行紧致剥离，减少邻行/邻列误删；修复负字号 `Tf`、Type3 `/FontMatrix`、Standard-14 宽度估算；
- 修复 Form XObject 图像提取与重放，JPEG 插入/替换直通 `/DCTDecode` 避免 10–100 倍膨胀，修复图像纹理按 LRU 淘汰与防句柄复用冲突。

#### 3.4 基于 `Rabbit-Markdown` `Mapped` 架构的画布原位 WYSIWYG 编辑器（`rpg-app/src/canvas/wysiwyg/`）
- **文档 WYSIWYG 字体通道扩展**（`rpg-app/src/theme/fonts.rs`）：注册 `Serif`、`SerifBold`、`MonoBold`、`SansItalic`、`SansBoldItalic`、`SerifItalic`、`SerifBoldItalic`（使用 `FontData::from_blob(arc, face_index)` 加载真实斜体/衬线字形）。
- **全新原位富文本编辑模块**（视需要在根 `Cargo.toml` `[workspace.dependencies]` 声明并由 `rpg-app/Cargo.toml` 引入 `unicode-segmentation` 保障 CJK/Emoji 簇光标移动）：
  - `mapped.rs`：实现 `Mapped`（`Arc<Galley>` + 逐字符字节偏移 `stops`），用多 Run `LayoutJob`（匹配真实 WYSIWYG `FontFamily` + `line_height` + `align` + `keep_trailing_whitespace = true`）绘制与排版；
  - `editor.rs`：单击/双击在精确点击字符落入闪烁光标、选区高亮、双击选词、三击选段、方向键/Home/End、与 `tab.history` 统一的单一撤销栈（`700ms` 同类合并）、自动向下扩高不裁切；
  - `ime.rs`：原生 OS IME 支持（`IMEOutput` 精确光标锚定、`IMEOutput::should_interrupt_composition` 失焦安全中断、`ImeEvent::DeleteSurrounding { before_chars, after_chars }`、内联 `Preedit` 下划线 + `set_focus_lock_filter`）；
  - `floating_bar.rs`：借鉴 `Rabbit-Markdown` `selection.rs` 的防遮挡浮动格式工具栏（字体族、字号步进器、粗体/斜体/下划线、文字颜色含自定义色盘、对齐、行距、删除、展开更多属性），点击工具栏绝不丢失编辑焦点；
  - 局部背景色遮罩在 `rpg-app` 按未加滤镜的 PDF sRGB 懒采样并实时适配当前 `RenderTheme`（仅作画布预览遮罩，绝不写入保存后的 PDF）。

#### Phase 3 验收标准
- **CI 强制回归基准**（提交至仓内的合成测试夹具）：覆盖多栏、衬线/无衬线/等宽、粗斜体、中英混排、行内混合样式、表格单元格、目录缩进、0/90/180/270° 旋转页与加密/只读受限文档；
- **可选本地实文档抽检**（通过环境变量 `RPG_SAMPLE_PDF` 运行，不入库）：使用 `研究笔记.pdf`、`城市里的自然观察.pdf` 等真实出版/Markdown 导出 PDF 复核：
  - 双击任意标题/正文段落编辑前后：**字号、粗细、衬线/无衬线/等宽、颜色、行距、对齐、行内混合样式肉眼几乎无差异**；
  - 修改第一行后段落自动平滑重排，绝不出现硬换行断行或压住下一行；
  - 保存后自动重载，经 `hayro` 与 `lopdf` 双引擎交叉校验，零残影、零叠字、支持连续二次编辑保存。

---

### Phase 4：批注、表单与辅助工作台（Organize / Diff / Convert / Security / Batch）打磨

**目标**：消除批注/表单重影与中文空白缺陷，补齐各工作台的 HCI 断层与缺失控件。

- **批注与表单零重影 + 中文/旋转页支持**：
  - **双层无重影渲染**（尊重 `hayro 0.10.0` 仅有页级 `RenderContent::PAGE | ANNOTATIONS` 开关的现实，同时坚守 Phase 1.1 `TileKey` 零抖动不变式）：
    - 未修改/删除原 PDF 批注与表单的页面走快速路径渲染 `RenderContent::all()`（完整保留复杂原厂 `/AP` 与签章外观）；
    - 一旦某页存在已修改/删除的原生批注或表单，该页基础底图瓦片切换为纯 `RenderContent::PAGE`（仍仅按 `doc_revision` 缓存，后续编辑零抖动），未修改的原生批注/表单由独立缓存层（或覆盖层绘制，复杂 `/AP` 印章按单页过滤回退）呈现，已修改/新增项由 `rpg-app` 覆盖层绘制，彻底消除双重渲染与残影；
  - `annot_ap.rs` 与 `form_ap.rs` 复用 Phase 3.2 抽离的后端无关 CJK 子集字体构建器写入 `IncrementalWriter`；为 `annot_ap.rs` 补齐页面 `/Rotate` 矩阵变换，并对 `form_ap.rs` 既有 `emit_oriented_ap` 补齐 90°/270° 旋转页 + 中文表单双引擎回归测试；
  - 画布支持已有批注的拖拽移动、缩放、改色与原位编辑；真实绘制拖拽预览（箭头/椭圆/高亮贴字行）；便签改为悬停/选中展开浮卡；
  - 表单填写支持随缩放自适应字号、视觉 Tab 顺序、`required` 必填视觉提示；表单设计器支持拖拽定尺寸、点击签名域引导签章、对齐辅助线与数值 `X/Y/W/H`。
- **页面组织器补全**：补齐拆分（Split）与裁剪（Crop）UI、多选拖拽重排（含浮影与边缘自动滚屏）、`Ctrl+A`/反选/复制页、图片页保持纵横比缩放、外源插页支持加密密码输入。
- **4 大工具箱工作台极简打磨（收口于顶栏「工具箱 ▾」内）**：
  - **转换与 PDF/A**：`pdfa_audit_report` 与附件归属到每份文档防串台；导出图像默认 `RenderTheme::Normal`（不偷带夜读反色）；PDF/A 导出后留在工作台展示合规结果并提供「打开归档副本」按钮；暴露 OCR 加载失败诊断；
  - **安全与签章**：密码字段补齐显隐切换与确认密码；支持在现有签名域上签章与四角预览；新建加密后直接用已输入密码打开（不再弹窗反问）；
  - **文档对比**：支持预览缩放/平移、线程池复用与加载转圈（切页不留旧页底图）、暴露忽略空白/大小写/OCR 开关、支持互换 A↔B、带入文档名导出报告、补齐取消按钮；
  - **批处理**：默认空步骤队列（提供可选配方模板）、支持查看/编辑每步参数、补齐 PDF/A 级别/导出格式/创建/拆分/解密/证书选择器、单条删除输入、`VerifySignatures` 加载默认信任库、补齐失败重试/完整错误悬停/打开输出目录与全局进度徽章。

---

## 3. 持续验证与回归门禁

每一项逻辑子里程碑改动落地后，必须依次通过以下 4 道门禁（与 `.github/workflows/ci.yml` 保持一致），缺一不可：
1. **静态与架构门禁**：
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test -p rpg-cli --test arch_guard`
2. **功能与跨引擎门禁**：
   - `cargo test --release --workspace --all-targets`（含 4 类 WCAG 对比度单测、`hayro`+`lopdf` 双引擎 Oracle 回读测试、离屏 GUI Harness 测试）；
3. **真机/离屏视觉验收**：对涉及 UI、画布视觉或编辑渲染的改动，运行视觉截图测试（`cargo test -p rpg-app -- visual`）与 Xvfb 实拍亮/暗色及交互前后 PNG 截图并逐图核查；
4. **多路 Subagent 独立审查门禁**：严格按 [REVIEW_PROTOCOL.md](REVIEW_PROTOCOL.md) 启动多路正交 Subagent 交叉审查并清零全部 P0/P1 问题（不得单方跳过或口头豁免）。
