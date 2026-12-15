// SPDX-License-Identifier: GPL-3.0-or-later
//
// RecordMicInput over a fake MicRecorder: 16 kHz PCM16 config, permission
// denial and plugin errors are fail-soft (reason + empty stream, no throw).

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:record/record.dart';

class _FakeRecorder implements MicRecorder {
  bool permission = true;
  Object? startError;
  RecordConfig? lastConfig;
  final StreamController<Uint8List> raw = StreamController<Uint8List>();
  bool stopCalls = false;
  bool disposeCalls = false;

  @override
  Future<bool> hasPermission({bool request = true}) async => permission;

  @override
  Future<Stream<Uint8List>> startStream(RecordConfig config) async {
    lastConfig = config;
    if (startError != null) throw startError!;
    return raw.stream;
  }

  @override
  Future<void> stop() async {
    stopCalls = true;
  }

  @override
  Future<void> dispose() async {
    disposeCalls = true;
  }
}

void main() {
  test('permission denied: empty stream, reason set, no throw', () async {
    final recorder = _FakeRecorder()..permission = false;
    final mic = RecordMicInput(recorder);

    final chunks = await mic.start().toList();

    expect(chunks, isEmpty);
    expect(mic.micUnavailableReason, 'Microphone permission denied.');
    expect(recorder.lastConfig, isNull);
  });

  test('plugin error: empty stream, reason carries the error', () async {
    final recorder = _FakeRecorder()..startError = StateError('no device');
    final mic = RecordMicInput(recorder);

    final chunks = await mic.start().toList();

    expect(chunks, isEmpty);
    expect(mic.micUnavailableReason, contains('Microphone unavailable:'));
    expect(mic.micUnavailableReason, contains('no device'));
  });

  test(
    'granted: 16kHz pcm16bits mono config, chunks map to MicChunk',
    () async {
      final recorder = _FakeRecorder();
      final mic = RecordMicInput(recorder);

      final chunks = <MicChunk>[];
      final sub = mic.start().listen(chunks.add);
      await Future<void>.delayed(Duration.zero);
      await Future<void>.delayed(Duration.zero);

      expect(recorder.lastConfig?.encoder, AudioEncoder.pcm16bits);
      expect(recorder.lastConfig?.sampleRate, 16000);
      expect(recorder.lastConfig?.numChannels, 1);
      expect(mic.micUnavailableReason, isNull);

      final pcm = Uint8List.fromList(<int>[1, 0, 2, 0]);
      recorder.raw.add(pcm);
      await Future<void>.delayed(Duration.zero);
      await recorder.raw.close();
      await sub.cancel();

      expect(chunks, hasLength(1));
      expect(chunks.single.pcm16Bytes, pcm);
      expect(chunks.single.sampleRate, 16000);
      expect(chunks.single.channels, 1);
    },
  );

  test('granted: empty raw chunks skipped, non-empty emitted', () async {
    final recorder = _FakeRecorder();
    final mic = RecordMicInput(recorder);
    final pending = mic.start().toList();
    recorder.raw.add(Uint8List(0));
    final pcm = Uint8List.fromList(<int>[7, 0]);
    recorder.raw.add(pcm);
    await recorder.raw.close();
    final chunks = await pending;
    expect(chunks, hasLength(1));
    expect(chunks.single.pcm16Bytes, pcm);
  });

  test('second start is a no-op empty stream; stop is fail-soft', () async {
    final recorder = _FakeRecorder();
    final mic = RecordMicInput(recorder);

    final chunks = <MicChunk>[];
    final sub = mic.start().listen(chunks.add);
    await Future<void>.delayed(Duration.zero);
    await Future<void>.delayed(Duration.zero);
    expect(recorder.lastConfig?.sampleRate, 16000);

    expect(await mic.start().toList(), isEmpty);

    await mic.stop();
    expect(recorder.stopCalls, isTrue);
    await recorder.raw.close();
    await sub.cancel();
  });
}
