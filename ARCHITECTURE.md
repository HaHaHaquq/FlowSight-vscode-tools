# FlowSight 核心技术架构与协议规范 (`ARCHITECTURE.md`)

> 本文档定义 `FlowSight` 的完整工程架构、核心模块算法规范、前后端通信协议与性能边界。实现时请严格遵循本规范，确保模块解耦、零硬编码与极低资源消耗。

---

## 一、 设计背景与架构取舍（对照旧版桌面方案的重构原则）

旧版原型（位于 `/home/ming/source/CodeChainAnalysis`）验证了“业务入口聚类 + 隐式回调缝合 + 栈深 WCS + 移植清单”的核心价值，但在工程落地中暴露了以下必须根除的缺陷：

| 旧版原型痛点 | FlowSight 架构级解决方案 |
| :--- | :--- |
| **独立 Tauri 桌面端割裂 + 前端塞 Monaco 重复造轮子** | **100% 原生 VS Code 插件**：彻底移除内置 Monaco 与全量源码字符串传输（严禁 IPC 传 `files: Record<string, string>`）；代码阅读、跳转、编辑、高亮完全由 VS Code 原生 `TextEditor` + `CodeLens` + `Decoration` 承担 |
| **每次打开全盘暴力扫描 + 反复冷启动/杀死 `clangd`** | **Rust 常驻守护进程 `flowsightd` + 持久化增量缓存**：基于 `blake3` 文件哈希将单文件 AST 摘要持久化在 VS Code `storageUri`；二次秒开，保存时仅重算单文件；直接借用 VS Code 已激活的 LSP API，绝不私自高频拉起外部重进程 |
| **只能从顶层入口单向画大树，日常看中间函数极不顺手** | **引入 Source Insight 风格「光标跟随实时双向蝴蝶图」**：默认在**右侧编辑器分屏 (`ViewColumn.Beside`)** 打开（同时注册底部 `Panel` 视图供随时拖拽切换），支持 `Called By` ⇄ `Focus` ⇄ `Calls`、`🔒 Lock` 锁定、前进/后退栈与 `[+N]` 按需懒展开 |
| **仅装 `tree-sitter-c`、硬编码文件上限(240)与结构体字节表** | **双语法 `tree-sitter-c` + `tree-sitter-cpp`、无文件上限懒切片、真实 AST `sizeof` 推导**，同时原生适配 **嵌入式 MCU/RTOS + Linux 内核驱动 (`Kbuild/.config`) + 通用 C/C++ 库** |
| **免编译模式下按裸函数名全局哈希导致同名模糊乱连** | **四级作用域符号消歧器 (`SymbolId`)**：隔离翻译单元 `static` 符号，结合 `#include` 契约、目录亲和度与多候选实现折叠组 |

---

## 二、 系统分层与进程模型

