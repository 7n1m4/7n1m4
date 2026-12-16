// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/connection/connection_settings_screen.dart';

void main() {
  Widget screen({
    required Future<void> Function(ConnectionSettings) onConnect,
    Future<ConnectionSettings?> Function()? discover,
  }) =>
      MaterialApp(
        home: Scaffold(
          body: ConnectionSettingsScreen(
            onConnect: onConnect,
            onDisconnect: () async {},
            discover: discover,
          ),
        ),
      );

  DropdownButtonFormField<String> schemeField(WidgetTester tester) =>
      tester
          .widgetList<DropdownButtonFormField<String>>(
            find.byType(DropdownButtonFormField<String>),
          )
          .firstWhere((field) => field.decoration.labelText == 'Scheme');

  void pressConnect(WidgetTester tester) => tester
      .widget<FilledButton>(find.widgetWithText(FilledButton, 'Connect'))
      .onPressed!();

  void pressDetect(WidgetTester tester) => tester
      .widget<OutlinedButton>(
        find.widgetWithText(OutlinedButton, 'Detect from daemon'),
      )
      .onPressed!();

  String fieldText(WidgetTester tester, String label) => tester
      .widget<TextFormField>(find.widgetWithText(TextFormField, label))
      .controller!
      .text;

  testWidgets('changing the scheme dropdown to wss reaches onConnect',
      (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(
      screen(onConnect: (settings) async => captured = settings),
    );

    await tester.enterText(
      find.widgetWithText(TextFormField, 'Host'),
      '192.0.2.10',
    );
    await tester.pump();
    // Non-loopback ws:// is fail-closed: the TLS banner is shown for ws.
    expect(
      find.textContaining('Non-loopback ws:// is fail-closed'),
      findsOneWidget,
    );

    schemeField(tester).onChanged!('wss');
    await tester.pumpAndSettle();

    expect(find.textContaining('wss://192.0.2.10:6121/ws'), findsOneWidget);
    expect(
      find.textContaining('Non-loopback ws:// is fail-closed'),
      findsNothing,
    );

    await tester.enterText(
      find.widgetWithText(TextFormField, 'Auth token'),
      'tok',
    );
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(captured, isNotNull);
    expect(captured!.scheme, 'wss');
    expect(captured!.host, '192.0.2.10');
  });

  testWidgets('a null scheme change falls back to ws', (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(
      screen(onConnect: (settings) async => captured = settings),
    );

    schemeField(tester).onChanged!('wss');
    await tester.pumpAndSettle();
    expect(find.textContaining('wss://127.0.0.1:6121/ws'), findsOneWidget);

    // DropdownButtonFormField reports null when the selection is cleared;
    // the screen's `value ?? 'ws'` fallback must restore plaintext ws.
    schemeField(tester).onChanged!(null);
    await tester.pumpAndSettle();
    expect(find.textContaining('ws://127.0.0.1:6121/ws'), findsOneWidget);

    await tester.enterText(
      find.widgetWithText(TextFormField, 'Auth token'),
      'tok',
    );
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(captured, isNotNull);
    expect(captured!.scheme, 'ws');
  });

  testWidgets('a non-numeric port shows the numeric-port error and does not '
      'connect, until corrected', (tester) async {
    final captured = <ConnectionSettings>[];
    await tester.pumpWidget(
      screen(onConnect: (settings) async => captured.add(settings)),
    );

    await tester.enterText(find.widgetWithText(TextFormField, 'Port'), 'abc');
    await tester.enterText(
      find.widgetWithText(TextFormField, 'Auth token'),
      'tok',
    );
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(find.text('Enter a numeric port.'), findsOneWidget);
    expect(captured, isEmpty);
    // Validation returns before the busy state, so Connect stays enabled.
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, 'Connect'))
          .onPressed,
      isNotNull,
    );

    await tester.enterText(find.widgetWithText(TextFormField, 'Port'), '6122');
    await tester.pump();
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(find.text('Enter a numeric port.'), findsNothing);
    expect(captured, hasLength(1));
    expect(captured.single.port, 6122);
  });

  testWidgets('a blank port is also reported as a numeric-port error',
      (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(
      screen(onConnect: (settings) async => captured = settings),
    );

    await tester.enterText(find.widgetWithText(TextFormField, 'Port'), '   ');
    await tester.enterText(
      find.widgetWithText(TextFormField, 'Auth token'),
      'tok',
    );
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(find.text('Enter a numeric port.'), findsOneWidget);
    expect(captured, isNull);
  });

  testWidgets('discovery returning null leaves every field untouched and '
      're-enables the buttons', (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(
      screen(
        onConnect: (settings) async => captured = settings,
        discover: () async => null,
      ),
    );

    await tester.enterText(
      find.widgetWithText(TextFormField, 'Host'),
      '192.0.2.10',
    );
    await tester.enterText(find.widgetWithText(TextFormField, 'Port'), '7443');
    await tester.enterText(
      find.widgetWithText(TextFormField, 'CA certificate path'),
      '/etc/anima/ca.pem',
    );
    await tester.enterText(
      find.widgetWithText(TextFormField, 'Auth token'),
      'typed-token',
    );
    schemeField(tester).onChanged!('wss');
    await tester.pump();

    pressDetect(tester);
    await tester.pumpAndSettle();

    expect(find.text('Connection failed. Check the daemon and retry.'),
        findsNothing);
    expect(fieldText(tester, 'Host'), '192.0.2.10');
    expect(fieldText(tester, 'Port'), '7443');
    expect(fieldText(tester, 'CA certificate path'), '/etc/anima/ca.pem');
    expect(fieldText(tester, 'Auth token'), 'typed-token');
    expect(
      tester
          .widget<OutlinedButton>(
            find.widgetWithText(OutlinedButton, 'Detect from daemon'),
          )
          .onPressed,
      isNotNull,
    );

    pressConnect(tester);
    await tester.pumpAndSettle();
    expect(captured, isNotNull);
    expect(captured!.host, '192.0.2.10');
    expect(captured!.port, 7443);
    expect(captured!.scheme, 'wss');
    expect(captured!.caCertPath, '/etc/anima/ca.pem');
    expect(captured!.authToken, 'typed-token');
  });

  testWidgets('discovery completing after unmount is ignored without a '
      'setState-after-dispose error', (tester) async {
    final completer = Completer<ConnectionSettings?>();
    await tester.pumpWidget(
      screen(
        onConnect: (_) async {},
        discover: () => completer.future,
      ),
    );

    pressDetect(tester);
    await tester.pump();

    // Unmount while discovery is still pending, then let it complete.
    await tester.pumpWidget(const SizedBox.shrink());
    completer.complete(
      const ConnectionSettings(host: '192.0.2.10', port: 7443, scheme: 'wss'),
    );
    await tester.pump();
    await tester.pump();

    expect(tester.takeException(), isNull);
  });

  testWidgets('discovery with a non-wss scheme is adopted as ws',
      (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(
      screen(
        onConnect: (settings) async => captured = settings,
        discover: () async => const ConnectionSettings(
          host: '10.0.0.5',
          port: 6121,
          scheme: 'weird',
        ),
      ),
    );

    pressDetect(tester);
    await tester.pumpAndSettle();

    expect(fieldText(tester, 'Host'), '10.0.0.5');
    expect(fieldText(tester, 'CA certificate path'), '');

    await tester.enterText(
      find.widgetWithText(TextFormField, 'Auth token'),
      'tok',
    );
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(captured, isNotNull);
    expect(captured!.scheme, 'ws');
    expect(captured!.host, '10.0.0.5');
  });

  testWidgets('host and port validators read live controller values before rebuild',
      (tester) async {
    final captured = <ConnectionSettings>[];
    await tester.pumpWidget(
      screen(onConnect: (settings) async => captured.add(settings)),
    );

    final hostController = tester
        .widget<TextFormField>(find.widgetWithText(TextFormField, 'Host'))
        .controller!;
    final portController = tester
        .widget<TextFormField>(find.widgetWithText(TextFormField, 'Port'))
        .controller!;
    final tokenController = tester
        .widget<TextFormField>(find.widgetWithText(TextFormField, 'Auth token'))
        .controller!;

    // Mutate controllers to invalid host and out-of-range numeric port WITHOUT
    // pumping a rebuild; live validation must reject them immediately.
    hostController.text = '';
    portController.text = '99999';
    tokenController.text = 'tok';
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(captured, isEmpty);
    expect(find.text('Host is required.'), findsOneWidget);
    expect(find.text('Port must be between 1 and 65535.'), findsOneWidget);

    // Mutate back to valid values WITHOUT pumping a rebuild; live validation
    // must accept them immediately.
    hostController.text = '127.0.0.1';
    portController.text = '6121';
    pressConnect(tester);
    await tester.pumpAndSettle();

    expect(captured, hasLength(1));
    expect(captured.single.host, '127.0.0.1');
    expect(captured.single.port, 6121);
  });
}

