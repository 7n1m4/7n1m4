// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_error.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

void main() {
  const generic = 'Connection failed. Check the daemon and retry.';
  const authRejected =
      'The daemon rejected the connection. Check the auth token.';
  const refused = 'The daemon refused this action. Ask the operator to enable it.';
  const couldNotComplete = 'The daemon could not complete the request.';
  const transportMsg =
      'Could not reach the daemon. Check the host and port, then retry.';
  const timeoutMsg = 'The daemon did not respond in time. Please retry.';
  const notConnectedMsg = 'Not connected to the daemon.';

  group('gateway code classifies every known variant', () {
    test('auth codes map to auth message regardless of kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.transport,
          code: 'invalid_token',
          message: 'denied',
        )),
        authRejected,
      );
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          code: 'auth_rejected',
          message: 'denied',
        )),
        authRejected,
      );
    });

    test('rpc_actions_disabled maps to refused message regardless of kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.auth,
          code: 'rpc_actions_disabled',
          message: 'gate closed',
        )),
        refused,
      );
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.notConnected,
          code: 'rpc_actions_disabled',
          message: 'gate closed',
        )),
        refused,
      );
    });

    test('all rpc codes map to could-not-complete regardless of kind', () {
      for (final code in <String>[
        'rpc_unknown_method',
        'rpc_not_implemented',
        'rpc_bad_payload',
        'rpc_bad_topics',
        'rpc_bad_topic',
      ]) {
        expect(
          userSafeConnectionError(DaemonClientException(
            kind: DaemonFailureKind.auth,
            code: code,
            message: 'boom',
          )),
          couldNotComplete,
        );
      }
    });
  });

  group('failure kind fallback classifies each kind', () {
    test('auth kind without a code returns auth message', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.auth,
          message: 'no code',
        )),
        authRejected,
      );
    });

    test('transport kind returns could-not-reach message', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.transport,
          message: 'unreachable',
        )),
        transportMsg,
      );
    });

    test('timeout kind returns did-not-respond message', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message: 'still waiting',
        )),
        timeoutMsg,
      );
    });

    test('notConnected kind returns not-connected message', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.notConnected,
          message: 'closed',
        )),
        notConnectedMsg,
      );
    });

    test('unknown kind falls back to generic', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.protocol,
          message: 'weird frame',
        )),
        generic,
      );
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.none,
          message: 'nothing',
        )),
        generic,
      );
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'rpc thing',
        )),
        generic,
      );
    });
  });

  group('unknown, empty and case-mismatched codes fall through to kind', () {
    test('unknown code with transport kind returns transport message', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.transport,
          code: 'rpc_handler_panic',
          message: 'panic',
        )),
        transportMsg,
      );
    });

    test('empty code falls through to kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          code: '',
          message: 'still waiting',
        )),
        timeoutMsg,
      );
    });

    test('uppercase code does not match and falls through to kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.transport,
          code: 'INVALID_TOKEN',
          message: 'Token=UpperCase9 refused',
        )),
        transportMsg,
      );
    });

    test('code with trailing space does not match and falls through to kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.transport,
          code: 'invalid_token ',
          message: 'refused',
        )),
        transportMsg,
      );
    });
  });

  group('non-daemon errors stay generic and never leak secrets', () {
    test('integer error returns generic', () {
      expect(userSafeConnectionError(42), generic);
    });

    test('boolean error returns generic', () {
      expect(userSafeConnectionError(true), generic);
    });

    test('double error returns generic', () {
      expect(userSafeConnectionError(3.14), generic);
    });

    test('FormatException with credential text returns generic without the secret', () {
      final text = userSafeConnectionError(const FormatException('bad token=fmtsecret8'));
      expect(text, generic);
      expect(text, isNot(contains('fmtsecret8')));
    });

    test('custom Exception with secret text returns generic without the secret', () {
      final text = userSafeConnectionError(
        const _CredentialBoom('Authorization: Bearer bearertok123 refused'),
      );
      expect(text, generic);
      expect(text, isNot(contains('bearertok123')));
    });
  });

  group('context parameter never changes the returned string', () {
    test('context is logged but does not alter the result', () {
      const exception = DaemonClientException(
        kind: DaemonFailureKind.auth,
        code: 'invalid_token',
        message: 'denied',
      );
      expect(
        userSafeConnectionError(exception, context: 'gateway.connect'),
        authRejected,
      );
      expect(
        userSafeConnectionError(exception, context: 'reconnect.attempt.3'),
        authRejected,
      );
      expect(
        userSafeConnectionError(exception, context: ''),
        authRejected,
      );
    });
  });
}

class _CredentialBoom implements Exception {
  const _CredentialBoom(this.message);
  final String message;
  @override
  String toString() => message;
}
