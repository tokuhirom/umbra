package io.github.tokuhirom.umbra

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattServer
import android.bluetooth.BluetoothGattServerCallback
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.content.Context
import android.os.Handler
import android.os.ParcelUuid
import android.util.Log
import java.util.UUID

/**
 * PicoCalc から見つけてもらい、書き込まれたものを受け取って、通知で返事をする。
 *
 * 暗号化した接続でだけ読み書きできる。初めての相手なら、Android がペアリングを許可するかを尋ねる。
 * [Listener] もこのクラスの関数も、[worker] のスレッドで呼ぶ。
 */
@SuppressLint("MissingPermission") // 権限は MainActivity が求め、ReceiverService が確かめる
class BleServer(private val context: Context, private val worker: Handler, private val listener: Listener) {
    interface Listener {
        /** 見つけてもらえるようになった。 */
        fun onReady()

        fun onFailure(reason: String)

        fun onConnected(connected: Boolean)

        /** 返すものがなければ `null`。 */
        fun onWrite(data: ByteArray): ByteArray?
    }

    private val manager = context.getSystemService(BluetoothManager::class.java)
    private var server: BluetoothGattServer? = null

    /** 書き込んできた相手。スマホにつながっているほかの機器も知らされるので、つながっただけでは入れない。 */
    private val connected = mutableSetOf<BluetoothDevice>()
    private val replies = ArrayDeque<Pair<BluetoothDevice, ByteArray>>()

    /** 送り終えたという知らせを待っている相手。前の通知が終わるまで、次は送れない。 */
    private var sendingTo: BluetoothDevice? = null

    /** 知らせが来ないまま待ち続けると、つなぎ直すまで返事ができなくなる。 */
    private val giveUp = Runnable {
        Log.w(TAG, "notification was not confirmed, ${replies.size} waiting")
        sendingTo = null
        sendNext()
    }

    /** 今の接続で受け取った数。途中で止まったときに、どこまで届いていたかを調べる。 */
    private var writes = 0

    private val reply =
        BluetoothGattCharacteristic(REPLY, BluetoothGattCharacteristic.PROPERTY_NOTIFY, 0).apply {
            val permissions = BluetoothGattDescriptor.PERMISSION_READ_ENCRYPTED or BluetoothGattDescriptor.PERMISSION_WRITE_ENCRYPTED
            addDescriptor(BluetoothGattDescriptor(SUBSCRIPTION, permissions))
        }

    fun start() {
        val opened = manager.openGattServer(context, callback) ?: return listener.onFailure("Bluetooth を使えません")
        server = opened
        val upload =
            BluetoothGattCharacteristic(
                UPLOAD,
                BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE or BluetoothGattCharacteristic.PROPERTY_WRITE,
                BluetoothGattCharacteristic.PERMISSION_WRITE_ENCRYPTED,
            )
        val service = BluetoothGattService(SERVICE, BluetoothGattService.SERVICE_TYPE_PRIMARY)
        service.addCharacteristic(upload)
        service.addCharacteristic(reply)
        if (!opened.addService(service)) listener.onFailure("Bluetooth の準備ができません")
    }

    fun stop() {
        // Bluetooth が切れていれば、広告も一緒に止まっている
        if (manager.adapter?.isEnabled == true) manager.adapter.bluetoothLeAdvertiser?.stopAdvertising(advertising)
        server?.close()
        server = null
        connected.clear()
        replies.clear()
        sendingTo = null
        worker.removeCallbacks(giveUp)
    }