```mermaid
flowchart LR
    subgraph VSCodeHost["VS Code Extension Host (Node/TS)"]
        ExtMain["extension.ts<br/>生命周期与视图编排"]
        CursorCtl["cursorFollower.ts<br/>120ms 防抖 | 点调用行/点函数体判定 | 🔒Lock | History"]
        DaemonCli["daemonClient.ts<br/>stdio Content-Length JSON-RPC 2.0 客户端"]
        LspBridge["lspEnricher.ts<br/>可选调用 vscode.executeCallHierarchyProvider"]
        EditorSync["editorDecorations.ts<br/>跳行高亮 | 条件徽章 | 函数头 CodeLens"]
        TreeProvider["entryTreeView.ts<br/>左侧 ActivityBar 领域入口树 & Target 切换"]
    end

    subgraph Webviews["VS Code Webview (React + @xyflow/react)"]
        LiveButterfly["默认右侧分屏 Panel (兼底部 WebviewView)<br/>SI 实时双向蝴蝶关系图"]
        StudioPanel["一键升维全景模式<br/>故事流 | 自由画布 | 自适应四层泳道 | 时序图 | WCS 热力图 | 移植台"]
    end

    subgraph RustSidecar["flowsightd 常驻守护进程 (Rust Native)"]
        RpcLoop["JSON-RPC Server + 任务取消令牌"]
        CacheDB["cache_store.rs<br/>blake3 指纹 + bincode 增量快照"]
        ProjModel["project_db.rs<br/>7 类免编译工程发现 + 虚拟 CDB 生成"]
        AstEngine["preprocessor.rs + ast_parser.rs<br/>保行号裁剪 + C/C++ AST + 真实 sizeof"]
        GraphCore["symbol_graph.rs + callback_solver.rs + stack_porting.rs<br/>四级链接 | 不动点回调/Linux原语 | WCS & 移植闭包"]
    end

    ExtMain --> CursorCtl & TreeProvider & EditorSync
    CursorCtl --> DaemonCli & LspBridge
    DaemonCli <==>|"JSON-RPC over stdio"| RpcLoop
    ExtMain <==>|"postMessage 轻量切片"| LiveButterfly & StudioPanel
    LiveButterfly <-.->|"模式切换"| StudioPanel
    RpcLoop --> CacheDB & ProjModel & AstEngine & GraphCore
```

---

## 三、 Rust 核心引擎设计规范 (`crates/flowsight-core`)

### 3.1 模块 1：多领域免编译工程感知器 (`project_db.rs`)

**目标**：不执行任何编译器构建命令、不修改用户工作区任何文件，输出统一的 `WorkspaceProjectModel`（包含领域类型 `DomainProfile`、多个可选 `BuildTarget`、参与构建的源文件集合、有序 `include_dirs`、宏定义表 `defines`、排除文件集合 `excluded_files`、架构指针位宽 `arch_bits: 32 | 64`）。

按以下优先级探测与合并工程元数据：

1. **现成 `compile_commands.json`**（根目录、`build/`、`out/`、`cmake-build-*`、`.vscode/`）：
   - 引号感知拆分 `arguments` / `command`，提取每个翻译单元的精确 `-I` / `-isystem` / `-iquote`、`-D`、`-U` 与编译器架构位宽（如 `arm-none-eabi-gcc` ➔ 32-bit，`x86_64/aarch64-linux-gnu-gcc` ➔ 64-bit）。
2. **Linux 内核与外部驱动模块 (`Kbuild` / Linux `Makefile` + `.config` / `autoconf.h`)**：
   - 识别特征：存在 `Kbuild` 文件，或 `Makefile` 中包含 `obj-y` / `obj-m` / `obj-$(CONFIG_...)` / `KERNELDIR` / `modules`。
   - 静态求值逻辑：先读取同级或父级 `.config` / `include/generated/autoconf.h` 注入 `CONFIG_*` 宏表；解析 `obj-y += foo.o bar/`、`obj-$(CONFIG_TOUCHSCREEN_HTIX) += htix5288.o`、`htix-objs := core.o i2c.o`、`ccflags-y += -I$(src)/include -DDEBUG`；若无 `.config`（例如独立下载的驱动仓库），默认将所有 `obj-$(CONFIG_*)` 视为候选模块纳入分析并记录关联的 `CONFIG_*` 开关条件！自动将 `DomainProfile` 设为 `LinuxKernel`。
3. **CMake 工程 (`CMakeLists.txt` + 可选 `CMakePresets.json` / `sdkconfig`)**：
   - 纯静态词法提取（不调用 `cmake` 命令）：扫描 `add_executable`、`add_library`、`target_sources`、`include_directories`、`target_include_directories`、`add_compile_definitions`、`target_compile_definitions` 以及 Zephyr/ESP-IDF 的 `zephyr_library_sources` / `idf_component_register(SRCS ... INCLUDE_DIRS ...)`。
