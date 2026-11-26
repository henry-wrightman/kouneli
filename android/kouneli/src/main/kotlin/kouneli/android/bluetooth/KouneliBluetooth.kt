// Bluetooth LE phone to phone for an Kouneli node (ADR 0007, D71). Every phone
// both serves Kouneli's GATT service and connects to others that advertise it;
// two phones may end up with a link each way, which duplicate suppression
// handles (D8). Kotlin moves bytes; the node frames and parses them.

package kouneli.android.bluetooth

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothManager
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.ParcelUuid
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import uniffi.kouneli_ffi.KouneliNode

/**
 * Carries [node]'s traffic to nearby phones over Bluetooth LE. The app asks for the Bluetooth
 * permissions first, and keeps this running in a foreground service if it should work with the
 * screen off. Advertisements carry Kouneli's service UUID and nothing else.
 */
@SuppressLint("MissingPermission")
class KouneliBluetooth(context: Context, private val node: KouneliNode) : AutoCloseable {
    private val context = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val server = GattServer(this.context, node, scope)
    private val clients = ConcurrentHashMap<String, GattClient>()
    private val manager = this.context.getSystemService(BluetoothManager::class.java)

    private val advertising = object : AdvertiseCallback() {}

    private val scanning = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            connect(result)
        }

        override fun onBatchScanResults(results: MutableList<ScanResult>) {
            results.forEach(::connect)
        }
    }

    /**
     * Starts serving, advertising and scanning.
     *
     * @throws SecurityException if the app doesn't hold the Bluetooth permissions.
     * @throws IllegalStateException if Bluetooth is off or the GATT server won't open.
     */
    fun start() {
        val missing = missingPermissions(context)
        if (missing.isNotEmpty()) throw SecurityException("Kouneli needs $missing")
        val adapter = manager?.adapter
        check(adapter != null && adapter.isEnabled) { "Bluetooth is off" }
        check(server.open()) { "the GATT server didn't open" }
        val service = ParcelUuid(KouneliGatt.SERVICE)
        adapter.bluetoothLeAdvertiser?.startAdvertising(
            AdvertiseSettings.Builder()
                .setConnectable(true)
                .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_BALANCED)
                .build(),
            AdvertiseData.Builder()
                .addServiceUuid(service)
                .setIncludeDeviceName(false)
                .setIncludeTxPowerLevel(false)
                .build(),
            advertising,
        )
        adapter.bluetoothLeScanner?.startScan(
            listOf(ScanFilter.Builder().setServiceUuid(service).build()),
            ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_BALANCED).build(),
            scanning,
        )
    }

    /** Stops scanning and advertising, and ends every connection and its link. */
    override fun close() {
        val adapter = manager?.adapter
        runCatching { adapter?.bluetoothLeScanner?.stopScan(scanning) }
        runCatching { adapter?.bluetoothLeAdvertiser?.stopAdvertising(advertising) }
        clients.values.toList().forEach { it.close() }
        server.close()
        scope.cancel()
    }

    /** Connects once to each phone found, while the node has room for its link. */
    private fun connect(result: ScanResult) {
        val address = result.device.address
        if (clients.size >= MAX_CLIENTS || clients.containsKey(address)) return
        val client = GattClient(node, scope) { ended -> clients.remove(address, ended) }
        if (clients.putIfAbsent(address, client) == null) client.connect(context, result.device)
    }

    companion object {
        /** Connections this phone opens; the node holds at most eight links in all (ADR 0007). */
        const val MAX_CLIENTS = 8

        /** The runtime permissions [start] needs that [context]'s app doesn't hold. */
        fun missingPermissions(context: Context): List<String> {
            val needed = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                listOf(
                    Manifest.permission.BLUETOOTH_SCAN,
                    Manifest.permission.BLUETOOTH_CONNECT,
                    Manifest.permission.BLUETOOTH_ADVERTISE,
                )
            } else {
                listOf(Manifest.permission.ACCESS_FINE_LOCATION)
            }
            return needed.filter {
                context.checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED
            }
        }
    }
}
