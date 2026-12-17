#!/bin/bash
# Runs a command and shows its result on the summary page of the GitHub run.
log=$(mktemp)
"$@" 2>&1 | tee "$log"
code=${PIPESTATUS[0]}
note() { # kind, title, text from stdin
    local text
    text=$(head -c 3500 | sed 's/%/%25/g' | awk '{printf "%s%%0A", $0}')
    echo "::$1 title=$2::$text"
}
if [ "$code" = 0 ]; then
    grep -E "^ok: |^screen |test result|Finished" "$log" | note notice "Passed: $*"
else
    { grep -E "^error|panicked|FAILED" -A6 "$log" | head -60; grep -E "^ok: " "$log" | tail -3; } | note error "Failed: $*"
    [ -n "$SM_LOG" ] && tail -25 "$SM_LOG" | note error "App log"
fi
exit "$code"
