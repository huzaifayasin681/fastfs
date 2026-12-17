package com.burujan.fastfs_companion

import android.Manifest
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothSocket
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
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
import java.util.UUID
import java.util.concurrent.Executors

class MainActivity : FlutterActivity() {
    private val channelName = "com.burujan.fastfs/bluetooth"
    private val serviceUuid = UUID.fromString("f457f500-9b3a-4c11-a210-fa57f5000001")
    private val ioExec = Executors.newSingleThreadExecutor()

    private var btSocket: BluetoothSocket? = null
    private var btWriter: OutputStreamWriter? = null
    private var btReader: BufferedReader? = null

    private var pendingSharedText: String? = null
    private var pendingSharedUri: Uri? = null
    private var pendingSharedName: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        handleIncomingIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        if (intent?.action != Intent.ACTION_SEND) return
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
            pendingSharedUri = uri
            pendingSharedName = resolveFileName(uri)
        }
    }

    private fun resolveFileName(uri: Uri): String {
        contentResolver.query(uri, null, null, null, null)?.use { cursor ->
            val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (idx >= 0 && cursor.moveToFirst()) {
                return cursor.getString(idx) ?: "shared_file.bin"
            }
        }
        return uri.lastPathSegment?.substringAfterLast('/') ?: "shared_file.bin"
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

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, channelName)
            .setMethodCallHandler { call, result ->
                when (call.method) {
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
                                val sock = device.createRfcommSocketToServiceRecord(serviceUuid)
                                adapter.cancelDiscovery()
                                sock.connect()
                                btSocket = sock
                                btWriter = OutputStreamWriter(sock.outputStream, Charsets.UTF_8)
                                btReader = BufferedReader(InputStreamReader(sock.inputStream, Charsets.UTF_8))
                                runOnUiThread { result.success(true) }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("BT_CONNECT", e.message ?: "Connect failed", null) }
                            }
                        }
                    }
                    "sendJson" -> {
                        val jsonLine = call.argument<String>("json") ?: ""
                        ioExec.execute {
                            try {
                                val w = btWriter ?: throw IllegalStateException("Not connected over Bluetooth")
                                val r = btReader ?: throw IllegalStateException("Not connected over Bluetooth")
                                w.write(jsonLine + "\n")
                                w.flush()
                                val reply = r.readLine() ?: """{"ok":false,"message":"closed"}"""
                                runOnUiThread { result.success(reply) }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("BT_SEND", e.message ?: "Send failed", null) }
                            }
                        }
                    }
                    "getPendingShare" -> {
                        val out = mapOf(
                            "text" to pendingSharedText,
                            "fileName" to pendingSharedName,
                            "hasFile" to (pendingSharedUri != null)
                        )
                        result.success(out)
                    }
                    "sendPendingSharedFile" -> {
                        val uri = pendingSharedUri
                        val name = pendingSharedName ?: "shared_file.bin"
                        if (uri == null) {
                            result.error("NO_FILE", "No shared file pending", null)
                            return@setMethodCallHandler
                        }
                        ioExec.execute {
                            try {
                                val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() }
                                    ?: throw IllegalStateException("Cannot read shared file")
                                val b64 = Base64.encodeToString(bytes, Base64.NO_WRAP)
                                val obj = JSONObject()
                                obj.put("bt_op", "send_file")
                                obj.put("file_name", name)
                                obj.put("data_base64", b64)
                                val w = btWriter ?: throw IllegalStateException("Connect to Ubuntu via Bluetooth first")
                                val r = btReader ?: throw IllegalStateException("Connect to Ubuntu via Bluetooth first")
                                w.write(obj.toString() + "\n")
                                w.flush()
                                val reply = r.readLine() ?: """{"ok":false}"""
                                pendingSharedUri = null
                                pendingSharedName = null
                                runOnUiThread { result.success(reply) }
                            } catch (e: Exception) {
                                runOnUiThread { result.error("BT_FILE", e.message ?: "File send failed", null) }
                            }
                        }
                    }
                    "clearPendingShare" -> {
                        pendingSharedText = null
                        pendingSharedUri = null
                        pendingSharedName = null
                        result.success(true)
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
