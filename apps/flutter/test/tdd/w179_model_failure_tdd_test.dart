// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_failure.dart';

/// Minimal concrete [ModelFailure]: the interface is abstract, so a
/// test-local implementer is the only way to observe its field contract.
/// It deliberately does not override ==, hashCode, or toString.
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

  test('two distinct instances keep their own fields', () {
    const a = _ProbeFailure('backend_unavailable', 'Renderer offline.');
    const b = _ProbeFailure('decode_failed', 'Texture decode failed.');
    expect(a.code, 'backend_unavailable');
    expect(a.message, 'Renderer offline.');
    expect(b.code, 'decode_failed');
    expect(b.message, 'Texture decode failed.');
  });

  test('empty code and message are preserved verbatim', () {
    const failure = _ProbeFailure('', '');
    expect(failure.code, '');
    expect(failure.message, '');
    expect(failure.code.isEmpty, isTrue);
    expect(failure.message.isEmpty, isTrue);
  });

  test('no == override: same-field instances are not equal, self is', () {
    // Non-const on purpose: const would canonicalize both to one instance.
    // ignore: prefer_const_constructors
    final a = _ProbeFailure('x', 'y');
    // ignore: prefer_const_constructors
    final b = _ProbeFailure('x', 'y');
    expect(identical(a, b), isFalse);
    expect(a == b, isFalse);
    expect(a == a, isTrue);
    expect(a.hashCode, a.hashCode);
  });

  test('const canonicalization: identical const arguments are identical', () {
    const a = _ProbeFailure('asset_missing', 'Model file not found.');
    const b = _ProbeFailure('asset_missing', 'Model file not found.');
    expect(identical(a, b), isTrue);
    expect(a == b, isTrue);
    expect(a.hashCode, b.hashCode);
  });

  test('no toString override: default Object toString, no field leak', () {
    const failure = _ProbeFailure('asset_missing', 'Model file not found.');
    final text = failure.toString();
    expect(text, contains('Instance of'));
    expect(text, isNot(contains('asset_missing')));
    expect(text, isNot(contains('Model file not found')));
  });
}
