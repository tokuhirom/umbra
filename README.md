# Umbra

PicoCalc を、静かに文章を書くための専用端末にするファームウェアです。
まだ実機では動きません。いまは PC 上のシミュレータで IME とエディタを検証する段階です。

## 試す

```console
$ cargo run --release -p umbra-sim -- memo.md
$ cargo run -p umbra-sim -- --terminal memo.md
$ cargo run -p umbra-sim -- --script 'kokodehakimonowonugu<space><tab><right><enter>'
```

1 つ目は、実機と同じ 320×320 の画面を 2 倍に拡大したウィンドウで開きます (Linux、X11 か XWayland)。
拡大率は `--scale 1`、`2`、`4` で選べます。2 つ目は端末で動きます (40 桁 × 22 行以上)。3 つ目はキー列を流し、
キーごとの状態と描き直した矩形、最後の画面を表示します。

ブラウザで動く [Web 版](https://tokuhirom.github.io/umbra/)もあります (`main` から公開)。

保存は `Esc` に続けて `s` です。保存せずにウィンドウを閉じると、文章を `memo.md.unsaved1` のような別名で残します。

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
| `F1` (`Ctrl+Space`) | あ / A の切り替え | 確定して切り替え | 確定して切り替え |

`Tab` と `F1` の割り当ては仮のものです。シミュレータでは、`F2` で変換方式、`F3` で辞書も切り替えられます
(「変換辞書を作って質を測る」)。

## クレート

| クレート | 役割 | `no_std` | `alloc` |
| --- | --- | --- | --- |
| `umbra-ime` | ローマ字入力、連文節変換、状態機械 | ○ | 使う |
| `umbra-ed` | テキストバッファ、折り返しと禁則、差分矩形 | ○ | 使う |
| `umbra-app` | IME とエディタをつないだアプリ本体 | ○ | 使う |
| `umbra-draw` | 文字の格子をフォントで画素にする | ○ | 使わない |
| `umbra-sync` | BLE で送る断片と outbox の形式 | ○ | 使わない |
| `umbra-hal` | ハードウェアのトレイト定義 | ○ | 使わない |
| `umbra-sim` | アプリを PC で動かすシミュレータ | - | - |
| `umbra-web` | シミュレータを WebAssembly にした Web 版 | - | - |
| `umbra-dictgen` | Mozc の公開辞書を縮めるツールと、変換の質の測定 (PC 用) | - | - |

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
$ cargo check --target thumbv7em-none-eabi -p umbra-ime -p umbra-ed -p umbra-sync -p umbra-hal -p umbra-draw -p umbra-app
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

できた辞書はシミュレータで使えます。`--method` で変換方式を、`--sd` で語の本体を SD カードに置いた場合の
待ち時間 (512 バイトごとのミリ秒) を指定します。SD を読んだ回数はウィンドウの題名に出ます。
`--dict` と `--method` は繰り返し指定でき、変換中に `F3` や `F2` を押すと、同じ読みを別の辞書や方式で変換し直します。

```console
$ cargo run --release -p umbra-sim -- --dict target/dict/2000000-512.umd --method lattice --method open300 memo.md
$ cargo run --release -p umbra-sim -- --dict target/dict/6500000-512.umd --sd 1 memo.md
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
