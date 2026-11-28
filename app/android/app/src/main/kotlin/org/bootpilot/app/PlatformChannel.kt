package org.bootpilot.app

import android.Manifest
import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.usb.UsbManager
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/**
 * The `bootpilot/platform` method channel: everything the app needs from
 * Android that the Rust core must not do itself.
 */
class PlatformChannel(private val activity: Activity, messenger: BinaryMessenger) :
    MethodChannel.MethodCallHandler, EventChannel.StreamHandler {
    private val methods = MethodChannel(messenger, "bootpilot/platform")
    private val usbEvents = EventChannel(messenger, "bootpilot/usb_events")
    private val usb = UsbHostManager.get(activity)

    private var pendingImagePick: MethodChannel.Result? = null
    private var pendingNotificationRequest: MethodChannel.Result? = null
    private var usbReceiver: BroadcastReceiver? = null

    init {
        methods.setMethodCallHandler(this)
        usbEvents.setStreamHandler(this)
    }

    fun dispose() {
        methods.setMethodCallHandler(null)
        usbEvents.setStreamHandler(null)
        onCancel(null)
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        try {
            when (call.method) {
                "stateDir" -> result.success(activity.noBackupFilesDir.absolutePath)
                "usbHostSupported" -> result.success(usb.hostSupported)
                "listUsb" -> result.success(usb.listDevices())
                "requestUsb" ->
                    usb.requestPermission(call.deviceId()) { outcome ->
                        outcome.fold(result::success) { error -> result.fail(error) }
                    }
                "openUsb" -> result.success(usb.open(call.deviceId()))
                "closeUsb" -> {
                    usb.close(call.deviceId())
                    result.success(null)
                }
                "pickImage" -> pickImage(result)
                "openImage" -> result.success(openImage(Uri.parse(call.argument<String>("uri"))))
                "startFlashService" -> {
                    FlashService.start(activity, call.deviceId())
                    result.success(null)
                }
                "requestNotifications" -> requestNotifications(result)
                else -> result.notImplemented()
            }
        } catch (error: Exception) {
            result.fail(error)
        }
    }

    private fun MethodCall.deviceId(): Int =
        argument<Int>("deviceId") ?: throw IllegalArgumentException("deviceId is required")

    private fun MethodChannel.Result.fail(error: Throwable) {
        when (error) {
            is PlatformError -> error(error.code, error.message, error.hint)
            else -> error("PLATFORM_ERROR", error.toString(), "Try again. If it keeps failing, restart the app.")
        }
    }

    // --- Image selection ---------------------------------------------------

    private fun pickImage(result: MethodChannel.Result) {
        if (pendingImagePick != null) {
            result.error("PICKER_BUSY", "A file picker is already open.", "Finish choosing a file first.")
            return
        }
        pendingImagePick = result
        val intent =
            Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                // ISO images have no dependable MIME type across file
                // providers, so every file is offered.
                .setType("*/*")
                .putExtra(Intent.EXTRA_LOCAL_ONLY, true)
        activity.startActivityForResult(intent, REQUEST_PICK_IMAGE)
    }

    fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != REQUEST_PICK_IMAGE) return false
        val result = pendingImagePick ?: return true
        pendingImagePick = null
        val uri = data?.data
        if (resultCode != Activity.RESULT_OK || uri == null) {
            result.success(null)
            return true
        }
        try {
            result.success(describeImage(uri))
        } catch (error: Exception) {
            result.fail(imageError(error))
        }
        return true
    }

    private fun describeImage(uri: Uri): Map<String, Any?> {
        var name: String? = null
        var size: Long? = null
        activity.contentResolver
            .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    name = cursor.getString(0)
                    if (!cursor.isNull(1)) size = cursor.getLong(1)
                }
            }
        return mapOf(
            "uri" to uri.toString(),
            "name" to (name ?: uri.lastPathSegment ?: "image"),
            "size" to size,
        )
    }

    /**
     * Opens the image for reading and hands the descriptor over: the Rust
     * core becomes its owner and closes it.
     */
    private fun openImage(uri: Uri): Int =
        try {
            val descriptor =
                activity.contentResolver.openFileDescriptor(uri, "r")
                    ?: throw IllegalStateException("the file provider returned nothing")
            descriptor.detachFd()
        } catch (error: Exception) {
            throw imageError(error)
        }

    private fun imageError(cause: Exception) =
        PlatformError(
            "IMAGE_OPEN_FAILED",
            "The image file could not be opened: ${cause.message}",
            "Choose the image again. It must be stored on this phone.",
        )

    // --- Notifications -----------------------------------------------------

    private fun requestNotifications(result: MethodChannel.Result) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        ) {
            result.success(true)
            return
        }
        if (pendingNotificationRequest != null) {
            result.error(
                "PERMISSION_PENDING",
                "A permission request is already open.",
                "Answer the dialog that is already showing.",
            )
            return
        }
        pendingNotificationRequest = result
        activity.requestPermissions(
            arrayOf(Manifest.permission.POST_NOTIFICATIONS),
            REQUEST_NOTIFICATIONS,
        )
    }

    fun onRequestPermissionsResult(requestCode: Int, grantResults: IntArray): Boolean {
        if (requestCode != REQUEST_NOTIFICATIONS) return false
        pendingNotificationRequest?.success(
            grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED,
        )
        pendingNotificationRequest = null
        return true
    }

    // --- USB attach and detach events --------------------------------------

    override fun onListen(arguments: Any?, events: EventChannel.EventSink) {
        val receiver =
            object : BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) {
                    events.success(
                        if (intent.action == UsbManager.ACTION_USB_DEVICE_ATTACHED) "attached" else "detached",
                    )
                }
            }
        val filter =
            IntentFilter().apply {
                addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED)
                addAction(UsbManager.ACTION_USB_DEVICE_DETACHED)
            }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            activity.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            activity.registerReceiver(receiver, filter)
        }
        usbReceiver = receiver
    }

    override fun onCancel(arguments: Any?) {
        usbReceiver?.let(activity::unregisterReceiver)
        usbReceiver = null
    }

    private companion object {
        const val REQUEST_PICK_IMAGE = 4101
        const val REQUEST_NOTIFICATIONS = 4102
    }
}
