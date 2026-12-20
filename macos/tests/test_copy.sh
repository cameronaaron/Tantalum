#!/bin/sh
# Makes a copy of the packaged app for the headless checks, with its own
# bundle ID, so a check never looks like the user's running Tantalum to macOS.
# A check run out of work/dist/Tantalum.app would leave a windowless process
# that macOS counts as Tantalum, so opening the app brings nothing forward.
#
#   sh macos/tests/test_copy.sh [SOURCE.app] [COPY.app]
#
# Defaults: work/dist/Tantalum.app -> work/test-dist/Tantalum Test.app. The
# copy is an APFS clone, re-signed ad hoc with the same entitlements and
# flags, and its bundle ID gains ".test". Point the checks at the copy:
#
#   node macos/tests/autoplay.mjs "work/test-dist/Tantalum Test.app"
set -eu
src=${1:-work/dist/Tantalum.app}
dest=${2:-work/test-dist/Tantalum Test.app}
case "$dest" in
*.app) ;;
*) echo "the copy must be an .app: $dest" >&2; exit 1 ;;
esac
rm -rf "$dest"
mkdir -p "$(dirname "$dest")"
# macOS cp: -c clones on APFS (a GNU cp earlier on PATH has no -c).
/bin/cp -cR "$src" "$dest"
plist="$dest/Contents/Info.plist"
id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$plist")
/usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier $id.test" "$plist"
codesign --force --sign - --preserve-metadata=entitlements,flags "$dest"
codesign --verify --deep --strict "$dest"
echo "made $dest ($id.test)"
