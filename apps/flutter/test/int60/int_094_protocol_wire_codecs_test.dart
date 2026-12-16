// SPDX-License-Identifier: MIT

// Deterministic wire-codec tests for daemon_client/protocol.dart and
// daemon_client/rpc.dart: auth/ping frame encoding, EventTopic vocabulary,
// ServerFrame.parse total parsing, event payload data classes and their
// malformed-payload guards, parseEventPayload dispatch, RpcRequest toWire
// omission of null optionals, and RpcError/RpcReply/CoreStatus decode
// roundtrips and defaults.

import 'package:anima_control/daemon_client/protocol.dart';
import 'package:anima_control/daemon_client/rpc.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('frame encoding', () {
    test('encodeAuthFrame and encodeModuleAuthFrame emit their exact wire shapes', () {
      expect(encodeAuthFrame('abc-123'),
          equals('{"type":"auth","authToken":"abc-123"}'));
      expect(
        encodeModuleAuthFrame('tok'),
        equals('{"type":"module:authenticate","data":{"token":"tok"}}'),
      );
    });
  });

  group('EventTopic wire vocabulary', () {
    test('fromWire maps every known topic and unknown absorbs the rest', () {
      expect(EventTopic.fromWire('lip_sync.rms'), EventTopic.lipSyncRms);
      expect(EventTopic.fromWire('emotion.tag'), EventTopic.emotionTag);
      expect(EventTopic.fromWire('token.delta'), EventTopic.tokenDelta);
      expect(EventTopic.fromWire('presence.changed'), EventTopic.presenceChanged);
      expect(EventTopic.fromWire('status.changed'), EventTopic.statusChanged);
      expect(EventTopic.fromWire('settings.changed'), EventTopic.settingsChanged);
      expect(EventTopic.fromWire('live_session.frame'), EventTopic.liveSessionFrame);
      expect(EventTopic.fromWire('stt_session.frame'), EventTopic.sttSessionFrame);
      expect(EventTopic.fromWire('acp.event'), EventTopic.acpEvent);
      expect(EventTopic.fromWire('future.topic.v2'), EventTopic.unknown);
      expect(EventTopic.unknown.wireName, isEmpty);
    });
  });

  group('ServerFrame.parse is total', () {
    test('known kinds decode with raw preserved and typed fields', () {
      final auth = ServerFrame.parse('{"type":"auth","ok":true}');
      expect(auth.kind, ServerFrameKind.authOk);
      expect(auth.raw, equals(<String, dynamic>{'type': 'auth', 'ok': true}));
      expect(auth.parseError, isNull);

      final pong = ServerFrame.parse('{"type":"pong"}');
      expect(pong.kind, ServerFrameKind.pong);
      expect(pong.raw, equals(<String, dynamic>{'type': 'pong'}));

      final rpc = ServerFrame.parse(
        '{"type":"rpc","action":"core.status","ok":true,"data":{"app":"x"},"id":"7"}',
      );
      expect(rpc.kind, ServerFrameKind.rpc);
      expect(rpc.reply, isNotNull);
      expect(rpc.reply!.action, 'core.status');
      expect(rpc.reply!.ok, isTrue);
      expect(rpc.reply!.data, equals(<String, dynamic>{'app': 'x'}));
      expect(rpc.reply!.id, '7');
      expect(rpc.parseError, isNull);

      final error = ServerFrame.parse(
        '{"type":"error","error":{"code":"bad.auth","message":"token rejected"}}',
      );
      expect(error.kind, ServerFrameKind.error);
      expect(error.error, isNotNull);
      expect(error.error!.code, 'bad.auth');
      expect(error.error!.message, 'token rejected');

      final event = ServerFrame.parse(
        '{"type":"event","topic":"token.delta","data":{"delta":"hi"},"id":"3"}',
      );
      expect(event.kind, ServerFrameKind.event);
      expect(event.event, isNotNull);
      expect(event.event!.topic, EventTopic.tokenDelta);
      expect(event.event!.rawTopic, 'token.delta');
      expect(event.event!.data, equals(<String, dynamic>{'delta': 'hi'}));
      expect(event.event!.id, '3');
    });

    test('unknown type -> unknown with exact parseError and raw preserved', () {
      final frame = ServerFrame.parse('{"type":"weird","x":1}');
      expect(frame.kind, ServerFrameKind.unknown);
      expect(frame.parseError, equals('unknown frame type: weird'));
      expect(frame.raw, equals(<String, dynamic>{'type': 'weird', 'x': 1}));
    });

    test('invalid JSON and non-object JSON -> unknown with parseError, empty raw', () {
      final badJson = ServerFrame.parse('not json {');
      expect(badJson.kind, ServerFrameKind.unknown);
      expect(badJson.parseError, startsWith('invalid JSON:'));
      expect(badJson.raw, isEmpty);

      final nonObject = ServerFrame.parse('[1,2,3]');
      expect(nonObject.kind, ServerFrameKind.unknown);
      expect(nonObject.parseError, equals('frame is not a JSON object'));
      expect(nonObject.raw, isEmpty);
    });
  });

  group('GatewayEventFrame.fromJson', () {
    test('roundtrips topic/rawTopic/data/id; malformed topic -> unknown; non-map data -> {}', () {
      final frame = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'token.delta',
        'data': <String, dynamic>{'delta': 'hi'},
        'id': '3',
      });
      expect(frame.topic, EventTopic.tokenDelta);
      expect(frame.rawTopic, 'token.delta');
      expect(frame.data, equals(<String, dynamic>{'delta': 'hi'}));
      expect(frame.id, '3');

      final malformed = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'does.not.exist',
        'data': <String, dynamic>{},
      });
      expect(malformed.topic, EventTopic.unknown);
      expect(malformed.rawTopic, 'does.not.exist');

      final nonMapData = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'presence.changed',
        'data': [1, 2, 3],
      });
      expect(nonMapData.topic, EventTopic.presenceChanged);
      expect(nonMapData.data, isEmpty);
    });
  });

  group('event payload data classes and malformed-payload guards', () {
    test('PresenceChangedData valid roundtrip and null guards', () {
      final p = PresenceChangedData.fromJson(<String, dynamic>{
        'subject': 'daemon',
        'state': 'awake',
        'seq': 5,
        'ts_ms': 1_000,
      });
      expect(p, isNotNull);
      expect(p!.subject, 'daemon');
      expect(p.state, 'awake');
      expect(p.seq, 5);
      expect(p.tsMs, 1_000);

      expect(PresenceChangedData.fromJson(<String, dynamic>{}), isNull);
      expect(
        PresenceChangedData.fromJson(<String, dynamic>{
          'subject': 'daemon',
          'state': 'awake',
          'seq': '5',
          'ts_ms': 1_000,
        }),
        isNull,
      );
      expect(
        PresenceChangedData.fromJson(<String, dynamic>{
          'subject': 'daemon',
          'state': 'awake',
          'seq': 5,
          'ts_ms': '1000',
        }),
        isNull,
      );
    });

    test('StatusChangedData valid roundtrip, isHealthy, and null guards', () {
      final s = StatusChangedData.fromJson(<String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 2,
        'ts_ms': 9,
      });
      expect(s, isNotNull);
      final sp = s!;
      expect(sp.coreAvailable, isTrue);
      expect(sp.storeAvailable, isTrue);
      expect(sp.storeHealth, 'ok');

      expect(StatusChangedData.fromJson(<String, dynamic>{}), isNull);
      expect(
        StatusChangedData.fromJson(<String, dynamic>{
          'core_available': 'yes',
          'store_available': true,
          'store_health': 'ok',
          'seq': 2,
          'ts_ms': 9,
        }),
        isNull,
      );
    });

    test('AcpEventData permission and update shapes, optional drop, required null', () {
      final perm = AcpEventData.fromJson(<String, dynamic>{
        'kind': 'permission',
        'sessionId': 's1',
        'seq': 1,
        'ts_ms': 0,
        'requestId': 'r1',
        'toolCall': <String, dynamic>{'name': 't'},
        'options': [<String, dynamic>{'a': 1}],
        'updateKind': null,
        'text': null,
      });
      expect(perm, isNotNull);
      expect(perm!.kind, 'permission');
      expect(perm.sessionId, 's1');
      expect(perm.seq, 1);
      expect(perm.tsMs, 0);
      expect(perm.requestId, 'r1');
      expect(perm.toolCall, equals(<String, dynamic>{'name': 't'}));
      expect(perm.options, equals([<String, dynamic>{'a': 1}]));
      expect(perm.updateKind, isNull);
      expect(perm.text, isNull);

      final upd = AcpEventData.fromJson(<String, dynamic>{
        'kind': 'update',
        'sessionId': 's1',
        'seq': 2,
        'ts_ms': 0,
        'updateKind': 'theme',
        'text': 'dark',
      });
      expect(upd, isNotNull);
      expect(upd!.kind, 'update');
      expect(upd.requestId, isNull);
      expect(upd.toolCall, isNull);
      expect(upd.options, isNull);
      expect(upd.updateKind, 'theme');
      expect(upd.text, 'dark');

      // wrongly-typed optionals are dropped to null, not fabricated
      final dropped = AcpEventData.fromJson(<String, dynamic>{
        'kind': 'permission',
        'sessionId': 's1',
        'seq': 1,
        'ts_ms': 0,
        'requestId': 123,
        'options': [1, <String, dynamic>{'a': 1}, 'x'],
      });
      expect(dropped, isNotNull);
      expect(dropped!.requestId, isNull);
      expect(dropped.options, equals([<String, dynamic>{'a': 1}]));

      // required missing or wrongly typed -> null
      expect(
        AcpEventData.fromJson(<String, dynamic>{
          'kind': 'permission',
          'sessionId': 's1',
          'seq': 1,
        }),
        isNull,
      );
      expect(
        AcpEventData.fromJson(<String, dynamic>{
          'kind': 'permission',
          'sessionId': 's1',
          'seq': '1',
          'ts_ms': 0,
        }),
        isNull,
      );
    });
  });

  group('parseEventPayload dispatch', () {
    test('dispatches by topic and returns null for unknown or malformed payloads', () {
      final ok = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'presence.changed',
        'data': <String, dynamic>{
          'subject': 'd',
          'state': 'awake',
          'seq': 1,
          'ts_ms': 0,
        },
      });
      final payload = parseEventPayload(ok);
      expect(payload, isA<PresenceChangedData>());
      expect((payload as PresenceChangedData).subject, 'd');

      final unknown = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'does.not.exist',
        'data': <String, dynamic>{},
      });
      expect(parseEventPayload(unknown), isNull);

      final bad = GatewayEventFrame.fromJson(<String, dynamic>{
        'topic': 'status.changed',
        'data': <String, dynamic>{'core_available': 'no'},
      });
      expect(parseEventPayload(bad), isNull);
    });
  });

  group('rpc codecs', () {
    test('RpcRequest.toWire omits null payload and id, includes them when present', () {
      expect(
        const RpcRequest(action: 'core.ping').toWire(),
        equals('{"type":"rpc","action":"core.ping"}'),
      );

      final wire = const RpcRequest(
        action: 'chat.send',
        payload: <String, dynamic>{'text': 'hi'},
        id: 'id-1',
      ).toWire();
      expect(
        wire,
        equals('{"type":"rpc","action":"chat.send","payload":{"text":"hi"},"id":"id-1"}'),
      );
    });

    test('RpcError fromJson/toJson roundtrip and defaults', () {
      final e = RpcError.fromJson(<String, dynamic>{'code': 'x', 'message': 'y'});
      expect(e.code, 'x');
      expect(e.message, 'y');
      expect(e.toJson(), equals(<String, dynamic>{'code': 'x', 'message': 'y'}));

      final d = RpcError.fromJson(<String, dynamic>{});
      expect(d.code, isEmpty);
      expect(d.message, isEmpty);
    });

    test('RpcReply success/failure/isFailure and missing-field defaults', () {
      final ok = RpcReply.fromJson(<String, dynamic>{
        'action': 'core.status',
        'ok': true,
        'data': {'app': 'a'},
        'id': '1',
      });
      expect(ok.ok, isTrue);
      expect(ok.isFailure, isFalse);
      expect(ok.data, equals(<String, dynamic>{'app': 'a'}));

      final fail = RpcReply.fromJson(<String, dynamic>{
        'action': 'chat.send',
        'ok': false,
        'error': <String, dynamic>{'code': 'c', 'message': 'm'},
        'id': '1',
      });
      expect(fail.ok, isFalse);
      expect(fail.isFailure, isTrue);
      expect(fail.error, isNotNull);
      expect(fail.error!.code, 'c');
      expect(fail.error!.message, 'm');

      final empty = RpcReply.fromJson(<String, dynamic>{});
      expect(empty.action, isEmpty);
      expect(empty.ok, isFalse);
    });

    test('CoreStatus roundtrip, isHealthy, and missing-field defaults', () {
      final healthy = CoreStatus.fromJson(<String, dynamic>{
        'app': 'anima',
        'version': '1.0',
        'coreAvailable': true,
        'storeAvailable': true,
        'storeHealth': 'ok',
        'protocol': 'airi-channel/1',
        'sessionCount': 3,
        'messageCount': 10,
      });
      expect(healthy.isHealthy, isTrue);
      expect(healthy.sessionCount, 3);
      expect(healthy.messageCount, 10);

      final unhealthy = CoreStatus.fromJson(<String, dynamic>{});
      expect(unhealthy.isHealthy, isFalse);
      expect(unhealthy.storeHealth, 'unavailable');
      expect(unhealthy.sessionCount, 0);
      expect(unhealthy.messageCount, 0);
    });
  });
}
