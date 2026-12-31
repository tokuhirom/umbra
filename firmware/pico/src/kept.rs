//! 再起動しても消えない RAM に置く、ログと、止まった理由。電源を切ると消える。

use alloc::string::String;
use core::fmt::{self, Write};
use core::mem::MaybeUninit;

const MAGIC: u32 = 0x756d_6272;
const LOG_LEN: usize = 8192;
/// 続けてこれだけ、起動してすぐに止まったら、書き込みモードに入る。
const MAX_FAILURES: u32 = 3;

struct Kept {
    magic: u32,
    /// 起動してすぐに止まった回数。
    failures: u32,
    crash_len: usize,
    crash: [u8; 512],
    /// これまでに書いたバイト数。`log` の中では `LOG_LEN` で割った余りの場所になる。
    written: usize,
    log: [u8; LOG_LEN],
}

#[unsafe(link_section = ".uninit.kept")]
static mut KEPT: MaybeUninit<Kept> = MaybeUninit::uninit();

fn with<T>(work: impl FnOnce(&mut Kept) -> T) -> T {
    critical_section::with(|_| {
        // SAFETY: 割り込みを止めている間だけ使う (2 つ目のコアは動かしていない)。どの項目も、
        // どんなビットの並びでも正しい値になる
        let place = &raw mut KEPT;
        let kept = unsafe { (*place).assume_init_mut() };
        let valid = kept.magic == MAGIC && kept.crash_len <= kept.crash.len();
        if !valid {
            *kept = Kept {
                magic: MAGIC,
                failures: 0,
                crash_len: 0,
                crash: [0; 512],
                written: 0,
                log: [0; LOG_LEN],
            };
        }
        work(kept)
    })
}

/// 起動するたびに最初に呼ぶ。直せないまま止まり続けているなら、書き込みモードに入る。
pub fn start() {
    let failures = with(|kept| {
        kept.failures += 1;
        kept.failures
    });
    if failures > MAX_FAILURES {
        with(|kept| kept.failures = 0);
        crate::board::enter_bootsel();
    }
}

/// しばらく動いたので、起動には失敗していない。
pub fn mark_running() {
    with(|kept| kept.failures = 0);
}

struct Log<'a>(&'a mut Kept);

impl Write for Log<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for &byte in text.as_bytes() {
            self.0.log[self.0.written % LOG_LEN] = byte;
            self.0.written = self.0.written.wrapping_add(1);
        }
        Ok(())
    }
}

struct Crash<'a>(&'a mut Kept);

impl Write for Crash<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for &byte in text.as_bytes() {
            if let Some(to) = self.0.crash.get_mut(self.0.crash_len) {
                *to = byte;
                self.0.crash_len += 1;
            }
        }
        Ok(())
    }
}

pub fn write_log(line: fmt::Arguments) {
    let ms = embassy_time::Instant::now().as_millis();
    with(|kept| {
        let _ = write!(Log(kept), "{}.{:03} {line}\r\n", ms / 1000, ms % 1000);
    });
}

/// USB で見られるログに 1 行足す。原稿の内容は書かないこと。
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::kept::write_log(format_args!($($arg)*)) };
}

/// `cursor` より後のログを `to` に写し、進める。古すぎて消えたぶんは飛ばす。
pub fn read_log(cursor: &mut usize, to: &mut [u8]) -> usize {
    with(|kept| {
        let oldest = kept.written.saturating_sub(LOG_LEN);
        if !(oldest..=kept.written).contains(cursor) {
            *cursor = oldest;
        }
        let len = to.len().min(kept.written - *cursor);
        for byte in &mut to[..len] {
            *byte = kept.log[*cursor % LOG_LEN];
            *cursor += 1;
        }
        len
    })
}

/// 最後の `len` バイトまでのログ。
pub fn log_tail(len: usize) -> String {
    let mut bytes = alloc::vec![0; len.min(LOG_LEN)];
    let mut cursor = with(|kept| kept.written.saturating_sub(bytes.len()));
    let len = read_log(&mut cursor, &mut bytes);
    String::from_utf8_lossy(&bytes[..len]).into_owned()
}

/// 前回止まった理由。1 回だけ返す。
pub fn take_crash() -> Option<String> {
    let mut bytes = [0; 512];
    let len = with(|kept| {
        bytes = kept.crash;
        core::mem::take(&mut kept.crash_len)
    });
    (len > 0).then(|| String::from_utf8_lossy(&bytes[..len]).into_owned())
}

/// 理由を残して再起動する。
pub fn crash(reason: fmt::Arguments) -> ! {
    with(|kept| {
        // 止まる処理の中でまた止まったら、最初の理由を残す
        if kept.crash_len == 0 {
            let _ = write!(Crash(kept), "{}\n{reason}", crate::VERSION);
        }
    });
    cortex_m::peripheral::SCB::sys_reset()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    crash(format_args!("{info}"))
}

#[cortex_m_rt::exception]
unsafe fn HardFault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
    crash(format_args!("HardFault pc={:#010x} lr={:#010x}", frame.pc(), frame.lr()))
}