4. **嵌入式 IDE 工程（Keil `.uvprojx/.uvproj`、IAR `.eww/.ewp`、EIDE `.eide/eide.yml`）**：
   - 使用 `roxmltree` / `serde_yaml` 严格解析所有 `<Target>`，以工程文件所在目录为相对路径基准，过滤 `<IncludeInBuild>0</IncludeInBuild>` 和 `<excluded>` 的废弃文件；自动将 `DomainProfile` 设为 `EmbeddedMcu`，`arch_bits = 32`（RL78/8051 等按工具链设为 16/8）。
5. **通用静态 `Makefile` & `.vscode/c_cpp_properties.json`**：
   - 读取 `.vscode/c_cpp_properties.json` 的 `includePath` 与 `defines`；对普通 `Makefile` 做无副作用静态变量展开（`SRCS`/`C_SOURCES`/`CFLAGS`/`INCLUDES`）。
6. **纯裸源码目录兜底：基于 `#include` 反向寻路的精确 `-I` 推导器（Header Reverse Solver）**：
   - 当打开没有任何工程文件的纯代码文件夹（如 `lvgl`、`filex` 或解压的驱动源码）时：
     1. 建立全目录头文件倒排索引：`relative_suffix -> Vec<PathBuf>`（自动忽略 `.git`、`build`、`node_modules`、`target`、测试产物目录）；
     2. 扫描所有 `.c/.cpp/.h/.hpp` 中的 `#include "a/b/foo.h"` 或 `#include <a/b/foo.h>`；
     3. 若某文件位于 `/repo/drivers/sub/a/b/foo.h`，与包含串 `"a/b/foo.h"` 匹配后缀，则精确反推出 `/repo/drivers/sub` 必须是一个有效 `-I` 根目录！按命中频次排序生成最小精确 `include_dirs`。

**虚拟 `compile_commands.json` 合成能力 (`synthesize_compile_commands`)**：
- 可根据上述任意免编译来源，在 `storageUri/cdb/<workspace_hash>/compile_commands.json` 零污染输出标准编译数据库（自动按编译器类型注入 `__weak`、`__packed`、`__irq`、`__user`、`__iomem`、`__init`、`__exit` 等兼容宏垫片），供外部或内置 LSP 直接消费。

---

### 3.2 模块 2：保行号条件裁剪与 C/C++ 双语法 AST 引擎 (`preprocessor.rs` + `ast_parser.rs`)

1. **保行号预处理器死分支裁剪 (`prune_inactive_branches`)**：
   - 支持标准 `#if / #ifdef / #ifndef / #elif / #else / #endif`、`defined(X)`、整数比较与逻辑运算，**新增支持 Linux 内核宏 `IS_ENABLED(CONFIG_XXX)` / `IS_BUILTIN(CONFIG_XXX)` / `IS_MODULE(CONFIG_XXX)`**。
   - **铁律**：被判定为未激活的分支行必须替换为等量空行（`\n`），**100% 保持原始文件 1-based 行号与列号不变**，确保点击图节点跳回 VS Code 编辑器时分毫不差；未知宏一律保守保留（`UnknownKeep`），并在该区间内的调用边上附带 `#ifdef MACRO_NAME` 条件标签。
