# 异常局部作用域验收

`jarde-java` 的局部声明规划按真实局部身份和 Region 路径决定就地、提升或拒绝。计划检查覆盖异常边上的写入、后续读取与各自 catch 参数。现行 Builder 保留可呈现的独立结构，完整引用无法闭合的依赖。已有资源清理形状的拒绝及来源范围仍由现有 guard/copy 证明约束。

## 独立重放

父级从当前冻结 CLI 经公共类入口获得原样整类 Java。`ScopePlan` 的两个冻结编译器输入分别重编，在 `-Xverify:all` 下各有相同的十行原类与恢复类输出，SHA-256 `36a7880f466627de8ae02a42992c400a8bbfad1f474c155c4a4a187fa332e205`。含计算写入的 `LoopTryHandlerEntryArgs` 两行正常及抛出结果逐字一致，SHA-256 `cf9a99a9c9d503234ae11a2541327ff5cb6b0149c4614979d362f235f2681fd7`。拒绝路径按依赖切片、物理来源和无越界变量验证。

同槽 catch 参数及计算写入另有历史三方对照。[参数复用](verification-1.4.md) [计算写入](verification-1.5.md) [拒绝与停止](results/closing-2x/verification-root.md)

历史记录所称 `02-gating.sh` 和 `03-three-way.sh` 当前不在归档树。现有公共 Engine 测试 `preserve_local_scope_plan`、`preserve_local_scope_refusals` 及后者显式启用的 JVM 对照提供可执行验证。

独立联合门在 CI 种子 `5350648285461741569` 和 `5350648285461741570` 下各通过四个测试目标的 20 项。另行启用的共享 catch 整类、合法形状三方对照和保存值 JVM 用例全部通过，CI Clippy 通过。首轮共享 catch 测试依赖英文 javac 文本，Luna 改用 `-XDrawDiagnostics` 的稳定键 `compiler.err.missing.ret.stmt`，原正例、拒绝及运行断言保留。最终测试文件 SHA-256 为 `aaa75b3424977007d93e3207aebcf39cd20a6c2a240c99a9a35446ba48aff07a`，较门测快照 `1afc2476c7c4296563bb8611531f03ebfa9984934fdb2dd7b3ac8293b14f5982` 仅有 rustfmt 断行。
