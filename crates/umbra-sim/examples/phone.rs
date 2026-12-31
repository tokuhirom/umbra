//! 受信アプリの代わり。標準入力に届いた書き込みをフォルダに保存し、返事を標準出力に出す。
//!
//! 形式は umbra-sim の `--link` と同じ。BLE の試験 (firmware/ble/e2e) で使う。

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use umbra_gate::Gate;

#[path = "../src/disk.rs"]
#[allow(dead_code)]
mod disk;

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1).map(PathBuf::from);
    let (Some(vault), Some(private)) = (args.next(), args.next()) else {
        eprintln!("usage: phone <vault> <private>");
        std::process::exit(2);
    };
    let private = disk::DiskStorage::new(private);
    let mut gate = Gate::new(disk::DiskStorage::new(vault), private)?;
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    let mut len = [0; 2];
    while input.read_exact(&mut len).is_ok() {
        let mut frame = vec![0; u16::from_le_bytes(len).into()];
        input.read_exact(&mut frame)?;
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
        if let Some(reply) = gate.receive(&frame, unix.as_secs(), 540) {
            let mut buf = [0; 512];
            let len = reply.encode(&mut buf).map_err(|_| io::ErrorKind::InvalidData)?;
            output.write_all(&(len as u16).to_le_bytes())?;
            output.write_all(&buf[..len])?;
            output.flush()?;
        }
    }
    Ok(())
}
