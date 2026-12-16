// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';

void main() {
  group('defaults and constants', () {
    test('default constructor values match the daemon gateway', () {
      const settings = ConnectionSettings();
      expect(settings.host, '127.0.0.1');
      expect(settings.port, 6121);
      expect(settings.scheme, 'ws');
      expect(settings.path, '/ws');
      expect(settings.authToken, '');
      expect(settings.caCertPath, isNull);
    });

    test('static defaults are the gateway endpoint', () {
      expect(ConnectionSettings.defaultHost, '127.0.0.1');
      expect(ConnectionSettings.defaultPort, 6121);
      expect(ConnectionSettings.defaultScheme, 'ws');
      expect(ConnectionSettings.defaultPath, '/ws');
    });

    test('explicit fields are stored verbatim', () {
      const settings = ConnectionSettings(
        host: 'pet.example.com',
        port: 7000,
        scheme: 'wss',
        path: '/gateway',
        authToken: 'secret-token',
        caCertPath: '/tmp/ca.pem',
      );
      expect(settings.host, 'pet.example.com');
      expect(settings.port, 7000);
      expect(settings.scheme, 'wss');
      expect(settings.path, '/gateway');
      expect(settings.authToken, 'secret-token');
      expect(settings.caCertPath, '/tmp/ca.pem');
    });
  });

  group('validatePath (line 104 relative-path branch)', () {
    test('relative path returns the exact must-start-with-slash message', () {
      expect(
        const ConnectionSettings(path: 'ws').validatePath(),
        'Path must start with "/".',
      );
      expect(
        const ConnectionSettings(path: 'ws/ws').validatePath(),
        'Path must start with "/".',
      );
      expect(
        const ConnectionSettings(path: './ws').validatePath(),
        'Path must start with "/".',
      );
      expect(
        const ConnectionSettings(path: '../ws').validatePath(),
        'Path must start with "/".',
      );
    });

    test('path with leading space does not start with slash', () {
      expect(
        const ConnectionSettings(path: ' /ws').validatePath(),
        'Path must start with "/".',
      );
    });

    test('empty path returns the exact required message', () {
      expect(
        const ConnectionSettings(path: '').validatePath(),
        'Path is required (the gateway serves /ws).',
      );
    });

    test('absolute paths pass validation', () {
      expect(const ConnectionSettings(path: '/ws').validatePath(), isNull);
      expect(const ConnectionSettings(path: '/').validatePath(), isNull);
      expect(
        const ConnectionSettings(path: '/gateway/ws').validatePath(),
        isNull,
      );
    });

    test('trailing slash, query and fragment pass validation', () {
      expect(const ConnectionSettings(path: '/ws/').validatePath(), isNull);
      expect(
        const ConnectionSettings(path: '/ws?token=abc').validatePath(),
        isNull,
      );
      expect(
        const ConnectionSettings(path: '/ws#frag').validatePath(),
        isNull,
      );
      expect(
        const ConnectionSettings(path: '/ws?x=1#frag').validatePath(),
        isNull,
      );
      expect(const ConnectionSettings(path: '//ws').validatePath(), isNull);
    });
  });

  group('copyWith (line 54 port fallback)', () {
    test('copyWith without port preserves the custom port', () {
      const base = ConnectionSettings(port: 7000, authToken: 'tok');
      final next = base.copyWith(host: 'example.com');
      expect(next.port, 7000);
      expect(next.host, 'example.com');
      expect(next.authToken, 'tok');
    });

    test('copyWith() with no arguments preserves every field', () {
      const base = ConnectionSettings(
        host: 'pet.example.com',
        port: 8443,
        scheme: 'wss',
        path: '/gateway',
        authToken: 'secret',
        caCertPath: '/tmp/ca.pem',
      );
      final next = base.copyWith();
      expect(next.host, 'pet.example.com');
      expect(next.port, 8443);
      expect(next.scheme, 'wss');
      expect(next.path, '/gateway');
      expect(next.authToken, 'secret');
      expect(next.caCertPath, '/tmp/ca.pem');
    });

    test('copyWith with port replaces only the port', () {
      const base = ConnectionSettings(
        host: 'example.com',
        port: 6121,
        scheme: 'wss',
        path: '/ws',
        authToken: 'tok',
      );
      final next = base.copyWith(port: 1);
      expect(next.port, 1);
      expect(next.host, 'example.com');
      expect(next.scheme, 'wss');
      expect(next.path, '/ws');
      expect(next.authToken, 'tok');
      expect(next.caCertPath, isNull);
    });

    test('copyWith port boundary values are stored verbatim', () {
      const base = ConnectionSettings();
      expect(base.copyWith(port: 65535).port, 65535);
      expect(base.copyWith(port: 0).port, 0);
      expect(base.copyWith(port: 65536).port, 65536);
    });

    test('chained copyWith keeps the last explicit port', () {
      const base = ConnectionSettings(port: 6121);
      final next = base.copyWith(port: 7000).copyWith(host: 'example.com');
      expect(next.port, 7000);
      expect(next.host, 'example.com');
    });

    test('copyWith overrides each remaining field independently', () {
      const base = ConnectionSettings(
        host: '127.0.0.1',
        port: 6121,
        scheme: 'ws',
        path: '/ws',
        authToken: 'old',
        caCertPath: '/tmp/old.pem',
      );
      final next = base.copyWith(
        scheme: 'wss',
        path: '/gateway',
        authToken: 'new',
        caCertPath: '/tmp/new.pem',
      );
      expect(next.host, '127.0.0.1');
      expect(next.port, 6121);
      expect(next.scheme, 'wss');
      expect(next.path, '/gateway');
      expect(next.authToken, 'new');
      expect(next.caCertPath, '/tmp/new.pem');
    });

    test('copyWith empty strings override instead of preserving', () {
      const base = ConnectionSettings(host: 'example.com', authToken: 'tok');
      final next = base.copyWith(host: '', authToken: '');
      expect(next.host, '');
      expect(next.authToken, '');
      expect(next.validateHost(), 'Host is required.');
      expect(next.validateToken(), 'Auth token is required to connect.');
    });

    test('copyWith null caCertPath preserves the existing certificate path', () {
      const base = ConnectionSettings(caCertPath: '/tmp/ca.pem');
      expect(base.copyWith().caCertPath, '/tmp/ca.pem');
      expect(base.copyWith(caCertPath: null).caCertPath, '/tmp/ca.pem');
      expect(base.copyWith(port: 7000).caCertPath, '/tmp/ca.pem');
    });
  });

  group('field validators exact messages', () {
    test('validateHost empty and whitespace return required message', () {
      expect(const ConnectionSettings(host: '').validateHost(),
          'Host is required.');
      expect(const ConnectionSettings(host: '   ').validateHost(),
          'Host is required.');
    });

    test('validateHost rejects malformed hosts with exact message', () {
      const message = 'Use a hostname, IPv4 address, or IPv6 address.';
      expect(
          const ConnectionSettings(host: 'bad host').validateHost(), message);
      expect(
          const ConnectionSettings(host: 'bad_host').validateHost(), message);
      expect(
          const ConnectionSettings(host: 'host/path').validateHost(), message);
      expect(
          const ConnectionSettings(host: 'host!').validateHost(), message);
    });

    test('validateHost accepts hostnames, IPv4 and IPv6 forms', () {
      expect(const ConnectionSettings(host: 'pet.example.com').validateHost(),
          isNull);
      expect(const ConnectionSettings(host: 'EXAMPLE.COM').validateHost(),
          isNull);
      expect(const ConnectionSettings(host: 'a-b.c-d.example').validateHost(),
          isNull);
      expect(const ConnectionSettings(host: '192.168.1.10').validateHost(),
          isNull);
      expect(const ConnectionSettings(host: '::1').validateHost(), isNull);
      expect(const ConnectionSettings(host: '[::1]').validateHost(), isNull);
      expect(
          const ConnectionSettings(host: '2001:db8::1').validateHost(), isNull);
      expect(
          const ConnectionSettings(host: '  127.0.0.1  ').validateHost(),
          isNull);
    });

    test('validatePort exact message and boundaries', () {
      const message = 'Port must be between 1 and 65535.';
      expect(const ConnectionSettings(port: 0).validatePort(), message);
      expect(const ConnectionSettings(port: -1).validatePort(), message);
      expect(const ConnectionSettings(port: 65536).validatePort(), message);
      expect(const ConnectionSettings(port: 99999).validatePort(), message);
      expect(const ConnectionSettings(port: 1).validatePort(), isNull);
      expect(const ConnectionSettings(port: 6121).validatePort(), isNull);
      expect(const ConnectionSettings(port: 65535).validatePort(), isNull);
    });

    test('validateScheme exact message for https and other schemes', () {
      const message = 'Scheme must be ws or wss.';
      expect(const ConnectionSettings(scheme: 'https').validateScheme(),
          message);
      expect(
          const ConnectionSettings(scheme: 'http').validateScheme(), message);
      expect(const ConnectionSettings(scheme: '').validateScheme(), message);
      expect(const ConnectionSettings(scheme: 'WS').validateScheme(), message);
      expect(const ConnectionSettings(scheme: 'WSS').validateScheme(), message);
      expect(const ConnectionSettings(scheme: ' ws').validateScheme(), message);
      expect(const ConnectionSettings(scheme: 'ws').validateScheme(), isNull);
      expect(const ConnectionSettings(scheme: 'wss').validateScheme(), isNull);
    });

    test('validateToken exact message for empty and whitespace', () {
      const message = 'Auth token is required to connect.';
      expect(const ConnectionSettings(authToken: '').validateToken(), message);
      expect(const ConnectionSettings(authToken: '   ').validateToken(),
          message);
      expect(const ConnectionSettings(authToken: 'tok').validateToken(),
          isNull);
      expect(const ConnectionSettings(authToken: ' tok ').validateToken(),
          isNull);
    });
  });

  group('validationErrors order and isValid', () {
    test('all-invalid settings report every error in display order', () {
      const settings = ConnectionSettings(
        host: '',
        port: 0,
        scheme: 'https',
        path: 'ws',
        authToken: '',
      );
      expect(settings.validationErrors(), <String>[
        'Host is required.',
        'Port must be between 1 and 65535.',
        'Scheme must be ws or wss.',
        'Path must start with "/".',
        'Auth token is required to connect.',
      ]);
      expect(settings.isValid, isFalse);
    });

    test('empty path occupies the path slot in validationErrors', () {
      const settings = ConnectionSettings(
        host: '',
        port: 65536,
        scheme: 'http',
        path: '',
        authToken: '  ',
      );
      expect(settings.validationErrors(), <String>[
        'Host is required.',
        'Port must be between 1 and 65535.',
        'Scheme must be ws or wss.',
        'Path is required (the gateway serves /ws).',
        'Auth token is required to connect.',
      ]);
      expect(settings.isValid, isFalse);
    });

    test('single relative-path error is the only validation error', () {
      const settings = ConnectionSettings(path: 'ws', authToken: 'tok');
      expect(settings.validationErrors(),
          <String>['Path must start with "/".']);
      expect(settings.isValid, isFalse);
    });

    test('valid settings produce no errors', () {
      const settings = ConnectionSettings(
        host: 'pet.example.com',
        port: 8443,
        scheme: 'wss',
        path: '/gateway/',
        authToken: 'tok',
      );
      expect(settings.validationErrors(), isEmpty);
      expect(settings.isValid, isTrue);
    });
  });

  group('isLoopback and effectiveScheme', () {
    test('loopback hosts are exactly localhost, 127.0.0.1 and ::1 forms', () {
      expect(const ConnectionSettings(host: 'localhost').isLoopback, isTrue);
      expect(const ConnectionSettings(host: '127.0.0.1').isLoopback, isTrue);
      expect(const ConnectionSettings(host: '::1').isLoopback, isTrue);
      expect(const ConnectionSettings(host: '[::1]').isLoopback, isTrue);
      expect(const ConnectionSettings(host: '[localhost]').isLoopback, isTrue);
    });

    test('non-loopback hosts include other loopback-adjacent values', () {
      expect(const ConnectionSettings(host: '127.0.0.2').isLoopback, isFalse);
      expect(const ConnectionSettings(host: 'LOCALHOST').isLoopback, isFalse);
      expect(const ConnectionSettings(host: 'example.com').isLoopback, isFalse);
      expect(const ConnectionSettings(host: '').isLoopback, isFalse);
      expect(
          const ConnectionSettings(host: '2001:db8::1').isLoopback, isFalse);
    });

    test('untrimmed loopback host is not loopback for scheme upgrade', () {
      const settings = ConnectionSettings(host: ' 127.0.0.1 ');
      expect(settings.isLoopback, isFalse);
      expect(settings.effectiveScheme, 'wss');
      expect(settings.websocketUrl, 'wss://127.0.0.1:6121/ws');
      expect(settings.validateHost(), isNull);
    });

    test('effectiveScheme upgrades only ws beyond loopback', () {
      expect(const ConnectionSettings(host: '127.0.0.1').effectiveScheme, 'ws');
      expect(const ConnectionSettings(host: 'example.com').effectiveScheme,
          'wss');
      expect(
          const ConnectionSettings(host: 'example.com', scheme: 'wss')
              .effectiveScheme,
          'wss');
      expect(
          const ConnectionSettings(host: 'localhost', scheme: 'wss')
              .effectiveScheme,
          'wss');
    });

    test('non-ws schemes pass through effectiveScheme unchanged', () {
      expect(
          const ConnectionSettings(host: '127.0.0.1', scheme: 'https')
              .effectiveScheme,
          'https');
      expect(
          const ConnectionSettings(host: 'example.com', scheme: 'https')
              .effectiveScheme,
          'https');
      expect(
          const ConnectionSettings(host: 'example.com', scheme: 'WS')
              .effectiveScheme,
          'WS');
    });
  });

  group('websocketUrl and uri construction', () {
    test('default uri fields are exact', () {
      const settings = ConnectionSettings();
      final uri = settings.uri;
      expect(uri.scheme, 'ws');
      expect(uri.host, '127.0.0.1');
      expect(uri.port, 6121);
      expect(uri.path, '/ws');
      expect(uri.pathSegments, <String>['ws']);
      expect(uri.query, '');
      expect(uri.fragment, '');
      expect(uri.toString(), 'ws://127.0.0.1:6121/ws');
    });

    test('https scheme is used verbatim in the URL', () {
      const settings = ConnectionSettings(scheme: 'https');
      expect(settings.websocketUrl, 'https://127.0.0.1:6121/ws');
      expect(settings.uri.scheme, 'https');
      expect(settings.validateScheme(), 'Scheme must be ws or wss.');
    });

    test('custom port and scheme appear verbatim in URL and uri', () {
      const settings = ConnectionSettings(
        host: 'example.com',
        port: 65535,
        scheme: 'wss',
        path: '/gateway',
      );
      expect(settings.websocketUrl, 'wss://example.com:65535/gateway');
      expect(settings.uri.port, 65535);
      expect(settings.uri.host, 'example.com');
      expect(settings.uri.path, '/gateway');
    });

    test('host whitespace is trimmed in the URL', () {
      const settings =
          ConnectionSettings(host: '  example.com  ', scheme: 'wss');
      expect(settings.websocketUrl, 'wss://example.com:6121/ws');
      expect(settings.uri.host, 'example.com');
    });

    test('bare IPv6 is bracketed once and already-bracketed is unchanged', () {
      const bare = ConnectionSettings(host: '2001:db8::1', scheme: 'wss');
      expect(bare.websocketUrl, 'wss://[2001:db8::1]:6121/ws');
      expect(bare.uri.host, '2001:db8::1');
      expect(bare.uri.port, 6121);
      const bracketed =
          ConnectionSettings(host: '[2001:db8::1]', scheme: 'wss');
      expect(bracketed.websocketUrl, 'wss://[2001:db8::1]:6121/ws');
    });

    test('host containing a colon is bracketed in the URL string', () {
      const settings = ConnectionSettings(host: 'example.com:9999');
      expect(settings.websocketUrl, 'wss://[example.com:9999]:6121/ws');
    });

    test('empty host yields an empty authority in the URL string', () {
      const settings = ConnectionSettings(host: '');
      expect(settings.websocketUrl, 'wss://:6121/ws');
    });

    test('empty path normalises to a single slash in the URL', () {
      const settings = ConnectionSettings(path: '');
      expect(settings.websocketUrl, 'ws://127.0.0.1:6121/');
      expect(settings.uri.path, '/');
    });

    test('trailing slash and root paths are preserved', () {
      expect(const ConnectionSettings(path: '/ws/').websocketUrl,
          'ws://127.0.0.1:6121/ws/');
      expect(const ConnectionSettings(path: '/ws/').uri.path, '/ws/');
      expect(const ConnectionSettings(path: '/').websocketUrl,
          'ws://127.0.0.1:6121/');
      expect(const ConnectionSettings(path: '//ws').websocketUrl,
          'ws://127.0.0.1:6121//ws');
    });

    test('query and fragment are preserved in URL and parsed uri', () {
      const withQuery = ConnectionSettings(path: '/ws?token=abc');
      expect(withQuery.websocketUrl, 'ws://127.0.0.1:6121/ws?token=abc');
      expect(withQuery.uri.path, '/ws');
      expect(withQuery.uri.query, 'token=abc');
      expect(withQuery.uri.queryParameters, <String, String>{'token': 'abc'});

      const withFragment = ConnectionSettings(path: '/ws#frag');
      expect(withFragment.websocketUrl, 'ws://127.0.0.1:6121/ws#frag');
      expect(withFragment.uri.path, '/ws');
      expect(withFragment.uri.fragment, 'frag');

      const withBoth = ConnectionSettings(path: '/ws?x=1#frag');
      expect(withBoth.websocketUrl, 'ws://127.0.0.1:6121/ws?x=1#frag');
      expect(withBoth.uri.queryParameters, <String, String>{'x': '1'});
      expect(withBoth.uri.fragment, 'frag');
    });

    test('relative path is slash-normalised in URL but still invalid', () {
      const settings = ConnectionSettings(path: 'ws');
      expect(settings.websocketUrl, 'ws://127.0.0.1:6121/ws');
      expect(settings.validatePath(), 'Path must start with "/".');
    });
  });

  group('deriveExampleUrl', () {
    test('custom remote host and port fail-close to wss', () {
      expect(
        ConnectionSettings.deriveExampleUrl(host: 'example.com', port: 7000),
        'wss://example.com:7000/ws',
      );
    });

    test('tls flag on loopback uses wss with custom port', () {
      expect(
        ConnectionSettings.deriveExampleUrl(
            host: 'localhost', port: 1, tls: true),
        'wss://localhost:1/ws',
      );
      expect(
        ConnectionSettings.deriveExampleUrl(host: 'localhost', port: 65535),
        'ws://localhost:65535/ws',
      );
    });

    test('IPv6 loopback example is bracketed', () {
      expect(ConnectionSettings.deriveExampleUrl(host: '::1'),
          'ws://[::1]:6121/ws');
      expect(
          ConnectionSettings.deriveExampleUrl(host: '[::1]', tls: true),
          'wss://[::1]:6121/ws');
    });
  });
}
