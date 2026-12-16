// SPDX-License-Identifier: MIT

// Deterministic coverage of linux_gateway_discovery.dart's public surface:
// every test injects a ProcessRunner, so no real busctl/daemon is ever
// invoked. Covers valid double-encoded busctl replies, non-zero exit /
// missing-daemon fallbacks, malformed JSON, and missing/invalid required
// fields — all of which must resolve to `null` so the caller keeps its
// in-app settings.

import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/connection/linux_gateway_discovery.dart';

/// The config shape the daemon returns from `GetGatewayConfig` (minus the
/// token, which discovery must never adopt).
Map<String, dynamic> _config({
  Object hostname = '192.168.1.50',
  Object? port = 6122,
  Object tlsEnabled = false,
  Object? caCertPath,
}) =>
    <String, dynamic>{
      'hostname': hostname,
      'port': port,
      'tlsEnabled': tlsEnabled,
      'caCertPath': caCertPath,
      'authToken': 'SECRET-FROM-DAEMON',
    };

/// busctl `--json=short` envelope: a `{"type":"s","data":"<json>"}` wrapper
/// whose `data` is itself JSON-encoded (double-encoded).
String _envelope(Map<String, dynamic> inner) =>
    jsonEncode(<String, dynamic>{'type': 's', 'data': jsonEncode(inner)});

ProcessResult _result(Object? stdout, {int exitCode = 0}) =>
    ProcessResult(4321, exitCode, stdout, '');

/// Runs discovery against a single injected reply, counting runner calls.
Future<ConnectionSettings?> _discover(
  Object? stdout, {
  int exitCode = 0,
}) async {
  var calls = 0;
  final settings = await discoverGatewayOnLinux(
    run: (_, __) async {
      calls++;
      return _result(stdout, exitCode: exitCode);
    },
  );
  expect(calls, 1, reason: 'discovery must invoke the runner exactly once');
  return settings;
}

/// Asserts each injected reply resolves to null, one test per reply so a
/// failure names the offending case.
Future<void> _expectNullFor(
  Map<String, Object?> replies,
) async {
  for (final MapEntry<String, Object?> entry in replies.entries) {
    expect(
      await _discover(entry.value),
      isNull,
      reason: entry.key,
    );
  }
}

void main() {
  group('discoverGatewayOnLinux valid replies', () {
    test('valid double-encoded reply yields exact settings and argv', () async {
      final executables = <String>[];
      final argumentLists = <List<String>>[];

      final settings = await discoverGatewayOnLinux(
        run: (executable, args) async {
          executables.add(executable);
          argumentLists.add(args);
          return _result(_envelope(_config(caCertPath: '/etc/anima/ca.pem')));
        },
      );

      expect(settings, isNotNull);
      expect(settings!.host, '192.168.1.50');
      expect(settings.port, 6122);
      expect(settings.scheme, 'ws');
      expect(settings.path, ConnectionSettings.defaultPath);
      expect(settings.caCertPath, '/etc/anima/ca.pem');
      // The daemon's token is deliberately discarded; discovery is read-only.
      expect(settings.authToken, isEmpty);
      // Non-loopback ws fails closed to wss in the built URL.
      expect(settings.websocketUrl, 'wss://192.168.1.50:6122/ws');

      expect(executables, <String>['busctl']);
      expect(argumentLists, <List<String>>[
        <String>[
          '--user',
          '--json=short',
          'call',
          'org.moeru.airi.Daemon1',
          '/org/moeru/airi/Daemon1',
          'org.moeru.airi.Daemon1',
          'GetGatewayConfig',
        ],
      ]);
    });

    test('tlsEnabled true yields the wss scheme and TLS URL', () async {
      final settings = await _discover(_envelope(_config(tlsEnabled: true)));
      expect(settings, isNotNull);
      expect(settings!.host, '192.168.1.50');
      expect(settings.port, 6122);
      expect(settings.scheme, 'wss');
      expect(settings.websocketUrl, 'wss://192.168.1.50:6122/ws');
      expect(settings.caCertPath, isNull);
    });

    test('optional caCertPath may be absent and still yields settings',
        () async {
      // A reply without the optional CA key must not invalidate the config.
      final inner = <String, dynamic>{
        'hostname': '127.0.0.1',
        'port': 6121,
        'tlsEnabled': false,
      };
      final settings = await _discover(_envelope(inner));
      expect(settings, isNotNull);
      expect(settings!.host, '127.0.0.1');
      expect(settings.port, 6121);
      expect(settings.scheme, 'ws');
      expect(settings.caCertPath, isNull);
      expect(settings.authToken, isEmpty);
    });
  });

  group('discoverGatewayOnLinux failure fallbacks', () {
    test('non-zero exit resolves null even with a valid reply', () async {
      final settings = await _discover(
        _envelope(_config()),
        exitCode: 1,
      );
      expect(settings, isNull);
    });

    test('runner throwing (busctl missing / no daemon on bus) resolves null',
        () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => throw StateError('busctl: command not found'),
      );
      expect(settings, isNull);
    });

    test('malformed or truncated stdout resolves null', () async {
      await _expectNullFor(<String, Object?>{
        'empty': '',
        'plain text': 'not json at all',
        'truncated inner json': '{"type":"s","data":"{',
        'outer not a map': jsonEncode(<String>['not', 'a', 'map']),
        'wrong envelope type': jsonEncode(
          <String, dynamic>{'type': 'i', 'data': '{}'},
        ),
        'data not a string': jsonEncode(<String, dynamic>{'type': 's', 'data': 42}),
        'inner not an object': jsonEncode(
          <String, dynamic>{'type': 's', 'data': jsonEncode(<String>['x'])},
        ),
      });
    });
  });

  group('discoverGatewayOnLinux missing or invalid fields', () {
    test('missing or invalid required fields resolve null', () async {
      await _expectNullFor(<String, Object?>{
        'missing hostname': _envelope(<String, dynamic>{
          'port': 6122,
          'tlsEnabled': false,
        }),
        'hostname not a string': _envelope(_config(hostname: 42)),
        'empty hostname': _envelope(_config(hostname: '')),
        'whitespace hostname': _envelope(_config(hostname: '   ')),
        'missing port': _envelope(<String, dynamic>{
          'hostname': '192.168.1.50',
          'tlsEnabled': false,
        }),
        'port zero': _envelope(_config(port: 0)),
        'port above 65535': _envelope(_config(port: 65536)),
        'port not an int': _envelope(_config(port: '6122')),
        'port null': _envelope(_config(port: null)),
        'missing tlsEnabled': _envelope(<String, dynamic>{
          'hostname': '192.168.1.50',
          'port': 6122,
        }),
        'tlsEnabled not a bool': _envelope(_config(tlsEnabled: 'false')),
        'daemon not bound': _envelope(<String, dynamic>{
          'hostname': '192.168.1.50',
          'port': 6122,
          'tlsEnabled': false,
          'bound': false,
        }),
      });
    });
  });
}