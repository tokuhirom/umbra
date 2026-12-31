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
    /// 動いている間は真。書き込みモードに入るときは偽にするので、止まったのか書き換えたのかが分かる。
    running: u32,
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
                running: 0,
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
///
/// 前回、動いている途中で再起動していたら真を返す。
pub fn start() -> bool {
    let (failures, interrupted) = with(|kept| {
        kept.failures = kept.failures.saturating_add(1);
        (kept.failures, core::mem::replace(&mut kept.running, 1) == 1)
    });
    if failures > MAX_FAILURES {
        crate::board::enter_bootsel();
    }
    interrupted
}

/// 自分から書き込みモードに入る。
pub fn leave() {
    with(|kept| {
        kept.running = 0;
        kept.failures = 0;
    });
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

/// スタックがあふれて止まったときも記録できるよう、上限を外し、スタックの先頭に戻してから続ける。
///
/// 上限を残したままだと、ここでまたあふれて、何も残さずに固まる。
#[unsafe(naked)]
#[unsafe(export_name = "HardFault")]
unsafe extern "C" fn hard_fault() -> ! {
    core::arch::naked_asm!(
        "movs r2, #0",
        "msr msplim, r2",
        "mov r3, sp",
        "ldr r0, [r3, #24]", // 止まった場所 (pc)
        "ldr r1, [r3, #20]", // 呼び出し元 (lr)
        "ldr r3, ={top}",
        "mov sp, r3",
        "b {report}",
        top = sym crate::board::_stack_start,
        report = sym report_hard_fault,
    )
}

extern "C" fn report_hard_fault(pc: u32, lr: u32) -> ! {
    /// CFSR の STKOF。
    const STACK_OVERFLOW: u32 = 1 << 20;
    // SAFETY: 読むだけ
    let status = unsafe { (*cortex_m::peripheral::SCB::PTR).cfsr.read() };
    if status & STACK_OVERFLOW != 0 {
        // このとき pc と lr は保存されていないことがある
        crash(format_args!("スタックがあふれました"))
    }
    crash(format_args!("HardFault pc={pc:#010x} lr={lr:#010x} 状態={status:#010x}"))
}
