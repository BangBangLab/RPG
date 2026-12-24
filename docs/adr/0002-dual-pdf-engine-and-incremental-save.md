# ADR 0002：双通道 PDF 引擎与 ISO 32000 O(1) 增量更新

- **状态**：已采纳（2026-12-23）

## 背景
传统 Rust PDF 工具常依赖 `lopdf::Document::load` 打开文档，但 `lopdf` 会在加载时将 PDF 全部对象（含全部页面流与图像流）解析进内存 `BTreeMap`，面对几百 MiB / 万页 PDF 时延迟与内存消耗完全不可接受。

## 决策
1. **读与渲染通道（懒加载零拷贝）**：
   - 文档打开、元数据/大纲/链接读取、分块光栅化（`hayro::render_into`）以及按页提字（`hayro-interpret::Device`）全部基于 `hayro-syntax::Pdf`，永不在打开或阅读路径调用 `lopdf::Document::load`。
2. **写与落盘通道（O(1) 增量更新优先）**：
   - 在 `rpg-pdf` 中实现纯安全 ISO 32000-1 §7.5.6 `IncrementalWriter`：修改页属性、追加批注、填写表单或注入 OCR `3 Tr` 隐形文字层时，仅序列化新增与受影响的对象、追加增量 XRef 与带 `/Prev` 指针的新 Trailer。
   - 仅当用户显式要求"另存优化 / 压缩重编码 / 彻底脱敏（Redaction）/ 跨文件合并拆分重组"时，才触发完整重写与对象垃圾回收。
3. **跨引擎交叉测试（Oracle）**：
   - 凡由 `IncrementalWriter` 或 `OcrLayerBuilder` 写出的 PDF，自动化测试均同时使用 `hayro` 与 `lopdf` 两套独立解析器回读校验，确保与 Adobe Acrobat、Chrome PDFium 和 macOS Preview 的广泛兼容性。

## 后果
- 正面：向 2 GiB 扫描 PDF 注入 OCR 文字层或添加批注的保存时间从数十秒降至毫秒级，扫描图像零重编码损失，且天然保留既有数字签名区间。
- 权衡：`IncrementalWriter` 需严谨处理传统 XRef 表与 PDF 1.5+ XRef Stream（含对象流 `/ObjStm`）两种原文件形态的衔接，由专门的合成语料集成测试覆盖。
