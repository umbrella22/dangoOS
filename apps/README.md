# EmbedTS 应用

| 分类 | 应用 | ID |
| --- | --- | --- |
| `builtin/games` | 2048 | `2048` |
| `builtin/games` | Dino | `dino` |
| `builtin/games` | Flappy Bird | `flappy` |
| `builtin/games` | 贪吃蛇 | `snake` |
| `builtin/tools` | Photo | `photo` |

内置应用的 `launcher.json` 指向 `scripts/main.ts` 或 `scripts/main.tsx`（2048 和 Photo）。同目录提交的 ABI 4 `main.etapp` 同时进入主镜像、system 卷和独立应用包。更新源码后用 EmbedTS 0.6.0-dev.8 构建，并将新 `.etapp` 与源码一起提交。Cargo 可离线使用已提交的映像。构建单个应用时可直接使用 Rust CLI。

以下 `/path/to/sdk` 指向 [EmbedTS 0.6.0-dev.8 独立工具包](https://github.com/umbrella22/EmbedTypescript/releases/tag/embedts-v0.6.0-dev.8) 解压后的 `sdk/` 目录。也可以直接使用包内的同版 CLI，跳过下面的 Cargo 安装。批量构建会核对构建器、`@embedts/sdk` 版本与 ABI 4，也可使用 npm 包 `@embed-typescript/sdk@0.6.0-dev.8` 中的 `abi4/` 目录。固件构建不需要 npm。

```sh
cargo install embedts-builder --version '=0.6.0-dev.8' --locked
embedts app apps/builtin/games/snake --sdk /path/to/sdk --out target/snake
embedts push target/snake/snake --port RUNTIME_PORT --run
```

构建整套应用或核对仓库内映像时使用批量工具。逐字节比较使用相同的 Rust 目标工具链。

```sh
python3 tools/build_apps.py target/built-in-apps --sdk /path/to/sdk --offline --check
cargo run -p app-pack --offline -- check apps/builtin
cargo run -p app-pack --offline -- bundle apps/builtin/games/snake target/snake-bundle
cargo run -p app-pack --offline -- system apps/builtin target/system-release --size 2031616
python3 tools/device/console.py bundle-push target/snake-bundle --port RUNTIME_PORT
```

有效的同 ID `/data/apps/<id>` 应用优先。启动台在只有旧脚本、安装包格式不兼容或缺少下载版时使用主镜像内的应用。持久数据使用原目录 `/data/appdata/<id>`，Photo 沿用其中的 `photos/`。应用许可证和可用的 `SOURCE.json` 与源码一起维护，随独立应用包和安装包交付。

开发示例位于 [apps/examples](examples/README.md)。运行边界与升级流程见 [EmbedTS 接入](../firmware/os/EMBEDTS.md)。

## 产品扩展和离线核验

构建器通过 `apps/embedts.workspace.json` 引入 [`@dango/album`](extensions/album/package.json)，应用从 `@embedts/sdk` 使用标准能力。工作区只给出产品包路径，`--sdk` 仍显式选标准 SDK。单独复制 Photo 开发时也要复制扩展目录和工作区，或通过 `--workspace /path/to/dangoOS/apps` 指向它。可用 `npm pack --ignore-scripts ./apps/extensions/album` 单独打包类型；不把它放到设备文件系统里。

固件只依赖 crates.io 的 `embedts-device` 和 `embedts-ui-rslvgl`；首次运行 `cargo fetch --locked` 后，可用 `cargo fw --locked --offline` 构建。`compiled_apps.py` 检查这两个库的注册表来源和锁文件校验和，并拒绝编译器或解释器进入固件工作区。

```sh
python3 tools/check/compiled_apps.py
python3 tools/check/photo_host.py --sdk /path/to/sdk
```

第二条是可选的 Photo 宿主测试，使用解包后的 `@embedts/sdk` 0.6.0-dev.8，在临时 Cargo 工程中从 crates.io 解析构建器与运行时，无需 EmbedTypescript 仓库。首次下载测试依赖后可加 `--offline`。测试用合成触摸和内存回复验证预览、取消、确认、刷新与拒绝清理，不连接设备、不访问照片。不要为测试放宽应用 ID 校验或覆盖设备上的同名应用。
