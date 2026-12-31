# PicoCalc 用ファームウェアの手引き

Raspberry Pi Pico 2 W を載せた PicoCalc に Umbra を書き込み、直しながら試すための手順です。PC は Linux を想定しています。

> [!WARNING]
> **この手引きもファームウェアも、実機では動作未検証です。** ビルドが通ることと、PC でのテストだけを確かめています。
> 初めて試す前に、SD カードの中身のバックアップを取ってください。

## 書き込みに使う USB

書き込みとログには、**Pico の基板の micro USB** を使います。PicoCalc 本体の USB-C ではありません。ケースは開けずに済みます。
電源は先に PicoCalc で入れてから、ケーブルをつなぎます。先に PC とつなぐと、キーボードより早く Pico だけが動き始めます。
充電専用のケーブルでは PC から見えません。micro USB と USB-C を同時につないでよいかは確かめていないので、片方ずつにします。

ログを見るには、シリアルポートを開く権限が要ります。1 度だけ次を実行し、ログインし直してください。

```console
$ sudo usermod -aG dialout $USER
$ rustup target add thumbv8m.main-none-eabihf
```

## 最初の 1 回

まだ Umbra が入っていないので、1 度だけボタンを使います。

1. PicoCalc の電源を切り、FAT32 の SD カードを入れる。
2. 背面の通気口の隙間から Pico の BOOTSEL ボタンを押したまま、micro USB を PC につなぐ。`RP2350` というドライブが現れたら離す。
3. 確認用プログラムを書き込む。

```console
$ tools/pico.py run --check
```

確認用プログラムは、画面、キー、電池、SD カードを順に調べます。画面の説明に沿って進め、結果は SD カードの
`.umbra/check.txt` にも残ります。キーが動かなくても 30 秒ごとに先へ進みます。

4. 問題がなければ、変換辞書と一緒に Umbra を書き込む。

```console
$ tools/build-dict.sh target/dict 2000000:512
$ tools/pico.py run --dict target/dict/2000000-512.umd
```

