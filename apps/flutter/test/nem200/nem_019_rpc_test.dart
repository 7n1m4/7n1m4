// SPDX-License-Identifier: MIT
import 'dart:convert';

import 'package:anima_control/daemon_client/rpc.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('RpcRequest model', () {
    test('stores action and defaults payload and id to null', () {
      const req = RpcRequest(action: 'core.status');
      expect(req.action, 'core.status');
      expect(req.payload, isNull);
      expect(req.id, isNull);
    });

    test('toJson omits null payload and id', () {
      const req = RpcRequest(action: 'chat.send');
      expect(req.toJson(), equals({'type': 'rpc', 'action': 'chat.send'}));
    });

    test('toJson preserves falsy-but-non-null id and empty payload', () {
      const req = RpcRequest(action: 'chat.send', payload: <String, dynamic>{}, id: 0);
      expect(req.toJson(), equals({
        'type': 'rpc',
        'action': 'chat.send',
        'payload': <String, dynamic>{},
        'id': 0,
      }));
    });

    test('toWire round-trips through jsonDecode exactly', () {
      const req = RpcRequest(action: 'core.status', id: 'corr-abc-123');
      final decoded = jsonDecode(req.toWire()) as Map<String, dynamic>;
      expect(decoded, equals({'type': 'rpc', 'action': 'core.status', 'id': 'corr-abc-123'}));
    });
  });

  group('RpcError model', () {
    test('stores code and message and round-trips toJson', () {
      const err = RpcError(code: 'timeout', message: 'request timed out');
      expect(err.code, 'timeout');
      expect(err.message, 'request timed out');
      expect(err.toJson(), equals({'code': 'timeout', 'message': 'request timed out'}));
    });

    test('fromJson defaults missing/null keys to empty strings', () {
      expect(RpcError.fromJson(<String, dynamic>{}).code, '');
      expect(RpcError.fromJson(<String, dynamic>{}).message, '');
      expect(RpcError.fromJson(<String, dynamic>{'code': null, 'message': null}).code, '');
      expect(RpcError.fromJson(<String, dynamic>{'code': null, 'message': null}).message, '');
    });

    test('fromJson reads code and message exactly and ignores extra keys', () {
      final err = RpcError.fromJson(<String, dynamic>{
        'code': 'invalid.params',
        'message': 'payload missing field',
        'ignored': 'extra',
      });
      expect(err.code, 'invalid.params');
      expect(err.message, 'payload missing field');
    });
  });

  group('RpcReply model', () {
    test('successful reply carries data and correlation id', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'action': 'core.status',
        'ok': true,
        'data': <String, dynamic>{'app': 'anima'},
        'id': 'corr-42',
      });
      expect(reply.action, 'core.status');
      expect(reply.ok, isTrue);
      expect(reply.isFailure, isFalse);
      expect(reply.data, equals(<String, dynamic>{'app': 'anima'}));
      expect(reply.error, isNull);
      expect(reply.id, 'corr-42');
    });

    test('failed reply carries error object and correlation id', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'action': 'chat.send',
        'ok': false,
        'error': <String, dynamic>{'code': 'invalid.params', 'message': 'bad payload'},
        'id': 'corr-99',
      });
      expect(reply.ok, isFalse);
      expect(reply.isFailure, isTrue);
      expect(reply.error, isNotNull);
      expect(reply.error!.code, 'invalid.params');
      expect(reply.error!.message, 'bad payload');
      expect(reply.id, 'corr-99');
    });

    test('fromJson missing/error keys default safely', () {
      final reply = RpcReply.fromJson(<String, dynamic>{'action': 'x'});
      expect(reply.action, 'x');
      expect(reply.ok, isFalse);
      expect(reply.data, isNull);
      expect(reply.error, isNull);
      expect(reply.id, isNull);
    });

    test('error key that is not a map yields null error', () {
      final reply = RpcReply.fromJson(<String, dynamic>{
        'action': 'x',
        'ok': false,
        'error': 'not-a-map',
      });
      expect(reply.error, isNull);
    });
  });

  group('CoreStatus model', () {
    test('fromJson parses all fields and isHealthy reflects status', () {
      final status = CoreStatus.fromJson(<String, dynamic>{
        'app': 'anima',
        'version': '0.1.0',
        'coreAvailable': true,
        'storeAvailable': true,
        'storeHealth': 'ok',
        'protocol': 'rpc',
        'sessionCount': 3,
        'messageCount': 17,
      });
      expect(status.app, 'anima');
      expect(status.version, '0.1.0');
      expect(status.coreAvailable, isTrue);
      expect(status.storeAvailable, isTrue);
      expect(status.storeHealth, 'ok');
      expect(status.protocol, 'rpc');
      expect(status.sessionCount, 3);
      expect(status.messageCount, 17);
      expect(status.isHealthy, isTrue);
    });

    test('fromJson missing keys default to non-healthy zeros', () {
      final status = CoreStatus.fromJson(<String, dynamic>{});
      expect(status.app, '');
      expect(status.version, '');
      expect(status.coreAvailable, isFalse);
      expect(status.storeAvailable, isFalse);
      expect(status.storeHealth, 'unavailable');
      expect(status.protocol, '');
      expect(status.sessionCount, 0);
      expect(status.messageCount, 0);
      expect(status.isHealthy, isFalse);
    });

    test('sessionCount/messageCount accept numeric values', () {
      final status = CoreStatus.fromJson(<String, dynamic>{
        'sessionCount': 5,
        'messageCount': 9,
      });
      expect(status.sessionCount, 5);
      expect(status.messageCount, 9);
    });
  });
}
