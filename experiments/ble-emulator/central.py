"""PicoCalc の役。エミュレータの GATT サーバーへつなぎ、書いたものが通知で戻るかを調べる。"""
import asyncio, collections, sys, time
from bumble.core import AdvertisingData, UUID
from bumble.device import Device, Peer
from bumble.hci import Address
from bumble.transport import open_transport

SERVICE = UUID('7cca2b3b-1ee9-422f-9571-6ce0895bb3fc')
UPLOAD = UUID('0a4e4cd0-576c-484d-a2f3-d0ac9ae8748d')
REPLY = UUID('565037fc-82af-4c60-8561-cd514a5d83d6')
ROUNDS, PACKETS = 10, 200


async def one_round(device, last):
    start = time.monotonic()
    found = asyncio.get_running_loop().create_future()

    def seen(ad):
        uuids = ad.data.get(AdvertisingData.COMPLETE_LIST_OF_128_BIT_SERVICE_CLASS_UUIDS) or []
        if SERVICE in uuids and not found.done():
            found.set_result(ad.address)

    device.on('advertisement', seen)
    await device.start_scanning(active=True)
    try:
        address = await asyncio.wait_for(found, 30)
    finally:
        await device.stop_scanning()
    device.remove_listener('advertisement', seen)
    scanned = time.monotonic()
    connection = await asyncio.wait_for(device.connect(address), 20)
    peer = Peer(connection)
    mtu = await peer.request_mtu(247)
    await peer.discover_services()
    await peer.discover_characteristics()
    [upload] = peer.get_characteristics_by_uuid(UPLOAD)
    [reply] = peer.get_characteristics_by_uuid(REPLY)
    got = collections.deque()
    await peer.subscribe(reply, lambda value: got.append(bytes(value)))
    connected = time.monotonic()
    sent = [i.to_bytes(4, 'little') * ((mtu - 3) // 4) for i in range(1, PACKETS + 1)]
    for data in sent:
        await upload.write_value(data, with_response=False)
    deadline = time.monotonic() + 10
    while len(got) < len(sent) and time.monotonic() < deadline:
        await asyncio.sleep(0.01)
    ended = time.monotonic()
    print(f'scan {scanned - start:.2f}s connect {connected - scanned:.2f}s mtu {mtu} '
          f'echo {len(got)}/{len(sent)} in {ended - connected:.2f}s '
          f'{"same" if list(got) == sent else "DIFFERENT"}', flush=True)
    if last:
        await upload.write_value(b'\0', with_response=False)
        await asyncio.sleep(1)
    await connection.disconnect()
    return list(got) == sent


async def main():
    async with await open_transport(sys.argv[1]) as (source, sink):
        device = Device.with_hci('umbra', Address('F0:F1:F2:F3:F4:F5'), source, sink)
        await device.power_on()
        good = 0
        for i in range(ROUNDS):
            try:
                good += await one_round(device, i == ROUNDS - 1)
            except Exception as e:
                print(f'round {i} failed: {e!r}', flush=True)
        print(f'{good}/{ROUNDS} rounds ok')
        return good != ROUNDS

sys.exit(asyncio.run(main()))
