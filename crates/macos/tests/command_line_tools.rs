//! Builds the Xcode stand-in from this Mac's real Command Line Tools and
//! uses it the way Chromium's build does: compile against the SDK it
//! exposes, archive with its `libtool`, link, inspect with its `nm`, and run.
#![forbid(unsafe_code)]
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::path::Path;
use std::process::Command;

use tantalum_macos::toolchain::{DEFAULT_CLT, REQUIRED_TOOLS, find_sdk, install_shim, missing_tools};

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{cmd:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_program_builds_and_runs_through_the_shim() {
    let clt = Path::new(DEFAULT_CLT);
    assert!(clt.is_dir(), "this test needs the Command Line Tools (`xcode-select --install`)");
    assert_eq!(missing_tools(clt), Vec::<String>::new());
    let sdk = find_sdk(clt).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let shim = dir.path().join("xcode_binaries");
    install_shim(&shim, clt, &sdk).unwrap();
    let dev = shim.join("Contents/Developer");
    let sysroot = dev.join(format!("Platforms/MacOSX.platform/Developer/SDKs/MacOSX{}.sdk", sdk.version));
    let bin = dev.join("Toolchains/XcodeDefault.xctoolchain/usr/bin");
    for t in REQUIRED_TOOLS {
        assert!(bin.join(t).is_file(), "{t}");
    }

    let src = dir.path().join("a.m");
    fs::write(
        &src,
        "#import <Foundation/Foundation.h>\nint helper(void);\n\
         int main(void) { @autoreleasepool { printf(\"%d %s\\n\", helper(), \
         NSProcessInfo.processInfo.processName.UTF8String); } return 0; }\n",
    )
    .unwrap();
    fs::write(dir.path().join("b.c"), "int helper(void) { return 42; }\n").unwrap();
    let clang = clt.join("usr/bin/clang");
    let obj = dir.path().join("b.o");
    let lib = dir.path().join("libb.a");
    let exe = dir.path().join("probe");
    run(Command::new(&clang).arg("-isysroot").arg(&sysroot).arg("-c").arg(dir.path().join("b.c")).arg("-o").arg(&obj));
    run(Command::new(bin.join("libtool")).arg("-static").arg("-o").arg(&lib).arg(&obj));
    run(Command::new(&clang)
        .arg("-isysroot")
        .arg(&sysroot)
        .arg("-B")
        .arg(&bin)
        .arg(&src)
        .arg(&lib)
        .args(["-framework", "Foundation", "-o"])
        .arg(&exe));
    assert!(run(Command::new(bin.join("nm")).arg(&exe)).contains("_helper"));
    assert_eq!(run(&mut Command::new(&exe)).trim(), "42 probe");
}
