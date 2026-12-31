package umbra.gate

import java.io.IOException
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException

/** 保存先で変わったものを、カードに渡す。動きは Rust の `umbra-gate` の `outgoing.rs` と同じ。 */
internal class Outgoing(private val folder: Files, private val private: Files) {
    /** カードと保存先を最後にそろえたときの、ファイルの内容。 */
    private class Agreed(
        val path: String,
        /** カードの内容。まだ渡し終えたことがなければ `null`。 */
        val base: Digest?,
        /** 最後まで渡したが、カードに書けたか分からない内容。古い順。 */
        val unsure: List<Digest> = emptyList(),
        /** 保存先のファイルがこの大きさと更新日時なら、内容は [base] のまま。まだ確かめていなければ `null`。 */
        val size: Long? = null,
        val modified: Long? = null,
    ) {
        /** カードがいま持っているかもしれない内容。 */
        val known
            get() = listOfNotNull(base) + unsure

        fun isUnchanged(entry: Entry) =
            base != null && unsure.isEmpty() && modified != null && size == entry.size && modified == entry.modified
    }

    /** 渡すもの。[path] はカードでの名前、[name] は保存先での名前で、消えたなら `null`。 */
    private class Change(val path: String, val name: String?, val order: Int)

    private class Given(val id: Long, val path: String, val digest: Digest, val data: ByteArray)

    /** つないでいるカード。まだ分からなければ 0。 */
    private var card = 0L
    private var agreed = listOf<Agreed>()
    private val unchecked = ArrayDeque<Entry>()
    private val changes = ArrayDeque<Change>()
    private var given: Given? = null

    /** 相手のカードを覚える。番号のないカードなら、続けて番号を知らせてくるので何もしない。 */
    @Throws(IOException::class)
    fun meet(card: Long) {
        if (card == 0L || card == this.card) return
        agreed = private.read(record(card))?.decodeToString().orEmpty().lines().mapNotNull(::parse)
        this.card = card
        given = null
        unchecked.clear()
        changes.clear()
    }

    /** カードの [path] が [digest] の内容になっている。[Digest.DELETED] なら、カードにない。 */
    @Throws(IOException::class)
    fun agree(path: String, digest: Digest) {
        if (card == 0L || !isReceivable(path)) return
        val others = agreed.filterNot { isSameName(it.path, path) }
        write(if (digest == Digest.DELETED) others else others + Agreed(path, digest))
    }

    private fun write(next: List<Agreed>) {
        agreed = next
        val lines = next.joinToString("") {
            val digests = (listOf(it.base?.toString() ?: "-") + it.unsure).joinToString(",")
            "$digests\t${it.size ?: "-"}\t${it.modified ?: "-"}\t${it.path}\n"
        }
        private.replace(record(card), lines.encodeToByteArray())
    }

    @Throws(IOException::class)
    fun next(card: Long, restart: Boolean): Message {
        val again = restart || card != this.card
        meet(card)
        if (again) start()
        // 返事が届かなかった
        given?.let { return Message.Give(it.id, it.data.size.toUInt()) }
        if (unchecked.isNotEmpty()) {
            check()
            if (unchecked.isNotEmpty()) return Message.Checking
            write(agreed)
            sortChanges()
        }
        while (true) {
            val change = changes.removeFirstOrNull() ?: return Message.Nothing
            val prepared = prepare(change) ?: continue
            given = prepared
            return Message.Give(prepared.id, prepared.data.size.toUInt())
        }
    }

    /** 保存先にあるものを調べ始める。 */
    private fun start() {
        given = null
        unchecked.clear()
        changes.clear()
        val entries = folder.list().filter { isReceivable(it.name) }.sortedBy { it.name }
        // 保存先が見えなくなっただけのときに、カードの原稿をすべて消さない
        if (entries.isNotEmpty()) {
            val names = entries.map { it.name.lowercase() }.toSet()
            agreed.filterNot { it.path.lowercase() in names }.mapTo(changes) { Change(it.path, null, DELETED) }
        }
        entries.filterTo(unchecked) { it.size <= MAX_BODY }
        sortChanges()
    }

