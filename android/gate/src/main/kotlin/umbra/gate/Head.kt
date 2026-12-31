package umbra.gate

import java.nio.BufferUnderflowException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CharacterCodingException
import java.security.MessageDigest

/** 原稿の内容の SHA-256。 */
@JvmInline
value class Digest private constructor(private val hex: String) {
    companion object {
        /** 消したことを伝えるときに、本文の SHA-256 の代わりに来る値。 */
        internal val DELETED = Digest(ByteArray(32).toHexString())

        fun of(data: ByteArray) = Digest(sha256(data).toHexString())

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
 * Vault の外と、`.` で始まる名前を断る。`.obsidian` に書けると、Obsidian の設定やプラグインを
 * 書き換えられてしまう。
 */
internal fun isSafePath(path: String): Boolean =
    path.none { it == '\\' || it.isISOControl() } &&
        path.split('/').none { it.isEmpty() || it.startsWith('.') }
