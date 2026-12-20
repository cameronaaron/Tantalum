#!/bin/sh
# Reopening from the Dock with no window open must not crash.
#
# The browser starts with no window, then gets the reopen event the Dock
# sends, three times. Opening the first window rebuilds the History menu for
# the profile, which crashed when a patch added an item the menu's allowlist
# did not know. Runs the test copy (macos/tests/test_copy.sh) with a
# throwaway profile; `open -g` keeps it from taking focus.
set -eu

app="${1:-work/test-dist/Tantalum Test.app}"
id=$(defaults read "$(cd "$(dirname "${app}")" && pwd)/$(basename "${app}")/Contents/Info.plist" CFBundleIdentifier)
dir=$(mktemp -d "${TMPDIR:-/tmp}/tantalum-reopen.XXXXXX")
trap 'kill "${pid}" 2>/dev/null || true; rm -rf "${dir}"' EXIT

"${app}/Contents/MacOS/Tantalum Browser" --user-data-dir="${dir}/profile" --use-mock-keychain \
    --no-first-run --no-startup-window >"${dir}/log" 2>&1 &
pid=$!
sleep 10
for n in 1 2 3; do
    open -g -b "${id}"
    sleep 6
    if ! kill -0 "${pid}" 2>/dev/null; then
        wait "${pid}" && status=0 || status=$?
        echo "not ok: the browser exited with status ${status} after reopen ${n}" >&2
        exit 1
    fi
done
echo "ok: the browser survived three reopens with no window open"
