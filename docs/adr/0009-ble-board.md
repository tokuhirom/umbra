# 0009: PicoCalc に載せる BLE 対応ボードを選ぶ

- ステータス: 検討中
- 日付: 2026-12-30
- 根拠: 本人の発言「BLE対応のものにパーツを差し替えるかとかも含めて検討する必要がある」
  「辞書サイズなんてデカければデカいほど良いに決まってる」
  「複数パターン、実装しておいて、実機で試して判断でも良い」
  「基本は4MBで考えよう。技適は必要なら申請出せば良いよね?」、公式資料と回路図の調査。実機での確認はまだない

## 背景

Obsidian との同期に BLE を使うので、PicoCalc の Pico 互換ソケットに BLE 対応のボードを載せたい。
仕様メモは Waveshare ESP32-S3-Pico を PSRAM 8MB として挙げているが、[Waveshare][ws] と
[Espressif][s3] の資料では 2MB だった。前提が変わったので、ほかの候補と比べ直す。

PicoCalc 本体にも 8MB の PSRAM があり、ソケットの GP2〜5、20、21 につながっている。

## 決定

Flash 4MB を基本に設計し、ボードは Pico 2 W を想定する。最終的なボードは、実機で試してから決める。

- ファームウェア、フォント、Flash に置く辞書を、合わせて 4MB に収める。
- 辞書は大きいほどよいので、大きな辞書は SD カードに置く案を試す。変換方式と辞書の置き場所は
  複数のパターンを実装しておき、実機で比べる。FAT32 をやめて独自形式にするなど、SD の読み方も対象に含める。
- 4MB と SD カードで足りなければ、Flash が 16MB のボードに替える。第一候補は、Pico 2 W と同じ系統で
  PSRAM も多い Pimoroni Pico Plus 2 W。

辞書の大きさによる差は PC で測った ([ADR 0011 の PR][dict-pr])。評価文 7,382 件を 1 回で変換した割合。

| 辞書 | 完全一致 | 別の漢字になる |
| --- | ---: | ---: |
| 2MB (Flash だけ) | 50.7% | 26.8% |
| 索引と重み 1.8MB を Flash、語の本体 4.7MB を SD | 57.3% | 22.2% |
| 10MB (Flash 16MB のボード向け) | 60.8% | 21.7% |

SD に置く案は、4MB の Flash でも 10MB 版に近い質になる見込み。作業メモリは最大でも約 130KB の計算で、
Pico 2 W の内蔵 SRAM 520KB より小さい。

「検討中」としているのは、SD から読むときの待ち時間が分かっていないため。1 件の変換で 512 バイトの
読み出しが平均 47 回、最大 184 回起きる。快適な速さに収まるかは実機で測る。

## 検討した案

| | Pico 2 W | Pimoroni Pico Plus 2 W | Waveshare ESP32-S3-Pico |
| --- | --- | --- | --- |
| マイコン | RP2350 | RP2350B | ESP32-S3R2 |
| 内蔵 SRAM | 520KB | 520KB | 512KB |
| Flash | 4MB | 16MB | 16MB |
| ボード上の PSRAM | なし | 8MB | 2MB |
| PicoCalc での実績 | [公式対応][pc] | [画面とキーボードの動作報告][pim-forum] | [主要機能の動作報告][s3-port] |
| 日本の技適 | [あり (020-240399)][giteki] | 確認できず | 確認できず |
| 価格の目安 | [1,760 円][ss] (ヘッダ付き) | [22.50 ドル][ada] | 未調査 |

- Pico 2 W: 技適と公式対応があり、BLE スタック [TrouBLE][trouble] に専用のサンプルもある。
  Flash が 4MB なので、Flash に置く辞書は 2MB 前後に抑える必要がある (概算)。本体側の PSRAM は PIO 経由で、
  メモリとして直接参照できない。
- Pimoroni Pico Plus 2 W: Pico 2 W と同じ系統で、Flash と PSRAM に余裕がある。無線モジュール RM2 の
  [データシート][rm2]にある認証地域に、日本は載っていない。
- Waveshare ESP32-S3-Pico: TrouBLE は対応している。Xtensa なので Espressif 版の Rust が要る。
  載っている ESP32-S3R2 は生産終了の扱いで、後継の ESP32-S3RH2 も PSRAM は 2MB。
- PSRAM 8MB の ESP32-S3R8 を同じ配線で使う: PSRAM が GPIO33〜37 を使い、画面につながる
  GPIO35〜37 と衝突するので採れない。
- Waveshare RP2350B-Plus-W: [Flash は 16MB で約 11 ドル][plusw]だが、PSRAM は自分ではんだ付けする。

## 影響と見直しの条件

- SD の待ち時間が分かったら、この ADR を最終的な決定に書き直し、ステータスを「有効」にする。
- 辞書を読む部分は、Flash と SD カードを差し替えられるようにしておく必要がある。今の `Dictionary` は
  メモリ上の借用が前提 ([0003](0003-swappable-converter.md)) なので、SD から読むには見直しが要る。
- SD カードを独自形式にすると、PC で本文を直接読めなくなる。辞書だけを独自形式にする方法も比べる。
- 技適を確認できていないボードに替えるときは、必要なら申請する。使える手続きと条件は未確認なので、
  国内で電波を出す前に調べる。
- ファームウェアとフォントの大きさは概算で、まだ測っていない。4MB に収まらなければ配分かボードを見直す。
- 消費電力は、条件のそろった比較ができていない。電池の持ちは実機で測る。
- 決まったら、CI のビルド対象をそのボードに合わせる ([0002](0002-no-std-rust-workspace.md))。

[dict-pr]: https://github.com/tokuhirom/umbra/pull/3
[ws]: https://docs.waveshare.com/ESP32-S3-Pico
[s3]: https://documentation.espressif.com/esp32-s3_datasheet_en.pdf
[pc]: https://www.clockworkpi.com/picocalc
[pim-forum]: https://forum.clockworkpi.com/t/pimoroni-pico-plus-2-2w/16544
[s3-port]: https://github.com/thoughtfix/picocalc-esp32
[giteki]: https://pip-assets.raspberrypi.com/categories/1090-approvals/documents/RP-007619-CF-1-rpi-pico2w%20Japan.pdf
[ss]: https://www.switch-science.com/collections/all/products/10258
[ada]: https://www.adafruit.com/product/6243
[trouble]: https://github.com/embassy-rs/trouble
[rm2]: https://pip-assets.raspberrypi.com/categories/1216-raspberry-pi-radio-module-2/documents/RP-008943-DS-4-Radio%20Module%202%20Datasheet.pdf
[plusw]: https://www.cnx-software.com/2026/06/01/waveshare-rp2350b-plus-w-raspberry-pi-pico-2-w-sized-board-with-41-gpios-16mb-flash-usb-c-port/
