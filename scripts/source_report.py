"""Local-only request accounting. Never propagate unknown labels from logs."""
from collections import Counter

NAMES = dict(calendar="日历", quotes="自选行情", headlines="快讯", heat="热榜",
             history="日线", breadth="市场扫描", other="其他")
ERRORS = dict(client="本机请求", dns="域名解析", connect="连接", timeout="超时",
              tls="TLS（旧版未细分）", tls_handshake="TLS 握手", certificate="证书校验或读取",
              transport="传输中断", size="响应过大", payload="格式", quota="日额度",
              rate="限流", auth="认证", permission="权限", not_ready="数据未就绪",
              provider="接口错误", network="网络")
FIELDS = ("attempts", "success", "retries", "retry_success")


def classification(batch, expected):
    if type(expected) is not int or not 0 <= expected <= 1000 or not isinstance(batch, dict):
        return "invalid"
    total = retries = 0
    unknown = False
    for name, row in batch.items():
        unknown |= name not in NAMES
        if not isinstance(row, dict) or set(row).difference(FIELDS, {"failures"}):
            return "invalid"
        failures = row.get("failures")
        if not isinstance(failures, dict) or not {"attempts", "success"} <= row.keys():
            return "invalid"
        if any(type(n) is not int or n < 1 for n in failures.values()):
            return "invalid"
        unknown |= bool(failures.keys() - ERRORS.keys())
        a, ok, retry, recovered = (row.get(k, 0) for k in FIELDS)
        if any(type(n) is not int or n < 0 for n in (a, ok, retry, recovered)):
            return "invalid"
        if not a or a != ok + sum(failures.values()) or recovered > min(ok, retry):
            return "invalid"
        if retry and (name not in ("calendar", "quotes") or
                      not failures.keys() & {"dns", "connect", "timeout", "transport"} or
                      2 * retry - recovered > a - ok):
            return "invalid"
        total += a
        retries += retry
    if retries > 1 or total != expected:
        return "invalid"
    return "unknown" if unknown else "measured"


def summarize(runs):
    counts = Counter()
    attributed = Counter()
    sources = {}
    for cycle in runs:
        kind = classification(cycle["by_source"], cycle["requests"]) if "by_source" in cycle else "legacy"
        counts[kind] += 1
        attributed[kind] += cycle["requests"]
        if kind != "measured":
            continue
        for name, row in cycle["by_source"].items():
            group = sources.setdefault(name, dict.fromkeys(FIELDS, 0))
            for field in FIELDS:
                group[field] += row.get(field, 0)
            group.setdefault("failures", Counter()).update(row["failures"])
    kinds = ("measured", "legacy", "invalid", "unknown")
    return dict(cycles={k: counts[k] for k in kinds}, requests={k: attributed[k] for k in kinds},
                by_source=sources, total=sum(attributed.values()))


def render_sources(summary):
    c = summary["cycles"]
    print(f"来源请求   共 {summary['total']} 次   已核对 {c['measured']} 轮   旧版未测 {c['legacy']}   "
          f"异常 {c['invalid']}   未知类别 {c['unknown']}")
    for key, row in sorted(summary["by_source"].items()):
        reasons = "  ".join(f"{ERRORS[k]} {n}" for k, n in sorted(row["failures"].items()))
        print(f"  {NAMES[key]}   成功 {row['success']}/{row['attempts']}   "
              f"其中重试成功 {row['retry_success']}/{row['retries']}   {reasons}".rstrip())
