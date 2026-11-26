// The serving side of Kouneli's GATT service (ADR 0007): phones that connect to
// this one write chunks to TO_SERVER, and this one notifies chunks on
// TO_CLIENT once they've turned notifications on. Each connection is one
// KouneliBluetoothLink, so one interface on the node.

package kouneli.android.bluetooth

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattServer
import android.bluetooth.BluetoothGattServerCallback
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.Context
import android.os.Build
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.kouneli_ffi.KouneliBluetoothLink
import uniffi.kouneli_ffi.KouneliNode

/** One phone connected to this one. */
private class Served(val link: KouneliBluetoothLink) {
    val gate = WriteGate()

    @Volatile
    var notifying = false
}

/** Kouneli's service, as this phone serves it. Callers hold the Bluetooth permissions. */
@SuppressLint("MissingPermission")
internal class GattServer(
    private val context: Context,
    private val node: KouneliNode,
    private val scope: CoroutineScope,
) : BluetoothGattServerCallback() {
    private val served = ConcurrentHashMap<String, Served>()
    private var server: BluetoothGattServer? = null
    private val toClient = BluetoothGattCharacteristic(
        KouneliGatt.TO_CLIENT,
        BluetoothGattCharacteristic.PROPERTY_NOTIFY,
        0,
    ).apply {
        addDescriptor(
            BluetoothGattDescriptor(
                KouneliGatt.CLIENT_CONFIG,
                BluetoothGattDescriptor.PERMISSION_READ or BluetoothGattDescriptor.PERMISSION_WRITE,
            ),
        )
    }

    /** Opens the GATT server with Kouneli's service. False if Bluetooth refuses. */
    fun open(): Boolean {
        val manager = context.getSystemService(BluetoothManager::class.java) ?: return false
        val opened = manager.openGattServer(context, this) ?: return false
        val service = BluetoothGattService(KouneliGatt.SERVICE, BluetoothGattService.SERVICE_TYPE_PRIMARY)
        val toServer = BluetoothGattCharacteristic(
            KouneliGatt.TO_SERVER,
            BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE or BluetoothGattCharacteristic.PROPERTY_WRITE,
            BluetoothGattCharacteristic.PERMISSION_WRITE,
        )
        service.addCharacteristic(toServer)
        service.addCharacteristic(toClient)
        if (!opened.addService(service)) {
            opened.close()
            return false
        }
        server = opened
        return true
    }

    fun close() {
        served.values.forEach { end(it) }
        served.clear()
        server?.close()
        server = null
    }

    override fun onConnectionStateChange(device: BluetoothDevice, status: Int, newState: Int) {
        when (newState) {
            BluetoothProfile.STATE_CONNECTED -> {
                // At most eight links: the node refuses a ninth, and the phone is let go.
                val link = runCatching { node.openBluetooth() }.getOrNull()
                if (link == null) {
                    server?.cancelConnection(device)
                } else {
                    served.put(device.address, Served(link))?.let { end(it) }
                }
            }
            BluetoothProfile.STATE_DISCONNECTED -> served.remove(device.address)?.let { end(it) }
        }
    }

    override fun onMtuChanged(device: BluetoothDevice, mtu: Int) {
        served[device.address]?.link?.setChunkSize((mtu - KouneliGatt.ATT_HEADER).toUInt())
    }

    override fun onCharacteristicWriteRequest(
        device: BluetoothDevice,
        requestId: Int,
        characteristic: BluetoothGattCharacteristic,
        preparedWrite: Boolean,
        responseNeeded: Boolean,
        offset: Int,
        value: ByteArray?,
    ) {
        val connection = served[device.address]
        val ok = connection != null && characteristic.uuid == KouneliGatt.TO_SERVER &&
            !preparedWrite && offset == 0 && value != null
        if (responseNeeded) {
            val status = if (ok) BluetoothGatt.GATT_SUCCESS else BluetoothGatt.GATT_FAILURE
            server?.sendResponse(device, requestId, status, 0, null)
        }
        if (ok && runCatching { connection.link.push(value) }.isFailure) {
            server?.cancelConnection(device)
        }
    }

    override fun onDescriptorWriteRequest(
        device: BluetoothDevice,
        requestId: Int,
        descriptor: BluetoothGattDescriptor,
        preparedWrite: Boolean,
        responseNeeded: Boolean,
        offset: Int,
        value: ByteArray?,
    ) {
        val connection = served[device.address]
        val enable = descriptor.uuid == KouneliGatt.CLIENT_CONFIG &&
            value.contentEquals(BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)
        if (responseNeeded) {
            server?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, null)
        }
        if (connection != null && enable && !connection.notifying) {
            connection.notifying = true
            scope.launch { serve(device, connection) }
        }
    }

    override fun onNotificationSent(device: BluetoothDevice, status: Int) {
        served[device.address]?.gate?.complete(status == BluetoothGatt.GATT_SUCCESS)
    }

    /** Notifies the link's chunks until it ends, then lets the phone go. */
    private suspend fun serve(device: BluetoothDevice, connection: Served) {
        pump({ connection.link.pull() }) { chunk -> connection.gate.run { notify(device, chunk) } }
        server?.cancelConnection(device)
    }

    private fun notify(device: BluetoothDevice, chunk: ByteArray): Boolean {
        val server = server ?: return false
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            server.notifyCharacteristicChanged(device, toClient, false, chunk) ==
                android.bluetooth.BluetoothStatusCodes.SUCCESS
        } else {
            // Before Android 13 the chunk travels in the shared characteristic's value, so
            // notifications to different phones take turns.
            synchronized(toClient) {
                @Suppress("DEPRECATION")
                toClient.value = chunk
                @Suppress("DEPRECATION")
                server.notifyCharacteristicChanged(device, toClient, false)
            }
        }
    }

    private fun end(connection: Served) {
        connection.gate.close()
        connection.link.disconnect()
        connection.link.close()
    }
}
