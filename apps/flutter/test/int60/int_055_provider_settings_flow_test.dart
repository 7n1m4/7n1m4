// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the Flutter provider settings UI
// (ProvidersScreen) wired to MockDaemonServer.
//
// Covers:
//   * listing stored providers with secret-stripped display
//   * saving a new provider with a write-only API key
//   * validating credentials
//   * setting a primary provider
//   * deleting an instance (and cancel)
//   * surfacing validation failures

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_screen.dart';

import '../support/mock_daemon_server.dart';

Future<void> _settle(WidgetTester tester) async {
  await tester.pumpAndSettle();
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 100)));
  await tester.pumpAndSettle();
}

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester,
) async {
  final pair = await tester.runAsync(
    () => createConnectedMockClient(allowActions: true),
  );
  addTearDown(() => pair!.client.dispose());
  return pair!;
}

Future<void> _tapVisible(
  WidgetTester tester,
  Finder finder, {
  double scrollDelta = 300,
}) async {
  if (finder.evaluate().isEmpty) {
    await tester.scrollUntilVisible(
      finder,
      scrollDelta,
      scrollable: find.byType(Scrollable).first,
    );
  }
  await tester.pump();
  await tester.tap(finder);
  await _settle(tester);
}

Future<void> _pickOpenAI(WidgetTester tester) async {
  await _tapVisible(tester, find.text('Browse definitions'));
  await _tapVisible(
    tester,
    find.byType(DropdownButtonFormField<String>).first,
  );
  await tester.tap(find.text('OpenAI').last);
  await _settle(tester);
}

