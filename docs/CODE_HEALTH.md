# RPG 代码健康与长期维护宪法

本文件规定 RPG 项目必须严格遵守的工程质量红线。所有原则尽可能通过编译器、Clippy、自动化架构守卫测试与 CI 机械化执行。

## 1. 严格分层与依赖洁癖
- 所有第三方依赖版本在根 `Cargo.toml` 的 `[workspace.dependencies]` 统一管理。
- Layer 0/1/2 crate 严禁引入 GUI（`egui`/`eframe`/`rfd`）或未授权网络依赖；由 `arch_guard` 集成测试自动校验。
- 禁止无故引入重量级重复依赖或平台绑定 C/C++ 原生库。

## 2. 内存安全与 Panic 防火墙
- 除 `crates/rpg-io/src/mmap.rs` 外，全仓强制 `#![forbid(unsafe_code)]`。
- `rpg-io` 内部 `unsafe` 必须标注完整 `// SAFETY:` 不变量证明，`clippy::undocumented_unsafe_blocks = "deny"`。
- 生产代码严禁 `.unwrap()` / `.expect()` / `dbg!()`（`clippy::unwrap_used = "deny"`, `clippy::expect_used = "deny"`，仅测试放行）。
- 外部 PDF 解析、光栅化与 OCR 推理在任务边界统一通过 `std::panic::catch_unwind` 隔离，单页损坏绝不导致主进程崩溃。

## 3. 强类型坐标系与显式错误
- 跨模块严禁传递裸 `(f32, f32)` 坐标或裸 `usize` 页码，必须使用 `rpg-model` 的 Newtype（`PageIndex`、`PageNumber`、`PdfPoint`、`PagePoint`、`PixelPoint` 等）。
- 库 crate 使用 `thiserror` 导出结构化错误类型；仅二进制入口（`rpg-cli`、`rpg-app`）使用 `anyhow`。

## 4. 模块粒度与复杂度预算
- 单源文件理想 `< 350` 行，超过 `500` 行需评估拆分，严禁出现 `> 800` 行上帝文件。
- 单函数理想 `< 60` 行（Clippy 阈值 90 行警告），控制嵌套深度 `<= 4`，优先早返回。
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

## 7. 五层测试金字塔与 CI 门禁
1. **单元测试**：坐标系矩阵、增量写回字节结构、缓存淘汰、选区与搜索边界。
2. **动态合成 PDF 集成测试**：覆盖旋转页、非零 CropBox、加密口令、扫描纯图页、多栏与 2,000 页压力文件、截断损坏文件（仓库不提交版权 PDF）。
3. **跨引擎交叉验证（Oracle）**：写出的增量/OCR PDF 同时经 `hayro` 与 `lopdf` 两套独立解析器回读校验。
4. **离屏 GUI Harness 测试**：无显示服务器下注入真实 `egui` 输入验证翻页、缩放、搜索、选区与焦点隔离。
5. **CI 门禁**：`cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings` + 无桌面核心/CLI 测试 + 全仓测试。

## 8. 活文档与 ADR
- 重大架构决策写入 `docs/adr/NNNN-*.md`。
- 核心库公开项开启 `missing_docs = "warn"`；新增模块须同步更新 `docs/ARCHITECTURE.md` 索引表。
