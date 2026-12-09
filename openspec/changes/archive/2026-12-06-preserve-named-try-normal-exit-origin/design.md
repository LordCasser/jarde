## 现有路径

冻结 `caught(I)I` 的异常行覆盖 `[6,15)`，handler 在 18。物理 `goto` 在 15，目标 22 与 handler 的正常落点相同，22 开始执行循环更新。Reader 与 raw CFG 没有把异常范围结束单独作为块首，canonical 仍将 `goto` 保存在正文块 6 的末尾。`guard::catches` 的 `join_after` 只根据范围结束处的转移得出 22。`try_level_flat` 的扫描抵达这个边界后返回正文 `Straight` 与空的 `body_next`，已有独立 bridge 证书未参与。Builder 已将 `Region::Try.normal_exit_bci` 作为 `try` 的派生来源，并按相同方法物理身份写入来源段。

## 决策

在 `jarde-java` 的平坦普通具名 `try` 构造处，为已经归属正文块的范围尾转移补齐现有 `normal_exit_bci`。本轮范围是一条具名物理行，保护体和独立 handler 各由一个已恢复的直线块表达。确认范围尾是正文块末条真实无条件转移，前部指令全部位于该行；正文的唯一普通后继和 handler 的唯一正常完成都到同一已定 join，handler 以物理落穿完成，候选没有表示为循环转移。以实际块、指令和边核对当前 Region 的归属。已有 `normal_exit_bci` 或其他结构认领该转移，以及共享、嵌套、拒绝或终止的情况，继续使用现有结果和阶段停止接口。

本次只增加派生来源，无额外块认领或再次走访，保持恢复文本、异常表派发、正确的更新、退出和 fallback。直接在 Builder 根据行尾推断会从 `shape.join` 的目标循环论证来源，无法确认 handler 同一续接；扩展现有 bridge 证明也不能到达该形，因为独立 bridge 不存在。`try_level` 当前普通 handler 停点可以表示命中边界或提前终止，不能以返回的空停点代替正常边检查。

## 验收

公共 Engine 对冻结 `caught` 和已改名、改值、有前缀偏移的 `handled` 动态定位表和末尾指令，确认来源段与实际方法身份匹配，包含 `try` 语句的派生来源，去除现有 `handler.end_bci` 豁免。完整原样类在 JVM 重编对照正常和 handler 路径。反例使用真实可执行的不同正常目标、catch 提前终止或实际 loop transfer，确认行尾不会被错误归给 `try`。有证明的其他独立 bridge、循环转移及停止回归照常通过。
