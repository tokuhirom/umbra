# Umbra

PicoCalc を、静かに文章を書くための専用端末にするファームウェアです。
まだ実機では動きません。いまは PC 上のシミュレータで IME とエディタを検証する段階です。

## 試す

```console
$ cargo run -p umbra-sim -- memo.md
$ cargo run -p umbra-sim -- --script 'kokodehakimonowonugu<space><tab><right><enter>'
```

1 つ目は端末で対話的に動きます (Linux、40 桁 × 22 行以上)。2 つ目はキー列を流し、
キーごとの状態と描き直した矩形、最後の画面を表示します。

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

`Tab` と `F1` の割り当ては仮のものです。

## クレート

| クレート | 役割 | `no_std` | `alloc` |
| --- | --- | --- | --- |
| `umbra-ime` | ローマ字入力、連文節変換、状態機械 | ○ | 使う |
| `umbra-ed` | テキストバッファ、折り返しと禁則、差分矩形 | ○ | 使う |
| `umbra-sync` | BLE で送る断片と outbox の形式 | ○ | 使わない |
| `umbra-hal` | ハードウェアのトレイト定義 | ○ | 使わない |
| `umbra-sim` | IME とエディタをつないだ PC 用シミュレータ | - | - |
| `umbra-dictgen` | Mozc の公開辞書を縮めるツールと、変換の質の測定 (PC 用) | - | - |

外部クレートには依存していません。変換方式は `umbra-ime` の `Converter` トレイトで
差し替えられます。

## 技術選定

決めたことと理由は [`docs/adr/`](docs/adr/README.md) にあります。

## 開発

```console
$ cargo test
$ cargo clippy --all-targets
$ rustup target add thumbv7em-none-eabi
$ cargo check --target thumbv7em-none-eabi -p umbra-ime -p umbra-ed -p umbra-sync -p umbra-hal
```

最後のコマンドは `std` のないターゲットでビルドできることの確認です。
ESP32-S3 (Xtensa) 向けのビルドはまだ試していません。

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
待ち時間 (512 バイトごとのミリ秒) を指定します。SD を読んだ回数はキーごとに表示します。

```console
$ cargo run --release -p umbra-sim -- --dict target/dict/2000000-512.umd --method open300 memo.md
$ cargo run --release -p umbra-sim -- --dict target/dict/6500000-512.umd --sd 1 memo.md
```

## ライセンス

[MIT](LICENSE)
