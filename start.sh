#!/bin/bash
set -eu
export PATH="$PATH:$HOME/.local/bin:$HOME/.opencode/bin"
umask 077
cd "$(dirname "$0")"
if [[ -z ${FUYAO_API_KEY:-} && -f .env ]]; then
  while IFS= read -r line || [[ -n $line ]]; do
    if [[ $line == FUYAO_API_KEY=* ]]; then
      FUYAO_API_KEY=${line#*=}
      FUYAO_API_KEY=${FUYAO_API_KEY%$'\r'}
      break
    fi
  done < .env
fi
if [[ -z ${FUYAO_API_KEY:-} && ( ${1:-run} =~ ^(once|run|history|live|breadth)$ || ( ${1:-} == validate && ${2:-} == --refresh ) ) ]]; then
  FUYAO_API_KEY=$(/usr/bin/security find-generic-password -a "$USER" -s fins-fuyao -w 2>/dev/null) || {
    echo "请在项目根目录 .env 中填写 FUYAO_API_KEY" >&2
    exit 1
  }
fi
export FUYAO_API_KEY
if [[ $# -eq 0 ]]; then set -- live; fi
exec ./target/release/fins "$@"
