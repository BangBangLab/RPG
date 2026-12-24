# RPG (Rust PDF Glyph) 宏观架构

本文档定义 RPG 的 Workspace 分层、数据流、坐标系契约以及"从需求定位代码"的模块映射表。所有新增代码必须遵守此架构与全套工程治理文档：
- [设计系统与人机交互（HCI）约束](DESIGN_SYSTEM.md) — 极简 Acrobat 绯红视觉规范、左侧文档栏架构、全域 HCI 红线与 Acrobat 级所见即所得编辑标准
- [全面重构实施方案与阶段路线图](REFACTOR_PLAN.md) — Phase 1–4 实施计划、缺陷映射与验收门禁
- [代码健康与长期维护宪法](CODE_HEALTH.md) — 分层/安全/复杂度/性能/测试/审查红线
- [多路 Subagent 多视角代码审查规程](REVIEW_PROTOCOL.md) — 每次改动后必须执行的 5 路正交审查 SOP 与阻断门禁
- 架构决策记录：[ADR 0001](adr/0001-hybrid-io-and-unsafe-boundary.md) · [ADR 0002](adr/0002-dual-pdf-engine-and-incremental-save.md) · [ADR 0003](adr/0003-minimalist-ui-wysiwyg-and-gui-stack.md)

## 1. Workspace 分层（5 层严格无环 DAG）

```text
Layer 4 (Applications):   rpg-app (eframe/egui)               rpg-cli (Headless CLI & Bench)
                             │      │        │                     │       │
Layer 3 (Workflow):          │      └────────┴──── rpg-batch ──────┘       │
                             │                     │   │                   │
Layer 2 (Domain Engines): rpg-edit   rpg-convert  rpg-security  rpg-diff ──┘
                             │            │            │           │
Layer 1 (Core Engines):   rpg-render   rpg-text     rpg-ocr     rpg-pdf
                             │            │            │           │
Layer 0 (Foundation):               rpg-io (mmap quarantine)   rpg-model
```

- **硬约束**：Layer 0–3（11 个核心 crate）与 Layer 4 `rpg-cli` 共 **12 个无头 crate** 禁止依赖 GUI crate（`eframe`、`egui`、`egui-phosphor`、`rfd`、`arboard`）；**全仓 13 个 crate（含 `rpg-app`）** 禁止依赖未授权网络 crate；同层（L2↔L2、L3↔L3、L4↔L4）严禁相互依赖、`rpg-model` 保持零内部依赖（全部由 `crates/rpg-cli/tests/arch_guard.rs` 动态验证）。
- **`unsafe` 边界**：`rpg-io` 声明 `#![deny(unsafe_code)]` 且仅 `crates/rpg-io/src/mmap.rs` 局部审计块放行，其余 **12 个 crate 全部强制 `#![forbid(unsafe_code)]`**。

## 2. 坐标系契约（编译期强类型）

所有跨模块坐标必须使用 `rpg_model::coords` 定义的 Newtype：

| 类型 | 原点与方向 | 单位 | 用途 |
| --- | --- | --- | --- |
| `PdfPoint` / `PdfRect` | 左下角，Y 向上 | PDF User Space (1/72 in) | PDF 内容流、标注 Rect、Links、OCR `3 Tr` 与水印写回 |
| `PagePoint` / `PageRect` | 左上角，Y 向下（已应用 CropBox 与 `/Rotate`） | 显示逻辑点 (pt) | 文本选区、搜索高亮、Diff 词级与热力图框选、视口布局 |
| `PixelPoint` / `PixelRect` | 左上角，Y 向下 | 物理光栅像素 (px) | 分块渲染瓦片、像素级 Diff 热力图、OCR 图像输入与逆映射 |

全部转换统一收口在 `rpg_model::coords::PageTransform`。

## 3. 从需求定位代码

