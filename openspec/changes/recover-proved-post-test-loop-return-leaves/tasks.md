## 1. Frozen evidence

- [x] 1.1 完成并归档完整原件三方基线与独立raw审计；核实8API、16次Jarde整类重编失败、JADX两成功整编/四VM同原以及实际check和框架边界，固定source SHA。
- [x] 1.2 固定完整source/debug/no-debug class与JAR fixtures，独立复核同轮四profile IR探针、源恢复与清理回执；以header0/成员0,19/latch19/return17/exit31和逐文件SHA核验。

## 2. Recovery implementation

- [x] 2.1 Luna私有实现既有终端叶证书的提前取得/一次复用及两处前缀筛选衔接，root审查并运行真实Reader测试；验证0/17/19/31唯一owner、body效果顺序和普通goto证书不变。
- [x] 2.2 加入额外入口/错误终结/非正常边/父scope/普通出口混淆负例及预算、预取消和晚期Stop；root运行后核对候选拒绝、完整状态回滚、用量不退款及旧365@29/130@1精确门不改。

## 3. Acceptance

- [x] 3.1 冻结新CLI，执行debug/no-debug×class/fullJAR×default/all完整三方，重编所有完整源码、双runtime隔离VM、实际check、wrong-CodeSource、完整方法/字段/有效物理maps与default/all一致，独立重开raw后接受。
- [x] 3.2 执行扩展Iterator有限控制并与原始class逐事件对照，覆盖首null留tail、空/缺失iterator、next/hasNext异常与短路；同时重验DoWhileBreak3的10例/正向来源边界。
- [x] 3.3 执行旧循环/finally关键门、fmt/Clippy、完整workspace与该产品提交自身CI；比对完整具名结果、真实退出码与Git来源绑定，所有本机Rust保留5GiB/1GiB/default-stack/每秒守卫与finally清理回执。

## 全仓门禁收口与后续归档说明（2026-11-26 归整）

本变更的全部代码实现与定向验证已完成；原尾项所涉共享工作树 Clippy、reader 人口计数与 `p5_corpus_fingerprint` 漂移均已在 2026-11-10～11-23 全仓门禁（453 targets / 4,366 passed / 0 failed）中统一闭环。后续向 `openspec/specs/` 同步净行为契约时按 `openspec-archive-change` 执行，严禁将过程验证收据带入主规格。
- （原跨变更门禁尾项）3.4 同步主spec、严格校验并更新固定原件账本与handoff，归档真实失败/通过及独立债务；提交推送后实时确认主线干净、远端相等、target absent，不扩大CF09/71/612声明。
