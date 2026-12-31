package umbra.gate

import java.io.IOException

/** 一覧に出るファイル。 */
data class Entry(
    val name: String,
    val size: Long,
    /** 書き換えると変わる値。分からなければ `null`。 */
    val modified: Long?,
)

/** ファイルの置き場所。パスは `/` で区切る。どの操作も、できなければ [IOException] を投げる。 */
interface Files {
    /** ファイルがなければ `null`。 */
    @Throws(IOException::class)
    fun read(path: String): ByteArray?

    /**
     * 丸ごと置き換える。ファイルや途中のフォルダがなければ作る。
     *
     * 書き終えてから戻る。アプリだけが使う場所では、途中で止まっても、元の内容か新しい内容のどちらかが残ること。
     * 使う人が選んだフォルダでは、新しい内容の途中までになってもよい。[Gate] が後で書き直す。
     */
    @Throws(IOException::class)
    fun replace(path: String, data: ByteArray)

    /** 直下にあるファイル。フォルダは入れない。 */
    @Throws(IOException::class)
    fun list(): List<Entry>

    @Throws(IOException::class)
    fun append(path: String, data: ByteArray)

    /**
     * ファイルを移す。[to] にはまだ何もないこと。途中のフォルダがなければ作る。
     *
     * 途中で止まると両方に残ってもよいが、[to] に全文を書き終えるまで [from] を消さないこと。
     */
    @Throws(IOException::class)
    fun move(from: String, to: String)
}
