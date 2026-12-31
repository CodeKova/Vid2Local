package com.codekova.vid2local

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.view.ViewGroup
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.io.PrintWriter
import java.io.StringWriter
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Persists uncaught exceptions in SharedPreferences and builds a pure-View
 * fallback screen (no Compose dependency) so crashes are visible on devices
 * without adb or a computer.
 */
object CrashReporter {
    private const val PREFS_NAME = "vid2local_diag"
    private const val KEY_LAST_CRASH = "last_crash"

    fun installDefaultHandler(context: Context) {
        val appContext = context.applicationContext
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            saveCrash(appContext, "Uncaught exception on thread '${thread.name}'", throwable)
            previous?.uncaughtException(thread, throwable)
        }
    }

    fun saveCrash(context: Context, stage: String, throwable: Throwable) {
        runCatching {
            val timestamp = SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.US).format(Date())
            val sw = StringWriter()
            PrintWriter(sw).use { pw -> throwable.printStackTrace(pw) }
            val text = buildString {
                appendLine("Vid2Local Crash Diagnostic")
                appendLine("Time: $timestamp")
                appendLine("Stage: $stage")
                appendLine("Android API: ${android.os.Build.VERSION.SDK_INT} (${android.os.Build.VERSION.RELEASE})")
                appendLine("Device: ${android.os.Build.MANUFACTURER} ${android.os.Build.MODEL}")
                appendLine("ABIs: ${android.os.Build.SUPPORTED_ABIS.joinToString()}")
                appendLine()
                append(sw.toString())
            }
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putString(KEY_LAST_CRASH, text)
                .commit()
        }
    }

    fun readLastCrash(context: Context): String? {
        return runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .getString(KEY_LAST_CRASH, null)
                ?.takeIf { it.isNotBlank() }
        }.getOrNull()
    }

    fun clearLastCrash(context: Context) {
        runCatching {
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .remove(KEY_LAST_CRASH)
                .commit()
        }
    }

    fun buildFallbackView(
        context: Context,
        report: String,
        onContinue: (() -> Unit)? = null
    ): ViewGroup {
        val density = context.resources.displayMetrics.density
        val pad = (16 * density).toInt()

        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.WHITE)
            setPadding(pad, pad * 2, pad, pad)
        }

        val title = TextView(context).apply {
            text = "Vid2Local — Diagnóstico de error"
            textSize = 18f
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(Color.parseColor("#B71C1C"))
        }
        root.addView(title)

        val buttonsRow = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, pad / 2, 0, pad / 2)
        }

        val copyBtn = Button(context).apply {
            text = "Copiar error"
            setOnClickListener {
                val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                cb?.setPrimaryClip(ClipData.newPlainText("Vid2Local Crash", report))
                text = "Copiado"
            }
        }
        buttonsRow.addView(copyBtn)

        if (onContinue != null) {
            val clearBtn = Button(context).apply {
                text = "Reintentar app"
                setOnClickListener {
                    clearLastCrash(context)
                    onContinue()
                }
            }
            buttonsRow.addView(clearBtn)
        }
        root.addView(buttonsRow)

        val scroll = ScrollView(context).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        }
        val body = TextView(context).apply {
            text = report
            textSize = 12f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.BLACK)
            setTextIsSelectable(true)
        }
        scroll.addView(body)
        root.addView(scroll)

        return root
    }
}
