package umbra.gate

import kotlin.io.path.createTempDirectory
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class DirectoryFilesTest {
    @Test
    fun readsWhatWasWritten() {
        val root = createTempDirectory().toFile()
        try {
            val files = DirectoryFiles(root.resolve("new"))
            assertNull(files.read("a"))
            files.replace("a", "one".encodeToByteArray())
            files.append("a", " two".encodeToByteArray())
            assertEquals("one two", files.read("a")?.decodeToString())
            files.replace("a", "three".encodeToByteArray())
            assertEquals("three", files.read("a")?.decodeToString())
            assertEquals(listOf("a"), root.resolve("new").list()?.toList())
        } finally {
            root.deleteRecursively()
        }
    }
}