| 需求 / 问题 | 先读哪里 | 职责范围 |
| --- | --- | --- |
| 坐标变换、页码、批注/表单/富文本直编/组织/安全/PDF-A/Diff/批处理纯领域模型与安全预算 | `crates/rpg-model/src/` | 零重依赖领域模型（`coords`, `annot`, `form`, `content_edit`, `rich_text`, `organize`, `text`, `security`, `pdfa`, `diff`, `batch`, `batch_report`, `limits`） |
| 大文件零拷贝打开、纯安全分页读盘、原子写盘、模型/14 角色字体发现与 SC 子面解析 | `crates/rpg-io/src/` | `PdfBacking`、`MappedFile`、`PagedFile`、`atomic_write`、`ResourceLocator`、`fonts`/`font_paths` 共享字体发现 |
| 打开 PDF、元数据、字体/文本状态元提取、大纲、批注、表单与表单设计、两级直编内容流、页面组织与外源页导入、真脱敏、加密/签名 I/O、PDF/A 预检、增量水印 | `crates/rpg-pdf/src/` | `PdfDocument`、`trailer`、`ap_font`/`ap_font_emit`、`font_meta`/`text_meta`、`security_pdf`/`security_crypto`、`sig_io`/`sig_write`/`sig_stamp`、`IncrementalWriter`、`IncrementalBundle`、`content_edit/`（`font_subset`/`orig_font`/`font_embed`/`cmap`/`text_wrap`/`text_layout`/`image_ops`）、`stream_geom`/`stream_ops`/`stream_form`/`stream_fonts`、`form_design`/`form_design_catalog`/`form_parse`/`forms`/`form_ap`、`organize`/`pdf_import`/`merge`、`pdfa_audit`/`pdfa_xmp`/`pdfa_prohibited`、`watermark`、`annot_*`、`redact`、`ocr_layer` |
| 分块光栅化、多级 LOD、字体回退、字节预算 LRU 缓存（按 `doc_id` 隔离）、渲染调度 | `crates/rpg-render/src/` | `fonts`、`TileBitmap`、`TileKey`、`rasterize_tile`/`rasterize_page`、`ByteBudgetCache`、`RenderScheduler` |
| 按页零全量提字（含 0/90/180/270° 旋转）、富文本智能段落聚类（多栏/表格/目录点线/OCR 过滤/软换行重排）、结构化样式/表格线提取、选区、全文搜索 | `crates/rpg-text/src/` | `TextCollectorDevice`、`editable`/`editable_layout`、`structured/`（`mod`/`collector`/`collector_util`/`lines`）、`layout`、`selection`、`search` |
| 离线 PP-OCRv6 引擎池、原图直通/光栅取图、视口优先流式 OCR | `crates/rpg-ocr/src/` | `OcrEngine`、`StreamingOcrScheduler`、`geometry` |
| 编辑事务、撤销重做与 700ms 分类型连续编辑合并、按页索引与洁净页 LRU、组合保存路由 | `crates/rpg-edit/src/` | `DocumentOverlay`、`annot_form_state`、`commit`、`commands`、`content_cmds`、`content_state`、`form_cmds`、`page_cmds`/`page_batch_cmds`、`history`/`UndoStack`、`SaveOutcome` |
| 纯 Rust 双向格式转换与 ISO 19005 PDF/A 归档导出（1b/2b/2u/3b/3u/4/4f） | `crates/rpg-convert/src/` | `DocumentIr`、`pdf_in/`、`writers/`、`readers/`、`pdf_out/`（`krilla 0.8.2` + `krilla-svg` + `pdfa.rs`/`pdfa_doc.rs`） |
| 纯 Rust 离线数字签名、X.509 证书生成、CMS/PKCS#7/PAdES 签章与流式验签 | `crates/rpg-security/src/` | `identity`、`cert_gen`、`trust`、`cms_sign`、`cms_verify`、`byte_range`、`sign_pdf`、`verify_pdf` |
| 纯 Rust 多文档智能对比（LCS 页对齐、Myers 词/CJK Diff、像素热力图、HTML/JSON/MD/PDF 报告） | `crates/rpg-diff/src/` | `myers`、`align`、`text_diff`、`visual_diff`、`meta_diff`、`report`、`report_pdf` |
| 无头 Layer-3 批处理编排引擎（多步骤串联配方、有界并行线程池、权限与路径防穿越、CSV/JSON 报告） | `crates/rpg-batch/src/` | `discover`（防符号链接越界与冲突消歧）、`resources`（共享 `Arc` 资源与配方校验）、`steps`、`runner` |
| 无头命令与合成大 PDF 性能基准 | `crates/rpg-cli/src/` | `info`..`fill-form`、`inspect-blocks`/`edit-content`/`design-form`、`organize`（`--insert-pdf`/`--replace-with-pdf`/`--insert-image`）、`export`、`create`、`pdfa-audit`、`pdfa-export`、`diff`、`batch`、`permissions`..`verify`、`bench` |
| 桌面端窗口与界面（Phase 1.2 极简绯红自绘壳体、Phase 2 核心阅读体验、Phase 3 所见即所得直编、Phase 4.1 批注表单零重影与 Phase 4.2 页面组织及 4 大工作台全量落地，见 [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md) 与 [REFACTOR_PLAN.md](REFACTOR_PLAN.md)） | `crates/rpg-app/src/` | `theme/`（`palette.rs`, `canvas_palette.rs`, `wcag_tests.rs`, `fonts.rs`, `widgets.rs`）、`prefs.rs`、`tab.rs`/`tab_nav.rs`、`commands.rs`、`app/`（`mod.rs`, `frame.rs`, `actions.rs`, `nav_ops.rs`, `studio_actions.rs`, `poll.rs`, `jobs.rs`, `modals.rs`, `confirm_modals.rs`, `properties_modal.rs`, `file_ops.rs`, `save_ops.rs`, `print_watch_ops.rs`, `search_ops.rs`, `workspace.rs`, `annot_ops.rs`, `edit_ops.rs`, `edit_worker.rs`, `org_ops.rs`, `org_batch_ops.rs`, `convert_ops.rs`, `security_ops.rs`, `diff_ops.rs`, `diff_worker.rs`, `batch_ops.rs`）、`canvas/`（`mod.rs`, `input.rs`, `coords.rs`, `layout.rs`, `render.rs`, `render_util.rs`, `scrollbar.rs`, `selection_ops.rs`, `tiles.rs`, `box_handles.rs`, `edit_overlay.rs`, `edit_paint.rs`, `edit_pointer.rs`, `wysiwyg/`（`mod.rs`, `mapped.rs`, `input.rs`, `text_nav.rs`, `floating_bar.rs`, `props_popover.rs`, `backdrop.rs`）, `form_atomic.rs`, `form_design_helpers.rs`, `form_design_ui.rs`, `forms_ui.rs`, `forms_widgets.rs`, `forms_choice.rs`, `annot_bar.rs`, `annot_create.rs`, `annot_interact.rs`, `annot_paint.rs`）、`chrome/`（`shell.rs`, `header.rs`, `header_actions.rs`, `context_bar.rs`, `sidebar/`, `status.rs`, `status_nav.rs`, `menu/`（`mod.rs`, `popup.rs`, `context_menu.rs`）, `welcome.rs`, `find_bar.rs`, `settings.rs`, `palette.rs`/`palette_entries.rs`, `edit_guard.rs`, `form_designer.rs`/`form_designer_fields.rs`, `organizer.rs`/`organizer_bar.rs`/`organizer_insert.rs`/`organizer_modals.rs`/`organizer_thumb.rs`, `studio_ui.rs`, `convert.rs`/`convert_create.rs`/`pdfa.rs`, `diff.rs`/`diff_inspector.rs`/`diff_viewport.rs`, `batch.rs`/`batch_steps.rs`/`batch_step_edit.rs`/`batch_progress.rs`, `security.rs`/`security_perms.rs`/`security_sig.rs`/`security_certs.rs`/`security_state.rs`）、`tests/` |

