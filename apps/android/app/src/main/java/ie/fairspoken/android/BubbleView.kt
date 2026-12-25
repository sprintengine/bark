package ie.fairspoken.android

import android.content.Context
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.view.View

/** The dog on its navy disc. The ring around it follows the voice, turns while the computer works, and is broken when a recording waits to be sent again. */
class BubbleView(context: Context) : View(context) {
    enum class State(val description: Int) {
        IDLE(R.string.bubble_idle),
        LISTENING(R.string.bubble_listening),
        WORKING(R.string.bubble_working),
        RETRY(R.string.bubble_retry),
    }

    private val density = resources.displayMetrics.density
    private val mark = context.getDrawable(R.drawable.bark_mark)!!
    private val disc = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = context.getColor(R.color.navy) }
    private val ring = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
    private val broken = DashPathEffect(floatArrayOf(7 * density, 6 * density), 0f)
    private val listening = context.getColor(R.color.listening)
    private val working = context.getColor(R.color.dog)

    var state = State.IDLE
        set(value) {
            field = value
            level = 0f
            // The screen would otherwise time out in the middle of a long dictation.
            keepScreenOn = value == State.LISTENING
            contentDescription = context.getString(value.description)
            invalidate()
        }

    var level = 0f
        set(value) {
            // Quick to rise and slow to fall, so that the ring breathes with the voice.
            field = maxOf(value, field * 0.8f)
            invalidate()
        }

    init {
        contentDescription = context.getString(state.description)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val size = (SIZE_DP * density).toInt()
        setMeasuredDimension(size, size)
    }

    override fun onDraw(canvas: Canvas) {
        val middle = width / 2f
        val radius = 24 * density
        canvas.drawCircle(middle, middle, radius, disc)
        val halfWidth = (15 * density).toInt()
        val halfHeight = (13.4f * density).toInt()
        val centre = middle.toInt()
        mark.setBounds(centre - halfWidth, centre - halfHeight, centre + halfWidth, centre + halfHeight)
        mark.draw(canvas)

        val thickness = if (state == State.LISTENING) (3 + 5 * level) * density else 3 * density
        val reach = radius + thickness / 2
        ring.strokeWidth = thickness
        ring.pathEffect = if (state == State.RETRY) broken else null
        when (state) {
            State.IDLE -> Unit
            State.LISTENING, State.RETRY -> {
                ring.color = listening
                canvas.drawCircle(middle, middle, reach, ring)
            }
            State.WORKING -> {
                ring.color = working
                val angle = (System.nanoTime() / 1_000_000 % 900) * 0.4f
                canvas.drawArc(middle - reach, middle - reach, middle + reach, middle + reach, angle, 100f, false, ring)
                postInvalidateOnAnimation()
            }
        }
    }

    companion object {
        const val SIZE_DP = 66
    }
}
