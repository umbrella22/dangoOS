# ESP-Mosaico S31 脑电回放

从启动器打开 **EEG**。默认固件选择 NAND 和 Preload，需先上传录音。仅 `cargo fw --features eeg-demo` 实验构建内嵌第 9 段的前 20 s 并默认选择 NOR。480×480 页面显示 Fp1、Fp2 的 Sigma RMS 曲线、Fp1 的五频带功率和当前设备上的延迟。点顶栏可切换播放模式或暂停；实验构建还可切换 NOR／NAND。页内返回键和左缘右滑均回到启动器。每轮播完短暂停留后从头开始。退出会取消回放，本次开机再次打开时沿用上次选择的来源和模式。

```mermaid
flowchart LR
    CSV[连续段 CSV] --> Pack[Rust 打包器]
    Pack --> NOR[内置短片]
    Pack --> NAND[NAND 录音]
    NOR --> Reader[4 KiB 块与帧拼接]
    NAND --> Reader
    Reader --> Decode[27 B ADS1299 解码]
    SPI[后续 DRDY 与 SPI 收帧] -.-> Decode
    Decode --> Sigma[双向 Sigma 与双通道 RMS]
    Decode --> Power[Fp1 Welch 功率]
    Sigma --> Snapshot[带窗口编号的快照]
    Power --> Snapshot
    Snapshot --> LCD[LVGL 绘制与面板上传]
```

设备的解码、滤波、RMS、阈值判定和功率计算均由 Rust 执行。打包器与设备共用 `no_std` 库。选择 **Preload** 可提前读入右侧样本并按 1× 节奏绘图。**Paced** 以对齐到同一起点的 2 ms 截止时间逐帧放行，收到足够上下文后按 200 ms 节奏展示。**Fast** 连续读解并为每页发布最后一份画面，所有完整窗口仍计入结果。三种模式使用同一套算法。[DSP 内核](../../firmware/eeg-dsp/src/lib.rs) · [回放任务](../../firmware/os/src/services/eeg/device.rs) · [原生页面](../../firmware/os/src/shell/pages/eeg/mod.rs)

## 固定的 Sigma 口径

| 对照路径 | 输入、时间与输出 |
| --- | --- |
| BrainScanner 1.0.29 | `src/lib/eegPdf.ts`（提交 `7b88563`）在连续段内取 9 s 页，向两侧各取最多 3 s 上下文。500 SPS 输入每 5 点求均值，再合成两路平均轨。去均值后对两节 11–16 Hz SOS 先正向再反向，各节零初始状态，递推保留 `f64`，节间输出舍入为 `f32`。桌面按段 UTC 时间映射到 100 Hz 网格，报告中央页 Sigma 轨和整页 RMS。 |
| S31 双通道曲线 | Fp1、Fp2 各自按相同 SOS 处理，只取中央页。以文件第一个样本为起点，每路每 20 个 100 Hz 样本算一次 RMS，窗长和步长均为 200 ms。时间戳为窗末，文件尾的零头不产生窗口。此窗长、步长与对齐是小屏实现约定，原 HTML 给出了显示序列和播放节拍。 |
| SPINDLE 指示 | **未舍入的 Fp1 窗 RMS ≥ 19.0 µV** 即点亮。Fp2 独立显示。界面的显示舍入、功率、两路相关性均不参与比较。计数单位为阈值阳性窗，相邻窗口可来自同一次波形活动。 |

原型的点灯条件在 `design/eeg-sigma-320x320-preview.html`。桌面同一页（第 9 段 +10 至 +19 s）双向合成轨 RMS 为 10.9641 µV，改为单向时为 12.4737 µV。该页 Fp1 阳性窗由 1 个变成 3 个。双向滤波之后，每个窗口做一次 RMS。电极通道先合成再滤波会消去反相信号，因此双通道画面分别计算。[滤波与阈值](../../firmware/eeg-dsp/src/sigma.rs) · [页边界与频带更新](../../firmware/eeg-dsp/src/page.rs) · [冻结的桌面指纹](src/bin/replay/desktop.rs)

