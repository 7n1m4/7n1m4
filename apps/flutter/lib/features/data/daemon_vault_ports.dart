// SPDX-License-Identifier: MIT

import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';

import '../../daemon_client/daemon_client.dart';

/// A native-file-picker interaction: pick a `.jsonl` file to import, or choose
/// where to save an exported `.jsonl` file. The ZIP methods carry the full
/// vault archive; the same ports are injected in widget tests.
abstract interface class VaultFilePorts {
  Future<PlatformFile?> pickJsonl();
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes);
  Future<PlatformFile?> pickZip();
  Future<Uri?> saveZip(String fileName, Uint8List bytes);
}

VaultFilePorts _vaultFilePorts = const NativeVaultFilePorts();
VaultFilePorts get vaultFilePorts => _vaultFilePorts;
set vaultFilePorts(VaultFilePorts ports) => _vaultFilePorts = ports;

/// Export the exact [id]. Only read [dataTitle] when suggesting a filename;
/// Sessions omits it and keeps its ID-based name and distinct prefix.
Future<({String? status, String? error})> saveSessionJsonl(
  DaemonClient client,
  String id, {
  required bool Function() isMounted,
  String? Function()? dataTitle,
}) async {
  try {
    final jsonl = await client.sessionsExport(id);
    // Do not open a native picker on behalf of a screen that has gone away.
    if (!isMounted()) return (status: null, error: null);
    if (jsonl.trim().isEmpty) {
      return (
        status: null,
        error: 'Session $id exported no data; nothing was saved.',
      );
    }
    final prefix = dataTitle == null ? 'anima' : 'airi';
    final name = dataTitle?.call() ?? id;
    final stem = name.replaceAll(RegExp(r'[^A-Za-z0-9._-]+'), '-');
    final saved = await vaultFilePorts.saveJsonl(
      '$prefix-session-${stem.isEmpty ? 'session' : stem}.jsonl',
      utf8.encode(jsonl),
    );
    if (!isMounted()) return (status: null, error: null);
    final status = saved == null
        ? 'Export cancelled: session $id was not saved.'
        : 'Exported session $id to ${saved.path.isEmpty ? saved : saved.path}';
    return (status: status, error: null);
  } on DaemonClientException catch (e) {
    return (status: null, error: e.message);
  } catch (e) {
    return (status: null, error: 'Could not save the export: $e');
  }
}

/// Production implementation backed by `file_picker`.
class NativeVaultFilePorts implements VaultFilePorts {
  const NativeVaultFilePorts();

  @override
  Future<PlatformFile?> pickJsonl() => FilePicker.pickFile(
        dialogTitle: 'Import chat session (JSONL)',
        type: FileType.custom,
        allowedExtensions: <String>['jsonl'],
      );

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) =>
      FilePicker.saveFile(
        fileName: fileName,
        bytes: bytes,
        mimeType: 'application/x-ndjson',
        dialogTitle: 'Export chat session',
      );

  @override
  Future<PlatformFile?> pickZip() => FilePicker.pickFile(
        dialogTitle: 'Import vault archive (ZIP)',
        type: FileType.custom,
        allowedExtensions: <String>['zip'],
      );

  @override
  Future<Uri?> saveZip(String fileName, Uint8List bytes) => FilePicker.saveFile(
        fileName: fileName,
        bytes: bytes,
        mimeType: 'application/zip',
        dialogTitle: 'Export vault archive',
      );
}
