// The connecting side of Kouneli's GATT service (ADR 0007): this phone connects
// to one that advertises Kouneli, asks for the largest MTU, finds the service,
// turns notifications on, and then writes chunks without response to
// TO_SERVER while taking the other's chunks from TO_CLIENT. One GATT
// operation runs at a time, each step started by the last one's callback.

package kouneli.android.bluetooth

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.content.Context
import android.os.Build
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.kouneli_ffi.KouneliBluetoothLink
import uniffi.kouneli_ffi.KouneliNode

/** One connection from this phone to another. Callers hold the Bluetooth permissions. */
@SuppressLint("MissingPermission")
internal class GattClient(
    private val node: KouneliNode,
    private val scope: CoroutineScope,
    /** Called once when the connection has ended, however it ended. */
    private val ended: (GattClient) -> Unit,
) : BluetoothGattCallback() {
    private val gate = WriteGate()
    private var gatt: BluetoothGatt? = null
    private var toServer: BluetoothGattCharacteristic? = null
    private var chunkSize = KouneliGatt.MTU - KouneliGatt.ATT_HEADER

    @Volatile
    private var link: KouneliBluetoothLink? = null

    private val closed = AtomicBoolean(false)

    fun connect(context: Context, device: BluetoothDevice) {
        gatt = device.connectGatt(context, false, this, BluetoothDevice.TRANSPORT_LE)
        if (gatt == null) close()
    }

    /** Ends the connection and its link. Safe to call more than once. */
    fun close() {
        if (!closed.compareAndSet(false, true)) return
        gate.close()
        link?.let {
            it.disconnect()
            it.close()
        }
        gatt?.let {
            it.disconnect()
            it.close()
        }
        ended(this)
    }

    override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, newState: Int) {
        when {
            newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS ->
                if (!gatt.requestMtu(KouneliGatt.MTU)) gatt.discoverServices()
            newState == BluetoothProfile.STATE_DISCONNECTED || status != BluetoothGatt.GATT_SUCCESS ->
                close()
        }
    }

    override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
        if (status == BluetoothGatt.GATT_SUCCESS) chunkSize = mtu - KouneliGatt.ATT_HEADER
        if (!gatt.discoverServices()) close()
    }

    override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) {
        val service = gatt.getService(KouneliGatt.SERVICE)
        val write = service?.getCharacteristic(KouneliGatt.TO_SERVER)
        val notify = service?.getCharacteristic(KouneliGatt.TO_CLIENT)
        val config = notify?.getDescriptor(KouneliGatt.CLIENT_CONFIG)
        if (status != BluetoothGatt.GATT_SUCCESS || write == null || config == null ||
            !gatt.setCharacteristicNotification(notify, true)
        ) {
            close()
            return
        }
        toServer = write
        if (!writeDescriptor(gatt, config, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)) close()
    }

    override fun onDescriptorWrite(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
        if (status != BluetoothGatt.GATT_SUCCESS || descriptor.uuid != KouneliGatt.CLIENT_CONFIG) {
            close()
            return
        }
        // At most eight links: the node refuses a ninth, and this connection ends.
        val opened = runCatching { node.openBluetooth() }.getOrNull()
        if (opened == null) {
            close()
            return
        }
        opened.setChunkSize(chunkSize.toUInt())
        link = opened
        scope.launch {
            pump({ opened.pull() }) { chunk -> gate.run { write(gatt, chunk) } }
            close()
        }
    }

    override fun onCharacteristicWrite(
        gatt: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
        status: Int,
    ) {
        gate.complete(status == BluetoothGatt.GATT_SUCCESS)
    }

    override fun onCharacteristicChanged(
        gatt: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
        value: ByteArray,
    ) {
        take(characteristic, value)
    }

    @Deprecated("Android 13 calls the overload with the value; earlier versions call this one.")
    override fun onCharacteristicChanged(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic) {
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) take(characteristic, characteristic.value)
    }

    /** Hands the node a chunk the other phone notified. */
    private fun take(characteristic: BluetoothGattCharacteristic, value: ByteArray?) {
        val link = link ?: return
        if (characteristic.uuid != KouneliGatt.TO_CLIENT || value == null) return
        if (runCatching { link.push(value) }.isFailure) close()
    }

    private fun write(gatt: BluetoothGatt, chunk: ByteArray): Boolean {
        val characteristic = toServer ?: return false
        val noResponse = BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            gatt.writeCharacteristic(characteristic, chunk, noResponse) == BluetoothStatusCodes.SUCCESS
        } else {
            characteristic.writeType = noResponse
            @Suppress("DEPRECATION")
            characteristic.value = chunk
            @Suppress("DEPRECATION")
            gatt.writeCharacteristic(characteristic)
        }
    }

    private fun writeDescriptor(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, value: ByteArray): Boolean =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            gatt.writeDescriptor(descriptor, value) == BluetoothStatusCodes.SUCCESS
        } else {
            @Suppress("DEPRECATION")
            descriptor.value = value
            @Suppress("DEPRECATION")
            gatt.writeDescriptor(descriptor)
        }
}
