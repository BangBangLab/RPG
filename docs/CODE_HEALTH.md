# RPG 代码健康与长期维护宪法

本文件规定 RPG 项目必须严格遵守的工程质量红线。所有原则尽可能通过编译器、Clippy、自动化架构守卫测试与 CI 机械化执行。

## 1. 严格分层与依赖洁癖
- 所有第三方依赖版本在根 `Cargo.toml` 的 `[workspace.dependencies]` 统一管理（Phase 1 纳入 `arch_guard` 机械化检查）。
- **无头零 GUI 红线**：Layer 0–3（11 个核心 crate）与 Layer 4 `rpg-cli` 共 **12 个无头 crate** 严禁引入任何 GUI 依赖（`eframe`、`egui`、`egui-phosphor`、`rfd`、`arboard`）。
- **全仓离线零网络红线**：**全部 13 个 workspace crate（含 `rpg-app`）** 严禁引入未授权网络 crate（`reqwest`、`ureq`、`hyper`、`surf`、`curl`）。
- **严格有向无环分层**：仅允许低层向高层单向依赖（L0 → L1 → L2 → L3 → L4），`rpg-model` 保持零内部 workspace 依赖，严禁 L2↔L2、L3↔L3、L4↔L4 同层耦合；全部由 `crates/rpg-cli/tests/arch_guard.rs` 动态校验。
- 禁止无故引入重量级重复依赖或平台绑定 C/C++ 原生库。

## 2. 内存安全与 Panic 防火墙
- `rpg-io` 声明 `#![deny(unsafe_code)]`，且仅 `crates/rpg-io/src/mmap.rs` 允许经审计的局部 `#[allow(unsafe_code)]`；其余 **12 个 workspace crate 全部强制 `#![forbid(unsafe_code)]`**（由 `arch_guard.rs` 校验）。
- `rpg-io` 内部 `unsafe` 必须标注完整 `// SAFETY:` 不变量证明，`clippy::undocumented_unsafe_blocks = "deny"`。
- 生产代码严禁 `.unwrap()` / `.expect()` / `dbg!()`（`clippy::unwrap_used = "deny"`, `clippy::expect_used = "deny"`，仅测试放行）。
- 外部 PDF 解析、光栅化与 OCR 推理在任务边界统一通过 `std::panic::catch_unwind` 隔离，单页损坏绝不导致主进程崩溃。

## 3. 强类型坐标系与显式错误
- 跨模块严禁传递裸 `(f32, f32)` 坐标或裸 `usize` 页码，必须使用 `rpg-model` 的 Newtype（`PageIndex`、`PageNumber`、`PdfPoint`、`PagePoint`、`PixelPoint` 等）。
- 库 crate 使用 `thiserror` 导出结构化错误类型；仅二进制入口（`rpg-cli`、`rpg-app`）使用 `anyhow`。

## 4. 模块粒度与复杂度预算
- **生产源文件（`crates/*/src/**/*.rs`，不含 `src/tests/`）**：
  - 理想目标 `< 350` 行（超出为 Review `P2` 拆分建议）；
  - **新增或本次修改的文件硬上限 `<= 500` 行**（超出为 Review `P1` 阻断）；
  - 全仓绝对红线 `<= 800` 行；对极少数存量 `501–620` 行旧文件实施**只降不升棘轮**（由 `arch_guard` 校验，每次触及时须拆至 `<= 500` 行）。
- **集成/单元测试文件（`tests/` 与 `src/tests/`）**：理想 `< 500` 行，硬上限 `<= 1000` 行（按场景分文件维护）。
- **函数与复杂度**：单函数理想 `< 60` 行（`P2`），硬上限 `<= 90` 行（`P1`），控制嵌套深度 `<= 4`，优先早返回；Phase 1 在 `[workspace.lints.clippy]` 与 `crates/rpg-io/Cargo.toml` 正式启用 `too_many_lines = "warn"` 与 `cognitive_complexity = "warn"`，使 `clippy.toml` 的 `90` / `28` 阈值由 CI 机械化执行。
- `lib.rs` / `mod.rs` 保持为薄门面与契约导出层。

## 5. 性能与内存硬预算
- 所有缓存（瓦片、文本页、纹理、磁盘块）必须按字节或严格定界配额实施 LRU 淘汰。
- UI 线程 `frame()` 严禁同步磁盘 I/O、整页渲染、文本全量索引或 OCR 推理；CPU 帧目标 `< 4 ms`。
- 后台异步任务必须携带代数标记（`Generation`/`Revision`）与 `JobToken` 取消句柄；关闭标签页后通过 `Weak` 自动回收。
- 每次核心路径改动需使用 `rpg-cli bench` 验证大 PDF 打开耗时、瓦片延迟与 RSS 无明显退化。

## 6. 不可信输入安全与隐私边界
- 所有输入 PDF 视为不可信恶意数据，强制执行 `ResourceLimits`（解压大小、对象嵌套深度 `<= 64`、图像像素与路径数上限）。
- 绝不执行 PDF JavaScript、`/Launch` 外部程序或自动请求外部网络资源。
- 绝不从待打开文档所在目录或当前工作目录隐式加载模型、字体或配置。
- 所有写盘操作使用同目录临时文件 + `sync_all` + `FileStamp` 冲突检查 + 原子替换。

