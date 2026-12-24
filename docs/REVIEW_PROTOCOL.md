# 多路 Subagent 多视角代码审查规程（Mandatory Review Protocol）

本文档定义 RPG 项目在**每一次实质代码改动之后**必须执行的**多路独立 Subagent 交叉审查制度**。本规程为 [CODE_HEALTH.md](CODE_HEALTH.md) 的强制执行细则，禁止跳过或走过场。

---

## 1. 触发时机（Mandatory Trigger）

凡满足以下任一条件，在向用户交付结果、提交 Commit 或进入下一子里程碑之前，**必须**执行多路 Subagent 并行 Review：
1. 完成一个逻辑子里程碑（如 Phase 1.1、Phase 1.2）或一个独立功能模块/PR 的编码（**严禁**将数千行整 Phase 改动攒到最后才补审）；
2. 修改了任何涉及 UI 布局/自绘控件/主题、画布交互/快捷键/IME、PDF 解析/渲染/内容流编辑、持久化/保存/撤销、并发后台任务或工程配置/护栏的代码；
3. 修复了 P0/P1 级缺陷或重构了跨 crate 接口。

> 仅纯文档错别字或单行注释微调可简化为 1 路核查；治理/设计规范文档大改与纯构建/护栏/CI 配置改动需至少 2 路正交审稿；其余所有业务代码改动必须按 §2.1 路径路由表并集规则启动至少 **3 路** 独立 Subagent，涉及 UI + 编辑/引擎的大改必须启动全部 **5 路**。

---

## 2. 五路正交审查视角（Review Matrix）

每次审查必须**并行启动**独立的只读审查 Subagent（**严禁将多个视角合并塞给同一个 Subagent**，必须 1 个激活视角 = 1 个独立只读 Subagent，杜绝单一视角盲区与作者思维惯性）：

