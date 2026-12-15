// SPDX-License-Identifier: MIT

// Open the license tiles against the real assets bundled by Flutter.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/about/about_screen.dart';

void main() {
  testWidgets('Anima opens the MIT terms and copyright attribution', (
    WidgetTester tester,
  ) async {
    await tester.pumpWidget(
      const MaterialApp(home: ThirdPartyNoticesScreen()),
    );

    final Finder mit = find.text('MIT.txt');
    await tester.scrollUntilVisible(mit, 200);
    expect(
      find.descendant(
        of: find.widgetWithText(ListTile, 'MIT.txt'),
        matching: find.textContaining('Anima'),
      ),
      findsOneWidget,
    );
    await tester.tap(mit);
    await tester.pumpAndSettle();

    final String? terms = tester
        .widget<SelectableText>(find.byType(SelectableText))
        .data;
    expect(terms, contains('MIT License'));
    expect(terms, contains('Copyright (c) 2024-PRESENT Neko Ayaka'));
    expect(terms, contains('Permission is hereby granted, free of charge'));
    expect(terms, contains('copies or substantial portions of the Software.'));
    expect(terms, contains('THE SOFTWARE IS PROVIDED "AS IS"'));
  });

  testWidgets('opens the historical JSZip GPL alternative from rootBundle', (
    WidgetTester tester,
  ) async {
    await tester.pumpWidget(
      const MaterialApp(home: ThirdPartyNoticesScreen()),
    );

    // The license tile is the entry point; the notice list itself renders the
    // asset directory so a wrong path would be visible here too.
    expect(find.text('Third-party notices'), findsOneWidget);
    expect(
      find.textContaining('assets/notices/LICENSES'),
      findsWidgets,
    );

    final Finder gpl = find.text('GPL-3.0-or-later.txt');
    await tester.scrollUntilVisible(gpl, 200);
    expect(find.textContaining('JSZip'), findsOneWidget);
    await tester.tap(gpl);
    await tester.pumpAndSettle();

    // Verbatim opening of the bundled license text. A tautology or a stubbed
    // bundle cannot produce this string.
    // SelectableText renders the whole text in one widget, so findsWidgets
    // tolerates the split-render form without weakening the phrase match.
    expect(find.textContaining('GNU GENERAL PUBLIC LICENSE'), findsWidgets);
    expect(find.textContaining('Version 3, 29 June 2007'), findsWidgets);

    // Detail AppBar carries the file name (list AppBar is
    // 'Third-party notices'); popping returns to the list.
    expect(
      find.descendant(
        of: find.byType(AppBar),
        matching: find.text('GPL-3.0-or-later.txt'),
      ),
      findsOneWidget,
    );

    await tester.pageBack();
    await tester.pumpAndSettle();

    expect(
      find.descendant(
        of: find.byType(AppBar),
        matching: find.text('Third-party notices'),
      ),
      findsOneWidget,
    );
    expect(
      find.widgetWithText(ListTile, 'GPL-3.0-or-later.txt'),
      findsOneWidget,
    );
    expect(find.textContaining('GNU GENERAL PUBLIC LICENSE'), findsNothing);
    expect(find.byType(SelectableText), findsNothing);
  });
}