# EmbedTS 应用

| 分类 | 应用 | ID |
| --- | --- | --- |
| `builtin/games` | 2048 | `2048` |
| `builtin/games` | Dino | `dino` |
| `builtin/games` | Flappy Bird | `flappy` |
| `builtin/games` | 贪吃蛇 | `snake` |
| `builtin/tools` | Photo | `photo` |

内置应用的 `launcher.json` 指向 `scripts/main.ts` 或 `scripts/main.tsx`（2048 和 Photo）。同目录提交的 ABI 4 `main.etapp` 同时进入主镜像、system 卷和独立应用包。更新源码后用 EmbedTS 0.5.0 构建，并将新 `.etapp` 与源码一起提交。Cargo 可离线使用已提交的映像。构建单个应用时可直接使用 Rust CLI。

```sh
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
