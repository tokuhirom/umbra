package umbra.gate

import java.io.IOException

/** ファイルの置き場所。パスは `/` で区切る。どの操作も、できなければ [IOException] を投げる。 */
interface Files {
    /** ファイルがなければ `null`。 */
    @Throws(IOException::class)
    fun read(path: String): ByteArray?

    /**
     * 丸ごと置き換える。ファイルや途中のフォルダがなければ作る。
     *
     * 書き終えてから戻る。途中で止まっても、元の内容か新しい内容のどちらかが残ること。
     */
    @Throws(IOException::class)
    fun replace(path: String, data: ByteArray)

    @Throws(IOException::class)
    fun append(path: String, data: ByteArray)
}
