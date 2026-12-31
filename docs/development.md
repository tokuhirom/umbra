# 開発

Umbra のビルド、テスト、測定のしかたです。コマンドはどれもリポジトリの一番上で実行します。

```console
$ cargo test
$ cargo clippy --all-targets
$ rustup target add thumbv7em-none-eabi
$ cargo check --target thumbv7em-none-eabi -p umbra-ime -p umbra-ed -p umbra-sync -p umbra-hal -p umbra-draw -p umbra-files -p umbra-app -p umbra-gate -p umbra-fat -p umbra-picocalc
```

最後のコマンドは `std` のないターゲットでビルドできることの確認です。

SD カードの読み書き (`umbra-fat`) は、`fsck.fat` と `mtools` でも確かめられます。

```console
$ sudo apt install dosfstools mtools
$ cargo test -p umbra-fat -- --ignored
```

## PicoCalc に書き込む

ビルド、書き込み、ログの見方は[ファームウェアの手引き](firmware.md)にあります。

## Flash と RAM の使用量を測る

```console
$ rustup target add thumbv8m.main-none-eabihf
$ tools/measure-size.py
```

Pico 2 W 向けに、BLE まで組み込んだ計測用のプログラム (`firmware/size-probe`) をビルドして、機能ごとの大きさを
表にします。実機で動かすためのものではありません。PR では、マージ先からの変化が自動でコメントされます。
前提と結果は [ADR 0019](adr/0019-flash-budget.md) にあります。

## Android との同期

[`android/gate`](../android/gate) は受け取って保存する判断、[`android/app`](../android/app) は BLE と画面です。形式と手順は
[同期の形式と手順](sync-protocol.md)にあります。`gate` のテストは JDK 21 だけで動き、`app` には Android SDK が要ります。

```console
$ UMBRA_TRACES=/tmp/traces.txt cargo test -p umbra-gate
$ (cd android && UMBRA_TRACES=/tmp/traces.txt ./gradlew :gate:test)
```

1 つ目は、欠けや切断だらけの仮想の通信路で両側 (どちらも Rust) をつなぎ、起きたやりとりを書き出します。2 つ目は、
それと[共通のテストデータ](../testdata/sync/README.md)を、Kotlin の実装で再生します。

[`android/e2e`](../android/e2e) は、シミュレータで書いた原稿が仮想の BLE を通り、エミュレータのアプリに届くことを確かめます。
PR ごとに CI で動きます。

## 変換辞書を作って質を測る

```console
$ tools/build-dict.sh target/dict 2000000:512 6500000:512
$ git clone --depth 1 https://github.com/UniversalDependencies/UD_Japanese-GSD
$ python3 tools/prepare-eval.py gsd-test UD_Japanese-GSD > target/dict/gsd.tsv
$ cargo run --release -p umbra-dictgen -- eval target/dict/2000000-512.umd lattice target/dict/gsd.tsv
```

`build-dict.sh` は、決まった版の [Mozc](https://github.com/google/mozc) の公開データを取ってきて、2MB と 6.5MB の辞書を作ります。
評価文は CC BY-SA のため同梱していません。測定の条件と結果は
[報告書](reports/2026-12-30-dictionary-size.md)、判断は [ADR 0011](adr/0011-mozc-dictionary-in-2mb.md) にあります。

元のコストのままではおかしな変換になる語は、[`adjust.tsv`](../crates/umbra-dictgen/src/adjust.tsv) でコストを直します。

学習しながら書いたときの質は `learn` で測ります ([ADR 0017](adr/0017-bounded-learning.md))。結果が変わった件を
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
見積もり方は [ADR 0024](adr/0024-device-pace.md) にあります。

描き直す量や SD の読み書きは、CI で `crates/umbra-sim/tests/golden/work.txt` と比べています。
意図して変えたときは、記録を書き直して差を確かめてください。

```console
$ UMBRA_UPDATE=1 cargo test -p umbra-sim --test work
```

## Web 版

```console
$ rustup target add wasm32-unknown-unknown
$ tools/build-web.sh
$ python3 -m http.server -d target/web
```

辞書の元データ (Mozc) を取ってきて、2MB、6.5MB、10MB の辞書も作ります。`main` に入ると GitHub Actions が
同じものを GitHub Pages に出します。最初に 1 度だけ、リポジトリの Settings > Pages で Source を
「GitHub Actions」にしておきます。
