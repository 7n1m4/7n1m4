// SPDX-License-Identifier: MIT

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';

void main() {
  group('ConnectionSettings defaults', () {
    test('default constructor values match the daemon-mirrored gateway settings', () {
      const s = ConnectionSettings();
      expect(s.host, ConnectionSettings.defaultHost);
      expect(s.port, ConnectionSettings.defaultPort);
      expect(s.scheme, ConnectionSettings.defaultScheme);
      expect(s.path, ConnectionSettings.defaultPath);
      expect(s.authToken, '');
      expect(s.caCertPath, isNull);
    });

    test('constants are the canonical daemon defaults', () {
      expect(ConnectionSettings.defaultHost, '127.0.0.1');
      expect(ConnectionSettings.defaultPort, 6121);
      expect(ConnectionSettings.defaultScheme, 'ws');
      expect(ConnectionSettings.defaultPath, '/ws');
    });
  });

  group('isLoopback / effectiveScheme', () {
    test('loopback host stays ws:// plaintext', () {
      const s = ConnectionSettings(host: '127.0.0.1', scheme: 'ws');
      expect(s.isLoopback, isTrue);
      expect(s.effectiveScheme, 'ws');
    });

    test('localhost is loopback', () {
      expect(const ConnectionSettings(host: 'localhost', scheme: 'ws').isLoopback, isTrue);
    });

    test('IPv6 loopback is loopback', () {
      expect(const ConnectionSettings(host: '::1', scheme: 'ws').isLoopback, isTrue);
    });

    test('bracketed IPv6 loopback unwraps', () {
      expect(const ConnectionSettings(host: '[::1]', scheme: 'ws').isLoopback, isTrue);
    });

    test('non-loopback ws:// is fail-closed to wss://', () {
      const s = ConnectionSettings(host: '192.168.1.42', scheme: 'ws');
      expect(s.isLoopback, isFalse);
      expect(s.effectiveScheme, 'wss');
    });

    test('explicit wss stays wss regardless of host', () {
      expect(const ConnectionSettings(host: '127.0.0.1', scheme: 'wss').effectiveScheme, 'wss');
      expect(const ConnectionSettings(host: 'example.com', scheme: 'wss').effectiveScheme, 'wss');
    });
  });

  group('websocketUrl / uri', () {
    test('default loopback URL string is deterministic', () {
      const s = ConnectionSettings();
      expect(s.websocketUrl, 'ws://127.0.0.1:6121/ws');
    });

    test('non-loopback ws upgrades scheme in the URL string', () {
      const s = ConnectionSettings(
        host: 'example.com',
        port: 8443,
        scheme: 'ws',
        path: '/gateway',
      );
      expect(s.websocketUrl, 'wss://example.com:8443/gateway');
    });

    test('IPv6 host is bracketed deterministically (no Uri normalisation)', () {
      const s = ConnectionSettings(
        host: '::1',
        port: 6121,
        scheme: 'ws',
        path: '/ws',
      );
      expect(s.websocketUrl, 'ws://[::1]:6121/ws');
    });

    test('already-bracketed IPv6 is not double-bracketed', () {
      const s = ConnectionSettings(
        host: '[::1]',
        port: 6121,
        scheme: 'ws',
        path: '/ws',
      );
      expect(s.websocketUrl, 'ws://[::1]:6121/ws');
    });

    test('path without leading slash gets one', () {
      const s = ConnectionSettings(host: '127.0.0.1', path: 'ws');
      expect(s.websocketUrl, 'ws://127.0.0.1:6121/ws');
    });

    test('uri parses the deterministic URL back', () {
      const s = ConnectionSettings(
        host: 'example.com',
        port: 8443,
        scheme: 'ws',
        path: '/gw',
      );
      final u = s.uri;
      expect(u.scheme, 'wss');
      expect(u.host, 'example.com');
      expect(u.port, 8443);
      expect(u.path, '/gw');
    });
  });

  group('validationErrors / field validators', () {
    test('valid settings produce no errors', () {
      const s = ConnectionSettings(
        host: '127.0.0.1',
        port: 6121,
        scheme: 'ws',
        path: '/ws',
        authToken: 'token',
      );
      expect(s.validationErrors(), isEmpty);
      expect(s.isValid, isTrue);
    });

    test('empty host is required', () {
      expect(
        const ConnectionSettings(
          host: '',
          port: 6121,
          scheme: 'ws',
          path: '/ws',
          authToken: 't',
        ).validateHost(),
        'Host is required.',
      );
    });

    test('whitespace-only host is required', () {
      expect(
        const ConnectionSettings(
          host: '   ',
          port: 6121,
          scheme: 'ws',
          path: '/ws',
          authToken: 't',
        ).validateHost(),
        'Host is required.',
      );
    });

    test('out-of-range ports are rejected', () {
      const base = ConnectionSettings(
        host: 'h',
        scheme: 'ws',
        path: '/ws',
        authToken: 't',
      );
      expect(base.copyWith(port: 0).validatePort(), 'Port must be between 1 and 65535.');
      expect(base.copyWith(port: 65536).validatePort(), 'Port must be between 1 and 65535.');
      expect(base.copyWith(port: 1).validatePort(), isNull);
      expect(base.copyWith(port: 65535).validatePort(), isNull);
    });

    test('invalid scheme is rejected', () {
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'http',
          path: '/ws',
          authToken: 't',
        ).validateScheme(),
        'Scheme must be ws or wss.',
      );
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'ws',
          path: '/ws',
          authToken: 't',
        ).validateScheme(),
        isNull,
      );
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'wss',
          path: '/ws',
          authToken: 't',
        ).validateScheme(),
        isNull,
      );
    });

    test('empty path is required and must start with slash', () {
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'ws',
          path: '',
          authToken: 't',
        ).validatePath(),
        'Path is required (the gateway serves /ws).',
      );
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'ws',
          path: 'ws',
          authToken: 't',
        ).validatePath(),
        'Path must start with "/".',
      );
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'ws',
          path: '/ws',
          authToken: 't',
        ).validatePath(),
        isNull,
      );
    });

    test('empty token is required', () {
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'ws',
          path: '/ws',
          authToken: '',
        ).validateToken(),
        'Auth token is required to connect.',
      );
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'ws',
          path: '/ws',
          authToken: '   ',
        ).validateToken(),
        'Auth token is required to connect.',
      );
      expect(
        const ConnectionSettings(
          host: 'h',
          port: 1,
          scheme: 'ws',
          path: '/ws',
          authToken: 'abc',
        ).validateToken(),
        isNull,
      );
    });

    test('validationErrors returns errors in display order', () {
      const s = ConnectionSettings(
        host: '',
        port: 0,
        scheme: 'bad',
        path: '',
        authToken: '',
      );
      expect(s.validationErrors(), [
        'Host is required.',
        'Port must be between 1 and 65535.',
        'Scheme must be ws or wss.',
        'Path is required (the gateway serves /ws).',
        'Auth token is required to connect.',
      ]);
    });
  });

  group('copyWith', () {
    test('copies unchanged fields when no argument given', () {
      const orig = ConnectionSettings(
        host: 'a',
        port: 1,
        scheme: 'wss',
        path: '/p',
        authToken: 't',
        caCertPath: '/c',
      );
      final copy = orig.copyWith();
      expect(copy, isA<ConnectionSettings>());
      expect(copy.host, orig.host);
      expect(copy.port, orig.port);
      expect(copy.scheme, orig.scheme);
      expect(copy.path, orig.path);
      expect(copy.authToken, orig.authToken);
      expect(copy.caCertPath, orig.caCertPath);
    });

    test('overrides only the provided fields', () {
      const orig = ConnectionSettings();
      final copy = orig.copyWith(host: 'example.com', port: 9999, caCertPath: '/ca.pem');
      expect(copy.host, 'example.com');
      expect(copy.port, 9999);
      expect(copy.scheme, ConnectionSettings.defaultScheme);
      expect(copy.path, ConnectionSettings.defaultPath);
      expect(copy.authToken, '');
      expect(copy.caCertPath, '/ca.pem');
    });

    test('copyWith null caCertPath keeps existing value (?? semantics)', () {
      const orig = ConnectionSettings(caCertPath: '/ca.pem');
      expect(orig.copyWith(caCertPath: null).caCertPath, '/ca.pem');
    });

    test('copyWith explicitly passed caCertPath replaces it', () {
      const orig = ConnectionSettings(caCertPath: '/ca.pem');
      expect(orig.copyWith(caCertPath: '/new.pem').caCertPath, '/new.pem');
    });
  });

  group('JSON/storage round-trip', () {
    test('fields round-trip deterministically through JSON', () {
      const orig = ConnectionSettings(
        host: '192.168.1.42',
        port: 8443,
        scheme: 'ws',
        path: '/gateway',
        authToken: 'secret-token',
        caCertPath: '/etc/ca.pem',
      );
      final json = jsonEncode({
        'host': orig.host,
        'port': orig.port,
        'scheme': orig.scheme,
        'path': orig.path,
        'authToken': orig.authToken,
        'caCertPath': orig.caCertPath,
      });
      final decoded = jsonDecode(json) as Map<String, dynamic>;
      final restored = ConnectionSettings(
        host: decoded['host'] as String,
        port: decoded['port'] as int,
        scheme: decoded['scheme'] as String,
        path: decoded['path'] as String,
        authToken: decoded['authToken'] as String,
        caCertPath: decoded['caCertPath'] as String?,
      );
      expect(restored.host, orig.host);
      expect(restored.port, orig.port);
      expect(restored.scheme, orig.scheme);
      expect(restored.path, orig.path);
      expect(restored.authToken, orig.authToken);
      expect(restored.caCertPath, orig.caCertPath);
      expect(restored.websocketUrl, orig.websocketUrl);
      expect(restored.isValid, orig.isValid);
    });

    test('round-trip preserves null caCertPath', () {
      const orig = ConnectionSettings(
        host: '127.0.0.1',
        port: 6121,
        scheme: 'ws',
        path: '/ws',
        authToken: 't',
      );
      final json = jsonEncode({
        'host': orig.host,
        'port': orig.port,
        'scheme': orig.scheme,
        'path': orig.path,
        'authToken': orig.authToken,
        'caCertPath': null,
      });
      final decoded = jsonDecode(json) as Map<String, dynamic>;
      final restored = ConnectionSettings(
        host: decoded['host'] as String,
        port: decoded['port'] as int,
        scheme: decoded['scheme'] as String,
        path: decoded['path'] as String,
        authToken: decoded['authToken'] as String,
        caCertPath: decoded['caCertPath'] as String?,
      );
      expect(restored.caCertPath, isNull);
      expect(restored.host, orig.host);
      expect(restored.port, orig.port);
      expect(restored.scheme, orig.scheme);
      expect(restored.path, orig.path);
      expect(restored.authToken, orig.authToken);
      expect(restored.websocketUrl, orig.websocketUrl);
    });
  });

  group('deriveExampleUrl', () {
    test('default derives ws placeholder on loopback', () {
      expect(ConnectionSettings.deriveExampleUrl(), 'ws://127.0.0.1:6121/ws');
    });

    test('tls derives wss placeholder', () {
      expect(ConnectionSettings.deriveExampleUrl(tls: true), 'wss://127.0.0.1:6121/ws');
    });

    test('custom host and port are reflected', () {
      expect(
        ConnectionSettings.deriveExampleUrl(host: 'example.com', port: 8443, tls: true),
        'wss://example.com:8443/ws',
      );
    });
  });

  group('_unwrapHost', () {
    test('bracketed IPv6 is unwrapped', () {
      // _unwrapHost is private; exercised indirectly via isLoopback / websocketUrl.
      expect(const ConnectionSettings(host: '[::1]', scheme: 'ws').isLoopback, isTrue);
      expect(const ConnectionSettings(host: '[::1]', scheme: 'ws').websocketUrl, 'ws://[::1]:6121/ws');
    });

    test('plain host passes through', () {
      expect(const ConnectionSettings(host: 'example.com', scheme: 'ws').isLoopback, isFalse);
    });
  });
}
