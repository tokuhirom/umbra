package umbra.gate

import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * 保存先のフォルダを、PicoCalc のカードとそろえる。
 *
 * [vault] は原稿の保管場所、[private] はアプリだけが使う場所。作り直しても途中から続ける。
 * 届いた順に 1 つずつ [receive] に渡すこと。複数のスレッドから同時に呼んではいけない。
 *
 * 保存先に書いたら、そのパスで [onWritten] を呼ぶ。カードに渡し終えたら [onTaken] を呼ぶ。
 */
class Gate
@Throws(IOException::class)
constructor(
    private val vault: Files,
    private val private: Files,
    private val onWritten: (String) -> Unit = {},
    private val onTaken: (String) -> Unit = {},
) {
    /** 受け取りかけの転送。 */
    private class Partial(val id: Long, val total: UInt, var received: UInt) {
        /** 最後に相手へ知らせた位置。 */
        var reported = received
    }

    private data class Saved(val id: Long, val renamed: Boolean, val digest: Digest, val path: String)

    private val outgoing = Outgoing(vault, private)

    private var partial: Partial? = private.read(PARTIAL)?.let(::readPartial)

    /** 原稿ごとに、最後に保存したもの。新しい順。 */
    private var saved: List<Saved> =
        private.read(SAVED)?.decodeToString().orEmpty().lines().mapNotNull(::readSaved)

    /**
     * 保存先に書いている途中で止まっていたら、書き直す。[receive] も新しい原稿を受け取る前に行うが、
     * 壊れたファイルを早く直せるよう、アプリを始めたときにも呼ぶ。
     */
    @Throws(IOException::class)
    fun recover() {
        val path = private.read(WRITING)?.decodeToString().orEmpty()
        if (path.isEmpty()) return
        val body = received()?.body
        val current = vault.read(path)
        // 途中までの内容のときだけ書き直す。それ以外は、書く前だったか、書き終えたか、後から書き換えられたもの
        if (body != null && current != null && current.size < body.size && body.copyOf(current.size).contentEquals(current)) {
            vault.replace(path, body)
            onWritten(path)
        }
        private.replace(WRITING, ByteArray(0))
    }

    /** 届いた書き込みを処理し、通知で返すものを返す。[now] は `Hello` が来たときだけ呼ぶ。 */
    fun receive(data: ByteArray, now: () -> Message.Time): Message? {
        val message =
            try {
                Message.decode(data)
            } catch (e: MessageException) {
                // 版が違うときも返事をし、相手がこちらの版に気付けるようにする
                return if (e.problem == Problem.UNSUPPORTED_VERSION) now() else null
            }
        return when (message) {
            is Message.Hello ->
                try {
                    outgoing.meet(message.card)
                    now().copy(card = message.card.toInt())
                } catch (_: IOException) {
                    UNREADABLE
                }
            is Message.Next -> if (message.card == 0L) null else next(message)
            is Message.Fetch -> outgoing.fetch(message.id, message.offset, message.len)
            is Message.Took -> took(message)
            is Message.Offer -> offer(message.id, message.total)
            is Message.Data -> data(message)
            else -> null
        }
    }

    private fun next(message: Message.Next): Message =
        try {
            // 書きかけのファイルを渡さない
            if (message.restart) recover()
            outgoing.next(message.card, message.restart)
        } catch (_: IOException) {
            UNREADABLE
        }

    /** 相手が受け取り終えた。 */
    private fun took(message: Message.Took): Message {
        val (path, digest) = outgoing.took(message.id) ?: return Message.Noted(message.id)
        if (!message.stored) return Message.Noted(message.id)
        return try {
            // 同じ内容がまた同じ id で送られてきたときに、前に保存したからと受け取らずに済ませない
            writeSaved(saved.filterNot { isSameName(it.path, path) })
            outgoing.agree(path, digest)
            onTaken(path)
            Message.Noted(message.id)
        } catch (_: IOException) {
            Message.Refused(message.id, Reason.STORAGE)
        }
    }

    private fun writeSaved(next: List<Saved>) {
        saved = next
        val lines = next.joinToString("") {
            "${it.id.toHexString()}\t${if (it.renamed) 1 else 0}\t${it.digest}\t${it.path}\n"
        }
        private.replace(SAVED, lines.encodeToByteArray())
    }

    private fun offer(id: Long, total: UInt): Message {
        saved.find { it.id == id }?.let {
            return try {
                // 前に保存したときは、どのカードのものか分からなかったかもしれない
                outgoing.agree(it.path, it.digest)
                Message.Saved(id, it.renamed)
            } catch (_: IOException) {
                Message.Refused(id, Reason.STORAGE)
            }
        }
        try {
            recover()
        } catch (_: IOException) {
            // 書き直すための内容を、次の原稿で消さない
            return Message.Refused(id, Reason.STORAGE)
        }
        if (total > MAX_TOTAL) return Message.Refused(id, Reason.TOO_LARGE)
        val p = partial
        if (p == null || p.id != id || p.total != total) return start(id, total)
        // 全部届いた後、保存する前に止まっていた
        if (p.received >= total) return commit(id, total)
        p.reported = p.received
        return Message.Want(id, p.received)
    }

    private fun start(id: Long, total: UInt): Message {
        partial = null
        val header = ByteBuffer.allocate(PARTIAL_HEADER_LEN).order(ByteOrder.LITTLE_ENDIAN)
        return try {
            private.replace(PARTIAL, header.putLong(id).putInt(total.toInt()).array())
            partial = Partial(id, total, 0u)
            Message.Want(id, 0u)
        } catch (_: IOException) {
            Message.Refused(id, Reason.STORAGE)
        }
    }

    private fun data(data: Message.Data): Message? {
        val p = partial?.takeIf { it.id == data.id && it.received == data.offset } ?: return null
        val len = data.payload.size.toUInt()
        if (len == 0u || len > p.total - p.received) return null
        try {
            private.append(PARTIAL, data.payload)
        } catch (_: IOException) {
            // どこまで書けたか分からない
            partial = null
            return Message.Refused(p.id, Reason.STORAGE)
        }
        p.received += len
        if (p.received == p.total) return commit(p.id, p.total)
        if (p.received - p.reported < REPORT_EVERY) return null
        p.reported = p.received
        return Message.Want(p.id, p.received)
    }

    private fun commit(id: Long, total: UInt): Message =
        try {
            save(id) ?: start(id, total)
        } catch (_: IOException) {
            Message.Refused(id, Reason.STORAGE)
        }

    private class Received(val id: Long, val head: Head, val body: ByteArray)

    /** 全部届いた原稿。足りないか、壊れていれば `null`。 */
    private fun received(): Received? {
        val data = private.read(PARTIAL)?.drop(PARTIAL_HEADER_LEN) ?: return null
        val head = Head.decode(data) ?: return null
        val body = data.drop(head.length)
        val intact = if (head.digest == Digest.DELETED) body.isEmpty() else Digest.of(body) == head.digest
        if (!intact) return null
        return Received(Head.transferId(data.copyOf(head.length)), head, body)
    }

    /** 届いたデータが壊れていれば `null`。 */
    private fun save(id: Long): Message? {
        val received = received()?.takeIf { it.id == id } ?: return null
        val head = received.head
        if (!isSafePath(head.path)) return Message.Refused(id, Reason.PATH)

        val renamed = if (head.digest == Digest.DELETED) trash(head) else write(head, received.body)
        outgoing.agree(head.path, head.digest)
        writeSaved((listOf(Saved(id, renamed, head.digest, head.path)) + saved.filter { it.path != head.path }).take(MAX_SAVED))
        return Message.Saved(id, renamed)
    }

    /** 保存先に書き、別名にしたら真を返す。 */
    private fun write(head: Head, body: ByteArray): Boolean {
        val target = chooseTarget(head)
        if (!target.same) {
            private.replace(WRITING, target.path.encodeToByteArray())
            vault.replace(target.path, body)
            private.replace(WRITING, ByteArray(0))
            onWritten(target.path)
        }
        return target.path != head.path
    }

    /** 相手が知っている内容ならゴミ箱に移す。その名前のファイルが残っていれば真を返す。 */
    private fun trash(head: Head): Boolean {
        var number = 0
        while (true) {
            val path = numbered(head.path, number)
            val digest = vault.read(path)?.let(Digest::of)
            if (digest != null && digest in head.known) {
                val place = "$TRASH/$path"
                val names = generateSequence(2) { it + 1 }.map { suffixed(place, " $it") }
                vault.move(path, (sequenceOf(place) + names).first { vault.read(it) == null })
                break
            }
            if (digest == null && number > 0) break
            number++
        }
        return vault.read(head.path) != null
    }

    /** 保存する先と、すでに同じ内容か。 */
    private class Target(val path: String, val same: Boolean)

    /** 相手が知っている内容だけを上書きする。それ以外は保存先で書いたものなので残し、別の名前にする。 */
    private fun chooseTarget(head: Head): Target {
        var vacant: String? = null
        var number = 0
        while (true) {
            val path = numbered(head.path, number)
            val digest = vault.read(path)?.let(Digest::of)
            if (digest == head.digest) return Target(path, same = true)
            if (digest != null && digest in head.known) return Target(path, same = false)
            if (digest == null) {
                val first = vacant ?: path
                // 元の名前が消されていても、前に付けた別名に続きを書く
                if (number > 0) return Target(first, same = false)
                vacant = first
            }
            number++
        }
    }

    companion object {
        /** 受け取るデータの上限 (バイト)。 */
        val MAX_TOTAL = 16u * 1024u * 1024u

        /** 前に知らせてからこれだけ届くたびに、位置を知らせる。 */
        private const val REPORT_EVERY = 2048u
        private val UNREADABLE = Message.Refused(0, Reason.STORAGE)
        private const val PARTIAL = "partial"
        private const val PARTIAL_HEADER_LEN = 12
        private const val SAVED = "saved"

        /** 保存先に書いている間だけ、そのパスを置く。 */
        private const val WRITING = "writing"
        private const val MAX_SAVED = 1000

        /** 消したものを移す、保存先の中のフォルダ。 */
        private const val TRASH = ".trash"

        private fun readPartial(data: ByteArray): Partial? {
            if (data.size < PARTIAL_HEADER_LEN) return null
            val header = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
            val received = (data.size - PARTIAL_HEADER_LEN).toUInt()
            return Partial(header.getLong(), header.getInt().toUInt(), received)
        }

        private fun readSaved(line: String): Saved? {
            val fields = line.split('\t', limit = 4)
            if (fields.size != 4) return null
            val id = fields[0].toULongOrNull(16) ?: return null
            val digest = Digest.parse(fields[2]) ?: return null
            return Saved(id.toLong(), fields[1] == "1", digest, fields[3])
        }

        private fun ByteArray.drop(n: Int) = copyOfRange(minOf(n, size), size)

        /** 0 なら元のまま。1 からは `memo (PicoCalc).md`、`memo (PicoCalc 2).md` のような名前にする。 */
        private fun numbered(path: String, number: Int): String {
            if (number == 0) return path
            return suffixed(path, if (number == 1) " (PicoCalc)" else " (PicoCalc $number)")
        }

        /** 拡張子の前に [suffix] を入れる。 */
        private fun suffixed(path: String, suffix: String): String {
            val dot = path.lastIndexOf('.').takeIf { it > path.lastIndexOf('/') } ?: path.length
            return path.substring(0, dot) + suffix + path.substring(dot)
        }
    }
}
