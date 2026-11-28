package org.bootpilot.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager

/**
 * Keeps the process alive while the Rust core downloads a file.
 *
 * Nothing here downloads anything. The keeper polls the core for the
 * download's status, mirrors it in a notification, and lets go when the
 * download has ended. On Android 14 and later it runs as a user-initiated
 * data transfer job, which the system does not cut off after a fixed time;
 * on earlier versions it is a foreground service.
 */
object DownloadKeeper {
    private const val CHANNEL_PROGRESS = "download_progress"
    private const val CHANNEL_RESULT = "download_result"
    const val ONGOING_ID = 3
    private const val RESULT_ID = 4
    private const val JOB_ID = 4201
    const val POLL_INTERVAL_MS = 1_000L

    private const val PHASE_NONE = -1
    private const val PHASE_DOWNLOADING = 1
    private const val PHASE_VERIFYING = 2
    private const val PHASE_DONE = 3
    private const val PHASE_FAILED = 4
    private const val PHASE_CANCELLED = 5

    init {
        System.loadLibrary("bootpilot_api")
    }

    /**
     * Implemented in the Rust core (`crates/api/src/android.rs`): `-1` when
     * no download exists, otherwise `phase * 10_000 + permille`.
     */
    external fun nativeDownloadStatus(): Long

    /** Stops the running download but keeps what it has fetched. */
    external fun nativePauseDownloads()

    /**
     * Starts keeping the current download alive. [estimatedBytes] is what
     * is left to fetch, or zero if that is not known.
     */
    fun start(context: Context, estimatedBytes: Long) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val network =
                NetworkRequest.Builder()
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                    .build()
            val unknown = JobInfo.NETWORK_BYTES_UNKNOWN.toLong()
            val job =
                JobInfo.Builder(JOB_ID, ComponentName(context, DownloadJobService::class.java))
                    .setUserInitiated(true)
                    .setRequiredNetwork(network)
                    .setEstimatedNetworkBytes(
                        if (estimatedBytes > 0) estimatedBytes else unknown,
                        unknown,
                    )
                    .build()
            val scheduler = context.getSystemService(Context.JOB_SCHEDULER_SERVICE) as JobScheduler
            if (scheduler.schedule(job) != JobScheduler.RESULT_SUCCESS) {
                throw PlatformError(
                    "DOWNLOAD_KEEPER_REFUSED",
                    "Android did not accept the download job.",
                    "Keep BootPilot open and start the download again.",
                )
            }
        } else {
            context.startForegroundService(Intent(context, DownloadService::class.java))
        }
    }

    /** Whether the status says the download has ended, or there is none. */
    fun ended(status: Long): Boolean = status < 0 || status / 10_000 >= PHASE_DONE

    fun createChannels(context: Context) {
        notificationManager(context).createNotificationChannels(
            listOf(
                NotificationChannel(
                    CHANNEL_PROGRESS,
                    "Download progress",
                    NotificationManager.IMPORTANCE_LOW,
                ),
                NotificationChannel(
                    CHANNEL_RESULT,
                    "Download results",
                    NotificationManager.IMPORTANCE_DEFAULT,
                ),
            ),
        )
    }

    fun ongoingNotification(context: Context, status: Long): Notification {
        val phase = if (status < 0) PHASE_NONE else (status / 10_000).toInt()
        val permille = if (status < 0) 0 else (status % 10_000).toInt()
        val builder =
            Notification.Builder(context, CHANNEL_PROGRESS)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentIntent(openAppIntent(context))
                .setOngoing(true)
                .setOnlyAlertOnce(true)
        when (phase) {
            PHASE_DOWNLOADING ->
                builder
                    .setContentTitle("Downloading, ${permille / 10}%")
                    .setProgress(1000, permille, false)
            PHASE_VERIFYING ->
                builder
                    .setContentTitle("Checking the download, ${permille / 10}%")
                    .setProgress(1000, permille, false)
            else -> builder.setContentTitle("Starting the download").setProgress(0, 0, true)
        }
        return builder.build()
    }

    /** Replaces the progress notification with one that says how it ended. */
    fun showResult(context: Context, status: Long) {
        val text =
            when (if (status < 0) PHASE_NONE else (status / 10_000).toInt()) {
                PHASE_DONE -> "The download is complete and verified."
                PHASE_FAILED -> "The download stopped. Open BootPilot for details."
                PHASE_CANCELLED -> "The download was cancelled."
                else -> return
            }
        val notification =
            Notification.Builder(context, CHANNEL_RESULT)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle("BootPilot")
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setContentIntent(openAppIntent(context))
                .setAutoCancel(true)
                .build()
        notificationManager(context).notify(RESULT_ID, notification)
    }

    fun notificationManager(context: Context) =
        context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

    private fun openAppIntent(context: Context): PendingIntent =
        PendingIntent.getActivity(
            context,
            0,
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
}

