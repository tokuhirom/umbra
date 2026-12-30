package umbra.gate

import java.nio.BufferUnderflowException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.zip.CRC32

/** 受け取れない理由。 */
enum class Reason(val code: Byte) {
    /** Vault の外や、`.` で始まる場所を指している。 */
    PATH(1),
    TOO_LARGE(2),
    STORAGE(3),
}

/** 届いたバイト列を読めない理由。 */
enum class Problem { TRUNCATED, BAD_CRC, UNSUPPORTED_VERSION, MALFORMED }

class MessageException(val problem: Problem) : Exception(problem.name)

/** 1 回の GATT 書き込みか通知で送るもの。形式は `docs/sync-protocol.md` にある。 */
sealed interface Message {
    data object Hello : Message

    data class Time(val unix: Long, val utcOffsetMinutes: Short) : Message

    data class Offer(val id: Long, val total: UInt) : Message

    class Data(val id: Long, val offset: UInt, val payload: ByteArray) : Message

    data class Want(val id: Long, val offset: UInt) : Message

    data class Saved(val id: Long, val renamed: Boolean) : Message

    data class Refused(val id: Long, val reason: Reason) : Message

    fun encode(): ByteArray {
        val payload = if (this is Data) payload.size else 0
        val out = ByteBuffer.allocate(MAX_OVERHEAD + payload).order(ByteOrder.LITTLE_ENDIAN)
        out.put(VERSION)
        when (this) {
            Hello -> out.put(HELLO)
            is Time -> out.put(TIME).putLong(unix).putShort(utcOffsetMinutes)
            is Offer -> out.put(OFFER).putLong(id).putInt(total.toInt())
            is Data -> out.put(DATA).putLong(id).putInt(offset.toInt()).put(this.payload)
            is Want -> out.put(WANT).putLong(id).putInt(offset.toInt())
            is Saved -> out.put(SAVED).putLong(id).put(if (renamed) 1 else 0)
            is Refused -> out.put(REFUSED).putLong(id).put(reason.code)
        }
        out.putInt(crc32(out.array(), out.position()))
        return out.array().copyOf(out.position())
    }

    companion object {
        private const val VERSION: Byte = 1
        private const val HELLO: Byte = 0x01
        private const val OFFER: Byte = 0x02
        private const val DATA: Byte = 0x03
        private const val TIME: Byte = 0x81.toByte()
        private const val WANT: Byte = 0x82.toByte()
        private const val SAVED: Byte = 0x83.toByte()
        private const val REFUSED: Byte = 0x84.toByte()
        private const val HEADER_LEN = 2
        private const val CRC_LEN = 4
        private const val MAX_OVERHEAD = 18

        /** 実在する時差は -12 時間から +14 時間まで。 */
        private val UTC_OFFSETS = -12 * 60..14 * 60

        /** [data] は 1 回の書き込みで届いた全体。 */
        @Throws(MessageException::class)
        fun decode(data: ByteArray): Message {
            val end = data.size - CRC_LEN
            if (end < 0) throw MessageException(Problem.TRUNCATED)
            val buffer = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
            if (buffer.getInt(end) != crc32(data, end)) throw MessageException(Problem.BAD_CRC)
            if (end < HEADER_LEN) throw MessageException(Problem.TRUNCATED)
            buffer.limit(end)
            if (buffer.get() != VERSION) throw MessageException(Problem.UNSUPPORTED_VERSION)
            val message =
                try {
                    decodeBody(buffer.get(), buffer)
                } catch (_: BufferUnderflowException) {
                    null
                }
            if (message == null || buffer.hasRemaining()) throw MessageException(Problem.MALFORMED)
            return message
        }

        private fun decodeBody(kind: Byte, buffer: ByteBuffer): Message? =
            when (kind) {
                HELLO -> Hello
                TIME -> Time(buffer.getLong(), buffer.getShort()).takeIf { it.utcOffsetMinutes in UTC_OFFSETS }
                OFFER -> Offer(buffer.getLong(), buffer.getInt().toUInt())
                DATA ->
                    Data(
                        buffer.getLong(),
                        buffer.getInt().toUInt(),
                        ByteArray(buffer.remaining()).also(buffer::get),
                    )
                WANT -> Want(buffer.getLong(), buffer.getInt().toUInt())
                SAVED -> {
                    val id = buffer.getLong()
                    when (buffer.get().toInt()) {
                        0 -> Saved(id, renamed = false)
                        1 -> Saved(id, renamed = true)
                        else -> null
                    }
                }
                REFUSED -> {
                    val id = buffer.getLong()
                    val code = buffer.get()
                    Reason.entries.find { it.code == code }?.let { Refused(id, it) }
                }
                else -> null
            }

        private fun crc32(data: ByteArray, len: Int): Int =
            CRC32().apply { update(data, 0, len) }.value.toInt()
    }
}
