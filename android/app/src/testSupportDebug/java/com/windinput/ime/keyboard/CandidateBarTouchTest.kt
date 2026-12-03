package com.windinput.ime.keyboard

import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.runner.RunWith
import org.junit.Test

@RunWith(AndroidJUnit4::class)
class CandidateBarTouchTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    private fun bar(selected: MutableList<Int>): CandidateBarView {
        val context = instrumentation.targetContext
        val density = context.resources.displayMetrics.density
        return CandidateBarView(context).apply {
            listener = object : CandidateBarView.Listener {
                override fun onCandidateSelected(index: Int) { selected += index }
                override fun onCandidateLongPressed(index: Int) = Unit
            }
            setCandidates((1..40).map { "候选$it" })
            val w = (300 * density).toInt()
            val h = (44 * density).toInt()
            measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY))
            layout(0, 0, w, h)
        }
    }

    private fun CandidateBarView.send(start: Long, elapsed: Long, action: Int, x: Float, y: Float) {
        val event = MotionEvent.obtain(start, start + elapsed, action, x * width, y * height, 0)
        try { dispatchTouchEvent(event) } finally { event.recycle() }
    }

    private fun CandidateBarView.tap(start: Long, x: Float) {
        send(start, 0, MotionEvent.ACTION_DOWN, x, .5f)
        send(start, 10, MotionEvent.ACTION_UP, x, .5f)
    }

    @Test fun tapSelectsExactlyTheCandidateUnderTheFinger() {
        instrumentation.runOnMainSync {
            val selected = mutableListOf<Int>()
            bar(selected).tap(SystemClock.uptimeMillis(), .08f)
            assertEquals(listOf(0), selected)
        }
    }

    @Test fun leavingTheBarCancelsSelectionEvenWhenTheFingerReturns() {
        instrumentation.runOnMainSync {
            val selected = mutableListOf<Int>()
            val view = bar(selected)
            val now = SystemClock.uptimeMillis()
            view.send(now, 0, MotionEvent.ACTION_DOWN, .08f, .5f)
            view.send(now, 10, MotionEvent.ACTION_MOVE, .08f, 1.2f)
            view.send(now, 20, MotionEvent.ACTION_UP, .08f, .5f)
            view.send(now + 40, 0, MotionEvent.ACTION_DOWN, .08f, .5f)
            view.send(now + 40, 10, MotionEvent.ACTION_UP, .08f, -.2f)
            assertTrue(selected.isEmpty())
        }
    }

    @Test fun tappingAMovingBarStopsItAndTheNextTapSelects() {
        instrumentation.runOnMainSync {
            val selected = mutableListOf<Int>()
            val view = bar(selected)
            val now = SystemClock.uptimeMillis()
            view.send(now, 0, MotionEvent.ACTION_DOWN, .9f, .5f)
            view.send(now, 10, MotionEvent.ACTION_MOVE, .7f, .5f)
            view.send(now, 20, MotionEvent.ACTION_MOVE, .5f, .5f)
            view.send(now, 30, MotionEvent.ACTION_MOVE, .3f, .5f)
            view.send(now, 40, MotionEvent.ACTION_UP, .1f, .5f)
            view.tap(now + 50, .3f)
            assertTrue("The drag and stop tap must not commit a candidate", selected.isEmpty())
            view.tap(now + 70, .3f)
            assertTrue(selected.single() > 0)
        }
    }
}
