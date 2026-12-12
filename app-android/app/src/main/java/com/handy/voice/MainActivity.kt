package com.handy.voice

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.MediaPlayer
import android.net.Uri
import android.os.Build
import android.view.Gravity
import android.os.Bundle
import android.text.Editable
import android.text.TextWatcher
import android.os.PowerManager
import android.provider.Settings
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import android.animation.Animator
import android.animation.ValueAnimator
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.animation.DecelerateInterpolator
import android.widget.ImageView
import androidx.activity.addCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.drawerlayout.widget.DrawerLayout
import androidx.recyclerview.widget.RecyclerView
import com.google.android.material.bottomsheet.BottomSheetDialog
import com.google.android.material.snackbar.Snackbar
import androidx.core.content.ContextCompat
import androidx.core.view.GravityCompat
import androidx.core.view.ViewCompat
import androidx.core.widget.TextViewCompat
import androidx.lifecycle.lifecycleScope
import androidx.recyclerview.widget.LinearLayoutManager
import com.google.android.material.button.MaterialButton
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.handy.voice.databinding.ActivityMainBinding
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

class MainActivity : AppCompatActivity() {

    private lateinit var ui: ActivityMainBinding
    private var recorder = AudioRecorder(false)

    private lateinit var models: ModelAdapter
    private lateinit var history: HistoryAdapter
    private lateinit var meetings: MeetingAdapter
    private lateinit var segments: SegmentAdapter

    private var catalog: List<CatalogModel> = emptyList()
    private var languageFilter: String? = null
    private var modelQuery = ""
    private var onlyDownloaded = false
    private var streamingDownload: Job? = null
    private var streamingProgress: Int? = null
    private var stateJob: Job? = null
    private val quantRows = mutableMapOf<String, Pair<TextView, ProgressBar>>()
    private var quantRender: (() -> Unit)? = null
    private var permissionsExpanded = false
    private var page = Page.DICTATION
    private var openMeetingId: Long? = null
    private var micAsked = false
    private var selectionShown = false
    /** null — все встречи, [NO_PROJECT] — те, что вне проектов. */
    private var projectFilter: String? = null

    /** Развёрнутые в шторке проекты (ключ «__all__» — «Все записи»). */
    private val openDrawerProjects = mutableSetOf<String>()


    private var meetingQuery = ""
    private val selection = mutableSetOf<Long>()

    /** Реплики открытой встречи и места, где нашлось искомое слово. */
    private var detailSegments: List<MeetingSegment> = emptyList()
    private var findMatches: List<Int> = emptyList()
    private var findIndex = -1

    /** Что подставить в поиск и куда прокрутить сразу после открытия. */
    private var pendingFind: String? = null
    private var pendingIndex: Int? = null
    private var player: MediaPlayer? = null
    private var meetingPlayingId: Long? = null
    private var meetingPlayerReady = false
    private var meetingPlaybackJob: kotlinx.coroutines.Job? = null
    private var meetingSpeed = 1f
    private var nextReviewIndex = -1

    /** Что уже показано в таймлайне — чтобы не перечитывать JSON зря. */
    private var shownTranscript: Pair<Long, String>? = null

    /** Что уже отдано списку встреч — чтобы не пересобирать его зря. */
    private var shownMeetingList: String? = null

    private enum class Page { DICTATION, MEETINGS, HISTORY, MODELS }

    private companion object {
        const val NO_PROJECT = "__none__"
        const val ALL_PROJECTS = "__all__"
        const val NEW_PROJECT = "__new__"
        const val RENAME_PROJECT = "__rename__"
        const val DELETE_PROJECT = "__delete__"
        const val STATE_POLL_MS = 600L

        /** До скольких реплик переход к совпадению едет прокруткой. */
        const val NEAR_JUMP = 20
        const val WAVE_TICK_MS = 80L
    }

