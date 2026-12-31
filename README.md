# Fins · 个人 A 股研究工作台

[项目进度与验收](https://github.com/nikkofu/fins/issues/7) · [终端快捷键](docs/terminal.md) · [模型与预算](docs/agents.md) · [数据来源](docs/data.md) · [复盘与模拟](docs/research.md) · [运行和恢复](docs/operations.md)

Fins 在本机按上海交易时段采集自选行情、新闻和热榜，核验收盘条件，记录下一交易日需要观察的价格与反例。Rust 服务提供只读浏览器看板和终端客户端。十一种研究角色使用本地规则，可按需调用已登录的 Codex、AGY 或 OpenCode。示例默认关闭模型推理。

**仅用于研究和模拟，无券商订单接口。** 轮询可能漏掉两次采样间的波动，日线触及阈值也不保证成交。

## 本机密钥

项目根目录的 `.env` 每行填写一项，不加引号，不要提交。已有文件时只改对应行。首次使用可执行 `cp -n .env.example .env && chmod 600 .env`。

```dotenv
FUYAO_API_KEY=
TDX_API_KEY=
```

`./start.sh keys` 只显示是否填写，不联网，不打印内容。同花顺扶摇使用第一项。第二项用于 `./start.sh tdx` 启动通达信订阅和终端。[本机安装与安全说明](docs/alerts.md#通达信行情订阅)。[通达信官方 SDK](https://help.tdx.com.cn/quant/docs/markdown/mindoc-1hjbgqpdhv114.html) 的后台模式需要数据服务 Key，填写 Fins 配置不会自动登录 SDK。

## 首次运行

目标环境为 macOS，需有支持 Rust 2024 和标准库文件锁的近期 Rust 工具链、Git、系统 curl。下列命令在仓库根目录执行。演示不使用密钥，不写行情或账户。

```bash
cargo build --release --locked
./start.sh tui --demo
```

演示在内存中生成虚构代码，按 **Enter** 查看日 K，**2** 查看用量，**3** 查看任务，**6** 后按 **Enter** 查看历史验证。按 **q** 退出。无需创建配置或连接服务。

开始个人研究前执行 `cp -n fins.example.toml fins.toml`。编辑 [配置示例](fins.example.toml) 的本地副本 `fins.toml` 设置自选和筛选参数。创建空白密钥文件时使用 `(umask 077; cp -n .env.example .env)`。在本机 `.env` 填入一行 `FUYAO_API_KEY=你的实际密钥`，不添加引号或空格。也可使用环境变量或 [macOS 钥匙串](docs/data.md)。

## 打开工作台

双击 `Fins.command` 或运行 `./start.sh`。首次启动会在前台采集并打开 [本机看板](http://127.0.0.1:17861/)。已有同目录服务时复用原进程。前台运行时保留这个终端，另开终端使用交互命令。

|想做什么|命令|
|---|---|
|日常后台运行，不启动长测| `python3 scripts/session.py start --service-only` |
|快速确认后台进度、下一轮与剩余时间| `./start.sh status`，显示后退出 |
|浏览合成样本，不接触本机数据| `./start.sh tui --demo` |
|[免费盯盘和异动提醒](docs/alerts.md)| `./start.sh tui --fast`，按 d 看五档盘口，按 p 对比自选，按 g 准备 AI 提问 |
|[通达信分笔、历史日线和所属板块](docs/alerts.md#通达信分笔日线和板块)| `./start.sh tdx`，选股后按 Shift+T，Tab 切换 |
|补齐新股资料| 通达信模式按 n 添加后自动补查，@ 打开 Chat，/data 查看进度，/refresh 手动重查 |
|选择 AI 服务、模型和分析深度| 股票上按 @，再按 Enter 打开中文菜单。有草稿时按 Tab。 |
|多日开盘突破回测| `./start.sh tdx`，行情列表按 Shift+V，PgDn 翻阅，g 预览 AI 复核 |
|开盘区间回放| 1 分钟图按 Shift+R，左右键回看，g 预览 AI 复核 |
|分时图和分钟 K 线| 行情页 Enter 后用 [ ] 切换，覆盖 1、5、15、30、60 分钟 |
|行业与概念| 行情页 Shift+B，Tab 切换分类，按自选成交额排序 |
|比较多只股票| 在 Chat 输入 `/compare 600000 000001`，预览后输入 `/send` |
|浏览自选、行情与信号| `./start.sh tui`，按 Enter 查看日 K，按 i 核验来源 |
|单股研究与对话| 选中股票按 @ 或 F2，F3 换角色，F4 换模型，/help 查看工具 |
|按角色核对调用、预留和 Token| `./start.sh usage`，按 Enter 展开 |
|对比七日模型用量、超时和超预留| `./start.sh usage --week`，按 w 返回单日 |
|筛选快讯或任务| `./start.sh tui news` 或 `./start.sh tui agents`，按 / 搜索 |
|一屏核对受测版本、用量和资源缺口| `./start.sh acceptance` |
|逐小时核对采集失败、降级和各进程内存| `./start.sh acceptance --hours` |
|定位漏采分钟，查看同一时间的 Mac 休眠记录| `./start.sh acceptance --sleep-events` |
|核对采集与验收覆盖| `./start.sh tui health` |
|查看指定日期证据| `./start.sh tui history 20261225` |
|查看 T+1 收盘简报与证据缺口| `./start.sh brief`，终端第 6 或 8 页按 b |
|查看最近确认的收盘计划| `./start.sh close` |
|对照只用开盘报价的模拟配对| `./start.sh validate --opening` |
|看固定实验之后实际保存的 T+1 计划与复核结果| `./start.sh validate --forward`，终端第 6 页按 f |
|重算当前留出实验并查看日期敏感度| `./start.sh validate --check` |
|检查资金样本和缺口| `./start.sh flows check`，加 `--details` 看逐档缺失 |
|比较次日轮询记录与历史日线| `./start.sh followup` |
|查看模拟持仓及成交| `./start.sh tui paper`，只读核对用 `./start.sh paper audit` |
|排查模型未运行、冷却和剩余额度| `./start.sh doctor --models` |
|诊断服务与客户端版本| `./start.sh doctor` |

终端中按 **1–9** 切页，↑ ↓ 选择，? 查看帮助，q 退出。仅查看本地缓存可加 `--offline`。需要脚本输出时用 `./start.sh usage --json`。前台采集用 Ctrl+C 停止，退出 TUI 不影响后台进程。

## 配置与安全

- [启用研究模型](docs/agents.md) 前先检查数据许可、提供方费用和本机 CLI 权限。模型任务会把选定的证据发送给对应服务。缺失的回执保持未知。
- [补充来源与授权文件](docs/data.md) 单独管理。成交额不能推断资金净流入。外部数据可能限流或延迟，确认观察日期、完整性及口径后再使用。
- [研究规则与样本外验证](docs/research.md) 说明信号、次日观察、模拟持仓和回放假设。审批只针对研究任务。
- 不提交 `.env`、`fins.toml`、`agents.toml`、`state/` 或模型记录。看板仅监听本机回环地址，同机进程可能读取研究数据，勿转发端口。
- [长期运行与故障排查](docs/operations.md) 提供独立会话、可选登录项、版本固定和 24 小时验收步骤。新版托管采样默认只写本机，显式传入 `--sync` 会向本项目公开 Issues 发布汇总，使用前确认 GitHub 身份与发布范围。

## 验证开发版本

本机安装 Python 3.12+、Chrome、rustfmt 和 Clippy 并缓存 Rust 依赖后，运行 `./start.sh verify`。检查使用独立临时目录、合成数据、模拟 CLI 和回环端口，完成后删除临时目录。真实数据授权、费用回执和长时间运行需要分别核验。

[Apache License 2.0](LICENSE)
