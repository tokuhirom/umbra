package io.github.tokuhirom.umbra

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** スマホの起動し直しや、アプリの更新の後も、受け取りを続ける。 */
class RestartReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (Settings(context).receiving) ReceiverService.apply(context)
    }
}
