#!/bin/zsh
# Real-stack browser check of the phone web client at 375 px: real relay (library), real UiServer, real RemoteLink
# (crates/pm-remote/examples/remote_dev_desktop.rs). Builds the web client to apps/ui/dist/remote-ui for the local relay
# origin, runs the example, drives headless Chrome through e2e.mjs, stops everything, then rebuilds the default build.
#   CDP_DRIVER=/abs/path/cdp.mjs E2E_BASE=19271 E2E_CDP=9571 E2E_SHOTS=/abs/dir remote-dev/e2e/run.sh
set -u
here=${0:A:h}
ui=${here:h:h}
root=${ui:h:h:h}
base=${E2E_BASE:-19271}
export PATH=$HOME/.cargo/bin:$PATH
(cd $root && cargo build -p pm-remote --example remote_dev_desktop 2>&1 | tail -3) || exit 1
(cd $ui && REMOTE_RELAY_ORIGIN=http://127.0.0.1:$base node_modules/.bin/vite build --config vite.remote.config.ts >/dev/null) || exit 1
log=${TMPDIR:-/tmp}/pm-remote-dev-desktop.log
(cd $root && nohup target/debug/examples/remote_dev_desktop --base $base > $log 2>&1 &)
for i in {1..60}; do grep -q READY $log 2>/dev/null && break; sleep 0.5; done
grep -q READY $log || { cat $log; pkill -f "remote_dev_desktop --base $base"; exit 1; }
(cd $here && node e2e.mjs)
rc=$?
curl -s -XPOST localhost:$((base+4))/quit >/dev/null
sleep 1
pkill -f "remote_dev_desktop --base $base" 2>/dev/null
(cd $ui && node_modules/.bin/vite build --config vite.remote.config.ts >/dev/null)
exit $rc
