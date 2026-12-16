// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the About / third-party notices
// surface. No daemon, no socket, no network: the real widgets render against
// pinned fixtures, so a renamed label, a dropped notice, or a retargeted link
// fails this suite instead of silently shipping wrong legal text.

import 'package:flutter_test/flutter_test.dart';
// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/about/about_screen.dart';
import 'package:anima_control/features/about/third_party_notices.dart';

// Pinned independently of production's `aboutLinks`: a typo in a canonical URL
// must fail this suite, not silently redefine what "correct" means.
const List<({String label, String url})> expectedLinks =
    <({String label, String url})>[
  (
    label: 'Documentation',
    url: 'https://github.com/7n1m4/7n1m4/tree/main/docs',
  ),
  (
    label: 'GitHub',
    url: 'https://github.com/7n1m4/7n1m4',
  ),
];

void main() {
  group('ThirdPartyNoticesScreen', () {
    testWidgets('renders the app bar title and pinned distribution facts', (
      WidgetTester tester,
    ) async {
      tester.view.physicalSize = const Size(800, 1400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        const MaterialApp(
          home: Scaffold(body: ThirdPartyNoticesScreen()),
        ),
      );

      expect(find.text('Third-party notices'), findsOneWidget);
      for (final fact in distributionNoticeFacts) {
        expect(find.text(fact), findsOneWidget);
      }
    });

    testWidgets('renders one list tile per bundled license notice', (
      WidgetTester tester,
    ) async {
      tester.view.physicalSize = const Size(800, 1400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        const MaterialApp(
          home: Scaffold(body: ThirdPartyNoticesScreen()),
        ),
      );

      for (final notice in bundledLicenseNotices) {
        expect(find.text(notice.fileName), findsOneWidget);
        expect(find.text(notice.covers), findsOneWidget);
      }
    });

    testWidgets('notice tile count guards against added or dropped entries', (
      WidgetTester tester,
    ) async {
      tester.view.physicalSize = const Size(800, 1400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        const MaterialApp(
          home: Scaffold(body: ThirdPartyNoticesScreen()),
        ),
      );

      expect(
        find.byType(ListTile),
        findsNWidgets(bundledLicenseNotices.length),
      );
    });

    testWidgets('renders the bundled asset paths', (
      WidgetTester tester,
    ) async {
      tester.view.physicalSize = const Size(800, 1400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        const MaterialApp(
          home: Scaffold(body: ThirdPartyNoticesScreen()),
        ),
      );

      expect(find.textContaining(thirdPartyNoticesAssetPath), findsOneWidget);
      expect(find.textContaining(licenseTextsAssetDirectory), findsOneWidget);
    });
  });

  group('AboutScreen notices entry', () {
    testWidgets('third-party notices tile navigates to the notices screen', (
      WidgetTester tester,
    ) async {
      // Give the ListView room to build every tile, not just the viewport slice.
      tester.view.physicalSize = const Size(800, 1400);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        const MaterialApp(home: Scaffold(body: AboutScreen())),
      );

      expect(find.text('Third-party notices'), findsOneWidget);

      await tester.tap(find.text('Third-party notices'));
      await tester.pumpAndSettle();

      expect(find.text('Third-party notices'), findsOneWidget);
      expect(find.text(distributionNoticeFacts.first), findsOneWidget);
    });
  });

  group('AboutLinksSection', () {
    testWidgets('renders the pinned link set', (WidgetTester tester) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: AboutLinksSection(
              launch: (Uri url) async => false,
            ),
          ),
        ),
      );

      expect(find.text('Links'), findsOneWidget);
      expect(find.byType(ListTile), findsNWidgets(expectedLinks.length));
      for (final link in expectedLinks) {
        expect(find.text(link.label), findsOneWidget);
        expect(find.text(link.url), findsOneWidget);
      }
    });

    testWidgets('each link launches its exact canonical URL', (
      WidgetTester tester,
    ) async {
      final List<Uri> launched = <Uri>[];
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: AboutLinksSection(
              launch: (Uri url) async {
                launched.add(url);
                return true;
              },
            ),
          ),
        ),
      );

      // Guard the exact set, not just a subset: an extra or missing link
      // must fail.
      expect(find.byType(ListTile), findsNWidgets(expectedLinks.length));

      for (final link in expectedLinks) {
        await tester.tap(find.text(link.label));
        expect(launched, <Uri>[Uri.parse(link.url)]);
        launched.clear();
      }
      expect(launched, isEmpty);
    });
  });
}
