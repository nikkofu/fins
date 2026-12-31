#!/bin/bash
set -eu
if [[ -n ${HOME:-} ]]; then
  export PATH="$PATH:$HOME/.local/bin:$HOME/.opencode/bin"
fi
umask 077
unset TDX_API_KEY
cd "$(dirname "$0")"
# 优先使用已满足 3.12+ 要求的 Python，避免环境里旧版 python3 排在前面时误判。
python_cmd() {
  local candidate
  for candidate in python3 python3.14 python3.13 python3.12; do
    if command -v "$candidate" >/dev/null 2>&1 && "$candidate" -c 'import sys; raise SystemExit(sys.version_info < (3, 12))' >/dev/null 2>&1; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  printf '%s\n' python3
}
if [[ ${1:-} == tdx ]]; then
  unset FUYAO_API_KEY TUSHARE_TOKEN GH_TOKEN GITHUB_TOKEN
  exec "$(python_cmd)" -I scripts/tdx_bridge.py run
fi
if [[ ${1:-} == keys ]]; then
  unset FUYAO_API_KEY
  exec "$(python_cmd)" -I scripts/key_status.py
fi
if [[ ${1:-} == acceptance ]]; then
  shift
  unset FUYAO_API_KEY TUSHARE_TOKEN GH_TOKEN GITHUB_TOKEN
  exec "$(python_cmd)" -B scripts/acceptance.py "$@"
fi
if [[ ${1:-} == verify ]]; then
  unset FUYAO_API_KEY
  exec "$(python_cmd)" scripts/verify.py
fi
if [[ $# -eq 0 || ${1:-} == open ]]; then
  code=0
  (unset FUYAO_API_KEY; exec ./target/release/fins attach) || code=$?
  if [[ $code -ne 75 ]]; then exit "$code"; fi
  set -- live
fi
if [[ ${1:-} == usage || ${1:-} == tui || ${1:-} == doctor ]]; then
  unset FUYAO_API_KEY
  exec ./target/release/fins "$@"
fi
if [[ ${1:-} == supplement ]]; then
  shift
  unset FUYAO_API_KEY
  if [[ ! -x state/providers/bin/python ]]; then
    echo "请先按 README 安装可选数据源" >&2
    exit 1
  fi
  exec state/providers/bin/python -I scripts/supplement.py "$@"
fi
binary=./target/release/fins
if [[ ${1:-live} == live && -n ${FINS_SESSION_BUILD:-} ]]; then
  [[ $FINS_SESSION_BUILD =~ ^[0-9a-f]{12}$ ]] || exit 2
  binary="./state/releases/$FINS_SESSION_BUILD/fins"
fi
if [[ ! ( $1 =~ ^(once|run|history|live|breadth)$ || ( $1 == validate && ${2:-} == --refresh ) ) ]]; then
  unset FUYAO_API_KEY
  exec "$binary" "$@"
fi
if [[ -z ${FUYAO_API_KEY:-} && -f .env ]]; then
  while IFS= read -r line || [[ -n $line ]]; do
    if [[ $line == FUYAO_API_KEY=* ]]; then
      FUYAO_API_KEY=${line#*=}
      FUYAO_API_KEY=${FUYAO_API_KEY%$'\r'}
      break
    fi
  done < .env
fi
if [[ -z ${FUYAO_API_KEY:-} ]]; then
  FUYAO_API_KEY=$(/usr/bin/security find-generic-password -a "$USER" -s fins-fuyao -w 2>/dev/null) || {
    echo "请在项目根目录 .env 中填写 FUYAO_API_KEY" >&2
    exit 1
  }
fi
export FUYAO_API_KEY
exec "$binary" "$@"
