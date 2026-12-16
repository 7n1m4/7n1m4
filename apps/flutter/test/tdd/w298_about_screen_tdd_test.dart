// SPDX-License-Identifier: MIT

// Targeted coverage for the About screen lines the suite-wide run left
// uncovered: the notices-tile route push (lines 209-211), the mounted guard
// after an async asset load (line 260, both directions), and the production
// default external launcher (lines 169-170). The launcher runs against a
// `plugins.flutter.io/url_launcher` method-channel double and the license
// texts against a `flutter/assets` message double, so no browser and no real
// bundle asset is ever touched.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/features/about/about_screen.dart';

ByteData _assetBytes(String text) =>
    ByteData.sublistView(Uint8List.fromList(utf8.encode(text)));

String _assetKey(ByteData? message) =>
    utf8.decode(Uint8List.sublistView(message!));

void _bigViewport(WidgetTester tester) {
  // Give the ListViews room to build (and scroll to) every tile.
  tester.view.physicalSize = const Size(800, 1400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
}

void main() {
  group('W298 about_screen uncovered branches', () {
    testWidgets('notices tile pushes ThirdPartyNoticesScreen and pops back', (
      WidgetTester tester,
    ) async {
      _bigViewport(tester);

      await tester.pumpWidget(
        const MaterialApp(home: Scaffold(body: AboutScreen())),
      );
      expect(find.byType(ThirdPartyNoticesScreen), findsNothing);

      await tester.scrollUntilVisible(
        find.text('Third-party notices'),
        200,
      );
      expect(
        find.widgetWithText(ListTile, 'Third-party notices'),
        findsOneWidget,
      );

      await tester.tap(find.text('Third-party notices'));
      await tester.pumpAndSettle();

      expect(find.byType(ThirdPartyNoticesScreen), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(AppBar),
          matching: find.text('Third-party notices'),
        ),
        findsOneWidget,
      );
      expect(
        find.textContaining('assets/notices/THIRD_PARTY_NOTICES.md'),
        findsOneWidget,
      );
      await tester.scrollUntilVisible(find.text('MIT.txt'), 200);
      expect(
        find.widgetWithText(ListTile, 'MIT.txt'),
        findsOneWidget,
      );

      await tester.pageBack();
      await tester.pumpAndSettle();

      expect(find.byType(ThirdPartyNoticesScreen), findsNothing);
      expect(
        find.widgetWithText(ListTile, 'Third-party notices'),
        findsOneWidget,
      );
    });

    testWidgets('tapping a notice opens the text its asset key resolves to', (
      WidgetTester tester,
    ) async {
      _bigViewport(tester);
      const String fakeMit = 'W298 hermetic MIT body, never shipped.';
      final List<String> requested = <String>[];
      final messenger =
          TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
      messenger.setMockMessageHandler('flutter/assets', (
        ByteData? message,
      ) async {
        final String key = _assetKey(message);
        requested.add(key);
        return key == 'assets/notices/LICENSES/MIT.txt'
            ? _assetBytes(fakeMit)
            : null;
      });
      addTearDown(() => messenger.setMockMessageHandler('flutter/assets', null));

      await tester.pumpWidget(
        const MaterialApp(home: ThirdPartyNoticesScreen()),
      );

      await tester.scrollUntilVisible(find.text('MIT.txt'), 200);
      await tester.tap(find.text('MIT.txt'));
      await tester.pumpAndSettle();

      expect(requested, <String>['assets/notices/LICENSES/MIT.txt']);
      expect(find.byType(SelectableText), findsOneWidget);
      expect(
        tester.widget<SelectableText>(find.byType(SelectableText)).data,
        fakeMit,
      );
      expect(
        find.descendant(
          of: find.byType(AppBar),
          matching: find.text('MIT.txt'),
        ),
        findsOneWidget,
      );

      await tester.pageBack();
      await tester.pumpAndSettle();
      expect(find.byType(SelectableText), findsNothing);
    });

    testWidgets('unmounting during the asset load drops the push on return', (
      WidgetTester tester,
    ) async {
      _bigViewport(tester);
      final Completer<String> pending = Completer<String>();
      final List<String> requested = <String>[];
      final messenger =
          TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
      messenger.setMockMessageHandler('flutter/assets', (ByteData? message) {
        requested.add(_assetKey(message));
        return pending.future.then(_assetBytes);
      });
      addTearDown(() => messenger.setMockMessageHandler('flutter/assets', null));

      await tester.pumpWidget(
        const MaterialApp(home: ThirdPartyNoticesScreen()),
      );

      await tester.scrollUntilVisible(find.text('BSD-3-Clause.txt'), 200);
      await tester.tap(find.text('BSD-3-Clause.txt'));
      await tester.pump();
      expect(requested, <String>[
        'assets/notices/LICENSES/BSD-3-Clause.txt',
      ]);

      // Unmount the notices screen while the load is still in flight; the
      // captured context must report unmounted when the bytes arrive.
      await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
      expect(find.byType(ThirdPartyNoticesScreen), findsNothing);

      pending.complete('W298 text that must never be pushed.');
      await tester.pump();
      await tester.pump();

      expect(find.byType(SelectableText), findsNothing);
      expect(find.byType(ThirdPartyNoticesScreen), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets('default links section launches externally via url_launcher', (
      WidgetTester tester,
    ) async {
      final List<MethodCall> calls = <MethodCall>[];
      const MethodChannel channel = MethodChannel(
        'plugins.flutter.io/url_launcher',
      );
      final messenger =
          TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (MethodCall call) async {
        calls.add(call);
        return true;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));

      // No injectable launch: this exercises the production
      // `_launchExternal` -> `launchUrl(externalApplication)` path.
      await tester.pumpWidget(
        const MaterialApp(home: Scaffold(body: AboutLinksSection())),
      );

      await tester.tap(find.text('Documentation'));
      await tester.pumpAndSettle();

      expect(calls, hasLength(1));
      expect(calls.single.method, 'launch');
      final Map<dynamic, dynamic> docArgs =
          calls.single.arguments as Map<dynamic, dynamic>;
      expect(
        docArgs['url'],
        'https://github.com/7n1m4/7n1m4/tree/main/docs',
      );
      expect(docArgs['useWebView'], isFalse);
      expect(docArgs['useSafariVC'], isFalse);
      expect(docArgs['universalLinksOnly'], isFalse);
      expect(docArgs['enableJavaScript'], isTrue);
      expect(docArgs['enableDomStorage'], isTrue);
      expect(docArgs['headers'], isEmpty);

      await tester.tap(find.text('GitHub'));
      await tester.pumpAndSettle();

      expect(calls, hasLength(2));
      expect(calls[1].method, 'launch');
      final Map<dynamic, dynamic> repoArgs =
          calls[1].arguments as Map<dynamic, dynamic>;
      expect(repoArgs['url'], 'https://github.com/7n1m4/7n1m4');
      expect(repoArgs['useWebView'], isFalse);
      expect(repoArgs['universalLinksOnly'], isFalse);
    });
  });
}
