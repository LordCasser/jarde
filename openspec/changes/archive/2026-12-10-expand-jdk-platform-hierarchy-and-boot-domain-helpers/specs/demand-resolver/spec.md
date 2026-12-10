## ADDED Requirements

### Requirement: Explicit declarative helpers construct boot-parent environments without host discovery

系统 SHALL 提供纯声明式的 `LoadRoot`（JAR 根目录与 JMOD `classes/` 前缀）与 `EnvironmentRequest::with_boot_domain` 构造辅助，将显式提供的引导快照挂载为 `DelegationPolicy::ParentFirst` 的 `"boot"` 父域；CLI SHALL 通过显式可选参数 `--boot-jar` / `--boot-jmod` 在预算内打开引导归档。默认路径 MUST NOT 探测 `JAVA_HOME` 或隐式读取未声明文件；空根列表、loader 冲突或不支持的基础策略 MUST 返回输入错误；非 `PlainJar` 环境下 `Ergonomic` 视图 MUST 保守跳过不安全的根 JAR 同包导入缩写。

#### Scenario: Mounting an explicit JMOD or JAR boot archive resolves JDK headers via ParentFirst

- **WHEN** 调用方显式打开包含 `classes/java/io/StringReader.class` 与 `classes/java/io/Reader.class` 的 JMOD 归档（或等效 JAR）并通过 `with_boot_domain` 挂载为 `boot` 父域
- **THEN** 构建出的 `ResolutionEnvironment` 通过 `validate_environment` 校验且无环境问题，解析器按 `ParentFirst` 委派真实读取引导类头，且 `Ergonomic` 视图保守不假设根 JAR 同包闭合

#### Scenario: Invalid boot domain declarations are rejected explicitly

- **WHEN** 调用方向 `with_boot_domain` 传入空引导根列表、与 `"boot"` 同名的应用 loader，或在已是 `ExplicitDomains`/`Layout` 的请求上叠加调用
- **THEN** 辅助方法立即返回明确 `InvalidInput` 错误码，不静默覆盖或构造非法 loader 图