2. **`tree-sitter-c` & `tree-sitter-cpp` 双引擎统一提取**：
   - 根据扩展名与文件内容自动选用 C 或 C++ 语法树（头文件 `.h` 若含 `class` / `namespace` / `template` 自动切 `tree-sitter-cpp`）。
   - 单遍遍历 AST 提取每个翻译单元的 `FileSymbolSummary`：
     - **类型表 (`TypeDefSummary`)**：解析 `struct`、`union`、`enum`、`class`、`typedef` 的字段列表（字段名、字段类型、是否为函数指针、数组维度表达式），用于 ① **结构体 `.ops` 类型精确绑定**；② **真实 `sizeof` 字节数递归计算**（考虑对齐填充与 32/64-bit 指针大小，彻底取代硬编码类型表！）。
     - **宏常量表 (`ConstMacro`)**：求值 `#define BUF_SZ (512 * 2)`、`1U << 10` 等常量算术表达式，用于精确计算局部数组 `uint8_t buf[BUF_SZ]` 的栈开销。
     - **全局变量与静态表 (`GlobalVarSummary`)**：名称、`static`/`extern` 链接属性、类型、估算字节数、**C99 指定初始化/顺序初始化中的函数指针成员绑定列表**（例如 `static const struct file_operations fops = { .unlocked_ioctl = dev_ioctl, .read = dev_read };` -> 记录 `(StructType("file_operations"), "unlocked_ioctl") -> "dev_ioctl"`）。
     - **函数/方法定义 (`FuncSummary`)**：
       - 名称、C++ 所属类/命名空间限定名（`QualifiedName`）、完整签名、起止行号、函数名精确起止列号（供 LSP 定位）、前置 Doxygen/注释摘要；
       - 修饰符：`is_static`、`is_weak`、`is_inline`、`is_virtual`、`is_override`、`is_isr`、`initcall_kind`（如 `module_init`）；
       - 局部栈帧明细：所有非 `static` 局部变量与数组的真实推算字节数、VLA 变长数组标记、`alloca` 标记、栈帧总字节数 `self_stack_bytes`；
       - 直接调用点 `DirectCallSite`（被调名、限定前缀、行号、调用表达式、实参标识符列表、外层 `if / switch-case / #ifdef` 条件栈）；
       - 间接调用点 `IndirectCallSite`（如 `ops->read()`、`this->onEvent()`、`g_cb()`、`cb_param()`，携带接收者变量的推导类型 `StructType` + 字段名 `field` + 行号 + 条件栈）；
       - 回调槽位写入 `SlotWrite`、槽位拷贝 `SlotCopy`、形参透传 `ParamForward`；
       - 全局变量读/写集合 `reads_globals` / `writes_globals`、动态内存分配 API 列表（覆盖 `malloc/calloc/pvPortMalloc/rt_malloc` 及 Linux 内核 `kmalloc/kzalloc/kcalloc/vmalloc/devm_kzalloc/alloc_pages`）。

---

### 3.3 模块 3：四级作用域符号消歧器 (`symbol_graph.rs`)

每个函数节点拥有全局唯一、稳定的主键 `SymbolId`：
- 若 `is_static == true`：`tu:<norm_rel_file>#<func_name>`（翻译单元私有符号）
- 若为 C++ 成员函数：`cxx:<namespace_and_class>::<func_name>(<arity>)#<norm_rel_file>`
- 若为全局 C 函数：`ext:<func_name>#<norm_rel_file>`

**调用点 `caller -> callee_name` 精确决议四级流水线（拒绝无脑同名乱连）**：
1. **Level 1 — 翻译单元局部优先（TU-Local）**：若当前 `.c/.cpp` 文件内定义了同名 `static` 函数（或同类的成员方法），100% 唯一绑定到该局部 `SymbolId`。
2. **Level 2 — `#include` 头文件声明契约（Header-Contract）**：查询当前源文件直接或级联 `#include` 的头文件集合 `H`；若某个非 `static` 候选实现对应的声明出现在 `H` 中（或其配套 `.h` 位于 `H` 中），优先命中。
3. **Level 3 — 构建 Target 隔离 + 目录拓扑亲和度 + 强弱符号规则**：
   - 仅在当前激活 `BuildTarget` 包含的源文件中匹配；
   - 若同时存在 `__weak` 弱定义与非弱强定义，调用边连接到强定义（并附加一条 `WEAK_OVERRIDE` 关联元数据指向原弱函数位置）；
   - 若仍有多个候选，计算调用方文件路径与候选实现文件路径的最长公共目录前缀（LCP），优先选择同子系统/同模块实现。
