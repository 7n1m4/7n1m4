// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_failure.dart';

/// Minimal concrete [ModelFailure]: the interface is abstract, so a test-local
/// implementer is the only way to observe its field contract. It deliberately
/// does not override ==, hashCode, or toString.
class _ProbeFailure implements ModelFailure {
  const _ProbeFailure(this.code, this.message);

  @override
  final String code;

  @override
  final String message;
}

void main() {
  test('construction stores exact code and message', () {
    const failure = _ProbeFailure('asset_missing', 'Model file not found.');
    expect(failure.code, 'asset_missing');
    expect(failure.message, 'Model file not found.');
  });

  test('empty code and message are preserved verbatim', () {
    const failure = _ProbeFailure('', '');
    expect(failure.code, '');
    expect(failure.message, '');
    expect(failure.code.isEmpty, isTrue);
    expect(failure.message.isEmpty, isTrue);
  });

  test('edge-case codes and messages carry long, unicode, and special text', () {
    const code = 'cache-directory';
    const message =
        'The model cache directory is unavailable: /data/user/0/com.example.app/cache/model-cache (╯°□°)╯︵ ┻━┻';
    const failure = _ProbeFailure(code, message);
    expect(failure.code, code);
    expect(failure.message, message);
    expect(failure.code.length, code.length);
    expect(failure.message.length, message.length);
  });

  test('const constructor canonicalizes identical arguments', () {
    const a = _ProbeFailure('backend_unavailable', 'Renderer offline.');
    const b = _ProbeFailure('backend_unavailable', 'Renderer offline.');
    expect(identical(a, b), isTrue);
    expect(a == b, isTrue);
    expect(a.hashCode, b.hashCode);
  });

  test('no == or toString override: identity equality and default Object toString', () {
    final code = String.fromCharCodes([120]);
    final msg = String.fromCharCodes([121]);
    final a = _ProbeFailure(code, msg);
    final b = _ProbeFailure(code, msg);
    expect(identical(a, b), isFalse);
    expect(a == b, isFalse);
    expect(a == a, isTrue);
    final text = a.toString();
    expect(text, contains('Instance of'));
    expect(text, isNot(contains('x')));
    expect(text, isNot(contains('y')));
  });
}
