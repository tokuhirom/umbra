# Umbra

[PicoCalc](https://www.clockworkpi.com/picocalc) を、静かに文章を書くための専用端末にするファームウェアです。
ポメラやワープロのように、電源を入れたら続きを書ける道具を目指しています。

- 日本語入力を内蔵する。小さなマイコンのメモリに収まる辞書で、連文節変換をする。
- 書くことに絞る。ゲームやアプリの実行環境は作らない。
- 書いた原稿は、BLE で Android の Obsidian に送る。

<img src="docs/images/screen.png" width="320" alt="Umbra の画面。本文の下で「静かな場所で文章を書く」を変換している">

シミュレータの画面 (2MB の辞書を使用)

## 今の状態

> [!WARNING]
> **実機では動作未検証です。** PicoCalc に書き込むファームウェアはビルドできますが、まだ実機で動かしていません。
> いま試せるのは PC とブラウザのシミュレータです。

| 部分 | 状態 |
| --- | --- |
| 日本語入力、エディタ、ファイルの管理 | シミュレータで動く。実機では動作未検証 |
| PicoCalc 用のファームウェア | [書き込み方](docs/firmware.md)と UF2 はある。Raspberry Pi Pico 2 W (Flash 4MB) 用で、Android への同期も入っている。どちらも実機では動作未検証 |
| Android の受信アプリ | エミュレータと仮想の BLE で、CI で確かめている。本物のスマホと Bluetooth では動作未検証 |
| 実機での速さと電池の持ち | 速さは[推定値](docs/adr/0024-device-pace.md)だけ。電池は未測定 |

## できること

- ローマ字入力、連文節変換、文節の移動と伸縮、カタカナ変換
- 直した変換の学習、ユーザー辞書
- 元に戻す、やり直し、行頭と行末の禁則処理
- 自動保存。次に開いたときは続きから始まる
- 保管フォルダの中のファイルの切り替え、作成、名前の変更、削除
- 開いている文章の検索と、保管フォルダ全体の検索
- 原稿、名前の変更、削除を Android に送る同期

1 つのファイルは 128KB (日本語で約 4 万字) までです。

## 試す

いちばん手軽なのは、ブラウザで動く [Web 版](https://tokuhirom.github.io/umbra/)です。本物の辞書が入っていて、スマホでも画面の
キーボードで打てます。文章はブラウザの中にだけ保存します。Android への同期はできません。

PC (Linux、X11 か XWayland) では、[Rust](https://rustup.rs/) を入れて次のように動かします。

```console
$ tools/build-dict.sh target/dict 2000000:512
$ cargo run --release -p umbra-sim -- --dict target/dict/2000000-512.umd ~/notes
```

1 つ目は [Mozc](https://github.com/google/mozc) の公開データから 2MB の辞書を作ります。`--dict` を省くと、40 語ほどの
[仮の辞書](crates/umbra-ime/src/mock.rs)で動きます。2 つ目は `~/notes` を保管フォルダにして、実機と同じ 320×320 の画面を
2 倍のウィンドウで開きます。フォルダがないとファイル名とみなすので、先に作っておいてください。

| オプション | 働き |
| --- | --- |
| `--scale 1` | 拡大率。`1`、`2`、`4` |
| `--terminal` | ウィンドウの代わりに端末で動かす (40 桁 × 22 行以上) |
| `--pace typical` | 実機でかかりそうな時間を見積もり、そのぶん遅らせる。`slow` は遅め |

ほかのオプションは `--help` で見られます。

## 使い方

| キー | 未入力のとき | 読みの入力中 | 変換中 |
| --- | --- | --- | --- |
| `Space` | 空白 | 変換 | 次の候補 (`↓` も同じ) |
| `←` `→` | カーソル移動 | - | 文節移動 |
| `Shift+←` `Shift+→` | カーソル移動 | - | 文節伸縮 |
| `Tab` | タブ | - | `←` `→` を文節移動と文節伸縮で切り替え |
| `Enter` | 改行 | かなで確定 | 確定 |
| `Esc` | コマンドバー | 取り消し | 読みに戻す |
| `F4` | - | カタカナに変換 | カタカナ / ひらがな |
| `F1` (`Ctrl+Space`) | あ / A の切り替え | 確定して切り替え | 確定して切り替え |

`Tab`、`F1`、`F4` の割り当ては仮のものです。シミュレータでは、`F2` で変換方式、`F3` で辞書も切り替えられます
([指定のしかた](docs/development.md#変換辞書を作って質を測る))。

### コマンド

未入力のときに `Esc` を押し、続けて次のキーを押します。

| キー | 働き |
| --- | --- |
| `o` | ファイルの一覧 |
| `n` | 新しいファイル。開いているファイルと同じフォルダに作る。名前が空なら「無題」 |
| `f` | 本文の検索。`↓` `↑` で次と前、`Enter` でその場所の編集、`Esc` で元の場所に戻る |
| `w` | ユーザー辞書への登録。語、読みの順に打つ。語が空なら、登録した語の一覧を開いて直せる |
| `u` `r` | 元に戻す、やり直し。続けて押せる |
| `s` | すぐ保存する |
| `y` | Android に送る |
| `q` | 終わる |

ファイルの一覧では、`↑` `↓` で選んで `Enter` で開き、`←` で上のフォルダに戻ります。次のキーも使えます。

| キー | 働き |
| --- | --- |
| `n` | 新しいファイル |
| `r` | 名前の変更 |
| `d` | 削除。`y` を押すと消す |
| `f` | 保管フォルダのすべての文章から探す。`Enter` で、見つかった場所を開く |

### 保存

- 使うのは `.md` と `.txt` です。書き換えて 5 秒後と、ファイルを切り替えるとき、終わるときに保存します。
- ほかのソフトが同じファイルを書き換えていたら、上書きせず `memo 2.md` のような別名で保存します。
- 消したファイルは保管フォルダの `.trash` に移るだけなので、PC などで取り出せます。
- 学習した変換とユーザー辞書は、保管フォルダの `.umbra/` にタブ区切りのテキスト (`learned.tsv` と `words.tsv`) で置きます。
  シミュレータでファイルを 1 つだけ開いたときは、学習を保存しません。

### 最上部の表示

右側に、入力モード、同期、電池、時計が並びます。同期は `送--` (未設定)、`未送`、`送中`、`送済`、`送×` (失敗) で、電池の `+` は
充電中です。シミュレータの電池は仮の値です。同期も、下の手順で `--link` を付けないかぎり仮の値です。

## Android の Obsidian に送る

PicoCalc で書いた原稿を、Android 13 以降で動く[受信アプリ](android/app)が Obsidian の保管庫 (Vault) に保存します。
PicoCalc からの送り方は[ファームウェアの手引き](docs/firmware.md#スマホと同期する)にあります。Bluetooth のある Linux の PC でも、
次の手順でシミュレータから送れます。**どちらも、本物の機器では動作未検証です。**

1. アプリを入れる。[Android の CI](https://github.com/tokuhirom/umbra/actions/workflows/android.yml) の実行結果にある
   `umbra-receiver` を展開した APK か、Android SDK のある PC で `cd android && ./gradlew :app:installDebug` を使う。
   CI の APK は署名が毎回変わるので、入れ替えるときは先に古いものをアンインストールする。
2. 「受け取る」をオンにし、保管庫か、その中のフォルダを選ぶ。保管庫は、Obsidian で「デバイスのストレージ」に作ったもの。
3. Bluetooth のある Linux の PC で、Bluetooth を止めてからシミュレータを動かし、`Esc` `y` を押す。

```console
$ cargo build --release -p umbra-sim
$ python3 -m venv venv && venv/bin/pip install bumble==0.0.236
$ sudo systemctl stop bluetooth
$ target/release/umbra-sim --link 'sudo venv/bin/python tools/ble-link.py hci-socket:0' ~/notes
$ sudo systemctl start bluetooth
```

シミュレータの中から `sudo` を呼ぶので、先に `sudo -v` でパスワードを済ませておきます。止めている間、PC のほかの Bluetooth 機器は
使えません。初めてつなぐときは、スマホにペアリングを許可するかを尋ねる画面か通知が出ます。

スマホ側で書き換えた原稿は上書きせず、`memo (PicoCalc).md` のような別の名前で保存します。PicoCalc 側で消したものは
保管庫の `.trash` に移しますが、スマホ側で書き換えていれば残します。

## 仕組み

本体は `no_std` の Rust で、下の表の `no_std` のクレートは外部クレートに依存していません。同じアプリ本体 (`umbra-app`) を、
[PicoCalc 用のファームウェア](firmware/pico)、シミュレータ、Web 版で動かしています。

| クレート | 役割 | `no_std` | `alloc` |
| --- | --- | --- | --- |
| `umbra-ime` | ローマ字入力、連文節変換、状態機械 | ○ | 使う |
| `umbra-ed` | テキストバッファ、折り返しと禁則、差分矩形 | ○ | 使う |
| `umbra-files` | 原稿ファイルの一覧、切り替え、保存 | ○ | 使う |
| `umbra-app` | IME とエディタをつないだアプリ本体 | ○ | 使う |
| `umbra-draw` | 文字の格子をフォントで画素にする | ○ | 使わない |
| `umbra-sync` | 原稿を BLE で送る形式と、PicoCalc 側の手順 | ○ | 使う |
| `umbra-gate` | 受け取る側 (Android) の手本。同期のテストに使う | ○ | 使う |
| `umbra-hal` | ハードウェアのトレイト定義 | ○ | 使わない |
| `umbra-fat` | SD カードの FAT32 を、電源断に備えて読み書きする | ○ | 使う |
| `umbra-picocalc` | PicoCalc のキーボードと画面の決まり、所要時間の集計 | ○ | 使わない |
| `umbra-sim` | アプリを PC で動かすシミュレータ | - | - |
| `umbra-web` | シミュレータを WebAssembly にした Web 版 | - | - |
| `umbra-dictgen` | Mozc の公開辞書を縮めるツールと、変換の質の測定 (PC 用) | - | - |
| `umbra-heap-test` | アプリが使うヒープの最大量の測定 (PC 用) | - | - |

技術選定とその理由は [ADR](docs/adr/README.md)、同期の決まりは[同期の形式と手順](docs/sync-protocol.md)、変換の質を測った結果は
[報告書](docs/reports/2026-12-30-dictionary-size.md)にあります。

## 開発

```console
$ cargo test
$ cargo clippy --all-targets
```

PicoCalc への書き込みとログの見方は[ファームウェアの手引き](docs/firmware.md)、`no_std` の確認、Flash と RAM の測定、Android のテスト、辞書の作成と評価、Web 版のビルドは[開発の手引き](docs/development.md)にあります。

## ライセンス

[MIT](LICENSE)。同梱のフォントは[東雲フォント](crates/umbra-draw/fonts/README.md)です。変換辞書は Mozc の公開データから作るもので、
リポジトリには入れていません。配布するファームウェアには、入っているもののライセンス表示を `LICENSES.txt` として添えます。
