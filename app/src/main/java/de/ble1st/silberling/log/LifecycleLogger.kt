package de.ble1st.silberling.log

import android.app.Activity
import android.app.Application
import android.os.Bundle

/** Logs every Activity lifecycle step and syncs the log to storage whenever the app leaves the screen. */
object LifecycleLogger : Application.ActivityLifecycleCallbacks {
    private const val TAG = "lifecycle"

    private fun name(activity: Activity) = "${activity.localClassName}@${Integer.toHexString(System.identityHashCode(activity))}"

    override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) =
        SLog.d(TAG, "${name(activity)} onCreate (wiederhergestellt=${savedInstanceState != null}, intent=${activity.intent?.action})")

    override fun onActivityStarted(activity: Activity) = SLog.d(TAG, "${name(activity)} onStart")

    override fun onActivityResumed(activity: Activity) = SLog.d(TAG, "${name(activity)} onResume")

    override fun onActivityPaused(activity: Activity) = SLog.d(TAG, "${name(activity)} onPause")

    override fun onActivityStopped(activity: Activity) {
        SLog.d(TAG, "${name(activity)} onStop (changingConfigurations=${activity.isChangingConfigurations})")
        LogSystem.flush()
    }

    override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = SLog.t(TAG, "${name(activity)} onSaveInstanceState")

    override fun onActivityDestroyed(activity: Activity) =
        SLog.d(TAG, "${name(activity)} onDestroy (finishing=${activity.isFinishing})")
}