4. **Level 4 — 多平台候选实现折叠（Multi-Impl Virtual Group）**：
   - 若在纯裸目录无配置模式下，存在多个平级平台目录的同名实现（如 `arch/arm/mm.c::flush_tlb` 与 `arch/riscv/mm.c::flush_tlb`，或 `port/dwc2/usb_dc.c` 与 `port/fsdev/usb_dc.c`），**绝不覆盖丢弃，也绝不把十几个平台全铺开污染画布**，而是绑定到默认亲和度最高的主实现，并在节点 `candidates: Vec<SymbolId>` 字段中挂载其余平台实现，支持用户在前端卡片下拉框一键切换平台实现！

同时在内存图中维护双向索引：
- `outgoing_edges: HashMap<SymbolId, Vec<EdgeId>>`（查下游 `Calls / Dispatches`）
- `incoming_edges: HashMap<SymbolId, Vec<EdgeId>>`（查上游 `Called By / Triggered By / Ops Bound`，支撑 Source Insight 双向蝴蝶图 O(1) 毫秒级响应！）

---

### 3.4 模块 4：全领域隐式回调与异步原语求解器 (`callback_solver.rs`)

在保留并重构 4 级槽位不动点工作表算法（`StructField(Type, field)` > `VarField(var, field)` > `GlobalVar(var)` > 受限 `FieldOnly(field)`，最多 10 跳收敛）的基础上，内置三大领域识别规则包：

1. **Linux 内核与驱动模块原语规则包**：
   - **内核结构体操作表绑定与虚拟触发源**：识别 `file_operations`、`proc_ops`、`net_device_ops`、`platform_driver`、`i2c_driver`、`spi_driver`、`pci_driver`、`usb_driver`、`drm_driver`、`v4l2_ioctl_ops`、`regmap_config` 等标准结构体的指定初始化（`.probe = xxx_probe`, `.unlocked_ioctl = xxx_ioctl`）。
     - 即使当前独立驱动仓库内没有 Linux 内核 VFS/Bus 核心源码来直接调用 `drv->probe()`，求解器也会自动为该结构体生成清晰的虚拟入口节点（如 `[Kernel Bus] platform_driver.probe` 或 `[VFS Syscall] file_operations.unlocked_ioctl`），使上游 `Triggered By` 和顶层入口列表完整呈现驱动生命周期！
   - **内核异步原语缝合**：
     - 中断注册：`request_irq(irq, handler, ...)` / `devm_request_irq(dev, irq, handler, ...)` / `request_threaded_irq(irq, hard_fn, thread_fn, ...)` ➔ 建立异步中断触发边；
     - 工作队列与定时器：`INIT_WORK(&w, work_fn)` / `INIT_DELAYED_WORK(&dw, work_fn)` + `schedule_work` / `queue_work` ➔ 建立 `[Workqueue Async]` 虚线边；`timer_setup(&t, timer_fn, ...)` + `mod_timer` ➔ 建立 `[Kernel Timer]` 虚线边；`tasklet_init` / `DECLARE_TASKLET`、`kthread_run(thread_fn, ...)` 同步支持；
     - 生命周期宏：`module_init(fn)`、`module_exit(fn)`、`early_initcall(fn)` ~ `late_initcall(fn)`、`EXPORT_SYMBOL(fn)` / `EXPORT_SYMBOL_GPL(fn)`。
2. **嵌入式 MCU / RTOS 规则包**：
   - 硬件中断向量表（`startup_*.s` `DCD` 表或 `*_IRQHandler` / `__interrupt`）、RTOS 任务创建（FreeRTOS `xTaskCreate*`、RT-Thread `rt_thread_create/init`、CMSIS-RTOS `osThreadNew`、ThreadX `tx_thread_create`、Zephyr `K_THREAD_DEFINE` / `k_thread_create`，同时提取分配栈参数）、结构体驱动表 `.ops`、多跳回调参数注册、`__weak` 钩子重写。
3. **通用 C / C++ 库规则包**：
   - `pthread_create` / `std::thread`、C 函数指针回调表、C++ 基类 `virtual` 方法向派生类 `override` 方法的多态分发边（标记为 `VIRTUAL_DISPATCH`）。

