// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/chat/chat_terminal_frame.dart';

void main() {
  group('isTerminalTokenFrame', () {
    final cases = <(String, Map<String, dynamic>, bool)>[
      ("final true", {'final': true}, true),
      ("final false", {'final': false}, false),
      ("final missing", {'text': 'hi'}, false),
      ("final null", {'final': null}, false),
      ("final string 'true'", {'final': 'true'}, false),
      ("final int 1", {'final': 1}, false),
      ("final int 0", {'final': 0}, false),
      ("final string 'yes'", {'final': 'yes'}, false),
      ("reason cancelled", {'reason': 'cancelled'}, true),
      ("reason error", {'reason': 'error'}, true),
      ("reason Cancelled case", {'reason': 'Cancelled'}, false),
      ("reason ERROR case", {'reason': 'ERROR'}, false),
      ("reason empty", {'reason': ''}, false),
      ("reason null", {'reason': null}, false),
      ("reason done", {'reason': 'done'}, false),
      ("reason completed", {'reason': 'completed'}, false),
      ("reason stop", {'reason': 'stop'}, false),
      ("reason trailing space", {'reason': 'error '}, false),
      ("reason leading space", {'reason': ' cancelled'}, false),
      ("empty map", <String, dynamic>{}, false),
      ("terminal true ignored", {'terminal': true}, false),
      ("final true + reason done", {'final': true, 'reason': 'done'}, true),
      ("final false + reason cancelled", {'final': false, 'reason': 'cancelled'}, true),
      ("final false + reason error", {'final': false, 'reason': 'error'}, true),
      ("final false + reason done", {'final': false, 'reason': 'done'}, false),
      ("extra keys with final true", {'final': true, 'text': 'x', 'seq': 3}, true),
      ("extra keys no signal", {'text': 'x', 'seq': 3, 'sessionId': 's1'}, false),
      ("final True bool-like string", {'final': 'True'}, false),
      ("final TRUE string", {'final': 'TRUE'}, false),
      ("reason int 1", {'reason': 1}, false),
      ("reason bool true", {'reason': true}, false),
      ("final list", {'final': [true]}, false),
    ];

    for (final (name, data, expected) in cases) {
      test(name, () {
        expect(isTerminalTokenFrame(data), expected);
      });
    }

    test('does not mutate input map', () {
      final data = <String, dynamic>{'final': true, 'reason': 'error'};
      expect(isTerminalTokenFrame(data), isTrue);
      expect(data, {'final': true, 'reason': 'error'});
    });

    test('repeated calls are pure for same input', () {
      final data = <String, dynamic>{'reason': 'cancelled'};
      expect(isTerminalTokenFrame(data), isTrue);
      expect(isTerminalTokenFrame(data), isTrue);
    });
  });
}
