// SPDX-License-Identifier: MIT

// Coverage for the `LaunchUrl` contract in `lib/ui/launch_url.dart`.
//
// Production ships only the typedef `Future<bool> Function(Uri url)`; the
// behaviour that matters is at its two consumers and its default wiring:
//  * `AboutLinksSection` (default and injected `LaunchUrl`)
//  * `ModelExploreScreen._open` (injected `LaunchUrl`: true -> opened
//    status, false/throw -> could-not-open status; default wiring)
//  * Direct callers holding a `LaunchUrl` value (scheme/uri pass-through,
//    boolean propagation, error propagation).
//
// The default wiring is exercised against a
// `plugins.flutter.io/url_launcher` method-channel double, following the
// pattern in w298_about_screen_tdd_test.dart, so no browser opens.

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/features/about/about_screen.dart';
import 'package:anima_control/features/models/model_explore_screen.dart';
import 'package:anima_control/ui/launch_url.dart';

const MethodChannel _urlLauncherChannel = MethodChannel(
  'plugins.flutter.io/url_launcher',
);

void _bigViewport(WidgetTester tester) {
  tester.view.physicalSize = const Size(900, 2600);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
}

void _mockUrlLauncher(
  List<MethodCall> calls, {
  required bool result,
}) {
  final messenger =
      TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(_urlLauncherChannel, (MethodCall call) async {
    calls.add(call);
    return result;
  });
  addTearDown(() => messenger.setMockMethodCallHandler(_urlLauncherChannel, null));
}

