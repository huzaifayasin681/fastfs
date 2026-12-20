import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

void main() {
  runApp(const FastFsCompanionApp());
}

// Refined Pixel OLED Slate + Restrained Cobalt / Emerald palette (native, zero clutter)
const _kCanvas = Color(0xFF0E1013);
const _kSurface = Color(0xFF171A1F);
const _kSurfaceHi = Color(0xFF20242B);
const _kBorder = Color(0xFF292E37);
const _kAccent = Color(0xFF3B82F6);
const _kGreen = Color(0xFF10B981);
const _kTextPrimary = Color(0xFFF3F4F6);
const _kTextMuted = Color(0xFF9CA3AF);

class FastFsCompanionApp extends StatelessWidget {
  const FastFsCompanionApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'FastFS',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        brightness: Brightness.dark,
        scaffoldBackgroundColor: _kCanvas,
        colorScheme: const ColorScheme.dark(
          primary: _kAccent,
          secondary: _kGreen,
          surface: _kSurface,
        ),
        navigationBarTheme: NavigationBarThemeData(
          backgroundColor: _kSurface,
          indicatorColor: _kAccent.withValues(alpha: 0.18),
          labelTextStyle: WidgetStateProperty.all(
            const TextStyle(fontSize: 11, fontWeight: FontWeight.w500),
          ),
        ),
        useMaterial3: true,
      ),
      home: const FastFsHomeShell(),
    );
  }
}

class FastFsHomeShell extends StatefulWidget {
  const FastFsHomeShell({super.key});

  @override
  State<FastFsHomeShell> createState() => _FastFsHomeShellState();
}

class _FastFsHomeShellState extends State<FastFsHomeShell> {
  static const _bt = MethodChannel('com.burujan.fastfs/bluetooth');
  static const _progressEv = EventChannel('com.burujan.fastfs/progress');

  int _tabIndex = 0;
  final _clipCtrl = TextEditingController();
  final _urlCtrl = TextEditingController();

  List<Map<String, String>> _pairedDevices = [];
  String? _connectedName;
  bool _wifiTurbo = false;
  List<String> _pendingFiles = [];
  String _status = 'Connecting to Ubuntu...';
  bool _busy = false;
  Map<String, dynamic>? _activeTransfer;

  // Ubuntu File Explorer state (Tab 2)
  String _ubuntuHome = '';
  String _ubuntuPath = '';
  List<Map<String, dynamic>> _ubuntuEntries = [];
  bool _loadingFiles = false;
  String? _filesError;

