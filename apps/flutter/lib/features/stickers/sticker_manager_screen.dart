// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

/// A picked sticker file. Injected so widget tests never open a platform
/// file dialog (same seam as `CardsScreen.pickCardFile`).
typedef StickerFilePicker =
    Future<({String name, List<int> bytes})?> Function();

/// Sticker library backed by the daemon (`stickers.list` / `put` / `get` /
/// `delete`). The daemon owns the bytes; this screen only sends base64 at
/// the boundary and never logs payloads.
class StickerManagerScreen extends StatefulWidget {
  const StickerManagerScreen({
    super.key,
    required this.client,
    this.pickStickerFile,
  });

  final DaemonClient client;
  final StickerFilePicker? pickStickerFile;

  @override
  State<StickerManagerScreen> createState() => _StickerManagerScreenState();
}

class _StickerManagerScreenState extends State<StickerManagerScreen> {
  final TextEditingController _idController = TextEditingController();
  final TextEditingController _nameController = TextEditingController();

  List<StickerInfo> _stickers = const <StickerInfo>[];
  int _generation = 0;
  bool _busy = false;
  bool _loaded = false;
  String? _error;
  String? _status;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _idController.dispose();
    _nameController.dispose();
    super.dispose();
  }

  static Future<({String name, List<int> bytes})?> _pickStickerFile() async {
    final file = await FilePicker.pickFile(
      dialogTitle: 'Choose a sticker image',
      type: FileType.custom,
      allowedExtensions: const <String>['png', 'jpg', 'jpeg', 'gif', 'webp'],
    );
    if (file == null) return null;
    return (name: file.name, bytes: await file.readAsBytes());
  }

  Future<void> _load() async {
    final generation = ++_generation;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final stickers = await widget.client.stickersList();
      if (!mounted || generation != _generation) return;
      setState(() {
        _stickers = stickers;
        _loaded = true;
      });
    } on Object catch (e) {
      if (!mounted || generation != _generation) return;
      setState(() {
        _loaded = true;
        _error = userSafeConnectionError(e, context: 'stickers.list');
      });
    } finally {
      if (mounted && generation == _generation) {
        setState(() => _busy = false);
      }
    }
  }

  static String _slugify(String name) {
    final slug = name
        .toLowerCase()
        .replaceAll(RegExp(r'\.[a-z0-9]+$'), '')
        .replaceAll(RegExp(r'[^a-z0-9]+'), '-')
        .replaceAll(RegExp(r'^-+|-+$'), '');
    return slug.isEmpty ? 'sticker' : slug;
  }

  Future<void> _add() async {
    if (_busy) return;
    final StickerFilePicker picker = widget.pickStickerFile ?? _pickStickerFile;
    final ({String name, List<int> bytes})? selection;
    try {
      selection = await picker();
    } on Object {
      if (mounted) {
        setState(() => _error = 'Could not read the sticker file.');
      }
      return;
    }
    if (!mounted) return;
    if (selection == null) {
      setState(() => _status = 'Add cancelled; no file was selected.');
      return;
    }
    final pickedName = selection.name;
    if (selection.bytes.isEmpty) {
      setState(() => _error = '$pickedName is empty; nothing was saved.');
      return;
    }
    final typedId = _idController.text.trim();
    final id = typedId.isEmpty ? _slugify(selection.name) : typedId;
    final typedName = _nameController.text.trim();
    final name = typedName.isEmpty ? selection.name : typedName;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final info = await widget.client.stickersPut(
        id: id,
        name: name,
        dataB64: base64Encode(selection.bytes),
      );
      if (!mounted) return;
      setState(() {
        _stickers = <StickerInfo>[
          info,
          for (final existing in _stickers)
            if (existing.id != info.id) existing,
        ];
        _status = 'Sticker saved.';
      });
    } on Object catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(e, context: 'stickers.put'),
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _preview(StickerInfo sticker) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final data = await widget.client.stickersGet(sticker.id);
      final Uint8List bytes;
      try {
        bytes = base64Decode(data.dataB64);
      } on FormatException {
        if (mounted) {
          setState(
            () =>
                _error = 'Sticker data is not valid base64; nothing was shown.',
          );
        }
        return;
      }
      if (!mounted) return;
      await showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(data.name),
          content: Image.memory(
            bytes,
            fit: BoxFit.contain,
            errorBuilder: (context, error, stackTrace) =>
                const Text('Preview unavailable for this sticker.'),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(context).pop(),
              child: const Text('Close'),
            ),
          ],
        ),
      );
    } on Object catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(e, context: 'stickers.get'),
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _delete(StickerInfo sticker) async {
    if (_busy) return;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Delete sticker?'),
        content: Text('Delete "${sticker.name}"? This cannot be undone.'),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const Key('sticker-delete-confirm'),
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final deleted = await widget.client.stickersDelete(sticker.id);
      if (!mounted) return;
      setState(() {
        if (deleted) {
          _stickers = _stickers
              .where((existing) => existing.id != sticker.id)
              .toList(growable: false);
          _status = 'Sticker deleted.';
        } else {
          _status = 'Sticker ${sticker.name} was already gone.';
        }
      });
    } on Object catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(e, context: 'stickers.delete'),
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Stickers'),
        actions: <Widget>[
          IconButton(
            key: const Key('stickers-refresh'),
            icon: const Icon(Icons.refresh),
            tooltip: 'Refresh',
            onPressed: _busy ? null : _load,
          ),
        ],
      ),
      body: _busy && !_loaded
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.all(16),
              children: <Widget>[
                const Text(
                  'Reaction stickers stored on the daemon. Tap one to '
                  'preview it.',
                ),
                if (_error != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(
                      _error!,
                      key: const Key('stickers-error'),
                      style: TextStyle(
                        color: Theme.of(context).colorScheme.error,
                      ),
                    ),
                  ),
                if (_status != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(_status!, key: const Key('stickers-status')),
                  ),
                const SizedBox(height: 12),
                TextField(
                  key: const Key('sticker-id-field'),
                  controller: _idController,
                  enabled: !_busy,
                  decoration: const InputDecoration(
                    labelText: 'Sticker id (optional)',
                    hintText: 'Derived from the file name when blank',
                  ),
                ),
                const SizedBox(height: 8),
                TextField(
                  key: const Key('sticker-name-field'),
                  controller: _nameController,
                  enabled: !_busy,
                  decoration: const InputDecoration(
                    labelText: 'Display name (optional)',
                  ),
                ),
                const SizedBox(height: 8),
                Align(
                  alignment: Alignment.centerLeft,
                  child: FilledButton.icon(
                    key: const Key('stickers-add'),
                    onPressed: _busy ? null : _add,
                    icon: const Icon(Icons.add),
                    label: const Text('Add sticker from file'),
                  ),
                ),
                const SizedBox(height: 12),
                if (_loaded && _stickers.isEmpty)
                  const ListTile(title: Text('No stickers yet.'))
                else
                  for (final sticker in _stickers)
                    ListTile(
                      key: ValueKey<String>('sticker-${sticker.id}'),
                      leading: const Icon(Icons.sticky_note_2_outlined),
                      title: Text(sticker.name),
                      subtitle: Text('${sticker.id} · ${sticker.size} bytes'),
                      trailing: IconButton(
                        key: ValueKey<String>('sticker-delete-${sticker.id}'),
                        icon: const Icon(Icons.delete_outline),
                        tooltip: 'Delete sticker',
                        onPressed: _busy ? null : () => _delete(sticker),
                      ),
                      onTap: _busy ? null : () => _preview(sticker),
                    ),
              ],
            ),
    );
  }
}
