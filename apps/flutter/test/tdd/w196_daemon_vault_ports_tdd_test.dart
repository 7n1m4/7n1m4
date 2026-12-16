// SPDX-License-Identifier: MIT

// TDD coverage for daemon_vault_ports.dart: NativeVaultFilePorts must forward
// the right dialog titles, file-type filters and MIME types to file_picker,
// surface cancels as null, propagate picker errors, and the global
// vaultFilePorts getter/setter must round-trip an injected port. The native
// dialog is replaced via FilePickerPlatform.instance (same seam used by
// cards_file_import_test.dart), returning real PlatformFile bytes.

import 'dart:typed_data';

import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:plugin_platform_interface/plugin_platform_interface.dart';

import 'package:anima_control/features/data/daemon_vault_ports.dart';

final class _PickedFile extends PlatformFile {
  _PickedFile(this.name, this.bytes) : uri = Uri.file('/picked/$name');

  @override
  final String name;

  @override
  final Uri uri;

  final Uint8List bytes;

  @override
  XFile get xFile => XFile.fromData(bytes, name: name);

  @override
  int? lengthSync() => bytes.length;

  @override
  Future<int?> length() async => bytes.length;

  @override
  Future<Uint8List> readAsBytes() async => bytes;

  @override
  Stream<Uint8List> readAsByteStream() => Stream.value(bytes);
}

