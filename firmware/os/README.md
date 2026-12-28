# os：ESP32-S31 固件与系统库

面向 ESP-Mosaico v1.2 团子终端的固件与主机可测试系统库。
`src/lib.rs` 提供主机与设备共用的规范模块树，使用 `no_std + alloc`。
HAL、执行器和设备任务在实际子模块上通过 `target_os = "none"` 编译条件隔离。
`src/main.rs` 保留固件描述符与入口宏，初始化、服务接线和任务启动位于 `boot`。
完整目录见 [源码结构](../../docs/architecture/project-structure.md)。

| 库模块 | 职责 |
| --- | --- |
| `boot` | 堆 region、硬件与执行器初始化，服务启动及存储恢复接线 |
| `companion` | Rust 行为与个性、角色动画/渲染/皮肤和 Home 控件 |
| `shell` | 唯一路由、页面、组件、主题、生命周期协调和 UI 循环 |
| `apps` | 应用注册与管理、所选前台运行时 和独立 native UI 桥接 |
| `services` | 音频、相机、无线、输入、显示、反馈、电源、偏好、计时器与更新 |
| `platform` | 板型、外设驱动、共享总线、存储、执行器及 C 运行支持 |
| `console` | USB CDC 日志/传输、协议会话和功能请求分派 |
| `formats` | 共享 CRC32 与清单 JSON 解码 |

## 任务调度

默认 `dual-core-ui` 使用 Core1 UI/应用线程；Core0 主线程运行输入、传感器和无线，
Core0 服务线程处理同步文件与资源工作。显示和音频继续使用 Core0 中断执行器。
单核构建关闭默认 features 并显式选择一个脚本引擎，复用 Core0 线程执行器。核心绑定、栈和优先级由
`boot` 与 `platform/runtime/executors` 装配，详情见 [双核任务](../../docs/architecture/dual-core.md)。

| 任务入口 | 执行位置 | 行为 |
| --- | --- | --- |
| `services/display/plane.rs` | Core0 中断，FROM_CPU_INTR1，优先级 2 | 独占 CO5300；480×480 Home 帧在面板原点上传，原尺寸角色与状态图标由同一帧合成；Screen/Snapshot/Pool 租约保护在途像素，行块执行 QSPI DMA |
| `shell/runtime/mod.rs` | Core1 UI 线程 | 独占 LVGL；传感器与指针按既有顺序处理；33 ms 目标动画节奏及紧急变更绘制、导航和帧交接 |
| `apps/runtime.rs` → `apps/ts/device.rs` | Core1 UI 线程 | 执行 EmbedTS 前台应用；前一应用释放后才发布停止状态，原生桥接清理继续由 UI 任务处理 |
| `boot::usb_task`、`console` | Core0 服务线程 | USB 栈与 CDC 收发、日志及延迟存储挂载；启动时优先提供控制台 |
| `services/input/touch.rs`、`sensors.rs` | Core0 主线程 | CST9220、BMI270、BMM150、电量与扩展槽输入，输出有界事件 |
| `services/feedback/haptic`、`lights` | Core0 主线程 | RMT 马达波形与扩展板 WS2812 心情灯 |

控制台是 USB-OTG HS CDC-ACM 设备。日志格式化为固定 160 字节记录，经有界通道
排队，主机打开端口后由发送任务写入 CDC。应用日志经该端口输出。

Home 顶部状态栏与角色共用画布和双槽池。无线服务按现有一秒循环读取当前 station
RSSI，界面显示 Wi-Fi 图标、信号/状态及蓝牙状态；未知信号显示 `--dbm`，断开清除旧值。
连接与断开表情由 Rust 行为引擎保持 4 秒，然后恢复常规行为。

## 硬件约束

- CO5300 QSPI AMOLED，480×480，40 MHz，SPI2 + AXI DMA；默认 RGB565，
  双核 RGB565 使用 450 KiB PSRAM 的 PARTIAL 绘制缓冲；
  `display-rgb888` 提供原生 RGB888 绘制与局部上传，保留内部小缓冲。格式、租约、主机回放和设备对照入口见
  [显示管线](DISPLAY_PIPELINE.md)，历史 80 MHz 对照见 [竖线排查](../../docs/troubleshooting/photo-vertical-lines.md)。
