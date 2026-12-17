import 'dart:convert';
import 'package:crypto/crypto.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:http/http.dart' as http;

void main() {
  runApp(const FastFsCompanionApp());
}

class FastFsCompanionApp extends StatelessWidget {
  const FastFsCompanionApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'FastFS Companion',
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
  final _pairUrlCtrl = TextEditingController();
  final _clipCtrl = TextEditingController();
  final _urlCtrl = TextEditingController();

  String _hostBase = '';
  String _deviceId = '';
  String _secretHex = '';
  String _status = 'Paste your FastFS Pairing URL from Ubuntu to connect.';
  bool _busy = false;

  bool get _isPaired =>
      _hostBase.isNotEmpty && _deviceId.isNotEmpty && _secretHex.isNotEmpty;

  String _hmacSha256Hex(String secret, String body) {
    final key = utf8.encode(secret);
    final bytes = utf8.encode(body);
    return Hmac(sha256, key).convert(bytes).toString();
  }

  void _applyPairingUrl() {
    final raw = _pairUrlCtrl.text.trim();
    final uri = Uri.tryParse(raw);
    if (uri == null || !uri.hasAuthority) {
      setState(() => _status = 'Invalid pairing URL.');
      return;
    }
    final id = uri.queryParameters['id'] ?? '';
    final secret = uri.queryParameters['secret'] ?? '';
    if (id.isEmpty || secret.isEmpty) {
      setState(() => _status = 'Pairing URL missing id or secret.');
      return;
    }
    setState(() {
      _hostBase = '${uri.scheme}://${uri.authority}';
      _deviceId = id;
      _secretHex = secret;
      _status = 'Paired with $_hostBase (HMAC-SHA256 authenticated).';
    });
  }

  Future<void> _sendEvent(Map<String, dynamic> payload, String okMsg) async {
    if (!_isPaired) {
      setState(() => _status = 'Pair with Ubuntu first.');
      return;
    }
    setState(() => _busy = true);
    try {
      final body = jsonEncode(payload);
      final sig = _hmacSha256Hex(_secretHex, body);
      final res = await http.post(
        Uri.parse('$_hostBase/api/event'),
        headers: {
          'Content-Type': 'application/json',
          'X-FastFS-Device': _deviceId,
          'X-FastFS-Sig': sig,
        },
        body: body,
      );
      setState(() {
        _status = res.statusCode == 200
            ? okMsg
            : 'Ubuntu returned HTTP ${res.statusCode}';
      });
    } catch (e) {
      setState(() => _status = 'Connection error: $e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _pullUbuntuClipboard() async {
    if (!_isPaired) return;
    setState(() => _busy = true);
    try {
      final res = await http.get(
        Uri.parse('$_hostBase/api/clipboard'),
        headers: {
          'X-FastFS-Device': _deviceId,
          'X-FastFS-Secret': _secretHex,
        },
      );
      if (res.statusCode == 200) {
        final data = jsonDecode(res.body) as Map<String, dynamic>;
        final txt = data['text'] as String?;
        if (txt != null && txt.isNotEmpty) {
          _clipCtrl.text = txt;
          await Clipboard.setData(ClipboardData(text: txt));
          setState(() => _status = 'Pulled Ubuntu clipboard to Pixel 9!');
        } else {
          setState(() => _status = 'Ubuntu clipboard is empty.');
        }
      }
    } catch (e) {
      setState(() => _status = 'Clipboard pull failed: $e');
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
    _pairUrlCtrl.dispose();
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
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
            decoration: BoxDecoration(
              color: const Color(0xFF222226),
              borderRadius: BorderRadius.circular(8),
              border: Border.all(color: const Color(0xFF333338)),
            ),
            child: Text(
              _status,
              style: const TextStyle(fontSize: 12, color: Color(0xFF93C5FD)),
            ),
          ),
          const SizedBox(height: 14),
          _card(
            title: 'Ubuntu Pairing (HMAC-SHA256)',
            child: Column(
              children: [
                TextField(
                  controller: _pairUrlCtrl,
                  decoration: const InputDecoration(
                    hintText: 'http://192.168.x.x:45896/pair?id=...&secret=...',
                    isDense: true,
                    border: OutlineInputBorder(),
                  ),
                ),
                const SizedBox(height: 8),
                SizedBox(
                  width: double.infinity,
                  child: FilledButton(
                    onPressed: _applyPairingUrl,
                    child: const Text('Connect to Ubuntu fastfsd'),
                  ),
                ),
              ],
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
                    hintText: 'Text, code snippet, or 2FA OTP...',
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
                          'Opened URL on Ubuntu browser!',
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
                            'Sent ${item.$1} to Ubuntu',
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
