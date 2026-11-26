package kouneli.android

import java.nio.file.Files
import java.nio.file.attribute.PosixFilePermissions
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

class DataDirectoryTest {
    private fun mode(path: java.io.File): String =
        PosixFilePermissions.toString(Files.getPosixFilePermissions(path.toPath()))

    @Test
    fun `the node's directory is made for the app alone`() {
        val base = Files.createTempDirectory("kouneli-base").toFile()
        val dir = dataDirectory(base)
        assertEquals(java.io.File(base, DIRECTORY), dir)
        assertEquals("rwx------", mode(dir))
        base.deleteRecursively()
    }

    @Test
    fun `a directory others could use is made private again`() {
        val base = Files.createTempDirectory("kouneli-base").toFile()
        val open = java.io.File(base, DIRECTORY)
        open.mkdir()
        Files.setPosixFilePermissions(open.toPath(), PosixFilePermissions.fromString("rwxrwxrwx"))
        assertEquals("rwx------", mode(dataDirectory(base)))
        base.deleteRecursively()
    }
}
