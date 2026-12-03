package com.windinput.ime.service

import android.text.InputType
import android.text.Selection
import android.text.SpannableStringBuilder
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.widget.EditText
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

/** Debug instrumentation exercises the host helpers against Android's native EditText. */
@RunWith(AndroidJUnit4::class)
class EditorConnectionTest {
    private fun withEditor(text: String, body: (EditText, InputConnection) -> Unit) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        var failure: Throwable? = null
        instrumentation.runOnMainSync {
            try {
                val field = EditText(instrumentation.targetContext)
                field.inputType = InputType.TYPE_CLASS_TEXT
                field.setText(text)
                body(field, requireNotNull(field.onCreateInputConnection(EditorInfo())))
            } catch (t: Throwable) {
                failure = t
            }
        }
        failure?.let { throw it }
    }

    @Test fun inlinePinyinInTheMiddleKeepsHostSuffixAndInternalCaret() = withEditor("甲后面还有正文") { field, ic ->
        field.setSelection(1)
        assertTrue(ic.setInlineComposition("nihao", 5))
        assertEquals("甲nihao后面还有正文", field.text.toString())
        assertEquals(6, field.selectionEnd)
        assertTrue(ic.setInlineComposition("nihao", 2))
        assertEquals(3, field.selectionEnd)
        assertTrue(ic.setInlineComposition("𠮷ab", 2))
        assertEquals(3, field.selectionEnd)
        assertTrue(ic.setInlineComposition("𠮷ab", 0))
        assertEquals(1, field.selectionEnd)
        assertEquals(1, BaseInputConnection.getComposingSpanStart(field.text))
        assertEquals(5, BaseInputConnection.getComposingSpanEnd(field.text))
        assertTrue(ic.commitText("你好", 1))
        assertEquals("甲你好后面还有正文", field.text.toString())
        assertEquals(3, field.selectionEnd)
    }

    @Test fun reversedNativeSelectionMatchesTheOrderedSnapshotOnDelayedDelete() = withEditor("") { field, _ ->
        val text = "甲乙丙丁🙂"
        val prefix = "甲乙丙"
        // No TextView span watchers: this editor keeps the anchor/focus direction in its callback.
        val editable = SpannableStringBuilder(text)
        val connection = object : BaseInputConnection(field, true) {
            override fun getEditable() = editable
        }
        Selection.setSelection(editable, text.length, prefix.length)
        val anchor = Selection.getSelectionStart(editable)
        val focus = Selection.getSelectionEnd(editable)
        assertEquals(6, anchor)
        assertEquals(3, focus)

        val snapshot = requireNotNull(connection.getSurroundingText(0, 0, 0))
        val start = snapshot.offset + snapshot.selectionStart
        val end = snapshot.offset + snapshot.selectionEnd
        assertEquals(3, start)
        assertEquals(6, end)
        val undo = DeleteUndo()
        undo.onBackwardDelete(
            requireNotNull(connection.getTextBeforeCursor(64, 0)).toString(),
            requireNotNull(connection.getSelectedText(0)).toString(), start, end, start, end, nowMs = 0,
        )
        assertTrue(connection.commitText("", 1))
        assertEquals(prefix, editable.toString())
        val caret = Selection.getSelectionStart(editable)
        undo.onSelectionUpdate(anchor, focus, caret, Selection.getSelectionEnd(editable), nowMs = 10)
        val entry = requireNotNull(undo.take(caret, caret))
        assertEquals("丁🙂", entry.before)
        assertTrue(connection.commitText(entry.before, 1))
        assertEquals(text, editable.toString())
    }

    @Test fun dragDeletesAWholeEmojiCluster() = withEditor("前👩‍💻后") { field, ic ->
        val text = field.text
        val end = text.length - 1
        val start = requireNotNull(backspaceSelectionStart(text, end, 1))
        assertEquals(1, start)
        assertTrue(ic.setSelection(start, end))
        assertTrue(ic.commitText("", 1))
        assertEquals("前后", field.text.toString())
    }

    @Test fun privateGestureDeletesSelectionAndPrefixWithoutAskingForOriginalText() =
        withEditor("甲乙𠮷后") { field, ic ->
            field.setSelection(1, 4)
            val privateConnection = object : InputConnectionWrapper(ic, false) {
                override fun getSelectedText(flags: Int): CharSequence = error("Read private selection")
                override fun getTextBeforeCursor(length: Int, flags: Int): CharSequence = error("Read private prefix")
                override fun getTextAfterCursor(length: Int, flags: Int): CharSequence = error("Read private suffix")
            }
            privateConnection.deleteWithoutUndo(100_000, 0)
            assertEquals("后", field.text.toString())
            privateConnection.deleteWithoutUndo(100_000, 100_000)
            assertEquals("", field.text.toString())
        }
}