    /** 名前が変わったときに新しい名前が先に届くよう、増えたもの、変わったもの、消えたものの順にする。 */
    private fun sortChanges() = changes.sortWith(compareBy({ it.order }, { it.path }))

    /** 前にそろえた内容から変わったものを探す。 */
    private fun check() {
        var checks = 0
        while (checks < CHECKS) {
            val entry = unchecked.removeFirstOrNull() ?: return
            val old = agreed.find { isSameName(it.path, entry.name) }
            if (old == null) {
                changes += Change(entry.name, entry.name, ADDED)
                continue
            }
            if (old.isUnchanged(entry)) continue
            checks++
            val digest = folder.read(entry.name)?.let(Digest::of)
            if (digest != null && old.unsure.isEmpty() && old.base == digest) {
                agreed = agreed.map { if (it === old) Agreed(old.path, old.base, size = entry.size, modified = entry.modified) else it }
            } else {
                changes += Change(old.path, entry.name, EDITED)
            }
        }
    }

    /** 渡せるようにする。調べた後になくなったものや、文章でないものは渡さない。 */
    private fun prepare(change: Change): Given? {
        val body = if (change.name == null) ByteArray(0) else folder.read(change.name) ?: return null
        if (body.size > MAX_BODY || !isText(body)) return null
        val digest = if (change.name == null) Digest.DELETED else Digest.of(body)
        val known = agreed.find { isSameName(it.path, change.path) }?.known.orEmpty().filter { it != digest }.toSet()
        val head = Head.encode(change.path, digest, known)
        return Given(Head.transferId(head), change.path, digest, head + body)
    }

    fun fetch(id: Long, offset: UInt, len: UShort): Message {
        val refused = Message.Refused(id, Reason.STORAGE)
        val given = given?.takeIf { it.id == id && offset <= it.data.size.toUInt() } ?: return refused
        val end = minOf(offset.toLong() + len.toLong(), given.data.size.toLong()).toInt()
        try {
            if (end == given.data.size) mayArrive(given)
        } catch (_: IOException) {
            return refused
        }
        return Message.Data(id, offset, given.data.copyOfRange(offset.toInt(), end))
    }

    /** 最後まで渡す直前に呼ぶ。知らせが届かなくても、カードはこの内容を持っているかもしれない。 */
    private fun mayArrive(given: Given) {
        val old = agreed.find { isSameName(it.path, given.path) } ?: Agreed(given.path, null)
        if (given.digest == Digest.DELETED || given.digest in old.known) return
        val unsure = (old.unsure + given.digest).takeLast(MAX_UNSURE)
        write(agreed.filterNot { it === old } + Agreed(old.path, old.base, unsure))
    }

    /** 相手が受け取り終えたものの、カードでの名前と内容。 */
    fun took(id: Long): Pair<String, Digest>? {
        val taken = given?.takeIf { it.id == id } ?: return null
        given = null
        return taken.path to taken.digest
    }

    private companion object {
        /** 1 回の問い合わせで内容を調べるファイルの数。相手が待ちきれなくなる前に返事をする。 */
        const val CHECKS = 16

        /** 届いたか分からない内容を覚える数。 */
        const val MAX_UNSURE = 7
        const val ADDED = 0
        const val EDITED = 1
        const val DELETED = 2

        fun record(card: Long) = "card-${card.toULong().toString(16)}"

        fun parse(line: String): Agreed? {
            val fields = line.split('\t', limit = 4)
            if (fields.size != 4) return null
            val digests = fields[0].split(',').map(Digest::parse)
            return Agreed(fields[3], digests.first(), digests.drop(1).filterNotNull(), fields[1].toLongOrNull(), fields[2].toLongOrNull())
        }

        fun isText(data: ByteArray): Boolean =
            try {
                Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(data))
                true
            } catch (_: CharacterCodingException) {
                false
            }
    }
}

/** 大文字と小文字だけの違いは、カードでもスマホでも同じ名前になる。 */
internal fun isSameName(a: String, b: String) = a.lowercase() == b.lowercase()
