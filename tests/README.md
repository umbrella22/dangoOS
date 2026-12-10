# 工程测试

| 位置 | 执行方式 | 范围 |
| --- | --- | --- |
| `tests/host` | `python3 -B -m unittest discover -s tests/host` | Python 工具、模拟 USB 和 NOR 行为 |
| `firmware/**/src` | `cargo test --workspace --offline` | Rust 工作区单元测试 |
| `firmware/os/tests` | 同上 | 主机 LVGL、路由、音频、网络与存储 |
| `tools/app-pack/src/tests.rs` | `cargo test -p app-pack --offline` | 完整应用集、system 镜像、更新覆盖与卸载回退 |
| `firmware/os/src/apps/ts` | `cargo test -p os --offline apps::ts` | 原生映像校验、重定位、文本存储、触摸与 Photo 解码 |
| `tools/check/engines.sh` | 同左 | S31 固件依赖、ABI 标记与链接符号 |

统一离线入口为 `tools/check.sh`。实体设备验收使用生成的正式固件及 `tools/device/session.py`，检查启动、交互、屏幕、选定外设与退出后的清理。
