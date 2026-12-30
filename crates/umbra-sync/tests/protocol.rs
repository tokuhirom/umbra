use std::collections::HashSet;

use umbra_sync::{Chunk, Error, ItemId, Operation, OutboxItem, Records, chunks};

fn item(seq: u64, body: &str) -> OutboxItem<'_> {
    OutboxItem {
        id: ItemId { queue: 0x1234_5678_9abc_def0, seq },
        operation: Operation::Append,
        created_at: 1_798_630_000,
        path: "inbox/日記.md",
        body: body.as_bytes(),
    }
}

fn encode(item: &OutboxItem) -> Vec<u8> {
    let mut buf = vec![0; item.encoded_len()];
    assert_eq!(item.encode(&mut buf), Ok(buf.len()));
    buf
}

#[test]
fn outbox_items_round_trip_in_order() {
    let items = [item(1, "一つ目\n"), item(2, ""), item(3, "三つ目\n")];
    let log: Vec<u8> = items.iter().flat_map(encode).collect();
    let read: Result<Vec<_>, _> = Records::new(&log).collect();
    assert_eq!(read.unwrap(), items);
}

#[test]
fn a_record_cut_off_by_power_loss_keeps_earlier_ones() {
    let first = encode(&item(1, "残る"));
    let log = [first.clone(), encode(&item(2, "途中で切れる"))].concat();
    for len in first.len() + 1..log.len() {
        let read: Vec<_> = Records::new(&log[..len]).collect();
        assert_eq!(read, [Ok(item(1, "残る")), Err(Error::Truncated)]);
    }
}

#[test]
fn corruption_is_detected() {
    let good = encode(&item(1, "本文"));
    for i in 0..good.len() {
        let mut bad = good.clone();
        bad[i] ^= 1;
        assert!(OutboxItem::decode(&bad).is_err(), "byte {i}");
    }
    let mut buf = [0; 64];
    let chunk = Chunk { transfer: 1, offset: 0, total_len: 3, payload: b"abc" };
    let len = chunk.encode(&mut buf).unwrap();
    for i in 0..len {
        let mut bad = buf;
        bad[i] ^= 1;
        assert!(Chunk::decode(&bad[..len]).is_err(), "byte {i}");
    }
}

#[test]
fn rejects_paths_outside_the_vault() {
    for path in ["", "/etc/passwd", "../x.md", "a/../../x.md", "a//b", "a\\b"] {
        let bad = OutboxItem { path, ..item(1, "") };
        assert_eq!(bad.encode(&mut [0; 128]), Err(Error::Malformed), "{path:?}");
    }
}

#[test]
fn chunks_need_a_larger_mtu_than_the_ble_default() {
    assert!(matches!(chunks(1, b"abc", 20), Err(Error::TooLong)));
}

/// 断片の重複と順序の入れ替わり、レコードごとの再送があっても 1 回だけ適用される。
#[test]
fn resending_is_idempotent() {
    let items = [item(1, "一つ目の段落。\n"), item(2, "二つ目の段落。\n")];
    let mut applied = HashSet::new();
    let mut file = Vec::new();

    for item in [&items[0], &items[0], &items[1], &items[0]] {
        let record = encode(item);
        let mut packets: Vec<Vec<u8>> = chunks(item.id.seq as u32, &record, 32)
            .unwrap()
            .map(|c| {
                let mut buf = vec![0; 32];
                let len = c.encode(&mut buf).unwrap();
                buf.truncate(len);
                buf
            })
            .collect();
        packets.extend(packets.clone());
        packets.reverse();

        let mut received = vec![0; Chunk::decode(&packets[0]).unwrap().total_len as usize];
        for p in &packets {
            let c = Chunk::decode(p).unwrap();
            received[c.offset as usize..][..c.payload.len()].copy_from_slice(c.payload);
        }
        let (got, rest) = OutboxItem::decode(&received).unwrap();
        assert!(rest.is_empty());
        if applied.insert(got.id) {
            file.extend_from_slice(got.body);
        }
    }
    assert_eq!(String::from_utf8(file).unwrap(), "一つ目の段落。\n二つ目の段落。\n");
}
