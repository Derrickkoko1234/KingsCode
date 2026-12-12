// Share the same system notification between the foreground tracker and cold FCM delivery.
package com.kingscode.runs

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import com.google.firebase.messaging.RemoteMessage
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.notifications.service.ExpoFirebaseMessagingService
import java.util.UUID

private const val CHANNEL = "agent-runs"
private const val TAG = "kingscode.run."
private const val SEQUENCE = "kingscode.sequence"
private const val ID = 1

private fun Context.manager() = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

private fun NotificationManager.runs() = activeNotifications.filter {
  it.id == ID && it.tag?.startsWith(TAG) == true && it.isOngoing
}

/** Only locally started runs may be updated. A delayed message cannot recreate a dismissed run. */
private object AgentRuns {
  @Synchronized
  fun start(context: Context, url: String, startedAtSeconds: Long): String? {
    val manager = context.manager()
    if (!manager.areNotificationsEnabled()) return null
    val builder = if (Build.VERSION.SDK_INT >= 26) {
      manager.createNotificationChannel(NotificationChannel(CHANNEL, "Agent runs", NotificationManager.IMPORTANCE_LOW))
      if (manager.getNotificationChannel(CHANNEL)?.importance == NotificationManager.IMPORTANCE_NONE) return null
      Notification.Builder(context, CHANNEL).setTimeoutAfter(8 * 60 * 60 * 1000L)
    } else {
      @Suppress("DEPRECATION")
      Notification.Builder(context).setPriority(Notification.PRIORITY_LOW)
    }
    val runId = UUID.randomUUID().toString().replace("-", "")
    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).setPackage(context.packageName)
    val notification = builder
      .setContentIntent(PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE))
      .setSmallIcon(android.R.drawable.stat_notify_sync)
      .setVisibility(Notification.VISIBILITY_PRIVATE)
      .setContentTitle("Agent running")
      .setOnlyAlertOnce(true)
      .setOngoing(true)
      .setWhen(startedAtSeconds * 1000)
      .setUsesChronometer(true)
      .setProgress(0, 0, true)
      .build()
    manager.notify(TAG + runId, ID, notification)
    return runId
  }

  @Synchronized
  fun update(context: Context, runId: String, status: String, sequence: Long? = null) {
    val manager = context.manager()
    val tag = TAG + runId
    if (status == "dismiss" && sequence == null) {
      manager.cancel(tag, ID)
      return
    }
    val title = when (status) {
      "running" -> "Agent running"
      "needs_action" -> "Input needed"
      "completed" -> "Run finished"
      "failed" -> "Run failed"
      else -> return
    }
    val current = manager.runs().find { it.tag == tag }?.notification ?: return
    if (sequence != null && sequence <= current.extras.getLong(SEQUENCE, -1L)) return
    val ended = status == "completed" || status == "failed"
    val builder = Notification.Builder.recoverBuilder(context, current)
      .setContentTitle(title)
      .setProgress(0, 0, status == "running")
      .setUsesChronometer(!ended)
      .setOngoing(!ended)
      .setAutoCancel(ended)
    if (sequence != null) builder.addExtras(Bundle().apply { putLong(SEQUENCE, sequence) })
    if (ended && Build.VERSION.SDK_INT >= 26) builder.setTimeoutAfter(900_000L)
    manager.notify(tag, ID, builder.build())
  }
}

/** Exposes only local notification IDs to the activity tracker. */
class AgentRunModule : Module() {
  private fun context() = checkNotNull(appContext.reactContext)

  override fun definition() = ModuleDefinition {
    Name("AgentRunNotifications")
    Function("start") { url: String, startedAtSeconds: Long ->
      AgentRuns.start(context(), url, startedAtSeconds)
    }
    Function("activeIds") {
      context().manager().runs().mapNotNull { it.tag?.removePrefix(TAG) }
    }
    AsyncFunction("update") { runId: String, status: String ->
      AgentRuns.update(context(), runId, status)
    }
  }
}

/** Forward ordinary alerts and token changes through Expo's normal Firebase delegate. */
class AgentRunMessagingService : ExpoFirebaseMessagingService() {
  override fun onMessageReceived(remoteMessage: RemoteMessage) {
    val data = remoteMessage.data
    val id = data["agentRunId"] ?: return super.onMessageReceived(remoteMessage)
    if (!id.matches(Regex("[0-9a-f]{32}"))) return
    val sequence = data["sequence"]?.toLongOrNull() ?: return
    val status = data["status"] ?: return
    try {
      AgentRuns.update(this, id, status, sequence)
    } catch (_: SecurityException) {
      // Notification permission can be revoked while a message is in flight.
    }
  }
}
