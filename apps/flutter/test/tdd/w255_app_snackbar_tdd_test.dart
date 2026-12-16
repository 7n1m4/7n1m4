// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/ui/app_snackbar.dart';

Widget _subject(List<String> messages) => MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => Column(
            children: [
              for (var i = 0; i < messages.length; i++)
                ElevatedButton(
                  onPressed: () => showAppSnackbar(context, messages[i]),
                  child: Text('Show $i'),
                ),
            ],
          ),
        ),
      ),
    );

Future<void> _tap(WidgetTester tester, String label) async {
  await tester.tap(find.text(label));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 100));
}

void main() {
  testWidgets('empty message still shows a SnackBar with empty Text', (tester) async {
    await tester.pumpWidget(_subject(['']));
    await _tap(tester, 'Show 0');

    expect(find.byType(SnackBar), findsOneWidget);
    expect(tester.widget<Text>(find.descendant(of: find.byType(SnackBar), matching: find.byType(Text))).data, '');
  });

  testWidgets('unicode and emoji message shown exactly', (tester) async {
    const msg = 'Saved \u{1F600} caf\u00e9 \u65E5\u672C\u8A9E e\u0301';
    await tester.pumpWidget(_subject([msg]));
    await _tap(tester, 'Show 0');

    expect(find.text(msg), findsOneWidget);
    expect(tester.widget<Text>(find.descendant(of: find.byType(SnackBar), matching: find.byType(Text))).data, msg);
  });

  testWidgets('whitespace-only and multiline messages preserved exactly', (tester) async {
    await tester.pumpWidget(_subject(['  padded  ', 'line one\nline two']));
    await _tap(tester, 'Show 0');
    expect(find.text('  padded  '), findsOneWidget);
    await _tap(tester, 'Show 1');
    await tester.pump(const Duration(milliseconds: 300));
    expect(find.text('line one\nline two'), findsOneWidget);
    expect(find.text('  padded  '), findsNothing);
  });

  testWidgets('very long message Text widget holds full untruncated data', (tester) async {
    final msg = 'x' * 500;
    await tester.pumpWidget(_subject([msg]));
    await _tap(tester, 'Show 0');

    final text = tester.widget<Text>(
        find.descendant(of: find.byType(SnackBar), matching: find.byType(Text)));
    expect(text.data, msg);
    expect(text.maxLines, 2);
    expect(text.overflow, TextOverflow.ellipsis);
  });

  testWidgets('three successive calls leave only the last message', (tester) async {
    // Prod hides the current SnackBar before showing the next, but the hide
    // animation must finish before a replacement can enter; tapping while a
    // hide/entry transition is still running queues behind that transition
    // instead of landing immediately. Advance past each transition (over
    // the 250ms SnackBar animation) between calls, as the existing test does
    // for a single replacement.
    await tester.pumpWidget(_subject(['alpha-one', 'beta-two', 'gamma-three']));
    await _tap(tester, 'Show 0');
    await tester.pump(const Duration(milliseconds: 300));
    expect(find.text('alpha-one'), findsOneWidget);

    await _tap(tester, 'Show 1');
    await tester.pump(const Duration(milliseconds: 300));
    expect(find.text('beta-two'), findsOneWidget);
    expect(find.text('alpha-one'), findsNothing);

    await _tap(tester, 'Show 2');
    await tester.pump(const Duration(milliseconds: 300));

    expect(find.byType(SnackBar), findsOneWidget);
    expect(find.text('gamma-three'), findsOneWidget);
    expect(find.text('alpha-one'), findsNothing);
    expect(find.text('beta-two'), findsNothing);
  });

  testWidgets('snackbar has no action and auto-dismisses after timeout', (tester) async {
    await tester.pumpWidget(_subject(['temporary notice']));
    await _tap(tester, 'Show 0');

    final bar = tester.widget<SnackBar>(find.byType(SnackBar));
    expect(bar.action, isNull);
    expect(find.byType(SnackBarAction), findsNothing);

    // Default SnackBar duration is 4s, counted from the end of its entry
    // animation, and the exit animation keeps the widget in the tree after
    // the timer fires. Advance in steps past 4s + entry, then settle so the
    // exit animation completes and the SnackBar leaves the tree.
    for (var i = 0; i < 12; i++) {
      await tester.pump(const Duration(milliseconds: 500));
    }
    await tester.pumpAndSettle(const Duration(milliseconds: 100));
    expect(find.byType(SnackBar), findsNothing);
    expect(find.text('temporary notice'), findsNothing);
  });
}
