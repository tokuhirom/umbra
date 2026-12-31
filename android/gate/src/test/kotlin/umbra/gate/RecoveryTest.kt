package umbra.gate

import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNull

/** 保存先のファイルは一度に置き換えられないので、書いている途中で止まることがある。 */
class RecoveryTest {
    private class Torn : Files {
        val files = mutableMapOf<String, ByteArray>()

        /** 次の [replace] を、この長さまで書いたところで止める。負なら、書き始める前に止める。 */
        var stopAt: Int? = null

        override fun read(path: String) = files[path]

        override fun replace(path: String, data: ByteArray) {
            val stop = stopAt
            stopAt = null
            if (stop == null) files[path] = data else if (stop >= 0) files[path] = data.copyOf(stop)
            if (stop != null) throw IOException("stopped")
        }

        override fun list() = files.filterKeys { '/' !in it }.map { (name, data) -> Entry(name, data.size.toLong(), null) }

        override fun append(path: String, data: ByteArray) {
            files[path] = (files[path] ?: ByteArray(0)) + data
        }

        override fun move(from: String, to: String) {
            files[to] = files.remove(from) ?: throw IOException(from)
        }

        fun text(path: String) = files[path]?.decodeToString()
    }

    private val vault = Torn()
    private val private = Torn()
    private val written = mutableListOf<String>()
    private var gate = open()

    private fun open() = Gate(vault, private, written::add)

    /** 原稿を最後まで送り、最後の返事を返す。 */
    private fun send(path: String, text: String, known: String? = null): Message? {
        val body = text.encodeToByteArray()
        val name = path.encodeToByteArray()
        val head =
            sha256(body) + byteArrayOf(if (known == null) 0 else 1) +
                (known?.let { sha256(it.encodeToByteArray()) } ?: ByteArray(0)) +
                byteArrayOf(name.size.toByte(), 0) + name
        val id = ByteBuffer.wrap(sha256(head)).order(ByteOrder.LITTLE_ENDIAN).getLong()
        val data = head + body
        val reply = receive(Message.Offer(id, data.size.toUInt()))
        return if (reply is Message.Want) receive(Message.Data(id, reply.offset, data.copyOfRange(reply.offset.toInt(), data.size))) else reply
    }

    private fun receive(message: Message) = gate.receive(message.encode()) { Message.Time(0, 0, 0) }

    private fun tear(stopAt: Int) {
        assertIs<Message.Saved>(send("a.md", "old"))
        vault.stopAt = stopAt
        assertIs<Message.Refused>(send("a.md", "new text", known = "old"))
        written.clear()
        gate = open()
    }

    @Test
    fun finishesTornFiles() {
        for (stopAt in listOf(0, 3, 7)) {
            vault.files.clear()
            private.files.clear()
            gate = open()
            tear(stopAt)
            gate.recover()
            assertEquals("new text", vault.text("a.md"))
            assertEquals(listOf("a.md"), written)
            // 送り直しても別名は増えない
            assertEquals(false, assertIs<Message.Saved>(send("a.md", "new text", known = "old")).renamed)
            assertEquals(setOf("a.md"), vault.files.keys)
        }
    }

    @Test
    fun recoversBeforeTheNextManuscript() {
        tear(3)
        assertIs<Message.Saved>(send("b.md", "another"))
        assertEquals("new text", vault.text("a.md"))
        assertEquals("another", vault.text("b.md"))
    }

    /** 直せない間は、直すための内容を捨てない。 */
    @Test
    fun keepsTheTextUntilItCanBeRepaired() {
        tear(3)
        vault.stopAt = -1
        assertEquals(Reason.STORAGE, assertIs<Message.Refused>(send("b.md", "another")).reason)
        assertIs<Message.Saved>(send("b.md", "another"))
        assertEquals("new text", vault.text("a.md"))
    }

    @Test
    fun leavesOtherContentsAlone() {
        for (text in listOf("old", "new text and more", "edited", null)) {
            tear(3)
            if (text == null) vault.files.remove("a.md") else vault.files["a.md"] = text.encodeToByteArray()
            gate.recover()
            assertEquals(text, vault.text("a.md"))
            // 書き終えた後に、末尾を消しても元に戻さない
            vault.files["a.md"] = "new".encodeToByteArray()
            gate.recover()
            assertEquals("new", vault.text("a.md"))
            vault.files.clear()
            private.files.clear()
            gate = open()
        }
        assertNull(vault.stopAt)
    }

    /** 途中までしか書けていないファイルを、カードに渡さない。 */
    @Test
    fun givesTheWholeTextAfterATornWrite() {
        vault.stopAt = 3
        assertIs<Message.Refused>(send("a.md", "一二三"))
        assertEquals("一", vault.text("a.md"))
        val give = assertIs<Message.Give>(receive(Message.Next(1, restart = true)))
        assertEquals("一二三", vault.text("a.md"))
        val data = assertIs<Message.Data>(receive(Message.Fetch(give.id, 0u, 500u)))
        assertEquals("一二三", data.payload.copyOfRange(data.payload.size - 9, data.payload.size).decodeToString())
    }

    /** 長さの上限と、更新日時の分からない保管場所。 */
    @Test
    fun givesOnlyWhatTheCardCanOpen() {
        vault.files["huge.md"] = ByteArray(MAX_BODY + 1) { 'a'.code.toByte() }
        assertEquals(Message.Nothing, receive(Message.Next(1, restart = true)))
        vault.files["huge.md"] = ByteArray(MAX_BODY) { 'a'.code.toByte() }
        val give = assertIs<Message.Give>(receive(Message.Next(1, restart = true)))
        assertEquals(Message.Noted(give.id), receive(Message.Took(give.id, stored = true)))
        assertEquals(Message.Nothing, receive(Message.Next(1, restart = false)))
        assertEquals(Message.Nothing, receive(Message.Next(1, restart = true)))
        vault.files["huge.md"] = ByteArray(MAX_BODY) { 'b'.code.toByte() }
        assertIs<Message.Give>(receive(Message.Next(1, restart = true)))
    }
}
