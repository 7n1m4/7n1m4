// SPDX-License-Identifier: MIT

// TDD coverage for the uncovered seam of lib/main.dart: the default-queue
// player sink inside speakCompletedTurns (empty-sample early return, abort
// checks during collection and after feed, PCM16 packing/clamping, and the
// onError debugPrint callback), the already-connected snapshot race in
// _waitForConnection, and main() itself with no voice model configured.

import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/foundation.dart' show debugPrint;
import 'package:material_ui/material_ui.dart' show MaterialApp;
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/daemon_client/daemon_client.dart'
    show DaemonConnectionState, DaemonStatus;
import 'package:anima_control/main.dart' as app_main;
import 'package:anima_control/navigation/navigation_shell.dart'
    show NavigationShell;
import 'package:anima_control/speech/pcm_player.dart' show PcmPlayer;
import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart'
    show LipSyncController;

import '../support/fakes.dart';

Future<void> _settle() async {
  for (var i = 0; i < 12; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

void _completeTurn(FakeChatClient client, String text,
        [String sessionId = 's1']) =>
    client.emitEvent(
      tokenDelta(
        sessionId: sessionId,
        delta: text,
        isFinal: true,
        reason: 'complete',
      ),
    );

void _cancelTurn(FakeChatClient client, [String sessionId = 's1']) =>
    client.emitEvent(
      tokenDelta(
        sessionId: sessionId,
        delta: '',
        isFinal: true,
        reason: 'cancelled',
      ),
    );

class _ListSource implements PcmSource {
  _ListSource(this._samples);

  final List<double> _samples;

  @override
  int get sampleRate => 100;

  @override
  int get channels => 1;

  @override
  Stream<double> open() => Stream<double>.fromIterable(_samples);
}

class _GatedSource implements PcmSource {
  final StreamController<double> controller = StreamController<double>();
  final Completer<void> listened = Completer<void>();
  bool cancelled = false;

  @override
  int get sampleRate => 100;

  @override
  int get channels => 1;

  @override
  Stream<double> open() async* {
    try {
      if (!listened.isCompleted) listened.complete();
      yield* controller.stream;
    } finally {
      cancelled = true;
    }
  }

  void add(double sample) => controller.add(sample);

  Future<void> close() => controller.close();
}

class _MutableEngine extends TtsEngine {
  _MutableEngine(this.source);

  PcmSource source;
  Object? errorToThrow;
  int synthCalls = 0;
  String? lastText;

  @override
  String get id => 'mutable-test';

  @override
  int get sampleRate => source.sampleRate;

  @override
  Future<Float32List> synthesize(String text) async => Float32List(0);

  @override
  Future<PcmSource> synthesizeToSource(String text) async {
    synthCalls++;
    lastText = text;
    final error = errorToThrow;
    if (error != null) throw error;
    return source;
  }

  @override
  void dispose() {}
}

class _RecordingPlayer extends PcmPlayer {
  _RecordingPlayer() : super(queuedPlay: (_) async {});

  final List<Uint8List> plays = <Uint8List>[];
  int stopCalls = 0;
  int? lastSampleRate;

  @override
  Future<void> play(Uint8List pcm16Bytes, {int sampleRate = 24000}) async {
    plays.add(Uint8List.fromList(pcm16Bytes));
    lastSampleRate = sampleRate;
  }

  @override
  Future<void> stop() async {
    stopCalls++;
  }
}

class _GatedFeedController extends LipSyncController {
  _GatedFeedController({required super.engine}) : super(actorId: 'pet');

  final Completer<void> feedStarted = Completer<void>();
  final Completer<void> feedGate = Completer<void>();

  @override
  Future<void> feed(PcmSource source, {AbortHandle? abort}) async {
    if (!feedStarted.isCompleted) feedStarted.complete();
    await feedGate.future;
  }
}

/// Snapshot reports disconnected on the caller's first read, then connected
/// by the time _waitForConnection re-checks after listen().
class _RaceClient extends FakeChatClient {
  _RaceClient() {
    _status = StreamController<DaemonStatus>.broadcast(
      onListen: () => subscriptions++,
      onCancel: () => subscriptions--,
    );
  }

  late final StreamController<DaemonStatus> _status;
  int subscriptions = 0;
  bool _firstRead = true;

  @override
  Stream<DaemonStatus> get statusStream => _status.stream;

  @override
  DaemonStatus get snapshot {
    if (_firstRead) {
      _firstRead = false;
      return const DaemonStatus(state: DaemonConnectionState.disconnected);
    }
    return const DaemonStatus(state: DaemonConnectionState.connected);
  }

  @override
  void dispose() {
    _status.close();
    super.dispose();
  }
}

Map<String, dynamic> _speechSettings(String? tilde) => <String, dynamic>{
      'activeProvider': 'virtual-audio-studio',
      'voice': 'pet-voice',
      'voiceProfiles': <dynamic>[
        <String, dynamic>{
          'id': 'pet-voice',
          'name': 'Pet',
          'baseVoice': 'pet-voice',
          'baseProvider': 'piper',
          'ust': <String, dynamic>{
            'enabled': true,
            if (tilde != null) 'tildeReplacement': tilde,
          },
        },
      ],
    };

void main() {
  testWidgets('main() mounts the app shell when no voice model is configured',
      (tester) async {
    app_main.main();
    await tester.pump();
    // Advances past the bounded connection wait if a voice model happens to
    // be configured in the runner environment.
    await tester.pump(const Duration(seconds: 11));
    await tester.pump();

    expect(find.byType(MaterialApp), findsOneWidget);
    expect(find.byType(NavigationShell), findsOneWidget);
  });

  test('player sink feeds frames and plays clamp-packed PCM16', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final engine = _MutableEngine(
      _ListSource(const <double>[0.5, -1.0, 2.0, 0.0]),
    );
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);
    final player = _RecordingPlayer();
    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    app_main.speakCompletedTurns(client, controller, player: player);
    _completeTurn(client, 'hello');
    await _settle();

    expect(engine.synthCalls, 1);
    expect(engine.lastText, 'hello');
    expect(player.plays, hasLength(1));
    expect(player.lastSampleRate, 100);
    // 0.5 -> 16384, -1.0 -> -32767, 2.0 clamped to 1.0 -> 32767, 0 -> 0.
    expect(
      player.plays.single,
      Uint8List.fromList(
        const <int>[0x00, 0x40, 0x01, 0x80, 0xFF, 0x7F, 0x00, 0x00],
      ),
    );
    expect(frames, isNotEmpty);
  });

  test('player sink frames carry measured RMS levels in order', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final engine = _MutableEngine(
      _ListSource(List<double>.filled(10, 0.5)),
    );
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);
    final player = _RecordingPlayer();
    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    app_main.speakCompletedTurns(client, controller, player: player);
    _completeTurn(client, 'hello');
    await _settle();

    expect(player.plays, hasLength(1));
    expect(frames, hasLength(2));
    expect(frames.map((f) => f.seq), <int>[0, 1]);
    expect(frames.every((f) => f.actorId == 'pet'), isTrue);
    expect(
      frames.every((f) => (f.level - 0.5).abs() < 0.001),
      isTrue,
    );
  });

  test('empty PCM returns before feed/play and later turns still play',
      () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final engine = _MutableEngine(_ListSource(const <double>[]));
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);
    final player = _RecordingPlayer();
    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    app_main.speakCompletedTurns(client, controller, player: player);
    _completeTurn(client, 'silent');
    await _settle();

    expect(engine.synthCalls, 1);
    expect(player.plays, isEmpty);
    expect(frames, isEmpty);

    engine.source = _ListSource(const <double>[0.5]);
    _completeTurn(client, 'audible');
    await _settle();

    expect(engine.synthCalls, 2);
    expect(player.plays, hasLength(1));
    expect(frames, isNotEmpty);
  });

  test('abort during PCM collection breaks the loop and skips playback',
      () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final source = _GatedSource();
    addTearDown(source.close);
    final engine = _MutableEngine(source);
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);
    final player = _RecordingPlayer();
    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    app_main.speakCompletedTurns(client, controller, player: player);
    _completeTurn(client, 'hello');
    await source.listened.future.timeout(const Duration(seconds: 2));

    _cancelTurn(client);
    await _settle();
    source.add(0.9);
    await _settle();

    expect(source.cancelled, isTrue);
    expect(player.plays, isEmpty);
    expect(player.stopCalls, 1);
    expect(frames, isEmpty);
  });

  test('abort during feed returns before playback', () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final engine = _MutableEngine(
      _ListSource(List<double>.filled(10, 0.5)),
    );
    final controller = _GatedFeedController(engine: engine);
    addTearDown(controller.dispose);
    final player = _RecordingPlayer();

    app_main.speakCompletedTurns(client, controller, player: player);
    _completeTurn(client, 'hello');
    await controller.feedStarted.future.timeout(const Duration(seconds: 2));

    _cancelTurn(client);
    controller.feedGate.complete();
    await _settle();

    expect(player.plays, isEmpty);
    expect(player.stopCalls, 1);
  });

  test('synthesis failure is reported via onError debugPrint, nothing played',
      () async {
    final messages = <String>[];
    final original = debugPrint;
    debugPrint = ((String? message, {int? wrapWidth}) {
      messages.add(message ?? '');
    });
    addTearDown(() => debugPrint = original);

    final client = FakeChatClient();
    addTearDown(client.dispose);
    final engine = _MutableEngine(_ListSource(const <double>[]))
      ..errorToThrow = StateError('boom-synth');
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);
    final player = _RecordingPlayer();
    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    app_main.speakCompletedTurns(client, controller, player: player);
    _completeTurn(client, 'hello');
    await _settle();

    expect(engine.synthCalls, 1);
    expect(player.plays, isEmpty);
    expect(frames, isEmpty);
    expect(
      messages.any(
        (m) => m.contains('speech failed for intent-') &&
            m.contains('boom-synth'),
      ),
      isTrue,
    );
  });

  test('without a player the bridge speaks through the controller tap',
      () async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final engine = _MutableEngine(
      _ListSource(List<double>.filled(10, 0.5)),
    );
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);
    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    app_main.speakCompletedTurns(client, controller);
    _completeTurn(client, 'hello');
    await _settle();

    expect(engine.lastText, 'hello');
    expect(frames, hasLength(2));
  });

  test('connection wait completes from the snapshot flipped after listen',
      () async {
    final client = _RaceClient();
    addTearDown(client.dispose);
    client.settingsToLoad = _speechSettings('nyan');

    UstOptions? applied;
    await app_main.loadUstOptionsOnce(client, (options) => applied = options);
    await _settle();

    expect(applied?.tildeReplacement, 'nyan');
    expect(client.settingsLoads, 1);
    expect(client.subscriptions, 0);
  });
}