final class _RecordingPicker extends FilePickerPlatform
    with MockPlatformInterfaceMixin {
  PlatformFile? file;
  Uri? saveResult;
  Object? error;

  String? pickDialogTitle;
  FileType? pickType;
  List<String>? pickAllowedExtensions;

  String? saveDialogTitle;
  String? saveFileName;
  Uint8List? saveBytes;
  String? saveMimeType;

  @override
  Future<PlatformFile?> pickFile({
    String? dialogTitle,
    String? initialDirectory,
    FileType type = FileType.any,
    List<String>? allowedExtensions,
    Function(FilePickerStatus)? onFileLoading,
    int compressionQuality = 0,
    AndroidOptions androidOptions = const AndroidOptions(),
    DarwinOptions darwinOptions = const DarwinOptions(),
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    pickDialogTitle = dialogTitle;
    pickType = type;
    pickAllowedExtensions = allowedExtensions;
    if (error != null) throw error!;
    return file;
  }

  @override
  Future<Uri?> saveFile({
    required String fileName,
    required Uint8List bytes,
    required String mimeType,
    String? dialogTitle,
    String? initialDirectory,
    Function(FilePickerStatus)? onFileSaving,
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    saveDialogTitle = dialogTitle;
    saveFileName = fileName;
    saveBytes = bytes;
    saveMimeType = mimeType;
    if (error != null) throw error!;
    return saveResult;
  }
}

final class _SentinelPorts implements VaultFilePorts {
  final PlatformFile picked;
  final Uri saved;
  int pickJsonlCalls = 0;

  _SentinelPorts(this.picked, this.saved);

  @override
  Future<PlatformFile?> pickJsonl() async {
    pickJsonlCalls++;
    return picked;
  }

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) async => saved;

  @override
  Future<PlatformFile?> pickZip() async => picked;

  @override
  Future<Uri?> saveZip(String fileName, Uint8List bytes) async => saved;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late VaultFilePorts previousPorts;
  late FilePickerPlatform previousPicker;

  setUp(() {
    previousPorts = vaultFilePorts;
    previousPicker = FilePickerPlatform.instance;
  });

  tearDown(() {
    vaultFilePorts = previousPorts;
    FilePickerPlatform.instance = previousPicker;
  });

  _RecordingPicker install(_RecordingPicker picker) {
    FilePickerPlatform.instance = picker;
    return picker;
  }

  group('global registry', () {
    test('default vaultFilePorts is the const native ports', () {
      expect(vaultFilePorts, isA<NativeVaultFilePorts>());
      expect(
        identical(
          const NativeVaultFilePorts(),
          const NativeVaultFilePorts(),
        ),
        isTrue,
      );
    });

    test('setter replaces the global and getter returns it verbatim', () async {
      final picked = _PickedFile(
        'sentinel.jsonl',
        Uint8List.fromList(<int>[1, 2]),
      );
      final saved = Uri.file('/tmp/sentinel.jsonl');
      final sentinel = _SentinelPorts(picked, saved);

      vaultFilePorts = sentinel;

      expect(identical(vaultFilePorts, sentinel), isTrue);
      expect(await vaultFilePorts.pickJsonl(), same(picked));
      expect(sentinel.pickJsonlCalls, 1);
      expect(
        await vaultFilePorts.saveZip('v.zip', Uint8List.fromList(<int>[9])),
        saved,
      );
    });
  });

  group('NativeVaultFilePorts.pickJsonl', () {
    test('forwards JSONL dialog and filter, returns picked file', () async {
      final bytes = Uint8List.fromList(<int>[104, 105]);
      final picker = install(
        _RecordingPicker()..file = _PickedFile('chat.jsonl', bytes),
      );

      final result = await const NativeVaultFilePorts().pickJsonl();

      expect(result, isNotNull);
      expect(result!.name, 'chat.jsonl');
      expect(result.extension, 'jsonl');
      expect(result.path, '/picked/chat.jsonl');
      expect(await result.readAsBytes(), bytes);
      expect(picker.pickDialogTitle, 'Import chat session (JSONL)');
      expect(picker.pickType, FileType.custom);
      expect(picker.pickAllowedExtensions, <String>['jsonl']);
    });

    test('cancel (platform returns null) surfaces as null', () async {
      install(_RecordingPicker());

      expect(await const NativeVaultFilePorts().pickJsonl(), isNull);
    });
  });

  group('NativeVaultFilePorts.pickZip', () {
    test('forwards ZIP dialog and filter, returns picked file', () async {
      final picker = install(
        _RecordingPicker()
          ..file = _PickedFile(
            'vault.zip',
            Uint8List.fromList(<int>[80, 75]),
          ),
      );

      final result = await const NativeVaultFilePorts().pickZip();

      expect(result!.name, 'vault.zip');
      expect(result.extension, 'zip');
      expect(result.lengthSync(), 2);
      expect(picker.pickDialogTitle, 'Import vault archive (ZIP)');
      expect(picker.pickType, FileType.custom);
      expect(picker.pickAllowedExtensions, <String>['zip']);
    });

    test('cancel (platform returns null) surfaces as null', () async {
      install(_RecordingPicker());

      expect(await const NativeVaultFilePorts().pickZip(), isNull);
    });
  });

  group('NativeVaultFilePorts.saveJsonl', () {
    test('forwards ndjson MIME, title, name and bytes; returns Uri', () async {
      final bytes = Uint8List.fromList(<int>[123, 125, 10]);
      final saved = Uri.file('/tmp/export/chat.jsonl');
      final picker = install(_RecordingPicker()..saveResult = saved);

      final result = await const NativeVaultFilePorts().saveJsonl(
        'chat.jsonl',
        bytes,
      );

      expect(result, saved);
      expect(picker.saveFileName, 'chat.jsonl');
      expect(picker.saveBytes, bytes);
      expect(picker.saveMimeType, 'application/x-ndjson');
      expect(picker.saveDialogTitle, 'Export chat session');
    });

    test('cancel (platform returns null) surfaces as null', () async {
      install(_RecordingPicker());

      final result = await const NativeVaultFilePorts().saveJsonl(
        'chat.jsonl',
        Uint8List(0),
      );

      expect(result, isNull);
    });
  });

  group('NativeVaultFilePorts.saveZip', () {
    test('forwards zip MIME, title, name and bytes; returns Uri', () async {
      final bytes = Uint8List.fromList(<int>[80, 75, 3, 4]);
      final saved = Uri.file('/tmp/export/vault.zip');
      final picker = install(_RecordingPicker()..saveResult = saved);

      final result = await const NativeVaultFilePorts().saveZip(
        'vault.zip',
        bytes,
      );

      expect(result, saved);
      expect(picker.saveFileName, 'vault.zip');
      expect(picker.saveBytes, bytes);
      expect(picker.saveMimeType, 'application/zip');
      expect(picker.saveDialogTitle, 'Export vault archive');
    });
  });

  group('error propagation', () {
    test('pick error from platform propagates out of pickJsonl', () async {
      install(_RecordingPicker()..error = StateError('picker unavailable'));

      await expectLater(
        const NativeVaultFilePorts().pickJsonl(),
        throwsStateError,
      );
    });

    test('save error from platform propagates out of saveZip', () async {
      install(_RecordingPicker()..error = StateError('save failed'));

      await expectLater(
        const NativeVaultFilePorts().saveZip(
          'vault.zip',
          Uint8List.fromList(<int>[1]),
        ),
        throwsStateError,
      );
    });
  });
}
