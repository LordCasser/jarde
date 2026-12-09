# 具名 catch 私有终结返回验收

## 实现与测试

GLM 5.4 在 Region 的普通具名 `catch` 子帧认领单指令返回块。审查要求尾块沿用子帧，采用有序 `Sequence` 留在子句内，并在本地证明完成后一次认领，避免为每个命中的 handler 复制全局访问表。Builder 继续决定是否能按已有规则呈现条件值和效果。

生产 `region.rs` SHA-256 `b27ddea8d0009bfca6c2cd368f8bd8b86cb984135e0b2cc2583e1ed84e984f16`，公开回归 `p3_typed_catch.rs` SHA-256 `2cd9bf3ffcbf5b835bb49f2c97575ae66c3842168ed98adeb75c9d5044243f6f`。`PROPTEST_RNG_SEED` 为 `5350648285461741569`、`5350648285461741570` 时分别通过 78 个关联公开用例（含 9 个 `p3_typed_catch` 和显式执行对照）及 883 个 `jarde-java` 库测试（各 2 个忽略）。全工作区、全目标、全功能 CI Clippy 通过。

旧 CLI 将具名 `catch` 的 17 和 23、冻结 `Patrol2.multiCatch` 的 44 作为未覆盖指令引用。用最终回归测试并暂时关闭新认领路径时，7 项通过、2 项失败，失败分别定位冻结多捕获的子句缺失返回以及新普通子句未达到 `Structured`。共享写回对照通过。该次开关短暂写入共享工作树，验收前已移除并确认生产哈希恢复，父级测试均在独立快照执行。

## 独立公共入口与 JVM

以 JDK 25.0.5.1 `--release 8` 和 Corretto 8 的真实 class 文件走 `recover` 和 `class-source`。从 `javap` 动态读异常行和物理指令，在方法恢复的 `catch` 范围核对条件、两臂和返回来源，并核对原方法的名称、描述符和物理类身份。将完整恢复文本原样重编，通过独立 classpath 与 `-Xverify:all` 对照原 class。

| 输入 | 两种编译的 `catch` 返回 BCI | JVM 输出 |
| --- | --- | --- |
| `CaughtChoice.inlineReturn` 和 `observe` | 17、23 | 每种 8 行逐字相同，SHA-256 `90cd24a4bb2d26e6f77eb6a6ddad10820e9af8e4456483238e005427fe736dc0` |
| `ShiftedCatch.amount` | 28 | 每种 7 行逐字相同，SHA-256 `3048e5da0a531cf078b33e7272522d3da7285c42936c1043d7508d0167ef27a8` |

`ShiftedCatch` 同时改名、改值、改变分支比较和指令偏移。仅一臂含调用，原程序和重编程序均恰好执行一次该调用。`CaughtShared.choose` 两种编译输入的恢复文本、fallback、质量和映射与基线相同。另用 Corretto 8 验证并执行 `CatchIngress.compute`，两个条件臂和另一个具名子句分别有正常边到同一个 BCI 24 返回。四条输出 `9`、`19`、`31`、`73` 的 SHA-256 为 `ac8970844f24538864c077ccd421a0b7658092d737644b7c724980a95637e5cd`，候选恢复维持基线拒绝、文本和映射。
