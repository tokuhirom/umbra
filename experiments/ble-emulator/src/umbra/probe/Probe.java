package umbra.probe;

import android.app.Instrumentation;
import android.bluetooth.*;
import android.bluetooth.le.*;
import android.os.Bundle;
import android.os.ParcelUuid;
import android.util.Log;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/** GATT サーバーになり、書き込まれたバイト列をそのまま通知で返す。 */
public class Probe extends Instrumentation {
    static final UUID SERVICE = UUID.fromString("7cca2b3b-1ee9-422f-9571-6ce0895bb3fc");
    static final UUID UPLOAD = UUID.fromString("0a4e4cd0-576c-484d-a2f3-d0ac9ae8748d");
    static final UUID REPLY = UUID.fromString("565037fc-82af-4c60-8561-cd514a5d83d6");
    static final UUID CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");
    static final String TAG = "umbra";

    BluetoothGattServer server;
    BluetoothGattCharacteristic reply;
    final CountDownLatch done = new CountDownLatch(1);

    @Override public void onCreate(Bundle args) { start(); }

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            BluetoothManager manager = getTargetContext().getSystemService(BluetoothManager.class);
            // 権限を付けた直後は、まだ効いていないことがある
            for (int i = 0; server == null; i++) {
                try {
                    server = manager.openGattServer(getTargetContext(), callback);
                } catch (SecurityException e) {
                    if (i == 20) throw e;
                    Log.w(TAG, "not permitted yet " + i);
                    Thread.sleep(1000);
                }
            }
            BluetoothGattService service =
                new BluetoothGattService(SERVICE, BluetoothGattService.SERVICE_TYPE_PRIMARY);
            service.addCharacteristic(new BluetoothGattCharacteristic(UPLOAD,
                BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE | BluetoothGattCharacteristic.PROPERTY_WRITE,
                BluetoothGattCharacteristic.PERMISSION_WRITE));
            reply = new BluetoothGattCharacteristic(REPLY,
                BluetoothGattCharacteristic.PROPERTY_NOTIFY, 0);
            reply.addDescriptor(new BluetoothGattDescriptor(CCCD,
                BluetoothGattDescriptor.PERMISSION_READ | BluetoothGattDescriptor.PERMISSION_WRITE));
            service.addCharacteristic(reply);
            server.addService(service);
            AdvertiseSettings settings = new AdvertiseSettings.Builder()
                .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
                .setConnectable(true).build();
            AdvertiseData data = new AdvertiseData.Builder()
                .addServiceUuid(new ParcelUuid(SERVICE)).build();
            manager.getAdapter().getBluetoothLeAdvertiser().startAdvertising(settings, data,
                new AdvertiseCallback() {
                    @Override public void onStartSuccess(AdvertiseSettings s) { Log.i(TAG, "advertising"); }
                    @Override public void onStartFailure(int e) { Log.e(TAG, "advertise failed " + e); done.countDown(); }
                });
            result.putBoolean("finished", done.await(5, TimeUnit.MINUTES));
        } catch (Throwable t) {
            Log.e(TAG, "probe", t);
            result.putString("error", t.toString());
        }
        finish(0, result);
    }

    final BluetoothGattServerCallback callback = new BluetoothGattServerCallback() {
        @Override public void onConnectionStateChange(BluetoothDevice d, int status, int state) {
            Log.i(TAG, "connection " + state);
        }
        @Override public void onMtuChanged(BluetoothDevice d, int mtu) { Log.i(TAG, "mtu " + mtu); }
        @Override public void onDescriptorWriteRequest(BluetoothDevice d, int id,
                BluetoothGattDescriptor x, boolean prepared, boolean respond, int offset, byte[] value) {
            if (respond) server.sendResponse(d, id, BluetoothGatt.GATT_SUCCESS, offset, value);
        }
        @Override public void onCharacteristicWriteRequest(BluetoothDevice d, int id,
                BluetoothGattCharacteristic c, boolean prepared, boolean respond, int offset, byte[] value) {
            if (respond) server.sendResponse(d, id, BluetoothGatt.GATT_SUCCESS, offset, value);
            if (value.length == 1 && value[0] == 0) { done.countDown(); return; }
            int r = server.notifyCharacteristicChanged(d, reply, false, value);
            if (r != BluetoothStatusCodes.SUCCESS) Log.w(TAG, "notify " + r);
        }
    };
}