    private fun advertise() {
        val advertiser = manager.adapter?.bluetoothLeAdvertiser ?: return listener.onFailure("このスマホは BLE で見つけてもらえません")
        val settings =
            AdvertiseSettings.Builder()
                .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_POWER)
                .setConnectable(true)
                .build()
        val data = AdvertiseData.Builder().addServiceUuid(ParcelUuid(SERVICE)).build()
        advertiser.startAdvertising(settings, data, advertising)
    }

    private fun sendNext() {
        if (sendingTo != null) return
        val (device, data) = replies.removeFirstOrNull() ?: return
        val result = server?.notifyCharacteristicChanged(device, reply, false, data)
        if (result == BluetoothStatusCodes.SUCCESS) {
            sendingTo = device
            worker.postDelayed(giveUp, SENT_TIMEOUT)
        } else {
            // 届かなければ、相手が尋ね直す
            Log.w(TAG, "notify failed: $result")
            sendNext()
        }
    }

    /** 止めた後に届いたものは捨てる。 */
    private fun post(work: () -> Unit) {
        worker.post { if (server != null) work() }
    }

    private val advertising =
        object : AdvertiseCallback() {
            override fun onStartSuccess(settings: AdvertiseSettings) = post(listener::onReady)

            override fun onStartFailure(error: Int) = post { listener.onFailure("BLE の広告を始められません ($error)") }
        }

    private val callback =
        object : BluetoothGattServerCallback() {
            override fun onServiceAdded(status: Int, service: BluetoothGattService) = post {
                if (status == BluetoothGatt.GATT_SUCCESS) advertise() else listener.onFailure("Bluetooth の準備ができません ($status)")
            }

            override fun onConnectionStateChange(device: BluetoothDevice, status: Int, state: Int) = post {
                Log.i(TAG, "connection state $state, status $status, $writes writes, ${replies.size} replies waiting")
                writes = 0
                if (state != BluetoothProfile.STATE_CONNECTED) {
                    replies.removeAll { it.first == device }
                    if (sendingTo == device) {
                        worker.removeCallbacks(giveUp)
                        sendingTo = null
                        sendNext()
                    }
                    if (connected.remove(device) && connected.isEmpty()) listener.onConnected(false)
                }
            }

            override fun onCharacteristicWriteRequest(
                device: BluetoothDevice,
                request: Int,
                characteristic: BluetoothGattCharacteristic,
                prepared: Boolean,
                needsResponse: Boolean,
                offset: Int,
                value: ByteArray,
            ) = post {
                // 分けて書く方法は使わない決まり
                val accepted = characteristic.uuid == UPLOAD && !prepared && offset == 0
                respond(device, request, needsResponse, accepted)
                writes++
                if (accepted && connected.add(device)) listener.onConnected(true)
                val answer = if (accepted) listener.onWrite(value) else null
                if (answer != null) {
                    replies += device to answer
                    sendNext()
                }
            }

            override fun onDescriptorWriteRequest(
                device: BluetoothDevice,
                request: Int,
                descriptor: BluetoothGattDescriptor,
                prepared: Boolean,
                needsResponse: Boolean,
                offset: Int,
                value: ByteArray,
            ) = post { respond(device, request, needsResponse, descriptor.uuid == SUBSCRIPTION && !prepared) }

            override fun onNotificationSent(device: BluetoothDevice, status: Int) = post {
                worker.removeCallbacks(giveUp)
                sendingTo = null
                sendNext()
            }
        }

    private fun respond(device: BluetoothDevice, request: Int, needed: Boolean, accepted: Boolean) {
        val status = if (accepted) BluetoothGatt.GATT_SUCCESS else BluetoothGatt.GATT_REQUEST_NOT_SUPPORTED
        if (needed) server?.sendResponse(device, request, status, 0, null)
    }

    private companion object {
        /** 送り終えたという知らせを待つ時間 (ミリ秒)。相手が尋ね直すのをやめるまでより短くする。 */
        const val SENT_TIMEOUT = 3_000L

        val SERVICE: UUID = UUID.fromString("7cca2b3b-1ee9-422f-9571-6ce0895bb3fc")
        val UPLOAD: UUID = UUID.fromString("0a4e4cd0-576c-484d-a2f3-d0ac9ae8748d")
        val REPLY: UUID = UUID.fromString("565037fc-82af-4c60-8561-cd514a5d83d6")

        /** 通知を求めるときに書く場所。BLE の仕様で決まっている。 */
        val SUBSCRIPTION: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
    }
}
