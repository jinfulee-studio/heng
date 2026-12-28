# 衡台 Heng

衡台用一组带有预期答案的样本，检查一个命令行工具能否承担指定的判断。它分别报告工具是否如实处理异常、结论是否准确、重复运行是否稳定、使用后能否减少损失。改了源码、样本或标准，旧结论就会失效。

## 试跑一个例子

准备 Rust 1.89 或更新版本、Git 和带有 `sh`、`wc`、`od` 的 Linux 环境。在克隆下来的仓库根目录运行以下命令。

```sh
cargo build --locked
./target/debug/heng self
./target/debug/heng exam demo
./target/debug/heng status --json
./target/debug/heng classify demo --json
```

[示例脚本](examples/check.sh) 根据一行状态记录判断服务是否就绪。它认识 `ready` 和 `stopped`，遇到空输入、不可读记录、上游崩溃和缺少依赖的模拟信号时会报告无法判断。

**六道题都应答对，验收结果仍是 `limited`。** 示例使用的全是合成数据，真实随机样本数为零。衡台没有证据估算漏判率和错判率。逐题结果和理由保存在 `evals/heng/results/demo.json`，默认由 Git 忽略。

示例脚本有自己的版本和输入输出约定，可以单独使用和测试，因此分层结果为 `module`。示例刻意留空再分发权、依赖许可和独立复核三项事实，公开判定应为 `pending`。分类只用于审查，不会替你发布代码。

## 验收自己的工具

1. 用 `cargo install --path . --locked` 安装 `heng`，或直接使用上面生成的程序。切换到目标 Git 仓库根目录，也可以传 `--root <目录>`。
2. 参考[登记表](configs/heng.json)和[示例标准](docs/standard.md)创建自己的 `configs/heng.json` 与标准文档。登记表使用 `heng/v1`。把影响判断的源码和依赖分别列入 `sources`、`depends`，将工具的主要入口排在源码首位。`author` 与 `owner` 分别标识编写者和维护者，可用稳定的角色代号。
3. 在 `evals/heng/` 下准备[题目文件](evals/heng/demo/cases.jsonl)，一行一个 JSON 对象。登记表中的 `exam` 指向该文件。先建空文件，执行 `heng status --json` 取得 `source_sha256`。首次尚无回执，退出码为 1。由独立出题者核对目标版本后把该摘要写入每题的 `against`。
4. 运行 `heng exam <工具编号> --json`。每次验收前，衡台都先用已知正确的计数器和故意做错的程序检查自身。日常用 `heng status --json` 复核回执，无需重新执行工具。
5. 用 `heng classify <工具编号> --json` 查看组件应放在哪一层、哪些公开条件已满足。如何登记事实、取得复核摘要、单独检查未登记的组件，见[分层与公开判定](docs/classification.md)。

### 跨平台核对回执

各平台沿用 v1 的 Linux 摘要格式。登记表用 `/` 分隔路径。衡台将旧测试命令展开得到的仓内相对路径写成 `/` 分隔的形式，文件内容仍按工作区原始字节计算。换行转换和未暂存修改都可能使回执失效。

Unix 直接读取文件执行位。Windows 从本地 Git 索引核对源码、样本、旧测试文件及标准正文的执行位，只接受路径精确匹配、没有冲突的普通文件条目（`100644` 或 `100755`）。缺少模式依据时无法确认旧回执。额外题库在 Windows 上也需要自己的本地索引，可以位于单独工作树的子目录。复核无需联网，不会更新索引或回执。单独的 `classify --facts`、`classify --batch` 和 `accept --engine-only` 仍不依赖 Git。

### 描述一次运行

`run` 是命令和参数组成的数组。衡台直接启动程序，不会自动解释管道或重定向。用 `{root}` 指代仓库根目录，`{work}` 指代每次重建的临时工作目录，`{case}` 指代复制后的输入文件或目录。题目的 `input` 相对于题目文件所在目录，空字符串表示一个空目录。每道题运行三次，单次时限默认为 30 秒。