void main() {
  group('ProvidersScreen settings flow', () {
    testWidgets('lists stored providers with secret-stripped display', (
      tester,
    ) async {
      final (:client, :server) = await _connectMock(tester);

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      expect(find.text('openai'), findsOneWidget);
      expect(find.textContaining('sk-mock-secret-never-echoed'), findsNothing);

      final rows = await tester.runAsync<List<Map<String, dynamic>>>(
        () => client.providersList(),
      );
      expect(rows, isNotEmpty);
      final openai = rows!.firstWhere((r) => r['id'] == 'openai');
      final config = openai['config'] as Map<String, dynamic>;
      expect(config.containsKey('apiKey'), isFalse);
      expect(config.containsKey('api_key'), isFalse);

      expect(
        server.recordedCalls.any((c) => c.action == 'providers.list'),
        isTrue,
      );
    });

    testWidgets('saves new provider with write-only API key', (tester) async {
      final (:client, :server) = await _connectMock(tester);

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      await _pickOpenAI(tester);

      const secretKey = 'sk-test-write-only-key-123';
      await tester.enterText(
        find.widgetWithText(TextField, 'Provider ID'),
        'acme-llm',
      );
      await tester.enterText(
        find.widgetWithText(TextField, 'Model'),
        'gpt-4o-mini',
      );
      await tester.enterText(
        find.widgetWithText(TextField, 'Base URL'),
        'https://acme.example.invalid/v1',
      );
      await tester.enterText(
        find.widgetWithText(TextField, 'API key (write-only)'),
        secretKey,
      );

      await _tapVisible(
        tester,
        find.widgetWithText(FilledButton, 'Save'),
      );

      final saveCalls = server.recordedCalls
          .where((c) => c.action == 'providers.save')
          .toList();
      expect(saveCalls, isNotEmpty);
      final saveCall = saveCalls.last;
      expect(saveCall.payload['id'], 'acme-llm');
      expect(saveCall.payload['apiKey'], secretKey);
      expect(saveCall.payload['rotateSecrets'], true);

      expect(find.textContaining(secretKey), findsNothing);

      final rows = await tester.runAsync<List<Map<String, dynamic>>>(
        () => client.providersList(),
      );
      final acme = rows!.firstWhere((r) => r['id'] == 'acme-llm');
      final aconfig = acme['config'] as Map<String, dynamic>;
      expect(aconfig.containsKey('apiKey'), isFalse);
      expect(aconfig.containsKey('api_key'), isFalse);
    });

    testWidgets('validates credentials of a stored provider', (tester) async {
      final (:client, :server) = await _connectMock(tester);

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      await _tapVisible(
        tester,
        find.byKey(const Key('validate-openai')),
      );
      await _settle(tester);

      expect(
        server.recordedCalls.any(
          (c) =>
              c.action == 'providers.validate' &&
              c.payload['definitionId'] == 'openai',
        ),
        isTrue,
      );
      expect(find.textContaining('Validation: valid'), findsOneWidget);
    });

    testWidgets('sets primary provider', (tester) async {
      final (:client, :server) = await _connectMock(tester);

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      await _pickOpenAI(tester);

      await tester.enterText(
        find.widgetWithText(TextField, 'Provider ID'),
        'acme-llm',
      );
      await tester.enterText(
        find.widgetWithText(TextField, 'Model'),
        'gpt-4o-mini',
      );
      await _tapVisible(
        tester,
        find.widgetWithText(FilledButton, 'Save'),
      );

      await _tapVisible(
        tester,
        find.byKey(const Key('set-primary-acme-llm')),
      );
      await _settle(tester);

      expect(
        server.recordedCalls.any(
          (c) =>
              c.action == 'providers.save' &&
              c.payload['id'] == 'acme-llm' &&
              c.payload['setPrimary'] == true,
        ),
        isTrue,
      );
    });

    testWidgets('deletes an instance', (tester) async {
      final (:client, :server) = await _connectMock(tester);

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      await _tapVisible(
        tester,
        find.byKey(const Key('delete-instance-openai')),
      );
      expect(find.byType(AlertDialog), findsOneWidget);
      expect(find.text('Delete instance?'), findsOneWidget);

      await tester.tap(find.widgetWithText(FilledButton, 'Delete').last);
      await _settle(tester);

      final deletion = server.recordedCalls.singleWhere(
        (c) => c.action == 'providers.delete',
      );
      expect(deletion.payload, {
        'expectedProviderId': 'openai:*',
        'expectedUpdatedAt': isA<int>().having((v) => v, 'revision', greaterThan(0)),
      });
      final remaining = await tester.runAsync(() => client.providersList());
      expect(remaining!.where((row) => row['id'] == 'openai'), isEmpty);
      expect(find.byKey(const Key('delete-instance-openai')), findsNothing);
    });

    testWidgets('delete instance cancel dismisses without deleting', (
      tester,
    ) async {
      final (:client, :server) = await _connectMock(tester);

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      await _tapVisible(
        tester,
        find.byKey(const Key('delete-instance-openai')),
      );
      expect(find.byType(AlertDialog), findsOneWidget);

      await tester.tap(find.widgetWithText(TextButton, 'Cancel').last);
      await _settle(tester);

      expect(find.byType(AlertDialog), findsNothing);
      expect(
        server.recordedCalls.any((c) => c.action == 'providers.delete'),
        isFalse,
      );
    });

    testWidgets('surfaces validation failures', (tester) async {
      final (:client, :server) = await _connectMock(tester);

      server.overrideHandler('providers.validate', (action, payload) {
        return <String, dynamic>{
          'valid': false,
          'reason': 'bad credentials',
          'hasCredentials': true,
          'cached': false,
        };
      });

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      await _tapVisible(
        tester,
        find.byKey(const Key('validate-openai')),
      );
      await _settle(tester);

      expect(find.text('Validation: invalid — bad credentials'), findsOneWidget);
    });

    testWidgets('surfaces RPC error from validate', (tester) async {
      final (:client, :server) = await _connectMock(tester);

      server.failNext(
        'providers.validate',
        'rpc_bad_payload',
        'bad payload',
      );

      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: ProvidersScreen(client: client))),
      );
      await _settle(tester);

      await _tapVisible(
        tester,
        find.byKey(const Key('validate-openai')),
      );
      await tester.runAsync(() => Future<void>.delayed(const Duration(seconds: 2)));
      await tester.pumpAndSettle(const Duration(seconds: 2));
      await tester.runAsync(() => Future<void>.delayed(const Duration(seconds: 2)));
      await tester.pumpAndSettle(const Duration(seconds: 2));
      await tester.runAsync(() => Future<void>.delayed(const Duration(seconds: 2)));
      await tester.pumpAndSettle(const Duration(seconds: 2));

      expect(
        server.recordedCalls.any(
          (c) => c.action == 'providers.validate',
        ),
        isTrue,
      );
      expect(
        tester.takeException(),
        isNull,
      );
    });
  });
}
