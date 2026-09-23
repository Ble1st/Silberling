package de.ble1st.silberling.usb

import android.content.Context
import de.ble1st.silberling.log.SLog
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.text.SimpleDateFormat
import java.util.Locale

/**
 * Phase 6.2 — watches the power situation while a drive is attached.
 *
 * The drive is bus-powered off the phone's only USB port. When it browns out it does not report
 * an error: it simply vanishes from the bus, and every command afterwards fails with ENODEV —
 * exactly like a yanked cable. The two are told apart by what the battery was doing just before,
 * which is why the last [RING] samples are kept: on a disconnect they go into the log and produce
 * a verdict the user can act on ("powered hub needed") instead of a bare "drive gone".
 *
 * Sampling is cheap (two BatteryManager properties plus the sticky battery intent), so it runs
 * every [BUSY_INTERVAL_MS] while the drive is working and every [IDLE_INTERVAL_MS] otherwise.
 */
object PowerWatch {
    private const val TAG = "power"
    private const val RING = 90
    private const val IDLE_INTERVAL_MS = 15_000L
    private const val BUSY_INTERVAL_MS = 2_000L
    /** Reports this close together describe one and the same disconnect. */
    private const val DOUBLE_REPORT_MS = 5_000L

    /** What the drive is doing right now; [PowerProbe] stamps it onto every sample. */
    @Volatile
    var load: String = "Ruhe"
        private set

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var job: Job? = null
    private val samples = ArrayDeque<PowerSample>(RING)
    private var disconnects = 0
    private var suspectedBrownouts = 0
    private var lastVerdictAtMs = 0L
    private var lastVerdict: String? = null

    /** Set by [DriveManager] around everything that makes the drive work. */
    @Synchronized
    fun busy(what: String) {
        if (load != what) {
            SLog.d(TAG, "Last: „$load“ → „$what“")
            load = what
        }
    }

    fun idle() = busy("Ruhe")

    @Synchronized
    fun start(context: Context, why: String) {
        if (job?.isActive == true) return
        SLog.i(TAG, "Stromüberwachung startet ($why): Ruhe alle ${IDLE_INTERVAL_MS / 1000} s, unter Last alle ${BUSY_INTERVAL_MS / 1000} s, Ring $RING Messwerte")
        job = scope.launch {
            while (isActive) {
                take(context)
                delay(if (load != "Ruhe") BUSY_INTERVAL_MS else IDLE_INTERVAL_MS)
            }
        }
    }

    @Synchronized
    fun stop(why: String) {
        if (job == null) return
        SLog.i(TAG, "Stromüberwachung endet ($why), ${samples.size} Messwerte im Ring")
        job?.cancel()
        job = null
        load = "Ruhe"
    }

    @Synchronized
    private fun take(context: Context): PowerSample {
        val s = runCatching { PowerProbe.sample(context, load) }
            .onFailure { SLog.w(TAG, "Messung fehlgeschlagen: ${it.message}") }
            .getOrNull() ?: return PowerSample(System.currentTimeMillis(), -1, 0, 0, -1, null, "?", load)
        if (samples.size >= RING) samples.removeFirst()
        samples.addLast(s)
        SLog.t(TAG, "Messwert: ${s.line()}")
        return s
    }

