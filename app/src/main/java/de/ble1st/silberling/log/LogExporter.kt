package de.ble1st.silberling.log

import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.content.FileProvider
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/** Bundles every file in the log directory (sessions, logcat captures, tombstones) into one ZIP to share. */
object LogExporter {
    private const val TAG = "export"

    fun createZip(context: Context): File {
        SLog.i(TAG, "Log-Export gestartet")
        LogSystem.flush()
        val shareDir = File(context.cacheDir, "share").apply {
            deleteRecursively()
            mkdirs()
        }
        val stamp = SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(Date())
        val device = Build.MODEL.replace(Regex("[^A-Za-z0-9._-]"), "_")
        val zip = File(shareDir, "silberling-logs-$device-$stamp.zip")
        val files = LogSystem.logDir.listFiles()?.filter { it.isFile }?.sortedBy { it.name }.orEmpty()

        ZipOutputStream(zip.outputStream().buffered()).use { zos ->
            for (file in files) {
                zos.putNextEntry(ZipEntry(file.name).apply { time = file.lastModified() })
                file.inputStream().use { it.copyTo(zos) }
                zos.closeEntry()
            }
        }
        SLog.i(TAG, "Log-Export fertig: ${zip.name}, ${files.size} Dateien, ${zip.length()} Bytes\n" +
            files.joinToString("\n") { "  ${it.name} (${it.length()} Bytes)" })
        return zip
    }

    fun shareIntent(context: Context, zip: File): Intent {
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", zip)
        val send = Intent(Intent.ACTION_SEND)
            .setType("application/zip")
            .putExtra(Intent.EXTRA_STREAM, uri)
            .putExtra(Intent.EXTRA_SUBJECT, zip.name)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        return Intent.createChooser(send, "Logs teilen")
    }
}
