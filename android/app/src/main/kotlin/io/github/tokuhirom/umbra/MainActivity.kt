package io.github.tokuhirom.umbra

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.DocumentsContract
import android.text.format.DateUtils
import android.view.Window
import android.view.WindowInsets
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView

class MainActivity : Activity() {
    private lateinit var settings: Settings
    private lateinit var switch: Switch
    private lateinit var state: TextView
    private lateinit var folder: TextView
    private lateinit var history: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        requestWindowFeature(Window.FEATURE_NO_TITLE)
        super.onCreate(savedInstanceState)
        settings = Settings(this)
        switch =
            Switch(this).apply {
                text = "同期する"
                textSize = 20f
                setOnClickListener { if (isChecked) turnOn() else turnOff() }
            }
        state = text(16f)
        folder = text(16f)
        history = text(16f)
        val choose =
            Button(this).apply {
                text = "フォルダを選ぶ"
                setOnClickListener { chooseFolder() }
            }
        val views =
            listOf(
                switch,
                state,
                folder,
                choose,
                text(14f, HELP),
                text(18f, "最近の変更"),
                history,
            )
        val column = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val gap = (16 * resources.displayMetrics.density).toInt()
        for (view in views) {
            val size = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT)
            size.bottomMargin = gap
            column.addView(view, size)
        }
        val scroll = ScrollView(this)
        scroll.addView(column)
        // 新しい Android では、画面の端の時計やボタンの下まで描かれる
        scroll.setOnApplyWindowInsetsListener { view, insets ->
            val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
            view.setPadding(bars.left + gap, bars.top + gap, bars.right + gap, bars.bottom + gap)
            WindowInsets.CONSUMED
        }
        setContentView(scroll)
    }

    override fun onStart() {
        super.onStart()
        ReceiverService.onChange = ::refresh
        // 強制的に止められていても、開けばまた同期できる
        ReceiverService.apply(this)
        refresh()
    }

    override fun onStop() {
        ReceiverService.onChange = null
        super.onStop()
    }

    private fun text(size: Float, content: String = "") =
        TextView(this).apply {
            textSize = size
            text = content
        }

    private fun refresh() {
        switch.isChecked = settings.receiving
        state.text = ReceiverService.state
        folder.text = "フォルダ: ${settings.vaultName ?: "まだ選んでいません"}"
        val entries = settings.history.map { (at, path) -> "$path\n${DateUtils.getRelativeTimeSpanString(at)}" }
        history.text = if (entries.isEmpty()) "まだありません" else entries.joinToString("\n\n")
    }

    /** 足りないものを順に尋ね、そろったら始める。 */
    private fun turnOn() {
        when {
            !ReceiverService.isPermitted(this) -> requestPermissions(ReceiverService.PERMISSIONS + Manifest.permission.POST_NOTIFICATIONS, 0)
            settings.vault == null -> chooseFolder()
            else -> {
                settings.receiving = true
                ReceiverService.apply(this)
            }
        }
        refresh()
    }

    private fun turnOff() {
        settings.receiving = false
        ReceiverService.apply(this)
        refresh()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        // 通知は断られても同期できる
        if (ReceiverService.isPermitted(this)) {
            turnOn()
        } else {
            state.text = "「付近のデバイス」の権限がないと同期できません"
        }
    }

    private fun chooseFolder() {
        val start = settings.vault?.let { DocumentsContract.buildDocumentUriUsingTree(it, DocumentsContract.getTreeDocumentId(it)) } ?: DOCUMENTS
        startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).putExtra(DocumentsContract.EXTRA_INITIAL_URI, start), 0)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        val chosen = data?.data?.takeIf { resultCode == RESULT_OK } ?: return
        val access = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        contentResolver.takePersistableUriPermission(chosen, access)
        settings.vault = chosen
        turnOn()
    }

    private companion object {
        val DOCUMENTS: Uri = DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:Documents")
        const val HELP =
            "PicoCalc の原稿とそろえるフォルダを選んでください。中の原稿は、ほかのアプリでも開けます。Obsidian で使うなら、" +
                "「デバイスのストレージ」に作った保管庫か、その中のフォルダを選びます。\n\nPicoCalc で Esc、y の順に押すと、" +
                "両方の変更がそろいます。初めてのときは、ペアリングを許可するかを尋ねる画面か通知が出ます。\n\n" +
                "PicoCalc に送るのは、フォルダの直下にある 128KB までの .md と .txt です。ここで消した原稿は、PicoCalc では .trash に移ります。" +
                "両方で書き換えた原稿は、PicoCalc で書いたほうの名前に (PicoCalc) を付けて、両方を残します。"
    }
}
