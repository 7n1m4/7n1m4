// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_error.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

/// A non-daemon [Exception] whose [toString] carries credential-like text.
class _Boom implements Exception {
  @override
  String toString() => 'Boom secret=boomsecret7';
}

void main() {
  const generic = 'Connection failed. Check the daemon and retry.';
  const authRejected =
      'The daemon rejected the connection. Check the auth token.';
  const couldNotComplete = 'The daemon could not complete the request.';
  const transportMsg =
      'Could not reach the daemon. Check the host and port, then retry.';
  const timeoutMsg = 'The daemon did not respond in time. Please retry.';

  group('gateway code wins over failure kind', () {
    test('auth_rejected code maps to auth message even for transport kind',
        () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.transport,
          code: 'auth_rejected',
          message: 'denied at wss://node.local:6121',
        )),
        authRejected,
      );
    });

    test('invalid_token code maps to auth message even for timeout kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          code: 'invalid_token',
          message: 'handshake refused',
        )),
        authRejected,
      );
    });

    test('rpc code maps to could-not-complete even for auth kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.auth,
          code: 'rpc_bad_payload',
          message: 'payload token=paysecret3 rejected',
        )),
        couldNotComplete,
      );
    });

    test('rpc_actions_disabled maps to refused message for any kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.notConnected,
          code: 'rpc_actions_disabled',
          message: 'operator gate closed',
        )),
        'The daemon refused this action. Ask the operator to enable it.',
      );
    });

    test('auth_rejected code wins over protocol kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.protocol,
          code: 'auth_rejected',
          message: 'frame rejected',
        )),
        authRejected,
      );
    });

    test('rpc_bad_topic code wins over none kind', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.none,
          code: 'rpc_bad_topic',
          message: 'topic=presence.weird',
        )),
        couldNotComplete,
      );
    });
  });

  group('unknown, empty and case-mismatched codes fall through to kind', () {
    test('unknown rpc code with auth kind returns the auth message', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.auth,
          code: 'rpc_handler_panic',
          message: 'panic secret=panikval4',
        )),
        authRejected,
      );
    });

    test('empty code with timeout kind returns the timeout message', () {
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

    test('code with trailing space does not match and falls through to kind',
        () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.transport,
          code: 'invalid_token ',
          message: 'refused',
        )),
        transportMsg,
      );
    });

    test('rpc kind with null code and secret message stays generic', () {
      final text = userSafeConnectionError(const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'secret=rpnullsecret5',
      ));
      expect(text, generic);
      expect(text, isNot(contains('rpnullsecret5')));
    });

    test('auth kind with empty message still returns the auth message', () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.auth,
          message: '',
        )),
        authRejected,
      );
    });

    test('timeout kind ignores a bearer-shaped message without separator',
        () {
      expect(
        userSafeConnectionError(const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message: 'Bearer onlyword',
        )),
        timeoutMsg,
      );
    });
  });

  group('non-string errors stay generic', () {
    test('integer error returns the generic message', () {
      expect(userSafeConnectionError(42), generic);
    });

    test('boolean error returns the generic message', () {
      expect(userSafeConnectionError(true), generic);
    });

    test('double error returns the generic message', () {
      expect(userSafeConnectionError(3.14), generic);
    });

    test('FormatException with credential text stays generic', () {
      final text =
          userSafeConnectionError(const FormatException('bad token=fmtsecret8'));
      expect(text, generic);
      expect(text, isNot(contains('fmtsecret8')));
    });

    test('ArgumentError with password text stays generic', () {
      final text =
          userSafeConnectionError(ArgumentError('password=argsecret9'));
      expect(text, generic);
      expect(text, isNot(contains('argsecret9')));
    });

    test('custom Exception subclass stays generic without its secret', () {
      final text = userSafeConnectionError(_Boom());
      expect(text, generic);
      expect(text, isNot(contains('boomsecret7')));
    });

    test('list error carrying a secret stays generic', () {
      final text = userSafeConnectionError(<String>['token=listsecret6']);
      expect(text, generic);
      expect(text, isNot(contains('listsecret6')));
    });
  });

  group('credential-shaped inputs return the exact generic string', () {
    test('Authorization bearer header shape stays generic', () {
      final text = userSafeConnectionError(
          StateError('Authorization: Bearer bearertok123 refused'));
      expect(text, generic);
      expect(text, isNot(contains('bearertok123')));
      expect(text, isNot(contains('Bearer')));
    });

    test('bearer with equals separator stays generic', () {
      final text = userSafeConnectionError('bearer=eqbearer77 rejected');
      expect(text, generic);
      expect(text, isNot(contains('eqbearer77')));
    });

    test('multiple secrets in one query string stay generic', () {
      final text = userSafeConnectionError(
          'connect failed wss://h7.local/p?token=qtokAAA&password=qpassBBB&api_key=qkeyCCC');
      expect(text, generic);
      expect(text, isNot(contains('qtokAAA')));
      expect(text, isNot(contains('qpassBBB')));
      expect(text, isNot(contains('qkeyCCC')));
    });

    test('password with spaced colon separator stays generic', () {
      final text = userSafeConnectionError('login password : spacedsecret8 end');
      expect(text, generic);
      expect(text, isNot(contains('spacedsecret8')));
    });

    test('uppercase scheme and key stay generic', () {
      final text = userSafeConnectionError('TOKEN=UPPERSECRET9 APIKEY=UPPERKEY2');
      expect(text, generic);
      expect(text, isNot(contains('UPPERSECRET9')));
      expect(text, isNot(contains('UPPERKEY2')));
    });

    test('tab and spaced equals separator stays generic', () {
      final text = userSafeConnectionError('token\t=\ttabsecret5 refused');
      expect(text, generic);
      expect(text, isNot(contains('tabsecret5')));
    });

    test('user:pass@host URL with port stays generic', () {
      final text =
          userSafeConnectionError('dial wss://svc:svcsecret6@127.0.0.1:6121/ws');
      expect(text, generic);
      expect(text, isNot(contains('svcsecret6')));
    });

    test('secret at end of string with no trailing space stays generic', () {
      final text = userSafeConnectionError('handshake fail secret=endsecret4');
      expect(text, generic);
      expect(text, isNot(contains('endsecret4')));
    });

    test('api-key hyphen separator shape stays generic', () {
      final text = userSafeConnectionError('api-key: hyphenkey3 denied');
      expect(text, generic);
      expect(text, isNot(contains('hyphenkey3')));
    });

    test('mixed separators and multiple schemes stay generic', () {
      final text = userSafeConnectionError(
          'Authorization: Bearer mixedA1 token=mixedB2 password: mixedC3');
      expect(text, generic);
      expect(text, isNot(contains('mixedA1')));
      expect(text, isNot(contains('mixedB2')));
      expect(text, isNot(contains('mixedC3')));
    });

    test('near-miss keyword shapes still return the exact generic string',
        () {
      final text = userSafeConnectionError('tokens=nearMissVal7 secrets=nearMissVal8');
      expect(text, generic);
      expect(text, isNot(contains('nearMissVal7')));
      expect(text, isNot(contains('nearMissVal8')));
    });
  });

  group('long, multiline and whitespace inputs', () {
    test('multiline error with secret on a later line stays generic', () {
      final text = userSafeConnectionError(
          'first line\nsecond password=multiPW9\nthird line');
      expect(text, generic);
      expect(text, isNot(contains('multiPW9')));
    });

    test('very long error with secret at the tail stays generic', () {
      final text = userSafeConnectionError('${'x' * 4000} token=longtail9z');
      expect(text, generic);
      expect(text, isNot(contains('longtail9z')));
      expect(text.length, lessThan(80));
    });

    test('whitespace-only error stays generic', () {
      expect(userSafeConnectionError('   '), generic);
    });

    test('newline and tab only error stays generic', () {
      expect(userSafeConnectionError('\n\t\n'), generic);
    });
  });

  group('context parameter does not change the returned string', () {
    test('named context returns the same auth message as no context', () {
      const error = DaemonClientException(
        kind: DaemonFailureKind.auth,
        message: 'denied',
      );
      expect(userSafeConnectionError(error, context: 'pairing'), authRejected);
      expect(userSafeConnectionError(error), authRejected);
    });

    test('empty context returns the generic message unchanged', () {
      const error = DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'odd frame',
      );
      expect(userSafeConnectionError(error, context: ''), generic);
      expect(userSafeConnectionError(error), generic);
    });

    test('secret-shaped context never reaches the returned string', () {
      final text = userSafeConnectionError(
        'plain failure',
        context: 'token=ctxsecret2',
      );
      expect(text, generic);
      expect(text, isNot(contains('ctxsecret2')));
    });
  });
}
