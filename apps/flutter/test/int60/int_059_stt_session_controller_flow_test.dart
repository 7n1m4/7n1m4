// SPDX-License-Identifier: MIT
//
// int60: deterministic integration tests for SttSessionClient + SttSessionController
// wired to MockDaemonServer. Covers start session, feeding PCM audio frames,
// receiving partial/final transcripts, stop/cancel cleanup, RPC error recovery,
// and clean dispose. No socket, no audio hardware.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pump([int times = 1]) async {
  for (var i = 0; i < times; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

/// MicInput whose chunks are injected by the test (no real capture).
class _ProbeMic implements MicInput {
  final StreamController<MicChunk> _chunks =
      StreamController<MicChunk>.broadcast();

  void feed(Uint8List pcm) {
    _chunks.add(MicChunk(pcm16Bytes: pcm, sampleRate: 16000, channels: 1));
  }

  @override
  Stream<MicChunk> start() => _chunks.stream;

  @override
  Future<void> stop() async {}
}

Future<({
  DaemonClient client,
  MockDaemonServer server,
  SttSessionClient stt,
  SttSessionController controller,
  _ProbeMic mic,
})> _buildRig() async {
  final env = await createConnectedMockClient();
  final stt = SttSessionClient(client: env.client);
  final mic = _ProbeMic();
  final controller = SttSessionController(
    client: stt,
    mic: mic,
    vadGate: VadGate.disabled(),
  );
  return (
    client: env.client,
    server: env.server,
    stt: stt,
    controller: controller,
    mic: mic,
  );
}

void main() {
  group('SttSessionController flow over MockDaemonServer', () {
    test('connect opens a daemon session and resolves sessionId + provider/model', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);
      addTearDown(rig.stt.dispose);

      final frames = <SttSessionFrame>[];
      addTearDown(rig.stt.frames.listen(frames.add).cancel);

      final state = await rig.stt.connect(
        providerId: 'deepgram',
        model: 'nova-2',
        language: 'en',
      );
      await _pump(3);

      expect(state, SttSessionState.connected);
      expect(rig.stt.state, SttSessionState.connected);
      expect(rig.stt.sessionId, isNotEmpty);
      expect(rig.stt.providerId, 'deepgram');
      expect(rig.stt.model, 'nova-2');
      // The mock daemon pushes an interim frame right after connect.
      expect(
        frames.any((f) => f.isInterim && f.text == 'listening...'),
        isTrue,
      );
    });

    test('feeding PCM audio frames yields a final transcript', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);
      addTearDown(rig.stt.dispose);

      final frames = <SttSessionFrame>[];
      addTearDown(rig.stt.frames.listen(frames.add).cancel);

      await rig.stt.connect();
      await _pump(3);

      final pcm = Uint8List.fromList(<int>[0, 1, 2, 3, 4, 5, 6, 7]);
      final ok = await rig.stt.sendChunk(pcm);
      await _pump(3);

      expect(ok, isTrue);
      expect(
        frames.any((f) => f.isFinal && f.text == 'hello mock stt'),
        isTrue,
      );

      await rig.stt.close();
    });

    test('controller start accumulates interim+final transcripts, stop closes', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);
      addTearDown(rig.stt.dispose);
      addTearDown(rig.controller.dispose);

      final transcripts = <SttTranscriptLine>[];
      final states = <SttSessionState>[];
      addTearDown(rig.controller.transcripts.listen(transcripts.add).cancel);
      addTearDown(rig.controller.stateStream.listen(states.add).cancel);

      final state = await rig.controller.start();
      await _pump(3);

      expect(state, SttSessionState.connected);
      expect(rig.controller.state, SttSessionState.connected);
      expect(rig.controller.interimText, 'listening...');
      expect(
        transcripts.any((t) => t.kind == SttTranscriptKind.interim),
        isTrue,
      );

      // Feed a PCM chunk through the mic; the controller forwards it and the
      // mock daemon replies with a final transcript.
      rig.mic.feed(Uint8List.fromList(<int>[0, 1, 2, 3]));
      await _pump(5);

      expect(
        transcripts.any(
          (t) => t.kind == SttTranscriptKind.finalLine &&
              t.text == 'hello mock stt',
        ),
        isTrue,
      );

      await rig.controller.stop();
      await _pump(3);

      expect(rig.controller.state, SttSessionState.closed);
      expect(states.last, SttSessionState.closed);
    });

    test('stop closes the session and clears the session id', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);
      addTearDown(rig.stt.dispose);

      await rig.stt.connect();
      await _pump(2);
      expect(rig.stt.sessionId, isNotEmpty);

      await rig.stt.close();
      await _pump(3);

      expect(rig.stt.state, SttSessionState.closed);
      expect(rig.stt.sessionId, isNull);
      expect(
        rig.server.recordedCalls.any((c) => c.action == 'stt_session.close'),
        isTrue,
      );
    });

    test('connect RPC error transitions to unavailable and recovers', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);
      addTearDown(rig.stt.dispose);

      // First connect fails: the daemon rejects the RPC.
      rig.server.failNext(
        'stt_session.connect',
        'rpc_handler_error',
        'deepgram key missing',
      );
      final state = await rig.stt.connect();
      await _pump(2);

      expect(state, SttSessionState.unavailable);
      expect(rig.stt.state, SttSessionState.unavailable);
      expect(rig.stt.unavailableReason, isNotEmpty);
      expect(rig.stt.sessionId, isNull);

      // Recover: no more failure queued, a fresh connect succeeds.
      final recovered = await rig.stt.connect();
      await _pump(3);

      expect(recovered, SttSessionState.connected);
      expect(rig.stt.state, SttSessionState.connected);
      expect(rig.stt.sessionId, isNotEmpty);
    });

    test('send RPC error transitions to unavailable and sendChunk returns false', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);
      addTearDown(rig.stt.dispose);

      await rig.stt.connect();
      await _pump(2);
      expect(rig.stt.state, SttSessionState.connected);

      rig.server.failNext(
        'stt_session.send',
        'rpc_handler_error',
        'stt session not found',
      );
      final ok = await rig.stt.sendChunk(Uint8List.fromList(<int>[1, 2, 3]));
      await _pump(3);

      expect(ok, isFalse);
      expect(rig.stt.state, SttSessionState.unavailable);
      expect(rig.stt.unavailableReason, isNotEmpty);
    });

    test('send before connect returns false and records no send RPC', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);
      addTearDown(rig.stt.dispose);

      // stt client is idle: never connected.
      expect(rig.stt.state, SttSessionState.idle);

      final ok = await rig.stt.sendChunk(Uint8List.fromList(<int>[1, 2, 3]));
      await _pump(2);

      expect(ok, isFalse);
      expect(
        rig.server.recordedCalls.where((c) => c.action == 'stt_session.send'),
        isEmpty,
      );
    });

    test('dispose closes the session and both broadcast streams', () async {
      final rig = await _buildRig();
      addTearDown(rig.client.dispose);

      await rig.stt.connect();
      await _pump(2);
      expect(rig.stt.state, SttSessionState.connected);

      await rig.stt.dispose();
      await _pump(2);

      expect(rig.stt.state, SttSessionState.closed);
      expect(
        rig.server.recordedCalls.any((c) => c.action == 'stt_session.close'),
        isTrue,
      );

      // Both broadcast streams are terminal after dispose.
      expectLater(rig.stt.stateStream, emitsDone);
      expectLater(rig.stt.frames, emitsDone);
    });
  });
}
