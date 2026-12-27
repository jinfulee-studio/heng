# 同等品质下的全链路验收

从用户提出请求到拿到可用结果，登记每类使用者、功能和场景。把异常、重试、冷启动、缓存、跨服务交接、人工返工及回退算在内。先确认功能完整、结果正确、可读、可测试、可维护，再比较同等工作量下的开销。不得用平均数掩盖某一场景变差。

运行 `heng accept --engine-only --json` 只检查衡台。证据根目录默认为当前目录，也可传 `--root`。无需 Git 或工具登记，不可同时指定工具编号或 `--private`。断网自考、可执行文件摘要和双侧实测矩阵仍然必需。

运行 `heng accept demo --json` 检查自身和一个工具，省略编号检查自身和全部登记工具。私有题按原方式加 `--private 目录`。只执行衡台自考，读取当前质量回执与测量文件，不执行被测工具，不自动发布。先用 `exam` 更新质量回执。四道质量检查、层级和来源审查仍各自独立。不能用 `self`、`exam` 或 `status` 的退出码代替综合验收。

首次运行会列出缺项和各对象的 candidate_sha256。@heng 绑定实际可执行文件，工具绑定登记版本、分类事实与提供的私有题摘要。公开报告只放不含私有信息的汇总。自考失败或无隔离、旧回执、层级不清、未通过质量验收、缺少任一对照均不能准入。

## 先冻结，再比较

每个对象在 evals/heng/optimization 下各备两份文件。文件名为 @heng.json 或工具编号加 .json。baseline 目录由独立评审人锁定，candidate 目录放本次实测。两边每项均记录同一运行环境、样本量和计量口径下的独立测量。原始运行日志和质量评分依据由评审方留存。衡台能检查所交数据和版本的一致性，无法单凭数字证明测量真实、基线独立，或场景已穷尽。审核时核对原始记录，不能随候选版改写基线。

下面用 Python 展示格式。只生成虚构数据结构，不写入验收目录。

```python
import hashlib, itertools, json

sample = dict(functional=True, quality_pass=True, quality_bp=9900,
              interactions=1, hops=3, retries=0, p50_us=100, p95_us=220,
              input_tokens=20, cached_tokens=0, output_tokens=4, reasoning_tokens=2,
              code_lines=50, interfaces=1, dependencies=2, maintenance_edits=1)
roles, functions, scenarios = ["reader"], ["query"], ["normal", "empty"]
keys = itertools.product(roles, functions, scenarios, ["global", "module", "component", "atom"])
cells = [dict(key=k, sample=sample.copy()) for k in keys]
baseline = dict(version="v1", roles=roles, functions=functions, scenarios=scenarios, cells=cells)
raw = json.dumps(baseline).encode()
candidate = dict(baseline_sha256=hashlib.sha256(raw).hexdigest(),
                 candidate_sha256="从当前命令输出读取", cells=json.loads(raw)["cells"])
```

- baseline_sha256 取基线文件原始字节的 SHA-256，包含换行。candidate.cells 按相同顺序填写本次实测。每个组合恰好出现一次，不能删减、替换、重复。新增功能单独验收并经审核扩充共同基线。
- global 统计端到端实际总量，module、component、atom 各自统计本功能涉及的模块、组件、最小颗粒。层级间不相加。一个层内多条不同路径要分场景，不能把耗时转嫁到调用方。
- functional 表示全部约定功能满足，quality_pass 包含可读性、测试、错误处理和恢复能力，quality_bp 为按相同标准评出的品质万分值。两端必须合格且分数不得降低。
- interactions 为人工操作次数，hops 为串行交接次数，retries 含失败与返工。响应时间中位数与第 95 百分位用正整数微秒。四类 token 分别记录未缓存输入、缓存输入、可见输出与推理，包含辅助模型及失败尝试，避免重复计数。没有调用可填零，计量缺失不能填零。
- 代码按同一格式化标准统计非空实现行，包括迁移到别处的代码。另计接口、依赖和同一维护任务需要修改的独立位置。压行、删测试或省掉必要确认不能记作收益。
## 如何读结论

`scope` 为 `engine_only` 或 `joint`。`engine_accepted` 只看衡台自身。`accepted` 要求本次范围内每个对象都合格，`improved` 还要求至少有一项全局开销下降。退出 0 表示本次通过，1 表示未通过，2 表示命令或登记错误。改善仅对给定基线成立。计时采用原始微秒分位值，未设宽容区间。任一未获准的分位值上升都不能证明无回退，记为缺证。固定负载、交错运行和独立复测有助于排除噪声，一次读数差不能证明因果。

`subjects[].status` 分为合格 `pass`、不合格 `fail`、缺证 `missing_evidence`。已确认的失败优先。每个有效矩阵的 `cells` 按原序号给出状态，另有不适用 `not_applicable`，只用于有证据的下层。缺证不能通过。不适用不计入 `compared`，不产生收益。原有 `quality` 仍表示质量回执或自考结果。

## 终止路径与局部增支

无特殊情况时沿用既有两份矩阵。独立评审人将例外证据放在同级 `review/<对象>.json`，与候选提交分开管理。以下为字段示意，摘要由评审人根据两份原始文件计算。

```json
{
  "baseline_sha256": "基线文件摘要",
  "candidate_file_sha256": "候选矩阵文件摘要",
  "stops": [{
    "key": ["reader","query","empty"],
    "expected_exit": 3,
    "baseline_runs": [{"exit_code":3,"calls":[1,1,0,0]}],
    "candidate_runs": [{"exit_code":3,"calls":[1,1,0,0]}]
  }],
  "costs": []
}
```

- 先锁定场景的预期退出码。两侧分别保留每轮实际退出码和按四层顺序记录的调用次数。每轮均须符合预期、从全局起连续执行到相同层级。仅当两侧均未执行后续层且对应格均为 `sample: null` 或原格式的十六项全空值时，才自动判这些格不适用。上游仍须正常验收，候选不能自行填写状态。
- 局部开销增加需要在 `costs` 中逐项提交四维 `key`、指标名 `metric`、非空原因 `reason` 及撤销该增支的完整实测样本 `without`。撤销后该指标须回到基线以内，且功能或品质达不到基线。同时同一人群、功能、场景的全局开销至少一项下降，任何全局增支仍会阻止通过。获准的变化列在 `necessary_costs`，不能折抵品质或功能损失。
- 评审文件按两份矩阵原始字节绑定。重复、版本不符或无法匹配的证据阻止通过。摘要不能证明评审人身份。评审方应独立保管原始日志、测量口径、预期结果和对照实验，限制候选作者写入评审目录。

## 自动取证

在已登记的仓库运行 `heng capture` 实测自考，或 `heng capture demo --rounds 20` 反复执行指定可信工具和旧测试。限断网、可逆的判断与计数工具，使用公开题。轮数 1 至 100，默认 20。输出 JSON，不写回执。退出 0 表示采集完成，逐轮成绩看 verdicts。工具摘要同时绑定衡台可执行文件。

计时范围是考试程序。global 从自考到本轮判完，不含进程启动与报表。module 为自考判卷或工具考试，component 为每题三次运行，atom 为单次执行。后三项按轮分别累计耗时和调用次数，工具测量排除预先自考的分层计数。raw_us 保留顺序，分位取向上取整的秩。工具内部路径、用户端耗时、模型账单、维护成本和独立品质分仍须各自取证。采集结果不直接用作准入矩阵。
自考有并发，分层耗时为各工作线程累计值，可能大于全局墙钟时间。
