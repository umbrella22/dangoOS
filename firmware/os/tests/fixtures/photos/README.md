# Photo 图像测试样本

这些合成图案由独立验收流程使用 Pillow 生成。`orientation.jpg` 用于检查 JPEG 解码和缩放，`alpha.png` 覆盖透明像素，`orientation-rgb565.bin` 包含 LVGL 9 的 12 字节头部和小端 RGB565 像素。回归同时检查截断图像。

```sh
cargo test -p os --offline apps::ts::photos
```
