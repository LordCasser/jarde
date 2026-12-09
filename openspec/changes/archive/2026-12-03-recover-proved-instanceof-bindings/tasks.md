## 1. 类型模式表达和证明

- [x] 1.1 Java AST 和 emitter 表达有绑定的 `instanceof` 类型测试。验证普通测试、绑定拼写、来源及停止。
- [x] 1.2 复用已有区域和 SSA 根值证明接入直接成功臂，将已证局部声明转成模式绑定。验证实际 store、相同值与类型，以及不同来源、错目标、短路、作用域失配和静态参数类型不适用的输入。

## 2. 公开恢复

- [x] 2.1 真实 `javac --release 21` 在有无调试信息时都经过公共 Engine。以 Java 17 和 Java 8 目标分别重编并执行，与原 class 对照，覆盖 null、命中、不命中、变形及来源。详见 [verification](verification.md)。