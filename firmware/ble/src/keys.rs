//! ペアリングした相手。次からは、この鍵で確かめて暗号化する。

use trouble_host::prelude::*;

const VERSION: u8 = 1;
const LEN: usize = 40;

/// ペアリングした相手 1 台分。
#[derive(Clone, PartialEq)]
pub struct Peer(pub(crate) BondInformation);

/// 鍵をログに出さない。
impl core::fmt::Debug for Peer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Peer({})", self.0.identity.addr)
    }
}

impl Peer {
    /// 版、アドレスの種類、アドレス、アドレスを変える相手を見分ける鍵 (なければ 0)、暗号化の鍵。
    pub fn to_bytes(&self) -> [u8; LEN] {
        let Identity { addr, irk } = self.0.identity;
        let mut bytes = [0; LEN];
        bytes[0] = VERSION;
        // 0x02 と 0x03 は、無線の部品が見分けたあとの表し方
        bytes[1] = addr.kind.into_inner() & 1;
        bytes[2..8].copy_from_slice(addr.addr.raw());
        bytes[8..24].copy_from_slice(&irk.map(|irk| irk.to_le_bytes()).unwrap_or_default());
        bytes[24..].copy_from_slice(&self.0.ltk.to_le_bytes());
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; LEN] = bytes.try_into().ok()?;
        if bytes[0] != VERSION {
            return None;
        }
        let kind = if bytes[1] == 0 { AddrKind::PUBLIC } else { AddrKind::RANDOM };
        let addr = Address::new(kind, BdAddr::new(bytes[2..8].try_into().ok()?));
        let irk = IdentityResolvingKey::from_le_bytes(bytes[8..24].try_into().ok()?);
        let ltk = LongTermKey::from_le_bytes(bytes[24..].try_into().ok()?);
        // 数字を見比べた相手だけを覚えている
        let level = SecurityLevel::EncryptedAuthenticated;
        Some(Self(BondInformation::new(Identity { addr, irk }, ltk, level, true)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let mut bytes = [0; LEN];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = i as u8;
        }
        bytes[0] = VERSION;
        bytes[1] = 1;
        let peer = Peer::from_bytes(&bytes).unwrap();
        assert_eq!(peer.0.identity.addr, Address::random([2, 3, 4, 5, 6, 7]));
        assert_eq!(peer.to_bytes(), bytes);
        bytes[8..24].fill(0);
        assert_eq!(Peer::from_bytes(&bytes).unwrap().to_bytes(), bytes);
    }

    #[test]
    fn rejects_other_formats() {
        assert_eq!(Peer::from_bytes(b""), None);
        assert_eq!(Peer::from_bytes(&[0; LEN]), None);
    }
}
