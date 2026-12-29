// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/speech/dictation_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

const _cloud = 'openai-compatible-audio-transcription';
const _review = <String, dynamic>{
  'id': _cloud,
  'instanceId': 'desk',
  'enabled': true,
  'updatedAt': 123,
  'guardedTranscription': true,
};

class _Client extends FakeChatClient {
  final recordings = <Uint8List>[];
  final reviews = <Map<String, dynamic>>[];
  final submissions = <Map<String, dynamic>>[];
  Map<String, dynamic> account = _review;
  Completer<RpcReply>? pendingReview;
  final models = <String?>[];
  Map<String, dynamic> device = {'inputEnabled': true};

  @override
  Future<Map<String, dynamic>> settingsGet(String section) =>
      section == 'audio-device' ? Future.value(device) : super.settingsGet(section);
  Completer<RpcReply>? reply;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'providers.get_instance') {
      reviews.add(payload!);
      if (pendingReview != null) return pendingReview!.future;
      return RpcReply(action: action, ok: true, data: account);
    }
    // Auto-finish can deliver this callback while tester.pump is active.
    expectSync(action, 'stt.transcribe');
    submissions.add(payload!);
    recordings.add(base64Decode(payload['audio'] as String));
    models.add(payload['model'] as String?);
    if (reply != null) return reply!.future;
    return RpcReply(action: action, ok: true, data: {'text': 'new words'});
  }
}

class _Mic implements MicInput {
  bool failStart = false;
  bool failStop = false;
  bool failCancel = false;
  bool cancelled = false;
  late StreamController<MicChunk> input;
  int starts = 0;
  int stops = 0;
  Completer<void>? releasing;

  @override
  Stream<MicChunk> start() {
    starts++;
    if (failStart) throw StateError('sk-private-start');
    cancelled = false;
    // A fresh single-subscription stream per take gives both successful and
    // failed cancellation a completion owned by the current test clock.
    input = StreamController<MicChunk>(
      sync: true,
      onCancel: () async {
        cancelled = true;
        if (failCancel) throw StateError('cancel failed');
      },
    );
    return input.stream;
  }

  void emit(Uint8List pcm) => input.add(MicChunk(pcm16Bytes: pcm, sampleRate: 16000));

  @override
  Future<void> stop() {
    stops++;
    if (failStop) throw StateError('stop failed');
    return releasing?.future ?? Future.value();
  }
}

class _Take {
  final client = _Client()..settingsToLoad = {'activeProvider': 'whisper-local'};
  final mic = _Mic();
  final transcripts = <String>[];
  late final controller = DictationController(client: client, mic: mic, onChanged: () {});

  Future<void> begin() async {
    await controller.request(transcripts.add);
    controller.allow();
  }
}

// Dispose while the widget's clock still owns its stream cancellation and
// release futures, including when an assertion fails mid-recording.
Future<void> _withTake(Future<void> Function(_Take take) run) async {
  final take = _Take();
  try {
    await run(take);
  } finally {
    await take.controller.dispose();
    take.client.dispose();
  }
}

