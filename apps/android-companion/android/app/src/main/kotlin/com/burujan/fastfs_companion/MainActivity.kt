package com.burujan.fastfs_companion

import android.Manifest
import android.app.Activity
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
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Base64
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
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

class MainActivity : FlutterActivity() {
    private val channelName = "com.burujan.fastfs/bluetooth"
    private val serviceUuid = UUID.fromString("f457f500-9b3a-4c11-a210-fa57f5000001")
    private val pickFilesReqCode = 2026
    private val ioExec = Executors.newFixedThreadPool(2)

    private var btSocket: BluetoothSocket? = null
    private var btWriter: OutputStreamWriter? = null
    private var btReader: BufferedReader? = null

    private var fastBaseUrl: String? = null
    private var fastDeviceId: String? = null
    private var fastSecret: String? = null
    private var fastWifiReady: Boolean = false

    private var pendingSharedText: String? = null
    private var pendingSharedUris: MutableList<Uri> = mutableListOf()
    private var pendingFilePickerResult: MethodChannel.Result? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        handleIncomingIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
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

    private fun resolveFileName(uri: Uri): String {
        contentResolver.query(uri, null, null, null, null)?.use { cursor ->
            val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (idx >= 0 && cursor.moveToFirst()) {
                return cursor.getString(idx) ?: "file.bin"
            }
        }
        return uri.lastPathSegment?.substringAfterLast('/') ?: "file.bin"
    }

