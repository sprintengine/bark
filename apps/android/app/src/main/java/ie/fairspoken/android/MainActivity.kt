package ie.fairspoken.android

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.widget.Button
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import kotlin.concurrent.thread

/** Bark's one screen. It shows the next thing that is left to set up, and then a box to try it in. */
class MainActivity : Activity() {
    private enum class Step { CONNECT, MICROPHONE, BUTTON, READY }

    private lateinit var store: PairingStore
    private lateinit var content: LinearLayout
    private var shown: Step? = null
    private var askedForMicrophone = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        store = PairingStore(this)
        content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(28), dp(40), dp(28), dp(28))
        }
        setContentView(ScrollView(this).apply {
            isFillViewport = true
            clipToPadding = false
            addView(content, MATCH_PARENT, WRAP_CONTENT)
            setOnApplyWindowInsetsListener { view, insets ->
                val edges = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime())
                view.setPadding(edges.left, edges.top, edges.right, edges.bottom)
                insets
            }
        })
    }

    override fun onResume() {
        super.onResume()
        BarkService.onRunningChanged = ::refresh
        refresh()
    }

    override fun onPause() {
        BarkService.onRunningChanged = null
        super.onPause()
    }

    /** Draws the current step, unless it is on the screen already: a redraw would empty its boxes. */
    private fun refresh() {
        val step = when {
            store.pairing == null -> Step.CONNECT
            !microphoneAllowed() -> Step.MICROPHONE
            !BarkService.running -> Step.BUTTON
            else -> Step.READY
        }
        if (step == shown) return
        shown = step
        content.removeAllViews()
        content.addView(ImageView(this).apply { setImageResource(R.drawable.bark_mark) }, dp(96), dp(86))
        when (step) {
            Step.CONNECT -> showConnect()
            Step.MICROPHONE -> showMicrophone()
            Step.BUTTON -> showButton()
            Step.READY -> showReady()
        }
    }

    private fun showConnect() {
        words(getString(R.string.connect_intro))
        val computer = box(R.string.computer_hint, InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI)
        val password = box(R.string.password_hint, InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD)
        val connect = button(R.string.connect)
        val problem = words("").apply { visibility = View.GONE }
        connect.setOnClickListener {
            connect.isEnabled = false
            connect.setText(R.string.connecting)
            problem.visibility = View.GONE
            val typed = computer.text.toString()
            val secret = password.text.toString()
            thread(name = "bark-connect") {
                val result = runCatching { BarkHost().connect(typed, secret, Build.MODEL) }
                runOnUiThread {
                    connect.isEnabled = true
                    connect.setText(R.string.connect)
                    result.onSuccess {
                        store.pairing = it
                        refresh()
                    }.onFailure {
                        problem.setText((it as? BarkException)?.messageId ?: R.string.error_unreachable)
                        problem.visibility = View.VISIBLE
                    }
                }
            }
        }
    }

    private fun showMicrophone() {
        words(getString(R.string.microphone_intro))
        button(R.string.microphone_allow).setOnClickListener {
            // After two refusals Android stops asking, and only App info can allow it.
            if (askedForMicrophone && !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)) openAppInfo()
            else requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 0)
            askedForMicrophone = true
        }
    }

    private fun showButton() {
        words(getString(R.string.button_intro))
        button(R.string.button_turn_on).setOnClickListener { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
        link(R.string.app_info) { openAppInfo() }
    }

    private fun showReady() {
        words(getString(R.string.ready))
        box(R.string.try_hint, InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES)
        words(store.pairing?.name.orEmpty())
        link(R.string.change_computer) {
            store.pairing = null
            refresh()
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        refresh()
    }

    private fun microphoneAllowed() =
        checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun openAppInfo() = startActivity(
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))

    // The pieces of the screen

    private fun words(text: String) = TextView(this).apply {
        this.text = text
        textSize = 17f
        setLineSpacing(0f, 1.25f)
    }.also(::place)

    private fun box(hint: Int, type: Int) = EditText(this).apply {
        setHint(hint)
        inputType = type
        minHeight = dp(52)
    }.also(::place)

    private fun button(label: Int) = Button(this).apply {
        setText(label)
        isAllCaps = false
        textSize = 17f
        minHeight = dp(52)
    }.also(::place)

    private fun link(label: Int, onClick: () -> Unit) = Button(this, null, android.R.attr.borderlessButtonStyle).apply {
        setText(label)
        isAllCaps = false
        gravity = Gravity.START or Gravity.CENTER_VERTICAL
        setPadding(0, 0, 0, 0)
        setOnClickListener { onClick() }
    }.also(::place)

    private fun place(view: View) {
        content.addView(view, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(18) })
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()
}