---

### 3.5 模块 5：低 CPU 增量索引与持久化缓存 (`cache_store.rs`)

1. **缓存位置**：由 VS Code Extension 在 `initializeWorkspace` 请求中传入 `context.storageUri`（若无则回退系统缓存目录 `~/.cache/flowsight/<workspace_hash>/`），**严禁在用户的项目源码树内写任何临时文件**。
2. **两阶段启动与增量流**：
   - **Step 1（指纹比对 `< 50ms`）**：遍历目标源文件列表，先比对 `(mtime_ns, file_size)`；若未变直接命中内存/磁盘快照；若变化再算 `blake3` 内容哈希，内容未变仍直接复用 `FileSymbolSummary`！
   - **Step 2（受控并行解析）**：仅对新增或内容变更的文件，使用受限 `rayon::ThreadPool`（线程数 `clamp(num_cpus / 2, 1, 6)`）并行执行预处理裁剪与 `tree-sitter` 解析，避免打满用户机器风扇与阻塞编辑器。
   - **Step 3（单文件增量重连 `didSaveFile`）**：当用户在 VS Code 中编辑或保存某文件时，替换该文件的 `FileSymbolSummary`，毫秒级局部刷新 `SymbolGraph` 与回调不动点，若当前右侧开启了未锁定的实时关系图，自动静默推送最新切片。

---

## 四、 `flowsightd` JSON-RPC 2.0 通信协议契约 (`crates/flowsightd`)

守护进程通过 `stdio` 采用标准 LSP 风格帧头（`Content-Length: <byte_len>\r\n\r\n<utf8_json>`）与 VS Code Extension Host 通信，支持并发请求 ID 与后台进度通知。

### 4.1 服务端主动通知 (Server -> Client Notifications)
- `flowsight/indexProgress`: `{ percent: number, stage: string, detail: string, indexedFiles: number, totalFiles: number }`
- `flowsight/indexReady`: `{ domainProfile: "EMBEDDED_MCU" | "LINUX_KERNEL" | "GENERAL_CCPP", totalFiles: number, totalSymbols: number, cacheHitCount: number, elapsedMs: number, activeTarget: string, availableTargets: string[] }`

### 4.2 核心 RPC 请求方法 (Client -> Server Requests)

1. **`workspace/initialize`**
   - 入参：`{ workspaceRoot: string, storageDir: string, preferredTarget?: string, archBitsOverride?: 32 | 64 }`
   - 返回：工程元数据摘要 + 触发后台异步增量索引。
2. **`workspace/didChangeFile`**（保存或未保存缓冲区实时增量更新）
   - 入参：`{ filePath: string, content?: string }`（传 `content` 支持未保存编辑态解析，不传则读磁盘）
   - 返回：`{ updatedSymbols: number, elapsedMs: number }`
3. **`workspace/switchTarget`**
   - 入参：`{ targetName: string }` -> 切换 Keil Target / CMake Target / Kconfig 配置并增量刷新活动符号图。
4. **`workspace/synthesizeCompileCommands`**
   - 入参：`{ outputDir?: string }` -> 零污染输出虚拟 `compile_commands.json` 路径，供 LSP 按需使用。
5. **`graph/resolveAtCursor`（支撑 Source Insight 光标实时跟随的核心高频接口，目标耗时 `< 5ms`）**
   - 入参：`{ filePath: string, line1Based: number, column0Based: number }`
   - 决议规则（精准复刻 Source Insight 体验）：
     - 若光标精确落在某个**函数调用标识符**或**结构体成员函数指针（如 `ops->probe` / `.read = xxx`）**上，返回该目标函数的 `SymbolId`（同时返回 `enclosingSymbolId` 供前端一键切回外层宿主函数）；
     - 否则返回光标所在外层函数定义的 `SymbolId`。
   - 返回：`{ focusSymbol: SymbolNodeDto | null, enclosingSymbol?: SymbolNodeDto }`
