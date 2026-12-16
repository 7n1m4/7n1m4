// SPDX-License-Identifier: MIT
import 'package:anima_control/features/chat/chat_fence_balancer.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('balanceChatCodeFences basics', () {
    test('empty string stays empty', () {
      expect(balanceChatCodeFences(''), '');
    });

    test('text without fences unchanged', () {
      expect(balanceChatCodeFences('hello\nworld'), 'hello\nworld');
      expect(balanceChatCodeFences('single line'), 'single line');
    });

    test('single balanced fence unchanged', () {
      const input = '```\ncode\n```';
      expect(balanceChatCodeFences(input), input);
    });

    test('balanced fence with language tag unchanged', () {
      const input = 'before\n```dart\nvar x = 1;\n```\nafter';
      expect(balanceChatCodeFences(input), input);
    });

    test('multiple balanced fences unchanged', () {
      const input = '```\na\n```\nmid\n~~~\nb\n~~~\nend';
      expect(balanceChatCodeFences(input), input);
    });

    test('fence-looking line with backtick in info is not a fence', () {
      const input = '```da`rt\ncode';
      expect(balanceChatCodeFences(input), input);
    });

    test('four-space indented fence is not a fence', () {
      const input = '    ```\ncode';
      expect(balanceChatCodeFences(input), input);
    });
  });

  group('unclosed fences get a closer right after the opener', () {
    test('unclosed plain fence: closer inserted after opener, code becomes prose', () {
      expect(
        balanceChatCodeFences('```\ncode\nmore'),
        '```\n```\ncode\nmore',
      );
    });

    test('unclosed fence with language tag and following prose', () {
      expect(
        balanceChatCodeFences('```dart\ncode'),
        '```dart\n```\ncode',
      );
    });

    test('multiple blocks where only the last is unclosed', () {
      expect(
        balanceChatCodeFences('```\na\n```\nmid\n```\nb'),
        '```\na\n```\nmid\n```\n```\nb',
      );
    });

    test('two unclosed fences each get their own closer', () {
      expect(
        balanceChatCodeFences('```\na\n~~~\nb'),
        '```\n```\na\n~~~\n~~~\nb',
      );
    });

    test('unclosed tilde fence gets tilde closer', () {
      expect(balanceChatCodeFences('~~~\ncode'), '~~~\n~~~\ncode');
    });

    test('unclosed fence that is the last line', () {
      expect(balanceChatCodeFences('text\n```'), 'text\n```\n```');
    });

    test('three-space indented unclosed fence keeps indentation on closer', () {
      expect(
        balanceChatCodeFences('   ```\ncode'),
        '   ```\n   ```\ncode',
      );
    });
  });

  group('what counts as a closer', () {
    test('longer backtick run closes a shorter opener', () {
      const input = '```\ncode\n````\nafter';
      expect(balanceChatCodeFences(input), input);
    });

    test('shorter backtick run does not close a longer opener', () {
      // The ``` line later becomes its own unclosed opener.
      expect(
        balanceChatCodeFences('````\ncode\n```\nafter'),
        '````\n````\ncode\n```\n```\nafter',
      );
    });

    test('fence with info string does not close', () {
      expect(
        balanceChatCodeFences('```\ncode\n```dart\nafter'),
        '```\n```\ncode\n```dart\n```\nafter',
      );
    });

    test('different marker character does not close', () {
      expect(
        balanceChatCodeFences('```\ncode\n~~~\nafter'),
        '```\n```\ncode\n~~~\n~~~\nafter',
      );
    });

    test('fences inside a matched block are not revisited as openers', () {
      // First block closes at its bare ```; only the trailing ``` is unclosed.
      expect(
        balanceChatCodeFences('```\n```js\ncode\n```\n```\nafter'),
        '```\n```js\ncode\n```\n```\n```\nafter',
      );
    });
  });

  group('blockquoted fences', () {
    test('balanced blockquoted fence unchanged', () {
      const input = '> ```\n> code\n> ```';
      expect(balanceChatCodeFences(input), input);
    });

    test('unclosed blockquoted fence gets quoted closer', () {
      expect(
        balanceChatCodeFences('> ```\n> code'),
        '> ```\n> ```\n> code',
      );
    });

    test('unclosed nested-quote (>>) fence gets >> closer', () {
      expect(
        balanceChatCodeFences('>> ```dart\n>> code'),
        '>> ```dart\n>> ```\n>> code',
      );
    });

    test('unquoted fence does not close a quoted opener', () {
      expect(
        balanceChatCodeFences('> ```\n> code\n```\nafter'),
        '> ```\n> ```\n> code\n```\n```\nafter',
      );
    });

    test('quoted fence does not close an unquoted opener', () {
      expect(
        balanceChatCodeFences('```\ncode\n> ```\nafter'),
        '```\n```\ncode\n> ```\n> ```\nafter',
      );
    });
  });

  group('newlines and line endings', () {
    test('trailing newline on balanced fence preserved', () {
      const input = '```\ncode\n```\n';
      expect(balanceChatCodeFences(input), input);
    });

    test('trailing newline on unclosed fence preserved after insertion', () {
      expect(balanceChatCodeFences('```\ncode\n'), '```\n```\ncode\n');
    });

    test('CRLF balanced fence normalized to LF and unchanged otherwise', () {
      expect(
        balanceChatCodeFences('```\r\ncode\r\n```\r\n'),
        '```\ncode\n```\n',
      );
    });

    test('CRLF unclosed fence is recognized and balanced', () {
      expect(
        balanceChatCodeFences('```dart\r\ncode\r\n'),
        '```dart\n```\ncode\n',
      );
    });

    test('lone CR normalized to LF', () {
      expect(balanceChatCodeFences('a\r```\rcode'), 'a\n```\n```\ncode');
    });
  });

  group('demotion of info-only fences with blank rest', () {
    test('unclosed tagged fence with only blank lines after demotes info to prose', () {
      // Synthetic closer inserted after opener; info re-emitted as a plain
      // line after the blank trailing lines so it stays visible.
      expect(
        balanceChatCodeFences('```a2ui\n'),
        '```a2ui\n```\na2ui\n',
      );
    });

    test('unclosed plain fence with blank rest does not gain extra lines', () {
      expect(balanceChatCodeFences('```\n\n'), '```\n```\n\n');
    });
  });

  group('table-driven exact outputs', () {
    final cases = <(String, String)>[
      ('', ''),
      ('plain text only', 'plain text only'),
      ('```\nx\n```', '```\nx\n```'),
      ('````\nx\n`````', '````\nx\n`````'),
      ('~~~\nx\n~~~~', '~~~\nx\n~~~~'),
      ('> ~~~\n> x', '> ~~~\n> ~~~\n> x'),
      (
        'text\n```\ncode\n```\nmore\n```\ncode2',
        'text\n```\ncode\n```\nmore\n```\n```\ncode2',
      ),
      ('`````js\nx', '`````js\n`````\nx'),
      ('   ~~~py\nx', '   ~~~py\n   ~~~\nx'),
      ('> ```\n>\n> ```', '> ```\n>\n> ```'),
      (
        '```\n> ```\nstill open text',
        '```\n```\n> ```\n> ```\nstill open text',
      ),
      (
        '~~~info`with backticks\nx',
        '~~~info`with backticks\n~~~\nx',
      ),
      ('``` \ncode', '``` \n```\ncode'),
      ('```\ncode\n```   \n', '```\ncode\n```   \n'),
      ('\n\n```\n', '\n\n```\n```\n'),
      ('a\r\nb\r```', 'a\nb\n```\n```'),
      (
        '> > ```\n> > x\n> ```',
        '> > ```\n> > ```\n> > x\n> ```\n> ```',
      ),
      ('```python\n', '```python\n```\npython\n'),
    ];
    for (final (index, (input, expected)) in cases.indexed) {
      test('case $index', () {
        expect(balanceChatCodeFences(input), expected);
      });
    }
  });

  group('truncation clamp', () {
    test('more than 2000 content lines truncated with marker', () {
      final input = List<String>.filled(2001, 'a').join('\n');
      final expected =
          '${List<String>.filled(2000, 'a').join('\n')}\n\n… (truncated)';
      expect(balanceChatCodeFences(input), expected);
    });

    test('2000 lines with trailing newline are not truncated', () {
      final input = '${List<String>.filled(2000, 'a').join('\n')}\n';
      expect(balanceChatCodeFences(input), input);
    });
  });
}
