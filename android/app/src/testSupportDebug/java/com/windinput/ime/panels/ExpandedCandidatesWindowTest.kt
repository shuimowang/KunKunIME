package com.windinput.ime.panels

import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.windinput.ime.core.LeadingReading
import kotlin.math.roundToInt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ExpandedCandidatesWindowTest {
    @Test
    fun longCandidatesShowTheDifferentEndingAndRemainSelectableInANarrowKeyboard() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        instrumentation.runOnMainSync {
            val context = instrumentation.targetContext
            val density = context.resources.displayMetrics.density
            var picked = -1
            val window = ExpandedCandidatesWindow(object : ExpandedCandidatesWindow.Listener {
                override fun onExpandedCandidateSelected(index: Int) { picked = index }
                override fun onExpandedCandidateLongPressed(index: Int) = Unit
                override fun onNeedMoreCandidates() = Unit
                override fun onReadingTapped(reading: LeadingReading) = Unit
            })
            val prefix = "下过雨之后我们沿着河边的小路散步经过那座石桥又绕回了街角的"
            val items = listOf(prefix + "书店", prefix + "书点", "树", "书")
            window.setCandidates(items, emptyList(), emptyList())
            val root = window.view(context) as LinearLayout
            val grid = root.getChildAt(1) as ViewGroup
            fun cell(text: String): TextView =
                (0 until grid.childCount).map { grid.getChildAt(it) }.filterIsInstance<TextView>()
                    .single { it.text.toString() == text }
            fun measure(widthDp: Int) {
                val w = (widthDp * density).roundToInt()
                val h = (480 * density).roundToInt()
                root.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY))
                root.layout(0, 0, w, h)
            }
            fun checkRows(columns: Int) {
                for (index in 0..1) {
                    val row = cell(items[index])
                    assertEquals(grid.width, row.width)
                    assertTrue(row.lineCount > 1)
                    assertEquals(items[index].length, row.layout.getLineEnd(row.lineCount - 1))
                    assertTrue(row.height >= row.layout.height + row.compoundPaddingTop + row.compoundPaddingBottom)
                }
                assertTrue(kotlin.math.abs(grid.width / columns - cell(items[2]).width) <= 1)
                cell(items[1]).performClick()
                assertEquals(1, picked)
            }

            measure(320)
            checkRows(4)
            window.setReadings(listOf(LeadingReading("shu", "shu", 3, true)))
            measure(248)
            assertTrue(kotlin.math.abs((root.width * .22f).roundToInt() - root.getChildAt(0).width) <= 1)
            checkRows(3)
            val staleCell = cell(items[1])
            window.replaceCandidates(listOf("树", "书"), listOf("", "一个较长的拼音注释"), emptyList())
            picked = -1
            staleCell.performClick()
            assertEquals("A replaced candidate must not select a different word at the old index", -1, picked)
            measure(248)
            assertTrue(kotlin.math.abs(grid.width / 3 - cell("树").width) <= 1)
            assertTrue(cell("书 一个较长的拼音注释").width > cell("树").width)
        }
    }
}
