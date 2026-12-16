// SPDX-License-Identifier: MIT
//
// W224 protocol.dart TDD: ServerFrame.parse for authenticated/pong/heartbeat
// frame kinds (272/274/276) and the type guards in PresenceChangedData (132),
// AcpEventData (176-177) and StatusChangedData (227). Asserts exact kinds,
// preserved raw maps and null returns for malformed payloads.

import 'dart:convert';

import 'package:anima_control/daemon_client/protocol.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('ServerFrame.parse frame kinds', () {
    test('module:authenticated -> authenticated with raw preserved', () {
      final frame = ServerFrame.parse(jsonEncode(<String, dynamic>{
        'type': 'module:authenticated',
        'data': <String, dynamic>{'authenticated': true},
      }));

      expect(frame.kind, ServerFrameKind.authenticated);
      expect(frame.raw, <String, dynamic>{
        'type': 'module:authenticated',
        'data': <String, dynamic>{'authenticated': true},
      });
      expect(frame.reply, isNull);
      expect(frame.error, isNull);
      expect(frame.event, isNull);
      expect(frame.parseError, isNull);
    });

    test('pong -> pong with raw preserved', () {
      final frame = ServerFrame.parse(jsonEncode(<String, dynamic>{
        'type': 'pong',
        'seq': 42,
      }));

      expect(frame.kind, ServerFrameKind.pong);
      expect(frame.raw, <String, dynamic>{'type': 'pong', 'seq': 42});
      expect(frame.reply, isNull);
      expect(frame.error, isNull);
      expect(frame.event, isNull);
      expect(frame.parseError, isNull);
    });

    test('transport:connection:heartbeat -> heartbeat with raw preserved', () {
      final frame = ServerFrame.parse(jsonEncode(<String, dynamic>{
        'type': 'transport:connection:heartbeat',
        'ts_ms': 123456,
      }));

      expect(frame.kind, ServerFrameKind.heartbeat);
      expect(frame.raw, <String, dynamic>{
        'type': 'transport:connection:heartbeat',
        'ts_ms': 123456,
      });
      expect(frame.reply, isNull);
      expect(frame.error, isNull);
      expect(frame.event, isNull);
      expect(frame.parseError, isNull);
    });

    test('auth -> authOk with raw preserved (contrast)', () {
      final frame = ServerFrame.parse(jsonEncode(<String, dynamic>{
        'type': 'auth',
        'ok': true,
      }));

      expect(frame.kind, ServerFrameKind.authOk);
      expect(frame.raw, <String, dynamic>{'type': 'auth', 'ok': true});
      expect(frame.parseError, isNull);
    });

    test('unknown type -> unknown with exact parseError and raw preserved', () {
      final frame = ServerFrame.parse(jsonEncode(<String, dynamic>{
        'type': 'something:newer',
        'payload': 7,
      }));

      expect(frame.kind, ServerFrameKind.unknown);
      expect(frame.parseError, 'unknown frame type: something:newer');
      expect(frame.raw, <String, dynamic>{
        'type': 'something:newer',
        'payload': 7,
      });
    });

    test('missing type -> unknown with parseError naming null', () {
      final frame = ServerFrame.parse(jsonEncode(<String, dynamic>{
        'data': 'no type here',
      }));

      expect(frame.kind, ServerFrameKind.unknown);
      expect(frame.parseError, 'unknown frame type: null');
      expect(frame.raw, <String, dynamic>{'data': 'no type here'});
    });

    test('invalid JSON -> unknown with invalid JSON parseError and empty raw', () {
      final frame = ServerFrame.parse('not json at all {{{');

      expect(frame.kind, ServerFrameKind.unknown);
      expect(frame.raw, isEmpty);
      expect(frame.parseError, startsWith('invalid JSON:'));
    });

    test('non-object JSON -> unknown with not-an-object parseError', () {
      final frame = ServerFrame.parse(jsonEncode(<int>[1, 2, 3]));

      expect(frame.kind, ServerFrameKind.unknown);
      expect(frame.raw, isEmpty);
      expect(frame.parseError, 'frame is not a JSON object');
    });
  });

  group('PresenceChangedData.fromJson seq/tsMs guard (line 132)', () {
    test('valid payload parses exact fields', () {
      final data = PresenceChangedData.fromJson(<String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'seq': 7,
        'ts_ms': 999,
      });

      expect(data, isNotNull);
      expect(data!.subject, 'daemon');
      expect(data.state, 'awake');
      expect(data.seq, 7);
      expect(data.tsMs, 999);
    });

    test('non-int seq returns null', () {
      final data = PresenceChangedData.fromJson(<String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'seq': '7',
        'ts_ms': 999,
      });

      expect(data, isNull);
    });

    test('non-int ts_ms returns null', () {
      final data = PresenceChangedData.fromJson(<String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'seq': 7,
        'ts_ms': 99.5,
      });

      expect(data, isNull);
    });

    test('missing seq returns null', () {
      final data = PresenceChangedData.fromJson(<String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'ts_ms': 999,
      });

      expect(data, isNull);
    });

    test('missing ts_ms returns null', () {
      final data = PresenceChangedData.fromJson(<String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'seq': 7,
      });

      expect(data, isNull);
    });

    test('null seq and ts_ms return null', () {
      final data = PresenceChangedData.fromJson(<String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'seq': null,
        'ts_ms': null,
      });

      expect(data, isNull);
    });
  });

  group('AcpEventData.fromJson kind/sessionId and seq/tsMs guards (176-177)', () {
    Map<String, dynamic> basePayload() => <String, dynamic>{
          'kind': 'permission',
          'sessionId': 'sess-1',
          'seq': 11,
          'ts_ms': 2222,
        };

    test('valid permission payload parses exact fields', () {
      final data = AcpEventData.fromJson(basePayload());

      expect(data, isNotNull);
      expect(data!.kind, 'permission');
      expect(data.sessionId, 'sess-1');
      expect(data.seq, 11);
      expect(data.tsMs, 2222);
      expect(data.requestId, isNull);
      expect(data.updateKind, isNull);
      expect(data.text, isNull);
      expect(data.options, isNull);
    });

    test('non-String kind returns null', () {
      final payload = basePayload()..['kind'] = 42;

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('non-String sessionId returns null', () {
      final payload = basePayload()..['sessionId'] = 42;

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('missing kind returns null', () {
      final payload = basePayload()..remove('kind');

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('missing sessionId returns null', () {
      final payload = basePayload()..remove('sessionId');

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('non-int seq returns null', () {
      final payload = basePayload()..['seq'] = '11';

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('non-int ts_ms returns null', () {
      final payload = basePayload()..['ts_ms'] = 22.5;

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('missing seq returns null', () {
      final payload = basePayload()..remove('seq');

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('missing ts_ms returns null', () {
      final payload = basePayload()..remove('ts_ms');

      expect(AcpEventData.fromJson(payload), isNull);
    });

    test('valid update payload preserves optional fields', () {
      final data = AcpEventData.fromJson(<String, dynamic>{
        'kind': 'update',
        'sessionId': 'sess-2',
        'seq': 3,
        'ts_ms': 4000,
        'requestId': 'req-9',
        'updateKind': 'message',
        'text': 'hello',
        'options': <dynamic>[
          <String, dynamic>{'id': 'allow'},
          'not-a-map',
          <String, dynamic>{'id': 'deny'},
        ],
      });

      expect(data, isNotNull);
      expect(data!.kind, 'update');
      expect(data.sessionId, 'sess-2');
      expect(data.requestId, 'req-9');
      expect(data.updateKind, 'message');
      expect(data.text, 'hello');
      expect(data.options, <Map<String, dynamic>>[
        <String, dynamic>{'id': 'allow'},
        <String, dynamic>{'id': 'deny'},
      ]);
    });

    test('wrong-typed optional fields are dropped to null, not fabricated', () {
      final data = AcpEventData.fromJson(<String, dynamic>{
        ...basePayload(),
        'requestId': 123,
        'updateKind': true,
        'text': 456,
        'options': 'not-a-list',
      });

      expect(data, isNotNull);
      expect(data!.requestId, isNull);
      expect(data.updateKind, isNull);
      expect(data.text, isNull);
      expect(data.options, isNull);
    });
  });

  group('StatusChangedData.fromJson storeHealth guard (line 227)', () {
    test('valid payload parses exact fields', () {
      final data = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': false,
        'store_health': 'degraded',
        'seq': 5,
        'ts_ms': 777,
      });

      expect(data, isNotNull);
      expect(data!.coreAvailable, isTrue);
      expect(data.storeAvailable, isFalse);
      expect(data.storeHealth, 'degraded');
      expect(data.seq, 5);
      expect(data.tsMs, 777);
    });

    test('non-String store_health returns null', () {
      final data = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 42,
        'seq': 5,
        'ts_ms': 777,
      });

      expect(data, isNull);
    });

    test('missing store_health returns null', () {
      final data = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': true,
        'seq': 5,
        'ts_ms': 777,
      });

      expect(data, isNull);
    });

    test('null store_health returns null', () {
      final data = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': null,
        'seq': 5,
        'ts_ms': 777,
      });

      expect(data, isNull);
    });

    test('bool store_health returns null', () {
      final data = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': true,
        'seq': 5,
        'ts_ms': 777,
      });

      expect(data, isNull);
    });

    test('non-int seq returns null', () {
      final data = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': '5',
        'ts_ms': 777,
      });

      expect(data, isNull);
    });

    test('non-int ts_ms returns null', () {
      final data = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 5,
        'ts_ms': '777',
      });

      expect(data, isNull);
    });
  });

  group('parseEventPayload dispatch respects the guards', () {
    test('presence.changed with non-int seq yields null', () {
      final frame = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'presence.changed',
        'data': <String, dynamic>{
          'subject': 'daemon',
          'state': 'awake',
          'seq': '7',
          'ts_ms': 999,
        },
      });

      expect(frame.topic, EventTopic.presenceChanged);
      expect(parseEventPayload(frame), isNull);
    });

    test('presence.changed with valid payload yields PresenceChangedData', () {
      final frame = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'presence.changed',
        'data': <String, dynamic>{
          'subject': 'daemon',
          'state': 'sleeping',
          'seq': 8,
          'ts_ms': 1000,
        },
      });

      final parsed = parseEventPayload(frame);
      expect(parsed, isA<PresenceChangedData>());
      expect((parsed! as PresenceChangedData).seq, 8);
      expect((parsed as PresenceChangedData).tsMs, 1000);
    });

    test('status.changed with non-String store_health yields null', () {
      final frame = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'status.changed',
        'data': <String, dynamic>{
          'core_available': true,
          'store_available': true,
          'store_health': 42,
          'seq': 5,
          'ts_ms': 777,
        },
      });

      expect(frame.topic, EventTopic.statusChanged);
      expect(parseEventPayload(frame), isNull);
    });

    test('acp.event with non-String sessionId yields null', () {
      final frame = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'acp.event',
        'data': <String, dynamic>{
          'kind': 'permission',
          'sessionId': 99,
          'seq': 1,
          'ts_ms': 2,
        },
      });

      expect(frame.topic, EventTopic.acpEvent);
      expect(parseEventPayload(frame), isNull);
    });
  });
}