## 7. UI、设计系统与人机交互（HCI）维护红线
- 桌面端（`crates/rpg-app`）所有视觉、布局、焦点、快捷键与原位编辑改动必须严格遵守 [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md)。
- **禁止硬编码配色与裸原型样式**：所有颜色统一取自语义 `Palette` 与纸张自适应 Token（`crates/rpg-app/src/theme/` 之外严禁硬编码 `Color32::from_rgb`/`from_rgba*`，Phase 1 纳入 `arch_guard` 校验）；浅/深 Chrome 文本对与 `Normal`/`Sepia`/`DarkInvert` `SrcOver` 组合必须通过单元测试校验 WCAG 2.1 `>= 4.5:1`（非文本聚焦描边 `>= 3.0:1`）；禁止在业务视图中堆砌 `spacing_mut()` 临时补丁或 `2px` 叠加面板双边框。
- **单向命令与单一焦点路由**：Chrome 组件仅返回 `Option<Cmd>`（多动作复合组件可返回 `Vec<Cmd>`）、画布仅发射 `Cmd`/`Signal`，不在绘制函数中偷偷修改跨模块全局状态；弹窗、菜单、查找栏、内联编辑器与画布必须遵守单一焦点路由 `InputTarget`，严格保护中文 IME 组合输入不被快捷键截断。
- **零缓存抖动与零术语泄漏**：瓦片 `TileKey` 严禁绑定高频覆盖层修订号；禁止在界面暴露底层 PDF 字典键、Rust 调试枚举或开发监控指标（如 `Cache | GPU`、`MemoryMapped`、`(/T)`、`DocMDP`）；全界面严格中英双语一致。
- **数据安全优先**：所有影响已打开/已修改文档的操作（关闭标签、退出窗口、保存/另存与重载竞态、脱敏、后台任务）必须保证未保存提醒、原文件原子写盘保护、跨标签 `doc_id`/`Weak` 隔离与合理撤销合并粒度（同类 700ms 合并、跨类不混并、内联编辑与画布统一撤销栈）。

## 8. 五层测试金字塔与 CI 门禁
1. **单元测试**：坐标系矩阵、增量写回字节结构、缓存淘汰、选区与搜索边界、4 类 WCAG 对比度门禁、撤销合并与软换行重排。
2. **动态合成 PDF 集成测试**：覆盖旋转页、非零 CropBox、加密口令、扫描纯图页、多栏、中英混排粗斜体/衬线体、表格、Named Destinations 与 2,000 页压力文件、截断损坏文件（仓库不提交版权 PDF；本地真实 PDF 仅作可选 `RPG_SAMPLE_PDF` 抽检）。
3. **跨引擎交叉验证（Oracle）**：写出的内容编辑、批注/表单、增量/OCR PDF 同时经 `hayro` 与 `lopdf` 两套独立解析器回读校验。
4. **离屏 GUI Harness 与真机视觉回归**：无显示服务器下注入真实 `egui` 输入验证翻页、缩放、查找、选区、焦点隔离与 IME 行为，并对亮/暗色与编辑前后生成确定性 PNG 截图核查（`cargo test -p rpg-app -- visual` 与 Xvfb 实拍）。
5. **CI 与本地门禁**（对齐 `.github/workflows/ci.yml`）：`cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings` + `cargo test -p rpg-cli --test arch_guard` + `cargo test --release --workspace --all-targets`。

## 9. 强制多路 Subagent 多视角审查制度（不可绕过）
- **每一个逻辑子里程碑或实质代码改动完成后**（交付前或进入下一子阶段前），在通过本地 `fmt` / `clippy` / `arch_guard` / `test --release` / 最新截图自测后，**必须严格按 [REVIEW_PROTOCOL.md](REVIEW_PROTOCOL.md) 路径路由并集规则，并行拉起多路独立只读 Subagent（1 视角 = 1 独立 Subagent）交叉 Review**：
  - 视角 1：架构、模块化与代码健康；
  - 视角 2：极简视觉、Acrobat 绯红设计系统与最新截图验收；
  - 视角 3：人机交互（HCI）、焦点、IME、快捷键与防错体验；
  - 视角 4：PDF 引擎正确性、排版保真与数据安全；
  - 视角 5：性能、内存/缓存预算与回归测试覆盖。
- 任一视角报出的 **`P0（阻断）` 或 `P1（必改）` 问题严禁单方口头豁免**，必须全部修复并完成复审（若争议则发回审稿 Subagent 核实或升级用户裁决），直至所有必选视角 `APPROVE` 方可结束本轮改动。

## 10. 活文档与 ADR
- 重大架构决策写入 `docs/adr/NNNN-*.md`（如 [ADR 0003](adr/0003-minimalist-ui-wysiwyg-and-gui-stack.md)）。
- 核心库公开项开启 `missing_docs = "warn"`；新增模块须同步更新 `docs/ARCHITECTURE.md` 索引表。
