# 工程测试

| 位置 | 执行方式 | 范围 |
| --- | --- | --- |
| `tests/host` | `python3 -B -m unittest discover -s tests/host` | 实际 Python 工具与模拟 USB、NOR 分区行为，不连接设备 |
| `firmware/**/src` | `cargo test --workspace --offline` | 各组件的 Rust 单元测试 |
| `firmware/os/tests` | 同上，或 `cargo test -p os --test photo --offline` | 主机 LVGL、指针、渲染边界与 Photo 交互 |
| `tools/app-pack/src/tests.rs` | `cargo test -p app-pack --offline` | 完整应用集、system 镜像、更新覆盖与卸载回退 |
| `firmware/os/src/apps/ts` | `cargo test -p os --no-default-features --features ts-native-app --offline` | 原生映像校验、重定位与文本存储 |
| `tools/check/engines.sh` | 同左 | USB 提交、系统镜像打包、运行时 feature 和固件符号 |

`tests/host/support.py` 提供共享的 USB 模拟与 CLI 加载辅助。
引擎的图像、缩放、线程、显示和硬件测试资料统一放在 [firmware/runtime/lua-engine/test](../firmware/runtime/lua-engine/test/README.md)，其中 `reference/` 保存仅供接口对照的上游资料。
正式应用位于 `apps/builtin`；可直接安装的 Lua 示例位于 `apps/examples`，需要先构建的
TS 源码、构建器测试和显示基准在独立 EmbedTypescript 仓库。

统一离线检查入口为 `tools/check.sh`。实体设备验收使用正式固件、正式应用和
`tools/device/session.py` 的有时限会话；构建或主机回归通过与实体操作结果分别记录。
