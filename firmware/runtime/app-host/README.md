# app-host

dangoOS 应用共享的数据契约、栅格绘制、字体与图像编解码。该 crate 使用 `no_std + alloc`，
独立于应用运行时、LVGL 和设备 HAL。

`RawAllocator`、硬件与服务快照、堆指标和 UI 请求/回执供固件宿主使用。
JPEG 使用 TJpgDec 与 stb。`graphics` feature 构建栅格绘制、位图、内置字体、DFN1 与 PNG 内核。
原生应用的 framebuffer 配额由 OS 的 `apps::ts::graphics` 管理。

```sh
cargo test -p app-host --features graphics
```
