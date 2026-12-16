// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/ui/app_snackbar.dart';

Widget _subject(String message) => MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (context) => ElevatedButton(
            onPressed: () => showAppSnackbar(context, message),
            child: const Text('Show snackbar'),
          ),
        ),
      ),
    );

Future<void> _tap(WidgetTester tester) async {
  await tester.tap(find.text('Show snackbar'));
  await tester.pump();
}

void main() {
  testWidgets('shows an info snackbar inside ScaffoldMessenger', (tester) async {
    await tester.pumpWidget(_subject('Settings saved'));
    await _tap(tester);

    expect(find.byType(SnackBar), findsOneWidget);
    expect(find.text('Settings saved'), findsOneWidget);
  });

  testWidgets('shows an error snackbar inside ScaffoldMessenger', (tester) async {
    await tester.pumpWidget(_subject('Connection failed'));
    await _tap(tester);

    expect(find.byType(SnackBar), findsOneWidget);
    expect(find.text('Connection failed'), findsOneWidget);
  });

  testWidgets('shows an action-oriented snackbar with no action button', (tester) async {
    await tester.pumpWidget(_subject('Item deleted. Tap to undo'));
    await _tap(tester);

    expect(find.byType(SnackBar), findsOneWidget);
    expect(find.text('Item deleted. Tap to undo'), findsOneWidget);
    final bar = tester.widget<SnackBar>(find.byType(SnackBar));
    expect(bar.action, isNull);
    expect(find.byType(SnackBarAction), findsNothing);
  });

  testWidgets('replaces prior snackbar on successive calls', (tester) async {
    await tester.pumpWidget(_subject('first message'));
    await _tap(tester);
    await tester.pump(const Duration(milliseconds: 300));
    expect(find.text('first message'), findsOneWidget);

    await tester.pumpWidget(_subject('second message'));
    await _tap(tester);
    await tester.pump(const Duration(milliseconds: 300));

    expect(find.byType(SnackBar), findsOneWidget);
    expect(find.text('second message'), findsOneWidget);
    expect(find.text('first message'), findsNothing);
  });

  testWidgets('empty and long text render in the snackbar Text', (tester) async {
    await tester.pumpWidget(_subject(''));
    await _tap(tester);

    expect(find.byType(SnackBar), findsOneWidget);
    final emptyText = tester.widget<Text>(
        find.descendant(of: find.byType(SnackBar), matching: find.byType(Text)));
    expect(emptyText.data, '');

    final longText = 'x' * 500;
    await tester.pumpWidget(_subject(longText));
    await _tap(tester);

    final text = tester.widget<Text>(
        find.descendant(of: find.byType(SnackBar), matching: find.byType(Text)));
    expect(text.data, longText);
    expect(text.maxLines, 2);
    expect(text.overflow, TextOverflow.ellipsis);
  });
}
