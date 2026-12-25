package ie.fairspoken.android

import android.Manifest
import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.InputMethod
import android.annotation.SuppressLint
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.inputmethod.EditorInfo
import android.widget.TextView
import java.util.Locale
import java.util.concurrent.Executors
import kotlin.math.abs

/**
 * The button on top of every app. It is an accessibility service because that
 * is the one kind of app that Android lets type into another app's box while
 * the person keeps their own keyboard.
 */
class BarkService : AccessibilityService() {
    /** The box that the words go into. It is compared when they arrive, since the person may have moved on. */
    private data class Box(val packageName: String?, val fieldId: Int, val visit: Int)

    private class Dictation(val pcm: ByteArray, val box: Box?, val destination: Destination)

    private val main = Handler(Looper.getMainLooper())
    private val network = Executors.newSingleThreadExecutor()
    private val host = BarkHost()
    private lateinit var store: PairingStore
    private lateinit var windows: WindowManager
    private var bubble: BubbleView? = null
    private val place = WindowManager.LayoutParams(
        WindowManager.LayoutParams.WRAP_CONTENT, WindowManager.LayoutParams.WRAP_CONTENT,
        WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE,
        PixelFormat.TRANSLUCENT,
    ).apply { gravity = Gravity.TOP or Gravity.LEFT } // the screen's left, in every language

    private var recorder: Recorder? = null
    private var unsent: Dictation? = null
    private var sending = false
    private var message: TextView? = null

    /** Counts the boxes that were entered. Two conversations in one app share a field id, so the id alone cannot tell them apart. */
    private var visit = 0