| 工具种类 | 预期答案与判定 |
| --- | --- |
| `judge` | `pass` 或 `fail`。正常退出码 0 表示通过，输出中单独一行 JSON 含 `"decision":"block"` 也可表示拦截。超时、启动失败和信号终止不能当作正确拦截。 |
| `number` | 有限数值。标准输出须能解析为一个数字，允许绝对误差由 `tolerance` 指定，默认 0。可用 `split_of` 检查同一对象拆分后报数是否改变。 |
| `advise`、`act` | 可登记并执行，当前版本尚未验证建议质量或实际动作效果，不能得到 `pass`。 |

所有种类都要通过 `unknown.exit_codes` 或 `unknown.contains` 声明如何表示无法判断。四种必测故障为 `empty`、`unreadable`、`crash`、`missing_dependency`，各自需要当前版本、独立出题、预期为 `unknown` 的样本。`must_contain` 可要求输出或错误信息包含指定文字。

### 读懂证据

- **准确性**只统计 `source: "real"`、`sampling: "random"`、出题者 `by` 与作者不同且身份已知、源码摘要匹配的样本。预先挑选的题和合成题可以发现已知错误。衡台用单侧 95% 二项分布置信上限核对每项错误率。缺少合格样本时，上限为 `null`。
- **稳定性**要求确定性工具三次的标准输出、错误输出和退出状态逐字节相同。非确定性工具使用合格样本评估分类一致性或数值波动。
- **收益**对判定工具比较预期损失。可在 `costs` 填写坏例比例 `prevalence`、漏判和误拦代价 `miss_cost` 与 `false_cost`，以及现行做法的漏判率 `current_miss` 和误拦率 `current_false`。数值工具将超差率上限与 `current_miss` 比较。
- **版本**由 `status` 核对。文件有变更时，先复核样本及预期答案对新版本是否仍有效，再更新摘要并重考。

| 回执中的 `verdict` | 意义 |
| --- | --- |
| `pass` | 指定用途下的四项检查均通过 |
| `limited` | 存在限制或证据不足，具体原因列在 `scope` |
| `fail` | 执行检查发现明确错误，例如把无法判断报成通过 |
| `unexamined` | 尚未验收、缺少必要考题或回执已经失效 |

自动化流程应读取 `verdict`。`exam` 的返回值 0 也可能对应 `limited` 或 `unexamined`，1 表示判定为 `fail`。`status` 的 0 表示所有回执仍有效，包括有效的失败结论，1 表示至少一项没有有效回执。2 表示参数、配置或运行出错，3 表示自考失败，4 表示无法提供所需隔离。

## 运行边界

只在可信仓库中运行已审阅的命令。衡台会清空继承的环境变量并重建最小运行环境。Linux 上若 `bwrap` 可用且允许创建命名空间，衡台会断网、遮住题库和 Git 元数据，并将工作目录之外的大部分文件系统挂载为只读。其他可读文件仍可能对工具可见。无法隔离时，`act` 或 `irreversible` 用途拒绝执行，其他工具无法取得 `pass`。

需要额外样本时，可给 `exam` 和 `status` 传 `--private <目录>`。目录须与仓库互不嵌套，内含 `cases.jsonl` 及对应输入。题号不能与公开题重复，故障类型须为公开题已有类别或四种必测故障。回执只记录额外题库的摘要与汇总，不写入其逐题明细。复查时若未提供该目录，结果会注明未复算。

## 作为 Rust 库使用

包名为 `heng-engine`，库名为 `heng_engine`。可以在使用 Clap 的上层命令中通过 `#[command(flatten)]` 嵌入 `HengArgs`，再调用 `heng_engine::run(args, Some(root))` 获取退出码。`heng_engine::stats` 提供独立的统计函数。

开发测试另需 Python 3 和 Node.js，用于核对不同解释器下的脚本行为。

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

[MIT 许可证](LICENSE)

## 综合验收与批量分类

单独运行 `heng accept --engine-only --json` 可在当前目录或 `--root` 指定的目录验收衡台，无需 Git 或工具登记。仍须通过断网自考和实测对照。用 `heng accept --json` 同时核对衡台自考、当前工具的质量回执和[全链路对照矩阵](docs/acceptance.md)。缺证不会通过。用 `heng classify --batch facts.json --json` 一次分类非空事实数组，保留原顺序和重复项，遇到格式错误整批拒绝。