Map<dynamic, dynamic> _args(MethodCall call) =>
    call.arguments as Map<dynamic, dynamic>;

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('LaunchUrl typedef as a held value', () {
    test('passes http/https/mailto URIs through verbatim and returns true', () async {
      final launched = <Uri>[];
      Future<bool> launch(Uri url) async {
        launched.add(url);
        return true;
      }

      final https = Uri.parse(
        'https://example.com:8443/docs?tab=a&q=hello%20world#top',
      );
      final http = Uri.parse('http://example.com/plain');
      final mailto = Uri.parse('mailto:someone@example.com?subject=Hi%20there');

      expect(await launch(https), isTrue);
      expect(await launch(http), isTrue);
      expect(await launch(mailto), isTrue);

      expect(launched, [https, http, mailto]);
      expect(launched[0].scheme, 'https');
      expect(launched[0].host, 'example.com');
      expect(launched[0].port, 8443);
      expect(launched[0].queryParameters, {'tab': 'a', 'q': 'hello world'});
      expect(launched[0].fragment, 'top');
      expect(launched[1].scheme, 'http');
      expect(launched[1].path, '/plain');
      expect(launched[2].scheme, 'mailto');
      expect(launched[2].path, 'someone@example.com');
      expect(launched[2].queryParameters, {'subject': 'Hi there'});
    });

    test('passes empty/relative and unsupported-scheme URIs through verbatim', () async {
      final launched = <Uri>[];
      Future<bool> launch(Uri url) async {
        launched.add(url);
        return true;
      }

      final empty = Uri.parse('');
      final relative = Uri(path: 'docs/page');
      final ftp = Uri.parse('ftp://files.example.com/archive.zip');

      expect(await launch(empty), isTrue);
      expect(await launch(relative), isTrue);
      expect(await launch(ftp), isTrue);

      expect(launched, [empty, relative, ftp]);
      expect(launched[0].toString(), '');
      expect(launched[0].scheme, '');
      expect(launched[1].scheme, '');
      expect(launched[1].path, 'docs/page');
      expect(launched[2].scheme, 'ftp');
      expect(launched[2].host, 'files.example.com');
    });

    test('propagates a false result from the implementation', () async {
      Future<bool> launch(Uri url) async => false;

      expect(await launch(Uri.parse('https://example.com/')), isFalse);
    });

    test('propagates errors thrown by the implementation to the caller', () async {
      final boom = StateError('no handler registered');
      Future<bool> launch(Uri url) async => throw boom;

      await expectLater(
        launch(Uri.parse('https://example.com/')),
        throwsA(same(boom)),
      );
    });

    test('awaits the implementation (result is not ready synchronously)', () async {
      var completed = false;
      Future<bool> impl(Uri url) async {
        completed = true;
        return true;
      }

      // Typed as the production typedef: a plain function tear-off is a
      // valid LaunchUrl.
      final LaunchUrl launch = impl;

      final future = launch(Uri.parse('https://example.com/'));
      // An async closure runs to its first await/completion; the returned
      // future must still resolve to the implementation's value.
      expect(await future, isTrue);
      expect(completed, isTrue);
    });
  });

  group('LaunchUrl injected into AboutLinksSection', () {
    testWidgets('each tap hands the exact https Uri to the LaunchUrl', (tester) async {
      final launched = <Uri>[];
      Future<bool> launch(Uri url) async {
        launched.add(url);
        return true;
      }

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: AboutLinksSection(launch: launch)),
        ),
      );

      await tester.tap(find.text('Documentation'));
      await tester.pump();
      await tester.tap(find.text('GitHub'));
      await tester.pump();

      expect(launched, [
        Uri.parse('https://github.com/7n1m4/7n1m4/tree/main/docs'),
        Uri.parse('https://github.com/7n1m4/7n1m4'),
      ]);
      expect(launched.every((u) => u.scheme == 'https'), isTrue);
    });

    testWidgets('a false LaunchUrl result does not break the links section', (tester) async {
      final launched = <Uri>[];
      Future<bool> launch(Uri url) async {
        launched.add(url);
        return false;
      }

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: AboutLinksSection(launch: launch)),
        ),
      );

      await tester.tap(find.text('GitHub'));
      await tester.pumpAndSettle();

      expect(launched, [Uri.parse('https://github.com/7n1m4/7n1m4')]);
      expect(find.text('Links'), findsOneWidget);
      expect(find.byType(ListTile), findsNWidgets(2));
      expect(tester.takeException(), isNull);
    });
  });

  group('LaunchUrl injected into ModelExploreScreen', () {
    testWidgets('true result reports opened with the exact download Uri', (tester) async {
      _bigViewport(tester);
      final launched = <Uri>[];
      await tester.pumpWidget(
        MaterialApp(
          home: ModelExploreScreen(
            launch: (Uri url) async {
              launched.add(url);
              return true;
            },
          ),
        ),
      );
      await tester.pump();

      await tester.tap(find.byKey(const ValueKey<String>('explore-model-vroid-you-canaria')));
      await tester.pumpAndSettle();

      expect(launched, [
        Uri.parse(
          'https://hub.vroid.com/en/characters/8296139918079963140/models/768260972038234419',
        ),
      ]);
      expect(
        find.byKey(const Key('explore-status')),
        findsOneWidget,
      );
      expect(
        find.text('Opened the download page for You Canaria.'),
        findsOneWidget,
      );
    });

    testWidgets('false result reports could-not-open', (tester) async {
      _bigViewport(tester);
      await tester.pumpWidget(
        MaterialApp(
          home: ModelExploreScreen(launch: (Uri url) async => false),
        ),
      );
      await tester.pump();

      await tester.tap(find.byKey(const ValueKey<String>('explore-model-itch-garnet')));
      await tester.pumpAndSettle();

      expect(
        find.text('Could not open the download page for Garnet.'),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
    });

    testWidgets('a throwing LaunchUrl is caught and reports could-not-open', (tester) async {
      _bigViewport(tester);
      await tester.pumpWidget(
        MaterialApp(
          home: ModelExploreScreen(
            launch: (Uri url) async => throw StateError('channel dead'),
          ),
        ),
      );
      await tester.pump();

      await tester.tap(find.byKey(const ValueKey<String>('explore-model-hololive-baelz')));
      await tester.pumpAndSettle();

      expect(
        find.text('Could not open the download page for Hakos Baelz.'),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
    });
  });

  group('default LaunchUrl wiring (url_launcher externalApplication)', () {
    testWidgets('AboutLinksSection default forwards to the platform channel', (tester) async {
      final calls = <MethodCall>[];
      _mockUrlLauncher(calls, result: true);
      await tester.pumpWidget(
        const MaterialApp(home: Scaffold(body: AboutLinksSection())),
      );

      await tester.tap(find.text('Documentation'));
      await tester.pumpAndSettle();

      expect(calls, hasLength(1));
      expect(calls.single.method, 'launch');
      final args = _args(calls.single);
      expect(args['url'], 'https://github.com/7n1m4/7n1m4/tree/main/docs');
      expect(args['useWebView'], isFalse);
      expect(args['useSafariVC'], isFalse);
      expect(args['universalLinksOnly'], isFalse);
    });

    testWidgets('ModelExploreScreen default forwards and true reports opened', (tester) async {
      _bigViewport(tester);
      final calls = <MethodCall>[];
      _mockUrlLauncher(calls, result: true);
      await tester.pumpWidget(const MaterialApp(home: ModelExploreScreen()));
      await tester.pump();

      await tester.tap(find.byKey(const ValueKey<String>('explore-model-kofi-dg-sheli')));
      await tester.pumpAndSettle();

      expect(calls, hasLength(1));
      expect(calls.single.method, 'launch');
      final args = _args(calls.single);
      expect(args['url'], 'https://ko-fi.com/s/d38a69fa43');
      expect(args['useWebView'], isFalse);
      expect(
        find.text('Opened the download page for Sheli (Snow Leopard).'),
        findsOneWidget,
      );
    });

    testWidgets('ModelExploreScreen default with platform false reports could-not-open', (tester) async {
      _bigViewport(tester);
      final calls = <MethodCall>[];
      _mockUrlLauncher(calls, result: false);
      await tester.pumpWidget(const MaterialApp(home: ModelExploreScreen()));
      await tester.pump();

      await tester.tap(find.byKey(const ValueKey<String>('explore-model-steam-nikke-c491')));
      await tester.pumpAndSettle();

      expect(calls, hasLength(1));
      expect(_args(calls.single)['url'], contains('steamcommunity.com'));
      expect(
        find.text('Could not open the download page for NIKKE Auto c491.'),
        findsOneWidget,
      );
    });
  });
}
