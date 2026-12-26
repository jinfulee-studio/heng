# 分层与公开判定

衡台分别回答三个问题。工具属于哪一层，能否列为公开候选，能否胜任登记的用途。只有第三个问题由验收成绩 `verdict` 回答。**只有模块可以独立发布，公开候选仍需另行批准。** 衡台不会上传文件、发布代码或更改仓库权限。

## 先判断，再出题

还没有登记表时，把一份事实对象保存为 `facts.json`。下例是上级模块里的解析函数。它只做一次转换，可单独测试，使用私有规则。预期结果是 `atom` 和 `private`。

```json
{
  "independent_use": false,
  "parent": "parser",
  "independent_test": true,
  "single_operation": true,
  "private_rules": true
}
```

```sh
heng classify --facts facts.json --json
```

`--facts` 可在任意目录运行，只根据声明的事实预判，没有核对源码版本。Rust 调用方可将同一对象反序列化为 `heng_engine::classification::Facts`，再调用 `heng_engine::classification::classify(&facts)`。

已登记的工具在 [configs/heng.json](../configs/heng.json) 的对应工具条目下添加 `facts` 对象。以下命令分别查一支工具、查所有工具、验收并保存回执、复核回执。省略 `--json` 可看中文结果。

```sh
heng classify demo --json
heng classify --json
heng exam demo --json
heng status --json
```

单项 `classify` 返回分类对象，全表返回含 `tool_id` 和 `classification` 的数组。`exam` 的输出和回执、`status` 的每一项都带有同一套 `classification` 字段。`classify` 和 `status` 只读，不执行被测工具。`classify` 成功给出判断就返回 0，输入或配置错误返回 2。

## 交付边界决定层级

| `layer` | 必须具备的事实 |
| --- | --- |
| `module` 模块 | 能独立使用、有独立版本边界、接口稳定、能独立测试，不依附上级交付 |
| `component` 组件 | 随上级交付，有稳定接口，能独立测试，组合多个判断或动作 |
| `atom` 最小颗粒 | 随上级交付，只做一个判断或动作，能独立测试 |
| `insufficient_evidence` 证据不足 | 层级所需事实缺失、互相矛盾或达不到上述条件 |

- `independent_use` 表示能够独立使用，`independent_version` 表示能单独确定版本。尚未发布的模块也可以有独立版本。
- `stable_interface` 表示调用约定稳定。`independent_test` 表示有独立测试方式。
- `independent_use=false` 时填写 `parent` 和 `single_operation`。前者是上级模块或组件的编号，后者表示是否只做一个判断或动作。即使只提供一项操作，只要满足独立交付条件，仍可判为模块。
- `parent` 可含英文字母、数字、下划线、点或短横线，不能是空串、单独的 `.` 或 `..`，登记时不能指向自身。上级无需单独入卷。声明依附上级又声明可独立使用或独立定版，视为冲突。

## 先检查私有约束

| `visibility` | 判定依据 |
| --- | --- |
| `private` 私有 | 任一项涉及敏感数据 `sensitive_data`、私有依赖 `private_dependencies`、私有规则 `private_rules`、私有提交历史 `private_history`，或明确无再分发权 `redistribution_allowed=false`。即使其他证据缺失或冲突，也优先判私有 |
| `public_candidate` 公开候选 | 层级是模块，已明确排除四项私有内容，具有通用性 `reusable=true`，再分发权已确认 `redistribution_allowed=true`，依赖许可已核实 `dependency_licenses_verified=true`，独立审查通过 `independent_review=true`。不得有缺项或冲突，已登记工具还须匹配审查摘要 |
| `pending` 待核实 | 其余情况。组件和最小颗粒跟随上级接受发布审查，不能单独列为公开候选 |

除 `parent` 和 `reviewed_sha256` 是字符串外，事实字段都使用 JSON 布尔值。没有核实的事实省略或写 `null`。例如授权未知请省略 `redistribution_allowed`，明确禁止再分发才填 `false`。拼错字段、用字符串代替布尔值、直接写入分类结论都会报错。旧登记没有 `facts` 时，仍可验收，分类显示证据不足、待核实。

## 让审查结果只对当前版本生效

1. 核对源码、依赖及其许可、待发布内容和提交历史。填写已确认的事实，暂不填两项审查结果。
2. 执行 `heng classify demo --json`，取 `evidence_sha256`。如 `missing` 含 `version`，先补齐源码或考题，再取摘要。未登记时 `--facts` 给出的摘要不能用于登记后的复核。
3. 由独立审查者检查这一版本。通过后在 `facts` 填 `independent_review: true`，把审查对应的 64 位十六进制摘要原样写入 `reviewed_sha256`，再运行 `classify` 核对。确认后可运行 `exam` 更新回执。

摘要覆盖工具编号、源码、考题、登记及依赖、标准版本和正文、分类规则版本 `policy_version` 与待审事实。两项审查结果不参与计算。任何被覆盖的内容改变，旧摘要即失效，直接重考也不会自动更新审查。审查摘要用于识别版本变化，不能证明审查人的身份。登记者仍需保留授权、审查及事实依据，衡台无法代替审查者核实内容真伪。

`reasons` 说明依据，`missing` 列出缺项，`conflicts` 列出矛盾或摘要不符的原因。`publication_authorized` 始终为 `false`。`status` 每次按当前事实重算，`classification_current` 表示已保存回执里的分类是否仍然匹配。旧回执缺少分类或事实变化时，这个值为 `false`。单独修改分类事实不会改变质量验收结论、放宽标准或影响验收退出码。
