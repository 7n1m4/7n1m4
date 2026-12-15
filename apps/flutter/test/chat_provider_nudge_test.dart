// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_provider_nudge.dart';
import 'package:anima_control/features/chat/chat_screen.dart';

import 'support/fakes.dart';

void main() {
  testWidgets('unconfigured-banner', (tester) async {
    var opens = 0;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChatProviderNudge(
            provider: '   ',
            model: '',
            onOpenSettings: () => opens++,
          ),
        ),
      ),
    );

    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(
      find.byKey(const Key('chat-provider-nudge-open-settings')),
      findsOneWidget,
    );
    expect(find.text('No chat provider configured'), findsOneWidget);
    expect(find.text('Open settings'), findsOneWidget);
    expect(opens, 0);
    await tester.tap(
      find.byKey(const Key('chat-provider-nudge-open-settings')),
    );
    await tester.pump();
    expect(opens, 1);
  });

  testWidgets('missing-model-banner', (tester) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: ChatProviderNudge(provider: 'chosen', model: ''),
        ),
      ),
    );

    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(find.text('No chat provider configured'), findsOneWidget);
    expect(find.text('Open settings'), findsOneWidget);
  });

  testWidgets('configuring missing model clears nudge on refresh', (
    tester,
  ) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: ChatProviderNudge(provider: 'chosen', model: ''),
        ),
      ),
    );
    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(find.text('No chat provider configured'), findsOneWidget);

    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: ChatProviderNudge(provider: 'chosen', model: 'model-a'),
        ),
      ),
    );
    expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
    expect(find.text('No chat provider configured'), findsNothing);
    expect(find.text('Open settings'), findsNothing);
  });

  testWidgets('configured-provider hides', (tester) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: ChatProviderNudge(provider: 'chosen', model: 'picked-model'),
        ),
      ),
    );

    expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
    expect(
      find.byKey(const Key('chat-provider-nudge-open-settings')),
      findsNothing,
    );
    expect(find.text('No chat provider configured'), findsNothing);
    expect(find.text('Open settings'), findsNothing);
  });

  testWidgets('loading-to-configured clears nudge persistently', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final held =
        client.deferredSettings = Completer<Map<String, dynamic>>();
    await tester.pumpWidget(
      MaterialApp(home: Scaffold(body: ChatScreen(client: client))),
    );
    await tester.pump();
    // Still loading the daemon-owned selection: the mirror defaults are
    // empty, so the nudge shows until the read resolves.
    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(find.text('No chat provider configured'), findsOneWidget);

    held.complete(<String, dynamic>{
      'activeProvider': 'chosen',
      'activeModel': 'picked-model',
    });
    await tester.pump();
    await tester.pump();

    expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
    expect(find.text('No chat provider configured'), findsNothing);
    expect(find.text('Open settings'), findsNothing);

    await tester.pump(const Duration(milliseconds: 1));
    expect(find.text('No chat provider configured'), findsNothing);
    expect(find.byKey(const Key('chat-provider-nudge')), findsNothing);
  });

  testWidgets('full ChatScreen settings mirror', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final calls = <String>[];
    client.onCall = (action, payload) {
      calls.add(action);
      if (action == 'settings.get' && payload?['section'] == 'chat-provider') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{
              'activeProvider': '',
              'activeModel': '',
            },
          },
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    var opens = 0;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChatScreen(
            client: client,
            onOpenProviderSettings: () => opens++,
          ),
        ),
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 1));

    expect(find.byKey(const Key('chat-provider-nudge')), findsOneWidget);
    expect(find.text('No chat provider configured'), findsOneWidget);
    expect(find.text('Open settings'), findsOneWidget);
    // Non-vacuous: the mirror must have read the daemon-owned selection, and
    // the nudge must never fall back to a provider-list RPC.
    expect(calls, contains('settings.get'));
    expect(calls, isNot(contains('providers.list')));
    await tester.tap(
      find.byKey(const Key('chat-provider-nudge-open-settings')),
    );
    await tester.pump();
    expect(opens, 1);
  });
}
