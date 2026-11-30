// Invariant API-2 through the bindings: every case in spec/vectors/api runs
// against real nodes reached only through the Kotlin UniFFI writes for
// `kouneli-ffi`, as an Android app would reach them (ADR 0006, ADR 0008).

package kouneli.vectors

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

class ApiVectorsTest {
    private val all: List<Case> = cases(System.getProperty("kouneli.vectors"))

    @Test
    fun `api_2 every vector file is read`() {
        assertTrue(all.size >= 10, "found ${all.size} cases")
    }

    @TestFactory
    fun `api_2 real nodes through the bindings pass every vector`(): List<DynamicTest> =
        all.map { case -> DynamicTest.dynamicTest(case.name) { Nodes(case.nodes, case.inboundCapacity).use { run(case, it) } } }
}

/** Lengths each send used, by destination node, aspect and byte, so `max` means what was sent. */
private typealias Sent = MutableMap<Triple<String, String, Int>, Int>

/** Groups by the names a case gives them: their ids, and their aspect and member nodes. */
private class Groups {
    val ids = mutableMapOf<String, List<Byte>>()
    val lists = mutableMapOf<String, Pair<String, List<String>>>()
}

private fun run(case: Case, nodes: Nodes) {
    val sent: Sent = mutableMapOf()
    val groups = Groups()
    for ((index, step) in case.steps.withIndex()) {
        val at = "${case.name} step $index"
        when (step) {
            is Step.Subscribe -> nodes.subscribe(step.node, step.aspect)
            is Step.Send -> send(step, nodes, sent, at)
            Step.Settle -> nodes.settle()
            is Step.ExpectInbound -> {
                val expected = step.payloads.map { expected(it, step.node, step.aspect, sent, at) }
                assertEquals(expected to step.dropped, nodes.drain(step.node, step.aspect), at)
            }
            is Step.ExpectLinkQuality ->
                assertEquals(step.present, nodes.linkQuality(step.node, step.peer), at)
            is Step.DefineGroup -> defineGroup(step, nodes, groups, at)
            is Step.ForgetGroup ->
                nodes.forgetGroup(step.node, groups.ids.getValue(step.group).toByteArray())
            is Step.SendGroup -> sendGroup(step, nodes, groups, sent, at)
            is Step.SetAnnounceData -> {
                val result = nodes.setAnnounceData(step.node, step.aspect, step.data.toByteArray())
                assertEquals(step.expect, result, at)
            }
            is Step.Announces -> assertEquals(step.expect, nodes.announces(step.node, step.aspect), at)
            is Step.ExpectAnnounces -> {
                // Naming a destination announces it to every node first.
                val expected = step.heard.map { (from, data) ->
                    listOf(nodes.destination(from, step.aspect).toList(), nodes.identity(from), data)
                }
                assertEquals(expected to step.dropped, nodes.drainAnnounces(step.node, step.aspect), at)
            }
        }
    }
}

private fun send(step: Step.Send, nodes: Nodes, sent: Sent, at: String) {
    val destination = nodes.destination(step.to, step.aspect)
    val bytes = step.payload.bytes(nodes.maxPayload(step.from, destination))
    sent[Triple(step.to, step.aspect, step.payload.byte)] = bytes.size
    repeat(step.times) { time ->
        val result = nodes.send(step.from, destination, step.priority, bytes, step.holdMs)
        assertEquals(step.expect, result, "$at, send $time")
    }
}

/** The bytes an expectation names: an exact length, or what the matching send used. */
private fun expected(payload: Payload, to: String, aspect: String, sent: Sent, at: String): List<Byte> {
    val len = when (val len = payload.len) {
        is Len.Exact -> len.len
        else -> sent[Triple(to, aspect, payload.byte)] ?: error("$at: expects a payload never sent")
    }
    return List(len) { payload.byte.toByte() }
}

private fun defineGroup(step: Step.DefineGroup, nodes: Nodes, groups: Groups, at: String) {
    val members = step.members.map { nodes.destination(it, step.aspect) }
    val (id, error) = nodes.defineGroup(step.node, members)
    assertEquals(step.expect, error, at)
    if (id != null) {
        val first = groups.ids.getOrPut(step.group) { id.toList() }
        assertEquals(first, id.toList(), "$at: every node derives the same group")
        groups.lists[step.group] = step.aspect to step.members
    }
}

private fun sendGroup(step: Step.SendGroup, nodes: Nodes, groups: Groups, sent: Sent, at: String) {
    val (aspect, members) = groups.lists.getValue(step.group)
    val byDestination = members.associateBy { nodes.destination(it, aspect).toList() }
    val smallest = members.filter { it != step.from }
        .minOfOrNull { nodes.maxPayload(step.from, nodes.destination(it, aspect)) } ?: 0
    val bytes = step.payload.bytes(smallest)
    val group = groups.ids.getValue(step.group).toByteArray()
    val (results, error) = nodes.sendGroup(step.from, group, step.priority, bytes)
    val tried = results.map { (to, ok) ->
        val member = byDestination[to] ?: error("$at: the receipt names a non-member")
        assertTrue(ok, "$at: the send to member $member failed")
        sent[Triple(member, aspect, step.payload.byte)] = bytes.size
        member
    }
    assertEquals(step.tried.sorted(), tried.sorted(), "$at: the members tried")
    assertEquals(step.expect, error, at)
}
