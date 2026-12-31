#!/usr/bin/env python3
"""ファームウェアと同じ BLE スタックで、書いた原稿が相手に届くことを、仮想の BLE で確かめる。

無線の部品と相手の BLE は Bumble、相手の保存は umbra-gate が受け持つ。Android を使う試験は android/e2e にある。

使い方: test.py <umbra-sim> <umbra-ble-link> <umbra-sim の examples/phone>
"""

import asyncio
import pathlib
import re
import subprocess
import sys
import tempfile
import time

from bumble.controller import Controller
from bumble.core import AdvertisingData, UUID
from bumble.device import Device, DeviceConfiguration
from bumble.gatt import Characteristic, Service
from bumble.hci import (
    HCI_COMMAND_STATUS_PENDING,
    Address,
    HCI_Command_Complete_Event,
    HCI_Encryption_Change_Event,
    HCI_ErrorCode,
    HCI_LE_Set_Random_Address_Command,
    HCI_StatusReturnParameters,
    LeFeatureMask,
)
from bumble.host import Host
from bumble.link import LocalLink
from bumble.pairing import PairingConfig, PairingDelegate
from bumble.transport.common import StreamPacketSource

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
    """受信アプリを入れたスマホ。アドレスは、Android と同じく時々変わる。"""

    def __init__(self, link, work, name):
        self.vault = work / name / "vault"
        self.private = work / name / "private"
        self.vault.mkdir(parents=True)
        self.private.mkdir()
        self.user = User()
        config = DeviceConfiguration(name=name, le_privacy_enabled=True, irk=name.encode().ljust(16, b"."))
        config.keystore = f"JsonKeyStore:{work / name / 'keys.json'}"
        host = Host()
        host.controller = Controller(name, link=link)
        self.device = Device(host=host, config=config)
        self.device.pairing_config_factory = lambda _: PairingConfig(sc=True, mitm=True, bonding=True, delegate=self.user)
        needs_encryption = Characteristic.WRITEABLE | Characteristic.WRITE_REQUIRES_ENCRYPTION
        upload = Characteristic(UPLOAD, Characteristic.Properties.WRITE_WITHOUT_RESPONSE, needs_encryption, bytes(1))
        self.reply = Characteristic(REPLY, Characteristic.Properties.NOTIFY, Characteristic.READABLE, bytes(1))
        self.device.add_service(Service(SERVICE, [upload, self.reply]))
        upload.on("write", lambda connection, value: self.receive(value))
        self.device.on("connection", self.connected)
        self.lost = asyncio.Event()

    def connected(self, connection):
        self.lost.clear()
        connection.on("disconnection", lambda _: self.lost.set())

    def receive(self, value):
        self.gate.stdin.write(len(value).to_bytes(2, "little") + value)

    async def start(self):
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
        await self.device.stop_advertising()
        # Bumble 0.0.236 の update_rpa は、無線の側に前のアドレスを渡す
        address = Address.generate_private_address(self.device.irk)
        await self.device.send_sync_command(HCI_LE_Set_Random_Address_Command(random_address=address))
        self.device.random_address = address
        await self.advertise()

    def files(self):
        paths = (path for path in self.vault.rglob("*") if path.is_file())
        return {str(path.relative_to(self.vault)): path.read_text() for path in paths}

    async def stop(self):
        await self.device.stop_advertising()
        self.answering.cancel()
        self.gate.terminate()
        await self.gate.wait()


class Chip(Controller):
    """Pico 2 W の無線チップに近づけたもの。"""

    le_features = Controller.le_features & ~LeFeatureMask.LE_EXTENDED_ADVERTISING

    def on_hci_le_remove_device_from_resolving_list_command(self, command):
        """Bumble にはなく、返事もしないので、呼んだ側が止まる。"""
        result = HCI_StatusReturnParameters(HCI_ErrorCode.UNKNOWN_CONNECTION_IDENTIFIER_ERROR)
        self.send_hci_packet(HCI_Command_Complete_Event(1, command.op_code, result))

    # 相手がペアリングを忘れたことにする
    forgotten = False

    def on_hci_le_enable_encryption_command(self, command):
        if not Chip.forgotten:
            return super().on_hci_le_enable_encryption_command(command)
        Chip.forgotten = False
        self._send_hci_command_status(HCI_COMMAND_STATUS_PENDING, command.op_code)
        reason = HCI_ErrorCode.PIN_OR_KEY_MISSING_ERROR
        self.send_hci_packet(HCI_Encryption_Change_Event(reason, command.connection_handle, 0))


class Radio:
    """PicoCalc の無線チップ。つなぐたびに、電源を入れ直したことにする。"""

    def __init__(self, link):
        self.link = link

    async def start(self):
        server = await asyncio.start_server(self.serve, "127.0.0.1", 0)
        self.address = "127.0.0.1:%d" % server.sockets[0].getsockname()[1]

    async def serve(self, reader, writer):
        source = StreamPacketSource()

        class Sink:
            def on_packet(self, packet):
                writer.write(packet)

        controller = Chip("pico", host_source=source, host_sink=Sink(), link=self.link)
        while data := await reader.read(4096):
            source.data_received(data)
        # 切らずに消えたら、相手からも切れたように見せる
        for connection in list(controller.le_connections.values()):
            controller.on_le_disconnected(connection, 8)
        self.link.remove_controller(controller)
        writer.close()


class Pico:
    def __init__(self, radio, work):
        self.radio, self.work, self.card = radio, work, work / "card"
        self.card.mkdir()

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


def step(name):
    print(f"\n== {name}")


def expect(phone, files):
    summary = {name: (len(text), text[:40]) for name, text in phone.files().items()}
    assert phone.files() == files, summary


async def run(work):
    link = LocalLink()
    radio, phone = Radio(link), Phone(link, work, "phone")
    await radio.start()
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
    stranger = Phone(link, work, "stranger")
    await stranger.start()
    await pico.sync("- ")
    expect(phone, {"無題.md": "私の名前- - "})
    assert not stranger.user.numbers
    await stranger.stop()

    step("長い原稿が途中で切れても、続きから届く")
    text = "吾輩は猫である。名前はまだ無い。\n" * 2600
    (pico.card / "長い.md").write_text(text[1:])
    (pico.card / ".umbra/recent").write_text("0\t長い.md\n")
    await pico.sync("wagahai<enter>", "--cut-after 60000", failure="バイトで切ります")
    _, messages = await pico.sync("")
    sent = int(re.search(r"(\d+) バイト送りました", messages)[1])
    assert sent < len(text.encode()) - 30000, f"started over: {sent} bytes"
    expect(phone, {"無題.md": "私の名前- - ", "長い.md": "わがはい" + text[1:]})

    step("鍵をなくしたら、ペアリングし直す")
    (work / "state/pairing").unlink()
    await pico.sync("- ")
    assert len(phone.user.numbers) == asked + 1

    step("相手が忘れていても、ペアリングし直す")
    Chip.forgotten = True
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
