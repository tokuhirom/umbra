package io.github.tokuhirom.umbra

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract

const val TAG = "umbra"

/** 使う人が選んだことと、最近の変更。 */
class Settings(context: Context) {
    private val preferences = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    /** 同期に応じるか。スマホを起動し直しても続ける。 */
    var receiving: Boolean
        get() = preferences.getBoolean("receiving", false)
        set(value) = preferences.edit().putBoolean("receiving", value).apply()

    /** カードとそろえるフォルダ。 */
    var vault: Uri?
        get() = preferences.getString("vault", null)?.let(Uri::parse)
        set(value) = preferences.edit().putString("vault", value?.toString()).apply()

    /** 画面に出すフォルダ。`Documents/メモ` のような形。 */
    val vaultName: String?
        get() = vault?.let { DocumentsContract.getTreeDocumentId(it).substringAfter(':') }

    /** (変わった時刻 (ミリ秒), 向きとパス)。新しい順。 */
    val history: List<Pair<Long, String>>
        get() =
            preferences.getString("history", null).orEmpty().lines().mapNotNull { line ->
                val (at, path) = line.split('\t', limit = 2).takeIf { it.size == 2 } ?: return@mapNotNull null
                at.toLongOrNull()?.let { it to path }
            }

    fun remember(entry: String) {
        val entries = listOf(System.currentTimeMillis() to entry) + history.filter { it.second != entry }
        val text = entries.take(MAX_HISTORY).joinToString("\n") { "${it.first}\t${it.second}" }
        preferences.edit().putString("history", text).apply()
    }

    private companion object {
        const val MAX_HISTORY = 20
    }
}
