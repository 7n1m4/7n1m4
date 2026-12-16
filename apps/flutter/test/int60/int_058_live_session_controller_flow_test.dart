// SPDX-License-Identifier: MIT
//
// Deterministic integration tests for [LiveSessionRelayClient] +
// [LiveSessionController] wired to [MockDaemonServer] through a real
// [DaemonClient] (no socket, no daemon).
//
// Covers connect/setup, sending text/audio payloads, receiving streamed
// transcripts/audio events, unavailable/error handling, and idempotent
// close/dispose.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/features/speech/live_session_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

/// [PcmPlayer] that records enqueued chunks without touching real audio.
class _RecordingPlayer extends PcmPlayer {
  _RecordingPlayer() : super(queuedPlay: (_) async {});

  final List<({Uint8List bytes, int sampleRate})> enqueued =
      <({Uint8List bytes, int sampleRate})>[];
  int stopQueueCalls = 0;
  int clearQueueCalls = 0;

  @override
  void enqueue(Uint8List pcm16Bytes, {int sampleRate = 24000}) {
    enqueued.add((bytes: pcm16Bytes, sampleRate: sampleRate));
    super.enqueue(pcm16Bytes, sampleRate: sampleRate);
  }

  @override
  Future<void> stopQueue() async {
    stopQueueCalls++;
    await super.stopQueue();
  }

  @override
  void clearQueue() {
    clearQueueCalls++;
    super.clearQueue();
  }
}

/// Microphone double that the test drives by calling [emit].
class _FakeMic implements MicInput {
  final _controller = StreamController<MicChunk>.broadcast();
  bool started = false;
  bool stopped = false;

  @override
  Stream<MicChunk> start() {
    started = true;
    return _controller.stream;
  }

  @override
  Future<void> stop() async {
    stopped = true;
  }

  void emit(Uint8List bytes) {
    _controller.add(MicChunk(
      pcm16Bytes: bytes,
      sampleRate: 16000,
      channels: 1,
    ));
  }

  Future<void> close() => _controller.close();
}

/// Last `live_session.send` wire message decoded, or null.
Map<String, dynamic>? lastSentMessage(MockDaemonServer server) {
  final sends =
      server.recordedCalls.where((c) => c.action == 'live_session.send').toList();
  if (sends.isEmpty) return null;
  final raw = sends.last.payload['message'];
  return raw is String ? jsonDecode(raw) as Map<String, dynamic> : null;
}

