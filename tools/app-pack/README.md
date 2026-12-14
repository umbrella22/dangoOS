# app-pack

从 ABI 4 应用包创建新的 LittleFS system 镜像。工具使用指定目录下的已编译 `.etapp`、清单和资源。仓库内置应用的 `.ts` 清单自动转换为同路径的 `.etapp`，TypeScript 源文件留在源码树。输出目录必须尚不存在。

在仓库根目录执行：

```sh
cargo run -p app-pack --offline -- check apps/builtin
cargo run -p app-pack --offline -- skins resources/skins
# size 是设备分区表中的 system 分区字节数；当前布局为 496 个 4 KiB 块
cargo run -p app-pack --offline -- system apps/builtin target/system-release --size 2031616
cargo run -p app-pack --offline -- extract /absolute/system.bin /absolute/new-extraction
# 可独立传输的单个应用包、完整应用集和字体资源
cargo run -p app-pack --offline -- bundle apps/builtin/games/snake target/snake-bundle
cargo run -p app-pack --offline -- verify-bundle target/snake-bundle
cargo run -p app-pack --offline -- bundles apps/builtin target/application-bundles
cargo run -p app-pack --offline -- fonts target/ui-fonts
cargo test -p app-pack --offline
```

`system` 输出 `system.bin`、`file-tree-report.json` 和 `application-docs/<id>/`。
应用根目录的 README、LICENSE、SOURCE.json 作为主机交付资料保存，其余非隐藏
文件写入 `/apps/<id>/`。角色皮肤全部独立安装到 NAND，system 不包含 `/skins`。
固件内置一张狐狸团子虚影与问号，在缺少角色资源时显示。完整 UI 字体写入 `/ui/fonts-<SHA256>.bin`，
字体数据和 recovery 子集由同一份 MFNT 输入生成，固件只接受构建时固定的哈希。照片、存档、开发示例和设备探针不进入 system 分区。

工具重新只读挂载输出，逐项比较文件树，校验全部应用的注册、System 来源、ABI 及原生映像布局和图标解码。报告记录完整文件清单、大小、SHA-256、空闲块数和应用资料哈希。
相同应用输入及分区大小产生逐字节相同的镜像。分区容量不足时明确报出失败路径。

`extract` 读取既有 LittleFS 镜像，写入新的主机目录并核对文件字节；输入不被修改。
此命令用于检查镜像，不参与新 system 镜像的构建。

`skins` 校验公开的 NAND 团子资源目录：每套恰好包含 `fox.bin` 和 `skin.json`，
角色 ID、版本、画布、大小和 CRC 符合设备契约，全部图像可被设备解码器解析。
输出 JSON 清单包含每套资源的名称、版本、文件大小与 SHA-256，供发布打包器使用。
随包的 v4 资源（含 `default` 心月狐和 `gemini`）由发布包中的 USB 安装器写入 NAND，不加入 NOR 的 system 镜像。
`placeholder` 是内置虚影的保留 ID，不能用资源包覆盖。

应用正常运行的存储根为 `/data/appdata/<id>`；USB 下载更新写入 `/data/apps/<id>`，
有效的同 ID 下载版覆盖内置版本。删除下载版后恢复内置版本，清数据保留应用本体。
固件只按当前 ID 扫描文件系统，不执行旧应用 ID 或数据目录迁移。

镜像构建与设备写入分开执行。分区大小必须与目标设备的实际分区表一致；主机验证结果
不代表已完成设备上的升级、输入或显示验收。

`bundle` 输出 `payload/`、可选 `documentation/` 和 `bundle.json`。运行文件清单、字节数与
SHA-256 覆盖整个 payload；`verify-bundle` 重新验证真实 manifest、入口、图标和文件内容。
`bundles` 对正式应用集逐个执行同一导出流程。`fonts` 导出与当前固件匹配的完整 UI 字体包。
输出都是独立目录，可以直接压缩或随发布 ZIP 交付，不包含编译器或旧设备镜像。

```sh
python3 tools/device/console.py bundle-push target/snake-bundle --port RUNTIME_PORT
python3 tools/device/console.py fonts-push target/ui-fonts --port RUNTIME_PORT
```

应用上传使用现有 Data 应用暂存/提交协议。字体上传在设备端核对完整 SHA-256 和四份
MFNT 的表与像素边界，再按内容地址原子提交，重启时加载；不删除旧哈希资源。
应用包携带 S31 可执行的 `.etapp`。`check`、`bundle` 和 `system` 使用固件的清单与映像校验。
