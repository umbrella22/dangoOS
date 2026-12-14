# 工程资源

| 目录 | 内容 | 使用入口 |
| --- | --- | --- |
| [skins](skins) | 五套可分发团子的 BIN、元数据与版本 | `tools/check.sh`、固件发布打包、主页预览 |
| [screenshots](../docs/media/screenshots/) | README 使用的界面展示图片 | `tools/assets/screenshots.py` 生成 |

`skins` 是设备安装输入。发布打包器将其写入 ZIP 的 `dango-skin/`，安装到 NAND；仓库路径与 ZIP 内目录各自遵守对应工具的契约。

当前固件只接受 v4 团子包，每套包含 25 个常规表情、独立手耳与动作表情图层。仅更新主镜像不会更新 NAND；旧皮肤无法加载时保留已选 ID，显示内置虚影，补装同 ID 的 v4 包即可。格式和动作预览见[团子姿态与滑落](../firmware/os/COMPANION_BALANCE.md)。

- `default`、`eclipse`、`normal`、`black-blue`：`2026-11-11-image26-crawl`，原有 v4 资源不变。本地原稿在 `design/companion-image26/`；重打包入口为 `tools/assets/pack_image26_skins.py`，惊慌补丁入口为 `tools/assets/refine_startled_faces.py`。
- `gemini`：`2026-12-14-gemini-v4-iris.2`。使用 `gpt-image-2.6-sunburst` 和 PhotoCraft 精修，沿用原稿猫猫嘴，眨眼、视线、说话和眩晕使用局部图层。本地原稿和打包脚本在 `design/gemini-dango/iris-v4/`。

用 `cargo run -p os --example expression_preview -- resources/skins target/poses --stills` 导出全部角色的表情，在 `--stills` 前插入 `gemini` 可单独预览。`cargo run -p app-pack -- skins resources/skins` 校验安装目录并列出版本、尺寸和哈希。

私有原图、字体源文件和生成提示词保存在本地 `design/`。固件内嵌的最小资源位于 `firmware/os/src/assets/`，两者分别管理。
