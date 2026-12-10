# Photo

应用 ID 为 `photo`，沿用 `/data/appdata/photo/photos`。相机拍摄和 USB 导入写到同一目录。旧照片和已创建的子目录可直接读取。

缩略图按三列、每页九张显示，上下滑动或按页尾按钮翻页。点击缩略图进入预览，左右滑动或按 Prev / Next 切图，删除前需要确认。读取 JPG、JPEG、PNG 和 LVGL v9 非压缩 RGB565 BIN。单张损坏文件显示加载失败。

```sh
cargo test -p os --offline apps::ts::photos
python3 tools/device/console.py photo-push /absolute/image.jpg --run
```

原始版本和文件哈希记录在 `SOURCE.json`，Apache-2.0 许可证随应用保留。`assets/icon.svg` 是同目录 JPEG 图标的原稿。
