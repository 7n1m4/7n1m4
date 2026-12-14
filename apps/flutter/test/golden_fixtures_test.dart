// SPDX-License-Identifier: GPL-3.0-or-later

// Conformance test: Dart codec leg of the three-job wire-fixture
// conformance CI (airi-wxp.2.8).
//
// Reads golden JSON fixtures from
//   crates/anima-channel/fixtures/golden/
// and verifies the Dart wire codecs (ServerFrame, GatewayEventFrame,
// CoreStatus, RpcError) parse them without throwing and extract the
// expected envelope fields.
//
// Event topics are decoded into the typed `EventTopic` enum; payloads remain
// plain maps interpreted by callers. This test checks the envelope-level
// contract: typed topic + preserved wire string, data object, id passthrough.

import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

/// Path to the Rust golden fixtures directory.
final String _fixturesDir = () {
  // Works when tests are run from the repo root.
  final fromRepoRoot = Directory('crates/anima-channel/fixtures/golden');
  if (fromRepoRoot.existsSync()) return fromRepoRoot.path;
  // Works when tests are run from apps/flutter (flutter test default cwd).
  final fromApp = Directory('../../crates/anima-channel/fixtures/golden');
  if (fromApp.existsSync()) return fromApp.path;
  // Fallback for IDE runners.
  final fromScript = Directory('../crates/anima-channel/fixtures/golden');
  if (fromScript.existsSync()) return fromScript.path;
  fail('golden fixtures directory not found');
}();

String _loadFixture(String name) {
  final file = File('$_fixturesDir/$name.json');
  if (!file.existsSync()) {
    fail('fixture not found: ${file.path}');
  }
  return file.readAsStringSync();
}