void main() {
  group('LiveSessionController + LiveSessionRelayClient (MockDaemonServer)', () {
    test(
      'connect setup reaches connected and records live_session.connect wire payload',
      () async {
        final connected = await createConnectedMockClient();
        final DaemonClient client = connected.client;
        final MockDaemonServer server = connected.server;
        final relay = LiveSessionRelayClient(client: client);
        final controller = LiveSessionController(
          client: relay,
          player: _RecordingPlayer(),
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          client.dispose();
        });

        expect(relay.state, LiveSessionState.idle);
        final result = await controller.start();
        expect(result, LiveSessionState.connected);
        expect(controller.state, LiveSessionState.connected);
        expect(relay.sessionId, isNotEmpty);

        final connects =
            server.recordedCalls.where((c) => c.action == 'live_session.connect');
        expect(connects.isNotEmpty, isTrue);
        expect(connects.last.payload['sessionId'], relay.sessionId);
        final setup = connects.last.payload['setup'];
        expect(setup, isNotNull);
        final setupMsg = (setup as Map<String, dynamic>)['setup'];
        expect(setupMsg, isNotNull);
        final genConfig =
            (setupMsg as Map<String, dynamic>)['generationConfig'];
        expect(genConfig, isNotNull);
        expect(genConfig['responseModalities'], <String>['AUDIO']);

        // Let the daemon's setupComplete frame flush.
        await _pump();
        await _pump();
      },
    );

    test(
      'sendText sends the text payload verbatim over live_session.send',
      () async {
        final connected = await createConnectedMockClient();
        final DaemonClient client = connected.client;
        final MockDaemonServer server = connected.server;
        final relay = LiveSessionRelayClient(client: client);
        final controller = LiveSessionController(
          client: relay,
          player: _RecordingPlayer(),
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          client.dispose();
        });

        await controller.start();
        await _pump();
        await _pump();

        expect(await controller.sendText('hello live'), isTrue);
        await _pump();
        await _pump();

        final sent = lastSentMessage(server);
        expect(sent, isNotNull);
        expect(sent, buildTextPayload('hello live'));
      },
    );

    test(
      'send audio payload via the relay is forwarded verbatim',
      () async {
        final connected = await createConnectedMockClient();
        final DaemonClient client = connected.client;
        final MockDaemonServer server = connected.server;
        final relay = LiveSessionRelayClient(client: client);
        addTearDown(() async {
          await relay.dispose();
          client.dispose();
        });

        await relay.connect(setup: buildLiveSetupMessage());
        await _pump();
        await _pump();

        final pcm = Uint8List.fromList(<int>[1, 0, 2, 0, 3, 0]);
        expect(await relay.send(jsonEncode(buildAudioPayload(pcm))), isTrue);
        await _pump();
        await _pump();

        final sent = lastSentMessage(server);
        expect(sent, isNotNull);
        expect(sent, buildAudioPayload(pcm));
        expect(relay.state, LiveSessionState.connected);
      },
    );

    test(
      'streamed frame delivers transcript lines and decoded PCM to controller and relay',
      () async {
        final connected = await createConnectedMockClient();
        final DaemonClient client = connected.client;
        final MockDaemonServer server = connected.server;
        final player = _RecordingPlayer();
        final relay = LiveSessionRelayClient(client: client);
        final controller = LiveSessionController(client: relay, player: player);
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          client.dispose();
        });

        await controller.start();
        await _pump();
        await _pump();
        final sessionId = relay.sessionId!;

        final lines = <LiveTranscriptLine>[];
        final sub = controller.transcripts.listen(lines.add);
        addTearDown(sub.cancel);

        final pcmChunks = <LivePcmChunk>[];
        final pcmSub = relay.pcmChunks.listen(pcmChunks.add);
        addTearDown(pcmSub.cancel);

        server.emitEvent(
          'live_session.frame',
          <String, dynamic>{
            'sessionId': sessionId,
            'message': jsonEncode(<String, dynamic>{
              'serverContent': <String, dynamic>{
                'inputTranscription': <String, dynamic>{'text': 'user words'},
                'outputTranscription': <String, dynamic>{'text': 'assistant words'},
                'turnComplete': true,
                'modelTurn': <String, dynamic>{
                  'parts': <dynamic>[
                    <String, dynamic>{
                      'inlineData': <String, dynamic>{
                        'mimeType': 'audio/pcm;rate=24000',
                        'data': base64Encode(Uint8List.fromList(<int>[5, 0, 6, 0])),
                      },
                    },
                  ],
                },
              },
            }),
            'seq': 1,
            'ts_ms': 1,
          },
        );
        await _pump();
        await _pump();

        expect(
          lines.map((l) => '${l.role}:${l.text}'),
          <String>['user:user words', 'assistant:assistant words'],
        );
        expect(player.enqueued.length, 1);
        expect(player.enqueued.single.sampleRate, 24000);
        expect(player.clearQueueCalls, 1);
        expect(pcmChunks.length, 1);
        expect(pcmChunks.single.sampleRate, 24000);
      },
    );

    test(
      'connect becomes unavailable when live actions are gated',
      () async {
        final connected = await createConnectedMockClient(allowActions: false);
        final DaemonClient client = connected.client;
        final MockDaemonServer server = connected.server;
        final relay = LiveSessionRelayClient(client: client);
        final controller = LiveSessionController(
          client: relay,
          player: _RecordingPlayer(),
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          client.dispose();
        });

        final result = await controller.start();
        expect(result, LiveSessionState.unavailable);
        expect(controller.state, LiveSessionState.unavailable);
        expect(controller.unavailableReason, isNotNull);
        expect(await controller.sendText('hi'), isFalse);

        // The gated connect was still attempted on the wire.
        expect(
          server.recordedCalls.any((c) => c.action == 'live_session.connect'),
          isTrue,
        );
      },
    );

    test(
      'stop sends audioStreamEnd before close and stops the mic',
      () async {
        final connected = await createConnectedMockClient();
        final DaemonClient client = connected.client;
        final MockDaemonServer server = connected.server;
        final mic = _FakeMic();
        final player = _RecordingPlayer();
        final relay = LiveSessionRelayClient(client: client);
        final controller = LiveSessionController(
          client: relay,
          mic: mic,
          player: player,
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          await mic.close();
          client.dispose();
        });

        await controller.start();
        await _pump();
        await _pump();
        expect(controller.state, LiveSessionState.connected);
        expect(mic.started, isTrue);
        expect(controller.micActive, isTrue);

        await controller.stop();
        expect(controller.state, LiveSessionState.closed);
        expect(relay.state, LiveSessionState.closed);
        expect(mic.stopped, isTrue);
        expect(controller.micActive, isFalse);

        // audioStreamEnd must precede close on the wire.
        final sends =
            server.recordedCalls.where((c) => c.action == 'live_session.send');
        final closes =
            server.recordedCalls.where((c) => c.action == 'live_session.close');
        expect(sends.isNotEmpty, isTrue);
        expect(closes.isNotEmpty, isTrue);
        expect(server.recordedCalls.indexOf(sends.last),
            lessThan(server.recordedCalls.indexOf(closes.last)));
        expect(
          jsonDecode((sends.last.payload['message'] as String)),
          buildAudioStreamEndPayload(),
        );
      },
    );

    test(
      'close and dispose are idempotent/terminal; send after close returns false',
      () async {
        final connected = await createConnectedMockClient();
        final DaemonClient client = connected.client;
        final relay = LiveSessionRelayClient(client: client);
        final controller = LiveSessionController(
          client: relay,
          player: _RecordingPlayer(),
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          client.dispose();
        });

        await controller.start();
        await _pump();
        await _pump();

        await controller.stop();
        expect(controller.state, LiveSessionState.closed);
        expect(relay.state, LiveSessionState.closed);

        // Second stop is a no-op and never throws.
        await controller.stop();
        expect(controller.state, LiveSessionState.closed);
        // Send after close returns false without throwing.
        expect(await controller.sendText('late'), isFalse);

        // close is idempotent.
        await relay.close();
        await relay.close();
        expect(relay.state, LiveSessionState.closed);

        // dispose is terminal.
        await controller.dispose();
        await relay.dispose();
        expect(relay.state, LiveSessionState.closed);
      },
    );

    test(
      'mic chunks are forwarded while connected and dropped after close',
      () async {
        final connected = await createConnectedMockClient();
        final DaemonClient client = connected.client;
        final MockDaemonServer server = connected.server;
        final mic = _FakeMic();
        final player = _RecordingPlayer();
        final relay = LiveSessionRelayClient(client: client);
        final controller = LiveSessionController(
          client: relay,
          mic: mic,
          player: player,
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          await mic.close();
          client.dispose();
        });

        await controller.start();
        await _pump();
        await _pump();
        expect(controller.micActive, isTrue);

        final pcm = Uint8List.fromList(<int>[9, 0]);
        mic.emit(pcm);
        await _pump();
        await _pump();

        expect(lastSentMessage(server), buildAudioPayload(pcm));

        await controller.stop();
        expect(controller.micActive, isFalse);

        // Stop sends audioStreamEnd before close (stream-end is the last send).
        final stopSends =
            server.recordedCalls.where((c) => c.action == 'live_session.send');
        expect(stopSends.isNotEmpty, isTrue);
        expect(
          jsonDecode((stopSends.last.payload['message'] as String)),
          buildAudioStreamEndPayload(),
        );

        // Chunks emitted after close are dropped, never sent.
        mic.emit(Uint8List.fromList(<int>[1, 2]));
        await _pump();
        await _pump();
        expect(
          jsonDecode((stopSends.last.payload['message'] as String)),
          buildAudioStreamEndPayload(),
        );
      },
    );
  });
}
