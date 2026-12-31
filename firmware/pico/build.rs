use std::process::Command;

fn main() {
    println!("cargo::rustc-link-search={}", std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo::rerun-if-changed=memory.x");
    println!("cargo::rustc-link-arg-bins=--nmagic");
    println!("cargo::rustc-link-arg-bins=-Tlink.x");

    // 止まった場所を調べるときに、どのソースから作ったかが分かるようにする
    let git = Command::new("git").args(["rev-parse", "--short=10", "HEAD"]).output();
    let commit = git.ok().filter(|o| o.status.success()).map(|o| o.stdout).unwrap_or_default();
    println!("cargo::rustc-env=UMBRA_COMMIT={}", String::from_utf8_lossy(&commit).trim());
    println!("cargo::rerun-if-changed=../../.git/logs/HEAD");
}