    /**
     * A disconnect happened. Writes the ring to the log and returns a hint for the UI, or null
     * when nothing points at the power supply.
     *
     * The verdict is deliberately cautious: it only accuses the power supply when the drive was
     * actually working (a brownout needs a load) and the phone was running off its battery. A
     * disconnect while the drive sat idle reads much more like a cable that was pulled.
     */
    @Synchronized
    fun onDisconnect(context: Context, what: String): String? {
        // One brownout produces two reports: the failing command and the detach broadcast. The
        // second one must not double-count, and it must not lose the first one's verdict either.
        val sinceLast = System.currentTimeMillis() - lastVerdictAtMs
        if (sinceLast < DOUBLE_REPORT_MS) {
            SLog.i(TAG, "Trennung „$what“ gehört zur vorigen Meldung (vor $sinceLast ms) – nicht erneut ausgewertet")
            return lastVerdict
        }
        disconnects++
        val loadAtEnd = load
        val last = take(context)
        SLog.w(TAG, "=== Stromverlauf vor dem Trennen ($what, Last „$loadAtEnd“, Trennung $disconnects in dieser Sitzung) ===")
        if (samples.isEmpty()) {
            SLog.w(TAG, "Keine Messwerte aufgezeichnet")
        }
        val time = SimpleDateFormat("HH:mm:ss", Locale.GERMANY)
        samples.forEach { SLog.w(TAG, "  ${time.format(it.atMs)}  ${it.line()}") }

        val underLoad = loadAtEnd != "Ruhe"
        val onBattery = last.plugged == "Akku"
        val peak = samples.filter { it.load != "Ruhe" }.maxOfOrNull { it.drain } ?: 0
        val resting = samples.filter { it.load == "Ruhe" }.minOfOrNull { it.drain } ?: 0
        SLog.w(TAG, "Auswertung: Last „$loadAtEnd“, Quelle ${last.plugged}, Spitzen-Entladestrom unter Last $peak, in Ruhe $resting (Rohwerte, Einheit herstellerabhängig)")

        lastVerdictAtMs = System.currentTimeMillis()
        if (!underLoad) {
            SLog.i(TAG, "Kein Stromverdacht: das Laufwerk hatte nichts zu tun – sieht nach abgezogenem Kabel aus")
            lastVerdict = null
            return null
        }
        if (!onBattery && last.plugged != "?") {
            // The phone was being charged: the hub hangs on its power supply, which feeds the
            // drive too. On 2026-09-23 exactly this was flagged as a brownout, while the readings
            // were flat and the drive had been pulled by hand (logs/device-20260923b).
            SLog.i(TAG, "Kein Stromverdacht: das Telefon wurde über ${last.plugged} geladen, der Hub hing also am Netzteil – eher abgezogen oder vom Laufwerk selbst zurückgesetzt")
            lastVerdict = null
            return null
        }
        suspectedBrownouts++
        val hint = buildString {
            append("Das Laufwerk verschwand während „$loadAtEnd“ vom USB-Bus. ")
            append(
                if (onBattery) "Das Telefon lief dabei auf Akku – am wahrscheinlichsten reicht der Strom nicht."
                else "Stromquelle: ${last.plugged}.",
            )
            if (suspectedBrownouts >= 2) append(" Das ist schon das $suspectedBrownouts. Mal: bitte einen USB-Hub mit eigenem Netzteil verwenden.")
            else append(" Wenn das öfter passiert: USB-Hub mit eigenem Netzteil verwenden.")
        }
        SLog.w(TAG, "Verdacht auf Strommangel ($suspectedBrownouts. Mal): $hint")
        lastVerdict = hint
        return hint
    }

    /**
     * KONZEPT-BRENNEN §4.5, the positive check for external power: the phone is plugged in (the
     * powered hub feeds back) or at least not discharging. Takes a fresh sample, also into the
     * ring, and logs the verdict with the reading behind it.
     */
    fun checkExternalSupply(context: Context, moment: String): PowerCheck {
        val s = take(context)
        val plugged = s.plugged != "Akku" && s.plugged != "?"
        val notDischarging = s.currentNow >= 0
        val external = plugged || notDischarging
        // Say which of the two criteria carried the verdict – a phone at 100 % on a powered hub
        // is "plugged" but still shows a small negative current (it has stopped charging).
        val verdict = when {
            plugged && notDischarging -> "Quelle ${s.plugged}, CURRENT_NOW ${s.currentNow} (lädt) → externe Versorgung bestätigt"
            plugged -> "Quelle ${s.plugged} (Handy hängt am Strom), CURRENT_NOW ${s.currentNow} bei Akku ${s.level} % → externe Versorgung bestätigt"
            notDischarging -> "Quelle ${s.plugged}, aber CURRENT_NOW ${s.currentNow} ≥ 0 → externe Versorgung bestätigt"
            else -> "Quelle Akku, Entladung CURRENT_NOW ${s.currentNow} → externe Versorgung nicht nachgewiesen"
        }
        if (external) SLog.i(TAG, "Stromprüfung ($moment): $verdict") else SLog.w(TAG, "Stromprüfung ($moment): $verdict")
        return PowerCheck(external, s.line())
    }

    /** True once the same session lost the drive under load more than once. */
    @Synchronized
    fun repeatedBrownouts(): Boolean = suspectedBrownouts >= 2
}
