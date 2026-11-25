package kouneli.android.bluetooth

import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class WriteGateTest {
    @Test
    fun `an operation waits for its completion`() = runBlocking {
        val gate = WriteGate()
        val result = async { gate.run { true } }
        yield()
        assertFalse(result.isCompleted, "waits for the callback")
        gate.complete(true)
        assertTrue(result.await())
    }

    @Test
    fun `an operation Android refuses or that fails is false`() = runBlocking {
        val gate = WriteGate()
        assertFalse(gate.run { false })
        val failed = async { gate.run { true } }
        yield()
        gate.complete(false)
        assertFalse(failed.await())
    }

    @Test
    fun `an operation with no completion times out`() = runBlocking {
        assertFalse(WriteGate(timeoutMs = 50).run { true })
    }

    @Test
    fun `a late completion doesn't answer the next operation`() = runBlocking {
        val gate = WriteGate(timeoutMs = 50)
        assertFalse(gate.run { true })
        gate.complete(true)
        assertFalse(gate.run { true }, "the stale completion is dropped")
    }

    @Test
    fun `closing the gate stops a waiting operation`() = runBlocking {
        val gate = WriteGate()
        val result = async { gate.run { true } }
        yield()
        gate.close()
        assertFalse(result.await())
    }

    @Test
    fun `the pump writes each chunk in order until the link ends`() = runBlocking {
        val chunks = ArrayDeque(listOf(byteArrayOf(1), byteArrayOf(2), byteArrayOf(3)))
        val written = mutableListOf<Byte>()
        pump({ chunks.removeFirstOrNull() }) { written += it[0]; true }
        assertEquals(listOf<Byte>(1, 2, 3), written)
    }

    @Test
    fun `the pump stops at the first failed write`() = runBlocking {
        val chunks = ArrayDeque(listOf(byteArrayOf(1), byteArrayOf(2)))
        var writes = 0
        pump({ chunks.removeFirstOrNull() }) { writes += 1; false }
        assertEquals(1, writes)
        assertEquals(1, chunks.size, "the rest stay unpulled")
    }
}
