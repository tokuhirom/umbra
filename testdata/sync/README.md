# 同期の共通テストデータ

PicoCalc 側 (Rust) と Android 側 (Kotlin) が、同じ形式と手順で動くことを確かめるデータです。
どちらの実装もこのファイルでテストします。形式そのものの説明は
[`docs/sync-protocol.md`](../../docs/sync-protocol.md) にあります。

Rust の実装から作ったものなので、手では直しません。形式や手順をわざと変えたときは作り直し、差分を確かめます。

```console
$ UMBRA_UPDATE=1 cargo test -p umbra-gate --test vectors
```

バイト列はどれも 16 進です。`#` で始まる行と空行は読み飛ばします。

## `messages.tsv`

1 行に 1 件で、バイト列、タブ、読んだ結果の順です。読めるものは、結果から元のバイト列を作れることも確かめます。

| 結果 | 続く値 |
| --- | --- |
| `hello` | なし |
| `time` | UNIX 時刻 (秒)、時差 (分) |
| `offer` | id、全体の長さ |
| `data` | id、位置、中身 |
| `want` | id、位置 |
| `saved` | id、別名なら 1 |
| `refused` | id、理由 (`path`、`too-large`、`storage`) |
| `error` | 理由 (`truncated`、`bad-crc`、`unsupported-version`、`malformed`) |

id は 16 桁の 16 進、ほかの数は 10 進です。

## `receiving.txt`

受け取る側 (Android) の振る舞いです。空の Vault から始め、上から順に実行します。
ファイルの内容では、改行を `\n`、`\` を `\\` と書きます。

| 行 | すること |
| --- | --- |
| `case 名前` | 新しい Vault とアプリで始める |
| `time 時刻 時差` | 時計を合わせる |
| `> バイト列` | PicoCalc からの書き込み。すぐ次の行が `<` でなければ、返事をしてはいけない |
| `< バイト列` | 直前の書き込みへの返事 |
| `write パス<タブ>内容` | Obsidian がファイルを書く |
| `delete パス` | Obsidian がファイルを消す |
| `restart` | アプリを起動し直す |
| `vault-off` `vault-on` | Vault を読み書きできなくする、元に戻す |
| `file パス<タブ>内容` | 最後に Vault にあるファイル。パスの順に並ぶ |
| `end` | ここまでに書いたファイルだけが Vault にあることを確かめる |