/** The keeper on Android 14 and later: a user-initiated data transfer job. */
class DownloadJobService : JobService() {
    private val handler = Handler(Looper.getMainLooper())
    private var lastStatus = Long.MIN_VALUE

    override fun onStartJob(params: JobParameters): Boolean {
        DownloadKeeper.createChannels(this)
        val status = DownloadKeeper.nativeDownloadStatus()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            setNotification(
                params,
                DownloadKeeper.ONGOING_ID,
                DownloadKeeper.ongoingNotification(this, status),
                JOB_END_NOTIFICATION_POLICY_REMOVE,
            )
        }
        lastStatus = status
        val poll =
            object : Runnable {
                override fun run() {
                    val now = DownloadKeeper.nativeDownloadStatus()
                    if (DownloadKeeper.ended(now)) {
                        DownloadKeeper.showResult(this@DownloadJobService, now)
                        jobFinished(params, false)
                        return
                    }
                    if (now != lastStatus) {
                        lastStatus = now
                        DownloadKeeper.notificationManager(this@DownloadJobService).notify(
                            DownloadKeeper.ONGOING_ID,
                            DownloadKeeper.ongoingNotification(this@DownloadJobService, now),
                        )
                    }
                    handler.postDelayed(this, DownloadKeeper.POLL_INTERVAL_MS)
                }
            }
        handler.post(poll)
        return true
    }

    /**
     * The system takes the job away: the network is gone, or the user
     * stopped it from the task manager. What was fetched is kept, and the
     * download continues when the user starts it again.
     */
    override fun onStopJob(params: JobParameters): Boolean {
        handler.removeCallbacksAndMessages(null)
        DownloadKeeper.nativePauseDownloads()
        return false
    }

    override fun onDestroy() {
        handler.removeCallbacksAndMessages(null)
        super.onDestroy()
    }
}

/** The keeper before Android 14: a foreground service with a wake lock. */
class DownloadService : Service() {
    private val handler = Handler(Looper.getMainLooper())
    private var wakeLock: PowerManager.WakeLock? = null
    private var lastStatus = Long.MIN_VALUE

    private val poll =
        object : Runnable {
            override fun run() {
                val status = DownloadKeeper.nativeDownloadStatus()
                if (DownloadKeeper.ended(status)) {
                    DownloadKeeper.showResult(this@DownloadService, status)
                    stopForeground(STOP_FOREGROUND_REMOVE)
                    stopSelf()
                    return
                }
                if (status != lastStatus) {
                    lastStatus = status
                    DownloadKeeper.notificationManager(this@DownloadService).notify(
                        DownloadKeeper.ONGOING_ID,
                        DownloadKeeper.ongoingNotification(this@DownloadService, status),
                    )
                }
                handler.postDelayed(this, DownloadKeeper.POLL_INTERVAL_MS)
            }
        }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        DownloadKeeper.createChannels(this)
        val notification =
            DownloadKeeper.ongoingNotification(this, DownloadKeeper.nativeDownloadStatus())
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                DownloadKeeper.ONGOING_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(DownloadKeeper.ONGOING_ID, notification)
        }
        if (wakeLock == null) {
            val powerManager = getSystemService(Context.POWER_SERVICE) as PowerManager
            wakeLock =
                powerManager.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "bootpilot:download").apply {
                    setReferenceCounted(false)
                    acquire(WAKE_LOCK_LIMIT_MS)
                }
        }
        handler.removeCallbacks(poll)
        handler.post(poll)
        // If the process is killed the download stops with it; the partial
        // file stays and the user continues it from the app.
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        handler.removeCallbacks(poll)
        wakeLock?.release()
        wakeLock = null
        super.onDestroy()
    }

    private companion object {
        const val WAKE_LOCK_LIMIT_MS = 6 * 60 * 60 * 1_000L
    }
}
