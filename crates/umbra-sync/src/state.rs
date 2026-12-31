/// 書いたものが相手に届いているか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncState {
    /// 相手を決めていない。
    #[default]
    Unpaired,
    /// まだ送っていないものがある。
    Pending,
    Sending,
    /// 送るものがなく、全部が受け取られた。
    Done,
    /// 最後に送ろうとしたときに失敗し、送っていないものが残っている。
    Failed,
}