| 审查角色 | 核心审查维度 | 重点必查清单 |
|---|---|---|
| **视角 1：架构与代码健康审稿人**<br>`Architecture & Code Health Reviewer` | 分层、模块化、简洁度、可维护性 | 1. Layer 0–4 无环分层、12 个无头 crate 零 GUI 依赖与全仓 13 crate 零网络依赖；<br>2. `rpg-io` 仅 `mmap.rs` 放行 `unsafe`，其余 12 crate `#![forbid(unsafe_code)]`；零 `.unwrap()`/`.expect()`/`dbg!()`；<br>3. 行数与复杂度分级红线（与 [CODE_HEALTH.md](CODE_HEALTH.md) §4 对齐）：生产 `src/` 理想 `< 350`（`P2`）、新增/修改文件硬上限 `<= 500`（`P1`）、存量历史文件只降不升（`P1`）；单函数理想 `< 60`（`P2`）、硬上限 `<= 90`（`P1`）、嵌套 `<= 4`；<br>4. 是否存在复制粘贴重复代码、死代码、旧 UI 残留未退役、过度抽象或状态所有权混乱；<br>5. 强类型坐标 Newtype、`[workspace.dependencies]` 集中管理与文档索引同步。 |
| **视角 2：极简视觉与设计系统审稿人**<br>`Visual & Design System Reviewer` | 极简美学、Acrobat 绯红规范、截图验收 | 1. 是否严格遵循 [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md) 配色 Token（`theme/` 外零硬编码 `Color32::from_rgb`）；<br>2. Chrome 56 对 + 主按钮 + `Normal`/`Sepia`/`DarkInvert` 纸张自适应 `SrcOver` 对比度 `>= 4.5:1`（描边 `>= 3.0:1`）；<br>3. 结合**最新修后亮/暗色 + 交互实机/离屏 PNG 截图**逐项核查：有无裸默认 egui 灰按钮、2px 双边框、错位/遮挡/溢出截断、品牌红滥用（**凡激活视角 2 却未提供最新截图，自动判 `P1` `REQUEST_CHANGES`**）；<br>4. 零引擎术语泄漏、零营销宣传文案、中英双语 100% 一致、无错别字。 |
| **视角 3：人机交互（HCI）与边缘体验审稿人**<br>`HCI & Ergonomics Reviewer` | 肌肉记忆、焦点、IME、防错、可恢复性 | 1. 对应交互面是否已配备右键菜单、正确光标反馈与悬停提示；<br>2. 面板开关/缩放/切模式/旋转视图是否会导致视口跳页、坐标偏移或光标漂移；<br>3. 单一焦点路由、`Esc` 逐层回退、`Ctrl+F` 键盘流与**中文 IME 组合输入**（含 `DeleteSurrounding` 与失焦安全中断）是否完全安全；<br>4. 关标签/关窗口是否有未保存保护、禁用按钮是否有原因提示、撤销粒度是否与 `tab.history` 统一且合理合并、异步任务是否可真取消且不吞 Toast。 |
| **视角 4：引擎正确性、数据安全与 PDF 规范审稿人**<br>`Correctness & PDF Spec Reviewer` | 排版保真、内容流、数据安全、边界输入 | 1. 编辑段落是否真正保留原字体/粗斜体/衬线/颜色/行距/对齐/混合 Run 与软换行重排；Tier 1 复用准入是否安全；<br>2. 旋转页（0/90/180/270°）、非零 CropBox、加密/只读/签名守卫、Form XObject、中文 `/AP` 外观流是否正确；<br>3. 保存原子性、`FileStamp`、异步重载竞态（`overlay.revision() == saved_rev`）、Windows `mmap` 安全写盘、脱敏组合提交、跨标签隔离（`doc_id`/`Weak`）是否有竞态或数据丢失；<br>4. 不可信/畸形 PDF 预算与 `catch_unwind` 防火墙是否完整。 |
| **视角 5：性能、内存与测试覆盖审稿人**<br>`Performance & Verification Reviewer` | 帧耗时、内存预算、缓存效率、回归防线 | 1. UI `frame()` 路径是否零同步磁盘 I/O、零全量解析、零每帧深拷贝（如大纲树）；<br>2. `TileKey`（仅绑定 `doc_revision`）、纹理池、字形度量与布局缓存是否按需失效（禁止每键刷爆缓存或无限重试死循环）；<br>3. 显存/内存 LRU 淘汰是否严谨（无随机驱逐或泄漏）；<br>4. 单元测试、Oracle 交叉验证（`hayro`+`lopdf`）、离屏 GUI 测试与实机截图是否覆盖本次全部高风险路径，并核验本地 `fmt`/`clippy`/`arch_guard`/`cargo test --release` 真实输出。 |

### 2.1 路径路由表与并集规则（Union Rule）

多文件混合改动时，**必须对所有改动文件路径命中规则取并集**（例如同时改了 `rpg-app/src/canvas/**` 与 `rpg-pdf/src/**` → 必选全部 5 路）：

| 变更路径模式 / 改动范围 | 必选审查视角 |
|---|---|
| `crates/rpg-app/src/theme/**`、`chrome/**`、`i18n.rs`、`prefs.rs` | 视角 1 + 视角 2（**强制附最新亮/暗色+交互截图**）+ 视角 3（至少 3 路） |
| `crates/rpg-app/src/canvas/**`、`tab.rs`、`commands.rs`、`app/**`（阅读/导航/搜索/选区/保存） | 视角 1 + 视角 2（涉及画布/控件视觉变更时强制附截图）+ 视角 3 + 视角 4 + 视角 5（4–5 路） |
| WYSIWYG 编辑 / `canvas/wysiwyg/**` / `rpg-pdf/src/content_edit/**` / `stream_*` / `annot_ap*` / `form_ap*` | **全部 5 路**（视角 1 + 2 [强制附编辑前后/重载截图] + 3 + 4 + 5） |
| 仅无头引擎（Layer 0–3 `crates/rpg-{model,io,pdf,render,text,ocr,edit,convert,security,diff,batch}/src/**` 或 `rpg-cli/src/**`） | 视角 1 + 视角 4 + 视角 5（3 路） |
| 构建/护栏/CI 配置（`Cargo.toml`、`clippy.toml`、`.github/workflows/**`、`crates/rpg-cli/tests/arch_guard.rs`、测试夹具） | 视角 1 + 视角 5（至少 2 路；若随功能改动则与上表取并集） |
| 设计/治理规范文档大改（`docs/*.md`、`docs/adr/*.md`） | 至少 2 路正交文档审稿（技术/设计规范一致性 + 治理/护栏无漏洞） |

