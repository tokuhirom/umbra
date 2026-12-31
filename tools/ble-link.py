#!/usr/bin/env python3
"""シミュレータを、本物の BLE で Android の受信アプリにつなぐ。

umbra-sim の --link に渡して使う。標準入出力の形式は crates/umbra-sim/src/link.rs にある。
BLE は OS を通さず、Bumble (pip install bumble) が直接扱う。Linux では先に Bluetooth を止める。

  sudo systemctl stop bluetooth
  umbra-sim --link 'sudo venv/bin/python tools/ble-link.py hci-socket:0' ~/notes
"""

import argparse
import asyncio
import fcntl
import pathlib
import secrets
import socket
import sys

from bumble.core import AdvertisingData, UUID
from bumble.device import Device, DeviceConfiguration, Peer
from bumble.hci import Address
from bumble.keys import JsonKeyStore
from bumble.pairing import PairingConfig, PairingDelegate
from bumble.transport import open_transport

SERVICE = UUID("7cca2b3b-1ee9-422f-9571-6ce0895bb3fc")
UPLOAD = UUID("0a4e4cd0-576c-484d-a2f3-d0ac9ae8748d")
REPLY = UUID("565037fc-82af-4c60-8561-cd514a5d83d6")
MTU = 247


def log(message):
    print(f"ble-link: {message}", file=sys.stderr, flush=True)


def emit(frame):
    sys.stdout.buffer.write(len(frame).to_bytes(2, "little") + frame)
    sys.stdout.buffer.flush()


def own_address(state):
    """相手が同じ機器だと分かるよう、最初に決めたアドレスを使い続ける。"""
    path = state / "address"
    if not path.exists():
        first, *rest = secrets.token_bytes(6)
        # 上位 2 ビットが 11 なら、変わらないアドレスになる
        path.write_text(":".join(f"{byte:02X}" for byte in [first | 0xC0, *rest]))
    return Address(path.read_text())


def release(transport):
    """Linux の Bluetooth を OS から切り離す。動いたままだと、Bumble が直接使えない。"""
    kind, _, index = transport.partition(":")
    if kind == "hci-socket":
        HCIDEVDOWN = 0x400448CA
        with socket.socket(socket.AF_BLUETOOTH, socket.SOCK_RAW, socket.BTPROTO_HCI) as control:
            fcntl.ioctl(control.fileno(), HCIDEVDOWN, int(index or 0))


async def find(device, timeout):
    found = asyncio.get_running_loop().create_future()

    def seen(ad):
        kinds = (
            AdvertisingData.COMPLETE_LIST_OF_128_BIT_SERVICE_CLASS_UUIDS,
            AdvertisingData.INCOMPLETE_LIST_OF_128_BIT_SERVICE_CLASS_UUIDS,
        )
        if any(SERVICE in (ad.data.get(kind) or []) for kind in kinds) and not found.done():
            found.set_result(ad.address)

    device.on("advertisement", seen)
    await device.start_scanning(active=True)
    try:
        return await asyncio.wait_for(found, timeout)
    except asyncio.TimeoutError:
        sys.exit("ble-link: スマホが見つかりません")
    finally:
        await device.stop_scanning()


async def secure(device, connection, timeout):
    """前にペアリングした相手ならその鍵で、初めてならペアリングして暗号化する。"""
    peer = str(connection.peer_address)
    if await device.keystore.get(peer):
        try:
            return await asyncio.wait_for(connection.encrypt(), 10)
        except Exception as e:
            await device.keystore.delete(peer)
            sys.exit(f"ble-link: スマホがペアリングを忘れています。もう一度同期してください ({e!r})")
    log("ペアリングします。スマホの画面か通知で許可してください")
    await asyncio.wait_for(connection.pair(), timeout)
    log("ペアリングしました")


async def run(args):
    release(args.transport)
    args.state.mkdir(parents=True, exist_ok=True)
    async with await open_transport(args.transport) as (source, sink):
        config = DeviceConfiguration(name="Umbra", address=own_address(args.state))
        device = Device.from_config_with_hci(config, source, sink)
        # 既定では Bluetooth の部品のアドレスごとに分かれる。仮想の BLE では、そのアドレスが毎回変わる
        device.keystore = JsonKeyStore("umbra", str(args.state / "keys.json"))
        delegate = PairingDelegate(PairingDelegate.NO_OUTPUT_NO_INPUT)
        device.pairing_config_factory = lambda _: PairingConfig(delegate=delegate)
        await device.power_on()
        connection = await asyncio.wait_for(device.connect(await find(device, args.scan)), 20)
        try:
            await talk(args, device, connection)
        finally:
            if not args.cut_after and device.lookup_connection(connection.handle):
                await connection.disconnect()


async def talk(args, device, connection):
    lost = asyncio.Event()
    # こちらから切ろうとしているか
    leaving = False

    def on_lost(reason):
        if not leaving:
            log(f"切れました (理由 0x{reason:02x})")
        lost.set()

    connection.on("disconnection", on_lost)
    await secure(device, connection, args.pair)
    peer = Peer(connection)
    mtu = await peer.request_mtu(MTU)
    [service] = await peer.discover_service(SERVICE)
    await service.discover_characteristics([UPLOAD, REPLY])
    [upload] = service.get_characteristics_by_uuid(UPLOAD)
    [reply] = service.get_characteristics_by_uuid(REPLY)
    await reply.discover_descriptors()
    replies = 0

    def answered(value):
        nonlocal replies
        replies += 1
        emit(bytes(value))

    await reply.subscribe(answered)
    log(f"つながりました (MTU {mtu})")
    emit(min(mtu - 3, 512).to_bytes(2, "little"))

    reader = asyncio.StreamReader()
    await asyncio.get_running_loop().connect_read_pipe(
        lambda: asyncio.StreamReaderProtocol(reader), sys.stdin
    )

    async def forward():
        nonlocal leaving
        sent = 0
        while True:
            try:
                frame = await reader.readexactly(int.from_bytes(await reader.readexactly(2), "little"))
            except asyncio.IncompleteReadError:
                leaving = True
                log(f"{sent} バイト送りました (返事 {replies} 件)")
                return
            await upload.write_value(frame, with_response=False)
            sent += len(frame)
            if args.cut_after and sent >= args.cut_after:
                leaving = True
                log(f"{sent} バイトで切ります")
                await connection.disconnect()
                return

    tasks = [asyncio.create_task(forward()), asyncio.create_task(lost.wait())]
    done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    for task in tasks:
        task.cancel()
    for task in done:
        task.result()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("transport", help="Bumble のトランスポート (hci-socket:0、android-netsim など)")
    parser.add_argument("--state", type=pathlib.Path, default=pathlib.Path("~/.local/state/umbra-ble").expanduser(),
                        help="アドレスとペアリングの鍵を置くフォルダ")
    parser.add_argument("--scan", type=float, default=15, help="探す秒数")
    parser.add_argument("--pair", type=float, default=60, help="スマホでの許可を待つ秒数")
    parser.add_argument("--cut-after", type=int, help="テスト用。これだけ送ったら切る (バイト)")
    asyncio.run(run(parser.parse_args()))


if __name__ == "__main__":
    main()
