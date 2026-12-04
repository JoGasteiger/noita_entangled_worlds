#!/usr/bin/env bash
# Syntax-check all Lua in quant.ew with LuaJIT (Noita's runtime), then run luacheck on given files (or none).
# Usage: dev_notes/check_lua.sh [files-for-luacheck...]
REPO="${REPO:-$(cd "$(dirname "$0")/.." && pwd)}"
docker run --rm -v "$REPO:/repo:ro" -w /repo ew-lua sh -c '
fail=0
for f in $(find quant.ew -name "*.lua"); do
  out=$(luajit -bl "$f" >/dev/null 2>&1 || luajit -e "assert(loadfile(\"$f\"))" 2>&1) || { echo "SYNTAX: $out"; fail=1; }
done
[ $fail = 0 ] && echo "syntax ok"
if [ $# -gt 0 ]; then luacheck --no-max-line-length --allow-defined --no-unused-args --globals ctx --std luajit "$@" | grep -v "accessing undefined variable" ; fi
' sh "$@"