    private val askMic = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        renderPermissions()
        prepareEngine()
    }
    private val askNotifications =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { renderPermissions() }
    /**
     * Видео берём наравне со звуком: внутри mp4 или mkv лежит обычная
     * звуковая дорожка, а [AudioImport] и так выбирает из файла именно её.
     */
    private var pendingImportProject: String? = null
    private val pickAudio =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) MeetingService.import(this, uri, pendingImportProject)
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ui = ActivityMainBinding.inflate(layoutInflater)
        setContentView(ui.root)

        ScreenInsets.install(this, ui.root) { safe ->
            ScreenInsets.pad(ui.content, safe, column = !resources.getBoolean(R.bool.wide_layout))
            ScreenInsets.pad(ui.drawerPanel, safe, edge = 24, column = false, top = 0)
        }
        for (tab in listOf(ui.navDictation, ui.navMeetings, ui.navHistory, ui.navModels)) {
            (tab.parent as View).addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> sizeTabs() }
        }

        ModelStore.migrateLegacyLayout(this)
        catalog = Catalog.models(this)

        setupDictation()
        setupMeetings()
        setupModels()
        setupHistory()

        for (menu in listOf(
            ui.pageDictation.menuDictation, ui.pageMeetings.menuMeetings,
            ui.pageHistory.menuHistory, ui.pageModels.menuModels,
        )) {
            menu.setOnClickListener { ui.drawer.openDrawer(GravityCompat.START) }
        }
        ui.drawer.addDrawerListener(object : DrawerLayout.SimpleDrawerListener() {
            // Проекты могли поменяться на вкладке встреч — шторка каждый раз
            // собирается заново, список короткий.
            override fun onDrawerOpened(drawerView: View) = renderDrawer()
        })
        renderDrawer()

        for ((tab, icon) in listOf(ui.navDictation to R.drawable.ic_sf_mic, ui.navMeetings to R.drawable.ic_sf_library,
            ui.navHistory to R.drawable.ic_sf_history, ui.navModels to R.drawable.ic_sf_model)) {
            tab.setCompoundDrawablesRelativeWithIntrinsicBounds(0, icon, 0, 0)
            tab.compoundDrawablePadding = (4 * resources.displayMetrics.density).toInt()
        }
        ui.navDictation.setOnClickListener { show(Page.DICTATION) }
        ui.navMeetings.setOnClickListener { show(Page.MEETINGS) }
        ui.navHistory.setOnClickListener { show(Page.HISTORY) }
        ui.navModels.setOnClickListener { show(Page.MODELS) }
        show(Page.DICTATION)

        // Свайп по контенту листает вкладки, как их тап внизу. Внутри
        // открытой встречи свайп вправо ведёт назад к списку — это тот же
        // «шаг назад», что и кнопка.
        ui.pages.onSwipe = { forward ->
            if (page == Page.MEETINGS && openMeetingId != null) {
                if (!forward) {
                    stopPlayback()
            openMeetingId = null
                    renderMeetings()
                }
            } else {
                val target = page.ordinal + if (forward) 1 else -1
                Page.entries.getOrNull(target)?.let { show(it) }
            }
        }

        ui.content.post { sizeTabs() }

        // Системный «назад» (жест или стрелка) идёт по тем же ступеням, что
        // и кнопки в приложении: деталь встречи → список → вкладка диктовки,
        // и только с неё сворачивает приложение.
        onBackPressedDispatcher.addCallback(this) {
            when {
                ui.drawer.isDrawerOpen(GravityCompat.START) ->
                    ui.drawer.closeDrawer(GravityCompat.START)
                page == Page.MEETINGS && selection.isNotEmpty() -> clearSelection()
                page == Page.MEETINGS && openMeetingId != null &&
                    ui.pageMeetings.meetingTranscriptSheet.visibility == View.VISIBLE ->
                    hideTranscriptSheet()
                page == Page.MEETINGS && openMeetingId != null -> {
                    stopPlayback()
            openMeetingId = null
                    renderMeetings()
                }
                page != Page.DICTATION -> show(Page.DICTATION)
                else -> moveTaskToBack(true)
            }
        }

        handleShared(intent)

        // Вводный экран идёт первым: просить микрофон раньше, чем человек
        // понял, зачем приложение, — верный способ получить отказ.
        if (!AppPrefs.introShown(this)) {
            // Свежая установка: вводного экрана достаточно, «Что нового»
            // человеку без «старого» показывать не с чего.
            AppPrefs.setLastSeenVersion(this, BuildConfig.VERSION_CODE)
            startActivity(Intent(this, IntroActivity::class.java))
        } else {
            val lastSeen = AppPrefs.lastSeenVersion(this)
            if (lastSeen < BuildConfig.VERSION_CODE) {
                AppPrefs.setLastSeenVersion(this, BuildConfig.VERSION_CODE)
                showWhatsNew(lastSeen)
            }
            if (!hasMic()) {
                micAsked = true
                askMic.launch(Manifest.permission.RECORD_AUDIO)
            }
        }
    }

    /**
     * Один раз после обновления: что изменилось. Перепрыгнувшим через
     * версию показываются и пропущенные разделы — историю ведет список
     * ниже, новые версии дописываются в его начало.
     */
    private fun showWhatsNew(lastSeenCode: Int) {
        val history = listOf(
            Triple(53, "1.3.1", R.string.whatsnew_body_131),
            Triple(52, "1.3.0", R.string.whatsnew_body_130),
            Triple(51, "1.2.1", R.string.whatsnew_body_121),
            Triple(50, "1.2.0", R.string.whatsnew_body_120),
            Triple(49, "1.1.1", R.string.whatsnew_body_111),
            Triple(48, "1.1.0", R.string.whatsnew_body_110),
            Triple(46, "1.0.0", R.string.whatsnew_body_100),
            Triple(45, "0.9.9", R.string.whatsnew_body_099),
            Triple(44, "0.9.8", R.string.whatsnew_body_098),
            Triple(43, "0.9.7", R.string.whatsnew_body_097),
            Triple(42, "0.9.6", R.string.whatsnew_body_096),
            Triple(41, "0.9.5", R.string.whatsnew_body_095),
            Triple(40, "0.9.4", R.string.whatsnew_body_094),
            Triple(39, "0.9.3", R.string.whatsnew_body_093),
            Triple(38, "0.9.2", R.string.whatsnew_body_092),
            Triple(37, "0.9.1", R.string.whatsnew_body_091),
            Triple(36, "0.9.0", R.string.whatsnew_body_090),
            Triple(35, "0.8.0", R.string.whatsnew_body_080),
            Triple(34, "0.7.1", R.string.whatsnew_body_071),
            Triple(33, "0.7.0", R.string.whatsnew_body_070),
            Triple(32, "0.6.1", R.string.whatsnew_body_061),
            Triple(31, "0.6.0", R.string.whatsnew_body_060),
            Triple(27, "0.5.0", R.string.whatsnew_body),
            Triple(26, "0.4.0", R.string.whatsnew_body_040),
        )
        val message = buildString {
            for ((code, name, body) in history) {
                if (code <= lastSeenCode && lastSeenCode != 0) continue
                if (isNotEmpty()) {
                    append("\n\n")
                    append(getString(R.string.whatsnew_earlier, name))
                    append("\n\n")
                }
                append(getString(body))
            }
        }
        if (message.isBlank()) return
        MaterialAlertDialogBuilder(this)
            .setTitle(getString(R.string.whatsnew_title, BuildConfig.VERSION_NAME))
            .setMessage(message)
            .setPositiveButton(R.string.whatsnew_ok, null)
            .show()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleShared(intent)
    }

    /**
     * Файл, отданный приложению через «Поделиться» или «Открыть с помощью».
     * На телефоне это главный способ принести запись: видео и аудио лежат в
     * мессенджерах и облаках, а не в папке, которую удобно выбирать руками.
     */
    private fun handleShared(intent: Intent?) {
        // Ссылкой делятся текстом — это отдельный путь, файла тут нет.
        val text = intent?.takeIf { it.action == Intent.ACTION_SEND }
            ?.getStringExtra(Intent.EXTRA_TEXT)?.trim()
        if (!text.isNullOrEmpty()) {
            intent.action = null
            startLink(text)
            return
        }

        val uri = when (intent?.action) {
            Intent.ACTION_SEND -> intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
            Intent.ACTION_VIEW -> intent.data
            else -> null
        } ?: return

        // Разрешение на чтение живёт вместе с этим намерением — забираем
        // ссылку сразу, чтобы повторный вход не начал импорт заново.
        intent?.action = null
        MeetingService.import(this, uri)
        show(Page.MEETINGS)
    }

    /**
     * Крестик очистки в поле поиска: появляется, когда есть что стирать.
     * Рисуется compound-иконкой справа — отдельная кнопка раздувала бы
     * разметку ради одного действия.
     */
    @Suppress("ClickableViewAccessibility")
    private fun clearableSearch(edit: EditText) {
        fun update() {
            val icon = if (edit.text.isNullOrEmpty()) null else getDrawable(R.drawable.ic_clear)
            edit.setCompoundDrawablesRelativeWithIntrinsicBounds(null, null, icon, null)
        }
        update()
        edit.addTextChangedListener(object : TextWatcher {
            override fun afterTextChanged(s: Editable?) = update()
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
        })
        edit.setOnTouchListener { _, event ->
            val icon = edit.compoundDrawablesRelative[2]
            if (event.action == MotionEvent.ACTION_UP && icon != null &&
                event.x >= edit.width - edit.paddingEnd - icon.bounds.width()
            ) {
                edit.setText("")
                true
            } else {
                false
            }
        }
    }

    // --- движение ---------------------------------------------------------

    /** Пользователь мог выключить анимации в системе — уважаем это везде. */
    private fun motionOn() = ValueAnimator.areAnimatorsEnabled()

    private val animBase get() = resources.getInteger(R.integer.anim_base).toLong()

    /**
     * Мягкое появление страницы. [direction] задаёт сторону въезда: +1 —
     * справа (пошли вперёд), -1 — слева (назад), 0 — подъём снизу.
     */
    private fun enterPage(view: View, direction: Int = 0) {
        view.visibility = View.VISIBLE
        if (!motionOn()) return
        val density = resources.displayMetrics.density
        view.alpha = 0f
        if (direction == 0) {
            view.translationY = 10 * density
        } else {
            view.translationX = direction * 28 * density
        }
        view.animate().alpha(1f).translationY(0f).translationX(0f)
            .setDuration(animBase)
            .setInterpolator(DecelerateInterpolator())
            .start()
    }

    /** Каскад строк списка при показе вкладки. */
    private fun stagger(list: RecyclerView) {
        if (motionOn()) list.scheduleLayoutAnimation() else list.layoutAnimation = null
    }

    /**
     * Пульс кольца за кнопкой записи: расходится и тает, пока идёт запись.
     * Движение здесь не украшение — это индикатор «микрофон живой».
     */
    private fun startPulse(view: View): Animator = ValueAnimator.ofFloat(0f, 1f).apply {
        duration = 1400
        repeatCount = ValueAnimator.INFINITE
        addUpdateListener { va ->
            val t = va.animatedFraction
            view.scaleX = 1f + 0.5f * t
            view.scaleY = 1f + 0.5f * t
            view.alpha = (1f - t) * 0.8f
        }
        start()
    }

    private fun stopPulse(animator: Animator?, view: View) {
        animator?.cancel()
        view.alpha = 0f
        view.scaleX = 1f
        view.scaleY = 1f
    }

    private fun haptic(view: View) {
        view.performHapticFeedback(
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                HapticFeedbackConstants.CONFIRM
            } else {
                HapticFeedbackConstants.KEYBOARD_TAP
            }
        )
    }

    override fun onResume() {
        super.onResume()
        ViewCompat.requestApplyInsets(ui.root)
        if (!micAsked && AppPrefs.introShown(this) && !hasMic()) {
            micAsked = true
            askMic.launch(Manifest.permission.RECORD_AUDIO)
        }
        prepareEngine()
        refreshModels()
        refreshHistory()
        watchState()
        // Загрузка живёт в сервисе и идёт даже со свёрнутым приложением —
        // экран просто слушает её и перерисовывается.
        DownloadService.onChange = {
            runOnUiThread {
                renderDownloadSummary()
                refreshModels()
                quantRender?.invoke()
            }
        }
        renderDownloadSummary()
        MeetingService.onChange = {
            runOnUiThread { if (page == Page.MEETINGS) renderMeetings() }
        }
        // Компьютер мог посчитать саммери, пока телефон лежал в кармане, —
        // при открытии заглядываем на Диск (не чаще раза в пару минут).
        SyncManager.onAppOpened(this)
        SyncManager.addListener(syncListener)
        SyncManager.startPolling(this)
        renderSyncState()
        // Диктовка могла продолжаться, пока экран был свёрнут, — вернуть ей
        // пульс и волну.
        if (recorder.isRecording) {
            if (motionOn() && dictationPulse == null) {
                dictationPulse = startPulse(ui.pageDictation.dictationPulse)
            }
            if (dictationWaveJob == null) {
                dictationWaveJob = lifecycleScope.launch {
                    while (true) {
                        ui.pageDictation.dictationWave.push(recorder.level)
                        delay(WAVE_TICK_MS)
                    }
                }
            }
        }
    }

    override fun onPause() {
        SyncManager.removeListener(syncListener)
        SyncManager.stopPolling()
        stopPlayback()
        stateJob?.cancel()
        DownloadService.onChange = null
        MeetingService.onChange = null
        // Волны и пульсы не должны тикать за свёрнутым экраном.
        dictationWaveJob?.cancel()
        dictationWaveJob = null
        dictationPulse?.cancel()
        dictationPulse = null
        meetingWaveJob?.cancel()
        meetingWaveJob = null
        meetingPulse?.cancel()
        meetingPulse = null
        super.onPause()
    }

    override fun onDestroy() {
        liveDictation?.cancel()
        if (recorder.isRecording) {
            recorder.stop()
            AudioSession.unmute(this)
        }
        super.onDestroy()
    }

    /**
     * Пока экран открыт, сверяем показания с реальностью.
     *
     * Разрешения и сервис живут своей жизнью: спецвозможности гаснут при
     * обновлении приложения, сервис может подняться уже после того, как экран
     * отрисовался. Читать состояние один раз при открытии нельзя — экран
     * показывал «Включить» при работающей кнопке и «выдано» у выключенного
     * разрешения.
     */
    private fun watchState() {
        stateJob?.cancel()
        stateJob = lifecycleScope.launch {
            var previous: List<Boolean>? = null
            while (true) {
                val now = listOf(
                    hasMic(),
                    hasOverlay(),
                    HandyAccessibilityService.isGranted(this@MainActivity),
                    hasNotifications(),
                    ignoresBatteryOptimizations(),
                    DictationService.running,
                )
                if (now != previous) {
                    previous = now
                    renderPermissions()
                }
                // Таймер записи и проценты расшифровки живут в сервисе —
                // вкладка встреч просто перерисовывается, пока открыта.
                if (page == Page.MEETINGS) renderMeetings()
                delay(STATE_POLL_MS)
            }
        }
    }

    // --- навигация -------------------------------------------------------

    private fun show(next: Page) {
        val previous = page
        if (previous != next) stopPlayback()
        page = next
        // Открыли встречи — заглянем на Диск, если давно не смотрели: свежее
        // саммери с компьютера должно быть перед глазами без ожидания часа.
        if (next == Page.MEETINGS && previous != next) SyncManager.onAppOpened(this)
        val pages = listOf(
            Page.DICTATION to ui.pageDictation.root,
            Page.MEETINGS to ui.pageMeetings.root,
            Page.HISTORY to ui.pageHistory.root,
            Page.MODELS to ui.pageModels.root,
        )
        // Страница въезжает с той стороны, куда пользователь пошёл по ряду
        // вкладок, — и по тапу, и по свайпу.
        val direction = (next.ordinal - previous.ordinal).coerceIn(-1, 1)
        for ((value, root) in pages) {
            if (value == next) {
                if (root.visibility != View.VISIBLE && previous != next) {
                    enterPage(root, direction)
                } else {
                    root.visibility = View.VISIBLE
                }
            } else {
                root.animate().cancel()
                root.visibility = View.GONE
                root.alpha = 1f
                root.translationY = 0f
                root.translationX = 0f
            }
        }

        for ((tab, value) in listOf(
            ui.navDictation to Page.DICTATION,
            ui.navMeetings to Page.MEETINGS,
            ui.navHistory to Page.HISTORY,
            ui.navModels to Page.MODELS,
        )) {
            val on = value == next
            tab.setTextColor(getColor(if (on) R.color.ink else R.color.fog))
            tab.typeface = resources.getFont(if (on) R.font.inter_medium else R.font.inter_regular)
            // Зелёное подчёркивание активного пункта — тот же приём, что в
            // фильтрах каталога и в меню на сайте.
            tab.setBackgroundResource(if (on) R.drawable.bg_tab_active else 0)
        }
        if (next == Page.HISTORY) {
            refreshHistory()
            stagger(ui.pageHistory.historyList)
        }
        if (next == Page.MEETINGS) {
            renderMeetings()
            if (openMeetingId == null) stagger(ui.pageMeetings.meetingList)
        }
        if (next == Page.MODELS) stagger(ui.pageModels.modelList)
    }

    private fun visibility(shown: Boolean) = if (shown) View.VISIBLE else View.GONE

    /**
     * На крупном системном шрифте названия вкладок не влезают в ячейки —
     * пусть слегка ужимаются, обрезать навигацию нельзя. Предел ширины
     * известен только после раскладки, поэтому зовём и после неё.
     *
     * Проверка ширины обязательна: при смене темы активити пересоздаётся,
     * пока экран закрыт настройками, раскладки ещё нет — и `maxWidth = 0`
     * схлопывал весь ряд вкладок в невидимую полоску.
     */
    private fun sizeTabs() {
        for (tab in listOf(ui.navDictation, ui.navMeetings, ui.navHistory, ui.navModels)) {
            val cell = tab.parent as? View ?: continue
            if (cell.width <= 0) return
            // Слушатель раскладки зовёт нас на каждый проход: без этой
            // проверки maxWidth и авторазмер запрашивали бы раскладку заново
            // прямо во время неё — бесконечный круг и мусор в логах.
            if (tab.maxWidth == cell.width) continue
            tab.maxWidth = cell.width
            TextViewCompat.setAutoSizeTextTypeUniformWithConfiguration(
                tab, 11, 16, 1, android.util.TypedValue.COMPLEX_UNIT_SP
            )
        }
    }

    // --- диктовка --------------------------------------------------------

    private fun setupDictation() {
        ui.pageDictation.record.setOnClickListener { toggleRecording() }
        ui.pageDictation.copy.setOnClickListener {
            copyToClipboard(ui.pageDictation.result.text?.toString().orEmpty())
        }
        ui.pageDictation.bubbleToggle.setOnClickListener { toggleBubble() }
        ui.pageDictation.modelName.setOnClickListener { chooseModel() }
    }

    // --- боковая шторка ---------------------------------------------------

    /**
     * Второй уровень навигации: проекты встреч и разделы приложения.
     *
     * Разделы остались вкладками внизу — на телефоне это норма Material, а
     * бургер вместо них добавил бы тап к каждому переходу и спрятал бы сами
     * разделы. В шторку уходит то, что вкладкой быть не должно: список
     * проектов, настройки и «О проекте».
     */
    /**
     * Подвал бокового меню: активная модель и версия — как в боковой панели
     * на компьютере. Обе строки нажимаются: модель меняется на месте,
     * версия проверяет обновление и предлагает его поставить.
     */
    private fun renderDrawerFoot() {
        val active = ModelStore.activeFilename(this)
        val name = if (usingGigaAmV4()) getString(R.string.gigaam_v4_model_name)
            else active?.let { Catalog.findByFilename(this, it)?.first?.name }
        ui.drawerModel.text = name ?: getString(R.string.model_pick_empty)
        ui.drawerModel.setOnClickListener {
            ui.drawer.closeDrawers()
            chooseModel()
        }

        ui.drawerVersion.text = getString(R.string.about_version, BuildConfig.VERSION_NAME)
        if (!BuildConfig.GIGAAM_V4_PILOT) {
            ui.drawerVersion.setOnClickListener { checkUpdateFromDrawer() }
        }
    }

    /**
     * Проверка обновления из меню. Нашлось — предлагаем поставить прямо
     * отсюда: заходить ради этого в «О проекте» незачем.
     */
    private fun checkUpdateFromDrawer() {
        val version = ui.drawerVersion
        version.setText(R.string.update_checking)
        lifecycleScope.launch {
            val release = withContext(Dispatchers.IO) { AppUpdate.latest() }
            if (release == null || !newerVersion(release.version, BuildConfig.VERSION_NAME)) {
                version.setText(
                    if (release == null) R.string.update_failed else R.string.update_current
                )
                // Через несколько секунд возвращаем обычную подпись: подвал
                // не место для отчётов.
                version.postDelayed({
                    version.text = getString(R.string.about_version, BuildConfig.VERSION_NAME)
                }, 4_000)
                return@launch
            }
            version.text = getString(R.string.update_available, release.version)
            version.setOnClickListener {
                startActivity(Intent(this@MainActivity, AboutActivity::class.java))
            }
        }
    }

    /** Сравнение версий по числам: «0.3.1» новее «0.3.0». */
    private fun newerVersion(latest: String, current: String): Boolean {
        fun parts(v: String) = v.trimStart('v', 'V').split('.')
            .map { it.takeWhile(Char::isDigit).toIntOrNull() ?: 0 }
        val a = parts(latest)
        val b = parts(current)
        for (i in 0 until maxOf(a.size, b.size)) {
            val l = a.getOrElse(i) { 0 }
            val c = b.getOrElse(i) { 0 }
            if (l != c) return l > c
        }
        return false
    }

    /**
     * Шторка в три блока, разделённых волосками: «Все встречи» наверху сама
     * по себе, проекты со своим заголовком и приглушённым «+ Новый проект»,
     * внизу — разделы приложения. Раньше всё сливалось в один столбик, и
     * «Новый проект» читался как ещё один проект.
     */
    private fun renderDrawer() {
        renderDrawerFoot()
        val box = ui.drawerList
        box.removeAllViews()

        val meetings = MeetingStore.all(this)
        drawerTree(ALL_PROJECTS, getString(R.string.project_all), projectFilter == null, meetings) {
            pickProject(null)
        }

        drawerDivider()
        drawerGroup(R.string.drawer_projects)
        drawerTree(
            NO_PROJECT, getString(R.string.project_none), projectFilter == NO_PROJECT,
            meetings.filter { it.project == null },
        ) { pickProject(NO_PROJECT) }
        for (project in MeetingStore.projects(this)) {
            drawerTree(
                project.id, project.name, projectFilter == project.id,
                meetings.filter { it.project == project.id },
                onLongTap = { projectSheet(project) },
            ) { pickProject(project.id) }
        }
        drawerRow(getString(R.string.project_new_title), false, muted = true, iconRes = R.drawable.ic_sf_plus) {
            ui.drawer.closeDrawer(GravityCompat.START)
            askProjectName(null) { name ->
                pickProject(MeetingStore.createProject(this, name).id)
            }
        }

        drawerDivider()
        drawerGroup(R.string.drawer_app)
        drawerRow(syncRowLabel(), false, muted = !SyncManager.connected(this), iconRes = R.drawable.ic_sf_sync) {
            if (SyncManager.connected(this)) {
                ui.drawer.closeDrawer(GravityCompat.START)
                syncByHand()
            } else {
                ui.drawer.closeDrawer(GravityCompat.START)
                startActivity(Intent(this, SettingsActivity::class.java))
            }
        }
        val trashRows = SharedTrash.rows(this)
        val count = trashRows.count { !it.restoring && !it.clearing }
        val trashLine = drawerRow(getString(R.string.shared_trash), false, iconRes = R.drawable.ic_sf_trash) {
            ui.drawer.closeDrawer(GravityCompat.START); showTrash()
        }
        box.removeView(trashLine)
        val trashGroup = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
        trashGroup.addView(trashLine, LinearLayout.LayoutParams(0, (52 * resources.displayMetrics.density).toInt(), 1f))
        if (count > 0) {
            val badge = TextView(this).apply {
                text = count.toString(); textSize = 12f; gravity = Gravity.CENTER
                setTextColor(getColor(R.color.ink)); typeface = resources.getFont(R.font.inter_medium)
                background = android.graphics.drawable.GradientDrawable().apply { cornerRadius = 40f; setColor(getColor(R.color.graphite_2)) }
                setPadding(12, 4, 12, 4)
            }
            trashGroup.addView(badge)
        }
        val clear = android.widget.ImageButton(this).apply {
            setImageResource(R.drawable.ic_sf_clear); imageTintList = android.content.res.ColorStateList.valueOf(getColor(R.color.fog))
            contentDescription = getString(R.string.trash_clear); isEnabled = count > 0; alpha = if (isEnabled) 1f else .35f
            val value = android.util.TypedValue(); theme.resolveAttribute(android.R.attr.selectableItemBackgroundBorderless, value, true); setBackgroundResource(value.resourceId)
            setOnClickListener { TrashActivity.confirmClear(this@MainActivity) { renderDrawer() } }
        }
        val touch = (48 * resources.displayMetrics.density).toInt()
        trashGroup.addView(clear, LinearLayout.LayoutParams(touch, touch)); box.addView(trashGroup)
        drawerRow(getString(R.string.tab_settings), false, iconRes = R.drawable.ic_sf_settings) {
            ui.drawer.closeDrawer(GravityCompat.START)
            startActivity(Intent(this, SettingsActivity::class.java))
        }
        drawerRow(getString(R.string.about_title), false, iconRes = R.drawable.ic_sf_info) {
            ui.drawer.closeDrawer(GravityCompat.START)
            startActivity(Intent(this, AboutActivity::class.java))
        }
    }

    // --- синхронизация на главном экране ---------------------------------

    // Состояние снимается в момент события, а не когда до него дойдёт
    // очередь главного потока: быстрая синхронизация успевает и начаться, и
    // закончиться раньше, и экран иначе не увидел бы ни того, ни другого.
    private val syncListener: () -> Unit = {
        val running = SyncManager.running
        runOnUiThread { renderSyncState(running) }
    }

    /** Синхронизацию попросили руками — по окончании ответим цветом. */
    private var syncManual = false
    private var syncWasRunning = false

    private fun syncByHand() {
        syncManual = true
        SyncManager.runNow(this)
    }

    /** Крутилка списка и строка в шторке — по текущему состоянию. */
    private fun renderSyncState(running: Boolean = SyncManager.running) {
        val refresh = ui.pageMeetings.meetingRefresh
        if (refresh.isRefreshing != running) refresh.isRefreshing = running
        if (ui.drawer.isDrawerOpen(GravityCompat.START)) renderDrawer()
        // Ручная синхронизация закончилась: зелёным — сошлось, красным — нет.
        if (syncWasRunning && !running && syncManual) {
            syncManual = false
            val error = SyncManager.message
            val bar = if (error == null) {
                Snackbar.make(ui.root, R.string.sync_done, Snackbar.LENGTH_SHORT)
                    .setBackgroundTint(getColor(R.color.accent_solid))
                    .setTextColor(getColor(R.color.on_accent))
            } else {
                Snackbar.make(ui.root, getString(R.string.sync_hint_error_short, error), Snackbar.LENGTH_LONG)
                    .setBackgroundTint(getColor(R.color.danger))
                    .setTextColor(0xFFFFFFFF.toInt())
            }
            bar.show()
        }
        syncWasRunning = running
        // Приехало что-то новое — список перечитывается через onChange сервиса.
    }

    /** «Синхронизировать · сегодня, 00:33», «Синхронизирую…» или приглашение подключить. */
    private fun syncRowLabel(): String {
        if (!SyncManager.connected(this)) return getString(R.string.drawer_sync_connect)
        if (SyncManager.running) return getString(R.string.drawer_sync_running)
        val last = SyncManager.lastSync(this)
        return if (last > 0) {
            getString(
                R.string.drawer_sync_last,
                "${TranscriptStore.dayLabel(this, last).lowercase()}, ${TranscriptStore.timeLabel(last)}",
            )
        } else getString(R.string.drawer_sync)
    }

    private fun drawerGroup(title: Int) {
        val view = layoutInflater.inflate(R.layout.item_setting_group, ui.drawerList, false)
        (view as TextView).setText(title)
        // После волоска заголовку хватает небольшого отступа: свои 28dp он
        // носит для настроек, где волосков нет.
        (view.layoutParams as LinearLayout.LayoutParams).topMargin =
            (10 * resources.displayMetrics.density).toInt()
        ui.drawerList.addView(view)
    }

    /** Волосок между блоками шторки. */
    private fun drawerDivider() {
        val density = resources.displayMetrics.density
        val line = View(this)
        line.setBackgroundColor(getColor(R.color.hairline))
        val lp = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            (1 * density).toInt().coerceAtLeast(1),
        )
        lp.topMargin = (10 * density).toInt()
        ui.drawerList.addView(line, lp)
    }

    private fun drawerRow(
        title: String,
        active: Boolean,
        muted: Boolean = false,
        indent: Boolean = false,
        expanded: Boolean? = null,
        iconRes: Int = if (indent) R.drawable.ic_sf_file else R.drawable.ic_sf_folder,
        onToggle: (() -> Unit)? = null,
        onLongTap: (() -> Unit)? = null,
        onTap: () -> Unit,
    ): TextView {
        val row = layoutInflater
            .inflate(R.layout.item_drawer_row, ui.drawerList, false) as TextView
        row.text = title
        if (active) {
            row.setTextColor(getColor(R.color.accent))
            row.typeface = resources.getFont(R.font.inter_medium)
        }
        // Приглушённая строка — действие, а не пункт списка.
        if (muted) row.setTextColor(getColor(R.color.fog))
        val density = resources.displayMetrics.density
        if (indent) {
            // Запись внутри проекта: сдвиг и мельче, как в сайдбаре на компьютере.
            row.setPaddingRelative((24 * density).toInt(), 0, 0, 0)
            row.textSize = 14f
            row.layoutParams = row.layoutParams.apply { height = (40 * density).toInt() }
            if (!active) row.setTextColor(getColor(R.color.fog))
        }
        if (expanded != null) {
            // Стрелка справа раскрывает записи проекта; тап по остальной
            // строке, как и раньше, выбирает проект.
            row.setCompoundDrawablesRelativeWithIntrinsicBounds(
                0, 0, if (expanded) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, 0,
            )
            var lastX = 0f
            row.setOnTouchListener { _, event -> lastX = event.x; false }
            row.setOnClickListener {
                if (lastX > row.width - 56 * density) onToggle?.invoke() else onTap()
            }
        } else {
            row.setOnClickListener { onTap() }
        }
        if (onLongTap != null) {
            row.setOnLongClickListener {
                onLongTap()
                true
            }
        }
        val icon = getDrawable(iconRes)?.mutate()?.apply {
            setTint(row.currentTextColor); val size = (18 * density).toInt(); setBounds(0, 0, size, size)
        }
        val right = row.compoundDrawablesRelative[2]
        row.setCompoundDrawablesRelative(icon, null, right, null)
        row.compoundDrawablePadding = (8 * density).toInt()
        ui.drawerList.addView(row)
        return row
    }

    /**
     * Проект в шторке как папка: стрелка раскрывает его записи, долгое
     * нажатие по проекту — переименовать или удалить, по записи — её меню.
     */
    private fun drawerTree(
        key: String,
        title: String,
        active: Boolean,
        inside: List<Meeting>,
        onLongTap: (() -> Unit)? = null,
        onTap: () -> Unit,
    ) {
        val expanded = key in openDrawerProjects
        val ai = AiAccess.grant(this, key).enabled
        val projectRow = drawerRow(
            title, active,
            expanded = expanded,
            onToggle = {
                if (expanded) openDrawerProjects.remove(key) else openDrawerProjects.add(key)
                renderDrawer()
            },
            onLongTap = onLongTap,
            onTap = onTap,
        )
        if (ai) {
            projectRow.text = projectBadgeText(title)
            projectRow.setTextColor(getColor(R.color.ai_purple))
            projectRow.setBackgroundResource(R.drawable.bg_ai_project)
            val size = (16 * resources.displayMetrics.density).toInt()
            val icon = getDrawable(R.drawable.ic_ai)?.mutate()?.apply {
                setTint(getColor(R.color.ai_purple)); setBounds(0, 0, size, size)
            }
            projectRow.setCompoundDrawablesRelative(icon, null, projectRow.compoundDrawablesRelative[2], null)
            projectRow.contentDescription = "$title. ${getString(R.string.ai_enabled)}"
        }
        if (!expanded) return
        if (inside.isEmpty()) {
            drawerRow(getString(R.string.drawer_empty), false, muted = true, indent = true) {}
        }
        for (meeting in inside.take(30)) {
            drawerRow(
                MeetingStore.displayTitle(this, meeting),
                openMeetingId == meeting.id,
                indent = true,
                onLongTap = { meetingSheet(meeting) },
            ) {
                ui.drawer.closeDrawer(GravityCompat.START)
                show(Page.MEETINGS)
                openMeeting(meeting.id)
            }
        }
    }

    private fun projectSheet(project: MeetingStore.Project) {
        actionSheet(
            project.name,
            buildList {
                add(SheetOption("ai_access", getString(R.string.ai_access), R.drawable.ic_ai))
                if (AiAccess.grant(this@MainActivity, project.id).enabled) add(SheetOption("ai_off", getString(R.string.ai_disconnect), R.drawable.ic_ai))
                addAll(listOf(
                SheetOption(RENAME_PROJECT, getString(R.string.project_rename), R.drawable.ic_edit),
                SheetOption.DIVIDER,
                SheetOption(DELETE_PROJECT, getString(R.string.project_delete), R.drawable.ic_trash, danger = true),
                ))
            },
        ) { value ->
            when (value) {
                "ai_access" -> projectAiDialog(project)
                "ai_off" -> saveAiAccess(project.id, AiGrant())
                RENAME_PROJECT -> askProjectName(project.name) { name ->
                    MeetingStore.renameProject(this, project.id, name)
                    renderMeetings()
                    renderDrawer()
                }
                DELETE_PROJECT -> confirmProjectDelete(project.id)
            }
        }
    }

    private fun saveAiAccess(id: String, grant: AiGrant) {
        runCatching { AiAccess.set(this, id, grant) }.onSuccess {
            renderMeetings(); renderDrawer()
            Toast.makeText(this, R.string.ai_saved, Toast.LENGTH_LONG).show()
        }.onFailure { Toast.makeText(this, R.string.ai_error, Toast.LENGTH_LONG).show() }
    }

    private fun projectAiDialog(project: MeetingStore.Project) {
        val grant = AiAccess.grant(this, project.id)
        val density = resources.displayMetrics.density
        val body = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding((24*density).toInt(), (12*density).toInt(), (24*density).toInt(), 0)
        }
        fun text(value: String, purple: Boolean = false) = TextView(this).apply {
            text = value; textSize = 14f; setTextColor(getColor(if (purple) R.color.ai_purple else R.color.fog))
            setPadding(0, (8*density).toInt(), 0, (8*density).toInt()); body.addView(this)
        }
        text(getString(if (grant.enabled) R.string.ai_enabled else R.string.ai_closed), true)
        text(getString(R.string.ai_help))
        if (!SyncManager.connected(this)) text(getString(R.string.ai_no_cloud))
        val initial = if (grant.enabled) listOf(grant.transcript,grant.summary,grant.map,grant.analyses) else listOf(true,false,false,false)
        val checks = listOf(R.string.ai_transcript,R.string.ai_summary,R.string.ai_map,R.string.ai_analyses).mapIndexed { i,label ->
            com.google.android.material.checkbox.MaterialCheckBox(this).apply {
                setText(label); isChecked = initial[i]; buttonTintList = android.content.res.ColorStateList.valueOf(getColor(R.color.ai_purple)); body.addView(this)
            }
        }
        text(getString(R.string.ai_private))
        val scroll = android.widget.ScrollView(this).apply { addView(body) }
        val builder = MaterialAlertDialogBuilder(this).setTitle(project.name + " · " + getString(R.string.ai_access))
            .setView(scroll).setNegativeButton(android.R.string.cancel,null)
            .setPositiveButton(if (grant.enabled) R.string.ai_save else R.string.ai_connect) { _,_ ->
                saveAiAccess(project.id,AiGrant(checks[0].isChecked,checks[1].isChecked,checks[2].isChecked,checks[3].isChecked))
            }
        if (grant.enabled) builder.setNeutralButton(R.string.ai_disconnect) { _,_ -> saveAiAccess(project.id,AiGrant()) }
        val dialog = builder.show()
        // Reserve room for the title and all actions, including large system fonts.
        scroll.layoutParams = scroll.layoutParams.apply {
            height = (resources.displayMetrics.heightPixels * 0.48f).toInt()
        }
        fun updateSave() {
            dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).isEnabled = checks.any { it.isChecked }
        }
        checks.forEach { it.setOnCheckedChangeListener { _, _ -> updateSave() } }
        updateSave()
    }

    /** То же, что умеет открытая встреча, — из шторки, по долгому нажатию. */
    private fun meetingSheet(meeting: Meeting) {
        val options = buildList {
            add(SheetOption("open", getString(R.string.sheet_open), R.drawable.ic_next))
            add(SheetOption.DIVIDER)
            add(SheetOption("rename", getString(R.string.sheet_rename), R.drawable.ic_edit))
            if (meeting.isDone) {
                add(SheetOption("export", getString(R.string.meeting_export), R.drawable.ic_download))
                add(SheetOption("share", getString(R.string.meeting_share_text), R.drawable.ic_share))
            }
            add(SheetOption.DIVIDER)
            add(SheetOption("delete", getString(R.string.meeting_delete), R.drawable.ic_trash, danger = true))
        }
        actionSheet(MeetingStore.displayTitle(this, meeting), options) { value ->
            when (value) {
                "open" -> {
                    ui.drawer.closeDrawer(GravityCompat.START)
                    show(Page.MEETINGS)
                    openMeeting(meeting.id)
                }
                "rename" -> renameMeeting(meeting.id)
                "export" -> exportSheet(meeting.id)
                "share" -> shareMeetingText(meeting.id)
                "delete" -> deleteMeeting(meeting.id)
            }
        }
    }

    /** Выбор проекта в шторке ведёт на вкладку встреч с этим фильтром. */
    private fun pickProject(id: String?) {
        projectFilter = id
        ui.drawer.closeDrawer(GravityCompat.START)
        show(Page.MEETINGS)
        renderMeetings()
        renderDrawer()
    }

    private fun prepareEngine() {
        if (recorder.isRecording || dictationInFlight) return
        if (usingGigaAmV4()) {
            ui.pageDictation.modelName.text = getString(R.string.gigaam_v4_model_name) + " ▾"
            ui.pageDictation.status.setText(R.string.ready)
            ui.pageDictation.record.isEnabled = hasMic()
            return
        }
        val active = ModelStore.activeFile(this)
        if (active == null) {
            ui.pageDictation.modelName.setText(R.string.model_pick_empty)
            ui.pageDictation.status.setText(R.string.no_model)
            ui.pageDictation.record.isEnabled = false
            return
        }
        ui.pageDictation.modelName.text = buildString {
            append(Catalog.findByFilename(this@MainActivity, active.name)?.first?.name ?: active.name)
            append(" ▾")
        }

        if (Engine.currentModel == active.name) {
            ui.pageDictation.status.setText(R.string.ready)
            ui.pageDictation.record.isEnabled = hasMic()
            return
        }

        ui.pageDictation.record.isEnabled = false
        ui.pageDictation.status.setText(R.string.loading_model)
        lifecycleScope.launch {
            val ok = Engine.ensureLoaded(this@MainActivity)
            ui.pageDictation.status.setText(if (ok) R.string.ready else R.string.model_failed)
            ui.pageDictation.record.isEnabled = ok && hasMic()
        }
    }

    private fun usingGigaAmV4() = LiveDictation.enabled(this)

    /**
     * Быстрая смена модели прямо с экрана диктовки: скачанных обычно две-три,
     * и уходить ради переключения в каталог — лишний путь.
     */
    private fun chooseModel() {
        val rows = ModelStore.downloadedFilenames(this).map { filename ->
            val found = Catalog.findByFilename(this, filename)
            Triple(filename, found?.first?.name ?: filename, found?.second?.quant)
        }.sortedBy { it.second }

        val streamingAvailable = GigaAmV4Models.hasBundle(this)
        if (rows.isEmpty() && !streamingAvailable) {
            Snackbar.make(ui.root, R.string.model_pick_empty_hint, Snackbar.LENGTH_LONG)
                .setAction(R.string.tab_models) { show(Page.MODELS) }
                .show()
            return
        }

        // Одинаковые названия различаем квантованием: у одной модели можно
        // держать несколько версий разом.
        val twice = rows.groupBy { it.second }.filterValues { it.size > 1 }.keys
        val options = buildList {
            if (streamingAvailable) add(GigaAmV4Models.ID to getString(R.string.gigaam_v4_model_name))
            for ((filename, name, quant) in rows) {
                add(filename to if (name in twice && quant != null) "$name · $quant" else name)
            }
        }
        val selected = if (usingGigaAmV4()) GigaAmV4Models.ID else ModelStore.activeFilename(this)

        optionSheet(
            getString(R.string.model_pick),
            options,
            selected,
            hint = if (options.size > 1) null else getString(R.string.model_pick_hint),
        ) { filename ->
            if (filename == selected) return@optionSheet
            if (filename == GigaAmV4Models.ID) {
                selectGigaAmV4()
            } else {
                selectCatalogModel(filename)
            }
        }
    }

    private var dictationPulse: Animator? = null
    private var dictationWaveJob: Job? = null
    private var liveDictation: LiveDictation? = null
    private var dictationInFlight = false

    private fun toggleRecording() {
        if (recorder.isRecording) {
            stopAndTranscribe()
            return
        }
        // Режим микрофона и выбранное устройство берём заново: их могли
        // поменять в настройках, пока экран был открыт.
        recorder = AudioRecorder(AppPrefs.roomMode(this), MicDevices.preferred(this))
        val live = LiveDictation.start(this, lifecycleScope) { text ->
            if (recorder.isRecording) ui.pageDictation.result.text = text
        }
        liveDictation = live
        if (recorder.start(live?.let { it::accept })) {
            AudioSession.playStart(this)
            AudioSession.mute(this)
            haptic(ui.pageDictation.record)
            ui.pageDictation.record.setIconResource(R.drawable.ic_stop)
            ui.pageDictation.status.setText(R.string.recording)
            if (live != null) {
                ui.pageDictation.result.text = ""
                ui.pageDictation.copy.visibility = View.GONE
            }
            ui.pageDictation.dictationWave.visibility = View.VISIBLE
            if (motionOn()) dictationPulse = startPulse(ui.pageDictation.dictationPulse)
            dictationWaveJob = lifecycleScope.launch {
                while (true) {
                    ui.pageDictation.dictationWave.push(recorder.level)
                    delay(WAVE_TICK_MS)
                }
            }
        } else {
            live?.cancel()
            liveDictation = null
            ui.pageDictation.status.setText(R.string.mic_failed)
        }
    }

    private fun stopDictationMotion() {
        stopPulse(dictationPulse, ui.pageDictation.dictationPulse)
        dictationPulse = null
        dictationWaveJob?.cancel()
        dictationWaveJob = null
        ui.pageDictation.dictationWave.visibility = View.GONE
        ui.pageDictation.dictationWave.reset()
    }

    private fun stopAndTranscribe() {
        val pcm = recorder.stop()
        val live = liveDictation
        liveDictation = null
        AudioSession.unmute(this)
        haptic(ui.pageDictation.record)
        stopDictationMotion()
        ui.pageDictation.record.setIconResource(R.drawable.ic_mic)
        ui.pageDictation.record.isEnabled = false

        val seconds = pcm.size.toFloat() / AudioRecorder.SAMPLE_RATE
        if (seconds < 0.3f) {
            live?.cancel()
            ui.pageDictation.status.setText(R.string.too_short)
            ui.pageDictation.record.isEnabled = true
            return
        }

        ui.pageDictation.status.setText(R.string.transcribing)
        dictationInFlight = true
        lifecycleScope.launch {
            try {
                val started = android.os.SystemClock.elapsedRealtime()
                val recognized = LiveDictation.recognize(this@MainActivity, pcm, live)
                val text = recognized.text
                val ms = android.os.SystemClock.elapsedRealtime() - started
                ui.pageDictation.result.text = text.ifBlank {
                    getString(if (recognized.modelReady) R.string.nothing_heard else R.string.no_model)
                }
                ui.pageDictation.copy.visibility = visibility(text.isNotBlank())
                if (text.isNotBlank()) TranscriptStore.add(this@MainActivity, text, seconds, pcm)
                if (recognized.fellBack) {
                    Snackbar.make(ui.root, R.string.gigaam_v4_fallback, Snackbar.LENGTH_LONG).show()
                }
                val rt = if (ms > 0) seconds / (ms / 1000f) else 0f
                ui.pageDictation.status.text = if (live != null && !recognized.fellBack) {
                    getString(R.string.gigaam_v4_stopped, seconds, ms / 1000f)
                } else {
                    getString(R.string.stats, seconds, ms / 1000f, rt)
                }
            } finally {
                dictationInFlight = false
                ui.pageDictation.record.isEnabled = hasMic()
            }
        }
    }

    // --- встречи ----------------------------------------------------------

    private fun setupMeetings() {
        meetings = MeetingAdapter(
            onTap = { meeting ->
                // Пока идёт выбор нескольких, тап отмечает, а не открывает:
                // иначе из режима выбора невозможно выйти пальцем.
                if (selection.isNotEmpty()) toggleSelection(meeting) else {
                    // Из результатов поиска открываем сразу на первом
                    // совпадении: раньше человек попадал в начало и искал
                    // глазами то, что приложение уже нашло.
                    openMeeting(meeting.id, meetingQuery.trim())
                }
            },
            onLongTap = { toggleSelection(it) },
            onQuoteTap = { meeting, quote ->
                openMeeting(meeting.id, meetingQuery.trim(), quote.index)
            },
            onCancelWork = { meeting ->
                MeetingService.cancelWork(this, meeting.id)
                Toast.makeText(this, R.string.transcribe_cancelled, Toast.LENGTH_SHORT).show()
            },
        )
        segments = SegmentAdapter(
            onSpeakerTap = { renameSpeaker(it) },
            onTimeTap = { playMeetingAt(it) },
            onAssign = { index, expected -> assignSegmentSpeaker(index, expected) },
        )
        val m = ui.pageMeetings
        m.meetingList.layoutManager = LinearLayoutManager(this)
        m.meetingList.adapter = meetings
        // Потянуть вниз — синхронизация. Без подключения объясняем, куда идти.
        m.meetingRefresh.setColorSchemeColors(getColor(R.color.accent))
        m.meetingRefresh.setProgressBackgroundColorSchemeColor(getColor(R.color.graphite))
        m.meetingRefresh.setOnRefreshListener {
            if (SyncManager.connected(this)) {
                syncByHand()
            } else {
                m.meetingRefresh.isRefreshing = false
                Snackbar.make(ui.root, R.string.sync_not_connected, Snackbar.LENGTH_LONG)
                    .setAction(R.string.tab_settings) {
                        startActivity(Intent(this, SettingsActivity::class.java))
                    }
                    .show()
            }
        }
        m.meetingTimeline.layoutManager = LinearLayoutManager(this)
        m.meetingTimeline.adapter = segments

        m.meetingRecord.setOnClickListener { toggleMeetingRecording() }
        m.meetingPause.setOnClickListener {
            haptic(m.meetingPause)
            MeetingService.togglePause(this)
            renderMeetings()
        }
        // Тумблер живёт на время записи: комната по умолчанию, глушение
        // включают руками и только когда фон реально мешает.
        m.meetingSuppressSwitch.setOnCheckedChangeListener { _, on ->
            MeetingService.suppressNoise = on
        }
        m.meetingImport.setOnClickListener {
            pendingImportProject = projectFilter?.takeIf { it != NO_PROJECT }
            pickAudio.launch(arrayOf("audio/*", "video/*"))
        }
        m.meetingLink.setOnClickListener { askLink() }
        m.meetingBack.setOnClickListener {
            stopPlayback()
            openMeetingId = null
            renderMeetings()
        }
        m.meetingTitle.setOnClickListener { renameMeeting() }
        m.meetingTranscribe.setOnClickListener {
            openMeetingId?.let { MeetingService.transcribe(this, it) }
            renderMeetings()
        }
        m.meetingCancelWork.setOnClickListener {
            openMeetingId?.let { MeetingService.cancelWork(this, it) }
            Toast.makeText(this, R.string.transcribe_cancelled, Toast.LENGTH_SHORT).show()
            renderMeetings()
        }
        m.meetingMore.setOnClickListener { meetingActions() }
        m.meetingListen.setOnClickListener { showTranscriptSheet(); playMeetingAt(null) }
        m.meetingPlay.setOnClickListener { playMeetingAt(null) }
        m.meetingRewind.setOnClickListener {
            if (meetingPlayerReady) player?.let { it.seekTo((it.currentPosition - 10_000).coerceAtLeast(0)) }
        }
        m.meetingSpeed.setOnClickListener {
            val speeds = listOf(0.75f, 1f, 1.25f, 1.5f, 2f)
            meetingSpeed = speeds[(speeds.indexOf(meetingSpeed) + 1) % speeds.size]
            m.meetingSpeed.text = "${meetingSpeed}×"
            if (meetingPlayerReady) player?.let {
                val playing = it.isPlaying
                it.playbackParams = it.playbackParams.setSpeed(meetingSpeed)
                if (!playing) it.pause()
            }
        }
        m.meetingSeek.setOnSeekBarChangeListener(object : android.widget.SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(bar: android.widget.SeekBar?, value: Int, fromUser: Boolean) {
                if (fromUser && meetingPlayerReady) player?.let { it.seekTo((it.duration.toLong() * value / 1000).toInt()) }
            }
            override fun onStartTrackingTouch(bar: android.widget.SeekBar?) = Unit
            override fun onStopTrackingTouch(bar: android.widget.SeekBar?) = Unit
        })
        m.meetingReview.setOnClickListener {
            val candidates = detailSegments.indices.filter { detailSegments[it].speaker == null }
            val index = candidates.firstOrNull { it > nextReviewIndex } ?: candidates.firstOrNull()
            if (index != null) { nextReviewIndex = index; m.meetingTimeline.scrollToPosition(index) }
        }
        m.meetingSummaryBox.setOnClickListener { showSummarySheet() }
        m.meetingSummaryOpen.setOnClickListener { showSummarySheet() }
        m.meetingSummaryShare.setOnClickListener { shareSummary() }
        m.meetingSummaryExport.setOnClickListener { exportSummary() }
        m.meetingTranscriptCopy.setOnClickListener { copyMeeting() }
        m.meetingTranscriptShare.setOnClickListener { shareMeetingText() }
        m.meetingTranscriptExport.setOnClickListener { exportSheet() }
        m.meetingTranscriptBox.setOnClickListener { showTranscriptSheet() }
        m.meetingTranscriptOpen.setOnClickListener { showTranscriptSheet() }
        m.meetingTranscriptClose.setOnClickListener { hideTranscriptSheet() }
        dragToDismiss(m.meetingTranscriptHandle)
        dragToDismiss(m.meetingTranscriptHeader)
        m.meetingTranscriptSheetCopy.setOnClickListener { copyMeeting() }
        m.meetingTranscriptSheetShare.setOnClickListener { shareMeetingText() }
        m.meetingTranscriptSheetExport.setOnClickListener { exportSheet() }
        m.meetingSummaryCopy.setOnClickListener {
            val summary = openMeetingId?.let { MeetingStore.load(this, it) }?.summary.orEmpty()
            if (summary.isBlank()) return@setOnClickListener
            getSystemService(android.content.ClipboardManager::class.java)
                .setPrimaryClip(android.content.ClipData.newPlainText("Sol Flow", summary))
            Snackbar.make(ui.root, R.string.summary_copied, Snackbar.LENGTH_SHORT).show()
        }

        clearableSearch(m.meetingSearch)
        m.meetingSearch.addTextChangedListener(object : TextWatcher {
            override fun afterTextChanged(s: Editable?) {
                meetingQuery = s?.toString().orEmpty()
                renderMeetings()
            }

            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
        })
        clearableSearch(m.meetingFind)
        m.meetingFind.addTextChangedListener(object : TextWatcher {
            override fun afterTextChanged(s: Editable?) = applyFind(jump = true)
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
        })
        // Кнопка «найти» на клавиатуре и стрелка ведут к следующему месту.
        m.meetingFind.setOnEditorActionListener { _, _, _ ->
            nextMatch()
            true
        }
        m.meetingFindNext.setOnClickListener { nextMatch() }

        m.filterProject.setOnClickListener { chooseProject() }
        m.projectAiAccess.setOnClickListener {
            MeetingStore.projects(this).firstOrNull { it.id == projectFilter }?.let { projectAiDialog(it) }
        }
        m.selectionCancel.setOnClickListener { clearSelection() }
        m.selectionDelete.setOnClickListener { deleteSelected() }
        m.selectionTranscribe.setOnClickListener { transcribeSelected() }
        m.selectionProject.setOnClickListener { moveSelected() }
        m.selectionExport.setOnClickListener { exportSelected() }
    }

    /**
     * Открывает встречу, при необходимости подставив поиск и прокрутив к
     * нужной реплике. Прокрутка откладывается: таймлайн заполняется уже в
     * [renderMeetings], до этого прокручивать нечего.
     */
    private fun openMeeting(id: Long, query: String = "", index: Int? = null) {
        if (openMeetingId != id) stopPlayback()
        nextReviewIndex = -1
        openMeetingId = id
        pendingFind = query
        pendingIndex = index
        renderMeetings()
    }

    /**
     * Пересчитывает совпадения в открытой расшифровке и подсвечивает их.
     * [jump] — сразу перейти к первому: человек ищет, чтобы попасть в место,
     * а не чтобы полюбоваться подсветкой.
     */
    private fun applyFind(jump: Boolean) {
        val m = ui.pageMeetings
        val query = m.meetingFind.text?.toString()?.trim().orEmpty()
        findMatches = MeetingStore.matches(detailSegments, query)
        findIndex = -1
        segments.setQuery(query)
        m.meetingFindNext.visibility = visibility(findMatches.isNotEmpty())
        m.meetingFindCount.text = when {
            query.isBlank() -> ""
            findMatches.isEmpty() -> getString(R.string.search_nothing)
            else -> getString(R.string.find_count, findMatches.size)
        }
        if (jump && findMatches.isNotEmpty()) nextMatch()
    }

    /** Следующее совпадение по кругу. */
    private fun nextMatch() {
        if (findMatches.isEmpty()) return
        findIndex = (findIndex + 1) % findMatches.size
        jumpToSegment(findMatches[findIndex])
        ui.pageMeetings.meetingFindCount.text =
            getString(R.string.find_position, findIndex + 1, findMatches.size)
    }

    /** Ведёт таймлайн к реплике и отмечает её как текущую. */
    private fun jumpToSegment(index: Int) {
        val list = ui.pageMeetings.meetingTimeline
        val manager = list.layoutManager as? LinearLayoutManager
        // Соседнее совпадение доезжает прокруткой — так видно, куда именно
        // тебя перенесло. Через полсотни реплик прокрутка превратилась бы в
        // долгую тряску, поэтому туда переносим сразу.
        val near = manager != null &&
            kotlin.math.abs(index - manager.findFirstVisibleItemPosition()) <= NEAR_JUMP
        if (near && motionOn()) {
            list.smoothScrollToPosition(index)
        } else {
            manager?.scrollToPositionWithOffset(index, (24 * resources.displayMetrics.density).toInt())
        }
        segments.setQuery(
            ui.pageMeetings.meetingFind.text?.toString()?.trim().orEmpty(),
            index,
        )
    }

    // --- проекты и выбор нескольких ---------------------------------------

    private fun toggleSelection(meeting: Meeting) {
        if (!selection.add(meeting.id)) selection.remove(meeting.id)
        haptic(ui.pageMeetings.meetingList)
        renderMeetings()
    }

    private fun clearSelection() {
        selection.clear()
        renderMeetings()
    }

    /**
     * Папка-фильтр над списком. Переименование и удаление проекта живут в
     * том же листе: отдельная кнопка ради двух редких действий не нужна.
     */
    private fun projectOption(project: MeetingStore.Project) = SheetOption(
        project.id, project.name, R.drawable.ic_sf_folder,
        ai = AiAccess.grant(this, project.id).enabled,
    )

    private fun projectBadgeText(title: String): CharSequence = android.text.SpannableString(
        "$title  ${getString(R.string.ai_badge)}",
    ).apply {
        setSpan(android.text.style.RelativeSizeSpan(0.72f), title.length + 2, length, android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
    }

    private fun chooseProject() {
        val projects = MeetingStore.projects(this)
        val options = buildList {
            add(SheetOption(ALL_PROJECTS, getString(R.string.project_all), R.drawable.ic_sf_library))
            add(SheetOption(NO_PROJECT, getString(R.string.project_none), R.drawable.ic_sf_folder))
            add(SheetOption.heading(getString(R.string.drawer_projects)))
            for (p in projects) add(projectOption(p))
            add(SheetOption.heading(getString(R.string.project_actions)))
            add(SheetOption(NEW_PROJECT, getString(R.string.project_new), R.drawable.ic_sf_plus))
            projectFilter?.takeIf { it != NO_PROJECT }?.let {
                add(SheetOption(RENAME_PROJECT, getString(R.string.project_rename), R.drawable.ic_edit))
                add(SheetOption(DELETE_PROJECT, getString(R.string.project_delete), R.drawable.ic_sf_trash, danger = true))
            }
        }
        actionSheet(
            getString(R.string.project_pick), options, selected = projectFilter ?: ALL_PROJECTS,
        ) { value ->
            when (value) {
                ALL_PROJECTS -> projectFilter = null
                NEW_PROJECT -> askProjectName(null) { name ->
                    projectFilter = MeetingStore.createProject(this, name).id
                    renderMeetings()
                }
                RENAME_PROJECT -> projectFilter?.let { id ->
                    askProjectName(MeetingStore.projectName(this, id)) { name ->
                        MeetingStore.renameProject(this, id, name)
                        renderMeetings()
                    }
                }
                DELETE_PROJECT -> projectFilter?.let { id -> confirmProjectDelete(id) }
                else -> projectFilter = value
            }
            renderMeetings()
        }
    }

    /** Куда положить отмеченные встречи. */
    private fun moveSelected() {
        val ids = selection.toList()
        if (ids.isEmpty()) return
        val options = buildList {
            add(SheetOption(NO_PROJECT, getString(R.string.project_none), R.drawable.ic_folder))
            for (p in MeetingStore.projects(this@MainActivity)) add(projectOption(p))
            add(SheetOption.DIVIDER)
            add(SheetOption(NEW_PROJECT, getString(R.string.project_new), R.drawable.ic_sf_plus))
        }
        actionSheet(getString(R.string.selection_project), options) { value ->
            fun move(project: String?) {
                for (id in ids) MeetingStore.setProject(this, id, project)
                clearSelection()
            }
            when (value) {
                NO_PROJECT -> move(null)
                NEW_PROJECT -> askProjectName(null) { name ->
                    move(MeetingStore.createProject(this, name).id)
                }
                else -> move(value)
            }
        }
    }

    /**
     * Имя проекта спрашиваем диалогом с полем — так же, как имя говорящего.
     * Пустое имя не заводим: папка без названия неотличима от «без проекта».
     */
    private fun askProjectName(current: String?, onReady: (String) -> Unit) {
        val input = EditText(this).apply {
            setText(current.orEmpty())
            hint = getString(R.string.project_name_hint)
        }
        MaterialAlertDialogBuilder(this)
            .setTitle(if (current == null) R.string.project_new_title else R.string.project_rename)
            .setView(input)
            .setPositiveButton(R.string.save) { _, _ ->
                val name = input.text?.toString()?.trim().orEmpty()
                if (name.isNotEmpty()) onReady(name)
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun confirmProjectDelete(id: String) {
        val dialog = MaterialAlertDialogBuilder(this)
            .setTitle(R.string.project_delete)
            .setMessage(R.string.project_delete_message)
            .setPositiveButton(R.string.meeting_delete) { _, _ ->
                MeetingStore.deleteProject(this, id)
                projectFilter = null
                renderMeetings()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
        dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE)
            .setTextColor(androidx.core.content.ContextCompat.getColor(this, R.color.danger))
    }

    private fun transcribeSelected() {
        val ids = selection.toList()
        clearSelection()
        // Сервис ставит работы в очередь сам — просто отдаём ему все разом.
        for (id in ids) {
            val meeting = MeetingStore.load(this, id) ?: continue
            if (!meeting.isDone && id != MeetingService.recordingId) {
                MeetingService.transcribe(this, id)
            }
        }
        renderMeetings()
    }

    /**
     * Экспорт выбранных встреч: формат, потом — отдельными файлами или
     * одним общим. Расшифровки нет — экспортировать нечего, такие пропускаются.
     */
    private fun exportSelected() {
        val picked = selection.toList()
            .mapNotNull { MeetingStore.load(this, it) }
            .sortedBy { it.at }
        val formats = listOf(
            SheetOption("txt", getString(R.string.export_as, ".txt"), R.drawable.ic_file),
            SheetOption("md", getString(R.string.export_as, ".md"), R.drawable.ic_file),
            SheetOption("pdf", getString(R.string.export_as, ".pdf"), R.drawable.ic_file),
            SheetOption("docx", getString(R.string.export_as, ".docx"), R.drawable.ic_file),
            SheetOption.DIVIDER,
            SheetOption("wav", getString(R.string.meeting_save_audio), R.drawable.ic_waveform),
        )
        actionSheet(getString(R.string.selection_export), formats) { value ->
            // Звук есть и у нерасшифрованных, и склеивать его не во что —
            // всегда отдельными файлами, без второго вопроса.
            if (value == "wav") {
                val withAudio = picked.filter { MeetingStore.audioFile(this, it.id).exists() }
                if (withAudio.isEmpty()) {
                    Snackbar.make(ui.root, R.string.selection_audio_none, Snackbar.LENGTH_LONG)
                        .show()
                } else {
                    runAudioExport(withAudio)
                }
                return@actionSheet
            }
            val done = picked.filter { it.isDone }
            if (done.isEmpty()) {
                Snackbar.make(ui.root, R.string.selection_export_none, Snackbar.LENGTH_LONG)
                    .show()
                return@actionSheet
            }
            val format = when (value) {
                "txt" -> ExportFormat.TXT
                "md" -> ExportFormat.MD
                "pdf" -> ExportFormat.PDF
                else -> ExportFormat.DOCX
            }
            if (done.size == 1) {
                runExport(done, format, combined = false)
            } else {
                optionSheet(
                    getString(R.string.export_how),
                    listOf(
                        "separate" to getString(R.string.export_separate),
                        "single" to getString(R.string.export_single),
                    ),
                    null,
                ) { how -> runExport(done, format, combined = how == "single") }
            }
        }
    }

    private fun runAudioExport(meetings: List<Meeting>) {
        lifecycleScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    meetings.map { MeetingExport.saveAudio(this@MainActivity, it) }
                }
            }
            result.fold(
                onSuccess = { exports ->
                    clearSelection()
                    Snackbar.make(
                        ui.root,
                        if (exports.size == 1) {
                            getString(R.string.export_done, exports.first().name)
                        } else {
                            getString(R.string.export_done_many, exports.size)
                        },
                        Snackbar.LENGTH_LONG,
                    ).show()
                },
                onFailure = {
                    Snackbar.make(ui.root, R.string.export_failed, Snackbar.LENGTH_LONG).show()
                },
            )
        }
    }

    private fun runExport(meetings: List<Meeting>, format: ExportFormat, combined: Boolean) {
        lifecycleScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val loaded = meetings.map {
                        it to MeetingStore.loadTranscript(this@MainActivity, it.id)
                    }
                    if (combined) {
                        listOf(MeetingExport.saveCombined(this@MainActivity, loaded, format))
                    } else {
                        loaded.map { (m, segments) ->
                            MeetingExport.save(this@MainActivity, m, segments, format)
                        }
                    }
                }
            }
            result.fold(
                onSuccess = { exports ->
                    clearSelection()
                    Snackbar.make(
                        ui.root,
                        if (exports.size == 1) {
                            getString(R.string.export_done, exports.first().name)
                        } else {
                            getString(R.string.export_done_many, exports.size)
                        },
                        Snackbar.LENGTH_LONG,
                    ).show()
                },
                onFailure = {
                    Snackbar.make(ui.root, R.string.export_failed, Snackbar.LENGTH_LONG).show()
                },
            )
        }
    }

    /** Markdown-метки саммери — в читаемый текст с точками и жирными темами. */
    private fun renderSummaryText(summary: String): CharSequence {
        val builder = android.text.SpannableStringBuilder()
        for (raw in summary.lines()) {
            val line = raw.trim()
            if (line.isEmpty()) continue
            if (builder.isNotEmpty()) builder.append("\n")
            when {
                line.startsWith("#") -> {
                    val text = line.trimStart('#').trim()
                    if (builder.isNotEmpty()) builder.append("\n")
                    val start = builder.length
                    builder.append(text)
                    builder.setSpan(
                        android.text.style.StyleSpan(android.graphics.Typeface.BOLD),
                        start, builder.length,
                        android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE,
                    )
                }
                line.startsWith("- ") || line.startsWith("• ") ->
                    builder.append("•  ").append(line.substring(2).trim())
                else -> builder.append(line)
            }
        }
        return builder
    }

    /** WAV открытой встречи — в Загрузки, тем же снекбаром, что экспорт. */
    private fun saveMeetingAudio() {
        val meeting = openMeetingId?.let { MeetingStore.load(this, it) } ?: return
        lifecycleScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { MeetingExport.saveAudio(this@MainActivity, meeting) }
            }
            result.fold(
                onSuccess = { export ->
                    Snackbar.make(
                        ui.root,
                        getString(R.string.export_done, export.name),
                        Snackbar.LENGTH_LONG,
                    ).show()
                },
                onFailure = {
                    Snackbar.make(ui.root, R.string.export_failed, Snackbar.LENGTH_LONG).show()
                },
            )
        }
    }

    private fun deleteSelected() {
        val ids = selection.toList()
        if (ids.isEmpty()) return
        MaterialAlertDialogBuilder(this)
            .setTitle(getString(R.string.selection_delete))
            .setMessage(getString(R.string.selection_delete_message, ids.size))
            .setPositiveButton(R.string.meeting_delete) { _, _ ->
                for (id in ids) {
                    if (id == MeetingService.recordingId) continue
                    if (openMeetingId == id) openMeetingId = null
                    moveToTrash(id)
                }
                clearSelection()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    /**
     * Расшифровка по ссылке. Поле заранее заполняется буфером обмена: ссылку
     * почти всегда копируют перед тем, как прийти сюда.
     */
    private fun askLink() {
        val clip = (getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager)
            .primaryClip?.getItemAt(0)?.text?.toString()?.trim().orEmpty()
        val input = EditText(this).apply {
            hint = getString(R.string.link_hint)
            inputType = android.text.InputType.TYPE_TEXT_VARIATION_URI
            if (clip.startsWith("http")) setText(clip)
        }
        MaterialAlertDialogBuilder(this)
            .setTitle(R.string.link_dialog_title)
            .setMessage(R.string.link_dialog_message)
            .setView(input)
            .setPositiveButton(R.string.link_go) { _, _ ->
                startLink(input.text?.toString()?.trim().orEmpty())
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun startLink(url: String) {
        val problem = LinkImport.unsupportedReason(this, url)
        if (problem != null) {
            Snackbar.make(ui.root, problem, Snackbar.LENGTH_LONG).show()
            return
        }
        MeetingService.importUrl(this, url, projectFilter?.takeIf { it != NO_PROJECT })
        show(Page.MEETINGS)
        Snackbar.make(ui.root, R.string.link_started, Snackbar.LENGTH_SHORT).show()
    }

    private fun toggleMeetingRecording() {
        haptic(ui.pageMeetings.meetingRecord)
        if (MeetingService.recordingId != null) {
            MeetingService.stopRecording(this)
        } else if (hasMic()) {
            MeetingService.startRecording(this)
        } else {
            askMic.launch(Manifest.permission.RECORD_AUDIO)
        }
        renderMeetings()
    }

    private var meetingPulse: Animator? = null
    private var meetingWaveJob: Job? = null
    private var detailShown = false

    /** Пульс и волна живут, только пока реально идёт запись. */
    private fun syncMeetingRecordingMotion(recording: Boolean) {
        val m = ui.pageMeetings
        if (recording) {
            if (meetingPulse == null && motionOn()) {
                meetingPulse = startPulse(m.recordPulse)
            }
            if (meetingWaveJob == null) {
                meetingWaveJob = lifecycleScope.launch {
                    while (true) {
                        m.meetingWave.push(MeetingService.recordingLevel)
                        delay(WAVE_TICK_MS)
                    }
                }
            }
        } else {
            stopPulse(meetingPulse, m.recordPulse)
            meetingPulse = null
            meetingWaveJob?.cancel()
            meetingWaveJob = null
            m.meetingWave.reset()
        }
    }

    private fun renderMeetings() {
        val m = ui.pageMeetings
        val open = openMeetingId?.let { MeetingStore.load(this, it) }

        // Список и деталь меняются местами с лёгким сдвигом — направление
        // подсказывает, куда пользователь «пошёл».
        val showDetail = open != null
        if (showDetail != detailShown) {
            detailShown = showDetail
            val enter = if (showDetail) m.meetingDetail else m.meetingsHome
            val exit = if (showDetail) m.meetingsHome else m.meetingDetail
            exit.animate().cancel()
            exit.visibility = View.GONE
            enter.visibility = View.VISIBLE
            if (motionOn()) {
                enter.alpha = 0f
                enter.translationX =
                    (if (showDetail) 24 else -24) * resources.displayMetrics.density
                enter.animate().alpha(1f).translationX(0f)
                    .setDuration(animBase)
                    .setInterpolator(DecelerateInterpolator())
                    .start()
            }
        } else {
            m.meetingsHome.visibility = visibility(!showDetail)
            m.meetingDetail.visibility = visibility(showDetail)
        }

        if (open == null) {
            stopPlayback()
            openMeetingId = null
            // Ушли из встречи — поиск по её тексту больше не нужен, а
            // таймлайн при следующем открытии нужно перечитать заново.
            if (!m.meetingFind.text.isNullOrEmpty()) m.meetingFind.setText("")
            detailSegments = emptyList()
            shownTranscript = null
            val recording = MeetingService.recordingId != null
            val paused = MeetingService.recordingPaused
            m.meetingRecord.setIconResource(
                if (recording) R.drawable.ic_stop else R.drawable.ic_mic
            )
            m.meetingRecord.contentDescription =
                getString(if (recording) R.string.meeting_stop else R.string.meeting_record)
            // На время записи импорт уступает место паузе и «глушить фон»:
            // загружать файлы всё равно нельзя, пока микрофон занят.
            m.meetingImport.visibility = visibility(!recording)
            m.meetingLink.visibility = visibility(!recording)
            m.meetingPause.visibility = visibility(recording)
            m.meetingPause.setText(
                if (paused) R.string.meeting_resume else R.string.meeting_pause
            )
            m.meetingSuppressRow.visibility = visibility(recording)
            if (m.meetingSuppressSwitch.isChecked != MeetingService.suppressNoise) {
                m.meetingSuppressSwitch.isChecked = MeetingService.suppressNoise
            }
            m.meetingStatus.text = getString(
                when {
                    paused -> R.string.meeting_state_paused
                    recording -> R.string.meeting_state_recording
                    else -> R.string.meeting_idle
                }
            )
            m.meetingTimer.visibility = visibility(recording)
            m.meetingWave.visibility = visibility(recording)
            if (recording) {
                m.meetingTimer.text =
                    MeetingStore.clockLabel(MeetingService.recordingSeconds.toFloat())
            }
            syncMeetingRecordingMotion(recording && !paused)

            if (m.meetingTranscriptSheet.visibility == View.VISIBLE) hideTranscriptSheet(animate = false)
            renderMeetingList()
            return
        }
        syncMeetingRecordingMotion(false)

        m.meetingTitle.text = MeetingStore.displayTitle(this, open)
        m.meetingMeta.text = getString(
            R.string.meeting_meta,
            MeetingStore.durationLabel(this, open.seconds),
            SimpleDateFormat("d MMMM yyyy, HH:mm", Locale("ru")).format(Date(open.at)),
        )

        val percent = MeetingService.progress[open.id]
        val phaseRes = MeetingService.phase[open.id]
        val working = percent != null && phaseRes != null
        m.meetingState.visibility = visibility(!open.isDone || working)
        // Встреча могла приехать по синхронизации без звука: расшифровать её
        // здесь нечем, и кнопку заменяет объяснение.
        val hasAudio = MeetingStore.audioFile(this, open.id).exists()
        segments.setAudioAvailable(hasAudio)
        if (meetingPlayingId != null && meetingPlayingId != open.id) stopPlayback()
        m.meetingPlayerBox.visibility = visibility(hasAudio)
        m.meetingListen.visibility = visibility(hasAudio)
        m.meetingState.text = when {
            working -> getString(phaseRes!!, percent)
            open.state == Meeting.STATE_FAILED -> getString(R.string.meeting_state_failed)
            open.isDone -> ""
            !hasAudio -> getString(R.string.meeting_no_audio)
            else -> getString(R.string.meeting_state_recorded)
        }
        m.meetingTranscribe.visibility = visibility(
            !working && !open.isDone && hasAudio && open.id != MeetingService.recordingId
        )
        m.meetingProgress.visibility = visibility(working)
        m.meetingProgress.setProgress(percent ?: 0, working && motionOn())
        m.meetingCancelWork.visibility = visibility(working)

        // Карточка саммери показывается, если оно есть у встречи: на
        // телефоне саммери не считается — его принесёт синхронизация.
        m.meetingSummaryBox.visibility = visibility(open.summary.isNotEmpty())
        if (open.summary.isNotEmpty()) {
            val rendered = renderSummaryText(open.summary)
            if (m.meetingSummaryText.text.toString() != rendered.toString()) {
                m.meetingSummaryText.text = rendered
            }
        }
        m.meetingMore.visibility = visibility(open.isDone || (!working && hasAudio))
        // Звук есть и у нерасшифрованной встречи — лишь бы работа по ней
        // не шла и файл был на месте.

        segments.setLabels(
            (0 until open.speakers).associateWith {
                MeetingStore.speakerLabel(this, open, it)
            }
        )

        // Таймлайн перечитывается только когда мог измениться: JSON у
        // двухчасовой встречи немаленький, а перерисовка идёт каждые 600 мс.
        val key = open.id to open.state + (percent ?: -1) + "s${open.speakers}u${open.updated}"
        if (shownTranscript != key) {
            // Открыли другую встречу — RecyclerView хранит прокрутку старой.
            val switched = shownTranscript?.first != open.id
            shownTranscript = key
            detailSegments = MeetingStore.loadTranscript(this, open.id)
            segments.submit(detailSegments)
            if (switched) {
                m.meetingTimeline.scrollToPosition(0)
                stagger(m.meetingTimeline)
            }
        }

        m.meetingReview.visibility = visibility(open.speakers > 0 && detailSegments.any { it.speaker == null })
        // Карточка расшифровки: первые реплики, целиком — листом.
        m.meetingTranscriptBox.visibility = visibility(detailSegments.isNotEmpty())
        val preview = detailSegments.take(4).joinToString(" ") { it.text }
        if (m.meetingTranscriptPreview.text.toString() != preview) {
            m.meetingTranscriptPreview.text = preview
        }

        // Пришли из общего поиска — подставляем слово и ведём к месту.
        val wanted = pendingFind
        if (wanted != null) {
            pendingFind = null
            val index = pendingIndex
            pendingIndex = null
            // Из общего поиска — сразу в расшифровку, к найденному месту.
            if (wanted.isNotBlank() || index != null) showTranscriptSheet(animate = false)
            if (m.meetingFind.text?.toString() != wanted) {
                // Слушатель поля сам пересчитает совпадения.
                m.meetingFind.setText(wanted)
            } else {
                applyFind(jump = index == null)
            }
            index?.let { jumpToSegment(it) }
            if (index != null) {
                findIndex = findMatches.indexOf(index)
                m.meetingFindCount.text = if (findIndex >= 0) {
                    getString(R.string.find_position, findIndex + 1, findMatches.size)
                } else {
                    m.meetingFindCount.text
                }
            }
        }
    }

    /**
     * Список встреч с учётом поиска, папки и режима выбора.
     *
     * Поиск и папка прячутся, пока встреч нет вовсе: пустой экран не должен
     * предлагать фильтровать пустоту.
     */
    private fun renderMeetingList() {
        val m = ui.pageMeetings
        val all = MeetingStore.all(this)
        // Отметки могли устареть: встречу удалили пачкой или из детали.
        selection.retainAll(all.map { it.id }.toSet())

        val query = meetingQuery.trim()
        val hits = if (query.isBlank()) emptyList() else MeetingStore.search(this, query)
        val found = if (query.isBlank()) all else hits.map { it.meeting }
        val items = when (projectFilter) {
            null -> found
            NO_PROJECT -> found.filter { it.project == null }
            else -> found.filter { it.project == projectFilter }
        }
        val hitsById = hits.associateBy { it.meeting.id }

        // Список перечитывается каждые 600 мс, пока вкладка открыта, но
        // отдавать его адаптеру заново нужно, только если что-то изменилось:
        // notifyDataSetChanged пересобирает карточки и отменяет начатое на
        // них долгое нажатие — режим выбора просто не успевал включиться.
        val key = buildString {
            for (item in items) {
                append(item.id).append(item.state).append(item.speakers)
                append(item.project).append(MeetingService.progress[item.id]).append(';')
            }
            append('|').append(selection.sorted().joinToString(","))
            append('|').append(query)
            append('|').append(hitsById.keys.sorted().joinToString(","))
        }
        if (key != shownMeetingList) {
            shownMeetingList = key
            meetings.selected = selection.toSet()
            meetings.submit(items, hitsById, query)
        }

        val selecting = selection.isNotEmpty()
        // Во время записи кнопка «стоп» остаётся на месте даже в режиме
        // выбора: спрятать единственный способ остановить запись нельзя.
        m.meetingTools.visibility =
            visibility(!selecting || MeetingService.recordingId != null)
        m.selectionPanel.visibility = visibility(selecting)
        m.selectionCount.text = getString(R.string.selected_count, selection.size)
        // Панель забирает место у кнопки записи — появление подсказывает, что
        // это смена состояния экрана, а не подмена интерфейса рывком.
        if (selecting != selectionShown) {
            selectionShown = selecting
            if (selecting) enterPage(m.selectionPanel)
        }

        val hasMeetings = all.isNotEmpty()
        m.meetingSearch.visibility = visibility(hasMeetings && !selecting)
        m.meetingFilters.visibility = visibility(hasMeetings && !selecting)
        m.filterProject.text = buildString {
            append(
                when (projectFilter) {
                    null -> getString(R.string.project_all)
                    NO_PROJECT -> getString(R.string.project_none)
                    else -> MeetingStore.projectName(this@MainActivity, projectFilter)
                        ?: getString(R.string.project_all)
                }
            )
            append(" ▾")
        }
        val aiProject = MeetingStore.projects(this).firstOrNull { it.id == projectFilter }
        val aiEnabled = aiProject?.let { AiAccess.grant(this,it.id).enabled } ?: false
        m.projectAiAccess.visibility = visibility(aiProject != null && !selecting)
        m.projectAiAccess.text = getString(if (aiEnabled) R.string.ai_enabled else R.string.ai_connect)
        m.filterProject.setTextColor(getColor(if (aiEnabled) R.color.ai_purple else R.color.ink))
        if (aiEnabled) m.filterProject.text = "${m.filterProject.text} · ${getString(R.string.ai_badge)}"
        // Подчёркивание — только у включённого фильтра, как в каталоге.
        m.filterProject.setBackgroundResource(
            if (projectFilter != null) R.drawable.bg_tab_active else 0
        )
        m.searchSummary.text = when {
            query.isBlank() -> ""
            items.isEmpty() -> getString(R.string.search_nothing)
            else -> getString(R.string.search_hits, items.size)
        }

        m.meetingsEmpty.visibility =
            visibility(items.isEmpty() && query.isBlank() && projectFilter == null)
    }

    /**
     * Число говорящих сильно помогает кластеризации — спрашиваем всегда.
     * Нижний лист вместо центрального диалога: варианты под пальцем.
     */
    private fun chooseDiarize() {
        val id = openMeetingId ?: return
        val sheet = BottomSheetDialog(this)
        val view = layoutInflater.inflate(R.layout.sheet_speakers, null)
        view.findViewById<TextView>(R.id.sheetHint).apply {
            visibility = View.VISIBLE
            val hint = if (BuildConfig.NEMOTRON_DIARIZATION) R.string.diarize_manual_download_hint else R.string.diarize_download_hint
            text = (if (Diarizer.modelsReady(this@MainActivity)) "" else getString(hint) + "\n\n") + getString(R.string.speaker_rerun_hint)
        }

        val box = view.findViewById<LinearLayout>(R.id.sheetOptions)
        val options = listOf(
            R.string.diarize_auto to 0,
            R.string.diarize_one to 1,
            R.string.diarize_two to 2,
            R.string.diarize_three to 3,
            R.string.diarize_four to 4,
            R.string.diarize_five to 5,
        )
        for ((title, count) in options) {
            val row = layoutInflater
                .inflate(R.layout.item_sheet_option, box, false) as TextView
            row.text = if (count == 0 && BuildConfig.NEMOTRON_DIARIZATION) {
                getString(title) + " · NVIDIA Nemotron 3"
            } else getString(title)
            row.setOnClickListener {
                sheet.dismiss()
                MeetingService.diarize(this, id, count)
                renderMeetings()
            }
            box.addView(row)
        }

        sheet.setContentView(view)
        // Фон рисует наша разметка со скруглённым верхом, контейнер — прозрачный.
        (view.parent as? View)?.setBackgroundColor(0)
        view.setBackgroundResource(R.drawable.bg_sheet)
        sheet.show()
    }

    private fun assignSegmentSpeaker(index: Int, expected: MeetingSegment) {
        val id = openMeetingId ?: return
        val meeting = MeetingStore.load(this, id) ?: return
        if (MeetingService.progress.containsKey(id)) return
        val options = listOf(getString(R.string.speaker_unknown)) +
            (0 until meeting.speakers).map { MeetingStore.speakerLabel(this, meeting, it) }
        MaterialAlertDialogBuilder(this).setTitle(R.string.speaker_assign)
            .setItems(options.toTypedArray()) { _, chosen ->
                val saved = runCatching {
                    check(!MeetingService.progress.containsKey(id))
                    val current = MeetingStore.loadTranscript(this, id).toMutableList()
                    check(current.getOrNull(index) == expected)
                    TranscriptFiles.Draft(MeetingStore.dir(this, id))
                    current[index] = expected.copy(speaker = (chosen - 1).takeIf { it >= 0 }, voices = emptyList(), speakerReview = chosen == 0)
                    MeetingStore.saveTranscript(this, id, current)
                    // Touch metadata so open windows and sync see the correction.
                    MeetingStore.load(this, id)?.let { MeetingStore.save(this, it) }
                }
                shownTranscript = null
                renderMeetings()
                Snackbar.make(ui.root, if (saved.isSuccess) R.string.speaker_saved else R.string.speaker_save_failed, Snackbar.LENGTH_LONG).show()
            }.setNegativeButton(R.string.cancel, null).show()
    }

    private fun playMeetingAt(seconds: Float?) {
        val id = openMeetingId ?: return
        val file = MeetingStore.audioFile(this, id)
        if (!file.isFile) {
            Snackbar.make(ui.root, R.string.history_no_audio, Snackbar.LENGTH_SHORT).show()
            return
        }
        if (meetingPlayingId == id) {
            if (!meetingPlayerReady) return
            player?.let {
                if (seconds != null) { it.seekTo((seconds * 1000).toInt()); it.start() }
                else if (it.isPlaying) it.pause() else it.start()
            }
            return
        }
        stopPlayback()
        meetingPlayingId = id
        try {
            val next = MediaPlayer()
            player = next
            next.setDataSource(file.absolutePath)
            next.setOnErrorListener { _, _, _ ->
                stopPlayback()
                Snackbar.make(ui.root, R.string.meeting_play_failed, Snackbar.LENGTH_LONG).show()
                true
            }
            next.setOnPreparedListener { ready ->
                if (player !== ready || meetingPlayingId != id) return@setOnPreparedListener
                meetingPlayerReady = true
                ready.playbackParams = ready.playbackParams.setSpeed(meetingSpeed)
                ready.seekTo(((seconds ?: 0f) * 1000).toInt())
                ready.start()
                meetingPlaybackJob = lifecycleScope.launch {
                    while (meetingPlayingId == id && meetingPlayerReady) {
                        val m = ui.pageMeetings
                        m.meetingPosition.text = MeetingStore.clockLabel(ready.currentPosition / 1000f)
                        segments.setPlaybackTime(ready.currentPosition / 1000f)
                        m.meetingSeek.progress = (ready.currentPosition.toLong() * 1000 / ready.duration.coerceAtLeast(1)).toInt()
                        m.meetingPlay.setText(if (ready.isPlaying) R.string.meeting_pause_audio else R.string.meeting_play)
                        delay(250)
                    }
                }
            }
            next.setOnCompletionListener { stopPlayback() }
            next.prepareAsync()
        } catch (_: Exception) {
            stopPlayback()
            Snackbar.make(ui.root, R.string.meeting_play_failed, Snackbar.LENGTH_LONG).show()
        }
    }

    /** Тап по заголовку говорящего в таймлайне — дать человеку имя. */
    private fun renameSpeaker(speaker: Int) {
        val meeting = openMeetingId?.let { MeetingStore.load(this, it) } ?: return
        val input = EditText(this).apply {
            setText(meeting.speakerNames[speaker].orEmpty())
            hint = getString(R.string.speaker_rename_hint)
        }
        MaterialAlertDialogBuilder(this)
            .setTitle(R.string.speaker_rename_title)
            .setView(input)
            .setPositiveButton(R.string.save) { _, _ ->
                val name = input.text.toString().trim()
                val names = meeting.speakerNames.toMutableMap()
                names[speaker] = name
                MeetingStore.save(this, meeting.copy(speakerNames = names))
                renderMeetings()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun renameMeeting(id: Long? = openMeetingId) {
        val meeting = id?.let { MeetingStore.load(this, it) } ?: return
        val input = EditText(this).apply {
            setText(meeting.title.ifBlank { MeetingStore.displayTitle(context, meeting) })
            setSelectAllOnFocus(true)
        }
        MaterialAlertDialogBuilder(this)
            .setTitle(R.string.meeting_rename_title)
            .setView(input)
            .setPositiveButton(R.string.save) { _, _ ->
                MeetingStore.save(this, meeting.copy(title = input.text.toString().trim()))
                renderMeetings()
                if (ui.drawer.isDrawerOpen(GravityCompat.START)) renderDrawer()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    /**
     * Текст встречи в системный лист «Поделиться»: переслать человеку или
     * закинуть во внешнюю нейросеть — осознанный шаг пользователя, само
     * приложение в интернет ничего не отправляет.
     */
    private fun shareMeetingText(id: Long? = openMeetingId) {
        val meeting = id?.let { MeetingStore.load(this, it) } ?: return
        val text = buildString {
            appendLine(MeetingStore.displayTitle(this@MainActivity, meeting))
            if (meeting.summary.isNotEmpty()) {
                appendLine()
                appendLine(meeting.summary.trim())
            }
            appendLine()
            var previous: Int? = null
            for (s in MeetingStore.loadTranscript(this@MainActivity, meeting.id)) {
                if (s.speaker != null && s.speaker != previous) {
                    appendLine(MeetingStore.speakerLabel(this@MainActivity, meeting, s.speaker))
                }
                if (s.speaker == null && (s.speakerReview || meeting.speakers > 0 || s.voices.isNotEmpty())) {
                    appendLine(getString(if (s.voices.size > 1) R.string.speaker_mixed else R.string.speaker_unknown))
                }
                previous = s.speaker
                appendLine("${MeetingStore.clockLabel(s.start)}  ${s.text}")
            }
        }.trimEnd()
        if (text.isBlank()) return
        startActivity(
            Intent.createChooser(
                Intent(Intent.ACTION_SEND)
                    .setType("text/plain")
                    .putExtra(Intent.EXTRA_TEXT, text),
                getString(R.string.meeting_share_text),
            )
        )
    }

    /** Меню открытой встречи — одним листом вместо ряда кнопок. */
    private fun meetingActions() {
        val meeting = openMeetingId?.let { MeetingStore.load(this, it) } ?: return
        val working = MeetingService.phase.containsKey(meeting.id)
        val hasAudio = MeetingStore.audioFile(this, meeting.id).exists() &&
            meeting.id != MeetingService.recordingId
        val options = buildList {
            if (meeting.isDone) {
                add(SheetOption("copy", getString(R.string.copy), R.drawable.ic_copy))
                add(SheetOption("share", getString(R.string.meeting_share_text), R.drawable.ic_share))
                add(SheetOption("export", getString(R.string.meeting_export), R.drawable.ic_download))
                add(SheetOption.DIVIDER)
                add(SheetOption("transcript", getString(R.string.transcript_title), R.drawable.ic_text_lines))
                if (meeting.mindmap != null) add(SheetOption("mindmap", getString(R.string.recording_map), R.drawable.ic_mindmap))
                if (meeting.summary.isNotBlank()) {
                    add(SheetOption("summary", getString(R.string.meeting_summary), R.drawable.ic_text_lines))
                }
                if (hasAudio && !working) {
                    add(SheetOption("speakers", getString(R.string.meeting_diarize), R.drawable.ic_people))
                }
                add(SheetOption.DIVIDER)
            }
            if (hasAudio && !working) {
                add(SheetOption("audio", getString(R.string.meeting_save_audio), R.drawable.ic_waveform))
            }
            add(SheetOption("rename", getString(R.string.sheet_rename), R.drawable.ic_edit))
            if (!working) {
                add(SheetOption.DIVIDER)
                add(SheetOption("delete", getString(R.string.meeting_delete), R.drawable.ic_trash, danger = true))
            }
        }
        actionSheet(MeetingStore.displayTitle(this, meeting), options) { value ->
            when (value) {
                "copy" -> copyMeeting()
                "share" -> shareMeetingText()
                "export" -> exportSheet()
                "transcript" -> showTranscriptSheet()
                "mindmap" -> startActivity(Intent(this, RecordingMapActivity::class.java).putExtra("meeting",meeting.id))
                "summary" -> showSummarySheet()
                "speakers" -> chooseDiarize()
                "audio" -> saveMeetingAudio()
                "rename" -> renameMeeting()
                "delete" -> deleteMeeting()
            }
        }
    }

    /** Расшифровка целиком — лист поверх экрана встречи, с поиском внутри. */
    private fun showTranscriptSheet(animate: Boolean = true) {
        val sheet = ui.pageMeetings.meetingTranscriptSheet
        if (sheet.visibility == View.VISIBLE) return
        sheet.visibility = View.VISIBLE
        if (animate && motionOn()) {
            val from = sheet.height.toFloat().takeIf { it > 0 }
                ?: resources.displayMetrics.heightPixels.toFloat()
            sheet.translationY = from
            sheet.animate().translationY(0f).setDuration(280)
                .setInterpolator(android.view.animation.DecelerateInterpolator()).start()
        } else {
            sheet.translationY = 0f
        }
    }

    /**
     * Смахнуть лист расшифровки вниз, как системный: он едет за пальцем, и
     * если его утащили дальше четверти высоты или резко бросили — уходит,
     * иначе возвращается на место.
     */
    @android.annotation.SuppressLint("ClickableViewAccessibility")
    private fun dragToDismiss(grip: View) {
        val sheet = ui.pageMeetings.meetingTranscriptSheet
        val slop = android.view.ViewConfiguration.get(this).scaledTouchSlop
        var startY = 0f
        var dragging = false
        var tracker: android.view.VelocityTracker? = null
        grip.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                android.view.MotionEvent.ACTION_DOWN -> {
                    startY = event.rawY
                    dragging = false
                    tracker = android.view.VelocityTracker.obtain().also { it.addMovement(event) }
                    true
                }
                android.view.MotionEvent.ACTION_MOVE -> {
                    tracker?.addMovement(event)
                    val dy = event.rawY - startY
                    if (!dragging && dy > slop) dragging = true
                    if (dragging) sheet.translationY = dy.coerceAtLeast(0f)
                    true
                }
                android.view.MotionEvent.ACTION_UP, android.view.MotionEvent.ACTION_CANCEL -> {
                    tracker?.computeCurrentVelocity(1000)
                    val velocity = tracker?.yVelocity ?: 0f
                    tracker?.recycle()
                    tracker = null
                    val far = sheet.translationY > sheet.height * 0.25f
                    if (dragging && (far || velocity > 1500f)) {
                        hideTranscriptSheet()
                    } else {
                        sheet.animate().translationY(0f).setDuration(180).start()
                    }
                    true
                }
                else -> false
            }
        }
    }

    private fun hideTranscriptSheet(animate: Boolean = true) {
        if (meetingPlayingId != null) stopPlayback()
        val sheet = ui.pageMeetings.meetingTranscriptSheet
        if (sheet.visibility != View.VISIBLE) return
        if (animate && motionOn()) {
            sheet.animate().translationY(sheet.height.toFloat()).setDuration(220)
                .withEndAction {
                    sheet.visibility = View.GONE
                    sheet.translationY = 0f
                }.start()
        } else {
            sheet.visibility = View.GONE
        }
    }

    /** Саммери целиком — нижним листом во весь экран, с копированием и экспортом. */
    private fun showSummarySheet() {
        val meeting = openMeetingId?.let { MeetingStore.load(this, it) } ?: return
        if (meeting.summary.isBlank()) return
        val sheet = com.google.android.material.bottomsheet.BottomSheetDialog(this)
        val view = layoutInflater.inflate(R.layout.sheet_summary, null)
        view.findViewById<TextView>(R.id.summaryText).text = renderSummaryText(meeting.summary)
        view.findViewById<View>(R.id.summaryCopy).setOnClickListener {
            getSystemService(android.content.ClipboardManager::class.java)
                .setPrimaryClip(android.content.ClipData.newPlainText("Sol Flow", meeting.summary))
            Snackbar.make(ui.root, R.string.summary_copied, Snackbar.LENGTH_SHORT).show()
            sheet.dismiss()
        }
        view.findViewById<View>(R.id.summaryShare).setOnClickListener {
            sheet.dismiss()
            shareSummary()
        }
        view.findViewById<View>(R.id.summaryExport).setOnClickListener {
            sheet.dismiss()
            exportSummary(meeting.id)
        }
        sheet.setContentView(view)
        (view.parent as? View)?.setBackgroundColor(0)
        view.setBackgroundResource(R.drawable.bg_sheet)
        // Во весь экран сразу: саммери — текст на страницу, а не пара строк.
        val height = (resources.displayMetrics.heightPixels * 0.92f).toInt()
        view.layoutParams = view.layoutParams?.apply { this.height = height }
            ?: ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, height)
        sheet.behavior.peekHeight = height
        sheet.behavior.skipCollapsed = true
        sheet.behavior.state = com.google.android.material.bottomsheet.BottomSheetBehavior.STATE_EXPANDED
        sheet.show()
    }

    /** Экспорт: одна кнопка, форматы — листом; саммери и звук отдельными блоками. */
    private fun exportSheet(id: Long? = openMeetingId) {
        val meeting = id?.let { MeetingStore.load(this, it) } ?: return
        val hasAudio = id == openMeetingId && MeetingStore.audioFile(this, meeting.id).exists() &&
            meeting.id != MeetingService.recordingId && !MeetingService.phase.containsKey(meeting.id)
        val options = buildList {
            add(SheetOption("txt", getString(R.string.export_as, ".txt"), R.drawable.ic_file))
            add(SheetOption("md", getString(R.string.export_as, ".md"), R.drawable.ic_file))
            add(SheetOption("pdf", getString(R.string.export_as, ".pdf"), R.drawable.ic_file))
            add(SheetOption("docx", getString(R.string.export_as, ".docx"), R.drawable.ic_file))
            if (meeting.summary.isNotBlank()) {
                add(SheetOption.DIVIDER)
                add(SheetOption("summary", getString(R.string.export_summary), R.drawable.ic_text_lines))
            }
            if (hasAudio) {
                add(SheetOption.DIVIDER)
                add(SheetOption("wav", getString(R.string.meeting_save_audio), R.drawable.ic_waveform))
            }
        }
        actionSheet(getString(R.string.meeting_export), options) { value ->
            when (value) {
                "txt" -> exportMeeting(ExportFormat.TXT, meeting.id)
                "md" -> exportMeeting(ExportFormat.MD, meeting.id)
                "pdf" -> exportMeeting(ExportFormat.PDF, meeting.id)
                "docx" -> exportMeeting(ExportFormat.DOCX, meeting.id)
                "summary" -> exportSummary(meeting.id)
                "wav" -> saveMeetingAudio()
            }
        }
    }

    /** Только саммери — в системный лист «Поделиться», с названием встречи. */
    private fun shareSummary() {
        val meeting = openMeetingId?.let { MeetingStore.load(this, it) } ?: return
        if (meeting.summary.isBlank()) return
        val text = MeetingStore.displayTitle(this, meeting) + "\n\n" + meeting.summary.trim()
        startActivity(
            Intent.createChooser(
                Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text),
                getString(R.string.summary_share),
            )
        )
    }

    /** Саммери отдельным файлом — тем же путём в Загрузки, что и расшифровка. */
    private fun exportSummary(id: Long? = openMeetingId) {
        val meeting = id?.let { MeetingStore.load(this, it) } ?: return
        lifecycleScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { MeetingExport.saveSummary(this@MainActivity, meeting) }
            }
            result.fold(
                onSuccess = { export ->
                    Snackbar.make(ui.root, getString(R.string.export_done, export.name), Snackbar.LENGTH_LONG)
                        .show()
                },
                onFailure = {
                    Snackbar.make(ui.root, R.string.export_failed, Snackbar.LENGTH_LONG).show()
                },
            )
        }
    }

    private fun copyMeeting() {
        val meeting = openMeetingId?.let { MeetingStore.load(this, it) } ?: return
        val text = buildString {
            var previous: Int? = null
            for (s in MeetingStore.loadTranscript(this@MainActivity, meeting.id)) {
                if (s.speaker != null && s.speaker != previous) {
                    if (isNotEmpty()) appendLine()
                    appendLine(MeetingStore.speakerLabel(this@MainActivity, meeting, s.speaker))
                }
                if (s.speaker == null && (s.speakerReview || meeting.speakers > 0 || s.voices.isNotEmpty())) {
                    appendLine(getString(if (s.voices.size > 1) R.string.speaker_mixed else R.string.speaker_unknown))
                }
                previous = s.speaker
                appendLine("${MeetingStore.clockLabel(s.start)}  ${s.text}")
            }
        }.trimEnd()
        copyToClipboard(text)
    }

    private fun showTrash() { startActivity(Intent(this, TrashActivity::class.java)) }
    private fun moveToTrash(id: Long): Boolean = runCatching { MeetingStore.delete(this,id) }
        .onFailure { Snackbar.make(ui.root,it.message ?: it.toString(),Snackbar.LENGTH_LONG).show() }.isSuccess

    private fun deleteMeeting(id: Long? = openMeetingId) {
        if (id == null) return
        MaterialAlertDialogBuilder(this)
            .setMessage(R.string.meeting_delete_confirm)
            .setPositiveButton(R.string.meeting_delete) { _, _ ->
                moveToTrash(id)
                if (openMeetingId == id) openMeetingId = null
                renderMeetings()
                if (ui.drawer.isDrawerOpen(GravityCompat.START)) renderDrawer()
            }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    private fun exportMeeting(format: ExportFormat, id: Long? = openMeetingId) {
        val meeting = id?.let { MeetingStore.load(this, it) } ?: return
        lifecycleScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    MeetingExport.save(
                        this@MainActivity, meeting,
                        MeetingStore.loadTranscript(this@MainActivity, meeting.id),
                        format,
                    )
                }
            }
            result.fold(
                onSuccess = { export ->
                    val bar = Snackbar.make(
                        ui.root,
                        getString(R.string.export_done, export.name),
                        Snackbar.LENGTH_LONG,
                    )
                    if (export.uri != null) {
                        bar.setAction(R.string.export_open) {
                            runCatching {
                                startActivity(
                                    Intent(Intent.ACTION_VIEW)
                                        .setDataAndType(export.uri, format.mime)
                                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                )
                            }
                        }
                    }
                    bar.show()
                },
                onFailure = {
                    Snackbar.make(ui.root, R.string.export_failed, Snackbar.LENGTH_LONG).show()
                },
            )
        }
    }

    // --- разрешения и плавающая кнопка ------------------------------------

    /** granted == null — состояние узнать нечем (фирменный автозапуск). */
    private data class Permission(
        val title: Int,
        val hint: CharSequence,
        val granted: Boolean?,
        val request: () -> Unit,
    )

    private fun permissions(): List<Permission> = buildList {
        add(Permission(R.string.perm_mic, getString(R.string.perm_mic_hint), hasMic()) {
            askMic.launch(Manifest.permission.RECORD_AUDIO)
        })
        add(Permission(R.string.perm_overlay, getString(R.string.perm_overlay_hint), hasOverlay()) {
            startActivity(
                Intent(
                    Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                    Uri.parse("package:$packageName"),
                )
            )
        })
        add(
            Permission(
                R.string.perm_accessibility,
                getString(R.string.perm_accessibility_hint),
                HandyAccessibilityService.isGranted(this@MainActivity),
            ) { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            add(Permission(R.string.perm_notifications, getString(R.string.perm_notifications_hint), hasNotifications()) {
                askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
            })
        }
        // Без снятия ограничений система через какое-то время выгружает
        // приложение вместе с кнопкой — именно так она и «пропадала сама».
        add(Permission(R.string.perm_battery, getString(R.string.perm_battery_hint), ignoresBatteryOptimizations()) {
            runCatching {
                startActivity(
                    Intent(
                        Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                        Uri.parse("package:$packageName"),
                    )
                )
            }
        })
        // Автозапуск живёт в фирменной оболочке, и прочитать его состояние
        // системными средствами нельзя — поэтому просто ведём в нужный экран.
        add(
            Permission(
                R.string.perm_autostart,
                getString(R.string.perm_autostart_hint, deviceMaker()),
                null,
            ) { openAutostartScreen() }
        )
    }

    /**
     * Имя производителя для текста карточки. У каждой оболочки свой экран
     * автозапуска и свои правила, поэтому подставляем то, что написано на
     * самом телефоне, а не зашитый бренд.
     */
    private fun deviceMaker(): String {
        val maker = Build.MANUFACTURER?.trim().orEmpty()
        if (maker.isEmpty()) return getString(R.string.this_phone)
        return maker.replaceFirstChar { it.uppercase() }
    }

    /**
     * Фирменные экраны автозапуска разных оболочек. Проверяем по очереди и
     * открываем первый существующий; если своего экрана нет (так у Samsung и
     * у чистого Android), ведём в настройки приложения, где лежат ограничения
     * фоновой работы.
     */
    private fun autostartCandidates() = listOf(
        // Xiaomi, Redmi, POCO
        "com.miui.securitycenter" to "com.miui.permcenter.autostart.AutoStartManagementActivity",
        // Samsung: раздел ухода за батареей
        "com.samsung.android.lool" to "com.samsung.android.sm.ui.battery.BatteryActivity",
        // Huawei, Honor
        "com.huawei.systemmanager" to "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
        // Oppo, Realme
        "com.coloros.safecenter" to "com.coloros.safecenter.permission.startup.StartupAppListActivity",
        // Vivo
        "com.vivo.permissionmanager" to "com.vivo.permissionmanager.activity.BgStartUpManagerActivity",
        // OnePlus
        "com.oneplus.security" to "com.oneplus.security.chainlaunch.view.ChainLaunchAppListActivity",
    )

    private fun openAutostartScreen() {
        for ((pkg, activity) in autostartCandidates()) {
            val intent = Intent().setComponent(ComponentName(pkg, activity))
            if (packageManager.resolveActivity(intent, 0) != null) {
                if (runCatching { startActivity(intent) }.isSuccess) return
            }
        }
        runCatching {
            startActivity(
                Intent(
                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.parse("package:$packageName"),
                )
            )
        }
    }

    private fun ignoresBatteryOptimizations(): Boolean =
        (getSystemService(Context.POWER_SERVICE) as PowerManager)
            .isIgnoringBatteryOptimizations(packageName)

    private fun renderPermissions() {
        val items = permissions()
        // Автозапуск в счёт не идёт: его состояние оболочка не сообщает,
        // иначе список никогда бы не свернулся.
        val allGranted = items.none { it.granted == false }

        val summary = ui.pageDictation.permissionsSummary
        summary.visibility = visibility(allGranted)
        summary.setText(R.string.perm_all_done)
        summary.setOnClickListener {
            permissionsExpanded = !permissionsExpanded
            renderPermissions()
        }

        val container = ui.pageDictation.permissions
        container.visibility = visibility(!allGranted || permissionsExpanded)
        container.removeAllViews()
        if (allGranted && !permissionsExpanded) {
            renderBubbleToggle()
            return
        }

        for (p in items) {
            val row = LayoutInflater.from(this)
                .inflate(R.layout.item_permission, container, false)
            row.findViewById<TextView>(R.id.title).setText(p.title)
            row.findViewById<TextView>(R.id.hint).text = p.hint
            val granted = p.granted == true
            row.findViewById<View>(R.id.bullet).visibility = visibility(granted)
            row.findViewById<TextView>(R.id.done).visibility = visibility(granted)
            row.findViewById<MaterialButton>(R.id.grant).apply {
                visibility = visibility(!granted)
                setText(if (p.granted == null) R.string.perm_open else R.string.perm_grant)
                setOnClickListener { p.request() }
            }
            container.addView(row)
        }
        renderBubbleToggle()
    }

    private fun renderBubbleToggle() {
        val running = DictationService.running
        ui.pageDictation.bubbleToggle.setText(
            if (running) R.string.bubble_disable else R.string.bubble_enable
        )
        // Без показа поверх окон кнопку просто негде рисовать.
        ui.pageDictation.bubbleToggle.isEnabled = running || (hasMic() && hasOverlay())

        // Кнопка работает, но текст идёт мимо поля — это надо показать заметно,
        // иначе выглядит как поломка распознавания.
        val degraded = running && !HandyAccessibilityService.isGranted(this)
        ui.pageDictation.degradedWarning.visibility = visibility(degraded)
    }

    private fun toggleBubble() {
        if (DictationService.running) {
            DictationService.stop(this)
        } else {
            DictationService.start(this)
        }
        // Состояние подхватит watchState — отдельная задержка не нужна.
    }

    private fun hasMic() = ContextCompat.checkSelfPermission(
        this, Manifest.permission.RECORD_AUDIO
    ) == PackageManager.PERMISSION_GRANTED

    private fun hasOverlay() = Settings.canDrawOverlays(this)

    private fun hasNotifications() =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(
                this, Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED

    // --- история ---------------------------------------------------------

    private fun setupHistory() {
        history = HistoryAdapter(
            onTap = { copyToClipboard(it.text) },
            onPlay = { togglePlayback(it) },
            onRetry = { retranscribe(it) },
            onDelete = { deleteTranscript(it) },
        )
        ui.pageHistory.historyList.layoutManager = LinearLayoutManager(this)
        ui.pageHistory.historyList.adapter = history
        ui.pageHistory.historyClear.setOnClickListener {
            stopPlayback()
            TranscriptStore.clear(this)
            refreshHistory()
        }
    }

    /**
     * Плеер один на весь список: играть две диктовки одновременно незачем,
     * а звук, оставшийся за свёрнутым экраном, — верный способ напугать.
     */
    private fun togglePlayback(item: Transcript) {
        if (history.playingAt == item.at) {
            stopPlayback()
            return
        }
        val file = TranscriptStore.audioFile(this, item.at)
        if (!file.exists()) {
            Snackbar.make(ui.root, R.string.history_no_audio, Snackbar.LENGTH_SHORT).show()
            return
        }
        stopPlayback()
        val started = runCatching {
            player = MediaPlayer().apply {
                setDataSource(file.absolutePath)
                setOnCompletionListener { stopPlayback() }
                prepare()
                start()
            }
        }.isSuccess
        history.playingAt = if (started) item.at else null
    }

    private fun stopPlayback() {
        meetingPlaybackJob?.cancel()
        meetingPlaybackJob = null
        meetingPlayingId = null
        meetingPlayerReady = false
        if (::segments.isInitialized) segments.setPlaybackTime(null)
        if (::ui.isInitialized) ui.pageMeetings.meetingPlay.setText(R.string.meeting_play)
        player?.let {
            runCatching { it.stop() }
            it.release()
        }
        player = null
        history.playingAt = null
    }

    /**
     * Расшифровать заново — тем, что стоит активной моделью сейчас. Смысл в
     * этом и есть: быстрая модель ошиблась, ставим точную и переспрашиваем.
     */
    private fun retranscribe(item: Transcript) {
        val file = TranscriptStore.audioFile(this, item.at)
        if (!file.exists()) {
            Snackbar.make(ui.root, R.string.history_no_audio, Snackbar.LENGTH_SHORT).show()
            return
        }
        stopPlayback()
        val bar = Snackbar.make(ui.root, R.string.history_retrying, Snackbar.LENGTH_INDEFINITE)
        bar.show()
        lifecycleScope.launch {
            val pcm = withContext(Dispatchers.IO) {
                WavReader(file).use { it.read(0, it.totalSamples.toInt()) }
            }
            val recognized = LiveDictation.recognize(this@MainActivity, pcm, null)
            val ready = recognized.modelReady
            val text = recognized.text
            bar.dismiss()
            if (text.isBlank()) {
                Snackbar.make(
                    ui.root,
                    if (ready) R.string.nothing_heard else R.string.no_model,
                    Snackbar.LENGTH_SHORT,
                ).show()
                return@launch
            }
            TranscriptStore.updateText(this@MainActivity, item.at, text)
            refreshHistory()
            Snackbar.make(
                ui.root,
                getString(R.string.history_retried, text.take(60)),
                Snackbar.LENGTH_SHORT,
            ).show()
        }
    }

    private fun deleteTranscript(item: Transcript) {
        if (history.playingAt == item.at) stopPlayback()
        TranscriptStore.remove(this, item.at)
        refreshHistory()
    }

    private fun refreshHistory() {
        val items = TranscriptStore.all(this)
        history.submit(this, items)
        ui.pageHistory.historyEmpty.visibility = visibility(items.isEmpty())
        ui.pageHistory.historyClear.visibility = visibility(items.isNotEmpty())
    }

    // --- каталог моделей --------------------------------------------------

    private fun setupModels() {
        models = ModelAdapter(::onModelTapped, { _, file ->
            // Переключение обычной модели прямо из списка, без окна загрузки.
            selectCatalogModel(file.filename)
        }, ::onStreamingModelAction)
        ui.pageModels.modelList.layoutManager = LinearLayoutManager(this)
        ui.pageModels.modelList.adapter = models

        // Отмена всех идущих загрузок прямо со страницы, не только из шторки.
        ui.pageModels.progressCancel.setOnClickListener {
            DownloadService.progress.keys.toList().forEach {
                DownloadService.cancel(this, it)
            }
            Toast.makeText(this, R.string.download_cancelled, Toast.LENGTH_SHORT).show()
            renderDownloadSummary()
        }
        ui.pageModels.filterLanguage.setOnClickListener { chooseLanguage() }
        ui.pageModels.filterDownloaded.setOnClickListener {
            onlyDownloaded = !onlyDownloaded
            renderFilters()
        }
        clearableSearch(ui.pageModels.modelSearch)
        ui.pageModels.modelSearch.addTextChangedListener(object : TextWatcher {
            override fun afterTextChanged(s: Editable?) {
                modelQuery = s?.toString().orEmpty()
                refreshModels()
            }
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
        })
        renderFilters()
    }

    private fun renderFilters() {
        val language = Catalog.languages(this).firstOrNull { it.code == languageFilter }
        ui.pageModels.filterLanguage.text = buildString {
            append(language?.name?.replaceFirstChar { it.uppercase() }
                ?: getString(R.string.filter_all_languages))
            append(" ▾")
        }
        ui.pageModels.filterLanguage.setTextColor(getColor(R.color.ink))
        // Подчёркивание — только у включённого фильтра, как в меню на сайте.
        ui.pageModels.filterLanguage.setBackgroundResource(
            if (languageFilter != null) R.drawable.bg_tab_active else 0
        )

        ui.pageModels.filterDownloaded.setTextColor(
            getColor(if (onlyDownloaded) R.color.ink else R.color.fog)
        )
        ui.pageModels.filterDownloaded.setBackgroundResource(
            if (onlyDownloaded) R.drawable.bg_tab_active else 0
        )
        refreshModels()
    }

    /** Список языков с поиском: их больше сотни, вкладками не обойтись. */
    private fun chooseLanguage() {
        val view = layoutInflater.inflate(R.layout.dialog_languages, null)
        val list = view.findViewById<LinearLayout>(R.id.languageList)
        val search = view.findViewById<EditText>(R.id.languageSearch)
        val dialog = MaterialAlertDialogBuilder(this)
            .setTitle(R.string.choose_language)
            .setView(view)
            .setNegativeButton(R.string.close, null)
            .create()

        fun addRow(title: String, count: Int?, code: String?) {
            val row = layoutInflater.inflate(R.layout.item_language, list, false)
            row.findViewById<TextView>(R.id.language).text =
                title.replaceFirstChar { it.uppercase() }
            row.findViewById<TextView>(R.id.count).text = count?.toString().orEmpty()
            row.findViewById<View>(R.id.bullet).visibility =
                if (code == languageFilter) View.VISIBLE else View.INVISIBLE
            row.setOnClickListener {
                languageFilter = code
                renderFilters()
                dialog.dismiss()
            }
            list.addView(row)
        }

        fun render(query: String) {
            list.removeAllViews()
            val needle = query.trim().lowercase()
            if (needle.isEmpty()) addRow(getString(R.string.language_any), null, null)
            val matches = Catalog.languages(this)
                .filter { LanguageSearch.matches(query, it.code, it.name, it.englishName) }
            for (lang in matches) addRow(lang.name, lang.models, lang.code)
            if (matches.isEmpty() && needle.isNotEmpty()) {
                list.addView(TextView(this).apply {
                    text = getString(R.string.language_nothing)
                    setTextColor(getColor(R.color.fog))
                    setPadding(0, (16 * resources.displayMetrics.density).toInt(), 0, 0)
                })
            }
        }

        render("")
        clearableSearch(search)
        search.addTextChangedListener(object : TextWatcher {
            override fun afterTextChanged(s: Editable?) = render(s?.toString().orEmpty())
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
        })
        dialog.show()
    }

    private fun refreshModels() {
        val downloaded = ModelStore.downloadedFilenames(this)
        val active = if (usingGigaAmV4()) null else ModelStore.activeFilename(this)
        var shown = catalog
        val needle = modelQuery.trim().lowercase()
        if (needle.isNotEmpty()) {
            shown = shown.filter {
                it.name.lowercase().contains(needle) ||
                    it.description.lowercase().contains(needle)
            }
        }
        languageFilter?.let { code -> shown = shown.filter { code in it.languages } }
        if (onlyDownloaded) {
            shown = shown.filter { m -> m.files.any { it.filename in downloaded } }
        }
        val streaming = if (canShowGigaAmV4() && (needle.isEmpty() || listOf(
                getString(R.string.gigaam_v4_model_name),
                getString(R.string.gigaam_v4_languages),
                getString(R.string.gigaam_v4_model_description),
                "гигаам v4",
            ).any { it.contains(needle, ignoreCase = true) })) {
            val installed = GigaAmV4Models.hasBundle(this)
            if (onlyDownloaded && !installed) null else ModelAdapter.StreamingRow(
                bytes = GigaAmV4Models.sizeBytes(this),
                downloaded = installed,
                active = installed && AppPrefs.gigaAmV4Dictation(this),
                progress = streamingProgress,
            )
        } else null

        // Когда выбран конкретный язык, одноязычные модели идут первыми:
        // обученные на одном языке точнее многоязычных на нём, хотя их общий
        // балл ниже.
        val specialisedFirst = languageFilter != null
        showModelAdvice()
        models.submit(
            shown.sortedWith(
                compareByDescending<CatalogModel> { m -> m.files.any { it.filename == active } }
                    .thenByDescending { m -> m.files.any { it.filename in downloaded } }
                    .thenByDescending { specialisedFirst && it.languageCount == 1 }
                    .thenByDescending { it.accuracyScore }
            ),
            downloaded,
            active,
            streaming,
        )
    }

    private fun canShowGigaAmV4() = BuildConfig.GIGAAM_V4_STREAMING &&
        (languageFilter == null || languageFilter == "ru" || languageFilter == "en")

    private fun selectCatalogModel(filename: String) {
        ModelStore.setActive(this, filename)
        AppPrefs.setGigaAmV4Dictation(this, false)
        prepareEngine()
        refreshModels()
        renderDrawerFoot()
    }

    private fun selectGigaAmV4() {
        AppPrefs.setGigaAmV4Dictation(this, true)
        prepareEngine()
        refreshModels()
        renderDrawerFoot()
    }

    private fun onStreamingModelAction() {
        if (streamingProgress != null) {
            streamingDownload?.cancel()
            return
        }
        if (GigaAmV4Models.hasBundle(this)) {
            selectGigaAmV4()
            return
        }
        streamingProgress = 0
        refreshModels()
        streamingDownload = lifecycleScope.launch {
            try {
                GigaAmV4Models.download(this@MainActivity) { percent ->
                    withContext(Dispatchers.Main) {
                        streamingProgress = percent
                        refreshModels()
                    }
                }
                selectGigaAmV4()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                Snackbar.make(ui.root, R.string.gigaam_v4_download_failed, Snackbar.LENGTH_LONG).show()
            } finally {
                streamingProgress = null
                refreshModels()
            }
        }
    }

    /**
     * Совет обычными словами: какую модель брать.
     *
     * Объясняет главное, без чего список вводит в заблуждение: баллы
     * точности считаются на общих многоязычных тестах, где русского почти
     * нет. Поэтому GigaAM со своими «69» разбирает русскую речь лучше, чем
     * модель с «90», обученная на английском.
     */
    private fun showModelAdvice() {
        if (canShowGigaAmV4()) {
            ui.pageModels.modelAdvice.setText(R.string.gigaam_v4_catalog_advice)
            return
        }
        val all = Catalog.models(this)
        fun bestFor(code: String) = all
            .filter { it.languageCount == 1 && code in it.languages }
            .maxByOrNull { it.accuracyScore }
        val multi = all.filter { it.languageCount > 1 }.maxByOrNull { it.accuracyScore }

        val parts = buildList {
            bestFor("ru")?.let { add(getString(R.string.model_advice_for, it.name)) }
            bestFor("en")?.let { add(getString(R.string.model_advice_en, it.name)) }
            multi?.let { add(getString(R.string.model_advice_multi, it.name)) }
        }
        ui.pageModels.modelAdvice.text =
            if (parts.isEmpty()) "" else getString(R.string.model_advice, parts.joinToString(", "))
    }

    /**
     * Версии модели списком: размер, состояние и действие у каждой строки.
     *
     * Раньше это был простой список строк, где было видно только «скачана»,
     * но не было понятно, как удалить или взять другую версию. Теперь у каждой
     * строки своя кнопка, и она меняется со «Скачать» на «Удалить».
     */
    /**
     * Версии модели списком: размер, состояние, полоса загрузки и действие.
     *
     * Загрузок может идти несколько сразу, поэтому состояние хранится по имени
     * файла, а не одной переменной: раньше вторая кнопка «Скачать» просто не
     * нажималась, пока шла первая.
     */
    private fun onModelTapped(model: CatalogModel) {
        val view = layoutInflater.inflate(R.layout.dialog_quants, null)
        val list = view.findViewById<LinearLayout>(R.id.quantList)

        fun render() {
            list.removeAllViews()
            quantRows.clear()

            val downloaded = ModelStore.downloadedFilenames(this)
            val active = if (usingGigaAmV4()) null else ModelStore.activeFilename(this)

            for (file in model.files) {
                val row = layoutInflater.inflate(R.layout.item_quant, list, false)
                val bullet = row.findViewById<View>(R.id.bullet)
                val quant = row.findViewById<TextView>(R.id.quant)
                val note = row.findViewById<TextView>(R.id.note)
                val bar = row.findViewById<ProgressBar>(R.id.quantProgress)
                val action = row.findViewById<MaterialButton>(R.id.action)

                val isHere = file.filename in downloaded
                val isActive = file.filename == active
                val percent = DownloadService.progress[file.filename]

                quant.text = getString(R.string.quant_row, file.quant, formatSize(file.sizeBytes))
                bullet.visibility = if (isHere) View.VISIBLE else View.INVISIBLE

                note.text = when {
                    percent != null -> getString(R.string.quant_progress_note, percent)
                    isActive -> getString(R.string.quant_active_note)
                    isHere -> getString(R.string.quant_downloaded_note)
                    // Замеры GigaAM на Xiaomi 15: F16 — 20x, Q4_K_M — 11x.
                    // Квантованная версия оказалась медленнее: движок собран с
                    // поддержкой fp16, поэтому F16 считается железом напрямую,
                    // а Q4 приходится распаковывать на каждом умножении.
                    file.quant.startsWith("F") || file.quant.startsWith("BF") ->
                        getString(R.string.quant_fastest)
                    file.quant == model.defaultQuant -> getString(R.string.mirror_note)
                    file.quant == "Q4_K_M" -> getString(R.string.quant_light)
                    else -> getString(R.string.quant_middle)
                }
                note.visibility = visibility(note.text.isNotEmpty())

                bar.visibility = visibility(percent != null)
                bar.progress = percent ?: 0
                if (percent != null) quantRows[file.filename] = note to bar

                action.isEnabled = true
                action.setText(
                    when {
                        percent != null -> R.string.download_cancel
                        isHere -> R.string.quant_delete
                        else -> R.string.quant_download
                    }
                )
                action.setOnClickListener {
                    when {
                        percent != null -> cancelDownload(file)
                        isHere -> {
                            ModelStore.delete(this, file)
                            refreshModels()
                            prepareEngine()
                        }
                        else -> startDownload(model, file) { render() }
                    }
                    render()
                }

                // Тап по самой строке берёт уже скачанную версию в работу.
                row.setOnClickListener {
                    if (!isHere || isActive) return@setOnClickListener
                    selectCatalogModel(file.filename)
                    render()
                }

                list.addView(row)
            }
        }

        render()
        quantRender = ::render
        MaterialAlertDialogBuilder(this)
            .setTitle(model.name)
            .setView(view)
            .setNegativeButton(R.string.close, null)
            .setOnDismissListener {
                quantRows.clear()
                quantRender = null
            }
            .show()
    }

    private fun cancelDownload(file: ModelFile) {
        DownloadService.cancel(this, file.filename)
        Toast.makeText(this, R.string.download_cancelled, Toast.LENGTH_SHORT).show()
    }

    private fun startDownload(model: CatalogModel, file: ModelFile, onChanged: () -> Unit) {
        if (DownloadService.progress.containsKey(file.filename)) return
        DownloadService.start(this, model, file)
        onChanged()
    }

    /** Одна строка на все идущие загрузки: их может быть несколько сразу. */
    private fun renderDownloadSummary() {
        val label = ui.pageModels.progressLabel
        val bar = ui.pageModels.progress
        val active = DownloadService.progress.entries.toList()

        if (active.isEmpty()) {
            // Итог показывает уведомление сервиса, а эта строка живёт только
            // пока идёт загрузка. Иначе она застревала на «0%» после того,
            // как модель докачалась в фоне.
            bar.visibility = View.GONE
            ui.pageModels.progressRow.visibility = View.GONE
            return
        }
        bar.visibility = View.VISIBLE
        bar.progress = active.sumOf { it.value } / active.size
        ui.pageModels.progressRow.visibility = View.VISIBLE
        label.text = if (active.size == 1) {
            val name = Catalog.findByFilename(this, active.first().key)?.first?.name.orEmpty()
            getString(R.string.downloading, name, active.first().value)
        } else {
            getString(R.string.downloading_many, active.size)
        }
    }

    // --- прочее ----------------------------------------------------------

    private fun copyToClipboard(text: String) {
        if (text.isBlank()) return
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.setPrimaryClip(ClipData.newPlainText("transcript", text))
        Toast.makeText(this, R.string.copied, Toast.LENGTH_SHORT).show()
    }
}
