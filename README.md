# RPG — Rust PDF Glyph

**100% 纯 Rust、零外部运行时依赖、离线优先的企业级 PDF 阅读、编辑、表单、安全签章、格式转换、归档与批处理套件**（对标 Adobe Acrobat，专注超大 PDF 秒开与极速离线 OCR）。

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

## 核心特性（v0.2.0）

- **极简 Acrobat 绯红桌面壳体与左侧文档栏**：全新单平面极简自绘 UI（90% 冷静中性灰 + 10% Acrobat 绯红 `#C6222B` / `#FF7A82`），可折叠左侧栏整合“打开的文档”与“最近文档”，支持亮/暗双模式与 3 套纸张护眼主题（默认/护眼米黄/暗夜反转），全 6 组 `UI × Paper` 组合通过 WCAG 2.1 AA 对比度自动检验。
- **超大 PDF 秒开与恒定低内存**：零拷贝懒加载 `hayro-syntax` + 隔离审计只读 `mmap`（附纯安全分页读盘回退），打开 **2,000 页 / 256.76 MiB** PDF 仅需 **6.5 ms**，峰值内存（`VmHWM`）仅 **26.8 MiB**；多级 LOD `512×512` 瓦片光栅化与字节预算 LRU 缓存；配备浮动滚动条、阅读旋转、双页对开/封面、浏览历史、画布右键菜单与中文模糊命令面板。
- **Acrobat 级所见即所得直接编辑（Direct Content Editing）**：直接在 PDF 页面上原位编辑文本段落，保留原有字体家族（衬线/无衬线/等宽）、行内混排样式（粗体/斜体/下划线/字色/对齐/行距）与自动软换行重排；支持局部背景智能取色遮罩、OS CJK 输入法实时预编辑、防遮挡浮动格式栏，以及优先复用原字体 + 中英混排 Type0 `Identity-H` 字形子集嵌入（零重影落盘）；同步支持图像移动、8 点等比缩放、旋转、替换与插入。
- **零重影批注与可视化 AcroForm 表单设计器**：两层零重影画布渲染、防遮挡批注浮动操作条与 10 类 ISO 32000 批注全 4 旋转角 CJK `/AP /N` 外观流；表单设计器支持 5 类标准字段（文本框、复选框、单选组、下拉框、签名占位符）智能吸附对齐、键盘微调与 `O(1)` 增量保存；不可逆真脱敏永久剥离底层内容流并擦除嵌入式扫描图像像素。
- **虚拟化页面组织器升级**：支持多选块级拖拽重排、边缘自动滚动、批量复制/反选、支持全旋转角坐标映射的可视化边距裁剪模态框、基于当前页面编排计划的安全中文前缀拆分、空白页/图片页/外部 PDF 范围插入与替换。
- **视口优先流式离线 OCR 与 `3 Tr` 可搜索层**：内置纯 Rust `qppocr`（PP-OCRv6），当前视口页优先识别并即刻解锁选字复制/全文搜索；保存时 `O(1)` 增量注入逐字精准 `3 Tr` 隐形搜索层，原扫描图像逐字节无损。
- **4 大工具箱工作台统一升级**：双向格式转换与 ISO 19005 PDF/A（1b/2b/2u/3b/3u/4/4f）预检归档；AES-256 / AES-128 加密、二次密码确认、离线 X.509 证书生成及既有未签署签名域原位签署（PKCS#7 / PAdES-B-B）；多文档智能对比（Smart LCS 页对齐 + Myers 词/CJK Diff + 视觉热力图 + 同步缩放拖拽）；13 步并行批处理工作流（一键模板、行内步骤参数编辑与 CSV/JSON 审计报告）。

## 下载预编译版本（Windows / macOS / Linux）

前往 [GitHub Releases](https://github.com/BangBangLab/RPG/releases) 下载对应平台便携包，解压即可离线运行（校验完整性请对照 `SHA256SUMS.txt`）：

| 平台 | 架构 | 归档文件 | 包含二进制 |
| --- | --- | --- | --- |
| **Windows** | AMD64 (`x86_64`) | `RPG-v0.2.0-windows-amd64.zip` | `rpg.exe`、`rpg-cli.exe` |
| **macOS** | Apple Silicon (`arm64`) | `RPG-v0.2.0-macos-arm64.tar.gz` | `rpg`、`rpg-cli` |
| **macOS** | Intel (`x86_64`) | `RPG-v0.2.0-macos-amd64.tar.gz` | `rpg`、`rpg-cli` |
| **Linux** | AMD64 (`x86_64`) | `RPG-v0.2.0-linux-amd64.tar.gz` | `rpg`、`rpg-cli` |

> - 离线 OCR 说明：如需启用本地 PP-OCRv6 识别，将离线模型权重置于 `rpg` / `rpg.exe` 同级目录 `models/small/` 下，或设置环境变量 `RPG_MODEL_DIR`。
> - macOS 首次运行提示：未签名便携二进制若触发 Gatekeeper 拦截，可在解压目录执行 `xattr -dr com.apple.quarantine ./rpg ./rpg-cli`。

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
- [极简设计系统与人机交互（HCI）规范](docs/DESIGN_SYSTEM.md)
- [全面重构实施方案与阶段路线图](docs/REFACTOR_PLAN.md)
- [代码健康与长期维护宪法](docs/CODE_HEALTH.md)
- [多路 Subagent 多视角代码审查规程](docs/REVIEW_PROTOCOL.md)
- [ADR 0001：混合 IO 与 unsafe 隔离边界](docs/adr/0001-hybrid-io-and-unsafe-boundary.md)
- [ADR 0002：双 PDF 引擎与 O(1) 增量更新](docs/adr/0002-dual-pdf-engine-and-incremental-save.md)
- [ADR 0003：极简 Acrobat 绯红 UI 架构、真所见即所得编辑与 GUI 技术栈选型](docs/adr/0003-minimalist-ui-wysiwyg-and-gui-stack.md)
