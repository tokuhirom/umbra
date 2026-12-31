package umbra.gate

import java.io.File
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** Rust の実装と共通のデータ。読み方は `testdata/sync/README.md` にある。 */
private val DATA = File(System.getProperty("umbra.testdata"))

private class MemoryFiles : Files {
    val files = sortedMapOf<String, ByteArray>()

    /** 書いた順の番号を、更新日時の代わりにする。 */
    private val modified = mutableMapOf<String, Long>()
    private var writes = 0L

    fun put(path: String, data: ByteArray) {
        files[path] = data
        modified[path] = ++writes
    }

    override fun list(): List<Entry> {
        check()
        return files.filterKeys { '/' !in it }.map { (name, data) -> Entry(name, data.size.toLong(), modified[name]) }
    }

    var off = false

    private fun check() {
        if (off) throw IOException("off")
    }

    override fun read(path: String): ByteArray? {
        check()
        return files[path]
    }

    override fun replace(path: String, data: ByteArray) {
        check()
        put(path, data)
    }

    override fun append(path: String, data: ByteArray) {
        check()
        put(path, (files[path] ?: ByteArray(0)) + data)
    }

    override fun move(from: String, to: String) {
        check()
        assertTrue(to !in files, to)
        put(to, files.remove(from) ?: throw IOException(from))
    }
}

private fun describe(message: Message): String =
    when (message) {
        is Message.Hello -> "hello ${message.card.toHexString()}"
        is Message.Time -> "time ${message.card.toHexString()} ${message.unix.toULong()} ${message.utcOffsetMinutes}"
        is Message.Offer -> "offer ${message.id.toHexString()} ${message.total}"
        is Message.Data -> "data ${message.id.toHexString()} ${message.offset} ${message.payload.toHexString()}"
        is Message.Want -> "want ${message.id.toHexString()} ${message.offset}"
        is Message.Saved -> "saved ${message.id.toHexString()} ${if (message.renamed) 1 else 0}"
        is Message.Next -> "next ${message.card.toHexString()} ${if (message.restart) 1 else 0}"
        is Message.Fetch -> "fetch ${message.id.toHexString()} ${message.offset} ${message.len}"
        is Message.Took -> "took ${message.id.toHexString()} ${if (message.stored) 1 else 0}"
        is Message.Give -> "give ${message.id.toHexString()} ${message.total}"
        Message.Nothing -> "nothing"
        Message.Checking -> "checking"
        is Message.Noted -> "noted ${message.id.toHexString()}"
        is Message.Refused -> "refused ${message.id.toHexString()} ${message.reason.label()}"
    }

private fun Enum<*>.label() = name.lowercase().replace('_', '-')

private fun unescape(text: String) =
    Regex("""\\(.)""").replace(text) { if (it.groupValues[1] == "n") "\n" else it.groupValues[1] }

/** 1 件分の状態。 */
private class Case(val name: String) {
    val vault = MemoryFiles()
    val private = MemoryFiles()
    var gate = Gate(vault, private)
    var time = Message.Time(0, 0, 0)
    val expected = sortedMapOf<String, String>()
}

/** 確かめた件数を返す。 */
private fun replay(file: File): Int {
    var count = 0
    var case = Case("")
    // 返事が期待どおりかは、次の行を見てから分かる
    var reply: String? = null
    file.useLines { lines ->
        lines.forEachIndexed { index, line ->
            val at = "${file.name}:${index + 1}"
            val command = line.substringBefore(' ')
            val rest = line.substringAfter(' ', "")
            if (command == "<") {
                assertEquals(rest, reply, "$at (${case.name})")
                reply = null
                return@forEachIndexed
            }
            assertEquals(null, reply, "$at (${case.name}): unexpected reply before this line")
            val path = rest.substringBefore('\t')
            val text by lazy { unescape(rest.substringAfter('\t')) }
            when (command) {
                "", "#" -> {}
                "case" -> case = Case(rest)
                "time" -> rest.split(' ').let { (unix, offset) -> case.time = Message.Time(0, unix.toLong(), offset.toShort()) }
                ">" -> reply = case.gate.receive(rest.hexToByteArray()) { case.time }?.encode()?.toHexString()
                "write" -> case.vault.put(path, text.encodeToByteArray())
                "delete" -> case.vault.files.remove(rest)
                "restart" -> case.gate = Gate(case.vault, case.private)
                "vault-off" -> case.vault.off = true
                "vault-on" -> case.vault.off = false
                "file" -> case.expected[path] = text
                "end" -> {
                    val actual = case.vault.files.mapValues { it.value.decodeToString() }
                    assertEquals<Map<String, String>>(case.expected, actual, "$at (${case.name})")
                    count++
                }
                else -> error("$at: unknown command $command")
            }
        }
    }
    return count
}

class VectorsTest {
    @Test
    fun messages() {
        val lines = DATA.resolve("messages.tsv").readLines().filterNot { it.startsWith("#") }
        assertTrue(lines.isNotEmpty())
        for (line in lines) {
            val (hex, expected) = line.split('\t')
            val data = hex.hexToByteArray()
            val actual =
                try {
                    val message = Message.decode(data)
                    assertContentEquals(data, message.encode(), line)
                    describe(message)
                } catch (e: MessageException) {
                    "error ${e.problem.label()}"
                }
            assertEquals(expected, actual, line)
        }
    }

    @Test
    fun receiving() {
        assertTrue(replay(DATA.resolve("receiving.txt")) > 0)
    }

    /** Rust のテストが書き出した、失敗だらけのやりとり。CI では必ず渡す。 */
    @Test
    fun randomTraces() {
        val path = System.getenv("UMBRA_TRACES") ?: return
        assertTrue(replay(File(path)) > 0)
    }
}
