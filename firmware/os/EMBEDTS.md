# EmbedTS 原生应用

`cargo fw-ts` 为 S31 启用 `ts-native-app`，运行 **EmbedTS Application（`.etapp`）**。固件构建只编译本仓库的加载器和宿主服务。默认的 `cargo fw` 选择 `lua-engine`。两个前台运行时配置互斥。团子行为由固件内的 Rust 运行时执行。

```mermaid
flowchart LR
  TS[TypeScript 与 SDK] --> Builder[embedts 生成 Rust 并交叉编译]
  Builder --> App[launcher.json 与 .etapp]
  App --> USB[USB 安装到 /data/apps]
  App --> System[app-pack 生成 system 镜像]
  USB --> Registry[应用注册表]
  System --> Registry
  Registry --> Loader[校验并映射至 PSRAM]
  Loader --> Host[显示、LVGL、计时与文本存储]
```

## 构建和安装

在应用源码目录运行 EmbedTypescript 的原生命令。S31 Rust 工具链可通过 `doctor` 检查缺失的目标库。

```sh
embedts doctor --target s31
embedts app . --out dist --port PORT --run
embedts push dist/APP_ID --port PORT --run
```

`embedts app` 在 `dist/APP_ID/` 写入启动清单和原生入口。USB 上传先暂存文件，校验启动清单与原生载荷后再替换 `/data/apps/APP_ID`。同 ID 更新使前台应用重新启动。持久数据目录为 `/data/appdata/APP_ID`。

系统镜像使用与固件一致的运行时配置：

```sh
cargo run -p app-pack --no-default-features --features ts-native-app -- \
  system INPUT OUTPUT --size 2031616
```

## 应用格式和执行

`.etapp` 与旧 `.s31app` 共用 S31 ABI 2，包含位置无关的可执行映像、BSS 长度和相对重定位表。加载器验证映像布局、入口和重定位后，从 PSRAM 调用 START、POLL 和 STOP。应用在计时器、显示提交和服务请求处让出执行。替换应用时，前一实例先完成已提交的文件操作，释放状态和显示占用。

S31 原生应用拥有固件权限。ABI 校验用于兼容性和映像布局，安装来源需与固件具备同等信任。

旧 `.etb` 应用需要从 TypeScript 源码重新编译。沿用原应用 ID 安装时继续使用原有应用数据目录。

## 验证

`./tools/check/engines.sh` 测试原生格式、存储、USB 提交和系统镜像打包，检查互斥 feature，并分别核对两种固件的依赖和符号。S31 启动自检通过同一加载器映射一段原生代码并检查其返回值。设备上的 `boot-status` 继续使用 `vm=1` 表示所选前台运行时已通过自检。
