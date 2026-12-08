// One node the interop suite drives (ADR 0010), as one `kounelid` would be: its
// own private data directory, Kouneli's aspect `ithrane.zone` registered, and one
// TCP or UDP interface, or Bluetooth LE between phones.

package kouneli.rig

import kouneli.android.bluetooth.KouneliBluetooth
import android.content.Context
import java.io.File
import java.io.PrintWriter
import kotlinx.coroutines.runBlocking
import uniffi.kouneli_ffi.KouneliInbound
import uniffi.kouneli_ffi.KouneliNetwork
import uniffi.kouneli_ffi.KouneliNode
import uniffi.kouneli_ffi.KouneliOptions
import uniffi.kouneli_ffi.KouneliPriority
import uniffi.kouneli_ffi.KouneliSendException

/** Kouneli's aspect in the interop suite, which the reference addresses as `ithrane`, `zone`. */
private const val ASPECT = "ithrane.zone"

class Session(val id: Int, private val context: Context) : AutoCloseable {
    private val dir = File(context.filesDir, "rig/$id")
    private var mode: List<String> = emptyList()
    private var listenPort = 0
    private var node: KouneliNode? = null
    private var network: KouneliNetwork? = null
    private var bluetooth: KouneliBluetooth? = null

    @Synchronized
    fun handle(words: List<String>): String = when (words[0]) {
        "run" -> {
            mode = words.drop(1)
            start()
        }
        "restart" -> {
            stop()
            start()
        }
        "send" -> send(words)
        "status" -> running().status().let {
            "links ${it.links} deliveries_proven ${it.deliveriesProven}"
        }
        else -> "error unknown command ${words[0]}"
    }

    /** Streams this session's messages to [output] until it closes. */
    fun stream(output: PrintWriter) {
        val inbound: KouneliInbound = network?.subscribe(ASPECT) ?: run {
            output.println("error not running")
            return
        }
        inbound.use {
            output.println("subscribed")
            while (!output.checkError()) {
                val message = runBlocking { it.recv() } ?: return
                output.println("message ${message.priority.name} ${hex(message.payload)}")
            }
        }
    }

    @Synchronized
    override fun close() {
        stop()
        dir.deleteRecursively()
    }

    private fun start(): String {
        val started = KouneliNode.start(privateDirectory().path, KouneliOptions())
        node = started
        network = started.network()
        val destination = started.register(ASPECT)
        val port = when (mode.firstOrNull()) {
            "listen" -> runBlocking { started.listen("127.0.0.1:$listenPort") }
                .substringAfterLast(':').toInt()
                .also { listenPort = it }
            "connect" -> 0.also { started.dial(mode[1]) }
            "udp" -> 0.also { runBlocking { started.openUdp("0.0.0.0:${mode[1]}", mode[2]) } }
            "bluetooth" -> 0.also { bluetooth = KouneliBluetooth(context, started).also { it.start() } }
            else -> error("run listen, connect HOST:PORT, udp PORT HOST:PORT or bluetooth")
        }
        return "ready ${hex(destination)} $port $id"
    }

    private fun stop() {
        bluetooth?.close()
        bluetooth = null
        network?.close()
        network = null
        node?.close()
        node = null
    }

    private fun running(): KouneliNode = node ?: error("not running")

    private fun send(words: List<String>): String {
        val to = unhex(words[1])
        val priority = KouneliPriority.valueOf(words[2].uppercase())
        val data = unhex(words.getOrElse(3) { "" })
        val network = network ?: return "error not running"
        return try {
            runBlocking { network.send(to, priority, data) }.close()
            "ok"
        } catch (error: KouneliSendException) {
            "error ${error.javaClass.simpleName}"
        }
    }

    /** The session's data directory, private to the app as D10's checks want. */
    private fun privateDirectory(): File {
        dir.mkdirs()
        check(
            dir.setReadable(false, false) && dir.setWritable(false, false) &&
                dir.setExecutable(false, false) && dir.setReadable(true, true) &&
                dir.setWritable(true, true) && dir.setExecutable(true, true),
        ) { "cannot make ${dir.path} private" }
        return dir
    }
}

fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it) }

fun unhex(text: String): ByteArray =
    ByteArray(text.length / 2) { text.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
