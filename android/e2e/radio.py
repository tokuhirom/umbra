"""umbra-ble-link が TCP で話す HCI を、エミュレータの仮想の BLE (netsim) に中継する。使い方: radio.py <ポート>

つながるたびに、無線の部品を新しく作る。ファームウェアが、同期のたびに無線チップの電源を入れるのと同じになる。
"""

import asyncio
import sys

from bumble.transport import open_transport
from bumble.transport.common import StreamPacketSource


class Sink:
    def __init__(self, writer):
        self.writer = writer

    def on_packet(self, packet):
        self.writer.write(packet)


async def serve(reader, writer):
    async with await open_transport("android-netsim") as chip:
        chip.source.set_packet_sink(Sink(writer))
        commands = StreamPacketSource()
        commands.set_packet_sink(chip.sink)
        while data := await reader.read(4096):
            commands.data_received(data)
    writer.close()


async def main():
    server = await asyncio.start_server(serve, "127.0.0.1", int(sys.argv[1]))
    print("ready", flush=True)
    await server.serve_forever()


asyncio.run(main())
