# Android エミュレータと仮想 BLE は CI で使えるか

実機と電波なしで、Android の BLE を通すテストを GitHub Actions で動かせるかを調べた。

## 結論

使える。6 台で 20 回ずつ接続し、120 回すべてで送受信が最後まで終わった。1 台あたり 3 分から 3 分 20 秒かかる。

## 構成

- `ubuntu-latest` の標準ランナー。KVM を使える権限を付ける。
- Android 15 (API 35、`google_apis`、x86_64) のエミュレータ。付属の netsim が仮想の電波になる。
- PicoCalc の役は、Python の BLE 実装 [Bumble](https://google.github.io/bumble/platforms/android.html) 0.0.236。
- エミュレータの中では、試験用のアプリが GATT サーバーになり、書き込まれたものを通知でそのまま返す。

スクリプトは[ブランチ `claude/ble-emulator-experiment`](https://github.com/tokuhirom/umbra/tree/claude/ble-emulator-experiment/experiments/ble-emulator) にある。

## 測定

1 回ごとに、探す、つなぐ、MTU を 247 にする、244 バイトを 200 個送って返事を確かめる、切る、を行った。

| 送り方 | 台数 × 回数 | 最後まで届いた | 送り直し |
| --- | --- | --- | --- |
| 200 個を続けて送り、送り直さない | 1 × 10 | 6 回 | なし |
| 約 4 KB ごとに返事を待つ ([同期の手順](../sync-protocol.md)と同じ) | 6 × 20 | 120 回 | 0 回 |

- 続けて送ると、起動直後の 4 回で 32 から 168 個しか返らなかった。どちら向きで欠けたかは調べていない。
  送る量を抑えることと、欠けたときに送り直すことの両方が要る。
- 約 4 KB ごとに待つ送り方では、200 個の往復に平均 1.6 から 2.5 秒かかった。仮想の電波なので、実機の速度は分からない。
- エミュレータは約 30 秒で起動した。残りは、イメージの取得とアプリの準備など。

[送り直さない測定](https://github.com/tokuhirom/umbra/actions/runs/52797342979)と、
[4 KB ごとに待つ測定](https://github.com/tokuhirom/umbra/actions/runs/52798062460)の記録がある。

## 気を付けること

- アプリに BLE の権限を付けても、すぐには効かず `SecurityException` になることがあった。長いときは 6 秒ほどかかった。
  待ってやり直せば進む。
- `ANDROID_AVD_HOME` を決めておかないと、作った仮想デバイスをエミュレータが見つけられないことがある。

## 確かめていないこと

- ペアリングと暗号化。
- 本物の手順 (`umbra-sync` と `android/gate`) を通すこと。Vault への保存も含む。
- ほかの Android の版。機種ごとの違いは、エミュレータでは分からない。
- 日を置いて繰り返したときの安定性。
