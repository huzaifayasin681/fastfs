package com.burujan.fastfs_companion

import android.Manifest
import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothSocket
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Base64
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodChannel
import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class MainActivity : FlutterActivity() {
    private val channelName = "com.burujan.fastfs/bluetooth"
    private val progressChannelName = "com.burujan.fastfs/progress"
    private val notifChannelId = "fastfs_transfers"
    private val serviceUuid = UUID.fromString("f457f500-9b3a-4c11-a210-fa57f5000001")
    private val pickFilesReqCode = 2026
    private val pickFolderReqCode = 2027

    private data class UploadItem(
        val uri: Uri,
        val name: String,
        val size: Long,
        val relPath: String?
    )

    private val ioExec = Executors.newFixedThreadPool(2)
    private val pollExec = Executors.newSingleThreadScheduledExecutor()
    private var pollTask: ScheduledFuture<*>? = null
    private val pollingBusy = AtomicBoolean(false)

    private var btSocket: BluetoothSocket? = null
    private var btWriter: OutputStreamWriter? = null
    private var btReader: BufferedReader? = null

    private var fastBaseUrl: String? = null
    private var fastDeviceId: String? = null
    private var fastSecret: String? = null
    private var fastWifiReady: Boolean = false

    private var progressSink: EventChannel.EventSink? = null
    private var pendingSharedText: String? = null
    private var pendingSharedUris: MutableList<Uri> = mutableListOf()
    private var pendingFilePickerResult: MethodChannel.Result? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ensureNotificationChannel()
        handleIncomingIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val mgr = getSystemService(NOTIFICATION_SERVICE) as NotificationManager
            val ch = NotificationChannel(
                notifChannelId,
                "FastFS File Transfers",
                NotificationManager.IMPORTANCE_LOW
            )
            ch.description = "Live upload and download progress with Ubuntu FastFS"
            mgr.createNotificationChannel(ch)
        }
    }

    private fun updateTransferNotification(
        title: String,
        subtitle: String,
        percent: Int,
        ongoing: Boolean
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val mgr = getSystemService(NOTIFICATION_SERVICE) as NotificationManager
        val builder = NotificationCompat.Builder(this, notifChannelId)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(title)
            .setContentText(subtitle)
            .setOnlyAlertOnce(true)
            .setOngoing(ongoing)
        if (ongoing) {
            builder.setProgress(100, percent.coerceIn(0, 100), percent < 0)
        } else {
            builder.setProgress(0, 0, false).setAutoCancel(true)
        }
        mgr.notify(4589, builder.build())
    }

    private fun emitProgress(
        direction: String,
        fileName: String,
        bytesDone: Long,
        totalBytes: Long,
        mbPerSec: Double,
        done: Boolean,
        category: String
    ) {
        val pct = if (totalBytes > 0) ((bytesDone * 100) / totalBytes).toInt().coerceIn(0, 100) else 0
        val payload = mapOf(
            "direction" to direction,
            "fileName" to fileName,
            "bytesDone" to bytesDone,
            "totalBytes" to totalBytes,
            "percent" to pct,
            "mbPerSec" to mbPerSec,
            "done" to done,
            "category" to category
        )
        runOnUiThread {
            progressSink?.success(payload)
        }
        val arrow = if (direction == "upload") "Sending to Ubuntu" else "Receiving from Ubuntu"
        val sub = if (done) {
            "$fileName → FastFS/$category (${String.format("%.1f", mbPerSec)} MB/s)"
        } else {
            "$fileName • $pct% (${String.format("%.1f", mbPerSec)} MB/s)"
        }
        updateTransferNotification(arrow, sub, pct, !done)
    }

    private fun categorizeFilename(fileName: String): String {
        val ext = fileName.substringAfterLast('.', "").lowercase()
        return when (ext) {
            "jpg", "jpeg", "png", "webp", "gif", "heic", "heif", "svg", "bmp", "avif", "ico", "tif", "tiff" -> "Images"
            "mp4", "mkv", "mov", "webm", "avi", "m4v", "3gp" -> "Videos"
            "mp3", "wav", "flac", "ogg", "m4a", "aac", "opus" -> "Audio"
            "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "rtf", "odt", "epub" -> "Documents"
            "zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "zst", "deb", "apk", "iso" -> "Archives"
            else -> "Other"
        }
    }

    private fun handleIncomingIntent(intent: Intent?) {
        if (intent?.action == Intent.ACTION_SEND) {
            val txt = intent.getStringExtra(Intent.EXTRA_TEXT)
            if (!txt.isNullOrBlank()) {
                pendingSharedText = txt
                return
            }
            val uri: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableExtra(Intent.EXTRA_STREAM)
            }
            if (uri != null) {
                pendingSharedUris.clear()
                pendingSharedUris.add(uri)
            }
        } else if (intent?.action == Intent.ACTION_SEND_MULTIPLE) {
            val uris: ArrayList<Uri>? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
            }
            if (!uris.isNullOrEmpty()) {
                pendingSharedUris.clear()
                pendingSharedUris.addAll(uris)
            }
        }
    }

    private fun resolveFileMeta(uri: Uri): Pair<String, Long> {
        var name = uri.lastPathSegment?.substringAfterLast('/') ?: "file.bin"
        var size = -1L
        contentResolver.query(uri, null, null, null, null)?.use { cursor ->
            val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
            if (cursor.moveToFirst()) {
                if (nameIdx >= 0) name = cursor.getString(nameIdx) ?: name
                if (sizeIdx >= 0) size = cursor.getLong(sizeIdx)
            }
        }
        return Pair(name, size)
    }

    private fun hasBtPermission(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return true
        return ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.BLUETOOTH_CONNECT
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun requestRuntimePermissions() {
        val perms = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            perms.add(Manifest.permission.BLUETOOTH_CONNECT)
            perms.add(Manifest.permission.BLUETOOTH_SCAN)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            perms.add(Manifest.permission.POST_NOTIFICATIONS)
        }
        if (perms.isNotEmpty()) {
            ActivityCompat.requestPermissions(this, perms.toTypedArray(), 1001)
        }
    }

    private fun getAdapter(): BluetoothAdapter? {
        val mgr = getSystemService(BLUETOOTH_SERVICE) as? BluetoothManager
        return mgr?.adapter
    }

    private fun probeWifiFastPath(baseUrl: String): Boolean {
        return try {
            val conn = URL("$baseUrl/health").openConnection() as HttpURLConnection
            conn.connectTimeout = 600
            conn.readTimeout = 600
            conn.requestMethod = "GET"
            val code = conn.responseCode
            conn.disconnect()
            code == 200
        } catch (_: Exception) {
            false
        }
    }

    private fun startOutgoingPollLoop() {
        pollTask?.cancel(false)
        pollTask = pollExec.scheduleWithFixedDelay({
            val base = fastBaseUrl ?: return@scheduleWithFixedDelay
            val devId = fastDeviceId ?: return@scheduleWithFixedDelay
            val sec = fastSecret ?: return@scheduleWithFixedDelay
            if (!fastWifiReady || !pollingBusy.compareAndSet(false, true)) return@scheduleWithFixedDelay
            try {
                val conn = URL("$base/api/outgoing").openConnection() as HttpURLConnection
                conn.requestMethod = "GET"
                conn.connectTimeout = 1500
                conn.readTimeout = 2000
                conn.setRequestProperty("X-FastFS-Device", devId)
                conn.setRequestProperty("X-FastFS-Secret", sec)
                if (conn.responseCode == 200) {
                    val body = conn.inputStream.bufferedReader().readText()
                    conn.disconnect()
                    val items = JSONObject(body).optJSONArray("items")
                    if (items != null && items.length() > 0) {
                        for (i in 0 until items.length()) {
                            val obj = items.getJSONObject(i)
                            val id = obj.getLong("id")
                            val rPath = obj.getString("path")
                            val rName = obj.getString("name")
                            val rSize = obj.optLong("size_bytes", 0L)
                            downloadUbuntuFileSync(rPath, rName, rSize)
                            // Acknowledge receipt so Ubuntu clears it from the queue
                            val ack = URL("$base/api/outgoing/ack").openConnection() as HttpURLConnection
                            ack.requestMethod = "POST"
                            ack.doOutput = true
                            ack.setRequestProperty("Content-Type", "application/json")
                            ack.setRequestProperty("X-FastFS-Device", devId)
                            ack.setRequestProperty("X-FastFS-Secret", sec)
                            ack.outputStream.use { it.write("""{"id":$id}""".toByteArray()) }
                            ack.responseCode
                            ack.disconnect()
                        }
                    }
                } else {
                    conn.disconnect()
                }
            } catch (_: Exception) {
                // Silent retry on next poll
            } finally {
                pollingBusy.set(false)
            }
        }, 2, 2, TimeUnit.SECONDS)
    }

    private fun downloadUbuntuFileSync(remotePath: String, fileName: String, knownSize: Long): Map<String, Any> {
        val base = fastBaseUrl ?: throw IllegalStateException("Turbo Wi-Fi required")
        val devId = fastDeviceId ?: throw IllegalStateException("Not paired")
        val sec = fastSecret ?: throw IllegalStateException("Not paired")
        val category = categorizeFilename(fileName)

        val startNs = System.nanoTime()
        val enc = URLEncoder.encode(remotePath, "UTF-8")
        val conn = URL("$base/api/fs/download?path=$enc").openConnection() as HttpURLConnection
        conn.requestMethod = "GET"
        conn.connectTimeout = 4000
        conn.readTimeout = 180000
        conn.setRequestProperty("X-FastFS-Device", devId)
        conn.setRequestProperty("X-FastFS-Secret", sec)
        val code = conn.responseCode
        if (code != 200) {
            conn.disconnect()
            throw IllegalStateException("Ubuntu HTTP $code")
        }

        val totalSize = if (conn.contentLengthLong > 0) conn.contentLengthLong else knownSize
        var totalBytes = 0L
        var lastEmitMs = 0L
        val buf = ByteArray(256 * 1024)

        val writeStream: (java.io.OutputStream) -> Unit = { out ->
            conn.inputStream.use { inp ->
                while (true) {
                    val n = inp.read(buf)
                    if (n <= 0) break
                    out.write(buf, 0, n)
                    totalBytes += n
                    val nowMs = System.currentTimeMillis()
                    if (nowMs - lastEmitMs >= 80) {
                        lastEmitMs = nowMs
                        val secEl = ((System.nanoTime() - startNs) / 1e9).coerceAtLeast(0.001)
                        val speed = (totalBytes / (1024.0 * 1024.0)) / secEl
                        emitProgress("download", fileName, totalBytes, totalSize, speed, false, category)
                    }
                }
                out.flush()
            }
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, fileName)
                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/FastFS/$category")
            }
            val uri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: throw IllegalStateException("Could not create Download entry")
            contentResolver.openOutputStream(uri)?.use(writeStream)
        } else {
            val dir = java.io.File(
                Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
                "FastFS/$category"
            )
            dir.mkdirs()
            java.io.File(dir, fileName).outputStream().use(writeStream)
        }
        conn.disconnect()

        val elapsedSec = ((System.nanoTime() - startNs) / 1e9).coerceAtLeast(0.001)
        val mbPerSec = (totalBytes / (1024.0 * 1024.0)) / elapsedSec
        emitProgress("download", fileName, totalBytes, totalBytes, mbPerSec, true, category)
        return mapOf("bytes" to totalBytes, "mbPerSec" to mbPerSec, "category" to category)
    }

    private fun collectTreeFiles(treeUri: Uri): List<UploadItem> {
        val items = mutableListOf<UploadItem>()
        val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
        val rootName = rootDocId.substringAfterLast(':').substringAfterLast('/').ifBlank { "Folder" }

        fun walk(parentDocId: String, prefix: String) {
            val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
            val projection = arrayOf(
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE
            )
            contentResolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
                while (cursor.moveToNext()) {
                    val docId = cursor.getString(0) ?: continue
                    val name = cursor.getString(1) ?: "file.bin"
                    val mime = cursor.getString(2) ?: ""
                    val size = if (cursor.isNull(3)) -1L else cursor.getLong(3)
                    val rel = "$prefix/$name"
                    if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
                        walk(docId, rel)
                    } else {
                        val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
                        items.add(UploadItem(docUri, name, size, rel))
                    }
                }
            }
        }

        walk(rootDocId, rootName)
        return items
    }

    private fun streamUploadUris(uris: List<Uri>): Map<String, Any> {
        val items = uris.map { uri ->
            val (name, size) = resolveFileMeta(uri)
            UploadItem(uri, name, size, null)
        }
        return streamUploadItems(items)
    }

    private fun streamUploadItems(items: List<UploadItem>): Map<String, Any> {
        val startNs = System.nanoTime()
        var grandTotalBytes = 0L
        var sentCount = 0
        val base = fastBaseUrl
        val devId = fastDeviceId
        val secret = fastSecret
        val useWifi = fastWifiReady && base != null && devId != null && secret != null
        val mode = if (useWifi) "wifi" else "bluetooth"
        val isFolderBatch = items.any { it.relPath != null }

        if (useWifi) {
            for (item in items) {
                val name = item.name
                val knownSize = item.size
                val category = item.relPath?.substringBefore('/') ?: categorizeFilename(name)
                val encName = URLEncoder.encode(name, "UTF-8")
                val relParam = if (item.relPath != null) {
                    "&relpath=${URLEncoder.encode(item.relPath, "UTF-8")}&quiet=1"
                } else {
                    ""
                }
                val conn = URL("$base/api/upload-raw?name=$encName$relParam").openConnection() as HttpURLConnection
                conn.requestMethod = "PUT"
                conn.doOutput = true
                conn.connectTimeout = 4000
                conn.readTimeout = 180000
                conn.setChunkedStreamingMode(256 * 1024)
                conn.setRequestProperty("X-FastFS-Device", devId!!)
                conn.setRequestProperty("X-FastFS-Secret", secret!!)
                conn.setRequestProperty("Content-Type", "application/octet-stream")

                val fileStartNs = System.nanoTime()
                var fileBytes = 0L
                var lastEmitMs = 0L
                contentResolver.openInputStream(item.uri)?.use { input ->
                    conn.outputStream.use { out ->
                        val buf = ByteArray(256 * 1024)
                        while (true) {
                            val n = input.read(buf)
                            if (n <= 0) break
                            out.write(buf, 0, n)
                            fileBytes += n
                            grandTotalBytes += n
                            val nowMs = System.currentTimeMillis()
                            if (nowMs - lastEmitMs >= 80) {
                                lastEmitMs = nowMs
                                val secEl = ((System.nanoTime() - fileStartNs) / 1e9).coerceAtLeast(0.001)
                                val speed = (fileBytes / (1024.0 * 1024.0)) / secEl
                                val label = if (isFolderBatch) "${sentCount + 1}/${items.size} $name" else name
                                emitProgress("upload", label, fileBytes, knownSize, speed, false, category)
                            }
                        }
                        out.flush()
                    }
                }
                val code = conn.responseCode
                conn.disconnect()
                if (code != 200) throw IllegalStateException("Ubuntu HTTP $code on $name")
                val fileSec = ((System.nanoTime() - fileStartNs) / 1e9).coerceAtLeast(0.001)
                sentCount++
                val isLast = sentCount == items.size
                emitProgress(
                    "upload",
                    if (isFolderBatch && isLast) "$category ($sentCount files)" else name,
                    fileBytes,
                    fileBytes,
                    (fileBytes / (1024.0 * 1024.0)) / fileSec,
                    !isFolderBatch || isLast,
                    category
                )
            }
        } else {
            val w = btWriter ?: throw IllegalStateException("Not connected to Ubuntu")
            val r = btReader ?: throw IllegalStateException("Not connected to Ubuntu")
            for (item in items) {
                val name = item.name
                val category = item.relPath?.substringBefore('/') ?: categorizeFilename(name)
                val bytes = contentResolver.openInputStream(item.uri)?.use { it.readBytes() }
                    ?: throw IllegalStateException("Cannot read $name")
                grandTotalBytes += bytes.size
                emitProgress("upload", name, bytes.size.toLong() / 2, bytes.size.toLong(), 0.2, false, category)
                val obj = JSONObject()
                obj.put("bt_op", "send_file")
                obj.put("file_name", name)
                obj.put("data_base64", Base64.encodeToString(bytes, Base64.NO_WRAP))
                synchronized(this) {
                    w.write(obj.toString() + "\n")
                    w.flush()
                    r.readLine()
                }
                sentCount++
                emitProgress("upload", name, bytes.size.toLong(), bytes.size.toLong(), 0.2, sentCount == items.size, category)
            }
        }

        val elapsedSec = ((System.nanoTime() - startNs) / 1e9).coerceAtLeast(0.001)
        val mbPerSec = (grandTotalBytes / (1024.0 * 1024.0)) / elapsedSec
        return mapOf(
            "count" to sentCount,
            "bytes" to grandTotalBytes,
            "mbPerSec" to mbPerSec,
            "mode" to mode
        )
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == pickFilesReqCode || requestCode == pickFolderReqCode) {
            val cb = pendingFilePickerResult
            pendingFilePickerResult = null
            if (cb == null) return
            if (resultCode != Activity.RESULT_OK || data == null) {
                cb.success(null)
                return
            }
            if (requestCode == pickFolderReqCode) {
                val treeUri = data.data
                if (treeUri == null) {
                    cb.success(null)
                    return
                }
                ioExec.execute {
                    try {
                        val items = collectTreeFiles(treeUri)
                        if (items.isEmpty()) {
                            runOnUiThread { cb.error("EMPTY_FOLDER", "Selected folder has no files", null) }
                            return@execute
                        }
                        val res = streamUploadItems(items)
                        runOnUiThread { cb.success(res) }
                    } catch (e: Exception) {
                        runOnUiThread { cb.error("UPLOAD_ERR", e.message ?: "Folder upload failed", null) }
                    }
                }
                return
            }
            val uris = mutableListOf<Uri>()
            val clip = data.clipData
            if (clip != null) {
                for (i in 0 until clip.itemCount) uris.add(clip.getItemAt(i).uri)
            } else if (data.data != null) {
                uris.add(data.data!!)
            }
            if (uris.isEmpty()) {
                cb.success(null)
                return
            }
            ioExec.execute {
                try {
                    val res = streamUploadUris(uris)
                    runOnUiThread { cb.success(res) }
                } catch (e: Exception) {
                    runOnUiThread { cb.error("UPLOAD_ERR", e.message ?: "Upload failed", null) }
                }
            }
        }
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val prefs = getSharedPreferences("fastfs_prefs", MODE_PRIVATE)

        EventChannel(flutterEngine.dartExecutor.binaryMessenger, progressChannelName)
            .setStreamHandler(object : EventChannel.StreamHandler {
                override fun onListen(arguments: Any?, events: EventChannel.EventSink?) {
                    progressSink = events
                }
                override fun onCancel(arguments: Any?) {
                    progressSink = null
                }
            })

        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, channelName)
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "getLastDevice" -> {
                        val addr = prefs.getString("last_bt_addr", null)
                        val name = prefs.getString("last_bt_name", null)
                        if (addr != null && name != null) {
                            result.success(mapOf("name" to name, "address" to addr))
                        } else {
                            result.success(null)
                        }
                    }
                    "listPairedDevices" -> {
                        if (!hasBtPermission()) {
                            requestRuntimePermissions()
                            result.error("NO_PERMISSION", "Grant Bluetooth & Notification permissions.", null)
                            return@setMethodCallHandler
                        }
                        val adapter = getAdapter()
                        if (adapter == null || !adapter.isEnabled) {
                            result.error("BT_OFF", "Enable Bluetooth on your Pixel 9 first.", null)
                            return@setMethodCallHandler
                        }
                        val list = adapter.bondedDevices.map { dev ->
                            mapOf("name" to (dev.name ?: dev.address), "address" to dev.address)
                        }
                        result.success(list)
                    }
                    "connect" -> {
                        val address = call.argument<String>("address")
                        val devName = call.argument<String>("name") ?: address ?: "Ubuntu"
                        if (address.isNullOrBlank()) {
                            result.error("BAD_ARGS", "Missing Bluetooth address", null)
                            return@setMethodCallHandler
                        }
                        if (!hasBtPermission()) {
                            requestRuntimePermissions()
                            result.error("NO_PERMISSION", "Bluetooth permission required", null)
                            return@setMethodCallHandler
                        }
                        ioExec.execute {
                            try {
                                btSocket?.close()
                                val adapter = getAdapter() ?: throw IllegalStateException("No BT adapter")
                                val device = adapter.getRemoteDevice(address)
                                adapter.cancelDiscovery()

                                var connected: BluetoothSocket? = null
                                var lastErr: Exception? = null
                                try {
                                    val m = device.javaClass.getMethod("createRfcommSocket", Int::class.javaPrimitiveType)
                                    val s = m.invoke(device, 22) as BluetoothSocket
                                    s.connect()
                                    connected = s
                                } catch (e: Exception) {
                                    lastErr = e
                                }
                                if (connected == null) {
                                    try {
                                        val s = device.createRfcommSocketToServiceRecord(serviceUuid)
                                        s.connect()
                                        connected = s
                                    } catch (e: Exception) {
                                        lastErr = e
                                    }
                                }

                                val sock = connected ?: throw (lastErr ?: IllegalStateException("RFCOMM connect failed"))
                                btSocket = sock
                                val w = OutputStreamWriter(sock.outputStream, Charsets.UTF_8)
                                val r = BufferedReader(InputStreamReader(sock.inputStream, Charsets.UTF_8))
                                btWriter = w
                                btReader = r

                                prefs.edit().putString("last_bt_addr", address).putString("last_bt_name", devName).apply()

                                fastWifiReady = false
                                synchronized(this) {
                                    w.write("""{"bt_op":"handshake"}""" + "\n")
                                    w.flush()
                                    val hsLine = r.readLine()
                                    if (hsLine != null) {
                                        val hs = JSONObject(hsLine)
                                        val url = hs.optString("fast_url", "")
                                        val id = hs.optString("device_id", "")
                                        val sec = hs.optString("secret", "")
                                        if (url.isNotEmpty() && id.isNotEmpty() && sec.isNotEmpty()) {
                                            fastBaseUrl = url
                                            fastDeviceId = id
                                            fastSecret = sec
                                            fastWifiReady = probeWifiFastPath(url)
                                        }
                                    }
                                }
                                if (fastWifiReady) {
                                    startOutgoingPollLoop()
                                }

                                runOnUiThread {
                                    result.success(
                                        mapOf(
                                            "connected" to true,
                                            "wifiFast" to fastWifiReady,
                                            "fastUrl" to (fastBaseUrl ?: "")
                                        )
                                    )
                                }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("BT_CONNECT", e.message ?: "Connect failed", null) }
                            }
                        }
                    }
                    "sendJson" -> {
                        val jsonLine = call.argument<String>("json") ?: ""
                        ioExec.execute {
                            try {
                                val parsed = JSONObject(jsonLine)
                                val op = parsed.optString("bt_op", "")
                                if (fastWifiReady && fastBaseUrl != null && fastDeviceId != null && fastSecret != null) {
                                    if (op == "event") {
                                        val payloadStr = parsed.getJSONObject("payload").toString()
                                        val conn = URL("$fastBaseUrl/api/event").openConnection() as HttpURLConnection
                                        conn.requestMethod = "POST"
                                        conn.doOutput = true
                                        conn.connectTimeout = 1500
                                        conn.readTimeout = 2000
                                        conn.setRequestProperty("Content-Type", "application/json")
                                        conn.setRequestProperty("X-FastFS-Device", fastDeviceId!!)
                                        conn.setRequestProperty("X-FastFS-Secret", fastSecret!!)
                                        conn.outputStream.use { it.write(payloadStr.toByteArray(Charsets.UTF_8)) }
                                        val code = conn.responseCode
                                        conn.disconnect()
                                        if (code == 200) {
                                            runOnUiThread { result.success("""{"ok":true,"message":"wifi"}""") }
                                            return@execute
                                        }
                                    } else if (op == "pull_clipboard") {
                                        val conn = URL("$fastBaseUrl/api/clipboard").openConnection() as HttpURLConnection
                                        conn.requestMethod = "GET"
                                        conn.connectTimeout = 1500
                                        conn.readTimeout = 2000
                                        conn.setRequestProperty("X-FastFS-Device", fastDeviceId!!)
                                        conn.setRequestProperty("X-FastFS-Secret", fastSecret!!)
                                        if (conn.responseCode == 200) {
                                            val resp = conn.inputStream.bufferedReader().readText()
                                            conn.disconnect()
                                            runOnUiThread { result.success(resp) }
                                            return@execute
                                        }
                                        conn.disconnect()
                                    }
                                }

                                val w = btWriter ?: throw IllegalStateException("Not connected")
                                val r = btReader ?: throw IllegalStateException("Not connected")
                                val reply = synchronized(this) {
                                    w.write(jsonLine + "\n")
                                    w.flush()
                                    r.readLine() ?: """{"ok":false,"message":"closed"}"""
                                }
                                runOnUiThread { result.success(reply) }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("BT_SEND", e.message ?: "Send failed", null) }
                            }
                        }
                    }
                    "pickAndSendFiles" -> {
                        pendingFilePickerResult = result
                        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                            addCategory(Intent.CATEGORY_OPENABLE)
                            type = "*/*"
                            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                        }
                        @Suppress("DEPRECATION")
                        startActivityForResult(intent, pickFilesReqCode)
                    }
                    "pickAndSendFolder" -> {
                        pendingFilePickerResult = result
                        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                        @Suppress("DEPRECATION")
                        startActivityForResult(intent, pickFolderReqCode)
                    }
                    "getPendingShare" -> {
                        val names = pendingSharedUris.map { resolveFileMeta(it).first }
                        result.success(
                            mapOf(
                                "text" to pendingSharedText,
                                "fileNames" to names,
                                "hasFiles" to pendingSharedUris.isNotEmpty()
                            )
                        )
                    }
                    "sendPendingSharedFiles" -> {
                        val copy = pendingSharedUris.toList()
                        if (copy.isEmpty()) {
                            result.error("NO_FILE", "No shared files pending", null)
                            return@setMethodCallHandler
                        }
                        ioExec.execute {
                            try {
                                val res = streamUploadUris(copy)
                                pendingSharedUris.clear()
                                runOnUiThread { result.success(res) }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("BT_FILE", e.message ?: "File send failed", null) }
                            }
                        }
                    }
                    "listUbuntuDir" -> {
                        val path = call.argument<String>("path") ?: ""
                        ioExec.execute {
                            try {
                                val base = fastBaseUrl
                                val devId = fastDeviceId
                                val sec = fastSecret
                                if (!fastWifiReady || base == null || devId == null || sec == null) {
                                    throw IllegalStateException("Turbo Wi-Fi required to browse Ubuntu folders.")
                                }
                                val enc = URLEncoder.encode(path, "UTF-8")
                                val conn = URL("$base/api/fs/list?path=$enc").openConnection() as HttpURLConnection
                                conn.requestMethod = "GET"
                                conn.connectTimeout = 3000
                                conn.readTimeout = 5000
                                conn.setRequestProperty("X-FastFS-Device", devId)
                                conn.setRequestProperty("X-FastFS-Secret", sec)
                                val code = conn.responseCode
                                if (code != 200) {
                                    conn.disconnect()
                                    throw IllegalStateException("Ubuntu HTTP $code")
                                }
                                val body = conn.inputStream.bufferedReader().readText()
                                conn.disconnect()
                                runOnUiThread { result.success(body) }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("FS_LIST", e.message ?: "List failed", null) }
                            }
                        }
                    }
                    "downloadUbuntuFile" -> {
                        val remotePath = call.argument<String>("path") ?: ""
                        val fileName = call.argument<String>("name") ?: "download.bin"
                        ioExec.execute {
                            try {
                                val res = downloadUbuntuFileSync(remotePath, fileName, 0L)
                                runOnUiThread { result.success(res) }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("FS_DL", e.message ?: "Download failed", null) }
                            }
                        }
                    }
                    else -> result.notImplemented()
                }
            }
    }

    override fun onDestroy() {
        pollTask?.cancel(true)
        try { btSocket?.close() } catch (_: Exception) {}
        super.onDestroy()
    }
}
