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
  String? _pendingFileName;
  String _status = 'Pair Ubuntu in Bluetooth settings, then tap Refresh & Connect (No Wi-Fi or Cable needed).';
  bool _busy = false;

  @override
  void initState() {
    super.initState();
    _loadBluetoothDevices();
    _checkPendingShare();
  }

  Future<void> _loadBluetoothDevices() async {
    try {
      final raw = await _bt.invokeMethod<List<dynamic>>('listPairedDevices');
      if (raw == null) return;
      final list = raw
          .map((e) => Map<String, String>.from(e as Map))
          .toList();
      setState(() {
        _pairedDevices = list;
        if (list.isEmpty) {
          _status = 'No paired Bluetooth PCs found. Pair your Ubuntu laptop in Android Bluetooth settings first.';
        }
      });
    } on PlatformException catch (e) {
      setState(() => _status = e.message ?? 'Bluetooth permission needed');
    } on MissingPluginException {
      // Running in widget test environment
    }
  }

  Future<void> _checkPendingShare() async {
    try {
      final raw = await _bt.invokeMethod<Map<dynamic, dynamic>>('getPendingShare');
      if (raw == null) return;
      final txt = raw['text'] as String?;
      final hasFile = raw['hasFile'] == true;
      final fileName = raw['fileName'] as String?;
      setState(() {
        if (txt != null && txt.isNotEmpty) {
          if (txt.startsWith('http://') || txt.startsWith('https://')) {
            _urlCtrl.text = txt;
          } else {
            _clipCtrl.text = txt;
          }
        }
        if (hasFile && fileName != null) {
          _pendingFileName = fileName;
        }
      });
    } on MissingPluginException {
      // Widget test
    }
  }

  Future<void> _connectDevice(String name, String address) async {
    setState(() {
      _busy = true;
      _status = 'Connecting to $name over Bluetooth...';
    });
    try {
      await _bt.invokeMethod('connect', {'address': address});
      setState(() {
        _connectedName = name;
        _status = 'Connected to $name via Bluetooth (Zero Wi-Fi, Zero Cable)!';
      });
    } on PlatformException catch (e) {
      setState(() => _status = 'Bluetooth connect failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _sendBtEvent(Map<String, dynamic> eventPayload, String okMsg) async {
    if (_connectedName == null) {
      setState(() => _status = 'Connect to your Ubuntu PC via Bluetooth first.');
      return;
    }
    setState(() => _busy = true);
    try {
      final line = jsonEncode({'bt_op': 'event', 'payload': eventPayload});
      final reply = await _bt.invokeMethod<String>('sendJson', {'json': line});
      final decoded = reply != null ? jsonDecode(reply) as Map<String, dynamic> : {};
      setState(() {
        _status = decoded['ok'] == true ? okMsg : 'Ubuntu error: ${decoded['message']}';
      });
    } on PlatformException catch (e) {
      setState(() => _status = 'Bluetooth send failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _pullUbuntuClipboard() async {
    if (_connectedName == null) {
      setState(() => _status = 'Connect to your Ubuntu PC via Bluetooth first.');
      return;
    }
    setState(() => _busy = true);
    try {
      final line = jsonEncode({'bt_op': 'pull_clipboard'});
      final reply = await _bt.invokeMethod<String>('sendJson', {'json': line});
      final decoded = reply != null ? jsonDecode(reply) as Map<String, dynamic> : {};
      final txt = decoded['text'] as String?;
      if (txt != null && txt.isNotEmpty) {
        _clipCtrl.text = txt;
        await Clipboard.setData(ClipboardData(text: txt));
        setState(() => _status = 'Pulled Ubuntu clipboard over Bluetooth!');
      } else {
        setState(() => _status = 'Ubuntu clipboard is empty.');
      }
    } on PlatformException catch (e) {
      setState(() => _status = 'Pull failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _sendSharedFile() async {
    if (_connectedName == null) {
      setState(() => _status = 'Connect via Bluetooth first to send $_pendingFileName.');
      return;
    }
    setState(() {
      _busy = true;
      _status = 'Sending $_pendingFileName over Bluetooth...';
    });
    try {
      final reply = await _bt.invokeMethod<String>('sendPendingSharedFile');
      final decoded = reply != null ? jsonDecode(reply) as Map<String, dynamic> : {};
      setState(() {
        _pendingFileName = null;
        _status = decoded['ok'] == true
            ? 'Sent to Ubuntu Downloads/FastFS!'
            : 'Failed: ${decoded['message']}';
      });
    } on PlatformException catch (e) {
      setState(() => _status = 'File send failed: ${e.message}');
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
            tooltip: 'Refresh Paired Bluetooth PCs',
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
              borderRadius: BorderRadius.circular(8),
              border: Border.all(
                color: _connectedName != null
                    ? const Color(0xFF22C55E)
                    : const Color(0xFF333338),
              ),
            ),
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
          if (_pendingFileName != null) ...[
            const SizedBox(height: 12),
            _card(
              title: 'Shared File Ready to Send',
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      _pendingFileName!,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(fontSize: 13),
                    ),
                  ),
                  const SizedBox(width: 8),
                  FilledButton(
                    onPressed: _busy ? null : _sendSharedFile,
                    child: const Text('Send to Ubuntu'),
                  ),
                ],
              ),
            ),
          ],
          const SizedBox(height: 14),
          _card(
            title: 'Bluetooth Direct (No Wi-Fi / No Cable)',
            child: _pairedDevices.isEmpty
                ? const Text(
                    'Pair your Ubuntu laptop in Android Bluetooth settings, then tap Refresh (top right).',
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
                            : () => _sendBtEvent(
                                {
                                  'type': 'clipboard_sync',
                                  'text': _clipCtrl.text.trim(),
                                  'source_device': 'Pixel 9',
                                  'is_otp': false,
                                },
                                'Copied to Ubuntu clipboard over Bluetooth!',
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
                      : () => _sendBtEvent(
                          {'type': 'open_url', 'url': _urlCtrl.text.trim()},
                          'Opened URL on Ubuntu!',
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
                        : () => _sendBtEvent(
                            {'type': item.$2, 'action': item.$3},
                            'Sent ${item.$1} over Bluetooth!',
                          ),
                    child: Text(item.$1),
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}
