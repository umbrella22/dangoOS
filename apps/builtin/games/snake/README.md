# 贪吃蛇自动演示

持续运行的自动寻路贪吃蛇。脚本自行选择方向和寻找食物，当前没有手动方向控制。

从设备应用列表打开，使用系统返回操作退出。应用 ID 为 `snake`，入口为
`scripts/main.ts`，需要显示模块。

参数放在 `launcher.json.args`，默认值即可运行。可以调整每帧间隔、运行时长、格子
大小、边界穿越和随机种子；颜色由脚本读取对应参数。`duration_ms=0` 表示持续运行。

ABI 3 内置版本随主镜像交付。构建和 USB 安装见 [应用总览](../../../README.md)。

游戏取自 `espressif/esp-claw-skills-lab` 的
`57969b1e5891b5ad68e3d2433f1e9dde3ab1fcc0`，MIT 许可证见 `LICENSE`。