void main() {
  group('golden fixture conformance (Dart)', () {
    // ----------------------------------------------------------------
    // Event frames: all event.* fixtures must parse as ServerFrame
    // with kind == event and correct envelope fields.
    // ----------------------------------------------------------------

    final eventFixtures = <String, String>{
      'event.lip_sync_rms.silence': 'lip_sync.rms',
      'event.lip_sync_rms.basic': 'lip_sync.rms',
      'event.lip_sync_rms.peak': 'lip_sync.rms',
      'event.emotion_tag.emotion': 'emotion.tag',
      'event.emotion_tag.motion_no_duration': 'emotion.tag',
      'event.emotion_tag.vfx': 'emotion.tag',
      'event.emotion_tag.with_session': 'emotion.tag',
      'event.token_delta.partial': 'token.delta',
      'event.token_delta.final': 'token.delta',
      'event.presence_changed.online': 'presence.changed',
      'event.presence_changed.offline': 'presence.changed',
      'event.status_changed.healthy': 'status.changed',
      'event.status_changed.unhealthy': 'status.changed',
      'event.settings_changed.captions': 'settings.changed',
      'event.acp_event.permission': 'acp.event',
      'event.acp_event.update': 'acp.event',
    };

    eventFixtures.forEach((fixtureName, expectedTopic) {
      test(
        '$fixtureName parses as event frame with topic "$expectedTopic"',
        () {
          final text = _loadFixture(fixtureName);
          final frame = ServerFrame.parse(text);

          expect(
            frame.kind,
            ServerFrameKind.event,
            reason: '$fixtureName should parse as event',
          );
          expect(frame.event, isNotNull);
          expect(frame.event!.topic, EventTopic.fromWire(expectedTopic));
          expect(frame.event!.rawTopic, expectedTopic);
          expect(frame.event!.data, isA<Map<String, dynamic>>());
          expect(frame.event!.data, isNotEmpty);
          // No correlation id in these fixtures.
          expect(frame.event!.id, isNull);
        },
      );
    });

    // ----------------------------------------------------------------
    // Event payload field-level checks (envelope data object)
    // ----------------------------------------------------------------

    test('lip_sync_rms.basic data has required fields', () {
      final frame = ServerFrame.parse(_loadFixture('event.lip_sync_rms.basic'));
      final data = frame.event!.data;
      expect(data['actor_id'], 'character-7');
      // Fixtures serialize f32; compare with float tolerance.
      expect(data['level'], closeTo(0.42, 1e-6));
      expect(data['seq'], 1024);
      expect(data['ts_ms'], 1700000000123);
    });

    test('emotion_tag.emotion data has all fields', () {
      final frame = ServerFrame.parse(
        _loadFixture('event.emotion_tag.emotion'),
      );
      final data = frame.event!.data;
      expect(data['actor_id'], 'character-7');
      expect(data['tag'], 'happy');
      expect(data['kind'], 'emotion');
      expect(data['intensity'], closeTo(0.8, 1e-6));
      expect(data['duration_ms'], 3000);
      expect(data['seq'], 42);
    });

    test('emotion_tag.with_session carries session_id', () {
      final frame = ServerFrame.parse(
        _loadFixture('event.emotion_tag.with_session'),
      );
      final data = frame.event!.data;
      expect(data['session_id'], 'sess-abc');
      expect(data['tag'], 'curious');
    });

    test('emotion_tag.motion_no_duration omits duration_ms', () {
      final frame = ServerFrame.parse(
        _loadFixture('event.emotion_tag.motion_no_duration'),
      );
      final data = frame.event!.data;
      expect(data.containsKey('duration_ms'), isFalse);
      expect(data['kind'], 'motion');
    });

    test('token_delta.final has final=true', () {
      final frame = ServerFrame.parse(_loadFixture('event.token_delta.final'));
      final data = frame.event!.data;
      expect(data['session_id'], 'sess-abc');
      expect(data['message_id'], 'msg-1');
      expect(data['delta'], ' world');
      expect(data['index'], 1);
      expect(data['final'], isTrue);
      expect(data['reason'], 'complete');
    });

    test('token_delta.partial has no terminal reason', () {
      final frame = ServerFrame.parse(
        _loadFixture('event.token_delta.partial'),
      );
      final data = frame.event!.data;
      expect(data['final'], isFalse);
      expect(data.containsKey('reason'), isFalse);
    });

    test('acp_event.permission decodes via parseEventPayload', () {
      final frame = ServerFrame.parse(
        _loadFixture('event.acp_event.permission'),
      );
      expect(frame.event!.topic, EventTopic.acpEvent);
      expect(frame.event!.rawTopic, 'acp.event');
      final payload = parseEventPayload(frame.event!);
      expect(payload, isA<AcpEventData>());
      final data = payload! as AcpEventData;
      expect(data.kind, 'permission');
      expect(data.sessionId, 'sess-abc');
      expect(data.requestId, '9001');
      expect(data.options!.single['optionId'], 'allow-1');
      expect(data.updateKind, isNull);
      expect(data.text, isNull);
    });

    test('acp_event.update decodes via parseEventPayload', () {
      final frame = ServerFrame.parse(_loadFixture('event.acp_event.update'));
      expect(frame.event!.topic, EventTopic.acpEvent);
      final data = parseEventPayload(frame.event!)! as AcpEventData;
      expect(data.kind, 'update');
      expect(data.sessionId, 'sess-abc');
      expect(data.updateKind, 'agent_message_chunk');
      expect(data.text, 'hi');
      expect(data.requestId, isNull);
      expect(data.options, isNull);
    });

    test('status_changed.healthy has camelCase fields', () {
      final frame = ServerFrame.parse(
        _loadFixture('event.status_changed.healthy'),
      );
      final data = frame.event!.data;
      expect(data['core_available'], isTrue);
      expect(data['store_available'], isTrue);
      expect(data['store_health'], 'ok');
      expect(data['seq'], 100);
    });

    // ----------------------------------------------------------------
    // Non-event DTO fixtures: parse with the matching Dart type
    // ----------------------------------------------------------------

    test('core_status.reply parses into CoreStatus', () {
      final text = _loadFixture('core_status.reply');
      final json = jsonDecode(text) as Map<String, dynamic>;
      final status = CoreStatus.fromJson(json);

      expect(status.app, 'anima-daemon');
      expect(status.version, '0.1.0');
      expect(status.coreAvailable, isTrue);
      expect(status.storeAvailable, isTrue);
      expect(status.storeHealth, 'ok');
      expect(status.protocol, 'airi-channel/1');
      expect(status.sessionCount, 10);
      expect(status.messageCount, 42);
      expect(status.isHealthy, isTrue);
    });

    test('rpc.error.invalid_token parses into RpcError', () {
      final text = _loadFixture('rpc.error.invalid_token');
      final json = jsonDecode(text) as Map<String, dynamic>;
      final error = RpcError.fromJson(json);

      expect(error.code, 'invalid_token');
      expect(error.message, 'invalid token');
    });

    test('chat.cancel.request locks camelCase ids', () {
      final text = _loadFixture('chat.cancel.request');
      final json = jsonDecode(text) as Map<String, dynamic>;
      expect(json['sessionId'], 'sess-abc');
      expect(json['requestId'], 'r1');
      expect(json.containsKey('session_id'), isFalse);
      expect(json.containsKey('request_id'), isFalse);
    });

    test('heartbeat.pong parses as heartbeat frame', () {
      final text = _loadFixture('heartbeat.pong');
      // Heartbeat data is not wrapped in a ServerFrame — it's just the data
      // object. Validate it's valid JSON with expected fields.
      final json = jsonDecode(text) as Map<String, dynamic>;
      expect(json['kind'], 'pong');
      expect(json['message'], '💛');
      expect(json['at'], 1700000000000);
    });

    test('heartbeat.ping omits optional message and at', () {
      final text = _loadFixture('heartbeat.ping');
      final json = jsonDecode(text) as Map<String, dynamic>;
      expect(json['kind'], 'ping');
      expect(json.containsKey('message'), isFalse);
      expect(json.containsKey('at'), isFalse);
    });

    // ----------------------------------------------------------------
    // All fixtures are valid JSON
    // ----------------------------------------------------------------

    test('all golden fixtures are valid JSON objects', () {
      final dir = Directory(_fixturesDir);
      final files = dir
          .listSync()
          .whereType<File>()
          .where((f) => f.path.endsWith('.json'))
          .toList();
      expect(files, isNotEmpty, reason: 'no golden fixtures found');
      for (final file in files) {
        final text = file.readAsStringSync();
        final decoded = jsonDecode(text);
        expect(
          decoded,
          isA<Map<String, dynamic>>(),
          reason: '${file.path} is not a JSON object',
        );
      }
    });
  });
}