void main() {
  testWidgets('a retired or missing hearing provider never opens the microphone', (tester) => _withTake((take) async {
    for (final id in ['deepgram-transcription:personal', 'browser-web-speech-api', '', 'other']) {
      take.client.settingsToLoad = {'activeProvider': id};
      await take.begin();
      expect(take.controller.error, contains('supported transcription provider'));
      expect(take.mic.starts, 0);
      expect(take.client.recordings, isEmpty);
    }
  }));

  testWidgets('a cancelled settings read cannot grant a later recording', (tester) => _withTake((take) async {
    final pending = take.client.deferredSettings = Completer<Map<String, dynamic>>();
    final old = take.controller.request(take.transcripts.add);
    take.controller.cancel();
    take.client.deferredSettings = null;
    await take.controller.request(take.transcripts.add);
    pending.complete({'activeProvider': 'deepgram-transcription'});
    await old;
    expect(take.mic.starts, 0);
    expect(take.controller.phase, DictationPhase.consent);
    take.controller.allow();
    take.mic.emit(Uint8List.fromList([1, 0]));
    await take.controller.finish();
    expect(take.mic.starts, 1);
    expect(take.mic.stops, 1);
    expect(take.mic.cancelled, isTrue);
    expect(take.transcripts, ['new words']);
  }));

  testWidgets('cloud dictation rejects saved local paths but accepts hosted model names', (tester) => _withTake((take) async {
    const cloud = 'openai-compatible-audio-transcription:desk';
    for (final path in [
      '/home/user/model',
      'file:anima-managed/whisper',
      'file:///private/recordings/whisper',
      '~/Downloads/voice',
      'Z:/models/ggml-base.bin',
      'FILE:models/whisper.GGUF',
      './local',
      '../local',
      r'C:\Users\name\model',
      r'\\storage\models\private',
    ]) {
      for (final custom in [true, false]) {
        take.client.settingsToLoad = {
          'activeProvider': cloud,
          'activeModel': custom ? 'custom' : path,
          if (custom) 'activeCustomModel': path,
        };
        await take.begin();
        expect(take.controller.error, contains('hosted model'));
        expect(take.controller.error, isNot(contains(path)));
      }
    }
    expect(take.mic.starts, 0);
    expect(take.client.recordings, isEmpty);
    const names = ['org/model', 'org/model.bin', 'org/model.gguf', 'voice.bin'];
    for (final name in names) {
      take.client.settingsToLoad = {
        'activeProvider': cloud, 'activeModel': 'custom', 'activeCustomModel': name,
      };
      await take.begin();
      take.mic.emit(Uint8List.fromList([1, 0]));
      await take.controller.finish();
    }
    expect(take.client.models, names);
    expect(take.client.reviews, List.filled(names.length, {
      'providerId': cloud, 'dictationReview': true,
    }));
    for (final submission in take.client.submissions) {
      expect(submission['providerId'], cloud);
      expect(submission['expectedProviderId'], cloud);
      expect(submission['expectedUpdatedAt'], 123);
    }
    expect(take.mic.starts, names.length);
    expect(take.transcripts, List.filled(names.length, 'new words'));
  }));

  testWidgets('an old host or invalid account cannot authorize cloud capture', (tester) => _withTake((take) async {
    take.client.settingsToLoad = {'activeProvider': _cloud};
    for (final account in <Map<String, dynamic>>[
      {..._review}..remove('guardedTranscription'),
      {..._review, 'guardedTranscription': false},
      {..._review, 'guardedTranscription': 'true'},
      {..._review, 'config': {'apiKey': 'sk-private'}},
      {..._review, 'enabled': false},
      {..._review, 'enabled': 1},
      {..._review, 'id': 'openai-audio-transcription'},
      {..._review, 'updatedAt': '123'},
      {..._review, 'updatedAt': 123.5},
      {..._review, 'updatedAt': 0},
      {..._review, 'updatedAt': -1},
      {..._review, 'instanceId': null},
      {..._review, 'instanceId': '*'},
      {..._review, 'instanceId': ' desk'},
      {..._review, 'instanceId': '$_cloud:desk'},
      {..._review, 'instanceId': 'desk\u202eprivate'},
      {..._review, 'instanceId': 'sk-private'},
    ]) {
      take.client.account = account;
      await take.begin();
      expect(take.controller.phase, DictationPhase.idle);
      expect(take.controller.error, contains('verify the transcription account'));
      expect(take.controller.error, isNot(contains('private')));
    }
    take.client.account = _review;
    for (final id in ['$_cloud:*', '$_cloud:other', '$_cloud:desk ']) {
      take.client.settingsToLoad = {'activeProvider': id};
      await take.begin();
      expect(take.controller.phase, DictationPhase.idle);
    }
    expect(take.mic.starts, 0);
    expect(take.client.recordings, isEmpty);
    expect(take.transcripts, isEmpty);
  }));

  testWidgets('a late cloud review cannot replace a newer recording grant', (tester) => _withTake((take) async {
    take.client.settingsToLoad = {'activeProvider': _cloud};
    final pending = take.client.pendingReview = Completer<RpcReply>();
    final old = take.controller.request(take.transcripts.add);
    await tester.pump();
    expect(take.client.reviews.single, {'providerId': _cloud, 'dictationReview': true});
    take.controller.allow();
    expect(take.mic.starts, 0);
    take.controller.cancel();
    take.client.pendingReview = null;
    take.client.account = {..._review, 'instanceId': 'home:studio', 'updatedAt': 456};
    await take.controller.request(take.transcripts.add);
    pending.complete(const RpcReply(action: 'providers.get_instance', ok: true, data: _review));
    await old;
    expect(take.controller.phase, DictationPhase.consent);
    expect(take.mic.starts, 0);
    take.controller.allow();
    take.mic.emit(Uint8List.fromList([1, 0]));
    await take.controller.finish();
    expect(take.client.submissions.single, {
      'providerId': _cloud,
      'expectedProviderId': '$_cloud:home:studio',
      'expectedUpdatedAt': 456,
      'audio': base64Encode([1, 0]),
      'sample_rate': 16000,
    });
    expect(take.transcripts, ['new words']);
    take.client.settingsToLoad = {'activeProvider': 'whisper-local'};
    await take.begin();
    take.mic.emit(Uint8List.fromList([2, 0]));
    await take.controller.finish();
    expect(take.client.reviews, hasLength(2));
    expect(take.client.submissions.last, {
      'providerId': 'whisper-local', 'audio': base64Encode([2, 0]), 'sample_rate': 16000,
    });
  }));

  testWidgets('microphone start or release failures never submit audio or leak diagnostics', (tester) => _withTake((take) async {
    take.mic.failStart = true;
    await take.begin();
    expect(take.controller.error, contains('Check permission'));
    expect(take.controller.error, isNot(contains('private')));
    take.mic.failStart = false;
    for (final failStop in [true, false]) {
      take.mic.failStop = failStop;
      take.mic.failCancel = !failStop;
      await take.begin();
      take.mic.emit(Uint8List.fromList([7, 0]));
      await take.controller.finish();
      expect(take.controller.phase, DictationPhase.idle);
      expect(take.controller.error, contains('Could not stop microphone capture'));
      expect(take.mic.input.hasListener, isFalse);
      expect(take.mic.cancelled, isTrue);
    }
    expect(take.client.recordings, isEmpty);
    expect(take.transcripts, isEmpty);
  }));

  testWidgets('disabled microphone never requests consent or captures', (tester) => _withTake((take) async {
    for (final device in <Map<String, dynamic>>[
      {'inputEnabled': false, 'selectedInputDevice': 'USB'},
      {},
      {'inputEnabled': true, 'selectedInputDevice': 1},
      {'inputEnabled': true, 'selectedInputDevice': 'studio\nsk-private'},
    ]) {
      take.client.device = device;
      await take.begin();
      expect(take.controller.phase, DictationPhase.idle);
      expect(take.controller.error, contains('Audio device'));
      expect(take.mic.starts, 0);
      expect(take.client.recordings, isEmpty);
    }
  }));

  testWidgets('changing audio devices revokes consent and active capture', (tester) => _withTake((take) async {
    void deviceChanged() => take.client.emitEvent(GatewayEventFrame(
      topic: EventTopic.settingsChanged,
      rawTopic: EventTopic.settingsChanged.wireName,
      data: {'section': 'audio-device'},
    ));
    await take.controller.request(take.transcripts.add);
    expect(take.controller.phase, DictationPhase.consent);
    deviceChanged();
    take.controller.allow();
    expect(take.mic.starts, 0);
    await take.begin();
    take.mic.emit(Uint8List.fromList([1, 0]));
    deviceChanged();
    await tester.pump(const Duration(seconds: 25));
    expect(take.mic.stops, 1);
    expect(take.mic.input.hasListener, isFalse);
    expect(take.client.recordings, isEmpty);
  }));

  testWidgets('continuous speech is bounded at the 24 second limit', (tester) => _withTake((take) async {
    await take.begin();
    const cap = 24 * 16000 * 2;
    final input = Uint8List(cap + 2)..fillRange(0, cap, 100);
    take.mic.emit(input);
    await tester.pump();
    final audio = take.client.recordings.single;
    expect(audio.length, cap);
    expect(audio.last, 100);
    expect(take.mic.stops, 1);
    expect(take.transcripts, ['new words']);
  }));

  testWidgets('recording stops at 24 seconds of input even with silent frames', (tester) => _withTake((take) async {
    take.client.settingsToLoad = {'activeProvider': 'whisper-local', 'vadThreshold': 0.6};
    await take.begin();
    final silence = Uint8List(640); // 20 ms at 16 kHz mono PCM16.
    for (var i = 0; i < 1199; i++) {
      take.mic.emit(silence);
    }
    expect(take.mic.stops, 0);
    final speech = Uint8List(642)..fillRange(0, 640, 64);
    take.mic.emit(speech);
    await tester.pump();
    expect(take.mic.stops, 1);
    expect(take.mic.input.hasListener, isFalse);
    // 80 ms of pre-roll plus the last 20 ms, not the over-limit sample.
    expect(take.client.recordings.single, [
      for (var i = 0; i < 4; i++) ...silence,
      ...speech.take(640),
    ]);
    expect(take.transcripts, ['new words']);
  }));

  testWidgets('the time limit releases a silent device without submitting audio', (tester) => _withTake((take) async {
    await take.begin();
    await tester.pump(const Duration(seconds: 24));
    expect(take.mic.stops, 1);
    expect(take.controller.error, contains('No microphone audio'));
    expect(take.client.recordings, isEmpty);
    expect(take.transcripts, isEmpty);
  }));

  testWidgets('discard still revokes capture when microphone stop throws', (tester) => _withTake((take) async {
    take.mic.failStop = true;
    await take.begin();
    take.mic.emit(Uint8List.fromList([1, 0]));
    take.controller.cancel();
    await tester.pump();
    expect(take.mic.stops, 1);
    expect(take.mic.input.hasListener, isFalse);
    expect(take.controller.phase, DictationPhase.idle);
    expect(take.client.recordings, isEmpty);
    take.mic.failStop = false;
    await take.begin();
    take.mic.emit(Uint8List.fromList([2, 0]));
    await take.controller.finish();
    expect(take.client.recordings.single, [2, 0]);
  }));

  testWidgets('subscription cancellation failure cannot block device release', (tester) => _withTake((take) async {
    take.mic.failCancel = true;
    await take.begin();
    take.mic.emit(Uint8List.fromList([1, 0]));
    await take.controller.dispose();
    expect(take.mic.cancelled, isTrue);
    expect(take.mic.stops, 1);
    expect(take.mic.input.hasListener, isFalse);
    expect(take.controller.phase, DictationPhase.idle);
    expect(take.client.recordings, isEmpty);
  }));

  testWidgets('microphone stop failure preserves the original capture error', (tester) => _withTake((take) async {
    take.mic.failStop = true;
    await take.begin();
    take.mic.emit(Uint8List.fromList([1, 0]));
    take.mic.input.addError(StateError('microphone disconnected'));
    await tester.pump();
    expect(take.controller.error, 'Microphone capture failed.');
    expect(take.mic.stops, 1);
    expect(take.mic.input.hasListener, isFalse);
    expect(take.controller.active, isFalse);
    expect(take.client.recordings, isEmpty);
  }));

  testWidgets('discard during physical stop prevents submission', (tester) => _withTake((take) async {
    await take.begin();
    take.mic.emit(Uint8List.fromList([1, 0]));
    final release = take.mic.releasing = Completer<void>();
    final finishing = take.controller.finish();
    take.controller.cancel();
    final next = take.controller.request(take.transcripts.add);
    await tester.pump();
    final phaseWhileStopping = take.controller.phase;
    release.complete();
    await finishing;
    await next;
    expect(phaseWhileStopping, DictationPhase.preparing);
    expect(take.client.recordings, isEmpty);
    expect(take.controller.phase, DictationPhase.consent);
    expect(take.mic.starts, 1);
  }));

  testWidgets('a cancelled reply cannot replace the next recording', (tester) => _withTake((take) async {
    await take.begin();
    final pending = take.client.reply = Completer<RpcReply>();
    take.mic.emit(Uint8List.fromList([1, 0]));
    final first = take.controller.finish();
    await tester.pump();
    expect(take.client.recordings, hasLength(1));
    take.controller.cancel();
    take.client.reply = null;
    await take.begin();
    take.mic.emit(Uint8List.fromList([2, 0]));
    pending.complete(const RpcReply(action: 'stt.transcribe', ok: true, data: {'text': 'old words'}));
    await first;
    expect(take.controller.recording, isTrue);
    expect(take.transcripts, isEmpty);
    await take.controller.finish();
    expect(take.client.recordings.last, [2, 0]);
    expect(take.transcripts, ['new words']);
  }));

  testWidgets('malformed PCM and stream failures discard the recording', (tester) => _withTake((take) async {
    await take.begin();
    take.mic.emit(Uint8List.fromList([1, 2, 3]));
    expect(take.controller.error, contains('PCM16'));
    await take.begin();
    take.mic.emit(Uint8List.fromList([1, 2]));
    take.mic.input.addError(StateError('device disconnected'));
    await tester.pump();
    expect(take.controller.error, 'Microphone capture failed.');
    expect(take.mic.stops, 2);
    expect(take.client.recordings, isEmpty);
  }));

  testWidgets('saving hearing settings revokes pending microphone consent', (tester) => _withTake((take) async {
    await take.controller.request(take.transcripts.add);
    expect(take.controller.phase, DictationPhase.consent);
    take.client.emitEvent(GatewayEventFrame(
      topic: EventTopic.settingsChanged,
      rawTopic: EventTopic.settingsChanged.wireName,
      data: {'section': 'hearing'},
    ));
    take.controller.allow();
    expect(take.mic.starts, 0);
    expect(take.controller.active, isFalse);
    expect(take.client.recordings, isEmpty);
  }));
}
