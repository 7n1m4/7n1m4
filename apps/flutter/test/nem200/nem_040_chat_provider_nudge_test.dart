// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_provider_nudge.dart';

Widget _subject({
  required String provider,
  required String model,
  VoidCallback? onOpenSettings,
}) =>
    Directionality(
      textDirection: TextDirection.ltr,
      child: ChatProviderNudge(
        provider: provider,
        model: model,
        onOpenSettings: onOpenSettings,
      ),
    );

void main() {
  testWidgets('renders nudge banner when provider is empty', (tester) async {
    await tester.pumpWidget(_subject(provider: '', model: 'some-model'));

    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(find.text('No chat provider configured'), findsOneWidget);
  });

  testWidgets('renders nudge banner when model is empty', (tester) async {
    await tester.pumpWidget(_subject(provider: 'some-provider', model: ''));

    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(find.text('No chat provider configured'), findsOneWidget);
  });

  testWidgets('renders nudge banner when both provider and model are empty',
      (tester) async {
    await tester.pumpWidget(_subject(provider: '', model: ''));

    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(find.text('No chat provider configured'), findsOneWidget);
  });

  testWidgets('does not render when both provider and model are set',
      (tester) async {
    await tester.pumpWidget(_subject(provider: 'some-provider', model: 'some-model'));

    expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
    expect(find.text('No chat provider configured'), findsNothing);
    expect(find.byType(ChatProviderNudge), findsOneWidget);
  });

  testWidgets('invokes onOpenSettings when Open settings is tapped',
      (tester) async {
    bool tapped = false;

    await tester.pumpWidget(
      _subject(
        provider: '',
        model: '',
        onOpenSettings: () => tapped = true,
      ),
    );

    expect(find.byKey(const Key('chat-provider-nudge-open-settings')),
        findsOneWidget);

    await tester.tap(find.byKey(const Key('chat-provider-nudge-open-settings')));
    await tester.pump();

    expect(tapped, isTrue);
  });
}