- QSPI 寄存器操作码为 `0x02`，GRAM 写入操作码为 `0x32`；`CASET` / `RASET`
  窗口包含两端，横坐标必须按 4 像素对齐。
- 触摸任务独立探测控制器；连续 8 次总线错误后重新探测，失败退避从 250 ms 到 30 s。GPIO6 下降沿仍能唤醒，正常或按住时 5 ms 兜底轮询，息屏且未按住时 40 ms。I2C0 允许 8 个 FIFO 等待者，队满返回传输错误。
- 显示上传期间仍在 UI 线程读取指针，刷新等影子缓冲释放。RGB565 连续原生全帧优先比较最近的空闲影子；换槽、首帧和 RGB888 保留完整复制。最近触摸引起的不超过 1/8 屏的局部更新可绕过 TE。连续 3 次 TE 超时会退避 250 ms，唤醒时重新同步。
- CST9220 在 I2C0 上使用 7 位地址 `0x5A`，SDA=56、SCL=3、400 kHz；INT 为 GPIO6。
- VCC_3V3（GPIO60）低有效，必须在初始化屏幕和触摸之前开启。
- 当前 `S31ONE03` 使用单主镜像与独立 Recovery；更新只覆盖主镜像。布局和分区迁移边界见
  [开发指南](../../docs/guides/development.md) 和 [分区迁移](../../docs/ota/partition-migration.md)。

## 依赖

- `esp-hal`、`esp-alloc`、`esp-bootloader-esp-idf`、`esp-rtos`、`esp-storage`
  来自同一个固定 esp-hal Git 提交，使用 `esp32s31`、`embassy`、`log-04` 等 feature。
  registry 版 esp-rtos 会引入第二个 `esp-rom-sys` 而被 Cargo 拒绝，因此统一使用 Git
  来源并一起升级。
- Embassy 依赖包含 `embassy-executor 0.10`、`embassy-time 0.5`、`embassy-usb 0.6`、
  `embassy-futures 0.1`、`embassy-sync 0.8`。
- ESP 依赖位于 `[target.'cfg(target_os = "none")'.dependencies]`。
  `rs_lvgl`、`rs_lvgl_ui`、`log`、`app-host`、所选引擎和 `fs` 是普通依赖，因此库可以在主机构建。

## 构建、测试与更新

从仓库根目录执行：

```sh
cargo test -p os --offline
./tools/check/drivers.sh
cargo fw --offline
python3 tools/device/console.py brain-status
```

`cargo fw` 构建 S31 EmbedTS ABI 4 原生应用加载器，支持画布、LVGL 和文本文件操作。
团子行为由 Rust `companion::runtime::Runtime` 执行。
传感器、触摸与计时器驱动情绪、个性和转向状态；系统动作由 shell 执行。
行为随固件更新，不加载或持久化 Lua/TS 大脑。`brain-status` 只读返回
`active=rust source=firmware`；脚本上传、重载和默认选择命令已移除。
旧固件遗留的行为脚本文件不参与启动，也不会被自动删除。
原生应用构建与运行边界见 [EmbedTS 接入](EMBEDTS.md)。

更新输入必须是已经生成并验证、布局匹配的主镜像 BIN。`console.py recovery`
进入独立 Recovery；安装工具核对 `S31ONE03`、写入主镜像并完成整镜像读回，
重启后的 `boot-status` 必须达到 `Ready`。常规更新保留 bootloader、Recovery 和 NAND 资源。
更新协议见 [USB 更新](../../docs/ota/usb-update.md)。

## 可选 EmbedScope 调试

`embedscope` 默认关闭。适配器使用 EmbedScope 0.9.1 SDK，复用系统的
LVGL 9.6.1 / rs_lvgl 0.19.1。应用的 `TreeSource` 在 UI 线程采集原生对象；
`escope-lvgl` 使用默认 feature 集，原生 LVGL 统一由 `rs_lvgl_sys` 提供。

