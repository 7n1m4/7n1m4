import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_fence_balancer.dart';

void main() {
  test('empty string and plain text without code fences are returned unchanged', () {
    expect(balanceChatCodeFences(''), '');
    expect(balanceChatCodeFences('hello world'), 'hello world');
    expect(
      balanceChatCodeFences('Some prose with no fences at all.'),
      'Some prose with no fences at all.',
    );
  });

  test('balanced triple-backtick code block is returned unchanged', () {
    const input = '```dart\nvoid main() {\n  print("hi");\n}\n```';
    expect(balanceChatCodeFences(input), input);
  });

  test('unclosed triple-backtick code block with language tag gets closed cleanly', () {
    const input = '```dart\nvoid main() {';
    // The synthetic closer is inserted immediately after the opener line,
    // before the opener's content, per the source loop.
    const expected = '```dart\n```\nvoid main() {';
    expect(balanceChatCodeFences(input), expected);
  });

  test('unclosed tilde fence is handled per exact source behavior', () {
    const input = ' ~~~ ';
    expect(balanceChatCodeFences(input), ' ~~~ \n ~~~');
  });

  test('multiple blocks where first is closed and second is unclosed only closes the second', () {
    const input = '```dart\ncode\n```\n```dart\nmore code';
    const expected = '```dart\ncode\n```\n```dart\n```\nmore code';
    expect(balanceChatCodeFences(input), expected);
  });

  test('inline single backticks do not trigger block fence balancing', () {
    expect(balanceChatCodeFences('`code`'), '`code`');
    expect(balanceChatCodeFences('some `code` here'), 'some `code` here');
    expect(
      balanceChatCodeFences('text `inline` more text'),
      'text `inline` more text',
    );
  });
}
