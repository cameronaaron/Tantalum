// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Picks the app a check runs. Checks use the test copy that
// macos/tests/test_copy.sh makes, never the packaged app. A check run out of
// work/dist/Tantalum.app leaves a windowless process that macOS counts as the
// running Tantalum, so opening the app brings nothing forward. The copy's
// bundle ID ends in ".test", which keeps the two apart; any other app is refused.
import { execFileSync } from "node:child_process";
import { join, resolve } from "node:path";

export const DEFAULT_TEST_APP = "work/test-dist/Tantalum Test.app";

export function testApp(arg) {
    const app = resolve(arg ?? DEFAULT_TEST_APP);
    let id;
    try {
        id = execFileSync(
            "/usr/libexec/PlistBuddy",
            ["-c", "Print :CFBundleIdentifier", join(app, "Contents/Info.plist")],
            { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] },
        ).trim();
    } catch {
        console.error(`no app at ${app}; make one with: sh macos/tests/test_copy.sh`);
        process.exit(2);
    }
    if (!id.endsWith(".test")) {
        console.error(
            `refusing ${app} (${id}): checks run the test copy, so they never ` +
                "stand in for the user's Tantalum. Make it with: sh macos/tests/test_copy.sh",
        );
        process.exit(2);
    }
    return app;
}
