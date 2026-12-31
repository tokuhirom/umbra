#!/usr/bin/env python3
"""ファームウェアと同じ BLE スタックで、書いた原稿が相手に届くことを、仮想の BLE で確かめる。

無線の部品は、Android のエミュレータと同じ RootCanal。相手の BLE は Bumble、相手の保存は umbra-gate が受け持つ。Android を使う試験は android/e2e にある。

使い方: test.py <umbra-sim> <umbra-ble-link> <umbra-sim の examples/phone>
"""

import asyncio
import pathlib
import re
import socket
import subprocess
import sys
import tempfile
import time

from bumble.core import AdvertisingData, UUID
from bumble.device import Device, DeviceConfiguration
from bumble.gatt import Characteristic, Service
from bumble.hci import Address, HCI_LE_Set_Random_Address_Command
from bumble.host import Host
from bumble.pairing import PairingConfig, PairingDelegate
from bumble.transport import open_transport
from rootcanal.binaries import get_package_binary_resource_path

SIM, LINK, PHONE = (str(pathlib.Path(path).resolve()) for path in sys.argv[1:4])
SERVICE = "7cca2b3b-1ee9-422f-9571-6ce0895bb3fc"
UPLOAD = "0a4e4cd0-576c-484d-a2f3-d0ac9ae8748d"
REPLY = "565037fc-82af-4c60-8561-cd514a5d83d6"


class User(PairingDelegate):
    """スマホを見ている人。"""

    def __init__(self):
        super().__init__(PairingDelegate.DISPLAY_OUTPUT_AND_YES_NO_INPUT)
        self.accepts = True
        self.numbers = []

    async def compare_numbers(self, number, digits):
        self.numbers.append(f"{number:0{digits}}")
        # 使う人が確かめるまでの間も、つながったままでいる
        await asyncio.sleep(1)
        return self.accepts


