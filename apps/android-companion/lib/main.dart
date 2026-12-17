import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

void main() {
  runApp(const FastFsCompanionApp());
}

class FastFsCompanionApp extends StatelessWidget {
  const FastFsCompanionApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'FastFS',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        brightness: Brightness.dark,
        scaffoldBackgroundColor: const Color(0xFF1C1C1E),
        colorScheme: const ColorScheme.dark(
          primary: Color(0xFF2563EB),
          surface: Color(0xFF252528),
        ),
        useMaterial3: true,
      ),
      home: const ContinuityHomePage(),
    );
  }
}

class ContinuityHomePage extends StatefulWidget {
  const ContinuityHomePage({super.key});

  @override
  State<ContinuityHomePage> createState() => _ContinuityHomePageState();
}

class _ContinuityHomePageState extends State<ContinuityHomePage> {
  static const _bt = MethodChannel('com.burujan.fastfs/bluetooth');

  final _clipCtrl = TextEditingController();
  final _urlCtrl = TextEditingController();

  List<Map<String, String>> _pairedDevices = [];
  String? _connectedName;
  bool _wifiTurbo = false;
  List<String> _pendingFiles = [];
  String _status = 'Auto-connecting to your Ubuntu PC...';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _bootstrap();
  }

  Future<void> _bootstrap() async {
    await _checkPendingShare();
    await _loadBluetoothDevices();
    try {
      final last = await _bt.invokeMethod<Map<dynamic, dynamic>>('getLastDevice');
      if (last != null && last['address'] != null) {
        await _connectDevice(last['name'] as String, last['address'] as String);
        return;
      }
      // Auto-connect if there's a paired Ubuntu laptop (non-audio device)
      for (final dev in _pairedDevices) {
        final n = (dev['name'] ?? '').toLowerCase();
        if (n.contains('ubuntu') || n.contains('latitude') || n.contains('linux') || n.contains('pc')) {
          await _connectDevice(dev['name']!, dev['address']!);
          return;
        }
      }
    } on MissingPluginException {
      // Widget test
    }
  }

  Future<void> _loadBluetoothDevices() async {
    try {
      final raw = await _bt.invokeMethod<List<dynamic>>('listPairedDevices');
      if (raw == null) return;
      final list = raw.map((e) => Map<String, String>.from(e as Map)).toList();
      setState(() {
        _pairedDevices = list;
        if (list.isEmpty) {
          _status = 'Pair Ubuntu in Bluetooth settings, then tap Refresh.';
        }
      });
    } on PlatformException catch (e) {
      setState(() => _status = e.message ?? 'Grant Bluetooth permission');
    } on MissingPluginException {
      // Widget test
    }
  }

  Future<void> _checkPendingShare() async {
    try {
      final raw = await _bt.invokeMethod<Map<dynamic, dynamic>>('getPendingShare');
      if (raw == null) return;
      final txt = raw['text'] as String?;
      final hasFiles = raw['hasFiles'] == true;
      final names = (raw['fileNames'] as List<dynamic>?)?.cast<String>() ?? [];
      setState(() {
        if (txt != null && txt.isNotEmpty) {
          if (txt.startsWith('http://') || txt.startsWith('https://')) {
            _urlCtrl.text = txt;
          } else {
            _clipCtrl.text = txt;
          }
        }
        if (hasFiles && names.isNotEmpty) {
          _pendingFiles = names;
        }
      });
    } on MissingPluginException {
      // Widget test
    }
  }

  Future<void> _connectDevice(String name, String address) async {
    setState(() {
      _busy = true;
      _status = 'Connecting to $name...';
    });
    try {
      final res = await _bt.invokeMethod<Map<dynamic, dynamic>>(
        'connect',
        {'address': address, 'name': name},
      );
      final fast = res?['wifiFast'] == true;
      setState(() {
        _connectedName = name;
        _wifiTurbo = fast;
        _status = fast
            ? 'Connected to $name • Turbo Wi-Fi Active (Raw Streaming)'
            : 'Connected to $name • Bluetooth Continuity (Offline Ready)';
      });
    } on PlatformException catch (e) {
      setState(() => _status = 'Connect failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _sendEvent(Map<String, dynamic> eventPayload, String okMsg) async {
    if (_connectedName == null) {
      setState(() => _status = 'Tap your Ubuntu PC below to connect.');
      return;
    }
    setState(() => _busy = true);
    try {
      final line = jsonEncode({'bt_op': 'event', 'payload': eventPayload});
      final reply = await _bt.invokeMethod<String>('sendJson', {'json': line});
      final decoded = reply != null ? jsonDecode(reply) as Map<String, dynamic> : {};
      setState(() {
        _status = decoded['ok'] == true ? okMsg : 'Error: ${decoded['message']}';
      });
    } on PlatformException catch (e) {
      setState(() => _status = 'Send failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _pullUbuntuClipboard() async {
    if (_connectedName == null) return;
    setState(() => _busy = true);
    try {
      final line = jsonEncode({'bt_op': 'pull_clipboard'});
      final reply = await _bt.invokeMethod<String>('sendJson', {'json': line});
      final decoded = reply != null ? jsonDecode(reply) as Map<String, dynamic> : {};
      final txt = decoded['text'] as String?;
      if (txt != null && txt.isNotEmpty) {
        _clipCtrl.text = txt;
        await Clipboard.setData(ClipboardData(text: txt));
        setState(() => _status = 'Pulled Ubuntu clipboard!');
      } else {
        setState(() => _status = 'Ubuntu clipboard is empty.');
      }
    } on PlatformException catch (e) {
      setState(() => _status = 'Pull failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _pickAndSendFiles() async {
    if (_connectedName == null) {
      setState(() => _status = 'Connect to Ubuntu first.');
      return;
    }
    setState(() {
      _busy = true;
      _status = _wifiTurbo
          ? 'Streaming files over Turbo Wi-Fi...'
          : 'Sending files over Bluetooth...';
    });
    try {
      final res = await _bt.invokeMethod<Map<dynamic, dynamic>>('pickAndSendFiles');
      if (res != null) {
        final count = res['count'];
        final speed = (res['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0';
        final mode = res['mode'] == 'wifi' ? 'Turbo Wi-Fi' : 'Bluetooth';
        setState(() => _status = 'Sent $count file(s) via $mode ($speed MB/s)!');
      } else {
        setState(() => _status = 'Connected to $_connectedName');
      }
    } on PlatformException catch (e) {
      setState(() => _status = 'Upload failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _sendPendingSharedFiles() async {
    if (_connectedName == null) return;
    setState(() {
      _busy = true;
      _status = 'Sending ${_pendingFiles.length} shared file(s)...';
    });
    try {
      final res = await _bt.invokeMethod<Map<dynamic, dynamic>>('sendPendingSharedFiles');
      final speed = (res?['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0';
      final mode = res?['mode'] == 'wifi' ? 'Turbo Wi-Fi' : 'Bluetooth';
      setState(() {
        _pendingFiles = [];
        _status = 'Sent via $mode ($speed MB/s) to Downloads/FastFS!';
      });
    } on PlatformException catch (e) {
      setState(() => _status = 'Send failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Widget _card({required String title, required Widget child}) {
    return Container(
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: const Color(0xFF252528),
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: const Color(0xFF333338)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            title.toUpperCase(),
            style: const TextStyle(
              fontSize: 11,
              fontWeight: FontWeight.w600,
              letterSpacing: 0.6,
              color: Color(0xFFA1A1AA),
            ),
          ),
          const SizedBox(height: 10),
          child,
        ],
      ),
    );
  }

  @override
  void dispose() {
    _clipCtrl.dispose();
    _urlCtrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('FastFS Pixel 9 Companion'),
        backgroundColor: const Color(0xFF18181A),
        actions: [
          IconButton(
            onPressed: _loadBluetoothDevices,
            icon: const Icon(Icons.refresh),
            tooltip: 'Refresh Paired PCs',
          ),
        ],
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
            decoration: BoxDecoration(
              color: const Color(0xFF222226),
              borderRadius: BorderRadius.circular(10),
              border: Border.all(
                color: _connectedName != null
                    ? const Color(0xFF22C55E)
                    : const Color(0xFF333338),
              ),
            ),
            child: Row(
              children: [
                Icon(
                  _wifiTurbo
                      ? Icons.bolt
                      : (_connectedName != null ? Icons.bluetooth_connected : Icons.bluetooth),
                  size: 18,
                  color: _connectedName != null
                      ? const Color(0xFF86EFAC)
                      : const Color(0xFF93C5FD),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    _status,
                    style: TextStyle(
                      fontSize: 12,
                      color: _connectedName != null
                          ? const Color(0xFF86EFAC)
                          : const Color(0xFF93C5FD),
                    ),
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(height: 12),
          SizedBox(
            height: 46,
            child: FilledButton.icon(
              onPressed: _busy ? null : _pickAndSendFiles,
              icon: const Icon(Icons.upload_file),
              label: Text(
                _wifiTurbo
                    ? 'Send Photos / Files (Turbo Wi-Fi)'
                    : 'Send Photos / Files to Ubuntu',
              ),
            ),
          ),
          if (_pendingFiles.isNotEmpty) ...[
            const SizedBox(height: 12),
            _card(
              title: 'Shared Files Ready (${_pendingFiles.length})',
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      _pendingFiles.join(', '),
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(fontSize: 12),
                    ),
                  ),
                  const SizedBox(width: 8),
                  FilledButton(
                    onPressed: _busy ? null : _sendPendingSharedFiles,
                    child: const Text('Send Now'),
                  ),
                ],
              ),
            ),
          ],
          const SizedBox(height: 14),
          _card(
            title: 'Universal Clipboard',
            child: Column(
              children: [
                TextField(
                  controller: _clipCtrl,
                  maxLines: 2,
                  decoration: const InputDecoration(
                    hintText: 'Text, snippet, or 2FA OTP...',
                    isDense: true,
                    border: OutlineInputBorder(),
                  ),
                ),
                const SizedBox(height: 8),
                Row(
                  children: [
                    Expanded(
                      child: FilledButton(
                        onPressed: _busy
                            ? null
                            : () => _sendEvent(
                                {
                                  'type': 'clipboard_sync',
                                  'text': _clipCtrl.text.trim(),
                                  'source_device': 'Pixel 9',
                                  'is_otp': false,
                                },
                                'Copied to Ubuntu clipboard!',
                              ),
                        child: const Text('Send to Ubuntu'),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: OutlinedButton(
                        onPressed: _busy ? null : _pullUbuntuClipboard,
                        child: const Text('Pull Ubuntu'),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
          const SizedBox(height: 14),
          _card(
            title: 'Browser Link Handoff',
            child: Row(
              children: [
                Expanded(
                  child: TextField(
                    controller: _urlCtrl,
                    decoration: const InputDecoration(
                      hintText: 'https://...',
                      isDense: true,
                      border: OutlineInputBorder(),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                FilledButton(
                  onPressed: _busy
                      ? null
                      : () => _sendEvent(
                          {'type': 'open_url', 'url': _urlCtrl.text.trim()},
                          'Opened on Ubuntu browser!',
                        ),
                  child: const Text('Open'),
                ),
              ],
            ),
          ),
          const SizedBox(height: 14),
          _card(
            title: 'Ubuntu Media & System Remote',
            child: Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final item in const [
                  ('Prev', 'media_control', 'prev'),
                  ('Play / Pause', 'media_control', 'play_pause'),
                  ('Next', 'media_control', 'next'),
                  ('Vol -', 'media_control', 'vol_down'),
                  ('Vol +', 'media_control', 'vol_up'),
                  ('Mute', 'media_control', 'mute'),
                  ('Ping Ubuntu', 'system_control', 'ping'),
                  ('Lock Screen', 'system_control', 'lock_screen'),
                ])
                  OutlinedButton(
                    onPressed: _busy
                        ? null
                        : () => _sendEvent(
                            {'type': item.$2, 'action': item.$3},
                            'Sent ${item.$1} to Ubuntu!',
                          ),
                    child: Text(item.$1),
                  ),
              ],
            ),
          ),
          const SizedBox(height: 14),
          _card(
            title: 'Bluetooth Direct (No Wi-Fi / No Cable)',
            child: _pairedDevices.isEmpty
                ? const Text(
                    'Pair your Ubuntu laptop in Bluetooth settings, then tap Refresh.',
                    style: TextStyle(fontSize: 12, color: Color(0xFFA1A1AA)),
                  )
                : Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: _pairedDevices.map((dev) {
                      final name = dev['name'] ?? 'Unknown';
                      final addr = dev['address'] ?? '';
                      final isConn = _connectedName == name;
                      return FilledButton.tonalIcon(
                        onPressed: _busy ? null : () => _connectDevice(name, addr),
                        icon: Icon(
                          isConn ? Icons.bluetooth_connected : Icons.bluetooth,
                          size: 16,
                        ),
                        label: Text(name),
                      );
                    }).toList(),
                  ),
          ),
        ],
      ),
    );
  }
}
