// SPDX-License-Identifier: MIT
//
// Client-local VAD gate (T3-5b :62-B): synthetic PCM16 frames through the
// pure filter, plus one controller-level check that silent frames never
// reach the fake STT transport while speech (with hangover/pre-roll) does.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/rpc.dart';
import 'package:anima_control/features/speech/dictation_controller.dart';
import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

/// One 20 ms mono frame at 16 kHz (320 samples) of constant amplitude.
MicChunk _frame(int amplitude, {int tag = 0}) {
  final data = ByteData(320 * 2);
  for (var i = 0; i < 320; i++) {
    data.setInt16(i * 2, amplitude, Endian.little);
  }
  final bytes = data.buffer.asUint8List();
  // Tag frame identity in the first sample's low byte so order is visible;
  // amplitude is far larger than the tag delta, RMS barely moves.
  if (tag != 0) bytes[0] = tag;
  return MicChunk(pcm16Bytes: bytes, sampleRate: 16000);
}

const _frameMs = Duration(milliseconds: 20);

VadGate _gate({double entry = 0.05, double exit = 0.02}) => VadGate(
  entryLevel: entry,
  exitLevel: exit,
  hangover: const Duration(milliseconds: 400),
  preRoll: const Duration(milliseconds: 80),
  frameDuration: _frameMs,
);

List<MicChunk> _run(VadGate gate, List<MicChunk> frames) =>
    <MicChunk>[for (final f in frames) ...gate.filter(f)];

