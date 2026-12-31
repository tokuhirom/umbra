# Umbra

PicoCalc を、静かに文章を書くための専用端末にするファームウェアです。
まだ実機では動きません。いまは PC 上のシミュレータで IME とエディタを検証する段階です。

## 試す

```console
$ cargo run --release -p umbra-sim -- ~/notes
$ cargo run -p umbra-sim -- --terminal memo.md
$ cargo run -p umbra-sim -- --script 'kokodehakimonowonugu<space><tab><right><enter>'
```

1 つ目は、実機と同じ 320×320 の画面を 2 倍に拡大したウィンドウで開きます (Linux、X11 か XWayland)。
拡大率は `--scale 1`、`2`、`4` で選べます。2 つ目は端末で動きます (40 桁 × 22 行以上)。3 つ目はキー列を流し、
キーごとの状態と描き直した矩形、最後の画面を表示します。

ブラウザで動く [Web 版](https://tokuhirom.github.io/umbra/)もあります (`main` から公開)。

フォルダを指定すると、その中の `.md` と `.txt` を切り替えて書け、次に開いたときは続きから始まります。

文章は書き換えて 5 秒後に自動で保存し、ファイルを切り替えるときや終わるときにも保存します。すぐ保存するには `Esc` に
続けて `s` を押します。ほかのソフトが同じファイルを書き換えていたら、上書きせず `memo 2.md` のような別名で保存します。

最上部の右側は、入力モード、同期、電池、時計です。同期は `送--` (未設定)、`未送`、`送中`、`送済`、`送×` (失敗) で、
電池の `+` は充電中です。シミュレータの時計は PC の時刻で、電池と同期は仮の値です。`--battery 9` や `--sync done` で
変えられます ([ADR 0021](docs/adr/0021-status-line-meters.md))。

`Esc` に続けて `y` を押すと、書いた原稿を Android のスマホに送ります。シミュレータでの使い方は
「スマホの Obsidian に送る」にあります。

何も指定しないと、辞書は 40 語ほどのモックです (実際の辞書は「変換辞書を作って質を測る」)。入っている語は
[`mock.rs`](crates/umbra-ime/src/mock.rs) を見てください。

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

ファイルの一覧は `Esc` に続けて `o` です。`↑` `↓` で選び、`Enter` で開きます。`←` で上のフォルダに戻ります。
新しいファイルは `Esc` に続けて `n` で、名前を打って `Enter` を押すと、開いているファイルと同じフォルダに作ります。
名前が空なら「無題」になります。

一覧で `r` を押すと名前を変え、`d` を押すと消します。消したものは保管フォルダの `.trash` に移るだけなので、PC などで
取り出せます。同期すると、スマホの側でも `.trash` に移ります。スマホで書き換えていたものは残します。

一覧で `f` を押して語を打つと、保管フォルダのすべての文章から探します。見つかったファイルが順に出るので、`Enter` で開くと、
その語の場所に移ります。

本文の検索は `Esc` に続けて `f` です。探す語も本文と同じように変換して打ち、`Enter` で探します。見つかったら `↓` `↑` で
次と前へ移り、`Enter` でその場所の編集に、`Esc` で探す前の場所に戻ります。何も打たずに `Enter` を押すと、前と同じ語を探します。

直した変換は覚えて、次から出やすくします。ユーザー辞書への登録は `Esc` に続けて `w` です。語、読みの順に打ちます。
語を空のまま `Enter` を押すと登録した語の一覧が開き、本文と同じように直せます。どちらも保管フォルダの `.umbra/` に
タブ区切りのテキストで置きます (`learned.tsv` と `words.tsv`)。シミュレータでファイルを 1 つだけ開いたときは、
学習を保存しません。

`Tab`、`F1`、`F4` の割り当ては仮のものです。シミュレータでは、`F2` で変換方式、`F3` で辞書も切り替えられます
(「変換辞書を作って質を測る」)。

## スマホの Obsidian に送る

PicoCalc で書いた原稿を、Android の[受信アプリ](android/app)が Obsidian の保管庫 (Vault) に保存します。Android 13 以降で
動きます。PicoCalc 側のプログラムはまだないので、いまはシミュレータから送ります。

1. アプリを入れる。[Android の CI](https://github.com/tokuhirom/umbra/actions/workflows/android.yml) の実行結果にある
   `umbra-receiver` を展開した APK か、Android SDK のある PC で `cd android && ./gradlew :app:installDebug` を使う。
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

スマホ側で書き換えた原稿は上書きせず、`memo (PicoCalc).md` のような別の名前で保存します。

## クレート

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
| `umbra-sim` | アプリを PC で動かすシミュレータ | - | - |
| `umbra-web` | シミュレータを WebAssembly にした Web 版 | - | - |
| `umbra-dictgen` | Mozc の公開辞書を縮めるツールと、変換の質の測定 (PC 用) | - | - |
| `umbra-heap-test` | アプリが使うヒープの最大量の測定 (PC 用) | - | - |

実機で動かすクレートは外部クレートに依存していません。シミュレータだけ、ウィンドウの表示に `minifb` を使います。
変換方式は `umbra-ime` の `Converter` トレイトで
差し替えられます。

## 技術選定

決めたことと理由は [`docs/adr/`](docs/adr/README.md) にあります。

## 開発

```console
$ cargo test
$ cargo clippy --all-targets
$ rustup target add thumbv7em-none-eabi
$ cargo check --target thumbv7em-none-eabi -p umbra-ime -p umbra-ed -p umbra-sync -p umbra-hal -p umbra-draw -p umbra-files -p umbra-app -p umbra-gate
```

最後のコマンドは `std` のないターゲットでビルドできることの確認です。

### Flash と RAM の使用量を測る

```console
$ rustup target add thumbv8m.main-none-eabihf
$ tools/measure-size.py
```

Pico 2 W 向けに、BLE まで組み込んだ計測用のプログラム (`firmware/size-probe`) をビルドして、機能ごとの大きさを
表にします。実機で動かすためのものではありません。PR では、マージ先からの変化が自動でコメントされます。
前提と結果は [ADR 0019](docs/adr/0019-flash-budget.md) にあります。

### Android との同期

[`android/gate`](android/gate) は受け取って保存する判断、[`android/app`](android/app) は BLE と画面です。形式と手順は
[同期の形式と手順](docs/sync-protocol.md)にあります。`gate` のテストは JDK 21 だけで動き、`app` には Android SDK が要ります。

```console
$ UMBRA_TRACES=/tmp/traces.txt cargo test -p umbra-gate
$ cd android && UMBRA_TRACES=/tmp/traces.txt ./gradlew :gate:test
```

1 つ目は、欠けや切断だらけの仮想の通信路で両側 (どちらも Rust) をつなぎ、起きたやりとりを書き出します。2 つ目は、
それと[共通のテストデータ](testdata/sync/README.md)を、Kotlin の実装で再生します。

[`android/e2e`](android/e2e) は、シミュレータで書いた原稿が仮想の BLE を通り、エミュレータのアプリに届くことを確かめます。
PR ごとに CI で動きます。

### 変換辞書を作って質を測る

```console
$ git clone --depth 1 https://github.com/google/mozc
$ git clone --depth 1 https://github.com/UniversalDependencies/UD_Japanese-GSD
$ mkdir -p target/dict
$ cargo run --release -p umbra-dictgen -- build mozc/src/data/dictionary_oss target/dict 2000000:512
$ python3 tools/prepare-eval.py gsd-test UD_Japanese-GSD > target/dict/gsd.tsv
$ cargo run --release -p umbra-dictgen -- eval target/dict/2000000-512.umd lattice target/dict/gsd.tsv
```

評価文は CC BY-SA のため同梱していません。測定の条件と結果は
[報告書](docs/reports/2026-12-30-dictionary-size.md)、判断は [ADR 0011](docs/adr/0011-mozc-dictionary-in-2mb.md) にあります。

元のコストのままではおかしな変換になる語は、[`adjust.tsv`](crates/umbra-dictgen/src/adjust.tsv) でコストを直します。

学習しながら書いたときの質は `learn` で測ります ([ADR 0017](docs/adr/0017-bounded-learning.md))。結果が変わった件を
標準出力に、集計を標準エラー出力に書きます。

```console
$ cargo run --release -p umbra-dictgen -- learn target/dict/2000000-512.umd lattice target/dict/gsd.tsv > changed.tsv
```

できた辞書はシミュレータで使えます。`--method` で変換方式を指定し、`--sd` を付けると語の本体を SD カードに
置いたものとします。SD を読んだ回数はウィンドウの題名に出ます。
`--dict` と `--method` は繰り返し指定でき、変換中に `F3` や `F2` を押すと、同じ読みを別の辞書や方式で変換し直します。

```console
$ cargo run --release -p umbra-sim -- --dict target/dict/2000000-512.umd --method lattice --method open300 memo.md
$ cargo run --release -p umbra-sim -- --dict target/dict/6500000-512.umd --sd --pace typical memo.md
```

`--pace` を付けると、キーの読み取り、計算、画面の転送、SD カードの読み書きに実機でかかる時間を見積もり、
そのぶん表示を遅らせます。`typical` (ふつう) と `slow` (遅め) があります。実機で測った値ではありません。
見積もり方は [ADR 0024](docs/adr/0024-device-pace.md) にあります。

描き直す量や SD の読み書きは、CI で `crates/umbra-sim/tests/golden/work.txt` と比べています。
意図して変えたときは、記録を書き直して差を確かめてください。

```console
$ UMBRA_UPDATE=1 cargo test -p umbra-sim --test work
```

### Web 版

```console
$ rustup target add wasm32-unknown-unknown
$ tools/build-web.sh
$ python3 -m http.server -d target/web
```

辞書の元データ (Mozc) を取ってきて、2MB、6.5MB、10MB の辞書も作ります。`main` に入ると GitHub Actions が
同じものを GitHub Pages に出します。最初に 1 度だけ、リポジトリの Settings > Pages で Source を
「GitHub Actions」にしておきます。

## ライセンス

[MIT](LICENSE)。同梱のフォントは[東雲フォント](crates/umbra-draw/fonts/README.md)です。
