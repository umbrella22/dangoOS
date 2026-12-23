# EmbedTS 原生应用

S31 的前台应用使用 **EmbedTS Application（`.etapp`）ABI 4**。`cargo fw` 构建加载器和宿主服务，并链接五个内置应用。团子行为由固件内的 Rust 运行时执行。

```mermaid
flowchart LR
  TS[TypeScript 与 SDK] --> Builder[embedts 生成 Rust 并交叉编译]
  Builder --> App[部署清单与 .etapp]
  App --> USB[USB 安装到 /data/apps]
  App --> Factory[主镜像内置应用]
  App --> System[app-pack 生成 system 镜像]
  USB --> Registry[应用注册表]
  Factory --> Registry
  System --> Registry
  Registry --> Loader[校验并映射至 PSRAM]
  Loader --> Host[显示、输入、计时与存储]
```

## 构建和安装

`cargo fw` 使用锁定的 crates.io 宿主库和已提交的 `.etapp`，不读取编译器或 SDK。重新编译应用时才需要 EmbedTS 0.6.0-dev.5 构建器和[解包后的同版 SDK](../../apps/README.md)。`doctor` 检查 S31 Rust 目标库。应用目录包含带 TypeScript 入口的 `launcher.json`，输出目录由构建器创建。

```sh
cargo install embedts-builder --version '=0.6.0-dev.5' --locked
embedts doctor --target s31
embedts app apps/builtin/games/snake --sdk /path/to/sdk --out target/snake
embedts push target/snake/snake --port RUNTIME_PORT --run
```

USB 安装在暂存区校验清单与载荷，再将旧目录移到 `.previous/<id>`，最后改名发布 `/data/apps/<id>`。启动时目标缺失则恢复备份，已发布则清理备份。安装恢复不触碰存档目录。替换正在运行的应用时，前一实例先完成已提交的文件操作，再释放应用状态与显示占用。应用 ID 同时决定持久数据目录 `/data/appdata/<id>`。

## 设备升级

S31ONE03 的 Recovery 只更新主镜像和启动记录。启动台优先使用有效的 Data 版本，随后使用内置版本，再扫描 system 中其余有效的原生应用。内置应用因此可以在只更新主镜像后运行。旧 Lua 包及存档保留在原处。旧 EmbedTS 格式需重新构建为 ABI 4，使用原 ID 可以继续读取应用数据。

首次安装用 full ZIP 建立分区和 Recovery。通过 Recovery 更新时使用 `*-main.bin`，按同一发布的 `SHA256SUMS` 校验。跨代使用配套 full ZIP 和安装工具；新清单仅发布 `images.main` 和 `images.full`，`application.abi` 为 4。

## 执行边界

`.etapp` 包含位置无关代码、BSS 长度和相对重定位表。加载器校验 ABI、映像布局、入口和重定位后从 PSRAM 调用 START、POLL 和 STOP。应用在计时器、提交像素帧和宿主服务请求处让出执行。S31 原生应用以固件权限运行，部署使用与固件同等受信的来源。

声明式 View 通过二进制协议交给 LVGL 线程，由 `embedts-ui-rslvgl` 处理挂载、更新和输入回执。触摸、运动、逻辑按键、电池、短音和反馈使用二进制 `request_device` 入口；文件服务和启动参数使用 JSON。存储路径默认位于本应用数据目录，`asset:` 只读访问文件系统应用包。重命名的源和目标均禁止绝对路径和 `..` 目录段。此约束仅适用于文件服务，不构成原生代码沙箱。Photo 通过独立的 `@dango/album` 扩展使用 JSON 操作。`capabilities::album_access` 在服务声明与实际分发时共同校验 `photo` 身份，路径仍由 `photos.rs` 校验。Photo 的图像解码由服务任务执行，输出缩放到当前画布请求的区域。

`embedts-device` 提供 ABI、设备服务与 View 协议。宿主与 LVGL 适配器共用同一版本，不启用编译器的 `codegen` 特性。[板级适配器](src/apps/ts/peripherals.rs) 是设备能力清单和驱动映射的入口，安装检查和运行时共用同一份服务名。S31 将主/次键映射到 AI/BOOT，左右键映射到当前扩展板；应用不得传 GPIO。`input.button`、`power.battery`、`output.tone` 和 `output.feedback` 都是 v1 服务，取代以前的 JSON 操作。`sensor.motion` 和 `input.wait` 保留原有格式。能力代表驱动接口，实际采样还要检查有效位；短音和反馈返回请求是否被接受。

`./tools/check.sh` 覆盖原生映像、存储、USB 提交、启动台回退和 system 交付。`tools/check/engines.sh` 验证固件依赖与链接符号。S31 启动时用同一加载器映射一段原生代码，并检查其执行结果。`boot-status` 的 `vm=1` 表示此项自检成功。
