# 开发示例

| 目录 | 用途 |
| --- | --- |
| `hello` | 使用画布、计时与文本存储保存启动次数 |
| `hardware` | 显示加速度、陀螺仪、磁力计、电池和按键快照 |

示例编译为独立 ABI 4 设备应用。硬件探针按 `optional` 协商运动、电池、按键与反馈服务，未提供或无有效样本时显示 `--`。默认只读，`args.outputs=true` 在启动时演示灯光和触觉反馈。

```sh
embedts app apps/examples/hello --sdk /path/to/sdk --out target/hello --port RUNTIME_PORT --run
embedts app apps/examples/hardware --sdk /path/to/sdk --out target/hardware --port RUNTIME_PORT --run
```

应用构建和设备格式见 [EmbedTS 接入](../../firmware/os/EMBEDTS.md)。
