use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=native/session.c");
    println!("cargo:rerun-if-changed=native/client.c");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let helper = out.join("session");
    let client = out.join("client.o");
    assert!(
        Command::new("/usr/bin/clang")
            .args([
                "-std=c11",
                "-fblocks",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-Os",
                "-c",
                "native/client.c",
                "-o"
            ])
            .arg(&client)
            .status()
            .unwrap()
            .success()
    );
    println!("cargo:rustc-link-arg={}", client.display());
    let built = Command::new("/usr/bin/clang")
        .args([
            "-std=c11",
            "-D_DARWIN_C_SOURCE",
            "-fblocks",
            "-Os",
            "-Wall",
            "-Wextra",
            "-Werror",
            "native/session.c",
            "-framework",
            "SystemConfiguration",
            "-framework",
            "CoreFoundation",
            "-o",
        ])
        .arg(&helper)
        .status()
        .expect("macOS Command Line Tools required");
    assert!(built.success(), "session helper build failed");
    let result = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(&helper)
        .output()
        .unwrap();
    assert!(result.status.success());
    let hash = std::str::from_utf8(&result.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
    println!("cargo:rustc-env=SESSION_SHA256={hash}");
}
