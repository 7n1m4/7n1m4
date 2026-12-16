// SPDX-License-Identifier: MIT

// Deterministic integration tests for connection/linux_gateway_discovery.dart.
// All `busctl` invocations go through an injected `ProcessRunner`, so no real
// D-Bus bus, daemon, busctl binary, or wall-clock waits are involved. Runs on
// any host (Platform.isLinux is only gated inside the function under test).

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/linux_gateway_discovery.dart';
import 'package:anima_control/connection/connection_settings.dart';

Future<ProcessResult> _reply(Map<String, dynamic> inner, {int exitCode = 0}) async =>
    ProcessResult(
      4321,
      exitCode,
      jsonEncode(<String, dynamic>{'type': 's', 'data': jsonEncode(inner)}),
      '',
    );

Map<String, dynamic> _config({
  Object? port = 6121,
  Object? tlsEnabled = false,
  Object? caCertPath,
  Object? bound,
}) => <String, dynamic>{
  if (bound != null) 'bound': bound,
  'hostname': '127.0.0.1',
  'port': port,
  'tlsEnabled': tlsEnabled,
  if (caCertPath != null) 'caCertPath': caCertPath,
};

void main() {
  group('parseBusctlStringReply', () {
    test('valid double-encoded envelope returns the inner object', () {
      final decoded = parseBusctlStringReply(
        jsonEncode(<String, dynamic>{
          'type': 's',
          'data': jsonEncode(_config(port: 6121)),
        }),
      );

      expect(decoded, isA<Map<String, dynamic>>());
      expect(decoded!['hostname'], '127.0.0.1');
      expect(decoded['port'], 6121);
    });

    test('non-JSON stdout returns null', () {
      expect(parseBusctlStringReply('not json at all'), isNull);
    });

    test('envelope whose type is not "s" returns null', () {
      final stdout = jsonEncode(<String, dynamic>{
        'type': 'u',
        'data': jsonEncode(_config()),
      });
      expect(parseBusctlStringReply(stdout), isNull);
    });

    test('envelope whose data is not a string returns null', () {
      final stdout = jsonEncode(<String, dynamic>{
        'type': 's',
        'data': 42,
      });
      expect(parseBusctlStringReply(stdout), isNull);
    });
  });

  group('discoverGatewayOnLinux', () {
    test('happy path adopts endpoint fields but never the daemon token', () async {
      final executables = <String>[];
      final argumentLists = <List<String>>[];
      final settings = await discoverGatewayOnLinux(
        run: (executable, args) async {
          executables.add(executable);
          argumentLists.add(args);
          return _reply(_config(caCertPath: '/etc/anima/ca.pem'));
        },
      );

      expect(settings, isNotNull);
      expect(settings!.host, '127.0.0.1');
      expect(settings.port, 6121);
      expect(settings.scheme, 'ws');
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

    test('tlsEnabled:true yields the wss scheme', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => _reply(_config(tlsEnabled: true)),
      );

      expect(settings, isNotNull);
      expect(settings!.scheme, 'wss');
      expect(settings.effectiveScheme, 'wss');
    });

    test('bound:false returns null (no daemon listening)', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => _reply(_config(bound: false)),
      );

      expect(settings, isNull);
    });

    test('nonzero exit code (missing daemon) returns null', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => ProcessResult(1, 0, 'org.moeru.airi.Daemon1 not found', ''),
      );

      expect(settings, isNull);
    });

    test('malformed JSON envelope returns null', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => ProcessResult(0, 0, '{not valid json', ''),
      );

      expect(settings, isNull);
    });

    test('port out of range returns null', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => _reply(_config(port: 70000)),
      );

      expect(settings, isNull);
    });

    test('runner throwing (busctl not on PATH) returns null', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) async => throw StateError('busctl missing'),
      );

      expect(settings, isNull);
    });

    test('timeout returns null', () async {
      final settings = await discoverGatewayOnLinux(
        run: (_, __) => Completer<ProcessResult>().future,
        timeout: const Duration(milliseconds: 5),
      );

      expect(settings, isNull);
    });
  });
}
