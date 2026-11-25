// One GATT operation at a time per connection: Android drops a write or a
// notification started before the last one completed. A connection's pump
// starts each chunk, then waits here for its callback.

package kouneli.android.bluetooth

import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withTimeoutOrNull

/** How long a write or notification may take to complete before the link gives up. */
internal const val WRITE_TIMEOUT_MS = 10_000L

internal class WriteGate(private val timeoutMs: Long = WRITE_TIMEOUT_MS) {
    private val done = Channel<Boolean>(Channel.CONFLATED)

    /** Called from the GATT callback when the operation in flight completes. */
    fun complete(success: Boolean) {
        done.trySend(success)
    }

    /** Ends the connection: a pump waiting here stops. */
    fun close() {
        done.close()
    }

    /**
     * Starts one operation with [start], which says whether Android took it, then waits for
     * [complete]. False if it wasn't taken, failed, timed out, or the gate closed.
     */
    suspend fun run(start: () -> Boolean): Boolean {
        // A completion left from a timed-out operation must not answer this one.
        done.tryReceive()
        if (!start()) return false
        return withTimeoutOrNull(timeoutMs) { done.receiveCatching().getOrNull() } ?: false
    }
}

/**
 * Moves a link's chunks to the radio, one at a time, until the link has nothing more ([pull]
 * returns null) or a write fails. The caller then disconnects.
 */
internal suspend fun pump(pull: suspend () -> ByteArray?, write: suspend (ByteArray) -> Boolean) {
    while (true) {
        val chunk = pull() ?: return
        if (!write(chunk)) return
    }
}
