## 1. 物理名单与关系证明

- [x] 1.1 复用 reader 取得有序、受版本约束的名单及首片 base 形态。用真实 Java 17 类、非法版本、重复或缺失名单的反例验证。
- [x] 1.2 在同一运行时环境绑定允许子类，证明每项是同包、顶层、final 且直接父类绑定回选定 base。验证缺失、歧义及已选非直接子类。

## 2. 类源码发布

- [x] 2.1 Java writer 从完整证明发射单一 `sealed` 类头和有序 `permits`。验证目标拒绝、停止以及物理声明与来源保留。
- [x] 2.2 公开 Engine 审核真实初始类族及同源变体。重编全部类并对照反射与运行行为，额外直接子类必须被 javac 拒绝。详见 [verification](verification.md)。
- [x] 2.3 区分包段和类型名的源码限制。合法包段含类型上下文关键字时，同包类族的 `sealed` 与有序 `permits` 通过公开 Engine、完整类族重编和 JVM 对照。详见 [verification](verification.md)。
