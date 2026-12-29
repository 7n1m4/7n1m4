// SPDX-License-Identifier: MIT
//
// RecordMicInput over a fake MicRecorder: 16 kHz PCM16 config, permission
// denial and plugin errors are fail-soft (reason + empty stream, no throw).

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/speech/dictation_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:record/record.dart';

import 'support/fakes.dart';

class _FakeRecorder implements MicRecorder {
  bool permission = true;
  Completer<bool>? permissionRequest;
  Object? startError;
  Object? stopError;
  RecordConfig? lastConfig;
  List<InputDevice> devices = const [];

  @override
  Future<List<InputDevice>> listInputDevices() async => devices;
  bool rawReleased = false;
  late final raw = StreamController<Uint8List>(
    onCancel: () async {
      rawReleased = true;
    },
  );
  bool stopCalls = false;
  bool disposeCalls = false;

  @override
  Future<bool> hasPermission({bool request = true}) =>
      permissionRequest?.future ?? Future.value(permission);

  @override
  Future<Stream<Uint8List>> startStream(RecordConfig config) async {
    lastConfig = config;
    if (startError != null) throw startError!;
    return raw.stream;
  }

  @override
  Future<void> stop() async {
    stopCalls = true;
    if (stopError != null) throw stopError!;
    if (raw.hasListener) await raw.close();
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

  testWidgets('dictation passes the approved input ID to the recorder', (tester) async {
    final client = FakeChatClient()..settingsToLoad = {
      'activeProvider': 'whisper-local',
      'selectedInputDevice': 'usb-2',
      'inputEnabled': true,
    };
    const selected = InputDevice(id: 'usb-2', label: 'Studio microphone');
    final recorder = _FakeRecorder()..devices = [
      const InputDevice(id: 'usb-1', label: 'Studio microphone'),
      selected,
    ];
    final mic = RecordMicInput(recorder);
    final controller = DictationController(client: client, mic: mic, onChanged: () {});
    try {
      await controller.request((_) => fail('Discard must not return a transcript.'));
      expect(recorder.lastConfig, isNull);
      controller.allow();
      await tester.pump();
      expect(recorder.lastConfig?.device, selected);
      controller.cancel();
      await tester.pump();
      expect(recorder.raw.hasListener, isFalse);
      expect(recorder.rawReleased, isTrue);
      expect(recorder.stopCalls, isTrue);
    } finally {
      await controller.dispose();
      await mic.dispose();
      client.dispose();
    }
  });

  testWidgets('dictation hides recorder diagnostics and never retries a missing input', (tester) async {
    final client = FakeChatClient()..settingsToLoad = {
      'activeProvider': 'whisper-local',
      'selectedInputDevice': 'usb-2',
      'inputEnabled': true,
    };
    final recorder = _FakeRecorder();
    final mic = RecordMicInput(recorder);
    final controller = DictationController(client: client, mic: mic, onChanged: () {});
    final transcripts = <String>[];
    try {
      await controller.request(transcripts.add);
      controller.allow();
      await tester.pump();
      expect(controller.error, contains('unavailable or ambiguous'));
      expect(recorder.lastConfig, isNull);
      recorder.devices = [const InputDevice(id: 'usb-2', label: 'Studio')];
      recorder.startError = StateError('sk-private-plugin-detail');
      await controller.request(transcripts.add);
      controller.allow();
      await tester.pump();
      expect(recorder.lastConfig?.device?.id, 'usb-2');
      expect(controller.error, contains('Check permission'));
      expect(controller.error, isNot(contains('sk-private')));
      expect(controller.phase, DictationPhase.idle);
      expect(transcripts, isEmpty);
    } finally {
      await controller.dispose();
      await mic.dispose();
      client.dispose();
    }
  });

  testWidgets('physical recorder stop failure blocks upload and releases the input', (tester) async {
    const family = 'openai-compatible-audio-transcription';
    final client = FakeChatClient();
    final submissions = <String>[];
    client.onCall = (action, payload) {
      if (action == 'stt.transcribe') submissions.add(payload!['audio'] as String);
      return RpcReply(action: action, ok: true, data: switch (action) {
        'providers.get_instance' => <String, dynamic>{
          'id': family, 'instanceId': 'desk', 'enabled': true,
          'updatedAt': 23, 'guardedTranscription': true,
        },
        'settings.get' => <String, dynamic>{
          'settings': <String, dynamic>{'inputEnabled': true, 'activeProvider': family},
        },
        _ => <String, dynamic>{'text': 'must not be inserted'},
      });
    };
    final recorder = _FakeRecorder()..stopError = StateError('sk-private-recorder-detail');
    final mic = RecordMicInput(recorder);
    final controller = DictationController(client: client, mic: mic, onChanged: () {});
    final transcripts = <String>[];
    try {
      await controller.request(transcripts.add);
      expect(controller.phase, DictationPhase.consent);
      controller.allow();
      await tester.pump();
      recorder.raw.add(Uint8List.fromList([7, 0]));
      await tester.pump();
      expect(controller.recording, isTrue);
      await controller.finish();
      expect(recorder.stopCalls, isTrue);
      expect(recorder.rawReleased, isTrue);
      expect(recorder.raw.hasListener, isFalse);
      expect(controller.phase, DictationPhase.idle);
      expect(controller.error, contains('Could not stop microphone capture'));
      expect(controller.error, isNot(contains('sk-private')));
      expect(mic.micUnavailableReason, isNot(contains('sk-private')));
      expect(submissions, isEmpty);
      expect(transcripts, isEmpty);
    } finally {
      await controller.dispose();
      await mic.dispose();
      client.dispose();
    }
    expect(recorder.disposeCalls, isTrue);
  });

  test('named microphone must resolve uniquely and never falls back to default', () async {
    const first = InputDevice(id: 'a', label: 'USB');
    const selected = InputDevice(id: 'b', label: 'USB');
    final recorder = _FakeRecorder();
    final mic = RecordMicInput(recorder);
    for (final devices in [[first], [first, selected, selected]]) {
      recorder.devices = devices;
      expect(await mic.start(deviceId: 'b').toList(), isEmpty);
      expect(mic.micUnavailableReason, contains('unavailable or ambiguous'));
      expect(recorder.lastConfig, isNull);
      await mic.stop();
    }
    recorder.devices = [first, selected];
    final capture = mic.start(deviceId: 'b').toList();
    recorder.raw.add(Uint8List.fromList([1, 0]));
    await recorder.raw.close();
    expect((await capture).single.pcm16Bytes, [1, 0]);
    expect(recorder.lastConfig?.device, selected);
    await mic.dispose();
  });

  test('stop during permission prevents a late recorder start', () async {
    final request = Completer<bool>();
    final recorder = _FakeRecorder()..permissionRequest = request;
    final mic = RecordMicInput(recorder);
    final chunks = mic.start().toList();
    await Future<void>.delayed(Duration.zero);
    await mic.stop();
    request.complete(true);
    // A successful cancellation never subscribes to the recorder's stream.
    unawaited(recorder.raw.close());
    expect(await chunks, isEmpty);
    expect(recorder.lastConfig, isNull);
  });

  test('plugin error: empty stream, reason carries the error', () async {
    final recorder = _FakeRecorder()..startError = StateError('sk-private-device');
    final mic = RecordMicInput(recorder);

    final chunks = await mic.start().toList();

    expect(chunks, isEmpty);
    expect(mic.micUnavailableReason, contains('Microphone unavailable:'));
    expect(mic.micUnavailableReason, contains('no device'));
    expect(mic.micUnavailableReason, isNot(contains('sk-private')));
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
