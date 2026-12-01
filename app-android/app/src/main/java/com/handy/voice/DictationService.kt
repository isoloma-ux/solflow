package com.handy.voice

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.PixelFormat
import android.graphics.Point
import android.view.WindowInsets
import android.content.res.Configuration
import android.os.Build
import android.os.IBinder
import android.provider.Settings
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Плавающая кнопка диктовки поверх других приложений.
 *
 * Живёт в foreground-сервисе: без него Android оборвёт доступ к микрофону,
 * как только пользователь уйдёт из приложения, а вся смысловая нагрузка тут
 * именно в работе поверх чужих экранов.
 */
class DictationService : Service() {

    private lateinit var windows: WindowManager
    private lateinit var bubble: BubbleView
    private lateinit var params: WindowManager.LayoutParams

    private var snoozeZone: View? = null
    private var snoozedUntil = 0L
    private var keyboardShown = false
    private var lastDegraded: Boolean? = null

    private var recorder = AudioRecorder()
    private var liveDictation: LiveDictation? = null
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var levelJob: Job? = null
    private var keyboardJob: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        windows = getSystemService(WINDOW_SERVICE) as WindowManager
        startForeground(NOTIFICATION_ID, notification())
        addBubble()

        // Кнопка приходит вместе с клавиатурой — как в Wispr Flow.
        watchKeyboard()
        updateVisibility()
        running = true
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        return START_STICKY
    }

    override fun onDestroy() {
        running = false
        keyboardJob?.cancel()
        levelJob?.cancel()
        liveDictation?.cancel()
        if (recorder.isRecording) {
            recorder.stop()
            AudioSession.unmute(this)
        }
        runCatching { windows.removeView(bubble) }
        hideSnoozeZone()
        scope.cancel()
        super.onDestroy()
    }

    // --- оверлей ---------------------------------------------------------

    private fun addBubble() {
        bubble = BubbleView(this)
        val size = dp(56)
        params = WindowManager.LayoutParams(
            size, size,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.LEFT
            x = resources.displayMetrics.widthPixels - size - dp(16)
            y = resources.displayMetrics.heightPixels / 2
        }
        laidOutX = params.x
        laidOutY = params.y
        bubble.setOnTouchListener(DragHandler())
        windows.addView(bubble, params)
        bubble.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> constrainBubble() }
        bubble.post { constrainBubble() }
    }

    /**
     * Три жеста на одной кнопке:
     *   короткий тап   — включить запись, следующий тап выключает;
     *   удержание      — пишем, пока палец на кнопке, отпустил — отправили;
     *   перетаскивание — двигаем кнопку, сброс вниз откладывает её.
     */
    private inner class DragHandler : View.OnTouchListener {
        private var downX = 0f
        private var downY = 0f
        private var startX = 0
        private var startY = 0
        private var dragging = false
        private var holdMode = false

        private val startHold = Runnable {
            if (!dragging && !recorder.isRecording) {
                holdMode = true
                beginRecording()
            }
        }

        override fun onTouch(v: View, e: MotionEvent): Boolean {
            when (e.action) {
                MotionEvent.ACTION_DOWN -> {
                    downX = e.rawX; downY = e.rawY
                    startX = params.x; startY = params.y
                    dragging = false
                    holdMode = false
                    v.postDelayed(startHold, HOLD_MS)
                }

                MotionEvent.ACTION_MOVE -> {
                    // На удержании кнопку не двигаем: палец там держат ради
                    // записи, а мелкое дрожание не должно её растаскивать.
                    if (holdMode) return true

                    val dx = e.rawX - downX
                    val dy = e.rawY - downY
                    if (!dragging && (abs(dx) > touchSlop || abs(dy) > touchSlop)) {
                        dragging = true
                        v.removeCallbacks(startHold)
                        showSnoozeZone()
                    }
                    if (dragging) {
                        params.x = startX + dx.roundToInt()
                        params.y = startY + dy.roundToInt()
                        constrainBubble()
                    }
                }

                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    v.removeCallbacks(startHold)
                    when {
                        dragging -> {
                            val droppedInZone =
                                e.rawY > resources.displayMetrics.heightPixels - dp(120)
                            hideSnoozeZone()
                            if (droppedInZone) snooze() else snapToEdge()
                        }

                        holdMode -> {
                            holdMode = false
                            finishRecording()
                        }

                        else -> {
                            v.performClick()
                            toggle()
                        }
                    }
                }
            }
            return true
        }
    }

    /** Overlay x/y are relative to the system's usable parent frame, not the physical display. */
    @Suppress("DEPRECATION")
    private fun constrainBubble(snap: Boolean = false) {
        if (!bubble.isAttachedToWindow || bubble.width == 0) return
        val available = Point()
        if (Build.VERSION.SDK_INT >= 30) {
            val metrics = windows.currentWindowMetrics
            val safe = metrics.windowInsets.getInsetsIgnoringVisibility(
                WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
            available.set(metrics.bounds.width() - safe.left - safe.right,
                metrics.bounds.height() - safe.top - safe.bottom)
        } else {
            windows.defaultDisplay.getSize(available)
        }
        val gap = dp(16) + ScreenInsets.extra(bubble)
        val right = (available.x - bubble.width - gap).coerceAtLeast(gap)
        val bottom = (available.y - bubble.height - dp(8)).coerceAtLeast(dp(8))
        params.x = if (snap) {
            if (params.x < (gap + right) / 2) gap else right
        } else params.x.coerceIn(gap, right)
        params.y = params.y.coerceIn(dp(8), bottom)
        if (params.x != laidOutX || params.y != laidOutY) {
            runCatching { windows.updateViewLayout(bubble, params) }.onSuccess {
                laidOutX = params.x
                laidOutY = params.y
            }
        }
    }

    private var laidOutX = 0
    private var laidOutY = 0

    private fun snapToEdge() = constrainBubble(snap = AppPrefs.snapToEdge(this))

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        bubble.post { snapToEdge() }
    }

    private fun showSnoozeZone() {
        if (snoozeZone != null) return
        val label = TextView(this).apply {
            text = getString(R.string.snooze_hint)
            setTextColor(getColor(R.color.fog))
            textSize = 14f
            typeface = resources.getFont(R.font.inter_medium)
            gravity = Gravity.CENTER
            setBackgroundResource(R.drawable.bg_snooze)
        }
        val holder = FrameLayout(this).apply {
            addView(label, FrameLayout.LayoutParams(dp(240), dp(52), Gravity.CENTER))
        }
        val zoneParams = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT, dp(120),
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE,
            PixelFormat.TRANSLUCENT,
        ).apply { gravity = Gravity.BOTTOM }
        runCatching { windows.addView(holder, zoneParams) }
        snoozeZone = holder
    }

    private fun hideSnoozeZone() {
        snoozeZone?.let { runCatching { windows.removeView(it) } }
        snoozeZone = null
    }

    private fun snooze() {
        snoozedUntil = System.currentTimeMillis() + SNOOZE_MINUTES * 60_000L
        updateVisibility()
        toast(getString(R.string.snoozed, SNOOZE_MINUTES))
        scope.launch {
            delay(SNOOZE_MINUTES * 60_000L)
            snoozedUntil = 0L
            updateVisibility()
        }
    }

    /**
     * Кнопка видна, пока на экране клавиатура. Два исключения: во время
     * записи и распознавания она остаётся на месте (клавиатура часто
     * закрывается по ходу диктовки), а без службы спецвозможностей список
     * окон недоступен — тогда показываем всегда, иначе кнопка не появится
     * вовсе.
     */
    private fun updateVisibility() {
        val snoozing = System.currentTimeMillis() < snoozedUntil
        val busy = recorder.isRecording || bubble.state != BubbleView.State.IDLE
        val canSeeKeyboard = HandyAccessibilityService.isConnected
        val show = !snoozing && (busy || !canSeeKeyboard || keyboardShown)
        bubble.visibility = if (show) View.VISIBLE else View.GONE
    }

    /**
     * Раз в 300 мс спрашиваем систему, показана ли клавиатура.
     *
     * Опрос, а не подписка на события: события об изменении окон система
     * доставляет не всегда, из-за чего кнопка не появлялась в чужих
     * приложениях. Проверка дешёвая — чтение списка окон.
     */
    private fun watchKeyboard() {
        keyboardJob?.cancel()
        keyboardJob = scope.launch {
            while (true) {
                constrainBubble()
                val service = HandyAccessibilityService.instance

                // Спецвозможности могут отключиться на ходу — Android делает
                // это при каждом обновлении приложения. Уведомление должно
                // честно показывать, что кнопка работает в урезанном режиме.
                val degraded = service == null
                if (degraded != lastDegraded) {
                    val wasWorking = lastDegraded == false
                    lastDegraded = degraded
                    getSystemService(NotificationManager::class.java)
                        .notify(NOTIFICATION_ID, notification(degraded))
                    // Права отваливаются сами: система выгружает приложение,
                    // и служба гаснет. Пользователь узнавал об этом только
                    // когда текст уходил в буфер — поэтому говорим сразу.
                    if (degraded && wasWorking) warnAccessibilityLost()
                    updateVisibility()
                }

                val (shown, top) = service?.keyboardState() ?: (false to 0)
                if (shown != keyboardShown) {
                    keyboardShown = shown
                    if (shown) placeAboveKeyboard(top)
                    updateVisibility()
                }
                delay(KEYBOARD_POLL_MS)
            }
        }
    }

    /** Поднимает кнопку над клавиатурой, если та её накрыла. */
    private fun placeAboveKeyboard(keyboardTop: Int) {
        if (keyboardTop <= 0) return
        val highest = dp(80)
        val limit = keyboardTop - dp(56) - dp(12)
        if (params.y > limit) {
            params.y = limit.coerceAtLeast(highest)
            constrainBubble()
        }
    }

    // --- диктовка --------------------------------------------------------

    private fun toggle() {
        if (bubble.state == BubbleView.State.PROCESSING) return
        if (recorder.isRecording) finishRecording() else beginRecording()
    }

    private fun beginRecording() {
        // Режим микрофона и выбранное устройство могли поменяться в
        // настройках, пока сервис жил.
        recorder = AudioRecorder(AppPrefs.roomMode(this), MicDevices.preferred(this))
        val live = LiveDictation.start(this, scope)
        if (!recorder.start(live?.let { it::accept })) {
            live?.cancel()
            toast(getString(R.string.mic_failed))
            return
        }
        liveDictation = live
        AudioSession.playStart(this)
        AudioSession.mute(this)
        bubble.state = BubbleView.State.RECORDING
        updateVisibility()
        levelJob = scope.launch {
            while (recorder.isRecording) {
                bubble.level = recorder.level
                delay(40)
            }
        }
    }

    private fun finishRecording() {
        val pcm = recorder.stop()
        val live = liveDictation
        liveDictation = null
        AudioSession.unmute(this)
        levelJob?.cancel()
        bubble.state = BubbleView.State.PROCESSING

        val seconds = pcm.size.toFloat() / AudioRecorder.SAMPLE_RATE
        if (seconds < 0.3f) {
            live?.cancel()
            bubble.state = BubbleView.State.IDLE
            updateVisibility()
            return
        }

        scope.launch {
            val recognized = try {
                LiveDictation.recognize(this@DictationService, pcm, live)
            } finally {
                bubble.state = BubbleView.State.IDLE
                updateVisibility()
            }

            if (recognized.fellBack) toast(getString(R.string.gigaam_v4_fallback))
            val text = recognized.text
            if (text.isBlank()) {
                toast(getString(if (recognized.modelReady) R.string.nothing_heard else R.string.no_model))
                return@launch
            }

            TranscriptStore.add(this@DictationService, text, seconds, pcm)
            deliver(text)
        }
    }

    /** Пишем прямо в поле ввода, а если его нет — кладём в буфер обмена. */
    private fun deliver(text: String) {
        if (text.isBlank()) return
        // Only the insertion payload gets a separator; history is saved above.
        val insertion = if (text.last().isWhitespace()) text else "$text "
        val service = HandyAccessibilityService.instance
        if (service != null && service.insert(insertion)) return

        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("transcript", insertion))
        // Причины две, и они требуют разных действий от пользователя, поэтому
        // сообщения разные: одно про выключенное разрешение, другое про
        // отсутствие поля в фокусе.
        toast(
            getString(
                if (service == null) R.string.copied_no_accessibility
                else R.string.copied_no_field
            )
        )
    }

    // --- служебное -------------------------------------------------------

    private fun notification(degraded: Boolean = !HandyAccessibilityService.isConnected): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            manager.createNotificationChannel(
                NotificationChannel(
                    CHANNEL, getString(R.string.channel_name),
                    NotificationManager.IMPORTANCE_LOW,
                )
            )
        }
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val stop = PendingIntent.getService(
            this, 1, Intent(this, DictationService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, CHANNEL)
            .setContentTitle(getString(R.string.bubble_running))
            .setContentText(
                getString(
                    if (degraded) R.string.bubble_running_degraded
                    else R.string.bubble_running_hint
                )
            )
            .setSmallIcon(R.drawable.ic_notification)
            .setContentIntent(open)
            .addAction(
                Notification.Action.Builder(null, getString(R.string.turn_off), stop).build()
            )
            .setOngoing(true)
            .build()
    }

    /** Отдельное уведомление, ведущее прямо в настройки спецвозможностей. */
    private fun warnAccessibilityLost() {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(
                CHANNEL_ALERT,
                getString(R.string.accessibility_lost),
                NotificationManager.IMPORTANCE_HIGH,
            )
        )
        val open = PendingIntent.getActivity(
            this, 2,
            Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE,
        )
        manager.notify(
            ALERT_ID,
            Notification.Builder(this, CHANNEL_ALERT)
                .setContentTitle(getString(R.string.accessibility_lost))
                .setContentText(getString(R.string.accessibility_lost_hint))
                .setSmallIcon(R.drawable.ic_notification)
                .setContentIntent(open)
                .setAutoCancel(true)
                .build(),
        )
    }

    private fun toast(text: String) = Toast.makeText(this, text, Toast.LENGTH_SHORT).show()

    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()

    private val touchSlop by lazy {
        android.view.ViewConfiguration.get(this).scaledTouchSlop.toFloat()
    }

    companion object {
        private const val CHANNEL = "dictation"
        private const val CHANNEL_ALERT = "accessibility"
        private const val NOTIFICATION_ID = 1
        private const val ALERT_ID = 2
        private const val SNOOZE_MINUTES = 10

        /** Чуть меньше системного long press: диктовку хочется начинать сразу. */
        private const val HOLD_MS = 320L

        /** Достаточно часто, чтобы кнопка появлялась вместе с клавиатурой. */
        private const val KEYBOARD_POLL_MS = 300L
        const val ACTION_STOP = "com.handy.voice.STOP"

        @Volatile
        var running = false
            private set

        fun canDrawOverlay(context: Context): Boolean = Settings.canDrawOverlays(context)

        fun start(context: Context) {
            AppPrefs.setBubbleEnabled(context, true)
            context.startForegroundService(Intent(context, DictationService::class.java))
        }

        fun stop(context: Context) {
            AppPrefs.setBubbleEnabled(context, false)
            context.startService(
                Intent(context, DictationService::class.java).setAction(ACTION_STOP)
            )
        }
    }
}
