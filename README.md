# RPG — Rust PDF Glyph

**100% 纯 Rust、零外部运行时依赖、离线优先的企业级 PDF 阅读、编辑、表单、安全签章、格式转换、归档与批处理套件**（对标 Adobe Acrobat，专注超大 PDF 秒开与极速离线 OCR）。

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

## 核心特性（v0.1.0）

- **超大 PDF 秒开与恒定低内存**：零拷贝懒加载 `hayro-syntax` + 隔离审计只读 `mmap`（附纯安全分页读盘回退），打开 **2,000 页 / 256.76 MiB** PDF 仅需 **6.5 ms**，峰值内存（`VmHWM`）仅 **26.8 MiB**；多级 LOD `512×512` 瓦片光栅化与字节预算 LRU 缓存。
- **原生 PDF 内容直编（Direct Content Editing）**：独立顶栏 `编辑` 模式，支持原位改写/新增中英文段落（`subsetter` 字形子集化 Type0 `Identity-H` + `/ToUnicode` 嵌入，剔除原文本算子实现零重影），以及移动、8 点缩放、旋转、透明度调整、替换、删除与插入 RGB/RGBA（`/SMask`）图像。
- **可视化 AcroForm 表单设计器与交互填写**：支持在任意普通 PDF 上以 `O(1)` 增量更新创建、拖拽定位、缩放、配置属性与删除 5 类标准表单字段（文本框、复选框、单选组、下拉框、签名占位符），并在填写模式直接交互填报。
- **虚拟化页面组织器与外源页插入/替换**：支持拖拽排序、Shift 范围多选、旋转、裁剪、空白页/图片页插入、按页码范围（如 `1,3-5`）精确插入或替换外部 PDF 页面（实时渲染真实缩略图）、合并与拆分。
- **完整批注与不可逆真脱敏**：10 类 ISO 32000 批注（高亮、下划线、删除线、便签、自由文本、手绘墨迹、矩形、椭圆、箭头、印章）增量保存；真脱敏永久剥离底层内容流文本算子并擦除嵌入式扫描图像像素。
- **视口优先流式离线 OCR 与 `3 Tr` 可搜索层**：内置纯 Rust `qppocr`（PP-OCRv6），当前视口页优先识别并即刻解锁选字复制/全文搜索；保存时 `O(1)` 增量注入逐字精准 `3 Tr` 隐形搜索层，原扫描图像逐字节无损。
- **双向格式转换与 ISO 19005 PDF/A 归档**：支持 PDF 导出为 Markdown / HTML5 / DOCX / XLSX / CSV / TXT / PNG / JPEG / WebP / 多页 TIFF；支持从 MD / DOCX / HTML / XLSX / CSV / 图片 / SVG 创建 PDF；内置 PDF/A-1b/2b/2u/3b/3u/4/4f 预检审计与零透明可检索归档转换。
- **加密权限与纯 Rust 离线数字签名**：AES-256 / AES-128 加密与 `/P` 细粒度权限控制；离线 X.509 证书/CA 生成、PKCS#7 & PAdES-B-B 可视印章签署与流式验签。
- **多文档智能对比与并行批处理流水线**：Smart LCS 页对齐 + Myers 词/CJK Diff + 像素差异热力图（导出 HTML5/JSON/MD/PDF 报告）；13 种可编排批处理步骤支持有界并发、断电容错与防公式注入 CSV/JSON 报告。

## 下载预编译版本（Windows AMD64）

前往 [GitHub Releases](https://github.com/BangBangLab/RPG/releases) 下载 `RPG-v0.1.0-windows-amd64.zip`，解压后即可离线运行：

- `rpg.exe`：原生 Windows 桌面端（无命令行黑框，支持拖拽打开 PDF）
- `rpg-cli.exe`：无头命令行与大文件性能基准工具

> 离线 OCR 说明：如需启用本地 PP-OCRv6 识别，将离线模型权重置于 `rpg.exe` 同级目录 `models/small/` 下，或设置环境变量 `RPG_MODEL_DIR`。

## 从源码构建与运行

环境要求：Rust `1.100+`（Edition 2024），无任何 C/C++ 或外部运行时依赖。

```bash
# 运行桌面端工作台
cargo run --release -p rpg-app -- path/to/document.pdf

# 常用无头 CLI 示例
cargo run --release -p rpg-cli -- info doc.pdf
cargo run --release -p rpg-cli -- inspect-blocks doc.pdf --page 1 --json
cargo run --release -p rpg-cli -- edit-content doc.pdf --replace-text "1:48,100,520,130=修订标题" --out edited.pdf
cargo run --release -p rpg-cli -- design-form doc.pdf --add "text:applicant@1:72,420,260,448" --out form.pdf
cargo run --release -p rpg-cli -- organize main.pdf --insert-pdf "appendix.pdf:1-2@2" --out merged.pdf
cargo run --release -p rpg-cli -- export doc.pdf --to docx --out doc.docx
cargo run --release -p rpg-cli -- create report.md --pdfa 2u --out archive.pdf
cargo run --release -p rpg-cli -- diff v1.pdf v2.pdf --html diff.html
cargo run --release -p rpg-cli -- bench --pages 2000 --target-mib 256
```

## 架构与工程文档

- [宏观架构与 5 层无环模块地图](docs/ARCHITECTURE.md)
- [代码健康与长期维护宪法](docs/CODE_HEALTH.md)
- [ADR 0001：混合 IO 与 unsafe 隔离边界](docs/adr/0001-hybrid-io-and-unsafe-boundary.md)
- [ADR 0002：双 PDF 引擎与 O(1) 增量更新](docs/adr/0002-dual-pdf-engine-and-incremental-save.md)