自分でビルドしないなら、[Releases](https://github.com/tokuhirom/umbra/releases) の `umbra-check.uf2` と `umbra.uf2` を、
手順 2 で現れたドライブに写します。写し終わると、書き込んで再起動します。

## 直す、書き込む、ログを見る

2 回目からは、ボタンも辞書も要りません。PicoCalc の電源を入れて micro USB をつないだまま、次の 1 つをくり返します。

```console
$ tools/pico.py run
```

1. ビルドする。
2. 動いている Umbra に、原稿を保存して書き込みモード (BOOTSEL) に入るよう USB で頼む。
3. プログラムだけを書き込む。変換辞書は Flash の別の場所にあり、前に書いたものが残る。
4. 再起動した Umbra のログを出し続ける。`Ctrl+C` で終わる。PicoCalc はそのまま使える。

変換辞書を書き直すのは、辞書の形式や中身を変えたときだけです。ログだけを見るときは `tools/pico.py log` を使います。

PC から頼む代わりに、PicoCalc の側でも書き込みモードに入れます。`Esc` `q` で保存してメニューを開き、`b` を押します。

## 途中で止まったとき

パニック、不正なメモリアクセス、8 秒の無反応のどれでも、自動で再起動します。PC につないでいなくても、次の起動で止まった理由を
画面に出し、直前のログと一緒に SD カードの `.umbra/crash.txt` に書き足します。電源を切ると消える場所に置いているので、
電源を切る前に再起動を待ってください。ログにもこのファイルにも、原稿の内容は書きません。

`HardFault pc=0x...` と出たら、その番地がソースのどこかを調べます。

```console
$ tools/pico.py where 0x1002527f
```

今のソースから作り直して調べるので、書き込んだときと違うなら、画面に出ている版 (コミット) を取り出してから実行します。
配布したものは、同じ Release の `umbra.elf` を `--elf` で渡します。

## 起動しなくなったとき

上から順に試します。Pico の書き込みモードはチップの ROM にあるので、書き込んだ内容が壊れていても入れます。

1. そのまま待つ。起動してすぐ止まることが続くと、自分で書き込みモードに入る。PC から `tools/pico.py run` で書き直せる。
2. 電源を切り、BOOTSEL を押しながら micro USB をつなぐ。`RP2350` のドライブが現れたら `tools/pico.py run` を実行する。
3. それでもおかしければ、[`picotool`](https://github.com/raspberrypi/picotool) で Flash をすべて消し (`picotool erase -a`)、辞書も含めて書き直す。

原稿は SD カードにあるので、Flash を消しても残ります。

## 所要時間を測る

しばらく使ってから `Esc` `q` `m` と押すと、起動してからの所要時間の集計を画面に出し、`.umbra/measured.txt` に保存します。
キーを打つたびの時間はログにも出ます。シミュレータの見積もり ([ADR 0024](adr/0024-device-pace.md)) は、この値で
[`pace.rs`](../crates/umbra-sim/src/pace.rs) を直します。

| 表示 | 測っているもの | 見積もりの項目 |
| --- | --- | --- |
| キー読み取り | キーボードを 1 回読む時間 | キーの読み取り |
| キーの処理 | 変換、編集、必要なら SD の読み書き | 1,000 命令の時間 |
| 画面の計算 | 画面の組み立てと、変わった所の計算 | 1,000 命令の時間 |
| 画面へ送信 | 1 画素あたり。画素の組み立てと矩形の準備を含む | 1 画素の転送と、矩形の準備 |
| SD読み、SD書き | 512 バイトあたり。カードの待ち時間を含む | SD の読み出しと書き込み |
| ヒープ、スタック | 使っている量と空き、スタックは最大 | |

## SD カードから起動する (uf2loader)

[uf2loader](https://github.com/pelrun/uf2loader) を入れると、PC なしで SD カードの UF2 を選んで起動できます。
ソースを読んだ範囲では、`umbra.uf2` をそのまま `pico2-apps` に置けば動く見込みです。実機では確かめていません。

- uf2loader の区画は 4088KB あり、Umbra は辞書を含めて 0x103FE000 より前に収めている。
- 起動した UF2 からは Flash に書けないが、Umbra は Flash に書かない。
- SD カードから選ぶたびに辞書も書き直すので、開発のくり返しには `tools/pico.py run` のほうが向く。

## デバッグプローブ

普段の開発には要りません。止まった理由、ログ、所要時間は USB だけで分かります。
[Raspberry Pi Debug Probe](https://www.raspberrypi.com/documentation/microcontrollers/debug-probe.html) で新たにできるのは次のことです。

- ブレークポイントで止めて、変数やレジスタを見る。
- USB が動き出す前の停止や、再起動もしない停止を調べる。
- ボタンを押さずに、どんな状態からでも書き込む。

Pico の SWD の 3 端子につなぐ必要があります。端子はケースの中にあるので、少なくとも 1 度は開けて線を出します。コネクタの
付いていない Pico 2 W では、はんだ付けも要ります。
[横の拡張端子に線を引き出した例](https://forum.clockworkpi.com/t/adding-a-swd-interface-to-the-gpio-port/18507)もありますが、基板の端子を切る改造です。
確認用プログラムが起動せず、ログも出ないときに買い足せば間に合います。

## 配布とリリース

`tools/package-firmware.sh` が配布用の一式を作ります。プルリクエストごとに CI でも作り、実行結果の `firmware` に置きます。

リリースは [tagpr](https://github.com/Songmu/tagpr) が進めます ([ADR 0031](adr/0031-release-with-tagpr.md))。

1. `main` が進むと、次の版を書いたプルリクエストができる。版を大きく上げるときは、`tagpr:minor` か `tagpr:major` のラベルを付ける。
2. マージすると、タグを打ち、UF2 を作って Pre-release として公開する。

最初に 1 度だけ、リポジトリの Settings > Actions > General で「Allow GitHub Actions to create and approve pull requests」を
有効にします。tagpr のプルリクエストで CI を動かすには、画面で承認が要ります。途中で失敗したら、失敗したジョブだけを
やり直せます。
