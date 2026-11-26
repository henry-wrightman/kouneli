// The rig's control channel (ADR 0010): one line per request and one per
// answer, on the device's 127.0.0.1 only. Bytes travel as hex, so the host
// formats them exactly as `kounelid` does.
//
// A connection opens a session, which runs at most one node, until the
// connection closes:
//
//     run listen | run connect HOST:PORT | run udp PORT HOST:PORT
//         | run bluetooth                -> ready DESTINATION PORT SESSION
//     restart                            -> ready DESTINATION PORT SESSION
//     send DESTINATION CLASS DATA        -> ok | error KIND
//     status                             -> links N deliveries_proven N
//
// A connection whose first line is `subscribe SESSION` streams that
// session's messages instead: `subscribed`, then `message CLASS DATA` each.

package kouneli.rig

import android.content.Context
import java.io.BufferedReader
import java.io.PrintWriter
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

/** Where the control channel listens, on the device's loopback address. */
const val CONTROL_PORT = 7171

class ControlServer(private val context: Context) : AutoCloseable {
    private val socket = ServerSocket(CONTROL_PORT, 16, InetAddress.getLoopbackAddress())
    private val sessions = ConcurrentHashMap<Int, Session>()
    private val next = AtomicInteger(0)

    fun start() {
        thread(name = "kouneli-rig-control", isDaemon = true) {
            while (!socket.isClosed) {
                val connection = runCatching { socket.accept() }.getOrNull() ?: break
                thread(name = "kouneli-rig-connection", isDaemon = true) { serve(connection) }
            }
        }
    }

    override fun close() {
        runCatching { socket.close() }
        sessions.values.forEach { it.close() }
        sessions.clear()
    }

    private fun serve(connection: Socket) {
        connection.use {
            val input = it.getInputStream().bufferedReader()
            val output = PrintWriter(it.getOutputStream().bufferedWriter(), true)
            val first = input.readLine() ?: return
            val words = first.split(' ')
            if (words[0] == "subscribe") {
                val session = words.getOrNull(1)?.toIntOrNull()?.let(sessions::get)
                if (session == null) output.println("error no such session") else session.stream(output)
                return
            }
            val session = Session(next.incrementAndGet(), context)
            sessions[session.id] = session
            try {
                answer(session, first, input, output)
            } finally {
                sessions.remove(session.id)
                session.close()
            }
        }
    }

    private fun answer(session: Session, first: String, input: BufferedReader, output: PrintWriter) {
        var line: String? = first
        while (line != null) {
            output.println(runCatching { session.handle(line.split(' ')) }.getOrElse { "error ${it.message}" })
            line = input.readLine()
        }
    }
}
