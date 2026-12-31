package umbra.gate

import java.io.File
import java.io.FileOutputStream
import java.nio.file.Files as NioFiles
import java.nio.file.StandardCopyOption

/** アプリだけが使うフォルダ。 */
class DirectoryFiles(private val root: File) : Files {
    override fun read(path: String): ByteArray? = root.resolve(path).takeIf { it.exists() }?.readBytes()

    override fun replace(path: String, data: ByteArray) {
        val file = root.resolve(path)
        file.parentFile.mkdirs()
        val temporary = File("$file.tmp")
        FileOutputStream(temporary).use {
            it.write(data)
            it.fd.sync()
        }
        NioFiles.move(temporary.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE)
    }

    override fun list(): List<Entry> =
        root.listFiles().orEmpty().filter { it.isFile }.map { Entry(it.name, it.length(), it.lastModified()) }

    /** 書き終えるのを待たない。スマホの電源が落ちて欠けても、[Gate] が気付いてもらい直す。 */
    override fun append(path: String, data: ByteArray) {
        FileOutputStream(root.resolve(path), true).use { it.write(data) }
    }

    override fun move(from: String, to: String) {
        val target = root.resolve(to)
        target.parentFile.mkdirs()
        NioFiles.move(root.resolve(from).toPath(), target.toPath())
    }
}
