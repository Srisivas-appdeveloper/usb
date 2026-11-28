package org.bootpilot.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import android.os.Build

/** A platform failure with the code, detail and recovery hint shown to the user. */
class PlatformError(val code: String, detail: String, val hint: String) : Exception(detail)

/**
 * Finds USB mass-storage devices, obtains permission for them and keeps their
 * connections open.
 *
 * The Rust core works on a duplicate of each connection's file descriptor, so
 * a connection must stay open until the core has finished with the device.
 * That can outlive the activity (a flash continues under [FlashService]),
 * which is why this is a process-wide singleton.
 */
class UsbHostManager private constructor(private val context: Context) {
    private val usbManager = context.getSystemService(Context.USB_SERVICE) as UsbManager
    private val connections = HashMap<Int, UsbDeviceConnection>()
    private var pendingPermission: BroadcastReceiver? = null

    val hostSupported: Boolean
        get() = context.packageManager.hasSystemFeature(PackageManager.FEATURE_USB_HOST)

    fun listDevices(): List<Map<String, Any?>> =
        usbManager.deviceList.values
            .filter(::isMassStorage)
            .sortedBy { it.deviceId }
            .map { device ->
                mapOf(
                    "deviceId" to device.deviceId,
                    "vendorId" to device.vendorId,
                    "productId" to device.productId,
                    "manufacturer" to device.manufacturerName,
                    "product" to device.productName,
                    "hasPermission" to usbManager.hasPermission(device),
                )
            }

    /** Asks the user for access to the device. [onResult] runs on the main thread. */
    fun requestPermission(deviceId: Int, onResult: (Result<Boolean>) -> Unit) {
        val device = find(deviceId)
        if (device == null) {
            onResult(Result.failure(detached()))
            return
        }
        if (usbManager.hasPermission(device)) {
            onResult(Result.success(true))
            return
        }
        if (pendingPermission != null) {
            onResult(
                Result.failure(
                    PlatformError(
                        "USB_PERMISSION_PENDING",
                        "Another USB permission request is still open.",
                        "Answer the permission dialog that is already showing.",
                    ),
                ),
            )
            return
        }

        val receiver =
            object : BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) {
                    context.unregisterReceiver(this)
                    pendingPermission = null
                    onResult(Result.success(usbManager.hasPermission(device)))
                }
            }
        pendingPermission = receiver
        val filter = IntentFilter(ACTION_USB_PERMISSION)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            context.registerReceiver(receiver, filter)
        }
        // The system fills in the result extras, so the intent must be
        // mutable; it is explicit (package-scoped) as mutable intents must be.
        val flags =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
        val intent = Intent(ACTION_USB_PERMISSION).setPackage(context.packageName)
        usbManager.requestPermission(
            device,
            PendingIntent.getBroadcast(context, deviceId, intent, flags),
        )
    }

    /**
     * Opens the device, or returns the connection already open for it, and
     * returns its usbfs file descriptor. The descriptor stays owned by the
     * connection; callers must not close it.
     */
    fun open(deviceId: Int): Int {
        connections[deviceId]?.let { return it.fileDescriptor }
        val device = find(deviceId) ?: throw detached()
        if (!usbManager.hasPermission(device)) {
            throw PlatformError(
                "USB_PERMISSION_DENIED",
                "BootPilot is not allowed to use this USB drive.",
                "Tap the drive again and allow access when Android asks.",
            )
        }
        val connection =
            usbManager.openDevice(device)
                ?: throw PlatformError(
                    "USB_OPEN_FAILED",
                    "Android could not open the USB drive.",
                    "Unplug the drive, plug it back in and try again. A work profile or " +
                        "dual-app copy of BootPilot cannot use USB drives.",
                )
        connections[deviceId] = connection
        return connection.fileDescriptor
    }

    /** Closes the device's connection. Call only after the core has dropped the device. */
    fun close(deviceId: Int) {
        connections.remove(deviceId)?.close()
    }

    private fun find(deviceId: Int): UsbDevice? =
        usbManager.deviceList.values.firstOrNull { it.deviceId == deviceId }

    private fun detached() =
        PlatformError(
            "USB_DETACHED",
            "The USB drive is no longer connected.",
            "Reconnect the USB drive and try again.",
        )

    private fun isMassStorage(device: UsbDevice): Boolean =
        (0 until device.interfaceCount).any { index ->
            device.getInterface(index).interfaceClass == UsbConstants.USB_CLASS_MASS_STORAGE
        }

    companion object {
        private const val ACTION_USB_PERMISSION = "org.bootpilot.app.USB_PERMISSION"

        @Volatile private var instance: UsbHostManager? = null

        fun get(context: Context): UsbHostManager =
            instance ?: synchronized(this) {
                instance ?: UsbHostManager(context.applicationContext).also { instance = it }
            }
    }
}
