# 同等品质下的全链路验收

从用户提出请求到拿到可用结果，登记每类使用者、功能和场景。把异常、重试、冷启动、缓存、跨服务交接、人工返工及回退算在内。先确认功能完整、结果正确、可读、可测试、可维护，再比较同等工作量下的开销。不得用平均数掩盖某一场景变差。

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
- 任一开销上升即未通过，逐项列出层级、序号和变化。退出 0 且 accepted 为真表示全项无回退，只有全局开销至少一项下降才标 improved。退出 1 未通过，2 为命令或登记错误。改善仅对给定基线成立，未证明理论最优。互有得失时单列权衡，继续比较其他路径。

## 自动取证

在已登记的仓库运行 `heng capture` 实测自考，或 `heng capture demo --rounds 20` 反复执行指定可信工具和旧测试。限断网、可逆的判断与计数工具，使用公开题。轮数 1 至 100，默认 20。输出 JSON，不写回执。退出 0 表示采集完成，逐轮成绩看 verdicts。工具摘要同时绑定衡台可执行文件。

计时范围是考试程序。global 从自考到本轮判完，不含进程启动与报表。module 为自考判卷或工具考试，component 为每题三次运行，atom 为单次执行。后三项按轮分别累计耗时和调用次数，工具测量排除预先自考的分层计数。raw_us 保留顺序，分位取向上取整的秩。工具内部路径、用户端耗时、模型账单、维护成本和独立品质分仍须各自取证。采集结果不直接用作准入矩阵。
自考有并发，分层耗时为各工作线程累计值，可能大于全局墙钟时间。