```sh
# release 诊断固件：独立的第二路 CDC、Agent、日志、树、显示捕获和输入
cargo fw --features embedscope

# release 正常固件：不包含 EmbedScope
cargo fw
```

在开发、设备验收和问题复现时显式开启；正式交付省略该 feature。
`cargo fw` 已包含 `--release`，优化 profile 不会移除已经启用的诊断。
features 会合并，正式构建不要使用 `--all-features`。
构建命令不更新设备；安装并启动关闭诊断的新镜像后，诊断 CDC 才会消失。

诊断固件保留原控制台、应用管理和 OTA，第二路 CDC 传输二进制帧。
用 `escope --json devices` 枚举实际接口，连接第二路并使用 `--dtr on`。
树请求在 UI 线程处理；截图是最后完成的最终显示提交，覆盖 Home、Screen
和 Slide；输入经过系统触摸队列。堆最低水位缺测返回 `null`。

接入、端口选择与调试步骤见
[EmbedScope 团子 OS 指南](https://umbrella22.github.io/EmbedScope_website/integration/dango.html)。

## 原生界面 API

Shell 和 `embedts-ui-rslvgl 0.4.0` 共享一份 `rs_lvgl_sys 0.19.1`。时钟与堆就绪后，显示端口显式调用 `rs_lvgl::init()`。

在 `rs_lvgl_ui 0.19.1` 中，普通容器为 `container()`，进度条为
`progress_bar()`，滚动使用 `ScrollDirection` 和 `scroll_direction`。
普通节点直接链式设置尺寸、颜色和间距；`style()` 创建可复用补丁，
`Style::plain()` 仅用于需要明确覆盖原生基础样式的场合。

旧 `flex_align(main, cross)` 的位置由 `justify_content(main)`、
`align_items(ItemAlign::...)` 和 `align_content(cross)` 三个独立属性保持。
图标等比缩放同时设置两个轴的 `Scale::percent(...)`，并保留中心 pivot 和布局占位。
滑块与开关使用 `thumb_style`，滑块与进度条使用 `progress_style`；
只设置颜色和所需内边距，保留原生滑钮的圆形半径。同一部件及状态的字段放在同一补丁中，
避免后一次部件样式替换先前的整块补丁。

键盘、滚动条和 Arc 等原生部件继续使用 `NativePart`。
保存反馈的 spinner 仍由原生工厂设置 Arc 调色板：当前声明式 Arc 颜色和宽度投影仅对
Arc 节点生效。该工厂返回 UI 持有的直接子对象，由协调器统一释放。

团子与开机动画实现新版 `CustomWidget`，使用 `custom(widget, ())`。
两者以共享 control 接收动态状态，`Props` 为单位类型；`apply_props()` 不推进时间，
帧节奏与动画时间只在 `tick()` 中更新。相同类型及 key 的协调保留已挂载实例，
控件与 backing buffer 存活到原生删除回调结束。创建失败路径自行释放尚未交给 UI 的对象。
从旧实现迁移时，将 `update(object, elapsed_ms)` 改为 `tick(object, elapsed_ms)`，
补齐 `Props`、带属性参数的 `create()` 与 `apply_props()`；项目不保留 0.6 兼容入口。

完整上游迁移说明见 [rs_lvgl_ui API 迁移](https://umbrella22.github.io/rs_lvgl_website/guide/ui-api-migration.html)。

## 控制台

设备 USB-C 连接 USB-OTG HS。固件在 `USB_HS` 上枚举 CDC-ACM，并安装唯一的
`log::Log` 实现，所有任务中的 `log::info!` / `log::warn!` 都发送到该端口。

```sh
# 只读监视，自动查找 USB CDC 端口。
espflash monitor --chip esp32s31

# macOS 上的运行时端口。
espflash monitor --chip esp32s31 --port /dev/cu.usbmodemmosaico_s31_r11
```

如果 `espflash monitor` 没有输出，可用 pyserial 等串口工具读取。
运行时端口只在固件运行期间存在，下载模式使用另一个端口名。

TS 构建器、SDK 与应用源码位于独立 EmbedTypescript 仓库。OS 只消费已构建的应用目录。接入流程见 [EmbedTS 接入](EMBEDTS.md)。