6. **`graph/getButterflySlice`（双向蝴蝶关系图懒加载切片）**
   - 入参：`{ centerSymbolId: string, upstreamDepth: number, downstreamDepth: number, maxNodesPerSide?: number, includeBindEdges?: boolean }`（默认 `upstreamDepth = 1`, `downstreamDepth = 2`）
   - 返回：
     ```ts
     interface ButterflySliceResponse {
       center: SymbolNodeDto;
       upstreamNodes: SymbolNodeDto[];    // 含 unexpandedIncomingCount 用于渲染 [+N] 展开徽章
       downstreamNodes: SymbolNodeDto[];  // 含 unexpandedOutgoingCount 用于渲染 [+N] 展开徽章
       edges: RelationEdgeDto[];          // DIRECT | OPS_TABLE | ASYNC_CALLBACK | WEAK_OVERRIDE | VIRTUAL_DISPATCH
     }
     ```
7. **`entries/list`**（驱动左侧 ActivityBar 领域入口分类树）
   - 返回按当前 `DomainProfile` 自动聚类的顶层入口列表（如 MCU 的 `ISR / RTOS_TASK / MAIN_LOOP / PUBLIC_API / CMD_TABLE`，或 Linux 驱动的 `INITCALL / DRIVER_OPS / FILE_OPS / IRQ_WORK_TIMER / EXPORT_API`）。
8. **`studio/getFeatureChain`**（全景工作台按需生成某业务入口或指定根节点的完整分析子图）
   - 入参：`{ rootSymbolId: string, maxDepth?: number, layerOverrides?: Record<string, string>, suFilePaths?: string[] }`
   - 返回：子图节点与边（含按需截取的 12 行精简控制流 `snippet`，**绝不传整份源文件全文**）、故事四阶段大纲、全局变量跨上下文数据接力、WCS 最坏栈深路径与递归环告警、自适应四层泳道归属、移植依赖边界清单（必拷 `.c/.h` 闭包 + 需替换底层接口 + 配置宏）。
9. **`porting/generateBundle`**
   - 入参：`{ rootSymbolId: string, layerOverrides: Record<string, string>, exportDir?: string }`
   - 返回：生成的 `adapterFileName`、`adapterCode`、`portingChecklistMd`、`aiPromptText`；若指定 `exportDir` 则同步物理拷贝完整源码与级联头文件闭包。
10. **`codelens/getFileSummary`**
    - 入参：`{ filePath: string }`
    - 返回当前打开文件内每个函数头的轻量指标：`{ symbolId, line1Based, incomingCallCount, callbackTriggerSources: string[], selfStackBytes, stackWarning?: string }`。

---

## 五、 VS Code 插件与双形态前端交互设计 (`extension/` + `webview-ui/`)

### 5.1 容器布局与停靠策略（严格对齐用户偏好）
1. **默认主交互布局：右侧编辑器分屏 (`vscode.ViewColumn.Beside`)**
   - 当用户触发 `FlowSight: Toggle Live Relation Graph`（快捷键如 `Alt+R` 或状态栏按钮）时，默认在当前代码编辑器**右侧并排分屏**打开 `FlowSight Live Relation` 画布（保留编辑器焦点 `preserveFocus: true`），实现**左边写/看原生 C 代码，右边实时联动双向调用结构图**。
2. **同时注册底部面板视图 (`viewsContainers.panel` -> `flowsight.bottomRelationView`)**
   - 在 VS Code 底部面板（与「终端 / 输出 / 问题」同级）同步注册可停靠的 `WebviewViewProvider`，并提供右上角一键切换按钮 `[◫ 移至右侧分屏]` ⇄ `[⬓ 停靠底部面板]`，支持用户按屏幕尺寸随时切换或自由拖拽。

