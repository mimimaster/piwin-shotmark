# Shotmark 的 Rust + GPUI 迁移方案

> 状态：**方案（本轮未启动 GPUI 新壳，也未替换 Tauri/React 发布入口）**。  
> 基线：`b6e741f`。本文中的架构、分阶段和验收门槛均为【此为推理结果】，【论据】见各节源码链接与本轮验证记录；尚未在真机验证的项会明确标注【未核实】。

## 1. 目标、边界与结论

本方案将 Shotmark 从 **Tauri 2 + React/WebView** 重构为 **Rust + GPUI 原生应用**，同时保持现有的桌面截图行为：托盘常驻、无主窗口、全局快捷键触发、抓取鼠标所在显示器、选区/标注/复制/贴图，以及 macOS 的屏幕录制权限流程。

**本轮不改变发布入口**：`src-tauri` 仍是当前可发布实现；GPUI 新壳在独立 `native/` workspace 中以独立二进制并行演进，两个应用不能在同一进程里同时启动 GPUI 和 Tauri 事件循环，也不能重复注册全局快捷键。只有在第 4 阶段验收通过后才切换默认打包入口。

非目标：Linux 应用内标注编辑、设置窗口、账号/云同步、自动更新，以及本轮内实际打包、签名、公证或修改系统权限。

### 1.1 基线事实（已核实）

