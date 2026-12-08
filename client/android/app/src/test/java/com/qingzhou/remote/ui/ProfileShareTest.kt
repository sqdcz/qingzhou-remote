package com.qingzhou.remote.ui

import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.Base64
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class ProfileShareTest {
    @Test fun anotherScannerRecoversTheSameInvitationAndUtf8Profile() {
        val json = """{"version":1,"name":"团队","signals":["team.example:21116"],"relays":["relay.example:21117"],"policy":{"mode":"forced_relay","address":"relay.example:21117"}}"""
        val link = invitationLink(json)
        val matrix = invitationQr(link)
        val pixels = IntArray(matrix.width * matrix.height) { i ->
            if (matrix[i % matrix.width, i / matrix.width]) 0xff000000.toInt() else 0xffffffff.toInt()
        }
        val bitmap = BinaryBitmap(HybridBinarizer(RGBLuminanceSource(matrix.width, matrix.height, pixels)))
        val scanned = QRCodeReader().decode(bitmap).text
        assertEquals(link, scanned)
        assertEquals(json, String(Base64.getUrlDecoder().decode(scanned.removePrefix("qingzhou://profile/v1/")), Charsets.UTF_8))
    }

    @Test fun largeProfileStillHasAnInvitationButCannotProduceAnOversizeQr() {
        val link = invitationLink("x".repeat(2000))
        assertThrows(IllegalArgumentException::class.java) { invitationQr(link) }
    }
}
