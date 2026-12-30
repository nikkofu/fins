"""Check local credential slots without importing an SDK or contacting a provider."""
from pathlib import Path
import stat

def report(path):
    try:
        meta = path.lstat()
        if not stat.S_ISREG(meta.st_mode) or meta.st_size > 65536:
            return ["请检查 .env 文件类型和大小"]
        if meta.st_mode & 0o077:
            return ["请先执行 chmod 600 .env 保护密钥"]
        lines = path.read_bytes().splitlines()
    except FileNotFoundError:
        lines = []
    except OSError:
        return ["无法读取 .env，请检查文件权限"]
    result = []
    for label, key in (("同花顺扶摇", "FUYAO_API_KEY"), ("通达信", "TDX_API_KEY")):
        prefix = (key + "=").encode()
        matches = [s[len(prefix):] for s in lines if s.startswith(prefix)]
        if len(matches) > 1:
            status = "重复填写"
        elif not matches or not matches[0]:
            status = "未填写"
        elif not all(33 <= c <= 126 for c in matches[0]) or matches[0][:1] in (b"'", b'"'):
            status = "请去掉空格或引号，并检查格式"
        else:
            status = "已填写"
        result.append(f"{label}  {key}  {status}")
    return result

if __name__ == "__main__":
    print(*report(Path(".env")), sep="\n")
    print("只检查本机文件，不验证账号权限。用 ./start.sh tdx 打开通达信行情。")