### 5.2 形态 A：Source Insight 风格实时双向蝴蝶图 (`LiveButterflyView`)
- **顶部极简控制条**：
  - `[◀] [▶]` 焦点浏览历史栈（像浏览器前进后退一样回溯刚才点过的函数链）
  - `[🔒 锁定焦点 / 🔓 光标实时跟随]` 状态切换胶囊（锁定时高亮琥珀色边框提示）
  - 当前焦点函数面包屑（若点在某行调用上，提供 `[↩ 切回宿主函数 xxx()]` 快捷胶囊）
  - 过滤开关：`[显示回调虚线]`、`[显示栈帧角标]`、`[🧭 升维至全景架构/移植台]`
- **图形布局与操作手感**：
  - 使用 `Dagre / ELK` 水平从左至右（`LR`）布局：左侧上游列 ➔ 中间高亮焦点大卡片 ➔ 右侧下游树（按源码调用行号从上到下严格保序！避免图节点顺序与代码顺序颠倒）。
  - **单击节点/连线**：左侧 VS Code 原生编辑器立刻打开对应文件，平滑滚动至精确调用行（`revealRange(..., InCenterIfOutsideViewport)`），并用半透明高亮装饰条闪烁提示该行及外层条件守卫。
  - **双击任意节点**：以该节点作为新的蝴蝶图中心重新居中展开（推入历史栈）。
  - **点击节点边缘 `[+N]` 胶囊**：增量向 `flowsightd` 请求该节点的下一层上游或下游邻居并平滑融入当前画布。

### 5.3 形态 B：全景链路、自适应泳道、栈深 WCS 与移植工作台 (`StudioView`)
在同一个 Webview 内一键升维（或从左侧入口树点击进入），完整提供四大专业视图：
1. **📖 生命周期故事导览 (`Story`)**：初始化与回调绑定 ➔ 中断/Probe/异步唤醒 ➔ `switch-case` 状态机演进时序 ➔ 运行时数据通信 + 跨上下文共享全局缓冲区接力图。
2. **🕸️ 无界探索画布 (`Canvas`)**：智能函数卡片支持原地展开 12 行核心控制流切片、多候选实现下拉切换、子树折叠。
3. **🏊 领域自适应四层泳道 (`Swimlane`)**：根据 `DomainProfile` 自动渲染 MCU / Linux Kernel / 通用库四层水平泳道，支持鼠标上下拖拽节点动态覆盖所属层级，实时联动右侧移植边界清单重算。
4. **⏱️ 跨层时序生命线 (`Sequence`)**：按时间执行流展示正向跨层调用与底层反向异步回调上抛，同步绘制单步累计压栈水位条。
5. **🔥 栈深热力图 & 🛠️ 一键移植导出**：
   - 顶部显示栈预算水位（MCU 裸机 MSP / RTOS PSP / Linux Kernel 1KB 单帧红线）与递归环闪烁告警，自动检测并加载工程构建目录下的 `**/*.su` 编译器精确栈文件；
   - 点击 `[生成适配层 .c]` 直接通过 `vscode.workspace.openTextDocument({ language: 'c', content })` 在原生编辑器打开预览；点击 `[导出独立移植包]` 弹出系统文件夹选择框一键导出。

### 5.4 原生编辑器增强 (`CodeLens` + `LSP 融合`)
- **轻量 `CodeLensProvider`**（可在设置中开关）：在每个 C/C++ 函数定义上方显示一行极简透视信息：
  `⚡ FlowSight: 3 处调用 · 1 处中断异步回调 (经 drv_reg -> g_bus.rx_cb) · 栈帧 ~144B [在关系图中查看]`
- **可选 VS Code 原生 LSP 融合 (`lspEnricher.ts`)**：
  - 检测当前工作区是否有活跃的 `clangd` 或 `ms-vscode.cpptools` 扩展；若有，在展开焦点函数时并发调用 `vscode.executeCallHierarchyProvider`（设置 400ms 非阻塞上限），将其解析出的复杂宏展开调用或 C++ 重载调用与 `flowsightd` 的隐式回调边去重合并，做到 **“有 LSP 锦上添花，无 LSP 依然稳准快”**。
