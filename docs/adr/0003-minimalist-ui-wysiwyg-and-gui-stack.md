# ADR 0003：极简 Acrobat 绯红 UI 架构、真所见即所得编辑引擎与 GUI 技术栈选型

- **状态**：已采纳（2026-12-24）

## 背景
RPG v0.1.0 完成了 12 个无头 PDF/OCR/转换/安全/对比/批处理与 CLI crate（Layer 0–3 共 11 个核心库 + Layer 4 `rpg-cli`）的引擎搭建，但在桌面端（`rpg-app`）与直接编辑体验上存在严重短板：
1. 界面直接裸用默认 `egui` 控件，顶栏将标签、9 个模式药丸和 4 个工具图标塞成一行，缺少画布滚动条、导航常驻控件与右键菜单，暗色模式存在多处 WCAG 对比度事故；
2. 直接编辑功能在抽取、分组、内联编辑、内容流剥离、字体重嵌入 5 个环节逐层丢弃原段落排版（粗斜体、衬线体、行内混合样式、软换行重排、行内矢量公式保护等），未能达到 Adobe Acrobat 级的所见即所得体验；
3. 需要评估是否引入新兴 Rust GPU UI 框架 `zed-industries/gpui` 替换 `eframe/egui`。

## 决策

### 1. GUI 技术栈：留守 `eframe 0.38.1 / egui`，不迁移至 `gpui`
经过针对本机/CI 环境、PDF 瓦片负载与 CJK/IME 成熟度的综合评估，决定继续基于 `eframe 0.38.1` + `egui-phosphor 0.15` 重构 `rpg-app`：
- **颜值瓶颈不在 `egui`**：外部参考项目 `Rabbit-Markdown` 已在完全相同的 `eframe 0.38.1` 上实现了原生级极简 UI、暗色主题、动画控件与画布级中文所见即所得编辑，证明自绘 Chrome 与合理设计系统即可彻底解决美观度问题。
- **零外部依赖与离线兼容性**：`gpui`（`0.3.0`，pre-1.0）在 Linux 强依赖 Vulkan + Wayland/XKB 系统开发库、在 Windows 依赖 `fxc.exe` HLSL 着色器编译，且在无独立 GPU 的虚拟机/远程桌面办公环境下软件渲染体验极差；留守 `eframe` 可完整维持 RPG 零外部运行时依赖、跨平台开箱即用及现有无头 `SoftwareCanvas` 离屏 CI 回归体系。
- **动态瓦片与中文 IME 成熟度**：`eframe` 纹理池天然适配 `hayro` 512×512 RGBA 动态瓦片且无需 BGRA 翻转；`Rabbit-Markdown` 已在 `eframe 0.38.1` 上验证完备的跨平台 OS IME（`IMEOutput` + 内联 `Preedit`）和 `Mapped` 画布编辑机制。
- **未来解耦保留**：因 Layer 0–3（11 个核心 crate）与 `rpg-cli` 严格零 GUI 依赖，未来若 `gpui` 达到 1.0+ 且生态完全成熟，可随时在 Layer 4 并行扩展替代壳，不影响全部核心引擎。

### 2. 产品形态与视觉风格：极简 + 左侧文档栏 + Acrobat 绯红
- **文档列表移入左侧栏**（可拖拽调宽、窄屏自动收纳），顶栏极简至单层 `52px`，中央仅放置 5 个高频文档模式（`阅读 | 编辑 | 批注 | 页面 | 表单`），4 个低频工作台（`转换/PDF-A`、`安全/签章`、`文档对比`、`批处理`）收口至右上角「工具箱 ▾」；
- **底栏 `32px` 全模式常驻页码跳转、视图切换与缩放控制**，画布补齐纤细悬浮滚动条；
- **默认主题采用 Acrobat 绯红（`#C6222B` 浅 / `#FF7A82` 深）**，90% 界面保持中性克制留白，并拆分 Chrome 配色与纸张自适应画布 Token（`Normal`/`Sepia`/`DarkInvert`），通过单元测试强制全量文本对与 `SrcOver` 高亮组合满足 WCAG 2.1 对比度 `>= 4.5:1`。

### 3. Acrobat 级真 WYSIWYG 直接编辑架构
- **模型升级**：从扁平 `String + TextBlockStyle` 升级为 `EditableTextBlock + Vec<RichTextRun>`；由于 `hayro-font 0.6.0` 对 Type1/Standard-14 固定返回 `font_data() == None` 且 `hayro-interpret` 不暴露 `/Font` 资源键，采用基于 `hayro_syntax::content::TypedIter` 的内容流状态遍历结合 `PageFontCatalog`（`/Resources /Font` + `/FontDescriptor`）精确还原粗斜体、衬线、等宽与字色，提前跳过 `3 Tr` 不可见 OCR 层，并还原软换行、切分表格列与目录项；
- **字体回写分级**：严格准入的原 PDF 嵌入字体直复用（Tier 1：可逆编码 + 字形全命中 + Form 字体安全提升）→ 按原字体名/风格精确匹配并子集嵌入完整字族（Tier 2：补齐 Serif/Italic/CJK 宋体并写入真实 `FontDescriptor` 元数据保障二次编辑不丢样式），并将子集打包解耦为后端无关构建器以同时服务 `lopdf` 与 `IncrementalWriter`；
- **画布原位编辑**：放弃默认 `egui::TextEdit` 覆盖层，借鉴 `Rabbit-Markdown` 的 `Mapped`（`Galley` + `stops`）与扩展文档 WYSIWYG `FontFamily` 实现原位精准落光标、编辑/预览/落盘三态一致、原生 OS IME 锚定、未滤镜局部背景色预览遮罩与防遮挡浮动格式工具栏。

### 4. 工程治理：多路 Subagent 多视角审查制度
将「每次实质代码改动后必须并行拉起多路独立 Subagent 从架构、视觉、HCI、引擎正确性、性能测试五个正交视角交叉 Review 并清零 P0/P1」写入 [CODE_HEALTH.md](../CODE_HEALTH.md) 与 [REVIEW_PROTOCOL.md](../REVIEW_PROTOCOL.md)，作为不可绕过的工程质量门禁。

## 后果
- 正面：零框架迁移沉没成本，100% 精力聚焦在真正决定产品可用性的 UI/HCI 极简重塑与 Acrobat 级保真编辑引擎，同时保持全栈零依赖、低内存与高测试覆盖率。
- 权衡：在 `eframe` 上实现自绘 Chrome 与 `Mapped` 富文本画布编辑器需要严谨的模块化拆分（严格控制单文件 `< 350/500` 行）和持续的多视角视觉/HCI 审查，以防止 UI 代码再次退化为臃肿原型。
