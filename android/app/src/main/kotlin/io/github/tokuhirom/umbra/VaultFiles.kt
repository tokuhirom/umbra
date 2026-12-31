package io.github.tokuhirom.umbra

import android.content.ContentResolver
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import java.io.FileOutputStream
import java.io.IOException
import umbra.gate.Files
import umbra.gate.Entry as FileEntry

/** 使う人が選んだフォルダ。Android の決まりで、ファイルを一度に置き換えることはできない。 */
class VaultFiles(private val resolver: ContentResolver, private val tree: Uri) : Files {
    private class Entry(val id: String, val name: String, val folder: Boolean, val size: Long?, val modified: Long?)

    private val root = Entry(DocumentsContract.getTreeDocumentId(tree), "", folder = true, size = null, modified = null)

    override fun read(path: String): ByteArray? = attempt {
        val file = find(path) ?: return null
        if (file.folder) throw IOException("$path is a folder")
        val stream = resolver.openInputStream(uri(file)) ?: throw IOException("cannot open $path")
        stream.use { it.readBytes() }
    }

    override fun replace(path: String, data: ByteArray) = attempt {
        val names = path.split('/')
        val folder = names.dropLast(1).fold(root) { at, name -> child(at, name) ?: create(at, name, Document.MIME_TYPE_DIR) }
        // ほかの種類を指定すると、名前に拡張子を足されることがある
        val file = child(folder, names.last()) ?: create(folder, names.last(), "application/octet-stream")
        val descriptor = resolver.openFileDescriptor(uri(file), "wt") ?: throw IOException("cannot open $path")
        descriptor.use {
            FileOutputStream(it.fileDescriptor).run {
                write(data)
                fd.sync()
            }
        }
    }

    override fun list(): List<FileEntry> = attempt {
        // 大きさを教えない保管場所では、読むまで分からない
        list(root).filterNot { it.folder }.map { FileEntry(it.name, it.size ?: 0, it.modified.takeIf { _ -> it.size != null }) }
    }

    override fun append(path: String, data: ByteArray) = throw UnsupportedOperationException()

    /** 移す操作に対応しない保管場所もあるので、写してから消す。 */
    override fun move(from: String, to: String) = attempt {
        val file = find(from) ?: throw IOException("$from is missing")
        val data = read(from)
        replace(to, data ?: throw IOException("$from is missing"))
        if (!data.contentEquals(read(to))) throw IOException("cannot copy $from")
        if (!DocumentsContract.deleteDocument(resolver, uri(file))) throw IOException("cannot delete $from")
    }

    private fun uri(entry: Entry) = DocumentsContract.buildDocumentUriUsingTree(tree, entry.id)

    private fun find(path: String): Entry? =
        path.split('/').fold(root as Entry?) { at, name -> at?.let { child(it, name) } }

    /** スマホの共有領域は大文字と小文字を区別しないので、同じ綴りがなければ、区別せずに探す。 */
    private fun child(folder: Entry, name: String): Entry? {
        val entries = list(folder)
        return entries.find { it.name == name } ?: entries.find { it.name.equals(name, ignoreCase = true) }
    }

    private fun list(folder: Entry): List<Entry> {
        if (!folder.folder) throw IOException("${folder.name} is not a folder")
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, folder.id)
        val columns =
            arrayOf(
                Document.COLUMN_DOCUMENT_ID,
                Document.COLUMN_DISPLAY_NAME,
                Document.COLUMN_MIME_TYPE,
                Document.COLUMN_SIZE,
                Document.COLUMN_LAST_MODIFIED,
            )
        val cursor = resolver.query(children, columns, null, null, null) ?: throw IOException("cannot list ${folder.name}")
        return cursor.use {
            // 一部しか返ってこないと、あるはずのファイルをないものと間違える
            if (it.extras.getBoolean(DocumentsContract.EXTRA_LOADING)) throw IOException("still loading")
            buildList {
                while (it.moveToNext()) {
                    val folder = it.getString(2) == Document.MIME_TYPE_DIR
                    val size = if (it.isNull(3)) null else it.getLong(3)
                    // 0 は、分からないという意味で返されることがある
                    val modified = if (it.isNull(4)) null else it.getLong(4).takeIf { time -> time > 0 }
                    add(Entry(it.getString(0), it.getString(1).orEmpty(), folder, size, modified))
                }
            }
        }
    }

    private fun create(folder: Entry, name: String, type: String): Entry {
        val created = DocumentsContract.createDocument(resolver, uri(folder), type, name) ?: throw IOException("cannot create $name")
        val id = DocumentsContract.getDocumentId(created)
        val entry = list(folder).find { it.id == id } ?: throw IOException("$name is missing")
        if (entry.name != name) {
            // このまま残すと、次に同じ名前を探しても見つからず、受け取るたびに増える
            DocumentsContract.deleteDocument(resolver, created)
            throw IOException("$name was renamed to ${entry.name}")
        }
        return entry
    }

    /** 保管場所のアプリの失敗は、いろいろな例外で届く。 */
    private inline fun <T> attempt(work: () -> T): T =
        try {
            work()
        } catch (e: RuntimeException) {
            throw IOException(e)
        }
}
