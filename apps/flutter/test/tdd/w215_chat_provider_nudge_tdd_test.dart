// SPDX-License-Identifier: MIT

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_provider_nudge.dart';

Widget _host({
  required String provider,
  required String model,
  VoidCallback? onOpenSettings,
}) {
  return MaterialApp(
    home: Scaffold(
      body: ChatProviderNudge(
        provider: provider,
        model: model,
        onOpenSettings: onOpenSettings,
      ),
    ),
  );
}

void main() {
  group('shouldShowProviderNudge truth table', () {
    final cases = <(String, String, bool, String)>[
      ('', '', true, 'both empty'),
      ('', 'gpt-4o', true, 'provider empty, model set'),
      ('openai', '', true, 'provider set, model empty'),
      ('openai', 'gpt-4o', false, 'both set'),
      ('   ', 'gpt-4o', true, 'provider spaces only'),
      ('openai', '   ', true, 'model spaces only'),
      ('\t\n ', '\r ', true, 'provider tab/newline, model CR/space'),
      ('\t', '\n', true, 'both whitespace controls'),
      ('  openai  ', '  gpt-4o  ', false, 'padded non-empty values'),
      (' openai', 'gpt-4o ', false, 'one-sided padding on values'),
      ('null', 'gpt-4o', false, 'literal null provider is non-empty'),
      ('openai', 'null', false, 'literal null model is non-empty'),
      ('null', 'null', false, 'both literal null strings'),
      ('none', 'undefined', false, 'none/undefined words are non-empty'),
      ('0', '0', false, 'zero strings are non-empty'),
      ('-', '-', false, 'dash strings are non-empty'),
      ('', 'null', true, 'empty provider even with null-word model'),
      ('null', '', true, 'empty model even with null-word provider'),
      ('   ', 'null', true, 'whitespace provider even with null-word model'),
      ('null', '   ', true, 'whitespace model even with null-word provider'),
      ('a', 'b', false, 'single-char values'),
    ];
    for (final (provider, model, expected, label) in cases) {
      test('"$label" -> $expected', () {
        expect(shouldShowProviderNudge(provider, model), expected);
      });
    }

    test('blank or retired selectors reopen setup, not routed model names', () {
      expect(shouldShowProviderNudge('x', 'y'), isFalse);
      expect(shouldShowProviderNudge(' x ', ' y '), isFalse);
      expect(shouldShowProviderNudge('x', ' '), isTrue);
      expect(shouldShowProviderNudge(' ', 'y'), isTrue);
      expect(shouldShowProviderNudge('Gemini:old', 'y'), isTrue);
      expect(shouldShowProviderNudge('router:gemini', 'gemini'), isFalse);
    });
  });

  group('ChatProviderNudge widget', () {
    testWidgets('configured: renders shrink, no nudge content at all',
        (tester) async {
      await tester.pumpWidget(
        _host(provider: 'openai', model: 'gpt-4o', onOpenSettings: () {}),
      );
      expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
      expect(
        find.byKey(const Key('chat-provider-nudge-open-settings')),
        findsNothing,
      );
      expect(find.text('No chat provider configured'), findsNothing);
      expect(find.text('Open settings'), findsNothing);
      expect(find.byType(ChatProviderNudge), findsOneWidget);
      // SizedBox.shrink is the direct child of the widget.
      final box = tester.widget<SizedBox>(
        find.descendant(
          of: find.byType(ChatProviderNudge),
          matching: find.byType(SizedBox),
        ),
      );
      expect(box.width, 0.0);
      expect(box.height, 0.0);
    });

    testWidgets('configured with padded values also hides nudge',
        (tester) async {
      await tester.pumpWidget(
        _host(provider: '  openai ', model: ' gpt-4o\t'),
      );
      expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
      expect(find.text('Open settings'), findsNothing);
    });

    testWidgets('unconfigured provider empty: full nudge row shown',
        (tester) async {
      await tester.pumpWidget(
        _host(provider: '', model: 'gpt-4o'),
      );
      expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
      expect(find.text('No chat provider configured'), findsOneWidget);
      expect(find.text('Open settings'), findsOneWidget);
      expect(find.byType(TextButton), findsOneWidget);
      expect(find.byType(Row), findsOneWidget);
      final padding = tester.widget<Padding>(
        find.byKey(const Key('chat-provider-nudge')),
      );
      expect(padding.padding,
          const EdgeInsets.symmetric(horizontal: 12, vertical: 4));
    });

    testWidgets('unconfigured model whitespace: nudge shown', (tester) async {
      await tester.pumpWidget(
        _host(provider: 'openai', model: '  '),
      );
      expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
      expect(find.text('No chat provider configured'), findsOneWidget);
    });

    testWidgets('tap fires onOpenSettings once per tap', (tester) async {
      var opens = 0;
      await tester.pumpWidget(
        _host(provider: '', model: '', onOpenSettings: () => opens++),
      );
      expect(opens, 0);
      await tester.tap(find.text('Open settings'));
      await tester.pump();
      expect(opens, 1);
      await tester.tap(
        find.byKey(const Key('chat-provider-nudge-open-settings')),
      );
      await tester.pump();
      expect(opens, 2);
    });

    testWidgets('null onOpenSettings: button present but disabled/inert',
        (tester) async {
      await tester.pumpWidget(
        _host(provider: ' ', model: 'gpt-4o'),
      );
      final button = tester.widget<TextButton>(
        find.byKey(const Key('chat-provider-nudge-open-settings')),
      );
      expect(button.onPressed, isNull);
      // Tapping a disabled button neither throws nor navigates anywhere
      // observable; nudge remains visible.
      await tester.tap(
        find.byKey(const Key('chat-provider-nudge-open-settings')),
        warnIfMissed: false,
      );
      await tester.pump();
      expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
      expect(find.text('Open settings'), findsOneWidget);
    });

    testWidgets('rebuilding from unconfigured to configured hides nudge',
        (tester) async {
      var opens = 0;
      await tester.pumpWidget(
        _host(provider: '', model: '', onOpenSettings: () => opens++),
      );
      expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);

      await tester.pumpWidget(
        _host(provider: '', model: 'gpt-4o', onOpenSettings: () => opens++),
      );
      expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);

      await tester.pumpWidget(
        _host(provider: 'openai', model: 'gpt-4o', onOpenSettings: () => opens++),
      );
      expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
      expect(find.text('No chat provider configured'), findsNothing);
      expect(opens, 0);
    });

    testWidgets('rebuilding from configured back to unconfigured shows nudge',
        (tester) async {
      await tester.pumpWidget(_host(provider: 'openai', model: 'gpt-4o'));
      expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);

      await tester.pumpWidget(_host(provider: 'openai', model: ''));
      expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
      expect(find.text('No chat provider configured'), findsOneWidget);
      expect(find.text('Open settings'), findsOneWidget);
    });

    testWidgets('hint text is Expanded so row does not overflow narrow width',
        (tester) async {
      tester.view.physicalSize = const Size(320, 600);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      await tester.pumpWidget(_host(provider: '', model: ''));
      expect(tester.takeException(), isNull);
      expect(find.text('No chat provider configured'), findsOneWidget);
      expect(
        find.ancestor(
          of: find.text('No chat provider configured'),
          matching: find.byType(Expanded),
        ),
        findsOneWidget,
      );
    });

    testWidgets('widget exposes provider/model fields verbatim',
        (tester) async {
      await tester.pumpWidget(_host(provider: '  ', model: 'm'));
      final w = tester.widget<ChatProviderNudge>(
        find.byType(ChatProviderNudge),
      );
      expect(w.provider, '  ');
      expect(w.model, 'm');
      expect(w.onOpenSettings, isNull);
    });
  });
}