---

## 3. 审查输入与输出契约

### 3.1 提交给每路 Subagent 的上下文与独立核验要求
主 Agent 发起 Review 时，必须向每路 Subagent 明确提供：
1. 本次改动的目标摘要与受影响的精确文件列表（及 `git diff` 范围）；
2. 对应的设计约束文档路径（[DESIGN_SYSTEM.md](DESIGN_SYSTEM.md)、[CODE_HEALTH.md](CODE_HEALTH.md)）；
3. 凡激活视角 2，提供**本次最新修后**的亮/暗色及交互前后 PNG 截图路径；
4. 凡激活视角 5，提供本地门禁命令（`cargo fmt`、`cargo clippy`、`arch_guard`、`cargo test --release`）的真实完整输出；
5. 明确要求：**审稿 Subagent 必须直接读取变更源码与 `git diff` 独立核验（严禁仅凭作者摘要放行），以挑刺、找真实隐患为己任，拒绝泛泛夸奖，每条意见必须附精确 `file:line` 与具体后果/修复建议**。

### 3.2 每路 Subagent 的标准输出格式
每路审查结果必须以结构化结论收尾：
- **结论判定**：`APPROVE`（无 P0/P1） 或 `REQUEST_CHANGES`（存在任一 P0/P1）；
- **分级问题清单**：
  - `P0（阻断）`：崩溃、数据丢失、死循环、严重排版破坏、安全/权限绕过、核心交互彻底不可用；
  - `P1（必改）`：违反设计系统/HCI 强制约束、对比度不达标、明显视觉缺陷、激活视角 2 未附最新截图、边界 Bug、性能明显退化、测试缺口、生产 `src/` 新增/修改超 500 行或历史文件净增或单函数超 90 行；
  - `P2（建议）`：非阻断性的微调（如生产文件 350–500 行、函数 60–90 行的进一步整洁建议或后续优化）。

---

## 4. 阻断门禁与闭环流程（Blocking Gate）

```text
完成子里程碑编码与本地门禁 (fmt / clippy / arch_guard / test --release / 最新截图)
        │
        ▼
按路径路由表并集，并行拉起 N 路独立只读 Subagents 交叉审查
        │
        ▼
汇总全部 P0 / P1 / P2 意见 ──► 存在任一 P0 或 P1？
        │                            │
       否 (全部 APPROVE)            是 (REQUEST_CHANGES)
        │                            │
        ▼                            ▼
记录审查结论，允许进入下一阶段/交付   一次性修复全部 P0 & P1 问题
                                     │
                                     ▼
                            重跑 fmt/clippy/arch_guard/test 与最新截图
                                     │
                                     ▼
                            复审：所有 REQUEST_CHANGES 视角
                              ∪ 修复代码实质触及的其他视角
                            （直至全部必选视角 APPROVE；
                              若连续 2 轮复审仍未收敛则升级交由用户裁决）
```

### 硬性纪律
- **MUST NOT（禁止单方豁免）**：严禁主 Agent 自行“口头忽略”或单方面写反驳就放行某路 Subagent 提出的 `P0`/`P1`。若认为某条为误报，**必须**将源码证据发回给该审稿 Subagent 核实，并获得该 Subagent 明确撤回或降级为 `P2`/`APPROVE`；若 1 轮核实后双方仍存在分歧，**必须升级汇报用户裁决**，绝不允许自审自批。
- **MUST（防修复引入回归）**：修复 P0/P1 后的复审必须覆盖所有曾判 `REQUEST_CHANGES` 的视角，**以及**任何因本次修复而被实质修改了所属代码面的视角（例如正确性修复改动了布局或突破了 500 行上限，必须同步复审视觉/架构视角）。
- **MUST**：在每阶段交付给用户的汇报中，简明列出本轮触发了哪几路 Subagent 审查、拦截并修复了哪些关键 P0/P1 问题，以及最终全票 `APPROVE` 与验证结果。