**频带。** Fp1 另走 101 抽头 Kaiser 抗混叠 FIR、5:1 抽取、100 Hz 网格。每个 2 s 对称 Hann 窗去均值，按 0.5 Hz 间隔用 Goertzel 算所需 DFT 频点，按 `ENB=1.5` 做方差标定。每 1 s 更新，首次使用一个完整窗，随后平均最近两个窗。页面为 δ 0.5–4、θ 4–8、α 8–13、σ 11–16、β 13–30 Hz，单位 µV²，共用频点包括端点。功率回归覆盖 20 µV 峰值的 10 Hz 正弦（α 约 200 µV²）和 80 Hz 混叠抑制。sidecar 的离线陷波、宽带预处理及伪迹／K 波规则属于单独的质量分析链。当前回放展示文件中全部样本，包括原导出中的伪迹。[功率实现](../../firmware/eeg-dsp/src/power.rs) · [数值测试](../../firmware/eeg-dsp/src/page.rs)

## Flash 文件与 ADS1299

v1 文件由 64 B 小端文件头和连续的 27 B DOUT 帧组成。8 通道 ADS1299 的线上帧为 24 位状态字，随后 CH1 至 CH8 各有一个 24 位大端二补码。状态前缀是 `1100`，其余位依次编码正负导联脱落标志和 GPIO。模拟文件将这些状态位置零，CH1／CH2 对应 Fp1／Fp2，CH3–CH8 保留原位并填零。SPI 接收端以 DRDY 对齐整帧，载荷中也可能出现状态前缀。线格式见 TI《ADS1299-x》SBAS499C §9.4.4.2、§9.5.1。[帧编解码与跨块拼接](../../firmware/eeg-dsp/src/ads1299.rs)

录音固定为 500 SPS、VREF 4.5 V、增益 24，LSB 为 0.02235174179 µV。打包器对源 µV 取最近码、饱和到 24 位有符号范围并报告削顶计数。文件头包含标定、通道映射、段号、源段及裁片帧数、段内首帧、源段 UTC 起止时间和头／载荷 CRC32。每个文件有一个连续时间段，裁片两端即其上下文边界。第 9 段 260,650 帧按 500 SPS 播放为 521.300 s，导出的 UTC 首末跨度为 520.464279 s。板端横轴按样本数计时。[文件协议](../../firmware/eeg-dsp/src/recording.rs) · [CSV 导入](src/bin/replay/source.rs)

- 默认仅使用 NAND。显式开启 `eeg-demo` 需自行提供本地 `resources/eeg/seg9-first20s.eeg`，会将 270,064 B 的 20 s 文件编入 NOR。
- NAND 发布位置为 `/data/eeg/replay.eeg`。USB 先写临时文件，校验传输 CRC、文件头、长度和载荷 CRC 后原子替换。回放保留同一个已打开的描述符，开播前验完整性，再读出计算。4 KiB 双缓冲允许帧横跨块边界。
- DSP 内存随页长有界。单个满上下文页可保留 7,500 个双通道 `f32` 帧（60,000 B）。还需计入下一页的重叠、已排队的页、100 Hz 工作区、频谱和 UI。页缓冲在堆上分配，设备的通用分配优先 PSRAM。[存储读取](../../firmware/os/src/services/eeg/storage.rs) · [页收集器](../../firmware/eeg-dsp/src/page.rs)

## 构建与使用

以下命令从仓库根目录执行。独立打包器的 `pack` 最后两个可选参数是段内首帧和收录帧数。例如 `0 10000` 对应 20 s。完整参考段的 `verify` 还会检查桌面及固件窗口的冻结指纹。提供最后一个输出路径会生成两路包络 SVG。

```sh
manifest=tools/eeg-replay-check/Cargo.toml
export_dir=/path/to/local/export
out=target/eeg-replay
mkdir -p "$out"
cargo test --locked -p eeg-dsp -p os
cargo test --locked -p os --features ui-validation --test ui_reliability
cargo test --locked --release --manifest-path "$manifest"
cargo build --locked --release -p eeg-dsp --target riscv32imafc-unknown-none-elf
cargo run --locked --release --manifest-path "$manifest" -- pack "$export_dir" 9 "$out/seg9.eeg"
cargo run --locked --release --manifest-path "$manifest" -- verify "$export_dir" "$out/seg9.eeg" "$out/seg9-sigma.svg"
cargo run --locked -p os --example screenshots -- "$out/simulator"
cargo fw --locked
python3 tools/check/resource_budget.py --output "$out/daily-budget.json"
```