| 领域 | 基线行为 | 证据（基线 `b6e741f`） |
|---|---|---|
| 应用形态 | 托盘常驻、无主窗口；左键托盘或快捷键截图；只有显式退出结束进程 | [lib.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/lib.rs#L11-L57)、[tray.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/tray.rs#L12-L45)、[shortcut.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/shortcut.rs#L13-L49) |
| 平台路径 | macOS/Windows 自绘遮罩；Linux 用 portal/区域工具选完直接复制，无应用内标注 | [README.md](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/README.md#L11-L28)、[capture_flow.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/capture_flow.rs#L59-L192)、[linux.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/linux.rs#L1-L10) |
| 会话互斥 | 同一时间只允许一个截图会话；并发请求返回 `SCREEN_CAPTURE_BUSY`；结束后归还焦点 | [screen_capture.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture.rs#L195-L223) |
| 浮层 | 透明无边框置顶、覆盖全部工作区、跳过任务栏；8 秒就绪超时；收到 `Ready` 后不限制编辑时长 | [overlay.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/overlay.rs#L19-L55)、[overlay.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/overlay.rs#L106-L212) |
| 坐标 | macOS 使用左上原点全局逻辑点；Windows 使用虚拟桌面物理像素；两套坐标通过 `OverlayBounds` 区分 | [overlay.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/overlay.rs#L25-L49)、[macos.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/macos.rs#L83-L140)、[windows.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/windows.rs#L64-L93) |
| 抓屏/剪贴板 | macOS `screencapture -x -t png -R...`；Windows GDI `BitBlt(SRCCOPY|CAPTUREBLT)`；macOS 写 PNG+TIFF，Windows 写 `CF_DIB`+注册 `PNG`，Linux 调 `wl-copy`/`xclip` | [macos.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/macos.rs#L114-L175)、[windows.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/windows.rs#L121-L185)、[windows_clipboard.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/windows_clipboard.rs#L25-L41)、[capture_flow.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/capture_flow.rs#L207-L238) |
| 标注与导出 | 工具 `R/E/A/P/M/T`（矩形/椭圆/箭头/画笔/马赛克/文字）、撤销重做、裁剪；文字输入法处理 Enter/Escape；方向键微调（Shift 10）；导出按原图像素而非窗口缩放 | [annotation-model.ts](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src/screen-capture/annotation-model.ts#L15-L55)、[annotation-toolbar.tsx](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src/screen-capture/annotation-toolbar.tsx#L28-L34)、[use-screenshot-editor-keys.ts](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src/screen-capture/use-screenshot-editor-keys.ts#L31-L73)、[screenshot-editor-chrome.tsx](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src/screen-capture/screenshot-editor-chrome.tsx#L47-L62)、[annotation-export.ts](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src/screen-capture/annotation-export.ts#L39-L55)、[ScreenshotEditor.tsx](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src/screen-capture/ScreenshotEditor.tsx#L153-L173) |
| 贴图 | 最多 8 个、默认不放大、按显示器 80% 上限缩放、靠近光标且钳制在显示器内；完成/贴图都会复制到剪贴板，贴图窗口可独立关闭 | [pin.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/pin.rs#L13-L17)、[pin.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/pin.rs#L99-L181)、[capture_flow.rs](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/src-tauri/src/screen_capture/capture_flow.rs#L90-L123) |
| 构建/CI | Vite 有 overlay/pin 两个入口；CI 构建前端并跑三平台 Rust 测试，但没有桌面冒烟；`package.json` 没有 `npm test` 脚本 | [vite.config.ts](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/vite.config.ts#L5-L21)、[ci.yml](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/.github/workflows/ci.yml#L7-L46)、[package.json](https://github.com/mimimaster/piwin-shotmark/blob/b6e741f/package.json#L8-L15) |

> 基线说明：`docs/platform-support.md` 与 `README.md` 对签名、公证和“已在此机验证”的历史描述存在需要后续复核的差异；迁移验收以当前代码、当前 CI 和实际真机结果为准，不把历史文案当作本次实测。

### 1.2 本轮已在现版修复的问题（不改变发布入口）

以下问题在 `b6e741f` 基线可定位，本轮只做最小修复，未引入 GPUI 依赖、未修改 Piwin：

- macOS 托盘快捷键文案硬编码 `Ctrl+Shift+A`，与实际注册的 `⇧⌘A` 不一致；改为从同一平台选择处同时取得真实快捷键与展示文本。
- macOS 未授权时只有日志、没有用户可触发的授权入口；首次用户主动截图返回 `ERROR_DENIED` 时在 macOS 主线程请求一次权限，并在托盘提供“屏幕录制设置…”入口；不自动改权限、不自动重启。
- Linux `wl-copy`/`xclip` 只等待子进程而忽略非零退出状态；改为回收子进程并检查退出状态，失败时走已有 `copied=false` + `CaptureStore` 兜底。
- Windows 剪贴板使用 `OpenClipboard(None)` 后 `EmptyClipboard` 会使 owner 为空，不符合 `SetClipboardData` 契约；改为当前线程的 message-only owner HWND，并由 RAII 销毁。
- 浮层/贴图窗口创建后的定位、显示或焦点步骤失败时销毁已创建窗口并清理状态；贴图只在成功显示后驱逐旧图，旧窗销毁失败时回滚新图。
- 浮层/贴图的 React 图片加载在卸载后迟到 resolve/reject 时，不再创建 Blob URL 或错误地取消/关闭新会话。
- 截图临时 PNG 在读取错误和 macOS 抓屏工具报错路径尽力清理，只清理本次生成的临时文件，不触碰 portal 返回的用户文件。

## 2. 目标架构

### 2.1 仓库布局与进程边界

【此为推理结果】【论据】现有 Rust 平台层与 React/TS 模型分离（见 1.1 基线表），GPUI 负责原生视图与输入事件循环，因此建议未来增加独立 Cargo workspace，不在现有 Tauri 应用内混入 GPUI：

```text
native/
  Cargo.toml                    # workspace（gpui = "=0.2.2" 与 Piwin 组件对齐）
  crates/
    shotmark-core/              # 平台无关：几何、状态机、标注文档、渲染/导出
    shotmark-platform/          # macOS/Windows/Linux 原生能力与窗口策略
    shotmark-gpui/              # GPUI 单事件循环、视图与控制器（独立 binary）
```

- `shotmark-core` 不依赖 `tauri`、`gpui`、`objc2` 或 `windows`；可在任意平台跑纯单元测试。
- `shotmark-platform` 封装抓屏、剪贴板、权限、焦点归还、托盘/全局快捷键、原生窗口层级和显示器查询，对上层暴露与 UI 框架无关的 trait/事件。
- `shotmark-gpui` 是唯一 GPUI `Application` 入口，持有会话控制器和窗口视图；平台阻塞工作投递到后台线程，结果带 `session_id` 回到 GPUI 主线程。
- 旧 `src-tauri` 继续作为当前发布入口；迁移期间通过独立二进制并行验收，**禁止同一进程同时启动两个主事件循环或重复注册热键**。

### 2.2 Piwin 组件复用结论

已只读核对本机 Piwin checkout 的 `crates/inkstone-ui`（见验收记录中的本地链接）：

- `inkstone-ui` 的 `Cargo.toml` 声明 `publish = false`，唯一直接依赖为 `gpui = "=0.2.2"`，当前可独立消费、无业务和平台污染。
- 可直接复用：`Theme`、`Button`、`IconButton`、`Icon`、`Text`、`Kbd`/`KbdChord`、`ToastHost`、`Badge`、`Disclosure`、`Switch`、`SegmentedControl`、`Tabs`、`ResizeHandle` 等（具体导出以 Piwin `crates/inkstone-ui/src/lib.rs:1-44`、`theme.rs:43-112` 为准）。
- 建议用途：标注工具按钮/提示、贴图关闭按钮、快捷键提示、复制/导出错误 Toast；`Theme` 通过参数注入，避免把 Piwin 宿主主题或全局状态带进来。
- **不要复用**：`apps/desktop-rust` 的 `PrototypeWorkbench`、`shell/`、`panels/`、`composer/`、`workbench/media_ops/screenshot.rs`。它们分别耦合宿主 RPC/状态、对话草稿或 macOS 专用抓屏；其中 `composer/view.rs` 仅可作为 IME/文本输入实现参考。
- 资产与许可：Piwin 根 `LICENSE` 为 MIT；`inkstone-ui` 当前在本地 Piwin checkout 中未被 git 跟踪（`?? crates/inkstone-ui/`），因此**目前没有可锁定的 Piwin git revision**。后续优先等 Piwin 单独提交组件后固定 git rev；在此之前，若首个原型 PR 需要独立构建，应把 `crates/inkstone-ui` 以受控源码快照 + `LICENSE` + 来源/内容摘要复制到仓内相对路径，CI 绝不引用相邻目录。图标字体/资产是否随 crate 提供及具体许可【未核实】，须在引入前单独确认。

### 2.3 GPUI 窗口与平台风险

【此为推理结果】【论据】GPUI 0.2.2 的 `WindowOptions` 提供 `titlebar`、`window_bounds`、`display_id`、`kind`、`window_background` 等字段；`WindowKind` 有 `PopUp` 与 `Floating`，后者描述的是父窗口之上的浮动窗，不能直接假定等于截图遮罩所需的系统级置顶/跨 Space 行为。依据：[GPUI 0.2.2 WindowOptions](https://docs.rs/gpui/0.2.2/gpui/struct.WindowOptions.html)、[WindowKind](https://docs.rs/gpui/0.2.2/gpui/enum.WindowKind.html)。

因此第 1 阶段必须先用原型验证而不是先写完整编辑器：

1. macOS 遮罩能否覆盖菜单栏/Dock、进入所有 Space（含全屏应用）、无边框透明且首帧不闪；必要时用 `raw-window-handle` 和小型平台适配设置原生窗口级别/collection behavior。
2. Windows 遮罩能否正确置顶、跳过任务栏、覆盖负坐标多显示器、按虚拟桌面物理像素定位。
3. 无主窗口时 GPUI 进程是否保持常驻；`tray-icon`/`global-hotkey`（基线锁文件中可见 `tray-icon 0.25.1`、`global-hotkey 0.8.0`）与 GPUI 主循环及 Linux GTK 是否兼容；热键注册失败时托盘入口必须仍可用。
4. 贴图窗口能否无边框、置顶、跨工作区、可拖动且独立关闭，以及失败时能否可靠销毁。
5. 焦点归还：遮罩出现后是否抢到键盘焦点，取消/完成/超时后是否恰好归还一次原应用焦点。

若原型证明 GPUI 公开能力无法稳定满足其中任一项，优先增加小的 `shotmark-platform` 适配层；若仍无法满足，停止切换到 GPUI，保留 Tauri 实现作为发布版本，而不是降低交互/平台契约。

### 2.4 状态机与会话生命周期

【此为推理结果】【论据】基线已有 busy 互斥、8 秒就绪超时、窗口销毁即取消、焦点归还与独立贴图约束（见 1.1），因此用单一 `CaptureController` 管理一个截图会话，所有异步结果都携带 `session_id`，过期结果直接丢弃：

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> CheckingPermission: 托盘/快捷键触发
    CheckingPermission --> Idle: 未授权 / 不支持
    CheckingPermission --> Capturing: 已授权
    Capturing --> OverlayLoading: macOS/Windows
    Capturing --> SystemPicker: Linux
    OverlayLoading --> Selecting: 首帧就绪
    OverlayLoading --> Cleanup: 超时 / 加载失败 / 取消
    SystemPicker --> Cleanup: 选完或取消
    Selecting --> Editing: 框选完成
    Selecting --> Cleanup: 取消
    Editing --> Exporting: 完成 / 贴图
    Exporting --> Cleanup: 成功 / 失败
    Cleanup --> Idle: 释放资源并归还焦点一次
```

关键规则：

- `Idle` 用原子等价物（或主线程状态）拒绝并发截图；重复触发返回 busy，不排队、不叠加第二个遮罩。
- macOS/Windows 遮罩加载阶段保留 8 秒就绪超时；进入 `Selecting/Editing` 后不限制用户编辑时长。Linux 保持系统选择器，超时由现有 portal 边界处理。
- 取消、无权限、抓屏失败、窗口创建/定位/显示失败、WebView/GPU 加载失败、用户关闭窗口都必须走同一个幂等 `Cleanup`，释放遮罩窗口、图像、后台任务并归还焦点一次。
- 贴图是独立生命周期，不随截图会话结束而销毁；新贴图只有成功显示后才按上限驱逐最旧项，旧窗销毁失败则回滚新贴图并保留旧记录。
- 抓屏/文件/PNG 编码等阻塞操作在后台执行；主线程只处理窗口、输入、焦点和原生 UI。图像通过有所有权的共享帧（如 `Arc<Frame>`）传递，使用有界通道，避免每帧复制整屏像素。

### 2.5 坐标、标注文档与渲染

【此为推理结果】【论据】现有 TS 模型、快捷键与按原图像素导出实现见 1.1 基线表；为保证预览与导出像素一致，建议将现有纯 TS 模型逐项迁入 `shotmark-core`，用一份文档驱动预览与最终导出：

- 显式坐标类型：屏幕全局逻辑坐标、屏幕全局物理像素、窗口逻辑坐标、源图像像素坐标；显示器记录各自 scale/transform，禁止隐式混用。覆盖负坐标、混合 DPI、跨屏边界和取整规则。
- `AnnotationDocument`：矩形、椭圆、箭头、画笔点列、马赛克区域、文字；历史栈支持 undo/redo 和裁剪。工具栏快捷键、方向键微调（Shift 10）、文字输入法组合态处理保持基线行为。
- 图层顺序：马赛克先作用于底图像素，再叠加矢量形状和文字；导出始终按原图像素裁剪与缩放，不依赖窗口截图。
- 渲染候选：`tiny-skia` 负责矢量/像素合成，字体塑形/栅格化使用共享字体栈（如 `cosmic-text` 系列）确保预览与导出文字一致；这是候选技术选型，需用中英文、IME、粗细、基线和高分屏基准验证后再锁定。所有几何/历史/导出测试用固定输入做 parity 对比。

## 3. 分阶段迁移计划

【此为推理结果】【论据】基线尚未完成 GPUI 平台验证，且现有 macOS/Windows/Linux 路径与打包约束不同（见 1.1、3.2），因此每个阶段都保留旧版可运行、可打包；任何阶段发现平台契约不成立都可以停止并回滚，不得用“先上线再说”跳过真机验收。

| 阶段 | 最小目标 | 自动验证 | 真机/人工验收 | 进入下一阶段的条件与回滚 |
|---|---|---|---|---|
| **0. 冻结行为与基线** | 固化基线行为清单、补纯逻辑测试（选区几何、手势、标注历史、pin 尺寸/坐标）、建立同机性能基线：冷/热启动到首帧、首次遮罩可见、导出耗时、内存峰值、连续 20 次截图后的释放。当前仓库没有性能数字，必须先测再比较，不预设指标。 | 现有 Rust/Vitest 全绿；新增纯函数测试；三平台 CI 仍构建旧版 | macOS/Windows/Linux 各跑一次旧版人工清单并记录屏幕/DPI/权限状态 | 基线不完整或无法复现则不开始切换；旧版继续发布 |
| **1. 风险原型** | 隔离 bundle id 的 `native/` 原型：托盘、无窗驻留、全局快捷键、透明置顶遮罩、显示器定位、焦点归还、独立贴图；验证 GPUI 与 tray/hotkey、跨 Space、Windows topmost、Linux GTK 的兼容性。 | 原型可在本机三平台对应目标编译；纯逻辑测试；不接入真实发布包 | macOS 全屏/Space/菜单栏/多屏/焦点；Windows 多屏负坐标/任务栏/DPI；Linux 托盘/portal 退化 | 任一关键契约（遮罩层级、焦点、热键/托盘、无窗常驻）无法满足则停止 GPUI 切换，保留 Tauri 或先做平台适配；隔离 identity 不触碰现有 TCC |
| **2. 平台层与纯模型迁移** | 抽出 `shotmark-platform`（抓屏、剪贴板、权限、焦点、托盘/热键、窗口策略）和 `shotmark-core`（坐标/选区/历史/文档）；先迁选区+复制路径，Linux 仍走系统 picker；旧版继续可发布。 | `cargo test` 全平台；TS 现有测试向量与 Rust parity；Windows/Linux 辅助逻辑单元测试 | macOS/Windows 选区、点击全屏、右键重选、Esc 取消、复制到目标应用；Linux portal/工具失败与复制失败兜底 | parity 不通过、剪贴板或焦点回归则回滚到旧平台路径；不在核心层引入 Tauri/GPUI 类型 |
| **3. 标注、导出与贴图** | 完成六类工具、文字 IME、撤销重做、裁剪、马赛克、原分辨率 PNG 导出；复制与贴图独立报告结果；贴图上限/缩放/位置/失败回滚；接入 Piwin `inkstone-ui` 控件与 Toast。 | Rust 文档/渲染/导出快照测试；IME 与键盘状态测试；pin 生命周期测试；无未处理错误 | 真实桌面标注、输入法组合、箭头/文字/马赛克导出对照、贴图拖动/多屏/关闭/连续贴图；焦点与键盘可达性（可见焦点环） | 导出与旧版有像素级不可接受差异、IME/贴图/权限失败则停止切换；保留旧版二进制和打包脚本 |
| **4. 三端集成、打包与切换** | 三平台 CI 加 GPUI 编译/测试/打包；macOS 用同 bundle id/签名做受控升级验证 TCC；Windows 保留 NSIS 路径；Linux 保留 portal/工具与托盘兜底；并行对照后切换默认入口。 | CI 三平台编译、测试、打包；签名/公证流程在受控环境验证；新旧版本对照测试通过 | 每平台按阶段 0 清单完整回归；macOS 首次授权、拒绝后设置入口、重启后授权；Windows 粘贴到 Office/浏览器/聊天工具；Linux X11/Wayland | 任一端无法构建/安装/授权/粘贴或性能显著回归则不切换；回滚：恢复旧版默认打包入口/旧二进制，TCC 验证完成前不改现有 bundle identity |

### 3.1 首个可开工 PR

**PR-1（低风险、不替换发布入口）**：建立 `native/Cargo.toml` 与 `shotmark-core`，迁移选区几何、手势和标注历史到 Rust，保留现有 TS 测试向量并增加 Rust parity 测试；不创建窗口、不接抓屏、不改 `src-tauri` 和 CI 发布路径。验收：`cargo test` 在本机通过，且同一批几何/历史用例与 TS 实现结果一致。

若同期需要接入 `inkstone-ui`，另开独立 PR：在确认 Piwin 组件许可/资产后固定 git rev，或按 2.2 的受控源码快照方案引入并记录来源摘要；不要在本轮把未跟踪的本地 Piwin 路径写进依赖。

### 3.2 平台与打包约束

- macOS：保留 `screencapture -x -t png -R` 的静默抓屏、TCC 预检/请求、全屏遮罩层级和原应用焦点归还；`scripts/build-macos-dmg.sh` 依赖签名/公证环境变量与 Apple 工具，迁移后需验证同一 bundle id、签名、升级后权限状态，不能假设换壳不影响 TCC。
- Windows：保留 GDI `BitBlt`（含 `CAPTUREBLT`）、虚拟桌面物理像素坐标、`CF_DIB` + 注册 `PNG` 剪贴板格式、NSIS 打包路径；剪贴板 owner 必须属于当前线程且正确释放。
- Linux：保留 `xdg-desktop-portal`、`grim`/`slurp`、`gnome-screenshot`/`spectacle`/`maim`/`scrot` 回退和 `wl-copy`/`xclip`；复制子进程必须检查退出状态并回收；无应用内标注属于当前基线，不作为本次迁移新功能。
- 权限：未授权时不得抓屏；仅在用户主动触发后请求，不自动打开设置、不自动重启；托盘提供明确的手动设置入口。

## 4. 需要真机验证的开放问题【未核实】

1. GPUI 0.2.2 遮罩在 macOS 多 Space/全屏应用及菜单栏上方的稳定层级，以及首帧透明绘制是否闪烁。
2. Windows 多显示器负坐标、混合 DPI 下 GPUI 窗口逻辑/物理坐标映射和置顶行为。
3. `tray-icon`/`global-hotkey` 在 GPUI 事件循环和 Linux GTK 环境下的兼容性、热键冲突回退。
4. `tiny-skia` + 字体塑形候选方案的文字/马赛克与现有 Canvas 导出的像素差异，以及中英文 IME 事件在 GPUI 中的行为。
5. 同 bundle id 下从 Tauri 版升级到 GPUI 版的 macOS TCC 权限延续性，以及三平台真实打包/签名/安装后的行为。