## 4. 关键数据流

### 4.1 超大 PDF 秒开与分块渲染
1. `rpg-io::PdfBacking::open`：文件 `<= 64 MiB` 读入 `Arc<Vec<u8>>`；`> 64 MiB` 在 64 位系统走审计只读 `mmap`（或显式 `SafePaged` 回退）。
2. `rpg-pdf::PdfDocument::open`：通过 `hayro_syntax::Pdf` 仅解析 Trailer/XRef 与紧凑 `Vec<PageMetrics>`（12 B/页），不解析内容流。
3. `rpg-app` 虚拟画布以前缀和 `O(log N)` 计算可见页集合，按优先级（L0 缩略图 → L1 适屏 → L2 `512×512` 瓦片）向 `RenderScheduler` 提交带 `ViewportGeneration` 的请求。

### 4.2 视口优先流式 OCR 与无损增量保存
1. `rpg-text` 判定当前页无有效原生文字层（或用户显式开启 OCR）。
2. `rpg-ocr::StreamingOcrScheduler` 将当前视口页插队至队头，提取原扫描图或自适应 200–300 DPI 光栅化，调用 `qppocr` 产出逐字四边形与置信度。
3. 识别结果立即写入 `rpg-edit::DocumentOverlay`，统一暴露给 `rpg-text` 的选区、复制与搜索，无需等待整本完成。
4. 用户保存时，`rpg-pdf::OcrLayerBuilder` 生成极简 Type0 `Identity-H` + `/ToUnicode` 字体和 `3 Tr` 不可见文字流，经 `IncrementalWriter` 追加到原文件尾部，原扫描图像逐字节无损。

