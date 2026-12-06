#!/bin/zsh
# pipelines.sh [msl dir]: every fragment entry shadercheck2 wrote ($TMPDIR/shadercheck2-msl by default) built into a
# real Metal render pipeline with a vertex entry of the same file that links with it (mh.swift), so Apple's GPU
# backend compiles it, as a game on a Mac does. Prints OK or FAIL per fragment; exits 1 on any FAIL.
# A crash of Apple's compiler shows as "XPC_ERROR_CONNECTION_INTERRUPTED" (and a MTLCompilerService .ips in
# ~/Library/Logs/DiagnosticReports). Mac only; never runs the game.
set -u
H=${0:A:h}; M=${1:-${TMPDIR%/}/shadercheck2-msl}
[[ -x $H/mh && $H/mh -nt $H/mh.swift ]] || xcrun swiftc -O $H/mh.swift -o $H/mh || exit 2
bad=0; n=0
for fr in $M/*.metal; do
  grep -q '^fragment ' $fr || continue
  base=${fr:t}; file=${base%.*.metal}; res="FAIL no vertex entry links with it"
  for vt in $M/$file.*.metal; do
    grep -q '^vertex ' $vt || continue
    res=$($H/mh $vt $fr 2>&1 | head -1)
    [[ $res == OK* || $res == *XPC* ]] && break
  done
  n=$((n + 1))
  if [[ $res == OK* ]]; then echo "ok   $base (${${res#OK }%% *} s)"; else bad=$((bad + 1)); echo "FAIL $base: ${res:0:200}"; fi
done
echo "$n fragments, $bad failed"
(( bad == 0 ))
