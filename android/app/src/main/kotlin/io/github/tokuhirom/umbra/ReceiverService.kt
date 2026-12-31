package io.github.tokuhirom.umbra

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.util.Log
import java.io.IOException
import java.util.TimeZone
import umbra.gate.DirectoryFiles
import umbra.gate.Gate
import umbra.gate.Message
import umbra.gate.Reason

/** 画面を閉じていても、PicoCalc からの同期に応じる。 */
class ReceiverService : Service() {
    private lateinit var settings: Settings
    private lateinit var thread: HandlerThread
    private lateinit var worker: Handler

    // ここから下は worker のスレッドだけが触る
    private var ble: BleServer? = null
    private var gate: Gate? = null
    private var vault: Uri? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        settings = Settings(this)
        thread = HandlerThread("receiver").apply { start() }
        worker = Handler(thread.looper)
        registerReceiver(bluetoothChanged, IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED))
    }

    /** 画面を開くたびにも呼ばれる。 */
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!settings.receiving || !isPermitted(this)) {
            stopSelf()
            return START_NOT_STICKY
        }
        startForeground(NOTIFICATION, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        worker.post {
            // 同期の途中かもしれないので、変わっていなければそのまま続ける
            if (ble == null || vault != settings.vault) restart()
        }
        return START_STICKY
    }

    override fun onDestroy() {
        unregisterReceiver(bluetoothChanged)
        worker.post {
            ble?.stop()
            show("止まっています")
        }
        thread.quitSafely()
    }

    private val bluetoothChanged =
        object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                when (intent.getIntExtra(BluetoothAdapter.EXTRA_STATE, BluetoothAdapter.ERROR)) {
                    BluetoothAdapter.STATE_ON, BluetoothAdapter.STATE_OFF -> worker.post(::restart)
                }
            }
        }

    private fun restart() {
        ble?.stop()
        ble = null
        gate = null
        vault = settings.vault
        val folder = vault ?: return show("フォルダを選んでください")
        val opened =
            try {
                // 前にそろえた内容の記録は、フォルダごとに分ける
                val private = filesDir.resolve("gate/${folder.toString().hashCode().toUInt()}")
                Gate(VaultFiles(contentResolver, folder), DirectoryFiles(private), ::onWritten, ::onTaken)
            } catch (e: IOException) {
                Log.e(TAG, "cannot start", e)
                return show("同期の準備ができません")
            }
        gate = opened
        try {
            opened.recover()
        } catch (e: IOException) {
            // 次に同期するときにも試す
            Log.w(TAG, "cannot recover", e)
        }
        if (getSystemService(BluetoothManager::class.java).adapter?.isEnabled != true) {
            return show("Bluetooth を入れてください")
        }
        show("準備しています")
        // 始めてすぐに失敗しても、onFailure が片付けられるようにする
        val server = BleServer(this, worker, listener)
        ble = server
        server.start()
    }

    private fun onWritten(path: String) {
        Log.i(TAG, "wrote $path")
        settings.remember("PicoCalc から: $path")
    }

    private fun onTaken(path: String) {
        Log.i(TAG, "gave $path")
        settings.remember("PicoCalc へ: $path")
    }

    private val listener =
        object : BleServer.Listener {
            /** 直前の失敗。切れた後も、次につながるまで出しておく。 */
            private var problem: String? = null

            override fun onReady() = show(WAITING)

            override fun onFailure(reason: String) {
                // 次に画面を開いたときに始め直す
                ble?.stop()
                ble = null
                show(reason)
            }

            override fun onConnected(connected: Boolean) {
                if (connected) problem = null
                show(problem ?: if (connected) "PicoCalc とつながっています" else WAITING)
            }

            override fun onWrite(data: ByteArray): ByteArray? {
                val answer = gate?.receive(data, ::now)
                if (answer is Message.Refused) {
                    problem = if (answer.reason == Reason.STORAGE) "フォルダを読み書きできません。選び直してください" else "受け取れない原稿がありました"
                    problem?.let(::show)
                } else if (answer is Message.Saved || answer is Message.Noted) {
                    // 最近の変更の一覧を描き直す
                    show(state)
                }
                return answer?.encode()
            }
        }

    private fun now(): Message.Time {
        val millis = System.currentTimeMillis()
        return Message.Time(0, millis / 1000, (TimeZone.getDefault().getOffset(millis) / 60_000).toShort())
    }

    private fun notification(): Notification {
        val channel = NotificationChannel("receiver", "同期", NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, channel.id)
            .setSmallIcon(R.drawable.icon)
            .setContentTitle("PicoCalc と同期できます")
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    companion object {
        val PERMISSIONS = arrayOf(Manifest.permission.BLUETOOTH_ADVERTISE, Manifest.permission.BLUETOOTH_CONNECT)
        private const val NOTIFICATION = 1
        private const val WAITING = "PicoCalc を待っています"
        private val main = Handler(Looper.getMainLooper())

        /** 画面に出す状態。 */
        @Volatile
        var state = "止まっています"
            private set

        /** [state] か、最近の変更が変わったときに呼ぶ。主スレッドだけが触る。 */
        var onChange: (() -> Unit)? = null

        private fun show(text: String) {
            Log.i(TAG, "state: $text")
            state = text
            main.post { onChange?.invoke() }
        }

        fun isPermitted(context: Context) =
            PERMISSIONS.all { context.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }

        /** 設定に合わせて、始めるか、始め直すか、止める。 */
        fun apply(context: Context) {
            val intent = Intent(context, ReceiverService::class.java)
            // 権限がないと、この種類のサービスは始められない
            if (Settings(context).receiving && isPermitted(context)) context.startForegroundService(intent) else context.stopService(intent)
        }
    }
}
