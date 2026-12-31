package umbra.gate

import java.nio.BufferUnderflowException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CharacterCodingException
import java.security.MessageDigest

/** 原稿の内容の SHA-256。 */
@JvmInline
value class Digest private constructor(private val hex: String) {
    /** 16 進で 64 桁。 */
    override fun toString() = hex

    companion object {
        /** 消したことを伝えるときに、本文の SHA-256 の代わりに来る値。 */
        internal val DELETED = Digest(ByteArray(32).toHexString())

        fun of(data: ByteArray) = Digest(sha256(data).toHexString())

        /** [toString] の逆。 */
        internal fun parse(hex: String): Digest? = Digest(hex).takeIf { hex.length == 64 && hex.all { it in '0'..'9' || it in 'a'..'f' } }

        internal fun read(buffer: ByteBuffer) =
            Digest(ByteArray(32).also(buffer::get).toHexString())
    }
}

internal fun sha256(data: ByteArray): ByteArray =
    MessageDigest.getInstance("SHA-256").digest(data)

/** 送られてくるデータの先頭にある、原稿の情報。 */
internal class Head(
    val path: String,
    val digest: Digest,
    /** 上書きするか消してよい内容。 */
    val known: Set<Digest>,
    /** 本文の始まる位置。 */
    val length: Int,
) {
    companion object {
        fun encode(path: String, digest: Digest, known: Set<Digest>): ByteArray {
            val name = path.encodeToByteArray()
            val out = ByteBuffer.allocate(32 + 1 + 32 * known.size + 2 + name.size).order(ByteOrder.LITTLE_ENDIAN)
            out.put(digest.toString().hexToByteArray()).put(known.size.toByte())
            known.forEach { out.put(it.toString().hexToByteArray()) }
            return out.putShort(name.size.toShort()).put(name).array()
        }

        /** [head] は本文より前の部分。同じ原稿を同じ元の内容から送るなら、同じになる。 */
        fun transferId(head: ByteArray): Long = ByteBuffer.wrap(sha256(head)).order(ByteOrder.LITTLE_ENDIAN).getLong()

        /** 壊れていれば `null`。 */
        fun decode(data: ByteArray): Head? {
            val buffer = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
            return try {
                val digest = Digest.read(buffer)
                val known = List(buffer.get().toUByte().toInt()) { Digest.read(buffer) }.toSet()
                val path = ByteArray(buffer.getShort().toUShort().toInt()).also(buffer::get)
                Head(path.decodeToString(throwOnInvalidSequence = true), digest, known, buffer.position())
            } catch (_: BufferUnderflowException) {
                null
            } catch (_: CharacterCodingException) {
                null
            }
        }
    }
}

/**
 * 受け取ってよいパスか。
 *
 * 保存先の外と、`.` で始まる名前を断る。`.` で始まるフォルダには、ほかのアプリの設定や
 * ゴミ箱がある。
 */
internal fun isSafePath(path: String): Boolean =
    path.none { it == '\\' || it.isISOControl() } &&
        path.split('/').none { it.isEmpty() || it.startsWith('.') }

/** カードに送る本文の上限 (バイト)。Umbra で開ける長さと同じ。 */
internal const val MAX_BODY = 128 * 1024

/** カードに送る名前か。直下にある文章のファイルだけにし、カードの FAT で使えない文字も断る。 */
internal fun isReceivable(name: String): Boolean =
    isSafePath(name) &&
        name.none { it in "/:*?\"<>|" } &&
        name.substringBeforeLast('.', "").isNotEmpty() &&
        name.substringAfterLast('.').lowercase() in setOf("md", "txt")
