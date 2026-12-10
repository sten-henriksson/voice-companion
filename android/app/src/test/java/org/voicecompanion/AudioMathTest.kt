package org.voicecompanion

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.voicecompanion.audio.Chimes
import org.voicecompanion.audio.Pcm
import kotlin.math.abs

class AudioMathTest {
    @Test
    fun littleEndianDecode() {
        val bytes = byteArrayOf(0x01, 0x00, 0xff.toByte(), 0x7f, 0x00, 0x80.toByte(), 0xff.toByte(), 0xff.toByte())
        assertArrayEquals(shortArrayOf(1, 32767, -32768, -1), Pcm.bytesToShorts(bytes))
    }

    @Test
    fun levelIsBounded() {
        assertEquals(0f, Pcm.level(ShortArray(320)), 0f)
        val loud = ShortArray(320) { if (it % 2 == 0) 32767 else -32768 }
        assertEquals(1f, Pcm.level(loud), 0.001f)
    }

    @Test
    fun chimesAreClickFree() {
        for (c in listOf(Chimes.start(), Chimes.stop(), Chimes.error())) {
            assertTrue(c.isNotEmpty())
            // Starts and ends near silence (raised-cosine fades).
            assertTrue(abs(c.first().toInt()) < 200)
            assertTrue(abs(c.last().toInt()) < 2000)
            assertTrue(c.maxOf { abs(it.toInt()) } > 5000)
        }
        assertEquals(Chimes.SAMPLE_RATE * 70 / 1000 * 2, Chimes.start().size)
    }
}