    private fun hasBtPermission(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return true
        return ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.BLUETOOTH_CONNECT
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun requestBtPermission() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            ActivityCompat.requestPermissions(
                this,
                arrayOf(Manifest.permission.BLUETOOTH_CONNECT, Manifest.permission.BLUETOOTH_SCAN),
                1001
            )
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

    private fun streamUploadUris(uris: List<Uri>): Map<String, Any> {
        val startNs = System.nanoTime()
        var totalBytes = 0L
        var sentCount = 0
        var mode = "bluetooth"

        val base = fastBaseUrl
        val devId = fastDeviceId
        val secret = fastSecret
        val useWifi = fastWifiReady && base != null && devId != null && secret != null

        if (useWifi) {
            mode = "wifi"
            for (uri in uris) {
                val name = resolveFileName(uri)
                val encName = URLEncoder.encode(name, "UTF-8")
                val conn = URL("$base/api/upload-raw?name=$encName").openConnection() as HttpURLConnection
                conn.requestMethod = "PUT"
                conn.doOutput = true
                conn.connectTimeout = 4000
                conn.readTimeout = 120000
                conn.setChunkedStreamingMode(256 * 1024)
                conn.setRequestProperty("X-FastFS-Device", devId!!)
                conn.setRequestProperty("X-FastFS-Secret", secret!!)
                conn.setRequestProperty("Content-Type", "application/octet-stream")

                contentResolver.openInputStream(uri)?.use { input ->
                    conn.outputStream.use { out ->
                        val buf = ByteArray(256 * 1024)
                        while (true) {
                            val n = input.read(buf)
                            if (n <= 0) break
                            out.write(buf, 0, n)
                            totalBytes += n
                        }
                        out.flush()
                    }
                }
                val code = conn.responseCode
                conn.disconnect()
                if (code != 200) throw IllegalStateException("Ubuntu HTTP $code on $name")
                sentCount++
            }
        } else {
            // Offline Bluetooth fallback
            val w = btWriter ?: throw IllegalStateException("Not connected to Ubuntu")
            val r = btReader ?: throw IllegalStateException("Not connected to Ubuntu")
            for (uri in uris) {
                val name = resolveFileName(uri)
                val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() }
                    ?: throw IllegalStateException("Cannot read $name")
                totalBytes += bytes.size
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
            }
        }

        val elapsedSec = ((System.nanoTime() - startNs) / 1e9).coerceAtLeast(0.001)
        val mbPerSec = (totalBytes / (1024.0 * 1024.0)) / elapsedSec
        return mapOf(
            "count" to sentCount,
            "bytes" to totalBytes,
            "mbPerSec" to mbPerSec,
            "mode" to mode
        )
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == pickFilesReqCode) {
            val cb = pendingFilePickerResult
            pendingFilePickerResult = null
            if (cb == null) return
            if (resultCode != Activity.RESULT_OK || data == null) {
                cb.success(null)
                return
            }
            val uris = mutableListOf<Uri>()
            val clip = data.clipData
            if (clip != null) {
                for (i in 0 until clip.itemCount) {
                    uris.add(clip.getItemAt(i).uri)
                }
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
                            requestBtPermission()
                            result.error("NO_PERMISSION", "Grant Bluetooth permission and tap Refresh.", null)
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
                            requestBtPermission()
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

                                // 1. Direct RFCOMM channel 22 first (instant — no SDP delay!)
                                try {
                                    val m = device.javaClass.getMethod("createRfcommSocket", Int::class.javaPrimitiveType)
                                    val s = m.invoke(device, 22) as BluetoothSocket
                                    s.connect()
                                    connected = s
                                } catch (e: Exception) {
                                    lastErr = e
                                }

                                // 2. Standard SDP UUID fallback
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

                                // Instant Continuity Handshake over Bluetooth -> auto-upgrade to Turbo Wi-Fi if reachable!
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
                                // Fast path: if Wi-Fi is up and this is an event, post over <2ms HTTP!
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

                                // Instant Bluetooth RFCOMM fallback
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
                    "getPendingShare" -> {
                        val names = pendingSharedUris.map { resolveFileName(it) }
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
                                    throw IllegalStateException("Turbo Wi-Fi required to browse Ubuntu folders (allow port 45896/tcp on Ubuntu UFW).")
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
                                val base = fastBaseUrl
                                val devId = fastDeviceId
                                val sec = fastSecret
                                if (!fastWifiReady || base == null || devId == null || sec == null) {
                                    throw IllegalStateException("Turbo Wi-Fi required for file downloads")
                                }
                                val startNs = System.nanoTime()
                                val enc = URLEncoder.encode(remotePath, "UTF-8")
                                val conn = URL("$base/api/fs/download?path=$enc").openConnection() as HttpURLConnection
                                conn.requestMethod = "GET"
                                conn.connectTimeout = 4000
                                conn.readTimeout = 120000
                                conn.setRequestProperty("X-FastFS-Device", devId)
                                conn.setRequestProperty("X-FastFS-Secret", sec)
                                if (conn.responseCode != 200) {
                                    val code = conn.responseCode
                                    conn.disconnect()
                                    throw IllegalStateException("Ubuntu HTTP $code")
                                }

                                var totalBytes = 0L
                                val buf = ByteArray(256 * 1024)
                                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                                    val values = ContentValues().apply {
                                        put(MediaStore.Downloads.DISPLAY_NAME, fileName)
                                        put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/FastFS")
                                    }
                                    val uri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                                        ?: throw IllegalStateException("Could not create Download entry")
                                    contentResolver.openOutputStream(uri)?.use { out ->
                                        conn.inputStream.use { inp ->
                                            while (true) {
                                                val n = inp.read(buf)
                                                if (n <= 0) break
                                                out.write(buf, 0, n)
                                                totalBytes += n
                                            }
                                            out.flush()
                                        }
                                    }
                                } else {
                                    val dir = java.io.File(
                                        Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
                                        "FastFS"
                                    )
                                    dir.mkdirs()
                                    java.io.File(dir, fileName).outputStream().use { out ->
                                        conn.inputStream.use { inp ->
                                            while (true) {
                                                val n = inp.read(buf)
                                                if (n <= 0) break
                                                out.write(buf, 0, n)
                                                totalBytes += n
                                            }
                                            out.flush()
                                        }
                                    }
                                }
                                conn.disconnect()
                                val elapsedSec = ((System.nanoTime() - startNs) / 1e9).coerceAtLeast(0.001)
                                val mbPerSec = (totalBytes / (1024.0 * 1024.0)) / elapsedSec
                                runOnUiThread {
                                    result.success(mapOf("bytes" to totalBytes, "mbPerSec" to mbPerSec))
                                }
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
        try { btSocket?.close() } catch (_: Exception) {}
        super.onDestroy()
    }
}
