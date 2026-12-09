# java17-sealed-source Specification

## Purpose
在 Java 类源码中保留已证的 sealed 继承约束及允许子类顺序，并使其物理类和成员来源可追溯。

## Requirements

### Requirement: A proved Java 17 sealed class preserves its permitted subclasses

对 Java 17 源码目标，系统 SHALL 为同一无名模块普通 JAR 中已证的 Java 17 顶层公开具体 sealed 类呈现 `sealed` 与有序 `permits`。基类须直接继承 `Object`，允许子类须分别绑定到唯一、同包且公开的顶层 final 直接子类。物理声明和成员来源 SHALL 可追溯。

#### Scenario: The full relationship is proved

- **WHEN** 已选 base 与所有允许子类的声明和直接继承关系均已得到证明
- **THEN** 生成源码重编后 SHALL 保持 `isSealed()`、允许子类名单及类族行为，并拒绝名单之外的直接子类

#### Scenario: Contextual type keywords occur as package segments

- **WHEN** 已证类族的合法包名包含 `record` 或 `permits` 等类型上下文关键字
- **THEN** 源码 MUST 保留包声明以及原 `sealed` 和 `permits` 关系

#### Scenario: The relationship or source target cannot be proved

- **WHEN** 任一允许子类缺失、歧义、不是受支持的直接子类，或请求目标无法表达 sealed 声明
- **THEN** 结果 MUST 说明源码投影的限制，并保留原物理呈现和可追溯报告