void main() {
  group('pcm16Rms', () {
    test('zero frame is 0, constant half-scale frame is ~0.5', () {
      expect(pcm16Rms(_frame(0)), 0);
      expect(pcm16Rms(_frame(16384)), closeTo(0.5, 0.01));
    });
  });

  group('VadGate.fromSettings', () {
    test('maps the default 0.6 threshold onto entry 0.06 / exit 0.02', () {
      final gate = VadGate.fromSettings(<String, dynamic>{
        'vadThreshold': 0.6,
        'detectionMode': 'vad',
      });
      expect(gate.enabled, isTrue);
      expect(gate.entryLevel, closeTo(0.06, 1e-9));
      expect(gate.exitLevel, closeTo(0.02, 1e-9));
    });

    test('manual mode and unusable inputs disable the gate', () {
      expect(
        VadGate.fromSettings(<String, dynamic>{
          'detectionMode': 'manual',
          'vadThreshold': 0.6,
        }).enabled,
        isFalse,
      );
      expect(VadGate.fromSettings(null).enabled, isFalse);
      expect(
        VadGate.fromSettings(<String, dynamic>{'vadThreshold': 'loud'})
            .enabled,
        isFalse,
      );
      expect(
        VadGate.fromSettings(<String, dynamic>{'vadThreshold': 0}).enabled,
        isFalse,
      );
      expect(
        VadGate.fromSettings(<String, dynamic>{'vadThreshold': 1.5}).enabled,
        isFalse,
      );
    });

    test('settings threshold is honored: loud frame passes, quiet is gated',
        () {
      final sensitive = VadGate.fromSettings(<String, dynamic>{
        'vadThreshold': 0.3,
        'detectionMode': 'vad',
      });
      // entry 0.03: amplitude 1000/32768 ≈ 0.031 RMS clears it.
      expect(_run(sensitive, [_frame(1000)]), hasLength(1));

      final strict = VadGate.fromSettings(<String, dynamic>{
        'vadThreshold': 0.9,
        'detectionMode': 'vad',
      });
      // entry 0.09: the same frame stays below.
      expect(_run(strict, [_frame(1000)]), isEmpty);
    });
  });

  group('VadGate.filter', () {
    test('silence alone never passes', () {
      final gate = _gate();
      expect(_run(gate, [_frame(0), _frame(0), _frame(0)]), isEmpty);
    });

    test('speech passes; onset flushes the 80 ms pre-roll', () {
      final gate = _gate();
      final frames = <MicChunk>[
        _frame(0, tag: 1),
        _frame(0, tag: 2),
        _frame(0, tag: 3),
        _frame(0, tag: 4),
        _frame(0, tag: 5),
        _frame(0, tag: 6),
        _frame(8000, tag: 7),
      ];
      final out = _run(gate, frames);
      // 6 silent frames buffered, only the last 4 (80 ms) kept + speech.
      expect(out.map((c) => c.pcm16Bytes[0]), <int>[3, 4, 5, 6, 7]);
    });

    test('hangover keeps 400 ms of tail, then the gate closes', () {
      final gate = _gate();
      final frames = <MicChunk>[
        _frame(8000),
        for (var i = 0; i < 25; i++) _frame(0),
      ];
      final out = _run(gate, frames);
      // Speech frame + 20 hangover frames (20 * 20 ms = 400 ms); the
      // 21st trailing frame exceeds the hangover and is gated.
      expect(out, hasLength(21));
    });

    test('after hangover expiry the withheld chunk is pre-roll, tail not replayed', () {
      final gate = _gate();
      expect(gate.filter(_frame(8000, tag: 10)).map((c) => c.pcm16Bytes[0]),
          <int>[10]);
      // 20 hangover frames (400 ms) are forwarded; record their tags.
      final tail = _run(gate, <MicChunk>[
        for (var i = 11; i <= 30; i++) _frame(0, tag: i),
      ]);
      expect(tail.map((c) => c.pcm16Bytes[0]),
          <int>[for (var i = 11; i <= 30; i++) i]);
      // 21st silent frame exceeds hangover: withheld, becomes first pre-roll.
      expect(gate.filter(_frame(0, tag: 31)), isEmpty);
      expect(gate.filter(_frame(0, tag: 32)), isEmpty);
      expect(gate.filter(_frame(0, tag: 33)), isEmpty);
      // Restart speech: flushed exactly once (31-33) ahead of speech, no tail.
      final out = gate.filter(_frame(8000, tag: 34));
      expect(out.map((c) => c.pcm16Bytes[0]), <int>[31, 32, 33, 34]);
    });
    test('Quiet speech renews the full hangover', () {
      final gate = _gate();
      expect(gate.filter(_frame(8000, tag: 10)).map((c) => c.pcm16Bytes[0]),
          <int>[10]);
      // 20 silent frames exhaust the 400 ms hangover exactly.
      final tail = _run(gate, <MicChunk>[
        for (var i = 11; i <= 30; i++) _frame(0, tag: i),
      ]);
      expect(tail.map((c) => c.pcm16Bytes[0]),
          <int>[for (var i = 11; i <= 30; i++) i]);
      // Amplitude 1000 (~0.031 RMS) is below entry 0.05 but at/above exit
      // 0.02, so it passes and resets the silence clock.
      final middle = gate.filter(_frame(1000, tag: 31));
      expect(middle.map((c) => c.pcm16Bytes[0]), <int>[31]);
      // The renewed hangover forwards the next 20 silent frames exactly
      // once in order; the 21st is withheld.
      final renewed = _run(gate, <MicChunk>[
        for (var i = 32; i <= 51; i++) _frame(0, tag: i),
      ]);
      expect(renewed.map((c) => c.pcm16Bytes[0]),
          <int>[for (var i = 32; i <= 51; i++) i]);
      expect(gate.filter(_frame(0, tag: 52)), isEmpty);
    });

    test('a below-exit frame during speech still counts toward hangover',
        () {
      final gate = _gate();
      final frames = <MicChunk>[_frame(0, tag: 9), _frame(8000)];
      expect(_run(gate, frames).map((c) => c.pcm16Bytes[0]), <int>[9, 64]);
    });

    test('disabled gate passes everything untouched', () {
      final gate = VadGate.disabled();
      expect(_run(gate, [_frame(0), _frame(0)]), hasLength(2));
    });

    test('reset clears buffered pre-roll and speech state', () {
      final gate = _gate();
      gate.filter(_frame(0, tag: 4));
      gate.filter(_frame(8000));
      gate.reset();
      gate.filter(_frame(0, tag: 5));
      final out = gate.filter(_frame(8000, tag: 6));
      expect(out.map((c) => c.pcm16Bytes[0]), <int>[5, 6]);
    });

    test('reset with nonempty pre-roll drops it before fresh speech', () {
      final gate = _gate();
      gate.filter(_frame(0, tag: 1));
      gate.filter(_frame(0, tag: 2));
      gate.reset();
      gate.filter(_frame(0, tag: 5));
      final out = gate.filter(_frame(8000, tag: 6));
      expect(out.map((c) => c.pcm16Bytes[0]), <int>[5, 6]);
    });
  });

  group('controller integration', () {
    testWidgets('silent recordings stay local and speech includes only its own pre-roll', (tester) async {
      final fake = FakeChatClient();
      final sent = <String>[];
      fake.onCall = (action, payload) {
        if (action == 'stt.transcribe') sent.add(payload!['audio'] as String);
        return RpcReply(action: action, ok: true, data: <String, dynamic>{
          'settings': <String, dynamic>{
            'activeProvider': 'whisper-local', 'vadThreshold': 0.6, 'inputEnabled': true,
          },
          'text': 'speech',
        });
      };
      final mic = _StreamMic();
      final controller = DictationController(client: fake, mic: mic, onChanged: () {});
      try {
        final transcripts = <String>[];
        await controller.request(transcripts.add);
        controller.allow();
        mic.add(_frame(0, tag: 1));
        await tester.pump();
        await controller.finish();
        expect(sent, isEmpty);
        expect(transcripts, isEmpty);
        expect(controller.error, 'No speech detected.');
        expect(mic.chunks.hasListener, isFalse);

        await controller.request(transcripts.add);
        controller.allow();
        final first = _frame(0, tag: 2);
        final second = _frame(0, tag: 3);
        final speech = _frame(8000);
        mic.add(first);
        mic.add(second);
        mic.add(speech);
        await tester.pump();
        expect(sent, isEmpty);
        await controller.finish();
        expect(base64Decode(sent.single), [
          ...first.pcm16Bytes,
          ...second.pcm16Bytes,
          ...speech.pcm16Bytes,
        ]);
        expect(transcripts, ['speech']);
        expect(mic.chunks.hasListener, isFalse);
      } finally {
        await controller.dispose();
        fake.dispose();
      }
    });
  });
}

class _StreamMic implements MicInput {
  late StreamController<MicChunk> chunks;

  void add(MicChunk chunk) => chunks.add(chunk);

  @override
  Stream<MicChunk> start() {
    // Start a separate, test-clock-owned subscription for each recording.
    chunks = StreamController<MicChunk>(onCancel: () => Future<void>.value());
    return chunks.stream;
  }

  @override
  Future<void> stop() async {}
}
