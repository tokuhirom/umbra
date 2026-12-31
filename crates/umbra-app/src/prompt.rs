use alloc::string::String;

/// 1 行の入力欄。日本語も本文と同じ IME で入力する。
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    Find,
    /// 保管フォルダ全体から探す。
    FindAll,
    /// `dir` に新しいファイルを作る。
    NewFile {
        dir: String,
    },
    /// `path` のファイルの名前を変える。
    Rename {
        path: String,
    },
    /// ユーザー辞書に登録する語の表記。
    Word,
    /// 続けて打つ、その語の読み。
    WordReading {
        surface: String,
    },
}

impl Prompt {
    pub fn new(kind: PromptKind) -> Self {
        Self { kind, text: String::new() }
    }
}

impl PromptKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Find => "検索: ",
            Self::FindAll => "全検索: ",
            Self::NewFile { .. } => "新規: ",
            Self::Rename { .. } => "名前: ",
            Self::Word => "単語: ",
            Self::WordReading { .. } => "読み: ",
        }
    }
}
