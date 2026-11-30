// The vectors over real nodes through the bindings: one `KouneliNode` per node
// name, each on its own thread with a private data directory, every pair
// joined by one TCP connection on the loopback address, as the Rust runner
// joins them (crates/kouneli-runner/tests/vectors/nodes.rs).

package kouneli.vectors

import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.PosixFilePermissions
import kotlinx.coroutines.runBlocking
import uniffi.kouneli_ffi.KouneliAnnounceDataException
import uniffi.kouneli_ffi.KouneliAnnounces
import uniffi.kouneli_ffi.KouneliException
import uniffi.kouneli_ffi.KouneliInbound
import uniffi.kouneli_ffi.KouneliNetwork
import uniffi.kouneli_ffi.KouneliNode
import uniffi.kouneli_ffi.KouneliOptions
import uniffi.kouneli_ffi.KouneliPriority
import uniffi.kouneli_ffi.KouneliSendException

/** How often waits look again, and how long they may take in all. */
private const val POLL_MS = 10L
private const val WAIT_MAX_MS = 10_000L

/** Quiet checks in a row that count as settled: a frame received may yet cause a reply. */
private const val QUIET_CHECKS = 2

class Nodes(names: List<String>, capacity: Int?) : AutoCloseable {
    private val dirs: List<Path> = names.map {
        Files.createTempDirectory(
            "kouneli-vectors-",
            PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rwx------")),
        )
    }
    private val options = KouneliOptions(inboundCapacity = capacity?.toUInt())
    private val nodes: Map<String, KouneliNode> =
        names.zip(dirs).associate { (name, dir) -> name to KouneliNode.start(dir.toString(), options) }
    private val networks: Map<String, KouneliNetwork> = nodes.mapValues { it.value.network() }
    private val streams = mutableMapOf<Pair<String, String>, KouneliInbound>()
    private val registered = mutableSetOf<Pair<String, String>>()
    private val announceStreams = mutableMapOf<Pair<String, String>, KouneliAnnounces>()

    init {
        val all = names.map { nodes.getValue(it) }
        runBlocking {
            for ((index, listener) in all.withIndex()) {
                val address = listener.listen("127.0.0.1:0")
                all.take(index).forEach { it.dial(address) }
            }
        }
        waitUntil { all.all { it.status().interfaces.toInt() == all.size - 1 } }
    }

    fun subscribe(node: String, aspect: String) {
        streams[node to aspect] = networks.getValue(node).subscribe(aspect)
        destination(node, aspect)
    }

    /** `node`'s destination for `aspect`, known to every other node before this returns. */
    fun destination(node: String, aspect: String): ByteArray {
        val destination = nodes.getValue(node).register(aspect)
        if (registered.add(node to aspect)) {
            waitUntil {
                nodes.filterKeys { it != node }.values.all { it.knowsPath(destination) }
            }
        }
        return destination
    }

    fun maxPayload(from: String, to: ByteArray): Int =
        networks.getValue(from).maxPayload(to).toInt()

    /**
     * Sends, held for [holdMs] (zero is a plain send), returning `null` or the error kind in the
     * vectors' snake case.
     */
    fun send(
        from: String,
        to: ByteArray,
        priority: KouneliPriority,
        payload: ByteArray,
        holdMs: Long,
    ): String? =
        try {
            val network = networks.getValue(from)
            // A plain send goes through `send`, so both calls are covered.
            runBlocking {
                if (holdMs == 0L) {
                    network.send(to, priority, payload)
                } else {
                    network.sendWith(to, priority, payload, holdMs.toULong())
                }
            }.close()
            null
        } catch (error: KouneliSendException) {
            kind(error)
        }

    /**
     * Waits until no node has a frame queued or a link busy, and every frame sent has been
     * received: each pair shares one connection, so the totals match when nothing is in flight.
     */
    fun settle() {
        var quiet = 0
        waitUntil {
            val statuses = nodes.values.map { it.status() }
            val sent = statuses.sumOf { it.framesSent }
            val received = statuses.sumOf { it.framesReceived }
            quiet = if (statuses.all { it.idle } && sent == received) quiet + 1 else 0
            quiet >= QUIET_CHECKS
        }
    }

    /** Every payload the stream holds, in the order it yields them, and its drop count. */
    fun drain(node: String, aspect: String): Pair<List<List<Byte>>, Long> {
        val stream = streams.getValue(node to aspect)
        val payloads = generateSequence { stream.tryRecv() }.map { it.payload.toList() }.toList()
        return payloads to stream.dropped().toLong()
    }

    /** Defines a group: its id, or the group error kind. */
    fun defineGroup(node: String, members: List<ByteArray>): Pair<ByteArray?, String?> =
        try {
            networks.getValue(node).defineGroup(members) to null
        } catch (error: KouneliException) {
            null to groupKind(error, members.isEmpty())
        }

