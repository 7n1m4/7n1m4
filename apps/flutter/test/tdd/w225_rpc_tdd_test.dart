// SPDX-License-Identifier: MIT
import 'dart:convert';

import 'package:anima_control/daemon_client/rpc.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('RpcRequest', () {
    test('defaults payload and id to null, stores action', () {
      const req = RpcRequest(action: 'chat.send');
      expect(req.action, 'chat.send');
      expect(req.payload, isNull);
      expect(req.id, isNull);
    });

    test('toJson omits null payload and id exactly', () {
      const req = RpcRequest(action: 'core.status');
      final json = req.toJson();
      expect(json, <String, dynamic>{'type': 'rpc', 'action': 'core.status'});
      expect(json.containsKey('payload'), isFalse);
      expect(json.containsKey('id'), isFalse);
      expect(json.length, 2);
    });

    test('toJson includes payload only when non-null', () {
      const req = RpcRequest(
        action: 'chat.send',
        payload: <String, dynamic>{'text': 'hi', 'n': 2},
      );
      expect(req.toJson(), <String, dynamic>{
        'type': 'rpc',
        'action': 'chat.send',
        'payload': <String, dynamic>{'text': 'hi', 'n': 2},
      });
    });

    test('toJson includes empty payload map (non-null)', () {
      const req = RpcRequest(action: 'a', payload: <String, dynamic>{});
      final json = req.toJson();
      expect(json.containsKey('payload'), isTrue);
      expect(json['payload'], <String, dynamic>{});
      expect(json, <String, dynamic>{
        'type': 'rpc',
        'action': 'a',
        'payload': <String, dynamic>{},
      });
    });

    test('toJson includes id only when non-null, preserving any JSON value', () {
      expect(const RpcRequest(action: 'a', id: 42).toJson(), <String, dynamic>{
        'type': 'rpc',
        'action': 'a',
        'id': 42,
      });
      expect(const RpcRequest(action: 'a', id: 'req-1').toJson(), <String, dynamic>{
        'type': 'rpc',
        'action': 'a',
        'id': 'req-1',
      });
      expect(
        const RpcRequest(action: 'a', id: <String, dynamic>{'k': 1}).toJson(),
        <String, dynamic>{
          'type': 'rpc',
          'action': 'a',
          'id': <String, dynamic>{'k': 1},
        },
      );
      expect(const RpcRequest(action: 'a', id: <int>[1, 2]).toJson(), <String, dynamic>{
        'type': 'rpc',
        'action': 'a',
        'id': <int>[1, 2],
      });
    });

    test('toJson includes falsy-but-non-null ids 0, empty string, false', () {
      expect(const RpcRequest(action: 'a', id: 0).toJson()['id'], 0);
      expect(const RpcRequest(action: 'a', id: '').toJson(), <String, dynamic>{
        'type': 'rpc',
        'action': 'a',
        'id': '',
      });
      expect(const RpcRequest(action: 'a', id: false).toJson()['id'], isFalse);
      expect(const RpcRequest(action: 'a', id: false).toJson().containsKey('id'), isTrue);
    });

    test('toJson with both payload and id, key order type/action/payload/id', () {
      const req = RpcRequest(
        action: 'chat.cancel',
        payload: <String, dynamic>{'sessionId': 's1'},
        id: 7,
      );
      final json = req.toJson();
      expect(json.keys.toList(), <String>['type', 'action', 'payload', 'id']);
      expect(json, <String, dynamic>{
        'type': 'rpc',
        'action': 'chat.cancel',
        'payload': <String, dynamic>{'sessionId': 's1'},
        'id': 7,
      });
    });

    test('toWire is exact jsonEncode of toJson without null optional keys', () {
      expect(const RpcRequest(action: 'core.status').toWire(),
          '{"type":"rpc","action":"core.status"}');
      expect(
        const RpcRequest(
          action: 'chat.send',
          payload: <String, dynamic>{'text': 'hi'},
          id: 'x',
        ).toWire(),
        '{"type":"rpc","action":"chat.send","payload":{"text":"hi"},"id":"x"}',
      );
      expect(const RpcRequest(action: 'a', id: 0).toWire(),
          '{"type":"rpc","action":"a","id":0}');
    });

    test('toWire decodes back to exact frame', () {
      final wire = const RpcRequest(
        action: 'echo',
        payload: <String, dynamic>{'list': <int>[1, 2], 'flag': true, 'n': null},
        id: 3,
      ).toWire();
      expect(jsonDecode(wire), <String, dynamic>{
        'type': 'rpc',
        'action': 'echo',
        'payload': <String, dynamic>{'list': <int>[1, 2], 'flag': true, 'n': null},
        'id': 3,
      });
    });
  });

  group('RpcError', () {
    test('stores code and message', () {
      const e = RpcError(code: 'unauthorized', message: 'bad token');
      expect(e.code, 'unauthorized');
      expect(e.message, 'bad token');
    });

    test('toJson exact map (line 53)', () {
      const e = RpcError(code: 'unauthorized', message: 'bad token');
      final json = e.toJson();
      expect(json, <String, dynamic>{'code': 'unauthorized', 'message': 'bad token'});
      expect(json.keys.toList(), <String>['code', 'message']);
      expect(json.length, 2);
    });

    test('toJson with empty message', () {
      expect(const RpcError(code: 'x', message: '').toJson(),
          <String, dynamic>{'code': 'x', 'message': ''});
    });

    test('toJson with empty code', () {
      expect(const RpcError(code: '', message: 'oops').toJson(),
          <String, dynamic>{'code': '', 'message': 'oops'});
    });

    test('toJson with both empty', () {
      expect(const RpcError(code: '', message: '').toJson(),
          <String, dynamic>{'code': '', 'message': ''});
    });

    test('toJson encodes to exact wire string', () {
      expect(const RpcError(code: 'c', message: 'm').toJson(),
          jsonDecode('{"code":"c","message":"m"}'));
      expect(jsonEncode(const RpcError(code: 'c', message: 'm').toJson()),
          '{"code":"c","message":"m"}');
    });

    test('fromJson reads code and message exactly, ignores extra keys', () {
      final e = RpcError.fromJson(<String, dynamic>{
        'code': 'not_found',
        'message': 'no session',
        'extra': 123,
        'stack': 'ignored',
      });
      expect(e.code, 'not_found');
      expect(e.message, 'no session');
      expect(e.toJson(), <String, dynamic>{'code': 'not_found', 'message': 'no session'});
    });

    test('fromJson missing keys default to empty strings', () {
      final e = RpcError.fromJson(<String, dynamic>{});
      expect(e.code, '');
      expect(e.message, '');
      expect(e.toJson(), <String, dynamic>{'code': '', 'message': ''});
    });

    test('fromJson null values default to empty strings', () {
      final e = RpcError.fromJson(<String, dynamic>{'code': null, 'message': null});
      expect(e.code, '');
      expect(e.message, '');
    });

    test('fromJson partial: only code / only message', () {
      final onlyCode = RpcError.fromJson(<String, dynamic>{'code': 'c1'});
      expect(onlyCode.code, 'c1');
      expect(onlyCode.message, '');

      final onlyMsg = RpcError.fromJson(<String, dynamic>{'message': 'm1'});
      expect(onlyMsg.code, '');
      expect(onlyMsg.message, 'm1');
    });

    test('fromJson with non-string code throws TypeError', () {
      expect(
        () => RpcError.fromJson(<String, dynamic>{'code': 42, 'message': 'm'}),
        throwsA(isA<TypeError>()),
      );
    });

    test('round-trip fromJson(toJson) and toJson(fromJson) preserve exact values', () {
      const original = RpcError(code: 'rate_limited', message: 'slow down');
      final restored = RpcError.fromJson(original.toJson());
      expect(restored.code, 'rate_limited');
      expect(restored.message, 'slow down');
      expect(restored.toJson(), original.toJson());

      final fromWire = RpcError.fromJson(
        jsonDecode('{"code":"bad","message":"nope"}') as Map<String, dynamic>,
      );
      expect(fromWire.toJson(), <String, dynamic>{'code': 'bad', 'message': 'nope'});
    });
  });

  group('RpcReply', () {
    test('constructor defaults data/error/id to null, isFailure follows ok', () {
      const okReply = RpcReply(action: 'core.status', ok: true);
      expect(okReply.action, 'core.status');
      expect(okReply.ok, isTrue);
      expect(okReply.data, isNull);
      expect(okReply.error, isNull);
      expect(okReply.id, isNull);
      expect(okReply.isFailure, isFalse);

      const failReply = RpcReply(action: 'core.status', ok: false);
      expect(failReply.ok, isFalse);
      expect(failReply.isFailure, isTrue);
    });

    test('constructor stores all fields verbatim', () {
      const err = RpcError(code: 'x', message: 'transcription disabled');
      const reply = RpcReply(
        action: 'stt.transcribe',
        ok: false,
        data: <String, dynamic>{'partial': 1},
        error: err,
        id: 'r9',
      );
      expect(reply.action, 'stt.transcribe');
      expect(reply.data, <String, dynamic>{'partial': 1});
      expect(reply.error, same(err));
      expect(reply.error!.code, 'x');
      expect(reply.error!.message, 'transcription disabled');
      expect(reply.id, 'r9');
      expect(reply.isFailure, isTrue);
    });

    test('fromJson full success reply', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'action': 'core.status',
        'ok': true,
        'data': <String, dynamic>{'app': 'anima'},
        'id': 11,
      });
      expect(reply.action, 'core.status');
      expect(reply.ok, isTrue);
      expect(reply.isFailure, isFalse);
      expect(reply.data, <String, dynamic>{'app': 'anima'});
      expect(reply.error, isNull);
      expect(reply.id, 11);
    });

    test('fromJson full error reply decodes nested RpcError', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'action': 'chat.send',
        'ok': false,
        'error': <String, dynamic>{'code': 'unauthorized', 'message': 'bad token'},
        'id': 'abc',
      });
      expect(reply.action, 'chat.send');
      expect(reply.ok, isFalse);
      expect(reply.isFailure, isTrue);
      expect(reply.data, isNull);
      expect(reply.error, isNotNull);
      expect(reply.error!.code, 'unauthorized');
      expect(reply.error!.message, 'bad token');
      expect(reply.error!.toJson(),
          <String, dynamic>{'code': 'unauthorized', 'message': 'bad token'});
      expect(reply.id, 'abc');
    });

    test('fromJson empty map yields defaults', () {
      final reply = RpcReply.fromJson(<String, dynamic>{});
      expect(reply.action, '');
      expect(reply.ok, isFalse);
      expect(reply.isFailure, isTrue);
      expect(reply.data, isNull);
      expect(reply.error, isNull);
      expect(reply.id, isNull);
    });

    test('fromJson null-valued keys yield defaults', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'action': null,
        'ok': null,
        'data': null,
        'error': null,
        'id': null,
      });
      expect(reply.action, '');
      expect(reply.ok, isFalse);
      expect(reply.data, isNull);
      expect(reply.error, isNull);
      expect(reply.id, isNull);
    });

    test('fromJson partial preserves present fields, defaults absent ones', () {
      final reply = RpcReply.fromJson(<String, dynamic>{'ok': true});
      expect(reply.action, '');
      expect(reply.ok, isTrue);
      expect(reply.isFailure, isFalse);

      final named = RpcReply.fromJson(<String, dynamic>{'action': 'x'});
      expect(named.action, 'x');
      expect(named.ok, isFalse);
    });

    test('fromJson preserves data of every JSON shape', () {
      expect(
        RpcReply.fromJson(<String, dynamic>{'data': <int>[1, 2]}).data,
        <int>[1, 2],
      );
      expect(RpcReply.fromJson(<String, dynamic>{'data': 'text'}).data, 'text');
      expect(RpcReply.fromJson(<String, dynamic>{'data': 42}).data, 42);
      expect(RpcReply.fromJson(<String, dynamic>{'data': 1.5}).data, 1.5);
      expect(RpcReply.fromJson(<String, dynamic>{'data': true}).data, isTrue);
      expect(RpcReply.fromJson(<String, dynamic>{'data': false}).data, isFalse);
    });

    test('fromJson preserves id of every JSON shape incl falsy', () {
      expect(RpcReply.fromJson(<String, dynamic>{'id': 0}).id, 0);
      expect(RpcReply.fromJson(<String, dynamic>{'id': ''}).id, '');
      expect(RpcReply.fromJson(<String, dynamic>{'id': false}).id, isFalse);
      expect(
        RpcReply.fromJson(<String, dynamic>{
          'id': <String, dynamic>{'k': 'v'},
        }).id,
        <String, dynamic>{'k': 'v'},
      );
    });

    test('fromJson error with missing fields decodes to empty RpcError', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'error': <String, dynamic>{},
      });
      expect(reply.error, isNotNull);
      expect(reply.error!.code, '');
      expect(reply.error!.message, '');

      final partial = RpcReply.fromJson(<String, dynamic>{
        'error': <String, dynamic>{'code': 'only_code'},
      });
      expect(partial.error!.code, 'only_code');
      expect(partial.error!.message, '');
    });

    test('fromJson non-map error values decode to null error', () {
      expect(RpcReply.fromJson(<String, dynamic>{'error': 'boom'}).error, isNull);
      expect(RpcReply.fromJson(<String, dynamic>{'error': 42}).error, isNull);
      expect(RpcReply.fromJson(<String, dynamic>{'error': true}).error, isNull);
      expect(
        RpcReply.fromJson(<String, dynamic>{'error': <String>['a']}).error,
        isNull,
      );
    });

    test('fromJson ignores unknown top-level keys', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'action': 'a',
        'ok': true,
        'type': 'reply',
        'extra': <int>[9],
      });
      expect(reply.action, 'a');
      expect(reply.ok, isTrue);
      expect(reply.data, isNull);
    });

    test('fromJson distinct wire JSON decodes to distinct replies', () {
      final a = RpcReply.fromJson(
        jsonDecode('{"action":"a","ok":true,"id":1}') as Map<String, dynamic>,
      );
      final b = RpcReply.fromJson(
        jsonDecode('{"action":"a","ok":false,"error":{"code":"e","message":"m"},"id":1}')
            as Map<String, dynamic>,
      );
      expect(a.isFailure, isFalse);
      expect(a.error, isNull);
      expect(b.isFailure, isTrue);
      expect(b.error!.toJson(), <String, dynamic>{'code': 'e', 'message': 'm'});
    });
  });

  group('CoreStatus', () {
    CoreStatus make({
      bool core = true,
      bool store = true,
      String health = 'ok',
    }) {
      return CoreStatus(
        app: 'anima-daemon',
        version: '0.1.0',
        coreAvailable: core,
        storeAvailable: store,
        storeHealth: health,
        protocol: 'v1',
        sessionCount: 3,
        messageCount: 17,
      );
    }

    test('constructor stores every field', () {
      final s = make();
      expect(s.app, 'anima-daemon');
      expect(s.version, '0.1.0');
      expect(s.coreAvailable, isTrue);
      expect(s.storeAvailable, isTrue);
      expect(s.storeHealth, 'ok');
      expect(s.protocol, 'v1');
      expect(s.sessionCount, 3);
      expect(s.messageCount, 17);
    });

    test('isHealthy truth table: requires core && store && health==ok', () {
      expect(make().isHealthy, isTrue);
      expect(make(core: false).isHealthy, isFalse);
      expect(make(store: false).isHealthy, isFalse);
      expect(make(core: false, store: false).isHealthy, isFalse);
      expect(make(health: 'unavailable').isHealthy, isFalse);
      expect(make(health: '').isHealthy, isFalse);
      expect(make(health: 'degraded').isHealthy, isFalse);
      // Exact, case-sensitive match only.
      expect(make(health: 'OK').isHealthy, isFalse);
      expect(make(health: ' ok').isHealthy, isFalse);
      expect(make(health: 'ok ').isHealthy, isFalse);
    });

    test('fromJson full snapshot', () {
      final s = CoreStatus.fromJson(<String, dynamic>{
        'app': 'anima-daemon',
        'version': '1.2.3',
        'coreAvailable': true,
        'storeAvailable': true,
        'storeHealth': 'ok',
        'protocol': 'v2',
        'sessionCount': 5,
        'messageCount': 99,
      });
      expect(s.app, 'anima-daemon');
      expect(s.version, '1.2.3');
      expect(s.coreAvailable, isTrue);
      expect(s.storeAvailable, isTrue);
      expect(s.storeHealth, 'ok');
      expect(s.protocol, 'v2');
      expect(s.sessionCount, 5);
      expect(s.messageCount, 99);
      expect(s.isHealthy, isTrue);
    });

    test('fromJson empty map yields documented defaults', () {
      final s = CoreStatus.fromJson(<String, dynamic>{});
      expect(s.app, '');
      expect(s.version, '');
      expect(s.coreAvailable, isFalse);
      expect(s.storeAvailable, isFalse);
      expect(s.storeHealth, 'unavailable');
      expect(s.protocol, '');
      expect(s.sessionCount, 0);
      expect(s.messageCount, 0);
      expect(s.isHealthy, isFalse);
    });

    test('fromJson null values yield same defaults as missing', () {
      final s = CoreStatus.fromJson(<String, dynamic>{
        'app': null,
        'version': null,
        'coreAvailable': null,
        'storeAvailable': null,
        'storeHealth': null,
        'protocol': null,
        'sessionCount': null,
        'messageCount': null,
      });
      expect(s.app, '');
      expect(s.version, '');
      expect(s.coreAvailable, isFalse);
      expect(s.storeAvailable, isFalse);
      expect(s.storeHealth, 'unavailable');
      expect(s.protocol, '');
      expect(s.sessionCount, 0);
      expect(s.messageCount, 0);
    });

    test('fromJson explicit empty/false/zero values are preserved, not defaulted', () {
      final s = CoreStatus.fromJson(<String, dynamic>{
        'app': '',
        'version': '',
        'coreAvailable': false,
        'storeAvailable': false,
        'storeHealth': '',
        'protocol': '',
        'sessionCount': 0,
        'messageCount': 0,
      });
      expect(s.storeHealth, '');
      expect(s.sessionCount, 0);
      expect(s.messageCount, 0);
      expect(s.isHealthy, isFalse);
    });

    test('fromJson partial snapshot mixes present values with defaults', () {
      final s = CoreStatus.fromJson(<String, dynamic>{
        'app': 'anima',
        'coreAvailable': true,
        'storeHealth': 'ok',
        'sessionCount': 2,
      });
      expect(s.app, 'anima');
      expect(s.version, '');
      expect(s.coreAvailable, isTrue);
      expect(s.storeAvailable, isFalse);
      expect(s.storeHealth, 'ok');
      expect(s.protocol, '');
      expect(s.sessionCount, 2);
      expect(s.messageCount, 0);
      // store unavailable, so not healthy despite core + ok health.
      expect(s.isHealthy, isFalse);
    });

    test('fromJson unhealthy variants: missing store, core down, bad health', () {
      CoreStatus from(Map<String, dynamic> j) => CoreStatus.fromJson(j);
      expect(
        from(<String, dynamic>{
          'coreAvailable': true,
          'storeAvailable': true,
          'storeHealth': 'degraded',
        }).isHealthy,
        isFalse,
      );
      expect(
        from(<String, dynamic>{
          'coreAvailable': false,
          'storeAvailable': true,
          'storeHealth': 'ok',
        }).isHealthy,
        isFalse,
      );
      expect(
        from(<String, dynamic>{
          'coreAvailable': true,
          'storeAvailable': true,
          'storeHealth': 'ok',
        }).isHealthy,
        isTrue,
      );
    });

    test('fromJson converts num counts via toInt (double truncation)', () {
      final s = CoreStatus.fromJson(<String, dynamic>{
        'sessionCount': 3.9,
        'messageCount': 7.0,
      });
      expect(s.sessionCount, 3);
      expect(s.messageCount, 7);

      final neg = CoreStatus.fromJson(<String, dynamic>{
        'sessionCount': -2,
        'messageCount': -5.7,
      });
      expect(neg.sessionCount, -2);
      expect(neg.messageCount, -5);
    });

    test('fromJson ignores unknown keys', () {
      final s = CoreStatus.fromJson(<String, dynamic>{
        'app': 'a',
        'token': 'secret-should-be-ignored',
        'extra': 1,
      });
      expect(s.app, 'a');
      expect(s.sessionCount, 0);
    });

    test('fromJson of decoded wire JSON', () {
      final s = CoreStatus.fromJson(
        jsonDecode(
          '{"app":"anima-daemon","version":"0.2","coreAvailable":true,'
          '"storeAvailable":false,"storeHealth":"unavailable",'
          '"protocol":"v1","sessionCount":4,"messageCount":10}',
        ) as Map<String, dynamic>,
      );
      expect(s.version, '0.2');
      expect(s.storeAvailable, isFalse);
      expect(s.sessionCount, 4);
      expect(s.messageCount, 10);
      expect(s.isHealthy, isFalse);
    });
  });
}