class Phone:
    """同期アプリを入れたスマホ。アドレスは、Android と同じく時々変わる。"""

    def __init__(self, radio, work, name):
        self.radio, self.name, self.keys = radio, name, work / name / "keys.json"
        self.lost = asyncio.Event()
        self.vault = work / name / "vault"
        self.private = work / name / "private"
        self.vault.mkdir(parents=True)
        self.private.mkdir()
        self.user = User()

    def connected(self, connection):
        self.lost.clear()
        connection.on("disconnection", lambda _: self.lost.set())

    def receive(self, value):
        self.gate.stdin.write(len(value).to_bytes(2, "little") + value)

    async def start(self):
        config = DeviceConfiguration(name=self.name, le_privacy_enabled=True, irk=self.name.encode().ljust(16, b"."))
        config.keystore = f"JsonKeyStore:{self.keys}"
        self.chip = await open_transport(f"tcp-client:{self.radio.address}")
        self.device = Device(host=Host(self.chip.source, self.chip.sink), config=config)
        self.device.pairing_config_factory = lambda _: PairingConfig(sc=True, mitm=True, bonding=True, delegate=self.user)
        needs_encryption = Characteristic.WRITEABLE | Characteristic.WRITE_REQUIRES_ENCRYPTION
        upload = Characteristic(UPLOAD, Characteristic.Properties.WRITE_WITHOUT_RESPONSE, needs_encryption, bytes(1))
        self.reply = Characteristic(REPLY, Characteristic.Properties.NOTIFY, Characteristic.READABLE, bytes(1))
        self.device.add_service(Service(SERVICE, [upload, self.reply]))
        upload.on("write", lambda connection, value: self.receive(value))
        self.device.on("connection", self.connected)
        self.gate = await asyncio.create_subprocess_exec(
            PHONE, self.vault, self.private, stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        self.answering = asyncio.create_task(self.answer())
        await self.device.power_on()
        await self.advertise()

    async def advertise(self):
        data = AdvertisingData([(AdvertisingData.COMPLETE_LIST_OF_128_BIT_SERVICE_CLASS_UUIDS, bytes(UUID(SERVICE)))])
        await self.device.start_advertising(advertising_data=bytes(data), auto_restart=True)

    async def answer(self):
        while True:
            size = int.from_bytes(await self.gate.stdout.readexactly(2), "little")
            await self.device.notify_subscribers(self.reply, await self.gate.stdout.readexactly(size))

    async def change_address(self):
        # 切れた後に、また知らせ始めるのを待つ
        await asyncio.sleep(1)
        await self.device.stop_advertising()
        # Bumble 0.0.236 の update_rpa は、無線の側に前のアドレスを渡す
        address = Address.generate_private_address(self.device.irk)
        await self.device.send_sync_command(HCI_LE_Set_Random_Address_Command(random_address=address))
        self.device.random_address = address
        await self.advertise()

    def files(self):
        return read_all(self.vault)

    async def stop(self):
        self.answering.cancel()
        self.gate.terminate()
        await self.gate.wait()
        await self.chip.close()


class Radio:
    """電波と無線の部品。つなぐたびに、部品が 1 つ増える。"""

    async def start(self):
        servers = [socket.create_server(("127.0.0.1", 0)) for _ in range(4)]
        ports = [server.getsockname()[1] for server in servers]
        for server in servers:
            server.close()
        self.address = f"127.0.0.1:{ports[0]}"
        names = ["hci_port", "test_port", "link_port", "link_ble_port"]
        self.process = await asyncio.create_subprocess_exec(
            get_package_binary_resource_path("rootcanal"),
            *(f"-{name}={port}" for name, port in zip(names, ports)),
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(100):
            try:
                return socket.create_connection(("127.0.0.1", ports[0])).close()
            except ConnectionRefusedError:
                await asyncio.sleep(0.1)
        raise AssertionError("RootCanal が動き始めない")

    async def stop(self):
        self.process.terminate()
        await self.process.wait()


class Pico:
    def __init__(self, radio, work):
        self.radio, self.work, self.card = radio, work, work / "card"
        self.card.mkdir()

    def files(self):
        return {name: text for name, text in read_all(self.card).items() if not name.startswith(".umbra/")}

    async def sync(self, keys, options="", failure=None):
        """シミュレータでキーを打ち、同期が終わるまで待つ。`failure` は、できないはずのときの理由。"""
        link = f"{LINK} {self.radio.address} --state {self.work / 'state'} {options}"
        started = time.monotonic()
        process = await asyncio.create_subprocess_exec(
            SIM, "--link", link, "--script", f"{keys}<esc>y", self.card, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        )
        output, messages = (data.decode() for data in await asyncio.wait_for(process.communicate(), 120))
        print(f"sync {time.monotonic() - started:.1f}s", messages.strip().replace("\n", " / "))
        if failure:
            assert process.returncode and failure in messages, output
        else:
            assert process.returncode == 0 and "送済" in output, output
        return output, messages


def read_all(folder):
    paths = (path for path in folder.rglob("*") if path.is_file())
    return {str(path.relative_to(folder)): path.read_text() for path in paths}


def step(name):
    print(f"\n== {name}")


def expect(side, files):
    summary = {name: (len(text), text[:40]) for name, text in side.files().items()}
    assert side.files() == files, summary


async def run(work):
    radio = Radio()
    await radio.start()
    try:
        await scenario(radio, work)
    finally:
        await radio.stop()


async def scenario(radio, work):
    phone = Phone(radio, work, "phone")
    pico = Pico(radio, work)

    step("相手がいなければ、あきらめる")
    await pico.sync("", failure="NotFound")

    step("数字を断られたら、つながない")
    await phone.start()
    phone.user.accepts = False
    await pico.sync("watashinonamae<space><enter>", failure="Unpaired")
    expect(phone, {})

    step("数字を見比べてペアリングし、書いたものを送る")
    phone.user.accepts = True
    output, messages = await pico.sync("")
    # 時計も合う
    assert "--:--" not in output, output
    assert re.search(r"数字は (\d{6})", messages)[1] == phone.user.numbers[-1]
    expect(phone, {"無題.md": "私の名前"})
    # 黙って消えず、切ったことを伝えている
    assert phone.lost.is_set()

    step("次からは尋ねない。相手のアドレスが変わっていても分かる")
    asked = len(phone.user.numbers)
    await phone.change_address()
    await pico.sync("<end>- ")
    expect(phone, {"無題.md": "私の名前- "})
    assert len(phone.user.numbers) == asked

    step("ほかの人のスマホが近くにあっても、いつもの相手に送る")
    stranger = Phone(radio, work, "stranger")
    await stranger.start()
    await pico.sync("- ")
    expect(phone, {"無題.md": "私の名前- - "})
    assert not stranger.user.numbers
    await stranger.stop()

    step("スマホで足したもの、書き換えたもの、消したものが、カードに届く")
    (phone.vault / "無題.md").write_text("スマホで書いた")
    (phone.vault / "メモ.txt").write_text("新しいメモ")
    await pico.sync("")
    both = {"無題.md": "スマホで書いた", "メモ.txt": "新しいメモ"}
    expect(phone, both)
    expect(pico, both)
    (phone.vault / "メモ.txt").unlink()
    await pico.sync("")
    expect(phone, {"無題.md": "スマホで書いた"})
    expect(pico, {"無題.md": "スマホで書いた", ".trash/メモ.txt": "新しいメモ"})

    step("両方で書き換えたら、どちらにも両方が残る")
    (phone.vault / "無題.md").write_text("スマホの続き")
    await pico.sync("<end>- ")
    short = {"無題.md": "スマホの続き", "無題 (PicoCalc).md": "スマホで書いた- "}
    expect(phone, short)
    expect(pico, short | {".trash/メモ.txt": "新しいメモ"})

    step("長い原稿が途中で切れても、続きから届く")
    text = "吾輩は猫である。名前はまだ無い。\n" * 2600
    (pico.card / "長い.md").write_text(text[1:])
    (pico.card / ".umbra/recent").write_text("0\t長い.md\n")
    await pico.sync("wagahai<enter>", "--cut-after 60000", failure="バイトで切ります")
    _, messages = await pico.sync("")
    sent = int(re.search(r"(\d+) バイト送りました", messages)[1])
    assert sent < len(text.encode()) - 30000, f"started over: {sent} bytes"
    expect(phone, short | {"長い.md": "わがはい" + text[1:]})

    step("長い原稿も、スマホから届く")
    (phone.vault / "長い.md").write_text(text)
    await pico.sync("")
    expect(phone, short | {"長い.md": text})
    expect(pico, short | {"長い.md": text, ".trash/メモ.txt": "新しいメモ"})

    step("鍵をなくしたら、ペアリングし直す")
    (work / "state/pairing").unlink()
    await pico.sync("- ")
    assert len(phone.user.numbers) == asked + 1

    step("相手が忘れていても、ペアリングし直す")
    await phone.device.keystore.delete_all()
    await pico.sync("- ")
    assert len(phone.user.numbers) == asked + 2
    await pico.sync("- ")
    assert len(phone.user.numbers) == asked + 2
    await phone.stop()
    print("\nOK")


def main():
    with tempfile.TemporaryDirectory() as work:
        asyncio.run(run(pathlib.Path(work)))


if __name__ == "__main__":
    main()