在设备控制台所在的主机上，`port` 取主固件的文本 CDC。上传工具用 Python 和 pyserial 传输文件。设备计算和主机数值验证使用 Rust。安装主固件用此板的 S31ONE03 独立 Recovery。[设备安装说明](../../tools/release/README.md)

```sh
port=/dev/cu.usbmodemmosaico_s31_r11
python3 tools/device/console.py eeg-push target/eeg-replay/seg9.eeg --port "$port"
python3 tools/device/console.py eeg-open --source nand --mode paced --port "$port"
python3 tools/device/console.py eeg-status --port "$port"
python3 tools/device/console.py eeg-last --port "$port"
python3 tools/device/console.py eeg-close --port "$port"
```

`eeg-status` 为当前轮，`eeg-last` 保存最近完整轮。比较时核对 source、mode、帧数、run、包络、指示、五带的 CRC。Fast 模式会合并中间的绘制快照。`ui_n + merged` 表示成功送达面板的窗口和被合并的窗口总数。

## 数值验收

| 第 9 段 | 结果 |
| --- | --- |
| 全段 | 260,650 帧、7,037,614 B，载荷 CRC32 `501c80a5` |
| ADC 回读 | 最大绝对误差 0.011175632 µV，均方根误差 0.006440380 µV，无样本削顶 |
| 桌面原始合成轨 | 第 +0、+10、+90、+347、+510 s 的 5 页共 4,500 个网格点通过逐页指纹。模拟 ADC 后波形最大误差 0.002349377 µV |
| 小屏窗口 | 固件页收集器与参考路径逐窗对照，两路未舍入 RMS 共 2,606 对，尾部 50 帧留空。量化前后 Fp1 都有 175 个阳性窗，逐窗翻转 0。两路 RMS 最大量化误差分别为 0.001693982、0.002566666 µV |
| 全段指纹 | 交错双路 RMS 转小端 `f32` 的 CRC32 为 `437388a2`，未舍入 Fp1 所得指示序列为 `13667d35`，各次更新的五带功率序列为 `b063f7f1` |
| 20 s 内置裁片 | 10,000 帧，100 窗，2 个阳性窗，包络／指示／五带 CRC32 为 `fd9f08e1`／`2d99df97`／`1d290deb` |

S31 的硬浮点任务在抢占时保存并恢复 32 个 F 寄存器及 `fcsr`。原调度器只保存整数寄存器，同一段 NOR 数据在不同轮次产生过 2 或 3 个阳性窗。修正后的诊断固件连续三次快放短片，三组指纹均与主机相同。在实机暂停于第 6,100 帧（12.2 s），Fp1／Fp2 为 15.5／16.1 µV，五带为 201.7、127.8、122.6、148.1、518.0 µV²，与主机的同一窗口逐项对齐。继续播放后到达第 6,500 帧。[S31 上下文保存](../../vendor/esp-rtos/src/task/riscv.rs) · [短片回归测试](../../firmware/eeg-dsp/src/page.rs)

## 延迟读数

小屏底栏显示解码、4 KiB 读块、Sigma／页、发布至面板上传的 P95、当前窗的看前长度及逐帧超期数。控制台的四元组依次为 P50／P95／P99／最大值，单位 µs。前三项为全轮最近秩分位数的直方图上界，最大值是最高实测值。短片只有 3 个 DSP 页，P95 和 P99 均取最大值。计时使用板上单调时钟，包含采样区间内的抢占。

| 字段 | 起止与含义 |
| --- | --- |
| `read_us`／`crc_us` | 单次块读本身（最多 4096 B，尾块可更短）／开播前打开文件并完整验 CRC 的总墙钟时间 |
| `decode_us`／`clock_us` | 27 B 已经在内存 → 状态、8 路有符号码解析、两路 µV 换算完成。空计时基线随轮记录 |
| `sigma_us`／`total_us` | 每页的降采样、双向 Sigma 与双通道 RMS／同一页加上 Fp1 Welch 的总墙钟耗时 |
| `lookahead_ms`／`ready_age_us` | 当前窗末到该页最后一个所需原始样本的名义时差／DSP 结果就绪相对该窗末应到时刻的实测滞后。完整内页看前为 3.0–11.8 s，首尾按实际文件边界裁切 |
| `ui_us`／`e2e_us` | 带编号快照发布 → 该快照最后一个脏区成功上传面板／Paced 模式的窗末名义采样时刻 → 成功上传面板。端到端值排除开播前验 CRC 与人工暂停，包含等待右侧数据、页计算和按 1× 节奏呈现的时间 |
| `late`／`frames` | Paced 按每帧的绝对应到时刻计数，解码完成时达到下一采样期限即记一次超期。文件输入可在超期后追赶，收齐帧数与超期数分别报告 |
| `merged`／`panel_errors` | 中间绘制快照的合并数／带快照的面板上传失败次数。UI 计时终点由显示平面的成功回执确定，AMOLED 发光时刻需要外部观测 |

