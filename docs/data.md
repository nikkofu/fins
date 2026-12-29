# 行情、资金与本地授权文件

[返回首页](../README.md) · [项目进度](https://github.com/nikkofu/fins/issues/7)

## 真实数据

在项目根目录编辑 `.env`，填入一行 `FUYAO_API_KEY=你的实际密钥`，不加引号、空格或 export。新克隆项目可执行 `(umask 077; cp -n .env.example .env)`。修改后重启。只有 start.sh 读取此文件，优先级为环境变量 > .env > macOS 钥匙串。只提交空白模板 .env.example。

如需使用钥匙串，可用 macOS 钥匙串访问创建通用密码，名称 fins-fuyao，账户填终端 whoami 的结果，密码填扶摇 Key。也可直接提供环境变量 FUYAO_API_KEY。不要把密钥放进代码或提交到 Git。

## 数据权限与用量边界

[扶摇主力资金文档](https://fuyao.aicubes.cn/docs/api-reference/capital-flow/) 将股票资金快照、历史与分钟序列限定为同花顺 AI 客户端内使用。Fins 未调用相关接口。文档描述的 timestamp 为毫秒级就绪时间，超大、大、中、小四档均包含流入、流出、净额，单位为元。外部延迟、有效覆盖与账户可用性均未实测。当前 Capital 角色仅报告自选成交额及有效覆盖，缺少字段时不会当成 0，不能据此推断净流入。仅在供应商明确开放并具备授权后再做真实抽样。

## 可选补充数据源

参考 [daily_stock_analysis](https://github.com/ZhuLinsen/daily_stock_analysis) 的按能力选择来源方式。主服务仍使用扶摇。只在需要时启动独立 Python 进程，退出后不驻留。安装需要 uv，与主服务分开。

```bash
uv venv --python 3.12 state/providers
uv pip install --python state/providers/bin/python -r scripts/providers.txt
./start.sh supplement daily
./start.sh supplement flow
./start.sh flows
```

- daily 逐只请求 AkShare 腾讯不复权日线，失败、超过 10 个自然日未更新、已核验收盘但仍缺当日记录，或与现有扶摇同一上海交易日的开、高、低、收任一价差超过 0.01 元时，尝试 BaoStock 不复权日线。默认只接受昨日及更早的数据。主源按上海时间确认当日交易日、收盘、逐股就绪时间、成交与自选集合后，才接纳当日的日线与历史资金记录。页面仅在主日线缺失或落后时整组展示可用备用序列。显示前重新比较当前主源和备用源的四价，成交量不纳入四价核验。覆盖数按重叠交易日计算。无重叠时显示未交叉核验。备用数据不改写主源、信号和样本外验证。主源完全中断后仍需有成功的历史快照供页面读取。
- flow 使用 AkShare 的东方财富个股历史资金流主力净额字段，单位元。按最新有效历史日期对齐，迟到标的显示缺失。同日覆盖下降或日期倒退时保留较好缓存。服务器限流时停止同源任务，等待冷却结束后再按需手动复核。该历史统计没有分钟级时效保证，不等同于扶摇客户端资金口径。
- all 按顺序执行以上两项。查询需要将自选代码发送给对应数据源。只在手动执行时请求，遵守数据服务许可。不会传入扶摇密钥。日线、资金流和最近任务诊断保存到 state/supplement-daily.json、state/supplement-flows.csv 和 state/supplement-status.json。退出码 2 表示存在失败或降级，请检查各来源记录。下次 live 发布后页面会显示来源和日期。
- 本地导入和在线补充并列显示，不混合求和。在线补充文件和个人授权文件均不提交 GitHub。离线模拟测试运行 `python3 tests/supplement_test.py`。

若已有授权的来源文件，运行 `python3 tests/flow_import.py 文件路径` 可在隔离临时目录通过实际 Release CLI 验证金额、覆盖、拒绝重复及导入失败回滚。默认读取 state/supplement-flows.csv，仅作为日级格式兼容性测试。脚本不访问网络，不改写当前账本或资金缓存，不证明其他来源已获授权。

### 备用日线时效

行情页按 i 核对备用序列最新日期、最近开高低收四价一致的交易日与本机核验时间。它们可能是三个不同的时点。备用序列含更新的记录时，即使过去多日价格一致，最新一天仍可能缺少主源交叉核对。没有可确认的供应商就绪时间时，日级实际延迟保持未知。

取得完整当日收盘证据后，若腾讯仅返回旧日期，补采会继续核对 BaoStock。按日期优先、同日保留更完整序列，第二个来源较旧或请求失败时保留有效的第一份。两者日期和长度均相同时优先腾讯。只使用完整单源序列，不拼接。逐股诊断保存在 state/supplement-daily-status.json，target 是本次已确认收盘的目标日，observed 只列通过校验的来源与其最后观察日。missing_close_day 表示某个来源未覆盖已确认收盘日，即使第二个来源补齐也保留降级记录和退出码 2。

补采输出的 daily_checks 逐股列出 checks。每个实际请求的来源分别记录本机完成时间 finished、通过校验的最新观察日 last_day 和落后已确认收盘日的自然日数 days_behind。周五至周一计 3 天。没有已确认目标日或没有有效返回时，差距为 null。该差距不表示接口延迟，finished 也不是供应商发布时间。保留旧缓存时，checks 仍描述本次实际尝试。

### 当日收盘证据

补充脚本按上海时间核验当天 15 点之后的独立收盘记录 state/YYYYMMDD-close.json，其次检查当天最新快照。每份记录单独核验，不拼接不同采集轮次。要求交易日历包含今天和计划中的下一交易日，收盘计划已确认且自选代码完整，逐股时间、最早批次时间、价格区间和正成交量都有效。已有同日完整收盘记录时，后续降级不会抹掉这项依据。旧日志只有筛选结论且缺少原始日历时不用于当日准入。

最近的本机补采诊断含 `close_verified`、`latest_allowed` 与 `close_evidence`，用于区分实际来源日期、允许的最晚日期和收盘证据时间。未通过时只允许昨天或更早的补充记录。该核验不改变原策略计划、审批和交易权限。

### 日线失败与降级

主源与每只证券的备用序列独立保存。若新请求超时、日期回退，或日期相同但历史条数减少，先尝试下一来源，仍无改善时保留有效的原序列。原序列需通过当前四价与时效检查。每个证券的采集时间单独保存，最近一次尝试及降级状态写入 state/supplement-daily-status.json，不会用本次尝试时间覆盖旧记录。

终端行情页选中代码可查看来源、交叉核验范围、实际采集时间与降级情况。浏览器在代码详情显示相同摘要。正在使用旧服务时，`./start.sh tui --offline` 可以用新版客户端只读核对本地记录。日线均为不复权，除权除息可能出现跳空。

## 同日补齐资金流

`./start.sh supplement fill` 只为当前已缓存的观察日补取缺失的自选与档位。初次取数仍用 `./start.sh supplement flow`。fill 优先缺少主力净额的代码，再检查分档不全的代码。冷却、没有目标日期或数据已完整时不访问来源。普通刷新也先查缺失项，避免重复消耗有限的请求次数。若不同批次日期不同，不将其合并。遇到同日主力金额修订且新记录缺少原有档位时，保留原记录。金额 0 是有效数值。

新版先以单次替换更新 state/supplement-flow-pair.json 内的成对数据，再导出旧版本兼容 CSV。观察日更新后，旧数据另存入 state/flow-archive。补充来源与本地授权文件保持完全分离，不用于价格推理。

补充资金流的最近刷新结果独立保存在 state/supplement-flow-status.json。检查时间、最近一次实际请求发起时间、本次请求次数和来源观察日分列。旧诊断没有精确请求时间，保持未知。供应商的实际就绪时间仍需单独取得。

触发限流、超时或连接失败时，立即停止该来源。首次限流冷却一小时，连续限流按 2、4、8、16、24 小时逐级延长，最多 24 小时。超时和连接失败不增加限流级别，等待时长至少一小时。flow、fill 与 all 中的资金任务共用这项限制。冷却结束不会自动发请求。

state/eastmoney-backoff.json 保存级别与截止时间，state/eastmoney.cooldown 用于兼容旧客户端。两者不一致时遵守较晚的截止时间，任一文件损坏会阻止请求。旧版有明确匹配的限流记录时可识别为第一级，只有时间戳时不推断历史次数。成功取得目标日期的有效数据且本轮同源无异常后重置级别。部分返回后又限流、未返回目标日期、冷却期间检查或已完整时执行零请求 fill 不会将级别清零。终端资金页与浏览器显示仍有效的冷却截止时间。在此期间不向来源发请求，已保存的观察日、金额和最近实际请求时间保持不变。冷却记录损坏或缓存批次矛盾会停止补采。即使主力净额相同，只要某档旧值发生修订且新记录缺少其他已知档位，就保留此前记录。不会用其他时点的数字填空。

## 导入前一次检查

```bash
./start.sh flows check
./start.sh flows check --details
./start.sh flows check --levels state/levels.csv --json
./start.sh flows check --main state/input.csv
./start.sh flows check --moneyflow state/moneyflow.csv 20261225
```

不带文件参数时，核对上述三个候选文件、已导入记录和补充来源。可选文件缺失标记为待提供，格式错误返回非零退出码。此命令不请求接口、不导入、不改动账本和原件，不读取其他目录里的文件。显式指定路径时只核对这一份。默认不打印自选代码、来源的自定义名称和金额，`--details` 列出缺少哪只证券的哪项数据。

每组独立计算。主力净额按证券计，分档按证券数乘四计。Tushare 导出核对主动买入和卖出，东方财富日级记录只核对主力和分档净额。字段齐全只表示该口径的列有值，不能证明外部授权、实时性或不同来源可比。不要提交个人文件或明细。

## 本地授权资金流文件

复制 examples/flows.csv 到 state 目录，再填写已有授权的数据。文件使用 UTF-8、逗号分隔、金额单位元。首列是来源名称，第二列为自选的完整代码，第三列为 YYYY-MM-DD 或带时区的 RFC3339 时间，末列为带正负号的主力净额。空白表示缺失，0 表示明确的零值。每份文件只允许同来源、同一时点，每个标的最多一行。单文件最大 64 KiB。

用 `./start.sh flows import state/input.csv` 校验和导入，用 `./start.sh flows` 查询。无效文件不会覆盖上一版。看板下一轮读取；日期级数据不估算分钟延迟。仅显示在本机，不进入自动模型任务和交易逻辑。原始文件请保存在被 Git 忽略的 state 目录。

## 分档资金证据

旧版主力净额 CSV 继续使用。新增长表模板 [examples/flow_levels.csv](../examples/flow_levels.csv)。一行对应一个证券和一个档位，tier 可为 super_large、large、medium、small。inflow_yuan 和 outflow_yuan 填非负绝对金额，net_yuan 可为负。三者同时提供时，流入减流出必须与净额在一分钱内相符。没有的字段留空，真实零填 0。不要根据主力净额猜测其他字段。与原模板一样，每份文件同来源、同时点、仅含当前自选。

```bash
# 只检查完整性和覆盖统计，不覆盖已有文件
./start.sh flows verify state/input.csv
./start.sh flows verify-levels state/levels.csv
# 仅在确认有权使用后导入
./start.sh flows import-levels state/levels.csv
# 隔离复核原始数据往返与失败回滚
python3 tests/levels_import.py state/levels.csv
```

同一类别、来源与时点的主力净额和分档记录并列显示。来源不一致或时点不一致时分组呈现。覆盖率以自选数量乘四为分母，流入、流出、净额分别统计。金额不跨来源汇总。verify 只输出时点与覆盖数，不能证明数据使用许可。带时区的时间可计算采集时差，日级日期只表示观察日，无法确定实际到达延迟。不要将私人原始输入提交到仓库。

`./start.sh supplement flow` 按可用字段增加独立的分档历史净额文件。补充数据不含分档流入与流出，不代表供应商端内实时数据。进入终端资金页或按 r 可重读本地文件。浏览器随新版采集服务更新。不会作为模型提示词或模拟交易输入。

## 已授权的 Tushare moneyflow 导出

仅处理自己获准在本机使用的导出文件。请把文件放在忽略目录 state 下。此功能不需要 Tushare 令牌，不访问网络。先用只读命令核对日期与字段覆盖，再决定是否导入。

```bash
./start.sh flows verify-moneyflow state/moneyflow.csv 20261225
./start.sh flows import-moneyflow state/moneyflow.csv 20261225
./start.sh tui flows --offline
```

原始文件是 UTF-8 CSV，最大 32 MiB。所需列见 [模板](../examples/moneyflow.csv)。额外列忽略，按当前自选过滤。若自选命中多日，必须显式指定其中一日。重复代码、同日重复行、异常金额、未来日期或缺少金额列会拒绝写入。导入只替换 state/local-moneyflow.csv，独立于通用授权模板和补充来源。

金额按 [Tushare 官方字段定义](https://tushare.pro/document/2?doc_id=170) 从万元换算为元，支持到人民币分。此处使用四档主动买入和卖出金额，不采用成交手数字段。净额另有口径，未由分档数字推导，不把 net_mf_amount 当作主力净流入。日级数据不含就绪时间。verify-moneyflow 不写入资金记录，也不能证明文件来源授权。运行 `python3 tests/moneyflow.py` 可对合成文件做隔离转换、回滚与终端验证。

## 本机逐股 JSON 快照

如果已有可在本机使用的授权导出，且各证券时间不同，可使用 [合成模板](../examples/tier_snapshots.json)。这是 Fins 的本地文件约定。四档金额字段参照[扶摇字段说明](https://fuyao.aicubes.cn/docs/api-reference/capital-flow/)，不代表提供方有可用的导出入口。Fins 不请求其受限接口。授权、取得方式和用途由文件使用者核实。

```bash
./start.sh flows check --snapshots state/snapshots.json
./start.sh flows verify-json state/snapshots.json
# 仅在确认授权和核对内容后执行
./start.sh flows import-json state/snapshots.json
./start.sh tui flows
```

UTF-8 文件上限 64 KiB。外层 source 是来源名称，snapshots 是记录数组。每条记录用 thscode 指明自选代码，data.timestamp 是该标的上海时点对应的 Unix 毫秒数。代码不得重复。四个对象分别为 super_large、large、medium、small。inflow_amount、outflow_amount 和 net_amount 均为元，缺失可留 null，真实零会计入覆盖。不要加入凭据、账户、请求编号或原始日志。

不同毫秒分组显示。覆盖分母为该时点的整组自选和四档。未知时间且无金额、已知时间但无金额的记录单列，不与有值记录合并。存在金额但无时点、时间超前超过 10 秒、负流入或流出、三项金额不符、重复自选、额外字段或符号链接会被拒绝。若全部记录无可用金额，预检报告缺口，导入不会覆盖原件。导入只替换 state/local-tier-snapshots.json，不覆盖通用 CSV、Tushare 或在线缓存，也不进入模型和模拟记账。预检不写文件。
