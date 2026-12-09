# corpus-gates Specification

## Purpose
校验仓库语料的路径和字节身份，定位输入变化。检查 class 夹具能否完整解码、控制流目标是否有效，以及结构覆盖是否符合已审查的基线。

## Requirements

### Requirement: The corpus fingerprint gate reports input changes

语料指纹检查 SHALL 核对所覆盖输入的路径与字节身份，并定位缺失、未登记或内容变更的文件。输入与已审查清单不符时 MUST 报告失败。

#### Scenario: A covered file differs from the recorded input

- **WHEN** 已登记输入缺失或内容改变，或语料范围内出现未登记文件
- **THEN** 检查 MUST 报告受影响的路径及差异类别

### Requirement: The class fixture gate reports decode and coverage mismatches

类夹具检查 SHALL 对纳入的 class 验证字节码解码和控制流目标，并在实际结构覆盖与已审查的夹具基线不符时报告失败。

#### Scenario: Class fixture coverage changes

- **WHEN** 扫描的 class 集合导致字节码结构覆盖与已登记基线不同
- **THEN** 检查 MUST 报告实际与预期覆盖的差异
