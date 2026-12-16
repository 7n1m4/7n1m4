// SPDX-License-Identifier: MIT

// Deterministic unit tests for the edge cases of isTerminalTokenFrame in
// chat_terminal_frame.dart. Only its public API is used: the single
// predicate over a `token.delta` frame map. Terminal vs non-terminal frames,
// missing/null keys, error flags and unknown status values are all covered.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_terminal_frame.dart';

void main() {
  group('terminal frames', () {
    test('final true alone marks a frame terminal, whatever else it carries', () {
      expect(isTerminalTokenFrame(const <String, dynamic>{'final': true}), isTrue);
      expect(
        isTerminalTokenFrame(const <String, dynamic>{
          'final': true,
          'text': 'hello',
          'seq': 3,
          'sessionId': 's1',
        }),
        isTrue,
      );
      // A non-terminal reason does not undo final == true.
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': true, 'reason': 'done'},
        ),
        isTrue,
      );
    });

    test('reason cancelled or error is terminal even when final is false', () {
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'cancelled'},
        ),
        isTrue,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'error'},
        ),
        isTrue,
      );
      // A still-buffered final=false delta whose reason was the gateway's
      // terminal marker is cancelled before it can be treated as live.
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'error', 'seq': 64},
        ),
        isTrue,
      );
    });
  });

  group('non-terminal frames', () {
    test('final false without a terminal reason stays live', () {
      expect(
        isTerminalTokenFrame(const <String, dynamic>{'final': false}),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{
            'final': false,
            'text': 'token',
            'seq': 1,
            'sessionId': 's1',
          },
        ),
        isFalse,
      );
      // Ordinary terminal-ish reasons that are not gateway terminals.
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'done'},
        ),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'completed'},
        ),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'stopped'},
        ),
        isFalse,
      );
    });

    test('keys that merely look like signals are ignored', () {
      // The predicate keys on 'final' and 'reason' only; same-named siblings
      // must not leak into the decision.
      expect(
        isTerminalTokenFrame(const <String, dynamic>{
          'error': true,
          'isError': true,
          'terminal': true,
          'complete': true,
        }),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{
            'final': false,
            'reason': 'done',
            'error': true,
          },
        ),
        isFalse,
      );
    });
  });

  group('missing and null keys', () {
    test('empty and key-less maps are not terminal', () {
      expect(isTerminalTokenFrame(const <String, dynamic>{}), isFalse);
      expect(
        isTerminalTokenFrame(const <String, dynamic>{'text': 'hello'}),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'seq': 7, 'sessionId': 's1'},
        ),
        isFalse,
      );
    });

    test('null final or reason values are not terminal', () {
      expect(
        isTerminalTokenFrame(const <String, dynamic>{'final': null}),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(const <String, dynamic>{'reason': null}),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': null, 'reason': null},
        ),
        isFalse,
      );
      // One key present and null, the other carrying a real terminal reason.
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': null, 'reason': 'cancelled'},
        ),
        isTrue,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': null},
        ),
        isFalse,
      );
    });

    test('final values that are not the boolean true are not terminal', () {
      expect(
        isTerminalTokenFrame(const <String, dynamic>{'final': 1}),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(const <String, dynamic>{'final': 0}),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(const <String, dynamic>{'final': 'true'}),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': 'True'},
        ),
        isFalse,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': [true]},
        ),
        isFalse,
      );
    });
  });

  group('unknown status values', () {
    test('case and whitespace variants of the reasons are not terminals', () {
      for (final reason in <String>[
        'Cancelled',
        'CANCELLED',
        'Error',
        'ERROR',
        ' error',
        'error ',
        'error\t',
        'done',
        'success',
        'complete',
        'finalized',
        'ok',
        'finished',
        '',
        '   ',
      ]) {
        expect(
          isTerminalTokenFrame(
            <String, dynamic>{'final': false, 'reason': reason},
          ),
          isFalse,
          reason: 'reason "$reason" must not match',
        );
      }
    });

    test('non-string reason values are not terminals', () {
      for (final reason in <dynamic>[
        1,
        0,
        true,
        ['error'],
        {'reason': 'error'},
        2.0,
      ]) {
        expect(
          isTerminalTokenFrame(<String, dynamic>{'final': false, 'reason': reason}),
          isFalse,
          reason: 'reason $reason must not match',
        );
      }
    });
  });

  group('purity and idempotence', () {
    test('does not mutate the frame and repeated calls agree', () {
      final data = <String, dynamic>{'final': false, 'reason': 'cancelled'};
      expect(isTerminalTokenFrame(data), isTrue);
      expect(isTerminalTokenFrame(data), isTrue);
      expect(data, {'final': false, 'reason': 'cancelled'});
      expect(data.length, 2);
    });

    test('key order does not change the verdict', () {
      final a = <String, dynamic>{'final': false, 'reason': 'error'};
      final b = <String, dynamic>{'reason': 'error', 'final': false};
      expect(isTerminalTokenFrame(a), isTerminalTokenFrame(b));

      final c = <String, dynamic>{'final': true, 'text': 'x'};
      final d = <String, dynamic>{'text': 'x', 'final': true};
      expect(isTerminalTokenFrame(c), isTerminalTokenFrame(d));
      expect(isTerminalTokenFrame(c), isTrue);
      expect(isTerminalTokenFrame(d), isTrue);
    });

    test('terminal reasons OR with final rather than short-circuit differently', () {
      // Both branches terminal, both directions of the OR are covered.
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': true, 'reason': 'cancelled'},
        ),
        isTrue,
      );
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'error'},
        ),
        isTrue,
      );
      // And the non-terminal combination remains non-terminal.
      expect(
        isTerminalTokenFrame(
          const <String, dynamic>{'final': false, 'reason': 'completed'},
        ),
        isFalse,
      );
    });
  });
}