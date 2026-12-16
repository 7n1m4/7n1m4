// SPDX-License-Identifier: MIT

// Deterministic unit tests for the edge cases of daemon_vault_ports.dart.
// Only the exact public API is used: the VaultFilePorts interface, the
// vaultFilePorts global getter/setter, and NativeVaultFilePorts. No OS file
// dialog is ever opened; every call goes through an injected fake port.

import 'dart:typed_data';

import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/data/daemon_vault_ports.dart';

/// Recording fake VaultFilePorts that captures every call and can be flipped
/// to throw on demand, to exercise binary-safe pass-through and error
// propagation without touching the platform picker.
class _RecordingPorts implements VaultFilePorts {
  _RecordingPorts({
    this.pickJsonlResult,
    this.pickZipResult,
    this.saveJsonlResult,
    this.saveZipResult,
    this.throwOnPickJsonl = false,
    this.throwOnPickZip = false,
    this.throwOnSaveJsonl = false,
    this.throwOnSaveZip = false,
  });

  final PlatformFile? pickJsonlResult;
  final PlatformFile? pickZipResult;
  final Uri? saveJsonlResult;
  final Uri? saveZipResult;
  final bool throwOnPickJsonl;
  final bool throwOnPickZip;
  final bool throwOnSaveJsonl;
  final bool throwOnSaveZip;

  int pickJsonlCalls = 0;
  int pickZipCalls = 0;
  int saveJsonlCalls = 0;
  int saveZipCalls = 0;

  String? lastSaveJsonlFileName;
  Uint8List? lastSaveJsonlBytes;
  String? lastSaveZipFileName;
  Uint8List? lastSaveZipBytes;

  @override
  Future<PlatformFile?> pickJsonl() async {
    pickJsonlCalls++;
    if (throwOnPickJsonl) throw StateError('pickJsonl failed');
    return pickJsonlResult;
  }

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) async {
    saveJsonlCalls++;
    lastSaveJsonlFileName = fileName;
    lastSaveJsonlBytes = bytes;
    if (throwOnSaveJsonl) throw StateError('saveJsonl failed');
    return saveJsonlResult;
  }

  @override
  Future<PlatformFile?> pickZip() async {
    pickZipCalls++;
    if (throwOnPickZip) throw StateError('pickZip failed');
    return pickZipResult;
  }

  @override
  Future<Uri?> saveZip(String fileName, Uint8List bytes) async {
    saveZipCalls++;
    lastSaveZipFileName = fileName;
    lastSaveZipBytes = bytes;
    if (throwOnSaveZip) throw StateError('saveZip failed');
    return saveZipResult;
  }
}

/// Concrete PlatformFile used by the recording ports; exposes the raw bytes.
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

PlatformFile _platformFile(String name, Uint8List bytes) {
  return _PickedFile(name, bytes);
}

void main() {
  late VaultFilePorts previous;

  setUp(() {
    previous = vaultFilePorts;
  });

  tearDown(() {
    vaultFilePorts = previous;
  });

  group('vaultFilePorts registry', () {
    test('default is the const NativeVaultFilePorts', () {
      expect(vaultFilePorts, isA<NativeVaultFilePorts>());
      expect(identical(vaultFilePorts, const NativeVaultFilePorts()), isTrue);
    });

    test('setter round-trips an injected port verbatim through the getter', () {
      final ports = _RecordingPorts();
      vaultFilePorts = ports;
      expect(identical(vaultFilePorts, ports), isTrue);
    });
  });

  group('pick ports return injected PlatformFile verbatim (binary safe)', () {
    test('pickJsonl returns the injected file with bytes intact', () async {
      final bytes = Uint8List.fromList(<int>[0, 1, 255, 10, 13]);
      final ports = _RecordingPorts(pickJsonlResult: _platformFile('session.jsonl', bytes));
      vaultFilePorts = ports;

      final result = await vaultFilePorts.pickJsonl();

      expect(result, isNotNull);
      expect(result!.name, 'session.jsonl');
      expect((result as _PickedFile).bytes, bytes);
      expect(ports.pickJsonlCalls, 1);
    });

    test('pickZip returns the injected archive with bytes intact', () async {
      final bytes = Uint8List.fromList(<int>[0x50, 0x4B, 0x03, 0x04, 0, 0]);
      final ports = _RecordingPorts(pickZipResult: _platformFile('vault.zip', bytes));
      vaultFilePorts = ports;

      final result = await vaultFilePorts.pickZip();

      expect(result, isNotNull);
      expect(result!.name, 'vault.zip');
      expect((result as _PickedFile).bytes, bytes);
      expect(ports.pickZipCalls, 1);
    });

    test('pick ports surface cancel as null', () async {
      final ports = _RecordingPorts();
      vaultFilePorts = ports;

      expect(await vaultFilePorts.pickJsonl(), isNull);
      expect(await vaultFilePorts.pickZip(), isNull);
    });
  });

  group('save ports pass Uint8List through byte-for-byte', () {
    test('saveJsonl forwards fileName and bytes without alteration', () async {
      // Non-UTF8 / null-byte payload: must survive byte-for-byte.
      final bytes = Uint8List.fromList(<int>[0x7B, 0, 0xFF, 0xFE, 0x20, 0x7D]);
      const fileName = 'session-export.jsonl';
      final ports = _RecordingPorts(saveJsonlResult: Uri.file('/out/$fileName'));
      vaultFilePorts = ports;

      final result = await vaultFilePorts.saveJsonl(fileName, bytes);

      expect(result, Uri.file('/out/$fileName'));
      expect(ports.lastSaveJsonlFileName, fileName);
      expect(ports.lastSaveJsonlBytes, bytes);
      expect(ports.saveJsonlCalls, 1);
    });

    test('saveZip forwards fileName and bytes without alteration', () async {
      final bytes = Uint8List.fromList(<int>[0x50, 0x4B, 0, 0xFF, 0x00, 0x7F]);
      const fileName = 'vault-archive.zip';
      final ports = _RecordingPorts(saveZipResult: Uri.file('/out/$fileName'));
      vaultFilePorts = ports;

      final result = await vaultFilePorts.saveZip(fileName, bytes);

      expect(result, Uri.file('/out/$fileName'));
      expect(ports.lastSaveZipFileName, fileName);
      expect(ports.lastSaveZipBytes, bytes);
      expect(ports.saveZipCalls, 1);
    });
  });

  group('error propagation', () {
    test('pickJsonl propagates the fake port error', () async {
      final ports = _RecordingPorts(throwOnPickJsonl: true);
      vaultFilePorts = ports;

      expect(() => vaultFilePorts.pickJsonl(), throwsA(isA<StateError>()));
    });

    test('pickZip propagates the fake port error', () async {
      final ports = _RecordingPorts(throwOnPickZip: true);
      vaultFilePorts = ports;

      expect(() => vaultFilePorts.pickZip(), throwsA(isA<StateError>()));
    });

    test('saveJsonl propagates the fake port error', () async {
      final ports = _RecordingPorts(throwOnSaveJsonl: true);
      vaultFilePorts = ports;

      expect(
        () => vaultFilePorts.saveJsonl('x.jsonl', Uint8List(0)),
        throwsA(isA<StateError>()),
      );
    });

    test('saveZip propagates the fake port error', () async {
      final ports = _RecordingPorts(throwOnSaveZip: true);
      vaultFilePorts = ports;

      expect(
        () => vaultFilePorts.saveZip('x.zip', Uint8List(0)),
        throwsA(isA<StateError>()),
      );
    });
  });
}
