# Dino 小恐龙

点击屏幕起跳并避开仙人掌。游戏结束后再点一次重试。应用 ID 为 `dino`，启动台使用原有图标。

`launcher.json.args` 可控制运行时长、帧间隔、重力、初始速度、起跳速度和障碍间距。`preset`、`color`、`body_color` 和 `font_size` 控制外观。默认使用触摸，也可通过 `button` 选择逻辑按键（0 主键、1 次键、2 左、3 右）。缺少按键服务时回退触摸。

仓库包含 TypeScript 实现与对应的 ABI 4 映像。构建和安装见 [应用总览](../../../README.md)。
原始版本与提取文件哈希见 `SOURCE.json`。Apache-2.0 许可证见 `LICENSE`。