真实 ADS1299 接入时，DRDY 边沿、SPI 开始、27 B 接收完成应分别打点，再接到同一个解码器。8 通道每帧占 216 个时钟，纯线时为 `216 / fSCLK` 秒。SPI2 用于面板，SPI3 用于 NAND。实际模块的引脚、VREF、PGA 和共享总线等待需随接线确认。Flash 读数可重复用来对照 CPU、调度和显示。[显示完成回执](../../firmware/os/src/services/display/plane.rs)

## S31 日常固件实测 · 2026-12-02

ESP-Mosaico S31 的 480×480 面板参与每轮回放。日常固件经 S31ONE03 Recovery 回读验证，镜像 5,628,848 B，分区余量 6,954,064 B，启动健康状态为 `Ready`。NOR 短片与 NAND 短片使用同一份 270,064 B 文件。各列为一次完整播放的 P95，`late` 以 2 ms 采样期限计数，仅适用于 Paced。

| 录音与模式 | 4 KiB 读块 | 内存解码／帧 | Sigma／页 | 含功率的 DSP／页 | 快照发布至面板 | 采样超期／总帧 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 20 s NOR Preload | 4.40 ms | 4 µs | 84.3 ms | 124.3 ms | 126 ms | — |
| 20 s NOR Paced | 3.84 ms | 25 µs | 124.7 ms | 168.6 ms | 132 ms | 198 / 10,000 |
| 20 s NAND Paced | 34.56 ms | 25 µs | 130.1 ms | 170.4 ms | 132 ms | 174 / 10,000 |
| 521.3 s NAND Fast | 60.16 ms | 4 µs | 96 ms | 136 ms | 188 ms | — |
| 521.3 s NAND Paced | 161.28 ms | 30 µs | 208 ms | 272 ms | 160 ms | 8,423 / 260,650 |

两次全段回放均收齐 260,650 帧，最后一个完整窗结束于第 260,600 帧，末尾保留 50 帧。58 个 DSP 页给出 2,606 个完整窗、175 个 Fp1 阳性窗，包络、指示和五带的 CRC 与主机三项一致。Paced 的 2,606 个窗口全部取得面板回执，合并数和上传错误数均为 0。Fast 提交了 58 份画面，合并了 2,548 份中间快照。Fast 从采样起点到末页计算就绪耗时 82.56 s，相当于 6.31 倍回放速度，低于整条链路 40 倍的预期。两轮开播前的文件校验分别耗时 66.17 s（Fast）和 66.37 s（Paced）。

| 全段 NAND Paced | P50 | P95 | P99 | 最大实测 |
| --- | ---: | ---: | ---: | ---: |
| Flash 读块（ms） | 94.72 | 161.28 | 189.44 | 235.820 |
| 内存解码一帧（µs） | 8 | 30 | 108 | 3,562 |
| 双通道 Sigma／页（ms） | 192 | 208 | 215.779 | 215.779 |
| 含 Fp1 功率的整页 DSP（ms） | 248 | 272 | 275.595 | 275.595 |
| 快照发布至面板上传完成（ms） | 108 | 160 | 172 | 180.797 |
| 窗末采样时刻至面板上传完成（s） | 12.16 | 12.16 | 12.265212 | 12.265212 |

逐帧解码的 P95 低于 50 µs，P99 和最坏帧超过 50 µs。发布至面板的 P95 超过 50 ms。500 SPS 下有 8,423 帧超期，占 3.23%，Flash 允许按顺序追赶，最终收齐全部样本。外接 ADC 的数据保留能力还取决于 DRDY 响应、SPI 传输和接收缓冲。双向算法在内页需要 3.0–11.8 s 的右侧数据，Paced 随后以每 200 ms 一窗的节奏呈现，窗末至面板 P95 为 12.16 s。[五轮设备原始读数、固件与录音 SHA-256、回放后的启动健康](s31-measurements.json)
