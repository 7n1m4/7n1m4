// SPDX-License-Identifier: MIT

// Injected-runner coverage for linux_gateway_discovery: the non-Map outer
// JSON guard in parseBusctlStringReply (line 27) and the non-String stdout
// guard in discoverGatewayOnLinux (line 74), plus the surrounding
// consumer-visible outcomes (valid reply -> exact settings, any failure ->
// null). No real process is spawned: every call goes through the
// ProcessRunner seam.

import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/connection/linux_gateway_discovery.dart';

Map<String, dynamic> _config({
  Object hostname = '192.168.1.50',
  Object? port = 6122,
  Object? tlsEnabled = false,
  Object? caCertPath,
  Object? bound,
}) =>
    <String, dynamic>{
      if (bound != null) 'bound': bound,
      'hostname': hostname,
      'port': port,
      'tlsEnabled': tlsEnabled,
      'caCertPath': caCertPath,
      'authToken': 'SECRET-FROM-DAEMON',
    };

String _envelope(Map<String, dynamic> inner) =>
    jsonEncode(<String, dynamic>{'type': 's', 'data': jsonEncode(inner)});

ProcessResult _result(Object? stdout, {int exitCode = 0}) =>
    ProcessResult(4321, exitCode, stdout, '');

void main() {
  group('parseBusctlStringReply non-Map outer (line 27)', () {
    final nonMapOuters = <String, String>{
      'JSON array': jsonEncode(<String>['not', 'a', 'map']),
      'JSON string': jsonEncode('gateway'),
      'JSON number': jsonEncode(42),
      'JSON bool': jsonEncode(true),
      'JSON null': 'null',
    };
    nonMapOuters.forEach((description, stdout) {
      test('returns null for $description outer', () {
        expect(parseBusctlStringReply(stdout), isNull);
      });
    });

    test('returns null for empty stdout', () {
      expect(parseBusctlStringReply(''), isNull);
    });

    test('returns null for malformed JSON stdout', () {
      expect(parseBusctlStringReply('{"type":"s","data":"{'), isNull);
      expect(parseBusctlStringReply('not json at all'), isNull);
    });

    test('decodes a valid double-encoded reply to the exact inner object', () {
      final decoded = parseBusctlStringReply(_envelope(_config()));
      expect(decoded, isNotNull);
      expect(decoded!['hostname'], '192.168.1.50');
      expect(decoded['port'], 6122);
      expect(decoded['tlsEnabled'], isFalse);
      expect(decoded['authToken'], 'SECRET-FROM-DAEMON');
    });
  });

  group('discoverGatewayOnLinux with injected runner', () {
    test('valid reply yields exact settings and exact busctl argv', () async {
      final executables = <String>[];
      final argumentLists = <List<String>>[];
      final settings = await discoverGatewayOnLinux(
        run: (executable, args) async {
          executables.add(executable);
          argumentLists.add(args);
          return _result(
            _envelope(_config(caCertPath: '/etc/anima/ca.pem')),
          );
        },
      );

      expect(settings, isNotNull);
      expect(settings!.host, '192.168.1.50');
      expect(settings.port, 6122);
      expect(settings.scheme, 'ws');
      // Non-loopback ws fails closed to wss in the built URL.
      expect(settings.effectiveScheme, 'wss');
      expect(settings.websocketUrl, 'wss://192.168.1.50:6122/ws');
      expect(settings.uri.toString(), 'wss://192.168.1.50:6122/ws');
      expect(settings.caCertPath, '/etc/anima/ca.pem');
      expect(settings.path, ConnectionSettings.defaultPath);
      expect(settings.authToken, isEmpty);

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

    test('tlsEnabled true yields wss scheme with exact URL', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async =>
            _result(_envelope(_config(tlsEnabled: true))),
      );
      expect(settings, isNotNull);
      expect(settings!.host, '192.168.1.50');
      expect(settings.scheme, 'wss');
      expect(settings.websocketUrl, 'wss://192.168.1.50:6122/ws');
      expect(settings.caCertPath, isNull);
    });

    test('non-String caCertPath yields settings with null CA path', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => _result(_envelope(_config(caCertPath: 42))),
      );
      expect(settings, isNotNull);
      expect(settings!.host, '192.168.1.50');
      expect(settings.port, 6122);
      expect(settings.caCertPath, isNull);
    });

    // Line 74: stdout that is not a String must resolve to null even when
    // the bytes decode to a perfectly valid reply.
    final nonStringStdouts = <String, Object?>{
      'UTF-8 bytes of a valid reply':
          utf8.encode(_envelope(_config())),
      'integer stdout': 42,
      'null stdout': null,
    };
    nonStringStdouts.forEach((description, stdout) {
      test('returns null for $description', () async {
        var calls = 0;
        final settings = await discoverGatewayOnLinux(
          run: (_, __) async {
            calls++;
            return _result(stdout);
          },
        );
        expect(calls, 1);
        expect(settings, isNull);
      });
    });

    final badStringStdouts = <String, String>{
      'non-Map JSON array outer': jsonEncode(<String>['not', 'a', 'map']),
      'non-Map JSON string outer': jsonEncode('gateway'),
      'non-Map JSON number outer': jsonEncode(42),
      'empty stdout': '',
      'malformed JSON stdout': '{"type":"s","data":"{',
      'garbage stdout': 'garbage',
    };
    badStringStdouts.forEach((description, stdout) {
      test('returns null for $description', () async {
        var calls = 0;
        final settings = await discoverGatewayOnLinux(
          run: (_, __) async {
            calls++;
            return _result(stdout);
          },
        );
        expect(calls, 1);
        expect(settings, isNull);
      });
    });

    test('returns null when the daemon reports bound false', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => _result(_envelope(_config(bound: false))),
      );
      expect(settings, isNull);
    });

    test('returns null on non-zero exit even with a valid reply', () async {
      var calls = 0;
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async {
          calls++;
          return _result(_envelope(_config()), exitCode: 1);
        },
      );
      expect(calls, 1);
      expect(settings, isNull);
    });

    test('returns null when the injected runner throws', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => throw StateError('busctl missing'),
      );
      expect(settings, isNull);
    });
  });
}