  @override
  void initState() {
    super.initState();
    _progressEv.receiveBroadcastStream().listen((ev) {
      if (!mounted || ev is! Map) return;
      final map = Map<String, dynamic>.from(ev);
      setState(() {
        _activeTransfer = map;
        if (map['done'] == true) {
          final dir = map['direction'] == 'upload' ? 'Sent' : 'Received';
          final cat = map['category'] ?? 'Other';
          final spd = (map['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0';
          _status = '$dir ${map['fileName']} → FastFS/$cat ($spd MB/s)';
        }
      });
    }, onError: (_) {});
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
      for (final dev in _pairedDevices) {
        final n = (dev['name'] ?? '').toLowerCase();
        if (n.contains('ubuntu') ||
            n.contains('latitude') ||
            n.contains('linux') ||
            n.contains('pc')) {
          await _connectDevice(dev['name']!, dev['address']!);
          return;
        }
      }
      if (mounted && _connectedName == null) {
        setState(() => _status = 'Tap Devices (top-right) to link your Ubuntu PC.');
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
      if (mounted) setState(() => _pairedDevices = list);
    } on PlatformException catch (e) {
      if (mounted) setState(() => _status = e.message ?? 'Grant Bluetooth permission');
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
      if (mounted) {
        setState(() {
          if (txt != null && txt.isNotEmpty) {
            if (txt.startsWith('http://') || txt.startsWith('https://')) {
              _urlCtrl.text = txt;
            } else {
              _clipCtrl.text = txt;
            }
          }
          if (hasFiles && names.isNotEmpty) _pendingFiles = names;
        });
      }
    } on MissingPluginException {
      // Widget test
    }
  }

  Future<void> _connectDevice(String name, String address) async {
    setState(() {
      _busy = true;
      _status = 'Linking $name...';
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
            ? 'Turbo Wi-Fi Active • Full-Speed Streaming'
            : 'Bluetooth Continuity • Offline Ready';
      });
      if (fast) {
        _loadUbuntuDir('');
      }
    } on PlatformException catch (e) {
      setState(() => _status = 'Connect failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _loadUbuntuDir(String path) async {
    if (!_wifiTurbo) {
      setState(() {
        _filesError =
            'Connect on same Wi-Fi (and allow port 45896/tcp on Ubuntu UFW) to browse Ubuntu folders.';
      });
      return;
    }
    setState(() {
      _loadingFiles = true;
      _filesError = null;
    });
    try {
      final raw = await _bt.invokeMethod<String>('listUbuntuDir', {'path': path});
      if (raw != null) {
        final data = jsonDecode(raw) as Map<String, dynamic>;
        final entries = (data['entries'] as List<dynamic>)
            .map((e) => Map<String, dynamic>.from(e as Map))
            .toList();
        setState(() {
          _ubuntuPath = data['path'] as String? ?? path;
          _ubuntuHome = data['home'] as String? ?? _ubuntuHome;
          _ubuntuEntries = entries;
        });
      }
    } on PlatformException catch (e) {
      setState(() => _filesError = e.message ?? 'Could not list Ubuntu folder');
    } finally {
      if (mounted) setState(() => _loadingFiles = false);
    }
  }

  Future<void> _downloadUbuntuFile(String path, String name) async {
    setState(() {
      _busy = true;
      _status = 'Downloading $name...';
    });
    try {
      final res = await _bt.invokeMethod<Map<dynamic, dynamic>>(
        'downloadUbuntuFile',
        {'path': path, 'name': name},
      );
      final speed = (res?['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0';
      _snack('Saved $name to Downloads/FastFS ($speed MB/s)');
      setState(() => _status = 'Downloaded $name ($speed MB/s)');
    } on PlatformException catch (e) {
      _snack('Download failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _sendEvent(Map<String, dynamic> eventPayload, String okMsg) async {
    if (_connectedName == null) {
      _snack('Connect to Ubuntu first');
      return;
    }
    setState(() => _busy = true);
    try {
      final line = jsonEncode({'bt_op': 'event', 'payload': eventPayload});
      final reply = await _bt.invokeMethod<String>('sendJson', {'json': line});
      final decoded = reply != null ? jsonDecode(reply) as Map<String, dynamic> : {};
      if (decoded['ok'] == true) {
        _snack(okMsg);
      } else {
        _snack('Error: ${decoded['message']}');
      }
    } on PlatformException catch (e) {
      _snack('Failed: ${e.message}');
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
        _snack('Copied Ubuntu clipboard to Pixel 9!');
      } else {
        _snack('Ubuntu clipboard is empty');
      }
    } on PlatformException catch (e) {
      _snack('Pull failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _pickAndSendFiles() async {
    if (_connectedName == null) {
      _snack('Connect to Ubuntu first');
      return;
    }
    setState(() => _busy = true);
    try {
      final res = await _bt.invokeMethod<Map<dynamic, dynamic>>('pickAndSendFiles');
      if (res != null) {
        final count = res['count'];
        final speed = (res['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0';
        final mode = res['mode'] == 'wifi' ? 'Turbo Wi-Fi' : 'Bluetooth';
        _snack('Sent $count file(s) via $mode ($speed MB/s)');
        setState(() => _status = 'Last transfer: $count file(s) • $speed MB/s');
      }
    } on PlatformException catch (e) {
      _snack('Upload failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _pickAndSendFolder() async {
    if (_connectedName == null) {
      _snack('Connect to Ubuntu first');
      return;
    }
    setState(() => _busy = true);
    try {
      final res = await _bt.invokeMethod<Map<dynamic, dynamic>>('pickAndSendFolder');
      if (res != null) {
        final count = res['count'];
        final speed = (res['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0';
        final mode = res['mode'] == 'wifi' ? 'Turbo Wi-Fi' : 'Bluetooth';
        _snack('Sent folder ($count files) via $mode ($speed MB/s)');
        setState(() => _status = 'Sent folder: $count files • $speed MB/s');
      }
    } on PlatformException catch (e) {
      _snack('Folder upload failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _sendPendingSharedFiles() async {
    if (_connectedName == null) return;
    setState(() => _busy = true);
    try {
      final res = await _bt.invokeMethod<Map<dynamic, dynamic>>('sendPendingSharedFiles');
      final speed = (res?['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0';
      setState(() => _pendingFiles = []);
      _snack('Sent to Ubuntu Downloads/FastFS ($speed MB/s)');
    } on PlatformException catch (e) {
      _snack('Send failed: ${e.message}');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _snack(String msg) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).clearSnackBars();
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(msg, style: const TextStyle(color: _kTextPrimary, fontSize: 13)),
        backgroundColor: _kSurfaceHi,
        behavior: SnackBarBehavior.floating,
        duration: const Duration(seconds: 2),
      ),
    );
  }

  void _openDevicesSheet() {
    _loadBluetoothDevices();
    showModalBottomSheet<void>(
      context: context,
      backgroundColor: _kSurface,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(20)),
      ),
      builder: (ctx) => Padding(
        padding: const EdgeInsets.fromLTRB(20, 16, 20, 28),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'Paired Computers',
              style: TextStyle(fontSize: 16, fontWeight: FontWeight.w600, color: _kTextPrimary),
            ),
            const SizedBox(height: 12),
            if (_pairedDevices.isEmpty)
              const Text(
                'No paired Bluetooth computers found. Pair your Ubuntu laptop in Android Bluetooth settings first.',
                style: TextStyle(fontSize: 13, color: _kTextMuted),
              )
            else
              ..._pairedDevices.map((dev) {
                final name = dev['name'] ?? 'Unknown';
                final addr = dev['address'] ?? '';
                final active = _connectedName == name;
                return ListTile(
                  contentPadding: EdgeInsets.zero,
                  leading: CircleAvatar(
                    backgroundColor: active
                        ? _kGreen.withValues(alpha: 0.16)
                        : _kSurfaceHi,
                    child: Icon(
                      Icons.laptop_rounded,
                      color: active ? _kGreen : _kTextMuted,
                      size: 20,
                    ),
                  ),
                  title: Text(name, style: const TextStyle(fontSize: 14, color: _kTextPrimary)),
                  subtitle: Text(addr, style: const TextStyle(fontSize: 11, color: _kTextMuted)),
                  trailing: active
                      ? const Text('Connected', style: TextStyle(fontSize: 12, color: _kGreen))
                      : FilledButton.tonal(
                          onPressed: () {
                            Navigator.pop(ctx);
                            _connectDevice(name, addr);
                          },
                          child: const Text('Connect'),
                        ),
                );
              }),
          ],
        ),
      ),
    );
  }

  String _fmtBytes(int b) {
    if (b < 1024) return '$b B';
    if (b < 1024 * 1024) return '${(b / 1024).toStringAsFixed(1)} KB';
    if (b < 1024 * 1024 * 1024) return '${(b / (1024 * 1024)).toStringAsFixed(1)} MB';
    return '${(b / (1024 * 1024 * 1024)).toStringAsFixed(2)} GB';
  }

  Widget _buildHomeTab() {
    return ListView(
      padding: const EdgeInsets.fromLTRB(16, 12, 16, 24),
      children: [
        // Connection Hero Card
        Container(
          padding: const EdgeInsets.all(16),
          decoration: BoxDecoration(
            color: _kSurface,
            borderRadius: BorderRadius.circular(18),
            border: Border.all(
              color: _connectedName != null ? _kGreen.withValues(alpha: 0.45) : _kBorder,
            ),
          ),
          child: Row(
            children: [
              Container(
                width: 46,
                height: 46,
                decoration: BoxDecoration(
                  color: _connectedName != null
                      ? _kGreen.withValues(alpha: 0.15)
                      : _kSurfaceHi,
                  borderRadius: BorderRadius.circular(14),
                ),
                child: Icon(
                  _wifiTurbo
                      ? Icons.bolt_rounded
                      : (_connectedName != null
                          ? Icons.bluetooth_connected_rounded
                          : Icons.laptop_rounded),
                  color: _connectedName != null ? _kGreen : _kTextMuted,
                ),
              ),
              const SizedBox(width: 14),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      _connectedName ?? 'Not Connected',
                      style: const TextStyle(
                        fontSize: 16,
                        fontWeight: FontWeight.w600,
                        color: _kTextPrimary,
                      ),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      _status,
                      style: TextStyle(
                        fontSize: 12,
                        color: _connectedName != null ? _kGreen : _kTextMuted,
                      ),
                    ),
                  ],
                ),
              ),
              IconButton(
                onPressed: _openDevicesSheet,
                icon: const Icon(Icons.swap_horiz_rounded, color: _kTextMuted),
                tooltip: 'Switch Computer',
              ),
            ],
          ),
        ),

        if (_pendingFiles.isNotEmpty) ...[
          const SizedBox(height: 12),
          Container(
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: _kAccent.withValues(alpha: 0.12),
              borderRadius: BorderRadius.circular(14),
              border: Border.all(color: _kAccent.withValues(alpha: 0.4)),
            ),
            child: Row(
              children: [
                Expanded(
                  child: Text(
                    'Ready to send: ${_pendingFiles.join(", ")}',
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(fontSize: 13, color: _kTextPrimary),
                  ),
                ),
                const SizedBox(width: 10),
                FilledButton(
                  onPressed: _busy ? null : _sendPendingSharedFiles,
                  child: const Text('Send'),
                ),
              ],
            ),
          ),
        ],

        const SizedBox(height: 16),

        // Primary Action Tiles: Separate Send Files & Send Folder buttons
        Row(
          children: [
            Expanded(
              child: _actionTile(
                icon: Icons.upload_file_rounded,
                title: 'Send Files',
                subtitle: _wifiTurbo ? 'Turbo Wi-Fi' : 'Photos & Docs',
                accent: _kAccent,
                onTap: _busy ? null : _pickAndSendFiles,
              ),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: _actionTile(
                icon: Icons.drive_folder_upload_rounded,
                title: 'Send Folder',
                subtitle: 'Full Tree',
                accent: const Color(0xFF06B6D4),
                onTap: _busy ? null : _pickAndSendFolder,
              ),
            ),
          ],
        ),
        const SizedBox(height: 12),
        _actionTile(
          icon: Icons.folder_open_rounded,
          title: 'Ubuntu Files',
          subtitle: 'Browse & Pull folders from laptop',
          accent: _kGreen,
          onTap: () {
            setState(() => _tabIndex = 1);
            if (_ubuntuEntries.isEmpty) _loadUbuntuDir('');
          },
        ),

        const SizedBox(height: 18),
        const Padding(
          padding: EdgeInsets.only(left: 4, bottom: 10),
          child: Text(
            'UBUNTU REMOTE',
            style: TextStyle(
              fontSize: 11,
              fontWeight: FontWeight.w600,
              letterSpacing: 0.8,
              color: _kTextMuted,
            ),
          ),
        ),
        Container(
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(
            color: _kSurface,
            borderRadius: BorderRadius.circular(16),
            border: Border.all(color: _kBorder),
          ),
          child: Column(
            children: [
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                children: [
                  _remoteBtn(Icons.skip_previous_rounded, 'Prev', 'media_control', 'prev'),
                  _remoteBtn(Icons.play_arrow_rounded, 'Play', 'media_control', 'play_pause'),
                  _remoteBtn(Icons.skip_next_rounded, 'Next', 'media_control', 'next'),
                  _remoteBtn(Icons.volume_down_rounded, 'Vol -', 'media_control', 'vol_down'),
                  _remoteBtn(Icons.volume_up_rounded, 'Vol +', 'media_control', 'vol_up'),
                ],
              ),
              const Divider(color: _kBorder, height: 22),
              Row(
                children: [
                  Expanded(
                    child: OutlinedButton.icon(
                      style: OutlinedButton.styleFrom(
                        side: const BorderSide(color: _kBorder),
                        foregroundColor: _kTextPrimary,
                      ),
                      onPressed: _busy
                          ? null
                          : () => _sendEvent(
                              {'type': 'media_control', 'action': 'mute'},
                              'Toggled Ubuntu Mute',
                            ),
                      icon: const Icon(Icons.volume_off_rounded, size: 17),
                      label: const Text('Mute'),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: OutlinedButton.icon(
                      style: OutlinedButton.styleFrom(
                        side: const BorderSide(color: _kBorder),
                        foregroundColor: _kTextPrimary,
                      ),
                      onPressed: _busy
                          ? null
                          : () => _sendEvent(
                              {'type': 'system_control', 'action': 'lock_screen'},
                              'Locked Ubuntu Screen',
                            ),
                      icon: const Icon(Icons.lock_outline_rounded, size: 17),
                      label: const Text('Lock PC'),
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _actionTile({
    required IconData icon,
    required String title,
    required String subtitle,
    required Color accent,
    required VoidCallback? onTap,
  }) {
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(16),
      child: Container(
        padding: const EdgeInsets.all(16),
        decoration: BoxDecoration(
          color: _kSurface,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(color: _kBorder),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Container(
              width: 38,
              height: 38,
              decoration: BoxDecoration(
                color: accent.withValues(alpha: 0.16),
                borderRadius: BorderRadius.circular(11),
              ),
              child: Icon(icon, color: accent, size: 20),
            ),
            const SizedBox(height: 12),
            Text(
              title,
              style: const TextStyle(
                fontSize: 14,
                fontWeight: FontWeight.w600,
                color: _kTextPrimary,
              ),
            ),
            const SizedBox(height: 2),
            Text(subtitle, style: const TextStyle(fontSize: 12, color: _kTextMuted)),
          ],
        ),
      ),
    );
  }

  Widget _remoteBtn(IconData icon, String label, String type, String action) {
    return InkWell(
      onTap: _busy ? null : () => _sendEvent({'type': type, 'action': action}, 'Sent $label'),
      borderRadius: BorderRadius.circular(12),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
        child: Column(
          children: [
            Icon(icon, color: _kTextPrimary, size: 22),
            const SizedBox(height: 3),
            Text(label, style: const TextStyle(fontSize: 10, color: _kTextMuted)),
          ],
        ),
      ),
    );
  }

  Widget _buildFilesTab() {
    return Column(
      children: [
        // Quick Shortcuts + Current Path
        Container(
          padding: const EdgeInsets.fromLTRB(14, 10, 14, 10),
          decoration: const BoxDecoration(
            color: _kSurface,
            border: Border(bottom: BorderSide(color: _kBorder)),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: Row(
                  children: [
                    for (final chip in [
                      ('Home', _ubuntuHome),
                      ('Desktop', '$_ubuntuHome/Desktop'),
                      ('Downloads', '$_ubuntuHome/Downloads'),
                      ('Documents', '$_ubuntuHome/Documents'),
                    ])
                      Padding(
                        padding: const EdgeInsets.only(right: 8),
                        child: ActionChip(
                          label: Text(chip.$1, style: const TextStyle(fontSize: 12)),
                          backgroundColor: _kSurfaceHi,
                          side: const BorderSide(color: _kBorder),
                          onPressed: () => _loadUbuntuDir(chip.$2),
                        ),
                      ),
                  ],
                ),
              ),
              const SizedBox(height: 6),
              Row(
                children: [
                  if (_ubuntuPath.isNotEmpty && _ubuntuPath != '/')
                    IconButton(
                      visualDensity: VisualDensity.compact,
                      onPressed: () {
                        final idx = _ubuntuPath.lastIndexOf('/');
                        final parent = idx <= 0 ? '/' : _ubuntuPath.substring(0, idx);
                        _loadUbuntuDir(parent);
                      },
                      icon: const Icon(Icons.arrow_upward_rounded, size: 18),
                    ),
                  Expanded(
                    child: Text(
                      _ubuntuPath.isEmpty ? 'Ubuntu File Explorer' : _ubuntuPath,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(
                        fontSize: 12,
                        fontFamily: 'monospace',
                        color: _kTextMuted,
                      ),
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
        Expanded(
          child: _loadingFiles
              ? const Center(child: CircularProgressIndicator(strokeWidth: 2))
              : _filesError != null
                  ? Center(
                      child: Padding(
                        padding: const EdgeInsets.all(24),
                        child: Text(
                          _filesError!,
                          textAlign: TextAlign.center,
                          style: const TextStyle(color: _kTextMuted, fontSize: 13),
                        ),
                      ),
                    )
                  : ListView.separated(
                      itemCount: _ubuntuEntries.length,
                      separatorBuilder: (_, _) => const Divider(height: 1, color: _kBorder),
                      itemBuilder: (ctx, i) {
                        final item = _ubuntuEntries[i];
                        final isDir = item['is_dir'] == true;
                        final name = item['name'] as String? ?? '';
                        final path = item['path'] as String? ?? '';
                        final size = (item['size_bytes'] as num?)?.toInt() ?? 0;
                        return ListTile(
                          dense: true,
                          leading: Icon(
                            isDir ? Icons.folder_rounded : Icons.insert_drive_file_outlined,
                            color: isDir ? _kAccent : _kTextMuted,
                            size: 22,
                          ),
                          title: Text(
                            name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: const TextStyle(fontSize: 14, color: _kTextPrimary),
                          ),
                          subtitle: isDir
                              ? null
                              : Text(
                                  _fmtBytes(size),
                                  style: const TextStyle(fontSize: 11, color: _kTextMuted),
                                ),
                          trailing: isDir
                              ? const Icon(Icons.chevron_right_rounded, color: _kTextMuted)
                              : IconButton(
                                  icon: const Icon(Icons.download_rounded, color: _kAccent),
                                  onPressed: _busy ? null : () => _downloadUbuntuFile(path, name),
                                ),
                          onTap: () {
                            if (isDir) {
                              _loadUbuntuDir(path);
                            } else if (!_busy) {
                              _downloadUbuntuFile(path, name);
                            }
                          },
                        );
                      },
                    ),
        ),
      ],
    );
  }

  Widget _buildContinuityTab() {
    return ListView(
      padding: const EdgeInsets.all(16),
      children: [
        Container(
          padding: const EdgeInsets.all(16),
          decoration: BoxDecoration(
            color: _kSurface,
            borderRadius: BorderRadius.circular(16),
            border: Border.all(color: _kBorder),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'UNIVERSAL CLIPBOARD',
                style: TextStyle(
                  fontSize: 11,
                  fontWeight: FontWeight.w600,
                  letterSpacing: 0.8,
                  color: _kTextMuted,
                ),
              ),
              const SizedBox(height: 10),
              TextField(
                controller: _clipCtrl,
                maxLines: 3,
                decoration: InputDecoration(
                  hintText: 'Text, code snippet, or 2FA OTP...',
                  filled: true,
                  fillColor: _kCanvas,
                  border: OutlineInputBorder(
                    borderRadius: BorderRadius.circular(12),
                    borderSide: const BorderSide(color: _kBorder),
                  ),
                ),
              ),
              const SizedBox(height: 10),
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
                              'Sent to Ubuntu clipboard!',
                            ),
                      child: const Text('Send to PC'),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: OutlinedButton(
                      style: OutlinedButton.styleFrom(side: const BorderSide(color: _kBorder)),
                      onPressed: _busy ? null : _pullUbuntuClipboard,
                      child: const Text('Pull from PC'),
                    ),
                  ),
                ],
              ),
            ],
          ),
        ),
        const SizedBox(height: 16),
        Container(
          padding: const EdgeInsets.all(16),
          decoration: BoxDecoration(
            color: _kSurface,
            borderRadius: BorderRadius.circular(16),
            border: Border.all(color: _kBorder),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Text(
                'BROWSER LINK HANDOFF',
                style: TextStyle(
                  fontSize: 11,
                  fontWeight: FontWeight.w600,
                  letterSpacing: 0.8,
                  color: _kTextMuted,
                ),
              ),
              const SizedBox(height: 10),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: _urlCtrl,
                      decoration: InputDecoration(
                        hintText: 'https://...',
                        filled: true,
                        fillColor: _kCanvas,
                        isDense: true,
                        border: OutlineInputBorder(
                          borderRadius: BorderRadius.circular(12),
                          borderSide: const BorderSide(color: _kBorder),
                        ),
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
            ],
          ),
        ),
      ],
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
        backgroundColor: _kCanvas,
        surfaceTintColor: Colors.transparent,
        title: const Row(
          children: [
            Icon(Icons.folder_copy_rounded, color: _kAccent, size: 22),
            SizedBox(width: 8),
            Text(
              'FastFS',
              style: TextStyle(fontSize: 18, fontWeight: FontWeight.w600, color: _kTextPrimary),
            ),
          ],
        ),
        actions: [
          IconButton(
            onPressed: _openDevicesSheet,
            icon: const Icon(Icons.devices_rounded, color: _kTextMuted),
            tooltip: 'Paired Computers',
          ),
        ],
      ),
      body: Column(
        children: [
          if (_activeTransfer != null && _activeTransfer!['done'] != true)
            Container(
              width: double.infinity,
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
              decoration: const BoxDecoration(
                color: _kSurfaceHi,
                border: Border(bottom: BorderSide(color: _kBorder)),
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      Expanded(
                        child: Text(
                          '${_activeTransfer!['direction'] == 'upload' ? 'Sending' : 'Receiving'} ${_activeTransfer!['fileName']}',
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(
                            fontSize: 12,
                            fontWeight: FontWeight.w600,
                            color: _kTextPrimary,
                          ),
                        ),
                      ),
                      Text(
                        '${_activeTransfer!['percent']}% • ${(_activeTransfer!['mbPerSec'] as num?)?.toStringAsFixed(1) ?? '0.0'} MB/s',
                        style: const TextStyle(
                          fontSize: 11,
                          fontFamily: 'monospace',
                          color: _kGreen,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  ClipRRect(
                    borderRadius: BorderRadius.circular(4),
                    child: LinearProgressIndicator(
                      value: ((_activeTransfer!['percent'] as num?)?.toDouble() ?? 0) / 100.0,
                      backgroundColor: _kCanvas,
                      color: _kAccent,
                      minHeight: 5,
                    ),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    '${_fmtBytes((_activeTransfer!['bytesDone'] as num?)?.toInt() ?? 0)} / ${_fmtBytes((_activeTransfer!['totalBytes'] as num?)?.toInt() ?? 0)} → FastFS/${_activeTransfer!['category'] ?? 'Other'}',
                    style: const TextStyle(fontSize: 10, color: _kTextMuted),
                  ),
                ],
              ),
            ),
          Expanded(
            child: IndexedStack(
              index: _tabIndex,
              children: [
                _buildHomeTab(),
                _buildFilesTab(),
                _buildContinuityTab(),
              ],
            ),
          ),
        ],
      ),
      bottomNavigationBar: NavigationBar(
        selectedIndex: _tabIndex,
        onDestinationSelected: (idx) {
          setState(() => _tabIndex = idx);
          if (idx == 1 && _ubuntuEntries.isEmpty) _loadUbuntuDir('');
        },
        destinations: const [
          NavigationDestination(
            icon: Icon(Icons.bolt_outlined),
            selectedIcon: Icon(Icons.bolt_rounded),
            label: 'Home',
          ),
          NavigationDestination(
            icon: Icon(Icons.folder_outlined),
            selectedIcon: Icon(Icons.folder_rounded),
            label: 'Ubuntu Files',
          ),
          NavigationDestination(
            icon: Icon(Icons.content_paste_outlined),
            selectedIcon: Icon(Icons.content_paste_rounded),
            label: 'Continuity',
          ),
        ],
      ),
    );
  }
}
