# dangoOS

住在 ESP-Mosaico 里的桌面小伙伴。

团子会对轻点、抚摸、晃动和周围环境作出反应，也会用表情告诉你正在充电、连接网络或播放音乐。从底部上滑打开应用，再次上滑回到团子；从左边缘右滑返回上一级。

[下载固件](https://github.com/umbrella22/dangoOS/releases) · [内置应用](apps/README.md) · [安装与发布](tools/release/README.md) · [更新日志](CHANGELOG.md)

## 五个团子，随时切换

| 鸣潮 · 心月狐团子 | 玄灵 · 月蚀 | 玄灵 · 常态 | GLM拟人团子 | Gemini 团子 |
| :---: | :---: | :---: | :---: | :---: |
| <img src="docs/media/screenshots/default.png" width="210" alt="鸣潮 · 心月狐团子主页"> | <img src="docs/media/screenshots/eclipse.png" width="210" alt="玄灵 · 月蚀主页"> | <img src="docs/media/screenshots/normal.png" width="210" alt="玄灵 · 常态主页"> | <img src="docs/media/screenshots/black-blue.png" width="210" alt="GLM拟人团子主页"> | <img src="docs/media/screenshots/gemini.png" width="210" alt="Gemini 团子主页"> |

在 **设置 → 更换团子** 中选择喜欢的形象。设置首页会显示当前团子的名字，选中项以橙色边框和对勾标记；切换时显示加载动画，重启后保留选择。

每个团子拥有独立的配色和表情资源，覆盖日常情绪、Wi-Fi、蓝牙和音乐播放等状态。轻点会回应，连续点按会生气，安静下来也会慢慢恢复自己的节奏。

## 角色来源与图像制作

| 团子 | 角色来源与版权归属 |
| --- | --- |
| **鸣潮 · 心月狐团子** | 角色版权归 **广州库洛科技有限公司** 所有。 |
| **GLM拟人团子**（固件内显示为「智谱团子」） | 角色版权归 bilibili UP 主 **[ZipZipPipe](https://space.bilibili.com/4168597)** 所有。 |
| **玄灵 · 月蚀 / 玄灵 · 常态** | **玄灵**为本项目自创角色，月蚀与常态是该角色的两种形态。 |
| **Gemini 团子**（哈吉米） | 根据提供的形象参考制作，保留蓝紫发色、红金异瞳、星饰和猫猫嘴。 |

团子原稿与表情素材使用 GPT-Image 2.5 / 2.6 家族模型和 PhotoCraft 制作，最终以各自的 RGB565 调色板打包。

## 不止陪伴

|                                应用启动器                                 |                                   2048                                    |
| :-----------------------------------------------------------------------: | :-----------------------------------------------------------------------: |
| <img src="docs/media/screenshots/launcher.png" width="360" alt="dangoOS 应用启动器"> | <img src="docs/media/screenshots/2048.png" width="360" alt="内置 2048 游戏运行画面"> |

- **随手玩一局**：内置 2048、Dino 和 Flappy Bird 支持触摸操作，Snake 提供自动演示。
- **记录和查看**：连接左侧相机模块拍照，在 Photo 相册中浏览和删除照片。
- **看看周围**：传感器页面显示姿态、磁场和环境信息，计时器处理日常倒计时。
- **EEG 回放**默认从 NAND 解码 ADS1299 格式的录音，显示双通道 Sigma 包络、Fp1 频带功率和板上延迟。[回放操作与实测](tools/eeg-replay-check/README.md)
- **听点音乐**：开启经典蓝牙后连接 `ESP-Mosaico Audio`，通过板载扬声器播放手机或电脑的音频。
- **独立应用**：EmbedTS 应用可通过 USB 单独安装和更新，照片与存档保存在设备中。

## 和团子说话

连上 Wi-Fi 后，在语音页点「开始录音」，说完点「结束并发送」。一次最多录 60 秒。团子会在转写和思考后，用板载喇叭播出回复。USB 控制台的 `voice-read` 可以读取本轮回复文字。

设备直连语音需要单独配置 DeepSeek。将下面的 JSON 保存在仓库外的本机文件中，将两个占位符换成自己的 API key 和可用于 Responses 的模型名，再通过 USB 写入设备。

```json
{
  "schema": 1,
  "chat": {
    "url": "https://api.deepseek.com/v1/responses",
    "api_key": "YOUR_KEY",
    "model": "YOUR_MODEL"
  }
}
```

```sh
python3 tools/device/console.py voice-config-push /path/to/private-voice.json --port RUNTIME_PORT
python3 tools/device/console.py voice-status --port RUNTIME_PORT
```

`configured=1` 表示设备已读取有效配置。从 v0.7.0 起，录音转写、模型回复和语音合成共用 `chat.api_key`。原来使用其他服务地址的设备需要更新 `chat` 配置，旧的 `asr` 段会被忽略。密钥随配置保存在设备的 NAND 中，发布镜像和安装包不附带密钥。

## 设置就在手边

|                                     设置首页                                      |                                       团子选择                                        |
| :-------------------------------------------------------------------------------: | :-----------------------------------------------------------------------------------: |
| <img src="docs/media/screenshots/settings.png" width="360" alt="显示当前团子名称的设置首页"> | <img src="docs/media/screenshots/characters.png" width="360" alt="带橙色选中边框的团子选择页面"> |

亮度、音量、灯光、震动、Wi-Fi、蓝牙、相机和存储集中在原生设置里。偏好自动保存，保存过程中显示转圈，完成后显示绿色对勾。连接 2.4 GHz WPA2 Wi-Fi 后，可以在 **设置 → 系统更新** 中检查并安装新固件。

在 **设置 → 声音** 中，「音量」控制日常播放，「音量上限」设定音量达到 100% 时的 DAC 增益，可从 −60 dB 拖到 0 dB。首次设置和从旧版本升级时默认沿用 −15 dB。调节即时生效，重启后保留。例如，上限为 0 dB 时，70% 音量对应 −18 dB，80% 对应 −12 dB。

主页和设置由主机上的 LVGL 界面渲染，硬件状态使用演示数据。2048 图为迁移前的游戏截图。

## 安装到设备

支持 **ESP-Mosaico V1.2 / ESP32-S31**，配备 480 × 480 AMOLED 触摸屏、16 MiB NOR 与 128 MiB NAND。左槽相机等功能需要对应扩展模块。

[dangoOS v0.11.0](tools/release/notes/v0.11.0.md) 使用独立 Recovery 与 `S31ONE03` 布局。**跨代升级使用匹配的 full ZIP**，同时安装 v4 团子和字体；旧应用需用[当前配套的 EmbedTS 工具链](apps/README.md)重编为 ABI 4。`main` 用于同代固件更新。安装前核对 `SHA256SUMS`，并备份需要保留的 NOR 内容。

| 安装包       | 用途                                                                                 |
| ------------ | ------------------------------------------------------------------------------------ |
| `*-full.zip` | 首次安装、恢复或更新系统资源。包含完整系统镜像、配套的 NAND 团子、应用与字体包和安装工具。 |
| `*-main.zip` | 采用 `S31ONE03` 的设备通过独立 Recovery 更新主应用。包含独立资源和 USB 工具。 |
| `*-main.bin` | 采用 `S31ONE03` 的设备通过 Recovery 安装 EmbedTS ABI 4 固件。USB 命令见 ZIP 内的 `INSTALL.md`。 |

首次安装：按住 BOOT，短按 RESET，再松开 BOOT，进入下载模式。在解压目录执行：

```sh
python3 -m pip install -r requirements.txt
python3 install.py --flash-port ROM_PORT --port RUNTIME_PORT
```

将 `ROM_PORT` 换成下载模式端口，将 `RUNTIME_PORT` 换成启动后的 USB 端口，例如 `/dev/cu.usbmodem…`、`/dev/ttyACM0` 或 `COM3`。安装器会依次刷入系统、等待启动、安装配套团子与匹配字体。全量刷写覆盖 NOR 系统内容，独立 NAND 中的照片、存档和偏好保留。全新 NAND 需要显式初始化，具体参数见包内 `INSTALL.md`。

已经运行 ABI 4 固件的 `S31ONE03` 设备可以使用设置中的无线更新。无线更新保留现有团子资源；需要同步新版团子时，在任一发布 ZIP 的解压目录执行：

```sh
python3 install.py --port RUNTIME_PORT
```

安装器会校验并更新随包提供的团子与匹配字体，保留当前团子选择和其他用户文件。当前固件只读取 v4 团子包。仅刷主镜像不会更新 NAND 上的旧包；资源缺失或不兼容时显示内置的[狐狸团子虚影与问号](docs/media/screenshots/placeholder.png)。首次从 system 默认心月狐迁移时，补装 `default` 资源包即可恢复原角色。USB 固件升级步骤同样见包内 `INSTALL.md`。

## 源码与构建

dangoOS 使用 Rust、LVGL 和 S31 EmbedTS 应用加载器。应用代码、界面与资源可以独立维护。

| 目录                                             | 内容                           |
| ------------------------------------------------ | ------------------------------ |
| [firmware/boot](firmware/boot/) | 引导程序、Recovery 与启动契约 |
| [firmware/platform/s31](firmware/platform/s31/) | S31 板级支持 |
| [firmware/os](firmware/os)                          | 系统、驱动、团子交互与原生界面 |
| [firmware/runtime/app-host](firmware/runtime/app-host/README.md) | 应用宿主的数据契约与图像编解码 |
| [firmware/storage](firmware/storage)                          | 文件系统与 NAND 存储           |
| [apps](apps/README.md) | `builtin/` 内置应用与 `examples/` 开发示例 |
| [resources](resources/README.md)                  | 可分发团子皮肤 |
| [tools](tools/README.md) | 检查、设备、素材和应用打包工具 |
| [tools/release](tools/release/README.md)     | 固件打包、校验与发布工具       |

构建需要 `rust-toolchain.toml` 指定的 Rust、Espressif RISC-V GCC / newlib 和主机 libclang。其他机器需用环境变量覆盖 [工具链配置](.cargo/config.toml) 中的本机路径；Linux CI 的固定版本与安装过程见 [Firmware 工作流](.github/workflows/firmware.yml)。

```sh
cargo fetch --locked
./tools/check.sh
cargo recovery --locked --offline
python3 tools/release/build_bootloader.py --idf /path/to/pinned/esp-idf \
  --tools /path/to/idf-tools --build target/bootloader
python3 tools/release/package.py build --out target/release-local \
  --bootloader target/bootloader/bootloader/bootloader.bin --allow-dirty
```

显示使用 40 MHz 四线 QSPI，默认 RGB565，原生页面按变化区域刷新。`display-rgb888` 提供局部控件保留 24 位颜色的候选构建，`display-low-latency` 单独控制小区域的 TE 等待实验；两者均需按设备对照结果验收。实现、帧间隔、输入延迟口径与验证边界见[显示管线](firmware/os/DISPLAY_PIPELINE.md)。

v0.7.0 按录音时长分配语音内存，分块播放 WAV 和保存相机 JPEG，并调整 Wi-Fi 与经典蓝牙同时工作时的片内内存使用。两轮 S31 外放长句的测量条件和结果见 [v0.7.0 发布说明](tools/release/notes/v0.7.0.md)。

团子行为由固件内的 Rust 运行时提供。`cargo fw` 构建 EmbedTS ABI 4 固件。五个内置应用随主镜像交付，保留原应用 ID 和数据目录。

[EmbedTypescript](https://github.com/umbrella22/EmbedTypescript) 维护 Rust 构建器、SDK 和更多 TypeScript 应用。构建器生成 **EmbedTS Application（`.etapp`）**，可经 USB 更新和运行。构建、格式与兼容性见 [EmbedTS 接入](firmware/os/EMBEDTS.md)。

固件和 `cargo sim-display` 通过 crates.io 使用 `embedts-device` 与 `embedts-ui-rslvgl`，版本及校验和由 `Cargo.lock` 固定。首次运行 `cargo fetch --locked` 后可离线编译，无需检出 EmbedTypescript、安装 TS 构建器或准备 SDK。仅重新编译 TS 应用时需要[构建器和 SDK](apps/README.md)。

私有制作资料保存在本地 `design/`，由 Git 忽略。公开界面图片位于 `docs/media/screenshots/`；其他本地 `docs/` 资料继续忽略。已有 `target/` 构建记录和发布说明中的旧路径反映记录生成时的目录。
