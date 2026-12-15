# 原生 Canvas：一次提交有两个完成时刻

`display.ack` 表示应用已收到 UI 拷贝完成通知，`display.scan` 表示面板驱动的窗口上传已返回。两者共用原生应用的 `id`，而不是 `display.frame` 的全局计数器。前者允许应用重写自己的像素；后者可能失败，且不代表屏幕此刻已经发光。

## 采集与分析

```sh
cargo fw --features canvas-trace --locked --offline
python3 -m unittest discover -s tests/host -p test_display_probe.py
python3 tools/device/display_probe.py analyze run.log --output run.json
```

第一行只构建诊断版。按正常设备验证流程核对镜像后，在已运行该固件的板上启动一次全屏 Canvas 应用，例如 EmbedTS 的 `tests/integration/ui-host/pulse`。将本次运行的控制台输出单独保存为 `run.log`，从启动前开始，到 STOP 之后继续接收，等最后的 `display.scan`。后两行不接触串口。`canvas-trace` 不打开 UI 每轮日志；不要同时启用 `display-metrics`、时钟或低延迟实验做单变量对照。采集会扰动时序，最后应换回默认构建、用同一包复测。

`run.json` 里看 `canvas`，不是为 `display.frame` 设计的顶层 `frames` 计数。一个文件只放一轮连续会话，不跨重启拼接。**做性能比较前**，检查 ACK 数、上传数和应用预期数是否一致，单独报告 `unpaired`、`invalid_lines`、`ack_gaps`、失败、重试、FIFO 和同步策略。任务替换、空更新、取消、待机和日志丢失都可能产生未配对记录，不能单凭缺行认定驱动丢帧。重复 ID、时间顺序冲突会拒绝分析。相邻成功上传之间的失败保留在耗时内；ID 缺口截断区间，允许 32 位回绕。

| 字段 | 边界（除字节数外均为设备 µs） |
| --- | --- |
| `ack.q → take → copy → end` | 应用发布前 → UI 取到帧 → 已归还应用缓冲借用、即将发 ACK → 应用任务收到 ACK；不含 TS 恢复后的业务代码 |
| `scan.start → start + te → end` | 显示任务已处理恢复/合并 → 同步判断或等待结束 → 上传返回，先于后续亮度、截图、日志和租约释放 |
| `scan.sync` | `edge` 收到 TE 边沿，`timeout` 等待超时，`skip` 跳过等待；`te` 包含少量判断成本 |
| `scan.spi` / `bytes` | 驱动统计的窗口传输耗时与像素提交字节；传输可能与下一块打包重叠，不与 `upload_us` 相加。不是逻辑分析仪测量 |
| `stages.after_upload_us` | 仅当前一帧成功且 `本帧 q ≤ 前帧 scan.end ≤ 本帧 take`，计算 `take − 前帧 scan.end`；包含释放前收尾、调度和 UI 循环，不是纯调度耗时 |
| `slow_acks` | 相邻原生 ACK 相差严格大于 40,000 µs，保留本帧 ACK 和前帧上传；应用 `nowMs()` 的毫秒取整和测点不同 |

## 为什么只唤醒局部帧

全量覆盖可写空闲备用槽；局部更新需要最新完整底图。[UI](../../firmware/os/src/shell/runtime/mod.rs) 仅在前台独占 Canvas、有局部帧排队且不在转场时，让 [影子缓冲租约](../../firmware/os/src/services/display/lvgl_port.rs) 的释放信号提前结束空闲期。信号不授予写权限，唤醒要重查两槽；原有 5 ms 空闲期限仍生效。停止、输入、导航和绘图继续走主循环。没有在 DMA 中断中绘图，没有关闭 TE，也没有新增一张帧缓冲。

2026-12-15 同一块 S31、同一份 Pulse 包，`045c1bc` 和 `0592290` 分别开启 `canvas-trace`，每种策略各 4 轮 × 192 帧。局部重绘每组汇合 764 个轮内间隔，不跨轮相减。`after_upload_us` P95 从 5,584 降到 1,731，ACK 间隔 P95 从 19,616 降到 17,043，上传完成间隔 P95 从 17,206 降到 16,791。两版各两次局部 ACK 超过 40 ms，都在第 1 → 2 帧。全绘对照的 ACK 间隔 P95 从 34,376 到 37,533，上传完成间隔 P95 从 33,787 到 33,840；不能据此宣称全绘加速。3,072 对记录均无上传失败、重试、FIFO 错误或 TE 超时。没有进行物理触控、总线波形或光学验收。
