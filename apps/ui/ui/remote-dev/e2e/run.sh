#!/bin/zsh
# Build the UI for the local relay origin, start the dev stack, run the browser check, stop everything.
#   CDP_DRIVER=/abs/path/cdp.mjs E2E_BASE=19262 E2E_CDP=9561 remote-dev/e2e/run.sh
set -u
here=${0:A:h}
ui=${here:h:h}
base=${E2E_BASE:-19262}
out=${E2E_UI_DIR:-${TMPDIR:-/tmp}/pm-remote-e2e-ui}
(cd $ui && REMOTE_OUT_DIR=$out REMOTE_RELAY_ORIGIN=http://127.0.0.1:$base node_modules/.bin/vite build --config vite.remote.config.ts >/dev/null) || exit 1
log=${TMPDIR:-/tmp}/pm-remote-dev-stack.log
(cd $ui && REMOTE_UI_DIR=$out node remote-dev/dev-stack.ts --base $base > $log 2>&1 &)
for i in {1..60}; do grep -q READY $log 2>/dev/null && break; sleep 0.5; done
grep -q READY $log || { cat $log; pkill -f remote-dev/dev-stack.ts; exit 1; }
(cd $here && node e2e.mjs)
rc=$?
pkill -f remote-dev/dev-stack.ts
sleep 1
exit $rc
