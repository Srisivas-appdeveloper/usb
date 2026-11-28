package org.bootpilot.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager

/**
 * Keeps the process alive and the CPU awake while the Rust core writes a USB
 * drive.
 *
 * The service does no flashing itself. It polls the core for the job's
 * status, mirrors it in the notification, and when the job ends it releases
 * the USB connection and stops. It therefore finishes cleanly even if the
 * activity was swiped away mid-flash.
 */
class FlashService : Service() {
    private val handler = Handler(Looper.getMainLooper())
    private var wakeLock: PowerManager.WakeLock? = null
    private var deviceId: Int = NO_DEVICE
    private var lastStatus: Long = Long.MIN_VALUE

    private val poll =
        object : Runnable {
            override fun run() {
                val status = nativeJobStatus()
                val phase = if (status < 0) PHASE_NONE else (status / 10_000).toInt()
                if (phase == PHASE_NONE || phase >= PHASE_DONE) {
                    finish(phase)
                    return
                }
                if (status != lastStatus) {
                    lastStatus = status
                    notificationManager().notify(ONGOING_ID, ongoingNotification(status))
                }
                handler.postDelayed(this, POLL_INTERVAL_MS)
            }
        }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        deviceId = intent?.getIntExtra(EXTRA_DEVICE_ID, NO_DEVICE) ?: NO_DEVICE
        createChannels()
        val notification = ongoingNotification(nativeJobStatus())
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                ONGOING_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
            )
        } else {
            startForeground(ONGOING_ID, notification)
        }

        if (wakeLock == null) {
            val powerManager = getSystemService(Context.POWER_SERVICE) as PowerManager
            wakeLock =
                powerManager.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "bootpilot:flash").apply {
                    setReferenceCounted(false)
                    acquire(WAKE_LOCK_LIMIT_MS)
                }
        }
        handler.removeCallbacks(poll)
        handler.post(poll)
        // If the process is killed the job dies with it; a restarted service
        // would have nothing to watch.
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        handler.removeCallbacks(poll)
        wakeLock?.release()
        wakeLock = null
        super.onDestroy()
    }

    private fun finish(phase: Int) {
        // The core drops the device before it reports a terminal state, so
        // the connection can be closed now.
        if (deviceId != NO_DEVICE) {
            UsbHostManager.get(this).close(deviceId)
        }
        val text =
            when (phase) {
                PHASE_DONE -> "The drive was written and verified."
                PHASE_FAILED -> "Flashing stopped with an error. Open BootPilot for details."
                PHASE_CANCELLED -> "Flashing was cancelled."
                else -> null
            }
        if (text != null) {
            val notification =
                Notification.Builder(this, CHANNEL_RESULT)
                    .setSmallIcon(R.drawable.ic_notification)
                    .setContentTitle("BootPilot")
                    .setContentText(text)
                    .setStyle(Notification.BigTextStyle().bigText(text))
                    .setContentIntent(openAppIntent())
                    .setAutoCancel(true)
                    .build()
            notificationManager().notify(RESULT_ID, notification)
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun ongoingNotification(status: Long): Notification {
        val phase = if (status < 0) PHASE_NONE else (status / 10_000).toInt()
        val permille = if (status < 0) 0 else (status % 10_000).toInt()
        val builder =
            Notification.Builder(this, CHANNEL_PROGRESS)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentIntent(openAppIntent())
                .setOngoing(true)
                .setOnlyAlertOnce(true)
        when (phase) {
            PHASE_WRITING ->
                builder
                    .setContentTitle("Writing the drive, ${permille / 10}%")
                    .setContentText("Keep the drive connected.")
                    .setProgress(1000, permille, false)
            PHASE_VERIFYING ->
                builder
                    .setContentTitle("Verifying the drive, ${permille / 10}%")
                    .setContentText("Keep the drive connected.")
                    .setProgress(1000, permille, false)
            else ->
                builder
                    .setContentTitle("Waiting for your confirmation")
                    .setContentText("Nothing is written until you confirm in BootPilot.")
        }
        return builder.build()
    }

    private fun openAppIntent(): PendingIntent =
        PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )

    private fun createChannels() {
        notificationManager().createNotificationChannels(
            listOf(
                NotificationChannel(
                    CHANNEL_PROGRESS,
                    "Flash progress",
                    NotificationManager.IMPORTANCE_LOW,
                ),
                NotificationChannel(
                    CHANNEL_RESULT,
                    "Flash results",
                    NotificationManager.IMPORTANCE_DEFAULT,
                ),
            ),
        )
    }

    private fun notificationManager() =
        getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

    /**
     * Implemented in the Rust core (`crates/api/src/android.rs`): `-1` when
     * no job exists, otherwise `phase * 10_000 + permille`.
     */
    private external fun nativeJobStatus(): Long

    companion object {
        private const val EXTRA_DEVICE_ID = "deviceId"
        private const val NO_DEVICE = -1
        private const val CHANNEL_PROGRESS = "flash_progress"
        private const val CHANNEL_RESULT = "flash_result"
        private const val ONGOING_ID = 1
        private const val RESULT_ID = 2
        private const val POLL_INTERVAL_MS = 1_000L
        private const val WAKE_LOCK_LIMIT_MS = 6 * 60 * 60 * 1_000L

        private const val PHASE_NONE = -1
        private const val PHASE_WRITING = 2
        private const val PHASE_VERIFYING = 3
        private const val PHASE_DONE = 4
        private const val PHASE_FAILED = 5
        private const val PHASE_CANCELLED = 6

        init {
            System.loadLibrary("bootpilot_api")
        }

        /** Starts watching the current job, which writes to [deviceId]. */
        fun start(context: Context, deviceId: Int) {
            val intent =
                Intent(context, FlashService::class.java).putExtra(EXTRA_DEVICE_ID, deviceId)
            context.startForegroundService(intent)
        }
    }
}
