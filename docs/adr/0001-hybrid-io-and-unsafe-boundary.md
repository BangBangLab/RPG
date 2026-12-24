# ADR 0001：超大 PDF 的混合存储后端与 `unsafe` 隔离边界

- **状态**：已采纳（2026-12-23）

## 背景
RPG 的核心目标之一是在数十毫秒内打开数 GiB、数千页的 PDF，同时将进程常驻内存（RSS）控制在极低水平。另一方面，我们希望核心业务代码保持与 Rabbit-Markdown 同级别的 `#![forbid(unsafe_code)]` 内存安全保证。

主力零拷贝渲染语法库 `hayro-syntax` 要求底层数据源 `PdfData` 暴露连续的 `&[u8]` 切片（`Arc<dyn AsRef<[u8]> + Send + Sync>`）。对于 2 GiB PDF，若直接 `std::fs::read` 会瞬间占用 2 GiB 堆内存并阻塞数秒；而使用操作系统只读内存映射（`memmap2`）能以零拷贝、按需缺页换入的方式在数毫秒内完成打开，但 `Mmap::map` 在 Rust 中因"外部进程截断文件可能触发 SIGBUS"而属于 `unsafe`。

## 决策
采用 **混合存储后端 + 最小 `unsafe` 隔离区**：
1. 独立建立极小 crate `crates/rpg-io`（`#![deny(unsafe_code)]`），仅在 `mmap.rs` 的单个只读映射构造点使用局部 `#[allow(unsafe_code)]` 并附带完整 `// SAFETY:` 证明。
2. 默认策略 `OpenPolicy::Auto`：
   - 文件 `<= 64 MiB`：直接读入 `Arc<Vec<u8>>`（100% 安全且与磁盘外部修改完全隔离）。
   - 文件 `> 64 MiB`（64 位平台）：先校验为普通非空文件并记录 `FileStamp`，以只读模式 `Mmap` 映射。
3. 提供纯安全回退策略 `OpenPolicy::SafePaged`（以及 32 位平台自动回退）：通过 64 KiB LRU 磁盘分页读取器（`PagedFile`）按需读取。
4. Workspace 内除 `rpg-io` 之外的**全部 crate** 在首行强制 `#![forbid(unsafe_code)]`，并由 `arch_guard` 集成测试机械检查。

## 后果
- 正面：64 位桌面端秒开数 GiB PDF、RSS 仅覆盖实际访问页面；核心渲染/文本/OCR/编辑/GUI 代码 100% 免疫手动 `unsafe` 风险。
- 权衡：大文件只读映射期间若外部程序强行截断原文件仍存在 OS 级风险；我们通过小文件默认快照读入、原子写盘替换（不原地截断）、`FileStamp` 检测以及 `--safe-io` 回退开关将风险降至最低。