    /** The button leaves the lock screen, and a recording ends when the screen goes off. */
    private val screen = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_SCREEN_OFF) {
                finish()
                hideBubble()
            } else if (!getSystemService(KeyguardManager::class.java).isKeyguardLocked) {
                showBubble()
            }
        }
    }

    override fun onServiceConnected() {
        store = PairingStore(this)
        windows = getSystemService(WindowManager::class.java)
        registerReceiver(screen, IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_OFF)
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_USER_PRESENT)
        })
        showBubble()
        running = true
        onRunningChanged?.invoke()
    }

    override fun onUnbind(intent: Intent?): Boolean {
        running = false
        onRunningChanged?.invoke()
        unregisterReceiver(screen)
        recorder?.stop()
        recorder = null
        hideBubble()
        hideMessage()
        network.shutdownNow()
        return false
    }

    override fun onCreateInputMethod(): InputMethod = object : InputMethod(this) {
        override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
            if (!restarting) visit++
        }
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit

    override fun onInterrupt() = Unit

    // The button

    private fun showBubble() {
        if (bubble != null) return
        val view = BubbleView(this)
        view.state = when {
            sending -> BubbleView.State.WORKING
            unsent != null -> BubbleView.State.RETRY
            else -> BubbleView.State.IDLE
        }
        makeDraggable(view)
        settle()
        windows.addView(view, place)
        bubble = view
    }

    private fun hideBubble() {
        bubble?.let(windows::removeView)
        bubble = null
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        settle()
        bubble?.let { windows.updateViewLayout(it, place) }
    }

    /** Puts the button at the side of the screen where it was left. */
    private fun settle() {
        val bounds = windows.currentWindowMetrics.bounds
        val size = bubbleSize()
        place.x = if (store.buttonOnLeft) 0 else bounds.width() - size
        place.y = (store.buttonHeight * bounds.height()).toInt().coerceIn(0, maxOf(0, bounds.height() - size))
    }

    private fun bubbleSize() = (BubbleView.SIZE_DP * resources.displayMetrics.density).toInt()

    /** A tap, a hold and a drag. TalkBack uses the click and the long click that are set on the view. */
    @SuppressLint("ClickableViewAccessibility")
    private fun makeDraggable(view: BubbleView) {
        view.setOnClickListener { tapped() }
        view.setOnLongClickListener { held() }
        val slop = ViewConfiguration.get(this).scaledTouchSlop
        var startX = 0f
        var startY = 0f
        var fromX = 0
        var fromY = 0
        var dragging = false
        view.setOnTouchListener { _, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    startX = event.rawX
                    startY = event.rawY
                    fromX = place.x
                    fromY = place.y
                    dragging = false
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - startX
                    val dy = event.rawY - startY
                    if (!dragging && maxOf(abs(dx), abs(dy)) > slop) {
                        dragging = true
                        // The view would otherwise go on to see a hold or a tap.
                        val cancel = MotionEvent.obtain(event).apply { action = MotionEvent.ACTION_CANCEL }
                        view.onTouchEvent(cancel)
                        cancel.recycle()
                    }
                    if (dragging) {
                        place.x = fromX + dx.toInt()
                        place.y = fromY + dy.toInt()
                        windows.updateViewLayout(view, place)
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (dragging) {
                    val bounds = windows.currentWindowMetrics.bounds
                    store.buttonOnLeft = place.x + bubbleSize() / 2 < bounds.width() / 2
                    store.buttonHeight = (place.y.toFloat() / bounds.height()).coerceIn(0f, 1f)
                    settle()
                    windows.updateViewLayout(view, place)
                }
            }
            dragging || view.onTouchEvent(event)
        }
    }

    private fun tapped() {
        when (bubble?.state) {
            BubbleView.State.IDLE -> start()
            BubbleView.State.LISTENING -> finish()
            BubbleView.State.RETRY -> unsent?.let(::send)
            BubbleView.State.WORKING, null -> Unit
        }
    }

    /** Throws the recording away, or opens Bark when there is none. */
    private fun held(): Boolean {
        when (bubble?.state) {
            BubbleView.State.LISTENING -> {
                recorder?.stop()
                recorder = null
            }
            BubbleView.State.RETRY -> unsent = null
            BubbleView.State.IDLE -> {
                openBark()
                return true
            }
            BubbleView.State.WORKING, null -> return false
        }
        bubble?.state = BubbleView.State.IDLE
        say(getString(R.string.thrown_away))
        return true
    }

    private fun openBark() =
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))

    // A dictation

    private fun start() {
        val allowed = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        if (store.pairing == null || !allowed) return openBark()
        val started = try {
            Recorder(
                onLevel = { level -> main.post { if (recorder != null) bubble?.level = level } },
                onFull = { main.post { finish() } },
            )
        } catch (_: IllegalStateException) {
            return say(getString(R.string.microphone_silent))
        }
        recorder = started
        bubble?.state = BubbleView.State.LISTENING
        bubble?.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
    }

    private fun finish() {
        val recording = recorder?.stop() ?: return
        recorder = null
        bubble?.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
        if (recording.silent) {
            bubble?.state = BubbleView.State.IDLE
            return say(getString(R.string.microphone_silent))
        }
        send(Dictation(recording.pcm, focusedBox(), destination()))
    }

    private fun send(dictation: Dictation) {
        val pairing = store.pairing ?: return openBark()
        // Kept until the words arrive, so that a lost connection never loses what was said.
        unsent = dictation
        sending = true
        bubble?.state = BubbleView.State.WORKING
        network.execute {
            val result = runCatching {
                host.transcribe(pairing, dictation.pcm, Locale.getDefault().toLanguageTag(), dictation.destination)
            }
            main.post { if (running) arrived(dictation, result) }
        }
    }

    private fun arrived(dictation: Dictation, result: Result<String>) {
        sending = false
        result.onSuccess { text ->
            unsent = null
            bubble?.state = BubbleView.State.IDLE
            if (text.isBlank()) say(getString(R.string.heard_nothing)) else insert(text, dictation)
        }.onFailure { error ->
            bubble?.state = BubbleView.State.RETRY
            val reason = getString((error as? BarkException)?.messageId ?: R.string.error_failed)
            say(getString(R.string.try_again, reason))
        }
    }

    // The box that the person is typing in

    private fun editor(): EditorInfo? = inputMethod?.takeIf { it.currentInputStarted }?.currentInputEditorInfo

    private fun focusedBox(): Box? = editor()?.let { Box(it.packageName, it.fieldId, visit) }

    /** What the server is told about the box. The text of a password box is never read. */
    private fun destination(): Destination {
        val editor = editor() ?: return Destination(null, null, null, multiline = true)
        val around = if (isPassword(editor.inputType)) null
        else inputMethod?.currentInputConnection?.getSurroundingText(CONTEXT_CHARS, CONTEXT_CHARS, 0)
        val text = around?.text?.toString()
        val from = minOf(around?.selectionStart ?: 0, around?.selectionEnd ?: 0)
        val to = maxOf(around?.selectionStart ?: 0, around?.selectionEnd ?: 0)
        val known = text != null && from >= 0 && to <= text.length
        return Destination(
            packageName = editor.packageName,
            before = if (known) text!!.substring(0, from) else null,
            after = if (known) text!!.substring(to) else null,
            multiline = editor.inputType and InputType.TYPE_TEXT_FLAG_MULTI_LINE != 0,
        )
    }

    private fun isPassword(inputType: Int): Boolean {
        val variation = inputType and InputType.TYPE_MASK_VARIATION
        return when (inputType and InputType.TYPE_MASK_CLASS) {
            InputType.TYPE_CLASS_TEXT -> variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
            InputType.TYPE_CLASS_NUMBER -> variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD
            else -> false
        }
    }

    /** Types the words where they were dictated, or copies them when that box is gone. */
    private fun insert(text: String, dictation: Dictation) {
        val connection = inputMethod?.currentInputConnection
        if (connection != null && dictation.box != null && dictation.box == focusedBox()) {
            connection.commitText(BarkHost.spaced(text, dictation.destination.before), 1, null)
            return
        }
        getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Bark", text))
        say(getString(R.string.copied))
    }

    /**
     * Shows a message for a few seconds, over whatever app is open. Android
     * drops a toast from an app that is in the background and has no
     * permission for notifications, so this is a window like the button's.
     */
    private fun say(text: String) {
        hideMessage()
        val density = resources.displayMetrics.density
        val view = TextView(this).apply {
            this.text = text
            textSize = 16f
            setTextColor(getColor(R.color.dog_eyes))
            val side = (20 * density).toInt()
            val top = (14 * density).toInt()
            setPadding(side, top, side, top)
            maxWidth = (340 * density).toInt()
            background = GradientDrawable().apply {
                setColor(getColor(R.color.navy))
                cornerRadius = 22 * density
            }
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        val where = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT, WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE,
            PixelFormat.TRANSLUCENT,
        ).apply {
            // Near the top, where the keyboard never covers it.
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            y = (72 * density).toInt()
        }
        windows.addView(view, where)
        message = view
        main.postDelayed({ if (message === view) hideMessage() }, MESSAGE_MS)
    }

    private fun hideMessage() {
        message?.let(windows::removeView)
        message = null
    }

    companion object {
        private const val CONTEXT_CHARS = 1_000
        private const val MESSAGE_MS = 5_000L

        /** Whether the button is on, for Bark's own screen. */
        var running = false
            private set
        var onRunningChanged: (() -> Unit)? = null
    }
}
