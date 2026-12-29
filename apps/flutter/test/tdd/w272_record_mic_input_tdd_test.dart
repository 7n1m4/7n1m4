// SPDX-License-Identifier: MIT
//
// RecordMicInput over a local _FakeMicRecorder: permission denial and
// plugin errors are fail-soft (reason + empty stream, no throw), empty
// raw chunks are skipped, double-start is a no-op, and throwing
// stop/dispose teardown completes normally.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:record/record.dart';

class _FakeMicRecorder implements MicRecorder {
  bool hasPermissionResult = true;
  Object? startStreamError;
  bool throwOnStop = false;
  bool throwOnDispose = false;
  bool disposed = false;
  List<Uint8List> chunks = <Uint8List>[];
  int startStreamCalls = 0;
  RecordConfig? lastConfig;

  @override
  Future<bool> hasPermission({bool request = true}) async =>
      hasPermissionResult;

  @override
  Future<List<InputDevice>> listInputDevices() async => const [];

  @override
  Future<Stream<Uint8List>> startStream(RecordConfig config) async {
    startStreamCalls++;
    lastConfig = config;
    if (startStreamError != null) throw startStreamError!;
    return Stream<Uint8List>.fromIterable(List<Uint8List>.of(chunks));
  }

  @override
  Future<void> stop() async {
    if (throwOnStop) throw StateError('stop failed');
  }

  @override
  Future<void> dispose() async {
    disposed = true;
    if (throwOnDispose) throw StateError('dispose failed');
  }
}

void main() {
  group('RecordMicInput', () {
    test('permission denied: zero chunks, reason set, stream not started',
        () async {
      final recorder = _FakeMicRecorder()
        ..hasPermissionResult = false
        ..chunks = <Uint8List>[Uint8List.fromList(<int>[1, 2])];
      final mic = RecordMicInput(recorder);

      final result = await mic.start().toList();

      expect(result, isEmpty);
      expect(mic.micUnavailableReason, 'Microphone permission denied.');
      expect(recorder.startStreamCalls, 0);
    });

    test('startStream throws: zero chunks, reason startsWith unavailable',
        () async {
      final recorder = _FakeMicRecorder()
        ..startStreamError = StateError('no device');
      final mic = RecordMicInput(recorder);

      final result = await mic.start().toList();

      expect(result, isEmpty);
      expect(
        mic.micUnavailableReason,
        startsWith('Microphone unavailable:'),
      );
      expect(mic.micUnavailableReason, contains('no device'));
      expect(recorder.startStreamCalls, 1);
    });

    test('empty chunks skipped, non-empty map to MicChunk 16kHz mono',
        () async {
      final payload = Uint8List.fromList(<int>[10, 20, 30, 40]);
      final recorder = _FakeMicRecorder()
        ..chunks = <Uint8List>[
          Uint8List(0),
          payload,
          Uint8List(0),
        ];
      final mic = RecordMicInput(recorder);

      final result = await mic.start().toList();

      expect(result, hasLength(1));
      expect(result.single.sampleRate, 16000);
      expect(result.single.channels, 1);
      expect(result.single.pcm16Bytes, payload);
      expect(identical(result.single.pcm16Bytes, payload), isTrue);
      expect(mic.micUnavailableReason, isNull);
      expect(recorder.lastConfig?.sampleRate, 16000);
      expect(recorder.lastConfig?.numChannels, 1);
      expect(recorder.lastConfig?.encoder, AudioEncoder.pcm16bits);
    });

    test('second start() while started returns empty stream', () async {
      final recorder = _FakeMicRecorder()
        ..chunks = <Uint8List>[Uint8List.fromList(<int>[1])];
      final mic = RecordMicInput(recorder);

      final firstFuture = mic.start().toList();
      // _started flips synchronously on first start(), so the second
      // call is a no-op even before the first stream makes progress.
      final secondStream = mic.start();

      final firstResult = await firstFuture;
      expect(firstResult, hasLength(1));
      expect(firstResult.single.pcm16Bytes, Uint8List.fromList(<int>[1]));

      final secondResult = await secondStream.toList();
      expect(secondResult, isEmpty);
      expect(recorder.startStreamCalls, 1);
    });

    test('stop() with throwing recorder completes and allows restart',
        () async {
      final recorder = _FakeMicRecorder()
        ..chunks = <Uint8List>[Uint8List.fromList(<int>[7, 8])]
        ..throwOnStop = true;
      final mic = RecordMicInput(recorder);

      expect(await mic.start().toList(), hasLength(1));

      // Fail-soft: must complete normally despite the recorder throwing.
      await mic.stop();

      recorder.chunks = <Uint8List>[Uint8List.fromList(<int>[9])];
      final restarted = await mic.start().toList();
      expect(restarted, hasLength(1));
      expect(restarted.single.pcm16Bytes, Uint8List.fromList(<int>[9]));
      expect(recorder.startStreamCalls, 2);
    });

    test('dispose() with throwing recorder completes and sets disposed',
        () async {
      final recorder = _FakeMicRecorder()..throwOnDispose = true;
      final mic = RecordMicInput(recorder);

      // Fail-soft: must complete normally despite the recorder throwing.
      await mic.dispose();

      expect(recorder.disposed, isTrue);
    });
  });
}
