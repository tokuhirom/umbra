//! BLE の代わりに、別のプログラムを通して相手とつなぐ。
//!
//! 標準入力と標準出力で、長さ (2 バイト、リトルエンディアン) に続けてその長さのデータをやりとりする。
//! つながったら、向こうが最初に 1 回で書き込める長さ (2 バイト) を送る。それより後のデータは、こちらからが
//! GATT の書き込み、向こうからが通知になる。標準入力を閉じると切断する。

use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use umbra_hal::BleLink;

/// 切断を待つ時間の上限。
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

pub struct ProcessLink {
    child: Child,
    input: Option<ChildStdin>,
    frames: Receiver<Vec<u8>>,
    max_write_len: usize,
}

impl ProcessLink {
    /// `command` をシェルで動かす。つながるのは待たない。
    pub fn start(command: &str) -> io::Result<Self> {
        let mut child = Command::new("sh")
            .args(["-c", command])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = child.stdout.take().expect("piped");
        let (sender, frames) = channel();
        thread::spawn(move || {
            while let Ok(frame) = read_frame(&mut output) {
                if sender.send(frame).is_err() {
                    break;
                }
            }
        });
        Ok(Self { input: child.stdin.take(), child, frames, max_write_len: 0 })
    }

    /// つながったか。相手が見つからないまま終わったらエラーにする。
    pub fn is_ready(&mut self) -> io::Result<bool> {
        if self.max_write_len == 0
            && let Some(frame) = self.next()?
        {
            let len = frame.try_into().map_err(|_| io::ErrorKind::InvalidData)?;
            self.max_write_len = u16::from_le_bytes(len).into();
        }
        Ok(self.max_write_len > 0)
    }

    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        match self.frames.try_recv() {
            Ok(frame) => Ok(Some(frame)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(io::ErrorKind::NotConnected.into()),
        }
    }
}

fn read_frame(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0; 2];
    from.read_exact(&mut len)?;
    let mut frame = vec![0; u16::from_le_bytes(len).into()];
    from.read_exact(&mut frame)?;
    Ok(frame)
}

impl BleLink for ProcessLink {
    type Error = io::Error;

    fn max_write_len(&self) -> usize {
        self.max_write_len
    }

    fn can_write(&mut self) -> bool {
        true
    }

    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let input = self.input.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let len = u16::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        input.write_all(&[&len.to_le_bytes(), data].concat())
    }

    fn poll_notification(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        let Some(frame) = self.next()? else { return Ok(None) };
        let to = buf.get_mut(..frame.len()).ok_or(io::ErrorKind::InvalidData)?;
        to.copy_from_slice(&frame);
        Ok(Some(frame.len()))
    }
}

impl Drop for ProcessLink {
    fn drop(&mut self) {
        drop(self.input.take());
        let started = Instant::now();
        while let Ok(None) = self.child.try_wait() {
            if started.elapsed() > CLOSE_TIMEOUT {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait<T>(mut poll: impl FnMut() -> io::Result<Option<T>>) -> io::Result<T> {
        for _ in 0..1000 {
            if let Some(value) = poll()? {
                return Ok(value);
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("no answer");
    }

    #[test]
    fn exchanges_frames_with_a_program() {
        // 書き込める長さとして 244 を知らせた後、受け取ったものをそのまま返す
        let mut link = ProcessLink::start(r"printf '\002\000\364\000'; exec cat").unwrap();
        wait(|| Ok(link.is_ready()?.then_some(()))).unwrap();
        assert_eq!(link.max_write_len(), 244);
        link.write(b"hello").unwrap();
        let mut buf = [0; 16];
        let len = wait(|| link.poll_notification(&mut buf)).unwrap();
        assert_eq!(&buf[..len], b"hello");
    }

    #[test]
    fn notices_when_nobody_is_found() {
        let mut link = ProcessLink::start("exit 1").unwrap();
        assert!(wait(|| Ok(link.is_ready()?.then_some(()))).is_err());
    }
}
