//! `Desk` の望みに合わせて、無線の側を動かす。

use core::time::Duration;

use umbra_app::Desk;
use umbra_hal::Storage;
use umbra_ime::Converter;

use crate::{Failure, Link, Peer, Phase, Port};

/// ペアリングした相手の鍵。カードを入れ替えるか、これを消すと、次の同期でペアリングし直す。
pub const KEYS_PATH: &str = ".umbra/pairing";

/// つなぐ、尋ねる、送る、切る、のうちいまできることをする。待たずに戻るので、繰り返し呼ぶ。
///
/// `now` は [`Desk::tick`] と同じ。
pub fn drive<C: Converter, S: Storage>(desk: &mut Desk<C, S>, port: &Port, now: Duration) {
    // ペアリングできたら、続けて切れたとしても覚えておく。書けなければ、次もペアリングする
    if let Some(peer) = port.take_new_peer() {
        let _ = desk.storage().replace(KEYS_PATH, &[&peer.to_bytes()]);
    }
    match (desk.wants_link(), port.phase()) {
        (true, Phase::Idle) => port.begin(load(desk.storage())),
        (true, Phase::Confirm(number)) => match desk.take_pairing_answer() {
            Some(same) => port.answer(same),
            None if !desk.is_asking_pairing() => desk.ask_pairing(Some(number)),
            None => {}
        },
        (true, Phase::Ready(_)) => desk.pump(now, &mut Link(port)),
        (_, Phase::Ended(result)) => {
            desk.ask_pairing(None);
            port.reset();
            if let Err(failure) = result {
                desk.link_failed(match failure {
                    Failure::Lost => "同期が途中で切れました",
                    Failure::NotFound => "スマホが見つかりません",
                    Failure::Unpaired => "ペアリングできませんでした",
                    Failure::Incompatible => "スマホのアプリと版が合いません",
                    Failure::Radio => "無線を使えません",
                });
            }
        }
        (false, Phase::Connecting | Phase::Confirm(_) | Phase::Ready(_)) => port.close(),
        (true, Phase::Connecting) | (false, Phase::Idle) | (_, Phase::Closing) => {}
    }
}

fn load(storage: &mut impl Storage) -> Option<Peer> {
    let mut buf = [0; 64];
    let len = storage.read(KEYS_PATH, 0, &mut buf).ok()?;
    Peer::from_bytes(&buf[..len])
}

#[cfg(test)]
mod tests {
    use embassy_futures::block_on;
    use umbra_files::MemoryStorage;
    use umbra_hal::{Key, KeyEvent};
    use umbra_ime::LatticeConverter;
    use umbra_ime::mock::MockDictionary;

    use super::*;

    type TestDesk = Desk<LatticeConverter<MockDictionary>, MemoryStorage>;

    fn press(desk: &mut TestDesk, keys: &[Key]) {
        for &key in keys {
            desk.handle(KeyEvent { key, shift: false });
        }
    }

    fn syncing(port: &Port) -> TestDesk {
        let converter = LatticeConverter::new(MockDictionary);
        let mut desk = Desk::resume(MemoryStorage::default(), converter);
        desk.enable_sync();
        drive(&mut desk, port, Duration::ZERO);
        assert_eq!(port.phase(), Phase::Idle);
        press(&mut desk, &[Key::Char('-'), Key::Enter, Key::Esc, Key::Char('y')]);
        drive(&mut desk, port, Duration::ZERO);
        assert_eq!(port.phase(), Phase::Connecting);
        block_on(port.wait_begin());
        desk
    }

    #[test]
    fn remembers_the_phone_after_asking() {
        let port = Port::new();
        let mut desk = syncing(&port);
        assert_eq!(port.peer(), None);
        port.set_phase(Phase::Confirm(123_456));
        for _ in 0..2 {
            drive(&mut desk, &port, Duration::ZERO);
        }
        assert!(desk.is_asking_pairing());
        press(&mut desk, &[Key::Char('=')]);
        drive(&mut desk, &port, Duration::ZERO);
        assert!(block_on(port.answer.wait()));
        assert!(!desk.is_asking_pairing());

        let mut bytes = [7; 40];
        bytes[0] = 1;
        let peer = Peer::from_bytes(&bytes).unwrap();
        port.set_peer(peer.clone());
        port.set_phase(Phase::Ready(100));
        drive(&mut desk, &port, Duration::ZERO);
        let first = port.up.try_receive().unwrap();
        assert!(!first.is_empty() && first.len() <= 100);

        port.end(Err(Failure::Lost));
        drive(&mut desk, &port, Duration::ZERO);
        assert_eq!((port.phase(), desk.sync_failed()), (Phase::Idle, true));
        press(&mut desk, &[Key::Esc, Key::Char('y')]);
        drive(&mut desk, &port, Duration::ZERO);
        assert_eq!(port.peer(), Some(peer));
    }

    #[test]
    fn stops_asking_when_the_phone_goes_away() {
        let port = Port::new();
        let mut desk = syncing(&port);
        port.set_phase(Phase::Confirm(1));
        drive(&mut desk, &port, Duration::ZERO);
        port.end(Err(Failure::Unpaired));
        drive(&mut desk, &port, Duration::ZERO);
        assert!(!desk.is_asking_pairing());
        assert_eq!(desk.app.notice(), Some("ペアリングできませんでした"));
    }

    #[test]
    fn closes_the_link_when_the_sync_ends() {
        let port = Port::new();
        let mut desk = syncing(&port);
        port.set_phase(Phase::Ready(244));
        desk.link_lost();
        drive(&mut desk, &port, Duration::ZERO);
        block_on(port.close.wait());
        // 切り終わるまでは、次を始めない
        press(&mut desk, &[Key::Esc, Key::Char('y')]);
        drive(&mut desk, &port, Duration::ZERO);
        assert_eq!((port.phase(), port.up.is_empty()), (Phase::Closing, true));
        port.end(Ok(()));
        for _ in 0..2 {
            drive(&mut desk, &port, Duration::ZERO);
        }
        assert_eq!((port.phase(), desk.wants_link()), (Phase::Connecting, true));
    }
}