    fun forgetGroup(node: String, group: ByteArray) = networks.getValue(node).forgetGroup(group)

    /** Sends to a group: each member tried and whether its send went out, or the error kind. */
    fun sendGroup(
        from: String,
        group: ByteArray,
        priority: KouneliPriority,
        payload: ByteArray,
    ): Pair<List<Pair<List<Byte>, Boolean>>, String?> =
        try {
            runBlocking { networks.getValue(from).sendGroup(group, priority, payload) }.use { receipt ->
                receipt.members().map { member ->
                    member.receipt?.close()
                    member.destination.toList() to (member.error == null)
                } to null
            }
        } catch (error: KouneliSendException) {
            emptyList<Pair<List<Byte>, Boolean>>() to kind(error)
        }

    /** Sets announce data: `null`, or the error kind in the vectors' snake case. */
    fun setAnnounceData(node: String, aspect: String, data: ByteArray): String? =
        try {
            networks.getValue(node).setAnnounceData(aspect, data)
            null
        } catch (error: KouneliAnnounceDataException) {
            announceKind(error)
        }

    /** Opens an announce stream, in place of any open for the same node and aspect. */
    fun announces(node: String, aspect: String): String? =
        try {
            val stream = networks.getValue(node).announces(aspect)
            announceStreams.put(node to aspect, stream)?.close()
            null
        } catch (error: KouneliAnnounceDataException) {
            announceKind(error)
        }

    /** Every announce the stream holds, as destination, identity and data, and its drop count. */
    fun drainAnnounces(node: String, aspect: String): Pair<List<List<List<Byte>>>, Long> {
        val stream = announceStreams.getValue(node to aspect)
        val heard = generateSequence { stream.tryRecv() }
            .map { listOf(it.destination.toList(), it.identity.toList(), it.data.toList()) }
            .toList()
        return heard to stream.dropped().toLong()
    }

    fun identity(node: String): List<Byte> = networks.getValue(node).localIdentity().toList()

    fun linkQuality(node: String, peer: String): Boolean =
        networks.getValue(node).linkQuality(networks.getValue(peer).localIdentity()) != null

    private fun waitUntil(done: () -> Boolean) {
        val deadline = System.currentTimeMillis() + WAIT_MAX_MS
        while (System.currentTimeMillis() < deadline) {
            if (done()) return
            Thread.sleep(POLL_MS)
        }
        error("timed out waiting for the nodes")
    }

    override fun close() {
        streams.values.forEach { it.close() }
        announceStreams.values.forEach { it.close() }
        networks.values.forEach { it.close() }
        nodes.values.forEach { it.close() }
        dirs.forEach { it.toFile().deleteRecursively() }
    }
}

private fun kind(error: KouneliSendException): String = when (error) {
    is KouneliSendException.PayloadTooLarge -> "payload_too_large"
    is KouneliSendException.NoPath -> "no_path"
    is KouneliSendException.QueueFull -> "queue_full"
    is KouneliSendException.RateLimited -> "rate_limited"
    is KouneliSendException.NotPermitted -> "not_permitted"
    is KouneliSendException.Closed -> "closed"
    is KouneliSendException.Unsupported -> "unsupported"
    is KouneliSendException.InvalidDestination -> "invalid_destination"
    is KouneliSendException.UnknownGroup -> "unknown_group"
    is KouneliSendException.HoldFull -> "hold_full"
}

/** An announce data error in the vectors' snake case. */
private fun announceKind(error: KouneliAnnounceDataException): String = when (error) {
    is KouneliAnnounceDataException.TooLarge -> "too_large"
    is KouneliAnnounceDataException.Reserved -> "reserved"
    is KouneliAnnounceDataException.ReservedAspect -> "reserved_aspect"
    is KouneliAnnounceDataException.TooManyAspects -> "too_many_aspects"
    is KouneliAnnounceDataException.TooManyStreams -> "too_many_streams"
    is KouneliAnnounceDataException.Closed -> "closed"
    is KouneliAnnounceDataException.Unsupported -> "unsupported"
    is KouneliAnnounceDataException.InvalidAspect -> "invalid_aspect"
}

/**
 * A group error in the vectors' snake case. The runner passes only 16-byte destinations, so
 * `InvalidInput` for no members is `empty`; for any other list it is a fault.
 */
private fun groupKind(error: KouneliException, empty: Boolean): String = when (error) {
    is KouneliException.InvalidInput -> if (empty) "empty" else "invalid_input: ${error.message}"
    is KouneliException.TooManyMembers -> "too_many_members"
    is KouneliException.TooManyGroups -> "too_many_groups"
    is KouneliException.Closed -> "closed"
    else -> "unknown"
}
