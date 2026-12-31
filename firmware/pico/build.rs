use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo::rustc-link-search={}", std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo::rerun-if-changed=memory.x");
    println!("cargo::rustc-link-arg-bins=--nmagic");
    println!("cargo::rustc-link-arg-bins=-Tlink.x");

    // 無線チップの設定値を、1 行ごとに 0 で区切り、最後に 0 を続けた形にする
    println!("cargo::rerun-if-changed=cyw43/nvram.txt");
    let text = std::fs::read_to_string("cyw43/nvram.txt").unwrap();
    let mut nvram = text.lines().map(|line| format!("{line}\0")).collect::<String>();
    nvram.push('\0');
    while nvram.len() % 4 != 0 {
        nvram.push('\0');
    }
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("nvram.bin"), nvram).unwrap();

    // 止まった場所を調べるときに、どのソースから作ったかが分かるようにする
    let git = Command::new("git").args(["rev-parse", "--short=10", "HEAD"]).output();
    let commit = git.ok().filter(|o| o.status.success()).map(|o| o.stdout).unwrap_or_default();
    println!("cargo::rustc-env=UMBRA_COMMIT={}", String::from_utf8_lossy(&commit).trim());
    println!("cargo::rerun-if-changed=../../.git/logs/HEAD");
}
