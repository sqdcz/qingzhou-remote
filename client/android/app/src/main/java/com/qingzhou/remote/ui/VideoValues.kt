package com.qingzhou.remote.ui

import java.math.BigDecimal

private val decimalMbps = Regex("[0-9]{1,3}([.][0-9]{1,3})?")

internal fun mbps(kbps: Int): String = BigDecimal.valueOf(kbps.toLong(), 3).stripTrailingZeros().toPlainString()

internal fun parseVideoValue(input: String, rate: Boolean): Int? {
    if (!rate) return input.toIntOrNull()?.takeIf { it in 640..7680 }
    if (!decimalMbps.matches(input)) return null
    return input.toBigDecimal().movePointRight(3).toInt().takeIf { it in 500..100000 }
}