### 4.3 零透明可检索 PDF/A 归档与多步骤批处理流水线
1. **PDF/A 归档**：`rpg-convert::export_pdf_to_pdfa` 逐页抽取原生/OCR Unicode 文本，通过 `krilla 0.8.2` 子集 TrueType + `/ToUnicode` 按词宽精准水平缩放绘制底层文本，再叠加无 Alpha 通道、`/Interpolate false` 的无损 sRGB 页面栅格与 ICC v4 OutputIntent，零透明度且 100% 文本可检索，写盘后自动经 `rpg-pdf::audit_pdfa` 复检。
2. **批处理编排**：`rpg-batch::run_batch` 预校验配方顺序、预规划防冲突/防越界输出路径并按需单次预加载 `Arc<OcrEngine>` / `Arc<SigningIdentity>` / `Arc<TrustStore>`，在有界工作线程池中串联执行多步骤管道，通过 `BatchEvent` 实时流式推送进度给 CLI 或桌面端 UI。

### 4.4 直接内容编辑、表单设计与跨文档页组织组合提交
1. **按需懒解析**：进入 `编辑` 模式时，单条持久化后台工作线程按可见页调用 `rpg-text::extract_editable_page` 与 `rpg-pdf::list_page_image_placements`（基于 `hayro-syntax` `O(1)` 单页解析），不解析整本内容流。
2. **零重影内容流改写**：`rpg-pdf::content_edit` 复用统一的 `stream_ops`/`stream_fonts` 状态机（解析真实字体 CID/简单字宽与 Form XObject 写时复制递归）剔除被改写/删除的原文字与原图算子，通过 `subsetter` 为中英混排生成无冲突资源键与 ISO §9.6.4 6 字母子集标签的 Type0 `Identity-H` + `/ToUnicode` 字体，按页旋转矩阵写回文本与 RGB/RGBA (`/SMask`) 图像。
3. **表单设计与外源页原子组合提交**：仅增删改表单字段或旋转/裁剪页面时走 `O(1)` 增量尾追加；当同一会话同时包含内容直编、外部 PDF/图片页插入替换、批注与表单设计时，`rpg-edit::DocumentOverlay::commit_save` 在对象重编号前先摘除待删/待改原注释并按不可变 `OrigWidgetKey` 精确映射与重排页码，原子落地单一一致 PDF。
