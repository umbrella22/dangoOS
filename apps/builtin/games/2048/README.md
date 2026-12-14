# 2048

通过滑动合并相同数字的方块并累积得分。界面显示当前分数和最高分；无可用移动时
可以重新开始。从设备应用列表打开，使用系统返回操作退出。

应用 ID 为 `2048`，入口为 `scripts/main.tsx`，需要触摸显示。画布提交滑动动画，音频通道空闲时播放短音效。

参数放在 `launcher.json.args`，默认值即可运行。`target_size` 调整棋盘大小；
`run_time_ms` 指定运行毫秒数，`0` 表示持续运行。

ABI 4 内置版本随主镜像交付。构建和 USB 安装见 [应用总览](../../../README.md)。

游戏取自 `espressif/esp-claw-skills-lab` 的
`57969b1e5891b5ad68e3d2433f1e9dde3ab1fcc0`，MIT 许可证见 `LICENSE`。
