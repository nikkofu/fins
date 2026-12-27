# 运行、验收和恢复

[返回首页](../README.md) · [项目进度](https://github.com/nikkofu/fins/issues/7)

## 只读检查

```bash
./start.sh status
./start.sh doctor
./start.sh version
python3 scripts/session.py status
./start.sh tui health
```

`./start.sh status` 读取一次本机状态后即退出，不需要 API 密钥，不启动采集或模型。先看最近报价采集和下轮计划，再看模型运行与排队数量。休市采集可间隔一小时，模型运行数为零也可能是正常等待。无法核实最新研究轮次时显示未知。长测期间每分钟还有一次独立探测，时间连续性与价格刷新频率分开显示。预计结束时间按首条有效记录加 24 小时计算，窗口结束后仍须核查实际缺口。

服务、终端客户端和采样器可以属于不同的进程。先比较端口状态、采集时间和版本号，再决定是否需要恢复。休市按小时采集。切勿只为刷新浏览器而重启正在验收的服务。

### 本机工作目录隔离

同一台机器上若有多份检出，只有持有本目录写入锁，且服务返回的采集时点、计划和逐股报价与本机当日快照相符，终端和采样探测才接受这轮数据。否则终端只读本目录缓存，诊断会提示无法核对，采样不会把另一目录的服务计作在线。启动和更新期间，快照写入与服务发布之间可能短暂不一致。稍后重试或运行 `./start.sh doctor` 检查。

此机制用于避免误连其他工作区。服务仍使用固定的回环端口，同一台电脑上的其他进程可以直接访问该端口，不要将它暴露给其他设备。

## 启动与退出

完成配置后双击 Fins.command，或在项目目录执行 `./start.sh`。已有同目录的采集服务时，核对本目录写入锁、采集时间、原始报价和筛选计划后直接打开 http://127.0.0.1:17861/ ，不会新建采集进程。若尚无服务，将在前台启动 live，保留终端运行，Ctrl+C 停止。命令 `./start.sh live` 始终请求启动新采集进程，遇到已占用的写入锁即退出。只需要终端时可使用 `./start.sh tui`，或用 `./start.sh run` 做前台文本采集。

运行 `./start.sh doctor` 查看配置文件是否可读、服务版本、托管与采样锁、快照匹配和下轮采集时间。不检查密钥内容、不调用模型、不向行情接口发请求。已有写入者但服务不可用时，先核对是否运行了 run 或 once。若采集正处于发布快照的间隙，等待该轮完成后再试。

先确认一次采集的权限、时间、字段和额度。run 在前台循环，Ctrl+C 停止。每轮日历、热榜和快讯各一次，另加每个自选标的各一次，间隔两秒。上海时间默认盘前 10 分钟一次，盘中和 15:00 至 15:30 每 5 分钟一次，午休 15 分钟一次，盘后 30 分钟一次，夜间和日历确认的休市日每小时一次。临近时段切换时提前唤醒。按额度调整 fins.toml 并重启。失败指数退避，daily_limited 写入 state/quota，上海日期变化前不再请求。once 和 run 通过文件锁互斥。电脑休眠、断网或退出终端会影响覆盖。持续服务可用 macOS LaunchAgent，ProgramArguments 填 start.sh 绝对路径，设置 RunAtLoad 和 KeepAlive，先确认后台有钥匙串和 Documents 读取权限。未自动注册服务。

## 复现离线回归

需要预先安装带 rustfmt 和 Clippy 的 Rust 工具链、Python 3.12 或更新版本、Git 和 Google Chrome。若 Chrome 不在默认路径，设置 CHROME 为可执行文件绝对路径。首次执行 `cargo build --locked --release` 取得并缓存依赖。

```bash
./start.sh verify
```

该命令将 Git 跟踪的源码和样例复制到独立临时目录，以示例自选和合成记录运行 Rust、回环 HTTP、无头 Chrome、真实伪终端、历史账本、模拟 CLI、数据源和资金 CSV 验证。不会加载本地 .env、fins.toml、agents.toml 或个人 state，也不会拉取行情、调用真实模型或上传内容。临时目录没有 Git 提交标识，验收二进制版本应为 unverified。独立检查的编译结果不替换开发目录或托管服务。

## 离线全链路回归

执行 `FINS_CHECK_BROWSER=1 cargo test --locked --offline live::end_to_end::isolated_stack -- --exact`，可用 CHROME 指定浏览器。该测试在独立临时工作目录和随机回环端口中模拟收盘前、收盘确认、失败缓存、次日重新采集和跟踪到期。它使用真实 HTTP 响应和渲染代码，检查端口与 Host、敏感配置隔离、模型调用次数、账本、条件请求和关闭后的连接错误。未设置 FINS_CHECK_BROWSER 时仍验证 HTTP 和终端逻辑，但不启动 Chrome。

## 准备固定版本检查

需要 Python 3.12 以上、当前仓库的本地 Git 历史与已缓存的 Rust 依赖。若正在验收旧进程，使用 `python3 scripts/session.py status` 的 build 字段指定旧提交。`scripts/prepare_checks.py` 只从本地当前分支的可信祖先提交导出源码，离线生成独立调度测试和对应版本的页面回归文件，归档在 state/checks 下。它不会启动服务。每次更换待验版本后先准备对应检查文件。没有可验证的快照会记录失败，不会在开发目录运行测试。

## 固定服务版本和重新验收

**默认只在本机记录。** 仅当你明确希望向公开仓库 nikkofu/fins 的 #10 和 #7 发布运行汇总时，才在启动命令末尾加 `--sync`。该选项使用本机登录的 gh。已有会话的选项不会因升级代码而更改。`status` 的 sync 为 null 时，旧会话未记录发布选项或没有会话，不能据此断定不会发布。

在可信、已提交的工作树中执行。启动前先检查 `python3 scripts/session.py status`，若已有会话请先核对运行状态。已存在的服务不会自动升级。

```bash
cargo build --release --locked
build_id="$(./start.sh version)"
python3 scripts/prepare_checks.py "$build_id"
python3 scripts/release.py prepare
python3 scripts/release.py check "$build_id"
python3 scripts/session.py start --pin "$build_id" --window sample01
python3 scripts/session.py status
python3 scripts/soak.py --report --window sample01
```

prepare 保存只读本机二进制副本与内容摘要，不复制密钥、行情或研究配置。--pin 绑定服务二进制和回归文件，启动器仍使用当前工作目录的配置、脚本和账本。变更配置可能影响可比性。子进程重启时复核二进制，若文件不匹配将停止该次启动并记录错误。需回退时先明确停止原会话，使用已有的旧版本 ID 再启动。不要覆盖已有的 24 小时进度。

--window 后跟 1 至 30 个英文字母或数字，保留名 soak 不可用。新名字使用 state/window-名字.jsonl，原名字断点续采，已结束的名字不重跑。每次采样核对版本、服务与供电状态，每小时执行同一版本的独立测试。可在同版本服务已启动后单独使用 `python3 scripts/soak.py --window sample01 --expect "$build_id"`，不要同时再启用托管采样。

只有明确选择时才在独立验收命令末尾加入 --ac-only。它使用 macOS 的 caffeinate -s 选项，绑定采样进程且限于本次窗口的剩余时间，仅在外接电源时有效。不启用屏幕唤醒，不修改系统设置，不阻止合盖或主动关机。断电、休眠和网络故障仍需按真实缺口核验。正常运行不需要此参数。

## 日常后台运行

如果只需要持续采集与研究，执行 `python3 scripts/session.py start --service-only`。可用 `./start.sh status` 立即核对运行情况。想固定已验证的服务版本时，按上方步骤准备好副本和同版本检查文件，再执行以下命令。

```bash
python3 scripts/session.py start --service-only --pin "$(./start.sh version)"
./start.sh status
```

此模式保留服务异常退出后的恢复逻辑，不启动长测、Chrome 回归、电源断言或公开报告。不能与 `--window`、`--sync`、`--ac-only` 同用。既有托管会话不会被原地切换。运行中的验收应先核对实际结束点和汇总，待当前模型任务结束、确认无写入后再停旧会话并启动新版本。旧窗口文件不变，最近一次命名窗口在第 7 页单列为历史记录。日常服务可以调用本机已配置的模型，仍受预算限制。

## 独立后台会话

在已获项目目录访问权限的终端执行 `python3 scripts/session.py start`，用 `python3 scripts/session.py status` 检查，用 `python3 scripts/session.py stop` 停止。请先按上文准备对应版本的回归文件。启动器在独立会话中托管 live 和一次采样任务。默认只写本机报告。显式使用 `--sync` 时，结束后向 GitHub #10 和 #7 发布聚合指标。被托管的子进程异常退出后，主管进程等待 30 秒再尝试恢复。已有实例持锁时保持原实例，释放后才接管。stop 只停止托管的子进程。

此方式无需修改登录项或将密钥复制到其他目录。macOS 登录任务若显示 Operation not permitted，先检查实际工作目录和启动终端的访问权限。后台会话不会在退出用户会话、重启或系统休眠期间保证运行。state/session.log 记录本机启动与退出情况，勿公开。历史验收窗口应在停止采样后分别归档，不能删除缺口来拼接连续结果。

## 登录项与故障恢复

- 电脑唤醒后，调度器按墙钟时间检查截止点，最多再等待约 15 秒后发起过期轮次。浏览器断线时标记缓存并重试。前台运行时用 Ctrl+C 停止。
- macOS 可选登录启动先执行 `python3 scripts/login.py check`。停止已运行的前台服务后执行 `python3 scripts/login.py install`。此时不会自动弹浏览器，手动打开 http://127.0.0.1:17861/ 。使用 `python3 scripts/login.py status` 诊断、`python3 scripts/login.py remove` 移除。plist 只记录路径，不包含密钥。安装时应在当前用户的图形登录会话中，先确认钥匙串或 .env 可访问。
- 登录服务无响应时查看 state/login.log，检查 Documents 访问许可、端口冲突和 state/writer.lock 对应进程。文件锁随进程释放，不要靠删除锁文件启动第二个写入者。电脑关机或休眠期间无法采集。


|现象|下一次检查|
|---|---|
|本机服务不可用|确认 `python3 scripts/session.py status` 及 state/session.log，检查端口 17861、写入者和目录权限。前台运行结束后可重新执行 `./start.sh`。|
|服务在线但缓存时间不动|查看页面采集期限和 `./start.sh health`，先排查系统休眠、网络和额度状态。确认服务进程存活时，等待其退避或下个计划时点。|
|测试脚本报告缺少版本|使用当前服务的 12 位提交 ID 准备同版本回归输入。切勿把其他构建的结果复制到该版本目录。|
|写入进程意外结束|托管模式检查重启记录与 PID，前台模式检查当天账本后再启动。不要删除锁或预算记录。|
|错误日志含个人信息|仅在本机查看。向项目报告时只发检查项、版本、计数和脱敏错误类型。|

## 运行证据

24 小时采样还会每小时执行一次隔离的模拟调度测试，含失败、队列、超时、重复任务、审批及预算检查。使用预编译的同版本回归程序与临时模拟 CLI，未启用真实模型压测。--sync 会将窗口汇总提交到 #10 并在 #7 留下摘要。关闭采样进程或电脑休眠会影响覆盖。可重新运行原命令续采。GitHub 授权失效仅影响已选择的发布，报告不会自动关闭任务。

## 运行报告核验与补发

`python3 scripts/soak.py --report` 按采样起点划分 1440 个分钟桶，额外的结束点不计入覆盖。浏览器和隔离调度各需覆盖 24 个小时桶。报告保留最大空档、时钟回拨、离线、采集异常、耗时 P95 和残缺日志数。服务进程重启后分段计算 RSS 变化，缺失 PID 的旧记录不参与分段。历史文件字节数是磁盘占用。无真实模型进程观测时，CLI 内存保持未知。

pending 表示未满 24 小时，review 表示覆盖或运行指标需要复核，complete 表示自动检查未见缺口。报告不自动关闭 Issue。每个命名窗口使用 state/名字.complete 表示本地采样结束，state/名字.published 表示两个 Issue 均已同步。旧版 .sent 文件本身不能证明发布。是否满足验收条件看报告的 verdict 和 checks。

只读 `--report` 不能与 `--sync` 或 `--ac-only` 共用。若已选择公开汇总但 gh 暂不可用，托管器会重试。确认原采样器已退出，且使用同一窗口和原固定版本时，才可用 `python3 scripts/soak.py --window sample01 --expect "$build_id" --sync` 补发。未命名窗口可用 `python3 scripts/soak.py --sync`。补发核对本机和远端的 Issue 标记，已成功的报告不会重复发送。运行 `python3 tests/coverage_test.py` 可用合成时钟测试缺口、跨日与重启统计。

### 如何判读独立窗口

独立窗口额外核对在线响应的同步状态和到期信息、实际采集的 PID、RSS、请求量、降级标志、调度间隔，以及浏览器每个成功小时桶的内存样本。任一缺失会在 `checks` 中标出。页面可达但未同步的探测单独计为 `not_ready`。有真实模型子进程观测的采集轮数见 `cli_measured_cycles`。未观测到模型进程时无法确认该项，不为制造样本额外调用模型。

`./start.sh tui health` 将滚动 24 小时的服务与 CLI 进程统计放在上方。下方命名窗口显示起止时间、应采与实际分钟数、浏览器和采样器内存、缺测条数和电源采样。两个时段不一定重合。采样器内存按实测分段列出，不回填未测条目。外接电源标志与临时断言进程存活次数均为离散采样，不能据此证明主机从未休眠。

## 版本与连续性复核

`./start.sh version` 输出已编译的源码提交标识。构建时无法识别 Git 提交或编译输入尚未提交时，标为 unverified。输入包含 Rust 源码、Cargo 文件、构建脚本、网页、examples 目录、agents.example.toml 和 fins.example.toml。运行时私有配置不参与编译版本判断。提交号用于追溯源码，本身不证明运行配置、外部数据或工具链完全相同。单独执行 `python3 tests/build_test.py` 可在临时仓库核验已暂存、未暂存的改动及关联工作树。用 `python3 scripts/session.py status` 对照运行中的服务版本，编译新版不代表当前进程已更换。

升级旧采样格式时，`python3 scripts/soak.py --report` 保留原连续性窗口。首次探测到已同步、未超期、有版本标识的进程后，另从该点启动 state/release-soak.jsonl。使用 `python3 scripts/soak.py --report --release` 单独核验。两条记录共享后续探测，不叠加时长。若从一开始就是带版本标识的新采样，直接使用原窗口即可。

报告分别检查页面覆盖和真实采集截止时间。按上轮计划等待时间（最多一小时）、本轮采集耗时和两分钟容差检查间隔。缺少版本、存在混合版本、历史记录无计划等待时间或缺乏 CLI 样本均需复核。窗口结束后分别报告，GitHub 不会发布本机输入或研究明细。测试用 `python3 tests/window_test.py`，合成时钟只用于检查逻辑，不计入实际验收。

## 固定版本失败后的补测

若固定版本的首次回归发生失败，可在保留原采样的前提下运行 `python3 scripts/soak.py --recovery`，或让托管采样进程在启动时检测本机标记文件 state/recovery-window。与普通采样共用锁，不要并行启动。该模式在原始版本日志上追加真实探测直到第一次同时满足服务就绪、版本相同、浏览器与模拟调度通过且使用固定回归文件的记录之后满 24 小时。后续失败不会推迟起点或抹去失败。不同窗口共用真实时间，不累计为多天。

`python3 scripts/soak.py --report --recovery` 显示补测结果。补测以首个合格点所在的自然分钟为第一个桶，持续时间仍按精确时间戳计算，少于 86400 秒保持 pending。补测中任一离线、覆盖缺失、异常、测试失败、测试版本不符或进程切换均需人工复核。原始连续性与版本报告仍截取各自的首次完整窗口。补测结果需单独复查，不自动覆盖原有结论。合成回归为 `python3 tests/recovery_test.py`。

## 命名窗口内的模型用量

`python3 scripts/soak.py --window sample01 --report --audit` 在本机附加自动任务用量对账。命令不支持同时使用 --sync，采样结束后的公共报告也不包含账本资料。

- 窗口起点和最后一次实际探测限定本次范围，上限为 86400 秒。跨日读取上海自然日账本，按调用启动时刻归属。历史回执缺少启动时间时记录为 unassigned。落在部分覆盖的一秒内的启动记录单列 boundary，不推测归属。
- 窗口之前已启动的任务列入 before，结束后才启动的列入 after。窗口内已启动但尚未交回结果的任务只计预留。已失败但有完整回执的任务按实际用量计入。没有回执时实际消耗保持未知。
- attribution_complete 只表明账本记录能否按当前窗口分组，不表示调用都成功或资源采样通过。真实调用量、模拟调度回归、CLI 内存是不同证据。

### 区分采样器与服务内存

命名窗口的 sampler_rss_kib 按采样进程分段列出样本量、开始、末尾与峰值，单位 KiB。旧样本没有该字段的计入 unmeasured_sampler_samples，不能视作零用量。服务 RSS、浏览器测试进程树、真实 CLI 进程组和采样器的统计分别采集，不应简单相加当作常驻总量。采样器直接连接固定回环地址，不跟随重定向或使用代理。状态与版本信息只用来检查可用性，不保存原始响应。
