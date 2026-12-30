# 東雲ゴシック 16 ドット

`shinonome16.umf` は、/efont/ プロジェクトの[東雲フォント](http://openlab.ring.gr.jp/efont/shinonome/) 0.9.11 から
作りました。JIS X 0208 の全角と、ASCII、半角カナが入っています。

東雲フォントは、作者が権利を行使しないと宣言していて、改造、変換、組み込み、再配布が自由にできます (無保証)。

元のファイルは Debian / Ubuntu の `xfonts-shinonome` (1:0.9.11-7) に入っています。

```console
$ python3 tools/build-font.py shnmk16.pcf.gz shnm8x16a.pcf.gz shnm8x16r.pcf.gz crates/umbra-draw/fonts/shinonome16.umf
```
