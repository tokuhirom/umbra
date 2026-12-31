# 無線チップ (CYW43439) の設定値

`nvram.txt` は、Pico W と Pico 2 W の基板に合わせた値。[embassy](https://github.com/embassy-rs/embassy) の
`cyw43-firmware/nvram_rp2040.txt` と同じもので、そこでは無線チップのファームウェアと一緒に
Permissive Binary License 1.0 で配られている。ビルドのときに、チップに渡す形に変える (`build.rs`)。

無線チップのファームウェアは、crates.io の `cyw43-firmware` に入っているものを使う。ライセンスの本文は、
配布物の `LICENSES.txt` に入れる (`tools/firmware-licenses.py`)。
